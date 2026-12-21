//! `spawn_process` local : un processus enfant qui vit longtemps (serveur de
//! langage), sans shell, entrée et sorties en flux.
//!
//! Sous Windows, les serveurs installés par npm sont des scripts `.cmd` qui
//! lancent `node` : tuer le seul `cmd.exe` laisserait `node` orphelin, d'où
//! `taskkill /T` qui tue tout l'arbre.

use crate::i18n::tr;
use crate::tr_format;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, Notify};

use super::{BackendError, Process, ProcessRequest, ProcessSink, Result};

/// US20 : actions de projet (`.inser/actions.json`), validées puis supervisées sans shell.
pub mod project_actions;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Après la fin du processus, temps laissé aux lectures (un petit-enfant qui
/// a hérité des tubes ne doit pas retenir la notification de fin).
const DRAIN_GRACE: Duration = Duration::from_secs(2);

/// Extensions exécutables de Windows (PATHEXT), en minuscules, avec le point.
#[cfg(windows)]
fn path_exts() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    raw.split(';')
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| e.starts_with('.') && e.len() > 1)
        .collect()
}

/// Candidats pour `name` dans un dossier. Sous Windows, seulement des noms
/// à extension exécutable : npm installe à côté de `x.cmd` un script `x`
/// sans extension, pour sh, que Windows ne sait pas lancer.
fn candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let exts = path_exts();
        let lower = name.to_ascii_lowercase();
        if exts.iter().any(|e| lower.ends_with(e.as_str())) {
            return vec![dir.join(name)];
        }
        exts.iter().map(|e| dir.join(format!("{name}{e}"))).collect()
    }
    #[cfg(not(windows))]
    {
        vec![dir.join(name)]
    }
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Cherche `program` dans `path` (valeur de la variable PATH).
pub(crate) fn which_in(program: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let as_path = Path::new(program);
    // Chemin explicite : vérifié tel quel (avec les extensions sous Windows).
    if as_path.is_absolute() || program.contains('/') || program.contains('\\') {
        let dir = as_path.parent()?;
        let name = as_path.file_name()?.to_str()?;
        return candidates(dir, name).into_iter().find(|c| is_executable(c));
    }
    let path = path?;
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| candidates(&dir, program))
        .find(|c| is_executable(c))
}

pub(super) fn which(program: &str) -> Option<PathBuf> {
    which_in(program, std::env::var_os("PATH").as_deref())
}

/// Tue `pid` et ses descendants (Windows) ; ailleurs, rien (le processus
/// lui-même est tué par l'appelant).
fn kill_tree_sync(pid: Option<u32>) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(windows))]
    let _ = pid;
}

async fn kill_tree(pid: Option<u32>) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .await;
    }
    #[cfg(not(windows))]
    let _ = pid;
}

fn pump<R, F>(reader: Option<R>, mut deliver: F) -> tokio::task::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    F: FnMut(&[u8]) + Send + 'static,
{
    tokio::spawn(async move {
        let Some(mut reader) = reader else { return };
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => deliver(&buf[..n]),
            }
        }
    })
}

pub(super) struct LocalProcess {
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    kill: Arc<Notify>,
    pid: Option<u32>,
    exited: Arc<AtomicBool>,
}

pub(super) fn spawn(request: &ProcessRequest, sink: Arc<dyn ProcessSink>) -> Result<LocalProcess> {
    if !request.cwd.is_dir() {
        return Err(BackendError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            tr_format!("Folder not found: {}", "dossier introuvable : {}", request.cwd.display()),
        )));
    }
    let mut command = Command::new(&request.program);
    command
        .args(&request.args)
        .current_dir(&request.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in &request.env {
        command.env(key, value);
    }
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);

    let mut child = command.spawn().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            BackendError::ProgramNotFound(request.program.clone())
        } else {
            BackendError::Io(e)
        }
    })?;
    let pid = child.id();
    let stdin = Arc::new(Mutex::new(child.stdin.take()));
    let out_sink = sink.clone();
    let out = pump(child.stdout.take(), move |data| out_sink.stdout(data));
    let err_sink = sink.clone();
    let err = pump(child.stderr.take(), move |data| err_sink.stderr(data));

    let kill = Arc::new(Notify::new());
    let exited = Arc::new(AtomicBool::new(false));
    let (task_kill, task_exited, task_stdin) = (kill.clone(), exited.clone(), stdin.clone());
    tokio::spawn(async move {
        let status = tokio::select! {
            status = child.wait() => status.ok(),
            _ = task_kill.notified() => {
                kill_tree(pid).await;
                let _ = child.kill().await;
                None
            }
        };
        task_exited.store(true, Ordering::SeqCst);
        task_stdin.lock().await.take();
        let _ = tokio::time::timeout(DRAIN_GRACE, out).await;
        let _ = tokio::time::timeout(DRAIN_GRACE, err).await;
        sink.exit(status.and_then(|s| s.code()));
    });

    Ok(LocalProcess {
        stdin,
        kill,
        pid,
        exited,
    })
}

