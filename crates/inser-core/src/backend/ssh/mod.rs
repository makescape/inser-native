//! Workspace distant par SSH, sans agent installé sur le serveur.
//!
//! Une seule connexion par workspace, multiplexée : un canal SFTP permanent
//! pour les fichiers, un canal « exec » par commande (git, liste, recherche,
//! relevés de surveillance), un canal avec pseudo-terminal par terminal.
//! Les chemins distants sont POSIX et circulent tels quels (`/home/…`).

pub mod config;
mod connect;
pub mod known_hosts;
mod parse;
mod process;
mod pty;
pub(crate) mod quote;
mod save;
mod watch;

#[cfg(any(test, feature = "test-server"))]
pub mod test_server;
#[cfg(test)]
mod tests;

use crate::i18n::tr;
use crate::tr_format;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use russh::ChannelMsg;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::StatusCode;
use serde::Serialize;
use tokio::sync::Semaphore;
use tokio::time::Instant;

use super::local::{build_matcher, MAX_FILE_BYTES};
use super::{
    Backend, BackendError, CancelToken, DirEntry, ExecOutput, ExecRequest, FileList, FileMatches,
    LineMatch, Located, Process, ProcessRequest, ProcessSink, Pty, PtyOptions, PtySink, Result,
    SaveBase, SaveOutcome, SearchQuery, SearchSink, SearchSummary,
    WatchHandle, WatchSink, DEFAULT_MAX_MATCHES,
};
use config::Resolved;
pub use connect::{
    connect, ConnectError, PendingAuth, SecretPrompt, SshPaths, Step, UnknownHost,
};
use connect::Handle;

/// Ancien libellé français conservé pour compatibilité. Pour l’affichage,
/// utiliser [`lost_message`], pour détecter la perte, [`SessionEvent::Lost`].
pub const LOST: &str = "connexion SSH perdue";

/// Message localisé des opérations tentées après la perte de la connexion.
pub fn lost_message() -> &'static str {
    tr("SSH connection lost", LOST)
}

/// Canaux « exec » ouverts en même temps au plus (OpenSSH en accepte 10 par
/// connexion par défaut, terminaux et SFTP compris).
const MAX_EXEC_CHANNELS: usize = 4;
/// Intervalle de vérification de l'annulation et du délai.
const POLL: Duration = Duration::from_millis(25);
/// Sortie d'erreur gardée au plus.
const MAX_STDERR: usize = 1024 * 1024;

/// Événement de la connexion, pour l'interface.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionEvent {
    Lost { message: String },
}

pub type EventFn = Arc<dyn Fn(SessionEvent) + Send + Sync>;

/// État partagé entre la session et le gestionnaire russh.
pub(crate) struct ConnState {
    lost: AtomicBool,
    /// Fermeture voulue : pas d'alerte de perte.
    closing: AtomicBool,
    on_event: EventFn,
}

impl ConnState {
    fn new(on_event: EventFn) -> Self {
        Self {
            lost: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            on_event,
        }
    }

    pub(crate) fn mark_lost(&self, message: String) {
        if self.closing.load(Ordering::SeqCst) || self.lost.swap(true, Ordering::SeqCst) {
            return;
        }
        (self.on_event)(SessionEvent::Lost { message });
    }

    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }
}

/// Description de la connexion pour l'interface.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Nom choisi (alias de la config ou hôte saisi).
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Dossier personnel sur le serveur.
    pub home: String,
}

pub(crate) struct Session {
    handle: Arc<Handle>,
    sftp: SftpSession,
    info: SessionInfo,
    /// Nom court du shell de connexion (`bash`…), pour les onglets.
    shell: OnceLock<String>,
    limiter: Semaphore,
    /// Sérialise les enregistrements de fichiers de la connexion (voir `save`).
    saves: tokio::sync::Mutex<save::SaveState>,
    state: Arc<ConnState>,
    /// Runtime tokio de la connexion : les poignées lâchées hors de tout
    /// runtime (commandes synchrones) y ferment leurs canaux.
    runtime: tokio::runtime::Handle,
}

