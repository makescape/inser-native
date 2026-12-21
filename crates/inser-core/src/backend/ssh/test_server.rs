//! Serveur SSH en mémoire pour les tests (côté serveur de russh, SFTP de
//! russh-sftp), sur 127.0.0.1 et un port libre. Aussi utilisé par l'exemple
//! `ssh_test_server` (fonction `test-server`) pour essayer l'application sans
//! machine distante ni serveur SSH installé.
//!
//! Les commandes « exec » sont exécutées par un vrai `sh` (celui de Git pour
//! Windows, ou `/bin/sh`) ; les terminaux sont servis par un shell d'écho.

#![allow(clippy::too_many_arguments)]

use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::result::Result;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
use russh::keys::{PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session as ServerSession, VerifiedPublicKey};
use russh::{Channel, ChannelId, ChannelMsg, MethodKind, MethodSet};
use russh_sftp::extensions;
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle as SftpHandleReply, Name, OpenFlags, Packet, SftpHandle,
    Status, StatusCode, Version,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

// --- Outils ------------------------------------------------------------------

pub const GIT_ROOT: &str = r"C:\Program Files\Git";

/// `sh` pour exécuter les commandes reçues, ou `None` (tests sautés).
pub fn real_sh() -> Option<PathBuf> {
    if cfg!(windows) {
        let sh = Path::new(GIT_ROOT).join("usr").join("bin").join("sh.exe");
        sh.is_file().then_some(sh)
    } else {
        Some(PathBuf::from("/bin/sh")).filter(|p| p.is_file())
    }
}

/// PATH du shell de test : les outils GNU de Git pour Windows d'abord (sinon
/// `find` serait celui de Windows).
pub fn shell_path() -> String {
    let current = std::env::var("PATH").unwrap_or_default();
    if cfg!(windows) {
        format!(
            "{GIT_ROOT}\\usr\\bin;{GIT_ROOT}\\mingw64\\bin;{GIT_ROOT}\\cmd;{current}"
        )
    } else {
        current
    }
}

/// Chemin écrit comme sur un serveur POSIX (`C:/…` sous Windows, que le
/// `sh` de Git et le système de fichiers acceptent tous deux).
pub fn posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub fn ed25519(seed: u8) -> PrivateKey {
    PrivateKey::new(KeypairData::Ed25519(Ed25519Keypair::from_seed(&[seed; 32])), "test").unwrap()
}

#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    pub fn push(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }
    pub fn has(&self, prefix: &str) -> bool {
        self.0.lock().unwrap().iter().any(|l| l.starts_with(prefix))
    }
    pub fn find(&self, prefix: &str) -> Option<String> {
        self.0.lock().unwrap().iter().find(|l| l.starts_with(prefix)).cloned()
    }
    /// Lignes commençant par `prefix`.
    pub fn all(&self, prefix: &str) -> Vec<String> {
        self.0.lock().unwrap().iter().filter(|l| l.starts_with(prefix)).cloned().collect()
    }
}

// --- Pannes SFTP provoquées ----------------------------------------------------------

/// Opération SFTP vue par le crochet de test, avant d'être exécutée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpOp {
    Open { path: String, flags: u32 },
    Read { path: String, offset: u64, len: u32 },
    Write { path: String, offset: u64, len: usize },
    Close { path: String },
    Fsync { path: String },
    SetStat { path: String },
    Remove { path: String },
    Rename { from: String, to: String },
    PosixRename { from: String, to: String },
    Hardlink { from: String, to: String },
}

/// Ce que le serveur fait de l'opération.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SftpFault {
    /// Exécutée normalement.
    Pass,
    /// Refusée avec ce code, sans rien faire.
    Fail(StatusCode),
    /// Coupure réseau avant l'opération (non exécutée).
    CutBefore,
    /// Exécutée, puis coupure réseau : l'accusé est perdu.
    CutAfter,
    /// Exécutée, réponse envoyée après ce délai (le client a pu abandonner).
    LateAfter(Duration),
}

