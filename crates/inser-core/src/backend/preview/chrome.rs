//! macOS : le processus `chrome-headless-shell` d'un onglet. Deux tubes privés deviennent ses
//! descripteurs 3 (commandes) et 4 (réponses) ; aucun port n'est ouvert, aucun autre client ne
//! peut s'y connecter. Le processus est chef de son propre groupe : l'arrêt ne vise que ce
//! groupe, tant que le processus n'est pas récolté (son numéro ne peut donc pas avoir été
//! réutilisé). Le serveur de développement n'en fait jamais partie.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::cdp::{pump, CdpCodec};
use super::launch::{launch_plan, EngineSource, TrustedExecutable, ENGINE_FILE_NAME};
use super::{EngineCapabilities, EngineCommand, EngineEvent, LaunchSpec, RenderEngine, RenderProcess};

const QUEUE: usize = 64;
/// Délai laissé au moteur pour se fermer avant l'arrêt forcé de son groupe.
const EXIT_GRACE: Duration = Duration::from_secs(3);

pub struct ChromeEngine {
    source: EngineSource,
}

impl ChromeEngine {
    pub fn new(source: EngineSource) -> Self {
        Self { source }
    }
}

#[async_trait]
impl RenderEngine for ChromeEngine {
    /// Garanties démontrées à chaque lancement : l'onglet ne devient prêt qu'après l'attache de
    /// sa propre cible, l'activation de la garde de navigation et le réglage de la taille.
    /// US24 : sélection et diagnostics annoncés, ouverts seulement après les sondes du protocole
    /// de chaque processus ([`super::cdp::PROOF_PROBES`]). US79 : relevé des champs annoncé ; une
    /// image arrive avec son relevé seulement si le processus a démontré le monde isolé
    /// (`Page.createIsolatedWorld`), sinon sa couverture reste incertaine.
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::full(ENGINE_FILE_NAME).with_proof(true, true).checked_at_launch().with_field_survey(true)
    }

    fn source(&self) -> Option<&EngineSource> {
        Some(&self.source)
    }

    async fn launch(&self, spec: LaunchSpec) -> Result<Box<dyn RenderProcess>, String> {
        self.source.checked(|exe| spawn(exe, &spec)).map_err(|e| e.text())?.map_err(|e| e.to_string())
    }
}

/// Un tube dont les deux bouts se ferment à tout `exec` (seuls 3 et 4 sont transmis).
fn private_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds: [libc::c_int; 2] = [0; 2];
    // SAFETY : `pipe` remplit un tableau de deux entiers que nous possédons.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY : descripteurs neufs, possédés par nous seuls.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in [read.as_raw_fd(), write.as_raw_fd()] {
        // SAFETY : `fd` est valide pendant l'appel.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((read, write))
}

fn spawn(exe: &TrustedExecutable, spec: &LaunchSpec) -> io::Result<Box<dyn RenderProcess>> {
    let plan = launch_plan(exe, &spec.profile, spec.viewport, &spec.reach);
    let (engine_in, commands_out) = private_pipe()?;
    let (events_in, engine_out) = private_pipe()?;
    let (child_in, child_out): (RawFd, RawFd) = (engine_in.as_raw_fd(), engine_out.as_raw_fd());
    let mut command = Command::new(&plan.program);
    command
        .args(&plan.args)
        .env_clear()
        .envs(plan.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(&plan.current_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0);
    let before_exec = exe.clone();
    let path = std::ffi::CString::new(exe.path().as_os_str().as_encoded_bytes())?;
    // SAFETY : entre fork et exec, seulement fcntl, dup2, close et lstat (sûrs pour les signaux).
    unsafe {
        command.pre_exec(move || {
            let a = libc::fcntl(child_in, libc::F_DUPFD, 10);
            let b = libc::fcntl(child_out, libc::F_DUPFD, 10);
            if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::close(a);
            libc::close(b);
            before_exec.check_before_exec(&path)
        });
    }
    let child = command.spawn()?;
    drop(engine_in);
    drop(engine_out);
    let writer = tokio::net::unix::pipe::Sender::from_owned_fd(commands_out)?;
    let reader = tokio::net::unix::pipe::Receiver::from_owned_fd(events_in)?;
    let (commands, inbox) = mpsc::channel(QUEUE);
    let (outbox, events) = mpsc::channel(QUEUE);
    let pump = tokio::spawn(pump(reader, writer, CdpCodec::new(spec.viewport), inbox, outbox));
    Ok(Box::new(ChromeProcess { executable: exe.clone(), commands: Some(commands), events, pump: Some(pump), child }))
}

struct ChromeProcess {
    executable: TrustedExecutable,
    commands: Option<mpsc::Sender<EngineCommand>>,
    events: mpsc::Receiver<EngineEvent>,
    pump: Option<JoinHandle<Result<(), String>>>,
    child: Child,
}

impl ChromeProcess {
    /// Arrêt forcé du groupe de ce seul processus, s'il n'est pas encore récolté.
    fn stop_group(&mut self) {
        if let (Ok(None), Some(pid)) = (self.child.try_wait(), self.child.id()) {
            if let Ok(pid) = libc::pid_t::try_from(pid) {
                // SAFETY : signal envoyé au groupe dont notre enfant, non récolté, est le chef.
                unsafe {
                    libc::killpg(pid, libc::SIGKILL);
                }
            }
        }
    }
}

#[async_trait]
impl RenderProcess for ChromeProcess {
    fn executable(&self) -> Option<&TrustedExecutable> {
        Some(&self.executable)
    }

    fn send(&mut self, command: EngineCommand) -> Result<(), String> {
        let Some(commands) = &self.commands else { return Err("engine closed".into()) };
        commands.try_send(command).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => "engine busy".to_string(),
            mpsc::error::TrySendError::Closed(_) => "engine closed".to_string(),
        })
    }

    async fn next_event(&mut self) -> Option<EngineEvent> {
        self.events.recv().await
    }

    async fn shutdown(mut self: Box<Self>) {
        // Lâcher la file fait demander `Browser.close` par la pompe.
        self.commands.take();
        if let Some(pump) = self.pump.take() {
            let abort = pump.abort_handle();
            if tokio::time::timeout(EXIT_GRACE, pump).await.is_err() {
                abort.abort();
            }
        }
        if tokio::time::timeout(EXIT_GRACE, self.child.wait()).await.is_err() {
            self.stop_group();
            let _ = self.child.wait().await;
        }
    }
}
