//! Exécution des outils de plateforme (US26), derrière [`ToolRunner`].
//!
//! La présence d'un outil se vérifie par l'existence de son fichier, sans l'exécuter. Les
//! adaptateurs n'appellent l'exécuteur qu'à la demande de [`super::DeviceBench`], jamais au
//! démarrage d'Inser. `xcrun` n'est jamais appelé : sans outils de développement, il
//! proposerait leur installation ; `simctl` est cherché directement dans le dossier développeur.
//!
//! [`ProcessRunner`] lance de vrais processus (production) ; les tests utilisent un exécuteur
//! factice qui n'en lance aucun.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::io::AsyncReadExt as _;

use super::{DeviceError, Platform};

/// Sortie d'un outil : code de fin, sortie standard bornée, début de l'erreur standard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl ToolOutput {
    pub fn success(&self) -> bool {
        self.status == Some(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolFailure {
    NotFound,
    /// Délai dépassé : le processus est tué et sa fin attendue, son effet reste inconnu.
    Timeout,
    TooLarge,
    Io(String),
    /// Outil d'arrêt (`run_holding`) arrêté de force au délai, mais sa fin n'est pas constatée dans
    /// l'attente bornée : il peut vivre encore. Le détail porte l'erreur d'arrêt ou d'attente, vide
    /// sinon.
    NotEnded(String),
}

impl ToolFailure {
    pub fn into_error(self, platform: Platform, tool: &str) -> DeviceError {
        match self {
            Self::NotFound => DeviceError::ToolMissing { platform, tool: tool.into() },
            Self::Timeout => DeviceError::Timeout,
            Self::TooLarge => DeviceError::Failed(crate::i18n::tr("output too large", "sortie trop volumineuse").into()),
            Self::Io(detail) => DeviceError::Failed(excerpt(&detail)),
            Self::NotEnded(detail) => DeviceError::ToolNotEnded(excerpt(&detail)),
        }
    }
}

/// Bornes d'un appel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub timeout: Duration,
    pub max_stdout: usize,
}

impl Limits {
    pub const fn new(seconds: u64, max_stdout: usize) -> Self {
        Self { timeout: Duration::from_secs(seconds), max_stdout }
    }

    /// Ces bornes, délai ramené à ce qui reste avant `deadline` (sans échéance : inchangées).
    /// `Timeout` s'il ne reste rien : l'appel n'est pas lancé.
    pub fn until(self, deadline: Option<std::time::Instant>) -> Result<Self, DeviceError> {
        let Some(deadline) = deadline else { return Ok(self) };
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(DeviceError::Timeout);
        }
        Ok(Self { timeout: self.timeout.min(left), ..self })
    }
}

/// Le début lisible d'un message d'outil, sur une ligne, sans chemin personnel.
pub fn excerpt(text: &str) -> String {
    let home = dirs::home_dir().and_then(|h| h.to_str().map(str::to_owned)).filter(|h| h.len() > 1);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = match &home {
        Some(home) => line.replace(home.as_str(), "~"),
        None => line.to_owned(),
    };
    line.chars().take(160).collect()
}

pub trait ToolRunner: Send + Sync {
    /// Vrai si le fichier de l'outil existe (il n'est pas exécuté).
    fn exists(&self, program: &Path) -> bool;
    /// Exécute `program args` sans entrée standard, dans les bornes données.
    fn run(&self, program: &Path, args: &[String], limits: Limits) -> BoxFuture<'static, Result<ToolOutput, ToolFailure>>;
    /// Comme [`run`](Self::run), mais `stdin` (un duplicata du fichier verrouillé) devient l'entrée
    /// standard de l'outil. Réservé à l'outil d'arrêt d'« Éteindre » : au délai, arrêt forcé puis
    /// attente bornée de sa fin ([`STOP_TOOL_WAIT`]) ; fin non constatée, `NotEnded`.
    fn run_holding(&self, program: &Path, args: &[String], limits: Limits, stdin: std::fs::File) -> BoxFuture<'static, Result<ToolOutput, ToolFailure>>;
    /// Lance un processus qui survit à l'appel (l'émulateur Android), sans l'attendre.
    fn spawn_detached(&self, program: &Path, args: &[String]) -> Result<(), ToolFailure>;
}