impl Session {
    async fn open(handle: Handle, resolved: Resolved, state: Arc<ConnState>) -> Result<Arc<Self>> {
        let handle = Arc::new(handle);
        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| BackendError::Other(tr_format!("SFTP channel: {e}", "canal SFTP : {e}")))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| BackendError::Other(tr_format!("SFTP subsystem: {e}", "sous-système SFTP : {e}")))?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| BackendError::Other(tr_format!("SFTP is unavailable on the server: {e}", "SFTP indisponible sur le serveur : {e}")))?;
        sftp.set_timeout(30);
        let home = sftp
            .canonicalize(".")
            .await
            
            .unwrap_or_else(|_| "/".into());
        let session = Arc::new(Session {
            handle,
            sftp,
            info: SessionInfo {
                alias: resolved.alias,
                host: resolved.host_name,
                port: resolved.port,
                user: resolved.user,
                home,
            },
            shell: OnceLock::new(),
            limiter: Semaphore::new(MAX_EXEC_CHANNELS),
            saves: tokio::sync::Mutex::default(),
            state,
            runtime: tokio::runtime::Handle::current(),
        });
        // Shell de connexion, pour nommer les terminaux.
        let mut text = Vec::new();
        let probe = session
            .run(
                "printf '%s' \"$SHELL\"".into(),
                None,
                &CancelToken::default(),
                Some(Duration::from_secs(10)),
                &mut |data| {
                    text.extend_from_slice(data);
                    true
                },
            )
            .await;
        let shell = String::from_utf8_lossy(&text).trim().to_string();
        let shell = shell.rsplit('/').next().unwrap_or_default().to_string();
        let _ = session
            .shell
            .set(if probe.is_ok() && !shell.is_empty() { shell } else { "sh".into() });
        monitor(Arc::downgrade(&session));
        Ok(session)
    }

    fn check(&self) -> Result<()> {
        if self.state.is_lost() || self.handle.is_closed() {
            self.state.mark_lost(lost_message().into());
            return Err(BackendError::Other(lost_message().into()));
        }
        Ok(())
    }

    /// Erreur d'un canal : la connexion est-elle encore là ?
    fn channel_error(&self, e: russh::Error) -> BackendError {
        if self.handle.is_closed() {
            self.state.mark_lost(lost_message().into());
            BackendError::Other(lost_message().into())
        } else {
            BackendError::Other(tr_format!("SSH: {e}", "SSH : {e}"))
        }
    }

    async fn open_channel(&self) -> Result<russh::Channel<russh::client::Msg>> {
        self.check()?;
        self.handle
            .channel_open_session()
            .await
            .map_err(|e| self.channel_error(e))
    }

    fn sftp_error(&self, path: &str, e: SftpError) -> BackendError {
        match e {
            SftpError::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => BackendError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    tr_format!("Not found: {path}", "introuvable : {path}"),
                )),
                StatusCode::PermissionDenied => BackendError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    tr_format!("Access denied: {path}", "accès refusé : {path}"),
                )),
                _ => BackendError::Other(format!("{path} : {}", status.error_message)),
            },
            other => {
                if self.handle.is_closed() {
                    self.state.mark_lost(lost_message().into());
                    BackendError::Other(lost_message().into())
                } else {
                    BackendError::Other(tr_format!("SFTP: {other}", "SFTP : {other}"))
                }
            }
        }
    }

    /// Lance `command` dans un canal « exec » et attend sa fin. La sortie
    /// standard part dans `on_stdout` (faux : arrêter là) et n'est pas gardée.
    async fn run(
        &self,
        command: String,
        stdin: Option<Vec<u8>>,
        cancel: &CancelToken,
        timeout: Option<Duration>,
        on_stdout: &mut (dyn FnMut(&[u8]) -> bool + Send),
    ) -> Result<RunOutput> {
        let _permit = self
            .limiter
            .acquire()
            .await
            .map_err(|e| BackendError::Other(e.to_string()))?;
        let mut channel = self.open_channel().await?;
        channel
            .exec(true, command)
            .await
            .map_err(|e| self.channel_error(e))?;
        if let Some(data) = stdin {
            channel
                .data(&data[..])
                .await
                .map_err(|e| self.channel_error(e))?;
        }
        channel.eof().await.map_err(|e| self.channel_error(e))?;

        let deadline = timeout.map(|t| Instant::now() + t);
        let mut out = RunOutput::default();
        let mut stopped = false;
        let mut closed = false;
        loop {
            tokio::select! {
                message = channel.wait() => match message {
                    Some(ChannelMsg::Data { data }) => {
                        if !on_stdout(&data) {
                            stopped = true;
                            break;
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, ext: 1 }) => {
                        if out.stderr.len() < MAX_STDERR {
                            out.stderr.extend_from_slice(&data);
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => out.code = Some(exit_status as i32),
                    Some(ChannelMsg::ExitSignal { .. }) => out.code = None,
                    Some(ChannelMsg::Failure) => {
                        return Err(BackendError::Other(tr("The server declined the command", "le serveur a refusé la commande").into()));
                    }
                    Some(ChannelMsg::Close) => {
                        closed = true;
                        break;
                    }
                    Some(_) => {}
                    None => {
                        closed = true;
                        break;
                    }
                },
                _ = tokio::time::sleep(POLL) => {
                    if cancel.is_cancelled() {
                        out.cancelled = true;
                        break;
                    }
                    if deadline.is_some_and(|d| Instant::now() >= d) {
                        out.timed_out = true;
                        break;
                    }
                }
            }
        }
        if out.cancelled || out.timed_out || stopped {
            out.code = None;
            // Le serveur relaie le signal au programme (OpenSSH ≥ 7.9) ; fermer
            // le canal ferme aussi ses tubes.
            let _ = channel.signal(russh::Sig::KILL).await;
        }
        if !closed || out.cancelled || out.timed_out || stopped {
            let _ = channel.close().await;
        }
        if closed && out.code.is_none() && !stopped && self.handle.is_closed() {
            self.state.mark_lost(lost_message().into());
            return Err(BackendError::Other(lost_message().into()));
        }
        out.stopped = stopped;
        Ok(out)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.state.closing.store(true, Ordering::SeqCst);
        let handle = self.handle.clone();
        self.runtime.spawn(async move {
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "fr")
                .await;
        });
    }
}

