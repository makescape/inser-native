//! Transports locaux : un flux quelconque (paire en mémoire, tube, socket) et, sous Unix, une
//! socket par client dans un dossier privé. Aucune écoute réseau.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};

use super::protocol::MAX_LINE;
use super::{ClientId, ControlMcp};

/// Connexions simultanées admises sur la voie d'un client.
pub const CONNECTIONS_PER_CLIENT: usize = 4;
/// Longueur maximale du chemin d'une socket (`sun_path` : 104 octets sous macOS, NUL compris).
pub const SOCKET_PATH_MAX: usize = 103;

/// Comment un pont s'est terminé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeEnd {
    /// Le client a fermé son entrée (ou sa sortie) : fin ordinaire, la voie a été prévenue.
    InputClosed,
    /// Inser a fermé la voie alors que le client était encore là : retrait, expiration,
    /// extinction, changement de profil, fermeture d'Inser ou connexion de trop.
    ChannelClosed,
}

/// Pont stdio : relaie `input` (entrée standard d'un client MCP qui lance une commande) vers la
/// voie locale `socket`, et ses réponses vers `output`, vidée à chaque morceau. S'arrête quand la
/// voie se ferme (retrait, extinction, fermeture d'Inser), même si `input` reste ouverte, après
/// avoir remis en entier tout ce que la voie a envoyé avant de fermer ; la fin
/// de `input` est transmise à la voie. Échoue sans rien écrire si la voie n'existe pas. Aucune
/// donnée n'est lue ni gardée en chemin.
#[cfg(unix)]
pub async fn bridge_unix<R, W>(socket: &Path, input: R, output: W) -> io::Result<BridgeEnd>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (from_server, to_server) = tokio::net::UnixStream::connect(socket).await?.into_split();
    relay(from_server, to_server, input, output).await
}

/// Le relais d'une voie déjà jointe, lue par `from_server` et écrite par `to_server` (voir
/// [`bridge_unix`]).
#[cfg(unix)]
pub(crate) async fn relay<SR, SW, R, W>(mut from_server: SR, mut to_server: SW, mut input: R, mut output: W) -> io::Result<BridgeEnd>
where
    SR: AsyncRead + Unpin,
    SW: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    use tokio::io::AsyncReadExt as _;
    let down = async {
        let mut buf = vec![0u8; 16 * 1024];
        let end = loop {
            let n = match from_server.read(&mut buf).await {
                Ok(0) => break Ok(BridgeEnd::ChannelClosed),
                Ok(n) => n,
                // La voie fermée par le serveur peut finir sur une remise à zéro : fin ordinaire.
                Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe) => break Ok(BridgeEnd::ChannelClosed),
                Err(e) => break Err(e),
            };
            // Le client ne lit plus sa sortie : il est parti.
            if output.write_all(&buf[..n]).await.is_err() || output.flush().await.is_err() {
                break Ok(BridgeEnd::InputClosed);
            }
        };
        let _ = output.shutdown().await;
        end
    };
    let up = async {
        let mut buf = vec![0u8; 16 * 1024];
        let end = loop {
            let n = match input.read(&mut buf).await {
                // L'entrée du client est close (ou illisible) : il a fini.
                Ok(0) | Err(_) => break BridgeEnd::InputClosed,
                Ok(n) => n,
            };
            // La voie n'accepte plus rien : c'est elle qui est fermée, pas l'entrée.
            if to_server.write_all(&buf[..n]).await.is_err() {
                break BridgeEnd::ChannelClosed;
            }
        };
        let _ = to_server.shutdown().await;
        end
    };
    tokio::pin!(down);
    let up_end = tokio::select! {
        done = &mut down => return done,
        end = up => end,
    };
    // La montée est finie (entrée close, ou voie qui n'accepte plus rien) : la descente n'est
    // jamais abandonnée en route. Ce que la voie a envoyé avant de fermer (réponses en cours)
    // passe en entier, jusqu'à sa fin, puis le pont s'arrête.
    down.await?;
    Ok(up_end)
}

/// Dossier des voies locales : `$XDG_RUNTIME_DIR/inser-control` s'il existe (Linux), sinon le
/// dossier temporaire du compte (`$TMPDIR`, privé sous macOS). Court, pour tenir dans
/// [`SOCKET_PATH_MAX`]. [`ControlMcp::listen_unix`] refuse un dossier qui ne serait pas privé.
pub fn default_endpoint_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(std::env::temp_dir)
        .join("inser-control")
}

/// Retire une connexion du compte de sa voie quand son service se termine.
struct Seat(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

enum Line {
    Text(Vec<u8>),
    TooLong,
}

fn take_line(buf: &mut Vec<u8>, over: &mut bool) -> Line {
    let line = if *over { Line::TooLong } else { Line::Text(std::mem::take(buf)) };
    *over = false;
    buf.clear();
    line
}

/// La ligne suivante, sans jamais garder plus de [`MAX_LINE`] octets. Annulable : ce qui est
/// déjà lu reste dans `buf`.
async fn read_line<R: AsyncBufRead + Unpin>(r: &mut R, buf: &mut Vec<u8>, over: &mut bool) -> io::Result<Option<Line>> {
    loop {
        let avail = r.fill_buf().await?;
        if avail.is_empty() {
            if buf.is_empty() && !*over {
                return Ok(None);
            }
            return Ok(Some(take_line(buf, over)));
        }
        let (end, found) = match avail.iter().position(|b| *b == b'\n') {
            Some(i) => (i, true),
            None => (avail.len(), false),
        };
        if !*over {
            if buf.len() + end > MAX_LINE {
                *over = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&avail[..end]);
            }
        }
        r.consume(if found { end + 1 } else { end });
        if found {
            return Ok(Some(take_line(buf, over)));
        }
    }
}