pub type SftpHook = Arc<dyn Fn(&SftpOp) -> SftpFault + Send + Sync>;

/// Extensions annoncées et pannes du serveur SFTP de test. Par défaut, comme OpenSSH :
/// `posix-rename`, `fsync` et `hardlink`, sans panne.
#[derive(Clone)]
pub struct SftpOptions {
    pub posix_rename: bool,
    pub fsync: bool,
    pub hardlink: bool,
    pub hook: Option<SftpHook>,
}

impl Default for SftpOptions {
    fn default() -> Self {
        Self { posix_rename: true, fsync: true, hardlink: true, hook: None }
    }
}

type Connections = Arc<Mutex<Vec<JoinHandle<()>>>>;

/// Coupe brutalement toutes les connexions relayées, puis laisse le temps à la coupure de
/// prendre effet avant toute réponse.
async fn cut(connections: &Connections) {
    for task in connections.lock().unwrap().drain(..) {
        task.abort();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
}

pub async fn eventually(what: &str, check: impl FnMut() -> bool) {
    if !crate::test_wait::until_async(Duration::from_millis(50), check).await {
        panic!("délai dépassé : {what}");
    }
}

// --- Serveur de test -----------------------------------------------------------

#[derive(Clone)]
pub struct Behavior {
    pub password: Option<String>,
    pub user_key: Option<PublicKey>,
    pub sh: Option<PathBuf>,
    pub home: String,
    pub log: Log,
}

/// Refus qui laisse les méthodes d'OpenSSH ouvertes (clé, mot de passe).
fn openssh_reject() -> Auth {
    let mut methods = MethodSet::empty();
    methods.push(MethodKind::PublicKey);
    methods.push(MethodKind::Password);
    Auth::Reject {
        proceed_with_methods: Some(methods),
        partial_success: false,
    }
}

struct Conn {
    behavior: Behavior,
    sftp: SftpOptions,
    connections: Connections,
    channels: HashMap<ChannelId, Channel<Msg>>,
    ptys: Vec<ChannelId>,
    kills: HashMap<ChannelId, Arc<Notify>>,
}

impl server::Handler for Conn {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(openssh_reject())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        // Le mot de passe n'est jamais journalisé, même ici.
        self.behavior.log.push(format!("auth-password:{user}"));
        Ok(if self.behavior.password.as_deref() == Some(password) {
            Auth::Accept
        } else {
            // Comme OpenSSH : le mot de passe reste proposé après un échec.
            openssh_reject()
        })
    }

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        self.behavior.log.push(format!("auth-publickey:{user}"));
        Ok(match &self.behavior.user_key {
            Some(expected) if expected.key_data() == key.public_key.key_data() => Auth::Accept,
            _ => Auth::reject(),
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        self.behavior.log.push(format!("pty:{cols}x{rows}:{term}"));
        self.ptys.push(channel);
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        _channel: ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        self.behavior.log.push(format!("resize:{cols}x{rows}"));
        Ok(())
    }

    async fn shell_request(&mut self, id: ChannelId, session: &mut ServerSession) -> Result<(), Self::Error> {
        let Some(channel) = self.channels.remove(&id) else {
            session.channel_failure(id)?;
            return Ok(());
        };
        session.channel_success(id)?;
        tokio::spawn(echo_shell(channel));
        Ok(())
    }

    async fn exec_request(&mut self, id: ChannelId, data: &[u8], session: &mut ServerSession) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(data).into_owned();
        self.behavior.log.push(format!("exec:{command}"));
        let Some(channel) = self.channels.remove(&id) else {
            session.channel_failure(id)?;
            return Ok(());
        };
        session.channel_success(id)?;
        if self.ptys.contains(&id) {
            tokio::spawn(echo_shell(channel));
            return Ok(());
        }
        let kill = Arc::new(Notify::new());
        self.kills.insert(id, kill.clone());
        tokio::spawn(run_process(channel, self.behavior.clone(), command, kill));
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, name: &str, session: &mut ServerSession) -> Result<(), Self::Error> {
        match (name, self.channels.remove(&id)) {
            ("sftp", Some(channel)) => {
                session.channel_success(id)?;
                let handler = TestSftp::new(&self.behavior, self.sftp.clone(), self.connections.clone());
                russh_sftp::server::run(channel.into_stream(), handler).await;
            }
            _ => session.channel_failure(id)?,
        }
        Ok(())
    }

    async fn signal(&mut self, channel: ChannelId, signal: russh::Sig, _session: &mut ServerSession) -> Result<(), Self::Error> {
        self.behavior.log.push(format!("signal:{signal:?}"));
        if let Some(kill) = self.kills.get(&channel) {
            kill.notify_one();
        }
        Ok(())
    }
}