/// Surveille la connexion : une coupure franche (réseau, serveur arrêté) est
/// vue par russh ; ici on rattrape les fins silencieuses.
fn monitor(session: Weak<Session>) {
    let Some(runtime) = session.upgrade().map(|s| s.runtime.clone()) else {
        return;
    };
    runtime.spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Some(session) = session.upgrade() else {
                return;
            };
            if session.state.is_lost() {
                return;
            }
            if session.handle.is_closed() {
                session.state.mark_lost(lost_message().into());
                return;
            }
        }
    });
}

#[derive(Debug, Default)]
struct RunOutput {
    stderr: Vec<u8>,
    code: Option<i32>,
    timed_out: bool,
    cancelled: bool,
    /// Arrêté par l'appelant (`on_stdout` a renvoyé faux).
    stopped: bool,
}

/// Chemin distant tel que reçu du frontend (POSIX, jamais réécrit).
fn remote(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `dir/name` sans doubler le `/`.
pub(crate) fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn root_missing(root: &str) -> BackendError {
    BackendError::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        tr_format!("Folder not found: {root}", "dossier introuvable : {root}"),
    ))
}

/// Workspace sur une machine distante.
#[derive(Clone)]
pub struct SshBackend {
    session: Arc<Session>,
}

impl SshBackend {
    fn from_session(session: Arc<Session>) -> Self {
        Self { session }
    }

    pub fn info(&self) -> SessionInfo {
        self.session.info.clone()
    }

    /// Ferme la connexion sans la signaler comme perdue.
    pub fn close(&self) {
        self.session.state.closing.store(true, Ordering::SeqCst);
        let handle = self.session.handle.clone();
        self.session.runtime.spawn(async move {
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "fr")
                .await;
        });
    }
}