impl ControlMcp {
    /// Sert un client sur un flux (un message JSON-RPC par ligne) jusqu'à sa fin. Le flux se
    /// ferme aussitôt au retrait du client, à l'extinction du serveur ou à la fermeture d'Inser ;
    /// une autorisation expirée (ou absente) reçoit un refus à sa demande suivante, puis la voie
    /// se ferme.
    pub async fn serve<R, W>(self: Arc<Self>, client: ClientId, reader: R, mut writer: W) -> io::Result<()>
    where
        R: AsyncRead + Unpin + Send,
        W: AsyncWrite + Unpin + Send,
    {
        let mut closing = self.closing.subscribe();
        let mut channel = self.channel(&client);
        let mut reader = BufReader::new(reader);
        let (mut buf, mut over) = (Vec::new(), false);
        loop {
            // Vérifié à chaque tour : un retrait survenu avant même la première lecture ferme
            // la voie.
            if !self.client_active(&client) {
                break;
            }
            let line = tokio::select! {
                line = read_line(&mut reader, &mut buf, &mut over) => line?,
                changed = closing.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    // Un retrait ou une extinction : revérifier avant de lire plus loin.
                    continue;
                }
            };
            let reply = match line {
                None => break,
                Some(Line::Text(bytes)) => channel.handle_bytes(&bytes),
                Some(Line::TooLong) => Some(channel.too_large()),
            };
            if let Some(reply) = reply {
                writer.write_all(reply.as_bytes()).await?;
                writer.write_all(b"\n").await?;
                writer.flush().await?;
            }
        }
        let _ = writer.shutdown().await;
        Ok(())
    }

    /// [`Self::listen_unix`] depuis un fil quelconque (les réglages), sur le runtime d'Inser
    /// (`Core::runtime`).
    #[cfg(unix)]
    pub fn open_endpoint(self: &Arc<Self>, client: &ClientId, runtime: &tokio::runtime::Handle, dir: &Path) -> io::Result<PathBuf> {
        let _entered = runtime.enter();
        self.listen_unix(client, dir)
    }

    /// Ouvre la voie locale d'un client : une socket Unix `0600` au nom tiré au hasard, dans
    /// `dir` (créé `0700`, refusé s'il est ouvert à d'autres, n'est pas à ce compte ou est un
    /// lien). Chaque connexion doit venir du même compte du système, au plus
    /// [`CONNECTIONS_PER_CLIENT`] à la fois. Rien si le serveur est éteint ou le client non
    /// autorisé. La voie disparaît au retrait, à l'extinction et à la fermeture, et ses flux
    /// ouverts se ferment. À appeler dans le runtime tokio d'Inser.
    #[cfg(unix)]
    pub fn listen_unix(self: &Arc<Self>, client: &ClientId, dir: &Path) -> io::Result<PathBuf> {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        use std::sync::atomic::{AtomicUsize, Ordering};
        if !self.client_active(client) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "client not authorized or server off"));
        }
        if let Some(ep) = self.lock().endpoints.get(client) {
            return Ok(ep.path.clone());
        }
        let path = dir.join(format!("{}.sock", self.random_hex(8)));
        if path.as_os_str().len() > SOCKET_PATH_MAX {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "endpoint path too long for a local socket"));
        }
        private_dir(dir)?;
        let listener = tokio::net::UnixListener::bind(&path)?;
        let fail = |e: io::Error| {
            let _ = std::fs::remove_file(&path);
            Err(e)
        };
        if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
            return fail(e);
        }
        // Le compte d'Inser : propriétaire de la socket qu'il vient de créer. Le dossier doit
        // être le sien, et chaque connexion venir de lui.
        let uid = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta.uid(),
            Err(e) => return fail(e),
        };
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.uid() == uid && meta.is_dir() && meta.permissions().mode() & 0o077 == 0 => {}
            Ok(_) => return fail(io::Error::new(io::ErrorKind::PermissionDenied, "endpoint directory is not private to this account")),
            Err(e) => return fail(e),
        }
        let weak = Arc::downgrade(self);
        let owner = client.clone();
        let seats = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let Some(server) = weak.upgrade() else { break };
                if !server.client_active(&owner) {
                    continue;
                }
                if !stream.peer_cred().is_ok_and(|c| c.uid() == uid) {
                    server.note_refusal(&owner, super::RefusalReason::ForeignPeer);
                    continue;
                }
                if seats.fetch_add(1, Ordering::SeqCst) >= CONNECTIONS_PER_CLIENT {
                    seats.fetch_sub(1, Ordering::SeqCst);
                    server.note_refusal(&owner, super::RefusalReason::TooManyConnections);
                    continue;
                }
                let seat = Seat(seats.clone());
                let (r, w) = stream.into_split();
                let who = owner.clone();
                tokio::spawn(async move {
                    let _seat = seat;
                    let _ = server.serve(who, r, w).await;
                });
            }
        });
        let mut inner = self.lock();
        // Retiré ou éteint entre-temps : la voie ne survit pas.
        let now = self.clock.now_ms();
        if self.authorize(&mut inner, client, now).is_err() {
            task.abort();
            let _ = std::fs::remove_file(&path);
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "client not authorized or server off"));
        }
        inner.endpoints.insert(client.clone(), super::Endpoint { path: path.clone(), task });
        Ok(path)
    }
}

/// `dir` existe en `0700` (créé au besoin), n'est pas un lien et n'est ouvert à personne d'autre.
#[cfg(unix)]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "endpoint directory is not a directory"));
            }
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "endpoint directory is open to other users"));
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        }
        Err(e) => Err(e),
    }
}