/// Exécute `command` avec un vrai `sh`, en relayant les flux du canal.
async fn run_process(channel: Channel<Msg>, behavior: Behavior, command: String, kill: Arc<Notify>) {
    let (mut reader, writer) = channel.split();
    let writer = Arc::new(writer);
    let Some(sh) = behavior.sh else {
        let _ = writer.extended_data(1, &b"sh: not found\n"[..]).await;
        let _ = writer.exit_status(127).await;
        let _ = writer.eof().await;
        let _ = writer.close().await;
        return;
    };
    let mut command_builder = tokio::process::Command::new(sh);
    command_builder
        .arg("-c")
        .arg(&command)
        .current_dir(&behavior.home)
        .env("PATH", shell_path())
        .env("SHELL", "/bin/bash")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = match command_builder.spawn() {
        Ok(child) => child,
        Err(_) => {
            let _ = writer.exit_status(127).await;
            let _ = writer.close().await;
            return;
        }
    };
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out_writer = writer.clone();
    let out = tokio::spawn(async move {
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n) = stdout.read(&mut buf).await {
            if n == 0 || out_writer.data(&buf[..n]).await.is_err() {
                break;
            }
        }
    });
    let err_writer = writer.clone();
    let err = tokio::spawn(async move {
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 || err_writer.extended_data(1, &buf[..n]).await.is_err() {
                break;
            }
        }
    });
    let status = loop {
        tokio::select! {
            message = reader.wait() => match message {
                Some(ChannelMsg::Data { data }) => {
                    if let Some(input) = stdin.as_mut() {
                        let _ = input.write_all(&data).await;
                    }
                }
                Some(ChannelMsg::Eof) => {
                    stdin = None;
                }
                Some(ChannelMsg::Close) | None => {
                    let _ = child.kill().await;
                    break None;
                }
                Some(_) => {}
            },
            _ = kill.notified() => {
                let _ = child.kill().await;
                break None;
            }
            status = child.wait() => break status.ok(),
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), out).await;
    let _ = tokio::time::timeout(Duration::from_secs(3), err).await;
    if let Some(code) = status.and_then(|s| s.code()) {
        let _ = writer.exit_status(code as u32).await;
    }
    let _ = writer.eof().await;
    let _ = writer.close().await;
}

/// Shell d'écho : renvoie ce qu'il reçoit ; `exit` termine avec le code 7.
async fn echo_shell(channel: Channel<Msg>) {
    let (mut reader, writer) = channel.split();
    let _ = writer.data(&b"ready$ "[..]).await;
    let mut typed = Vec::new();
    while let Some(message) = reader.wait().await {
        match message {
            ChannelMsg::Data { data } => {
                let _ = writer.data(&data[..]).await;
                typed.extend_from_slice(&data);
                if typed.ends_with(b"exit\r") {
                    let _ = writer.exit_status(7).await;
                    let _ = writer.eof().await;
                    let _ = writer.close().await;
                    return;
                }
            }
            ChannelMsg::Close | ChannelMsg::Eof => return,
            _ => {}
        }
    }
}