/// L'exécuteur de production, sur le runtime d'inser-core.
pub struct ProcessRunner {
    runtime: tokio::runtime::Handle,
    /// L'attente de la fin de l'outil d'arrêt, après son arrêt forcé au délai.
    stop_wait: Duration,
    /// L'arrêt forcé de l'outil d'arrêt au délai (`SIGKILL`).
    force_stop: fn(&mut tokio::process::Child) -> std::io::Result<()>,
}

impl ProcessRunner {
    pub fn new(runtime: tokio::runtime::Handle) -> Self {
        Self { runtime, stop_wait: STOP_TOOL_WAIT, force_stop: tokio::process::Child::start_kill }
    }

    /// Tests : une attente réduite, et un arrêt forcé remplacé (un `SIGKILL` ne s'ignore pas ; un
    /// faux outil peut ignorer le signal envoyé à sa place).
    #[cfg(test)]
    pub(crate) fn with_force_stop(mut self, wait: Duration, force_stop: fn(&mut tokio::process::Child) -> std::io::Result<()>) -> Self {
        self.stop_wait = wait;
        self.force_stop = force_stop;
        self
    }

    /// Lance `program` et rend sa sortie. L'échéance est absolue, fixée à cet appel (pas au
    /// démarrage de la tâche).
    ///
    /// - Outil ordinaire (`stdin` absent) : délai dépassé, le processus est lâché et tué par
    ///   `kill_on_drop`, sans attendre sa fin (comme avant « Éteindre »).
    /// - Outil d'arrêt (`stdin`, le duplicata du verrou, devient son entrée standard) : délai
    ///   dépassé, arrêt forcé (`SIGKILL`), puis attente de sa fin bornée à `stop_wait`. Fin
    ///   constatée : `Timeout`. Sinon `NotEnded`, sans attendre davantage : l'outil, peut-être
    ///   vivant, garde sa copie du verrou ; il est récolté en arrière-plan s'il finit. Une erreur
    ///   d'arrêt ou d'attente est rapportée, jamais tue.
    fn launch(&self, program: &Path, args: &[String], limits: Limits, stdin: Option<std::fs::File>) -> BoxFuture<'static, Result<ToolOutput, ToolFailure>> {
        let holding = stdin.is_some();
        let mut command = tokio::process::Command::new(program);
        command.args(args).stdin(stdin.map_or_else(Stdio::null, Stdio::from)).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let deadline = tokio::time::Instant::now() + limits.timeout;
        let (force_stop, stop_wait) = (self.force_stop, self.stop_wait);
        let task = self.runtime.spawn(async move {
            let spawned = command.spawn();
            // La copie de l'entrée standard gardée par la commande est fermée aussitôt : seul
            // l'enfant la garde ensuite.
            drop(command);
            let mut child = spawned.map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { ToolFailure::NotFound } else { ToolFailure::Io(e.to_string()) })?;
            let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
            let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
                if holding {
                    end_after_stop(child, force_stop, stop_wait).await?;
                }
                return Err(ToolFailure::Io("pipes".into()));
            };
            let work = async {
                let (out, err) = tokio::join!(read_capped(stdout, limits.max_stdout), read_capped(stderr, 4096));
                let status = child.wait().await;
                (out, err, status)
            };
            let finished = tokio::time::timeout_at(deadline, work).await;
            let Ok((out, err, status)) = finished else {
                if holding {
                    end_after_stop(child, force_stop, stop_wait).await?;
                }
                // Outil ordinaire : lâché, tué par `kill_on_drop`, sans attendre sa fin.
                return Err(ToolFailure::Timeout);
            };
            let status = status.map_err(|e| ToolFailure::Io(e.to_string()))?;
            let (out, overflow) = out.map_err(|e| ToolFailure::Io(e.to_string()))?;
            let (err, _) = err.unwrap_or_default();
            if overflow {
                return Err(ToolFailure::TooLarge);
            }
            Ok(ToolOutput { status: status.code(), stdout: out, stderr: String::from_utf8_lossy(&err).into_owned() })
        });
        Box::pin(async move { task.await.unwrap_or_else(|e| Err(ToolFailure::Io(e.to_string()))) })
    }
}