#[async_trait]
impl Process for LocalProcess {
    async fn write(&self, data: &[u8]) -> Result<()> {
        let mut stdin = self.stdin.lock().await;
        let Some(pipe) = stdin.as_mut() else {
            return Err(BackendError::Other(tr("Process input closed", "entrée du processus fermée").into()));
        };
        pipe.write_all(data).await?;
        pipe.flush().await?;
        Ok(())
    }

    async fn close_stdin(&self) -> Result<()> {
        if let Some(mut pipe) = self.stdin.lock().await.take() {
            let _ = pipe.shutdown().await;
        }
        Ok(())
    }

    async fn kill(&self) -> Result<()> {
        self.kill.notify_one();
        Ok(())
    }
}

impl Drop for LocalProcess {
    fn drop(&mut self) {
        if !self.exited.load(Ordering::SeqCst) {
            // Hors runtime (fermeture de l'application) la tâche peut ne plus
            // tourner : l'arbre est tué ici, puis la tâche tue l'enfant direct.
            kill_tree_sync(self.pid);
        }
        self.kill.notify_one();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use std::time::Instant;

    /// Faux serveur de langage (exemple `fake_lsp`), construit par `cargo test`.
    pub(crate) fn fake_lsp() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let name = format!("fake_lsp{}", std::env::consts::EXE_SUFFIX);
        // `target/debug/deps/<test>` (disposition classique) ou
        // `target/debug/build/<paquet>/<empreinte>/<test>` (nouvelle disposition de
        // nightly) : les exemples sont dans `target/debug/examples`, un ancêtre.
        let find = || {
            exe.ancestors()
                .skip(1)
                .map(|dir| dir.join("examples").join(&name))
                .find(|path| path.is_file())
        };
        let path = find().or_else(|| {
            // `cargo test --lib` ne construit pas les exemples.
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let _ = std::process::Command::new(cargo)
                .args(["build", "--example", "fake_lsp"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status();
            find()
        });
        path.unwrap_or_else(|| panic!("exemple fake_lsp introuvable près de {}", exe.display()))
    }

    #[derive(Default)]
    pub(crate) struct Collect {
        pub stdout: StdMutex<Vec<u8>>,
        pub stderr: StdMutex<Vec<u8>>,
        pub exit: StdMutex<Option<Option<i32>>>,
        pub exits: StdMutex<usize>,
    }

    impl ProcessSink for Collect {
        fn stdout(&self, data: &[u8]) {
            self.stdout.lock().unwrap().extend_from_slice(data);
        }
        fn stderr(&self, data: &[u8]) {
            self.stderr.lock().unwrap().extend_from_slice(data);
        }
        fn exit(&self, code: Option<i32>) {
            *self.exit.lock().unwrap() = Some(code);
            *self.exits.lock().unwrap() += 1;
        }
    }

    impl Collect {
        pub fn out(&self) -> String {
            String::from_utf8_lossy(&self.stdout.lock().unwrap()).into_owned()
        }
        pub fn err(&self) -> String {
            String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned()
        }
        pub async fn wait_out(&self, needle: &str) -> bool {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(20) {
                if self.out().contains(needle) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            false
        }
        pub async fn wait_exit(&self) -> Option<Option<i32>> {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(20) {
                if let Some(code) = *self.exit.lock().unwrap() {
                    return Some(code);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            None
        }
    }

    fn echo_request(cwd: &Path, args: &[&str]) -> ProcessRequest {
        let mut request = ProcessRequest {
            program: fake_lsp().to_string_lossy().into_owned(),
            cwd: cwd.to_path_buf(),
            ..ProcessRequest::default()
        };
        request.args = std::iter::once("--echo")
            .chain(args.iter().copied())
            .map(String::from)
            .collect();
        request
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stdin_stdout_round_trip_stderr_and_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(Collect::default());
        let process = spawn(&echo_request(dir.path(), &["--code", "5"]), sink.clone()).unwrap();
        process.write(b"bonjour \xc3\xa9\n").await.unwrap();
        assert!(sink.wait_out("bonjour é\n").await, "sortie : {}", sink.out());
        // Deux écritures, deux lignes, dans l'ordre.
        process.write(b"un\n").await.unwrap();
        process.write(b"deux\n").await.unwrap();
        assert!(sink.wait_out("un\ndeux\n").await, "sortie : {}", sink.out());
        // Fin de l'entrée : le programme sort avec le code demandé.
        process.close_stdin().await.unwrap();
        assert_eq!(sink.wait_exit().await, Some(Some(5)));
        assert!(sink.err().contains("echo: fin"), "stderr : {}", sink.err());
        assert_eq!(*sink.exits.lock().unwrap(), 1);
        // Écrire après la fin : une erreur, pas une panique.
        assert!(process.write(b"x\n").await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn kill_and_drop_kill() {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(Collect::default());
        let process = spawn(&echo_request(dir.path(), &[]), sink.clone()).unwrap();
        process.write(b"vivant\n").await.unwrap();
        assert!(sink.wait_out("vivant").await);
        process.kill().await.unwrap();
        assert_eq!(sink.wait_exit().await, Some(None));

        let sink = Arc::new(Collect::default());
        let process = spawn(&echo_request(dir.path(), &[]), sink.clone()).unwrap();
        process.write(b"vivant\n").await.unwrap();
        assert!(sink.wait_out("vivant").await);
        drop(process);
        assert!(sink.wait_exit().await.is_some(), "lâcher la poignée doit tuer le processus");
    }

    #[tokio::test]
    async fn missing_program_and_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let request = ProcessRequest {
            program: "inser-no-such-program-42".into(),
            cwd: dir.path().to_path_buf(),
            ..ProcessRequest::default()
        };
        let err = spawn(&request, Arc::new(Collect::default())).err().unwrap();
        assert!(matches!(err, BackendError::ProgramNotFound(_)), "{err:?}");
        let request = ProcessRequest {
            program: "inser-no-such-program-42".into(),
            cwd: dir.path().join("nope"),
            ..ProcessRequest::default()
        };
        let err = spawn(&request, Arc::new(Collect::default())).err().unwrap();
        assert!(matches!(err, BackendError::Io(_)), "{err:?}");
    }

    #[test]
    fn which_finds_executables_and_windows_shims() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin dir é");
        std::fs::create_dir_all(&bin).unwrap();
        let path = std::env::join_paths([dir.path().join("vide"), bin.clone()]).unwrap();
        #[cfg(windows)]
        {
            // npm : `x` (script sh, ignoré) et `x.cmd` (retenu).
            std::fs::write(bin.join("fake-ls"), "#!/bin/sh\n").unwrap();
            std::fs::write(bin.join("fake-ls.cmd"), "@echo off\r\n").unwrap();
            let found = which_in("fake-ls", Some(&path)).unwrap();
            assert_eq!(found, bin.join("fake-ls.cmd"));
            // Extension déjà donnée : prise telle quelle.
            assert_eq!(which_in("fake-ls.cmd", Some(&path)).unwrap(), bin.join("fake-ls.cmd"));
            // Chemin explicite sans extension : complété.
            let explicit = bin.join("fake-ls").to_string_lossy().into_owned();
            assert_eq!(which_in(&explicit, None).unwrap(), bin.join("fake-ls.cmd"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = bin.join("fake-ls");
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(bin.join("not-exec"), "x").unwrap();
            assert_eq!(which_in("fake-ls", Some(&path)).unwrap(), file);
            assert!(which_in("not-exec", Some(&path)).is_none());
        }
        assert!(which_in("absent-ls", Some(&path)).is_none());
        assert!(which_in("", Some(&path)).is_none());
        assert!(which_in("fake-ls", None).is_none());
    }

    /// Un script `.cmd` (forme des serveurs installés par npm) se lance, avec
    /// des arguments qui contiennent espaces et caractères spéciaux.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn cmd_shim_runs_with_tricky_args() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("shim test.cmd");
        let target = fake_lsp();
        std::fs::write(&shim, format!("@echo off\r\n\"{}\" --echo %*\r\n", target.display())).unwrap();
        let sink = Arc::new(Collect::default());
        let request = ProcessRequest {
            program: shim.to_string_lossy().into_owned(),
            args: vec!["--code".into(), "9".into(), "--tag".into(), "a b & c".into()],
            cwd: dir.path().to_path_buf(),
            env: vec![("INSER_TEST".into(), "1".into())],
        };
        let process = spawn(&request, sink.clone()).unwrap();
        process.write(b"via cmd\n").await.unwrap();
        assert!(sink.wait_out("via cmd").await, "sortie : {} / {}", sink.out(), sink.err());
        process.close_stdin().await.unwrap();
        assert_eq!(sink.wait_exit().await, Some(Some(9)));
        assert!(sink.err().contains("tag=a b & c"), "stderr : {}", sink.err());
    }
}