enum OpenHandle {
    /// Fichier ouvert et son chemin (pour le crochet de pannes).
    File(std::fs::File, String),
    Dir(Option<Vec<File>>),
}

/// Suite d'une opération acceptée par le crochet.
enum After {
    Reply,
    Cut,
    Late(Duration),
}

/// Serveur SFTP minimal sur le système de fichiers local.
struct TestSftp {
    home: String,
    handles: HashMap<String, OpenHandle>,
    next: u64,
    options: SftpOptions,
    connections: Connections,
    log: Log,
}

impl TestSftp {
    fn new(behavior: &Behavior, options: SftpOptions, connections: Connections) -> Self {
        Self {
            home: behavior.home.clone(),
            handles: HashMap::new(),
            next: 0,
            options,
            connections,
            log: behavior.log.clone(),
        }
    }

    fn insert(&mut self, handle: OpenHandle) -> String {
        self.next += 1;
        let key = format!("h{}", self.next);
        self.handles.insert(key.clone(), handle);
        key
    }

    fn file_path(&self, handle: &SftpHandle) -> Option<String> {
        match self.handles.get(&key(handle)) {
            Some(OpenHandle::File(_, path)) => Some(path.clone()),
            _ => None,
        }
    }

    /// Journalise l'opération (sauf les transferts de blocs) et consulte le crochet.
    async fn before(&self, op: SftpOp) -> Result<After, StatusCode> {
        let line = match &op {
            SftpOp::Open { path, flags } => Some(format!("sftp-open:{path}:{flags:#x}")),
            SftpOp::Read { .. } | SftpOp::Write { .. } => None,
            SftpOp::Close { path } => Some(format!("sftp-close:{path}")),
            SftpOp::Fsync { path } => Some(format!("sftp-fsync:{path}")),
            SftpOp::SetStat { path } => Some(format!("sftp-setstat:{path}")),
            SftpOp::Remove { path } => Some(format!("sftp-remove:{path}")),
            SftpOp::Rename { from, to } => Some(format!("sftp-rename:{from} -> {to}")),
            SftpOp::PosixRename { from, to } => Some(format!("sftp-posix-rename:{from} -> {to}")),
            SftpOp::Hardlink { from, to } => Some(format!("sftp-hardlink:{from} -> {to}")),
        };
        if let Some(line) = line {
            self.log.push(line);
        }
        let fault = self.options.hook.as_ref().map_or(SftpFault::Pass, |hook| hook(&op));
        match fault {
            SftpFault::Pass => Ok(After::Reply),
            SftpFault::Fail(code) => Err(code),
            SftpFault::CutBefore => {
                cut(&self.connections).await;
                Err(StatusCode::ConnectionLost)
            }
            SftpFault::CutAfter => Ok(After::Cut),
            SftpFault::LateAfter(delay) => Ok(After::Late(delay)),
        }
    }

    /// Après l'opération : coupure ou retard éventuels, puis la réponse part.
    async fn after<T>(&self, after: After, result: Result<T, StatusCode>) -> Result<T, StatusCode> {
        match after {
            After::Reply => {}
            After::Cut => cut(&self.connections).await,
            After::Late(delay) => tokio::time::sleep(delay).await,
        }
        result
    }
}

/// Chaîne SSH (`u32` de longueur puis octets) en tête de `data`.
fn ssh_string(data: &mut &[u8]) -> Option<Vec<u8>> {
    let len = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let value = data.get(4..4 + len)?.to_vec();
    *data = &data[4 + len..];
    Some(value)
}