/// L'outil d'arrêt, à son délai : arrêt forcé, puis attente de sa fin bornée à `wait`. `Ok` : fin
/// constatée, arrêt réussi. Une erreur d'arrêt suivie d'une fin constatée est rapportée (`Io`) ;
/// fin non constatée : `NotEnded`, avec l'erreur d'arrêt ou d'attente s'il y en a une, et
/// l'outil est récolté en arrière-plan s'il finit un jour.
async fn end_after_stop(mut child: tokio::process::Child, force_stop: fn(&mut tokio::process::Child) -> std::io::Result<()>, wait: Duration) -> Result<(), ToolFailure> {
    let stopped = force_stop(&mut child).map_err(|e| format!("kill: {e}"));
    let ended = tokio::time::timeout(wait, child.wait()).await;
    match (stopped, ended) {
        (Ok(()), Ok(Ok(_))) => Ok(()),
        (Err(stop), Ok(Ok(_))) => Err(ToolFailure::Io(stop)),
        (stopped, Ok(Err(e))) => Err(ToolFailure::NotEnded([stopped.err(), Some(format!("wait: {e}"))].into_iter().flatten().collect::<Vec<_>>().join("; "))),
        (stopped, Err(_)) => {
            // Récolté s'il finit ; aucun second arrêt n'est envoyé.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            Err(ToolFailure::NotEnded(stopped.err().unwrap_or_default()))
        }
    }
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(mut reader: R, cap: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut kept = Vec::new();
    let mut overflow = false;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok((kept, overflow));
        }
        let room = cap.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
        overflow |= n > room;
    }
}

impl ToolRunner for ProcessRunner {
    fn exists(&self, program: &Path) -> bool {
        program.is_file()
    }

    fn run(&self, program: &Path, args: &[String], limits: Limits) -> BoxFuture<'static, Result<ToolOutput, ToolFailure>> {
        self.launch(program, args, limits, None)
    }

    fn run_holding(&self, program: &Path, args: &[String], limits: Limits, stdin: std::fs::File) -> BoxFuture<'static, Result<ToolOutput, ToolFailure>> {
        self.launch(program, args, limits, Some(stdin))
    }

    fn spawn_detached(&self, program: &Path, args: &[String]) -> Result<(), ToolFailure> {
        let mut command = tokio::process::Command::new(program);
        command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(false);
        #[cfg(unix)]
        command.process_group(0);
        let _guard = self.runtime.enter();
        let mut child = command.spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { ToolFailure::NotFound } else { ToolFailure::Io(e.to_string()) })?;
        // Attendu en arrière-plan pour ne pas laisser de processus zombie à sa fin.
        self.runtime.spawn(async move {
            let _ = child.wait().await;
        });
        Ok(())
    }
}

/// L'attente bornée de la fin de l'outil d'arrêt après son arrêt forcé au délai.
pub const STOP_TOOL_WAIT: Duration = Duration::from_secs(10);

/// Une variable d'environnement, injectée pour les tests.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Où chercher `simctl`, sans exécuter `xcrun` ni `xcode-select`.
pub fn simctl_candidates(env: Env<'_>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = env("DEVELOPER_DIR").filter(|d| !d.is_empty()) {
        out.push(PathBuf::from(dir).join("usr/bin/simctl"));
    }
    out.push(PathBuf::from("/var/db/xcode_select_link/usr/bin/simctl"));
    out.push(PathBuf::from("/Applications/Xcode.app/Contents/Developer/usr/bin/simctl"));
    out
}

/// Les racines possibles du SDK Android, dans l'ordre de préférence.
pub fn android_sdk_candidates(env: Env<'_>, home: Option<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["ANDROID_HOME", "ANDROID_SDK_ROOT"].iter().filter_map(|k| env(k)).filter(|v| !v.is_empty()).map(PathBuf::from).collect();
    if let Some(home) = home {
        if cfg!(target_os = "macos") {
            out.push(home.join("Library/Android/sdk"));
        } else if cfg!(target_os = "linux") {
            out.push(home.join("Android/Sdk"));
        }
    }
    if cfg!(windows) {
        if let Some(local) = env("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            out.push(PathBuf::from(local).join("Android").join("Sdk"));
        }
    }
    out.dedup();
    out
}

/// Le premier candidat présent.
pub fn first_present(runner: &dyn ToolRunner, candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| runner.exists(p)).cloned()
}