#[async_trait]
impl Backend for SshBackend {
    async fn read_dir(&self, path: &Path) -> Result<Vec<DirEntry>> {
        let s = &self.session;
        s.check()?;
        let dir = remote(path);
        let listing = match s.sftp.read_dir(dir.clone()).await {
            Ok(listing) => listing,
            Err(e) => {
                let err = s.sftp_error(&dir, e);
                // OpenSSH répond « échec » sans précision sur un fichier : on
                // le distingue d'une vraie panne pour `fs_exists_dir`.
                if matches!(&err, BackendError::Other(m) if m != lost_message()) {
                    if let Ok(meta) = s.sftp.metadata(dir.clone()).await {
                        if !meta.file_type().is_dir() {
                            return Err(BackendError::Io(std::io::Error::new(
                                std::io::ErrorKind::NotADirectory,
                                tr_format!("Not a folder: {dir}", "pas un dossier : {dir}"),
                            )));
                        }
                    }
                }
                return Err(err);
            }
        };
        let mut entries = Vec::new();
        for entry in listing {
            let name = entry.file_name();
            let full = join(&dir, &name);
            let kind = entry.file_type();
            // Comme en local : un lien suit sa cible, un lien cassé est un fichier.
            let is_dir = if kind.is_symlink() {
                s.sftp
                    .metadata(full.clone())
                    .await
                    .map(|m| m.file_type().is_dir())
                    .unwrap_or(false)
            } else {
                kind.is_dir()
            };
            entries.push(DirEntry {
                name,
                path: full,
                is_dir,
            });
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }

    async fn read_file(&self, path: &Path) -> Result<String> {
        use tokio::io::AsyncReadExt;

        let s = &self.session;
        s.check()?;
        let file = remote(path);
        let meta = s.sftp.metadata(file.clone()).await.map_err(|e| s.sftp_error(&file, e))?;
        if meta.file_type().is_dir() {
            return Err(BackendError::Other(tr_format!("{file} is a folder", "{file} est un dossier")));
        }
        let mb = 1024 * 1024;
        let size = meta.size.unwrap_or(0);
        if size > MAX_FILE_BYTES {
            return Err(BackendError::TooLarge(size.div_ceil(mb), MAX_FILE_BYTES / mb));
        }
        // La taille annoncée peut être absente ou déjà périmée. Ne pas attendre la fin d'un
        // journal qui grossit. Un octet de plus suffit pour distinguer la limite exacte.
        let mut src = s.sftp.open(file.clone()).await.map_err(|e| s.sftp_error(&file, e))?;
        let mut bytes = Vec::with_capacity(size as usize + 1);
        let read = (&mut src).take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).await;
        let closed = src.close().await;
        read.map_err(|e| s.sftp_error(&file, e.into()))?;
        closed.map_err(|e| s.sftp_error(&file, e.into()))?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(BackendError::TooLarge((bytes.len() as u64).div_ceil(mb), MAX_FILE_BYTES / mb));
        }
        String::from_utf8(bytes).map_err(|_| BackendError::NotUtf8)
    }

    /// Écrit quoi qu'il y ait, par le même chemin sûr que `save_file` (temporaire puis
    /// renommage atomique) : une coupure ne tronque jamais l'original.
    async fn write_file(&self, path: &Path, contents: &str) -> Result<()> {
        let file = remote(path);
        match save::save(&self.session, &file, contents.as_bytes(), &SaveBase::Any).await? {
            SaveOutcome::Saved(_) => Ok(()),
            // `Any` accepte tout état ; gardé pour ne jamais taire un refus.
            SaveOutcome::Conflict(_) => Err(BackendError::Other(tr_format!(
                "{file} changed during the save and was not written",
                "{file} a changé pendant l'enregistrement et n'a pas été écrit"
            ))),
        }
    }

    async fn save_file(&self, path: &Path, contents: &str, base: &SaveBase) -> Result<SaveOutcome> {
        save::save(&self.session, &remote(path), contents.as_bytes(), base).await
    }

    async fn list_files(&self, root: &Path, limit: usize) -> Result<FileList> {
        let s = &self.session;
        let root = remote(root);
        let command = quote::sh_script(parse::LIST_SCRIPT, &[&root])?;
        let mut parser = parse::ListParser::default();
        let out = s
            .run(command, None, &CancelToken::default(), None, &mut |data| {
                parser.feed(data, limit)
            })
            .await?;
        if out.code == Some(parse::ROOT_MISSING_CODE) {
            return Err(root_missing(&root));
        }
        let mut files = parser.files;
        let truncated = files.len() > limit;
        files.truncate(limit);
        files.sort_unstable();
        Ok(FileList { files, truncated })
    }

    async fn search(
        &self,
        root: &Path,
        query: &SearchQuery,
        sink: Arc<dyn SearchSink>,
        cancel: CancelToken,
    ) -> Result<SearchSummary> {
        let s = &self.session;
        // Motif vérifié avec le moteur local (celui de rg) : erreur immédiate.
        let matcher = build_matcher(query)?;
        if query.pattern.is_empty() {
            return Ok(SearchSummary::default());
        }
        let root = remote(root);
        let flags = parse::search_flags(query);
        let command = quote::sh_script(parse::SEARCH_SCRIPT, &[&root, &query.pattern, &flags])?;
        let max = query.max_matches.unwrap_or(DEFAULT_MAX_MATCHES).max(1);

        let mut collector = SearchCollector {
            sink: sink.as_ref(),
            max,
            tool: None,
            current: None,
            files: 0,
            found: 0,
            capped: false,
        };
        let mut lines = parse::Lines::default();
        let out = s
            .run(command, None, &cancel, None, &mut |data| {
                lines.feed(data, |line| collector.line(line, &matcher))
            })
            .await?;
        if !collector.capped && !out.cancelled {
            lines.finish(|line| {
                collector.line(line, &matcher);
            });
        }
        if out.code == Some(parse::ROOT_MISSING_CODE) && collector.tool.is_none() {
            return Err(root_missing(&root));
        }
        if !cancel.is_cancelled() {
            collector.flush();
        }
        Ok(SearchSummary {
            files: collector.files,
            matches: collector.found,
            truncated: collector.capped,
            cancelled: cancel.is_cancelled(),
        })
    }

    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput> {
        let command = quote::exec_command(request)?;
        let mut stdout = Vec::new();
        let out = self
            .session
            .run(command, request.stdin.clone(), &cancel, request.timeout, &mut |data| {
                stdout.extend_from_slice(data);
                true
            })
            .await?;
        let stderr_text = String::from_utf8_lossy(&out.stderr);
        if out.code == Some(quote::CWD_MISSING_CODE) && stderr_text.contains(quote::CWD_MISSING_MARK) {
            return Err(root_missing(&request.cwd.to_string_lossy()));
        }
        // Le shell distant signale un programme absent par le code 127.
        if out.code == Some(127) {
            return Err(BackendError::ProgramNotFound(request.program.clone()));
        }
        Ok(ExecOutput {
            stdout,
            stderr: out.stderr,
            code: out.code,
            timed_out: out.timed_out,
            cancelled: out.cancelled,
        })
    }

    async fn spawn_pty(&self, options: &PtyOptions, sink: Arc<dyn PtySink>) -> Result<Box<dyn Pty>> {
        Ok(Box::new(pty::spawn(&self.session, options, sink).await?))
    }

    async fn spawn_process(
        &self,
        request: &ProcessRequest,
        sink: Arc<dyn ProcessSink>,
    ) -> Result<Box<dyn Process>> {
        Ok(Box::new(process::spawn(&self.session, request, sink).await?))
    }

    async fn which(&self, program: &str) -> Result<Option<String>> {
        process::which(&self.session, program).await
    }

    async fn locate(&self, program: &str) -> Result<Option<Located>> {
        Ok(process::locate(&self.session, program).await?.map(|which| Located {
            env: process::launch_env(&which),
            program: which.path,
        }))
    }

    fn is_remote(&self) -> bool {
        true
    }

    fn close(&self) {
        SshBackend::close(self);
    }

    async fn watch(&self, root: &Path, sink: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> {
        Ok(Box::new(watch::start(self.session.clone(), remote(root), sink).await?))
    }
}