fn two_paths(data: &[u8]) -> Result<(String, String), StatusCode> {
    let mut rest = data;
    let from = ssh_string(&mut rest).ok_or(StatusCode::BadMessage)?;
    let to = ssh_string(&mut rest).ok_or(StatusCode::BadMessage)?;
    Ok((String::from_utf8_lossy(&from).into_owned(), String::from_utf8_lossy(&to).into_owned()))
}

/// Applique propriétaire et droits demandés (chown d'un autre compte : refusé hors root).
fn apply_attrs(path: &Path, file: Option<&std::fs::File>, attrs: &FileAttributes) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if attrs.uid.is_some() || attrs.gid.is_some() {
            match file {
                Some(file) => std::os::unix::fs::fchown(file, attrs.uid, attrs.gid)?,
                None => std::os::unix::fs::chown(path, attrs.uid, attrs.gid)?,
            }
        }
        if let Some(mode) = attrs.permissions {
            let perms = std::fs::Permissions::from_mode(mode & 0o7777);
            match file {
                Some(file) => file.set_permissions(perms)?,
                None => std::fs::set_permissions(path, perms)?,
            }
        }
    }
    #[cfg(not(unix))]
    if let Some(mode) = attrs.permissions {
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_readonly(mode & 0o222 == 0);
        let _ = file;
        std::fs::set_permissions(path, perms)?;
    }
    Ok(())
}

fn key(handle: &SftpHandle) -> String {
    String::from_utf8_lossy(handle.as_bytes()).into_owned()
}

fn io_status(e: std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

impl russh_sftp::server::Handler for TestSftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _version: u32, _ext: HashMap<String, String>) -> Result<Version, Self::Error> {
        let mut version = Version::new();
        for (on, name) in [
            (self.options.posix_rename, extensions::POSIX_RENAME),
            (self.options.fsync, extensions::FSYNC),
            (self.options.hardlink, extensions::HARDLINK),
        ] {
            if on {
                version.extensions.insert(name.to_string(), "1".to_string());
            }
        }
        Ok(version)
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let path = if path == "." { self.home.clone() } else { path };
        Ok(Name { id, files: vec![File::dummy(path)] })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let meta = std::fs::metadata(&path).map_err(io_status)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&meta) })
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let meta = std::fs::symlink_metadata(&path).map_err(io_status)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&meta) })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
        match self.handles.get(&key(&handle)) {
            Some(OpenHandle::File(file, _)) => {
                let meta = file.metadata().map_err(io_status)?;
                Ok(Attrs { id, attrs: FileAttributes::from(&meta) })
            }
            _ => Err(StatusCode::Failure),
        }
    }

    async fn open(&mut self, id: u32, filename: String, flags: OpenFlags, attrs: FileAttributes) -> Result<SftpHandleReply, Self::Error> {
        let after = self.before(SftpOp::Open { path: filename.clone(), flags: flags.bits() }).await?;
        let mut options = std::fs::OpenOptions::new();
        options
            .read(flags.contains(OpenFlags::READ))
            .write(flags.contains(OpenFlags::WRITE) || flags.contains(OpenFlags::APPEND))
            .append(flags.contains(OpenFlags::APPEND))
            .truncate(flags.contains(OpenFlags::TRUNCATE));
        // Comme OpenSSH : `EXCLUDE` crée sans jamais ouvrir un fichier existant (échec générique).
        if flags.contains(OpenFlags::CREATE) {
            if flags.contains(OpenFlags::EXCLUDE) {
                options.create_new(true);
            } else {
                options.create(true);
            }
            #[cfg(unix)]
            if let Some(mode) = attrs.permissions {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(mode & 0o7777);
            }
        }
        #[cfg(not(unix))]
        let _ = &attrs;
        let result = options.open(&filename).map_err(io_status).map(|file| {
            let handle = self.insert(OpenHandle::File(file, filename.clone()));
            SftpHandleReply { id, handle: handle.into() }
        });
        self.after(after, result).await
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
        let path = self.file_path(&handle).ok_or(StatusCode::Failure)?;
        let after = self.before(SftpOp::Read { path, offset, len }).await?;
        let Some(OpenHandle::File(file, _)) = self.handles.get_mut(&key(&handle)) else {
            return Err(StatusCode::Failure);
        };
        file.seek(SeekFrom::Start(offset)).map_err(io_status)?;
        let mut data = vec![0u8; len as usize];
        let n = file.read(&mut data).map_err(io_status)?;
        if n == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(n);
        self.after(after, Ok(Data { id, data })).await
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, Self::Error> {
        let path = self.file_path(&handle).ok_or(StatusCode::Failure)?;
        let after = self.before(SftpOp::Write { path, offset, len: data.len() }).await?;
        let Some(OpenHandle::File(file, _)) = self.handles.get_mut(&key(&handle)) else {
            return Err(StatusCode::Failure);
        };
        let result = file
            .seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(&data))
            .map_err(io_status)
            .map(|_| ok(id));
        self.after(after, result).await
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        let after = match self.file_path(&handle) {
            Some(path) => self.before(SftpOp::Close { path }).await?,
            None => After::Reply,
        };
        self.handles.remove(&key(&handle));
        self.after(after, Ok(ok(id))).await
    }

    async fn setstat(&mut self, id: u32, path: String, attrs: FileAttributes) -> Result<Status, Self::Error> {
        let after = self.before(SftpOp::SetStat { path: path.clone() }).await?;
        let result = apply_attrs(Path::new(&path), None, &attrs).map_err(io_status).map(|_| ok(id));
        self.after(after, result).await
    }

    async fn fsetstat(&mut self, id: u32, handle: SftpHandle, attrs: FileAttributes) -> Result<Status, Self::Error> {
        let path = self.file_path(&handle).ok_or(StatusCode::Failure)?;
        let after = self.before(SftpOp::SetStat { path: path.clone() }).await?;
        let Some(OpenHandle::File(file, _)) = self.handles.get(&key(&handle)) else {
            return Err(StatusCode::Failure);
        };
        let result = apply_attrs(Path::new(&path), Some(file), &attrs).map_err(io_status).map(|_| ok(id));
        self.after(after, result).await
    }

    async fn remove(&mut self, id: u32, filename: String) -> Result<Status, Self::Error> {
        let after = self.before(SftpOp::Remove { path: filename.clone() }).await?;
        let result = std::fs::remove_file(&filename).map_err(io_status).map(|_| ok(id));
        self.after(after, result).await
    }

    /// Comme OpenSSH (lien puis suppression) : n'écrase jamais une cible existante.
    async fn rename(&mut self, id: u32, oldpath: String, newpath: String) -> Result<Status, Self::Error> {
        let after = self.before(SftpOp::Rename { from: oldpath.clone(), to: newpath.clone() }).await?;
        let result = if std::fs::symlink_metadata(&newpath).is_ok() {
            Err(StatusCode::Failure)
        } else {
            std::fs::rename(&oldpath, &newpath).map_err(io_status).map(|_| ok(id))
        };
        self.after(after, result).await
    }

    async fn readlink(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let target = std::fs::read_link(&path).map_err(io_status)?;
        Ok(Name { id, files: vec![File::dummy(posix(&target))] })
    }

    async fn extended(&mut self, id: u32, request: String, data: Vec<u8>) -> Result<Packet, Self::Error> {
        match request.as_str() {
            extensions::POSIX_RENAME if self.options.posix_rename => {
                let (from, to) = two_paths(&data)?;
                let after = self.before(SftpOp::PosixRename { from: from.clone(), to: to.clone() }).await?;
                let result = std::fs::rename(&from, &to).map_err(io_status).map(|_| Packet::Status(ok(id)));
                self.after(after, result).await
            }
            extensions::HARDLINK if self.options.hardlink => {
                let (from, to) = two_paths(&data)?;
                let after = self.before(SftpOp::Hardlink { from: from.clone(), to: to.clone() }).await?;
                let result = std::fs::hard_link(&from, &to).map_err(io_status).map(|_| Packet::Status(ok(id)));
                self.after(after, result).await
            }
            extensions::FSYNC if self.options.fsync => {
                let mut rest = &data[..];
                let handle = ssh_string(&mut rest).ok_or(StatusCode::BadMessage)?;
                let handle = String::from_utf8_lossy(&handle).into_owned();
                let Some(OpenHandle::File(_, path)) = self.handles.get(&handle) else {
                    return Err(StatusCode::Failure);
                };
                let after = self.before(SftpOp::Fsync { path: path.clone() }).await?;
                let Some(OpenHandle::File(file, _)) = self.handles.get(&handle) else {
                    return Err(StatusCode::Failure);
                };
                let result = file.sync_all().map_err(io_status).map(|_| Packet::Status(ok(id)));
                self.after(after, result).await
            }
            _ => Err(StatusCode::OpUnsupported),
        }
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<SftpHandleReply, Self::Error> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&path).map_err(io_status)? {
            let entry = entry.map_err(io_status)?;
            let meta = entry.metadata().map_err(io_status)?;
            files.push(File::new(entry.file_name().to_string_lossy().into_owned(), FileAttributes::from(&meta)));
        }
        let handle = self.insert(OpenHandle::Dir(Some(files)));
        Ok(SftpHandleReply { id, handle: handle.into() })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        match self.handles.get_mut(&key(&handle)) {
            Some(OpenHandle::Dir(files)) => match files.take() {
                Some(files) => Ok(Name { id, files }),
                None => Err(StatusCode::Eof),
            },
            _ => Err(StatusCode::Failure),
        }
    }
}