/// Regroupe les lignes trouvées par fichier, comme la recherche locale.
struct SearchCollector<'a> {
    sink: &'a dyn SearchSink,
    max: usize,
    tool: Option<u8>,
    current: Option<(String, Vec<LineMatch>)>,
    files: usize,
    found: usize,
    capped: bool,
}

impl SearchCollector<'_> {
    fn flush(&mut self) {
        if let Some((path, matches)) = self.current.take() {
            if !matches.is_empty() {
                self.files += 1;
                self.sink.file(FileMatches { path, matches });
            }
        }
    }

    /// Une ligne de sortie ; faux quand la limite est atteinte.
    fn line(&mut self, line: &[u8], matcher: &grep_regex::RegexMatcher) -> bool {
        if self.capped {
            return false;
        }
        let Some(tool) = self.tool else {
            self.tool = line.first().copied();
            return true;
        };
        let hit = if tool == b'R' {
            parse::parse_rg_line(line)
        } else {
            parse::parse_grep_line(line, matcher)
        };
        let Some(hit) = hit else {
            return true;
        };
        if self.current.as_ref().is_none_or(|(path, _)| *path != hit.path) {
            self.flush();
            self.current = Some((hit.path.clone(), Vec::new()));
        }
        if let Some((_, matches)) = self.current.as_mut() {
            matches.push(hit.line);
        }
        self.found += hit.count;
        if self.found >= self.max {
            self.capped = true;
            self.flush();
            return false;
        }
        true
    }
}