pub struct TestServer {
    pub addr: SocketAddr,
    pub host_key: PublicKey,
    connections: Connections,
    pub log: Log,
    _accept: JoinHandle<()>,
}

impl TestServer {
    /// Serveur dont le SFTP se comporte comme OpenSSH (voir `SftpOptions::default`).
    pub async fn start(behavior: Behavior, key: PrivateKey) -> Self {
        Self::start_with(behavior, key, SftpOptions::default()).await
    }

    /// Serveur avec extensions SFTP et pannes choisies.
    pub async fn start_with(behavior: Behavior, key: PrivateKey, sftp: SftpOptions) -> Self {
        // Le serveur écoute en interne ; les clients passent par un relais TCP
        // que l'on peut couper pour simuler une panne réseau.
        let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let inner_addr = inner.local_addr().unwrap();
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = proxy.local_addr().unwrap();
        let host_key = key.public_key().clone();
        let config = Arc::new(server::Config {
            keys: vec![key],
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::ZERO),
            inactivity_timeout: None,
            ..Default::default()
        });
        let log = behavior.log.clone();
        let connections: Connections = Arc::default();
        let relays = connections.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((socket, _)) = inner.accept().await {
                let handler = Conn {
                    behavior: behavior.clone(),
                    sftp: sftp.clone(),
                    connections: relays.clone(),
                    channels: HashMap::new(),
                    ptys: Vec::new(),
                    kills: HashMap::new(),
                };
                let config = config.clone();
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        let tasks = connections.clone();
        let accept = tokio::spawn(async move {
            let _server = server_task;
            while let Ok((mut client, _)) = proxy.accept().await {
                let Ok(mut upstream) = tokio::net::TcpStream::connect(inner_addr).await else {
                    continue;
                };
                let task = tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
                tasks.lock().unwrap().push(task);
            }
        });
        Self { addr, host_key, connections, log, _accept: accept }
    }

    /// Coupe brutalement toutes les connexions (panne réseau simulée).
    pub fn kill_connections(&self) {
        for task in self.connections.lock().unwrap().drain(..) {
            task.abort();
        }
    }
}

