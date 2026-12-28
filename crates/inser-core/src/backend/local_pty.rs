//! Terminal local : `portable-pty` (ConPTY sous Windows).

use crate::tr_format;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use async_trait::async_trait;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

use super::{BackendError, Pty, PtyOptions, PtySink, Result};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod verified;

type Shared<T> = Arc<Mutex<Option<T>>>;

pub(super) struct LocalPty {
    pid: Option<u32>,
    shell: String,
    writer: Shared<Box<dyn Write + Send>>,
    master: Shared<Box<dyn MasterPty + Send>>,
    /// La poignée d'arrêt, retirée par `pty-waiter` avant la récolte du shell : une fois le shell
    /// récolté, son PID peut nommer un autre processus. Le verrou ordonne retrait et envoi : un
    /// signal parti avant le retrait atteint encore le shell (vivant ou zombie).
    killer: Shared<Killer>,
}

fn other(e: impl std::fmt::Display) -> BackendError {
    BackendError::Other(e.to_string())
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Cherche `name` dans les dossiers du PATH.
fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Shell par défaut : `pwsh.exe` s'il est installé, sinon `powershell.exe`
/// sous Windows ; ailleurs `$SHELL`, sinon `/bin/sh`.
pub(super) fn default_shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        let program = if find_in_path("pwsh.exe").is_some() {
            "pwsh.exe"
        } else {
            "powershell.exe"
        };
        (program.into(), vec!["-NoLogo".into()])
    } else {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        (shell, Vec::new())
    }
}

fn shell_name(program: &str) -> String {
    // Les deux séparateurs, quelle que soit la machine : un chemin Windows garde son sens
    // ailleurs (profil repris, hôte distant).
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    file.strip_suffix(".exe").unwrap_or(file).to_string()
}

fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

pub(super) fn spawn(options: &PtyOptions, sink: Arc<dyn PtySink>) -> Result<LocalPty> {
    spawn_with(options, sink, |killer| killer)
}

type Killer = Box<dyn ChildKiller + Send + Sync>;

/// `spawn`, avec la poignée d'arrêt passée par `wrap` (un compteur d'envois dans les tests).
fn spawn_with(options: &PtyOptions, sink: Arc<dyn PtySink>, wrap: impl FnOnce(Killer) -> Killer) -> Result<LocalPty> {
    let cwd = options.cwd.clone().or_else(home_dir);
    if let Some(cwd) = cwd.as_ref().filter(|c| !c.is_dir()) {
        return Err(BackendError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            tr_format!("Folder not found: {}", "dossier introuvable : {}", cwd.display()),
        )));
    }
    let (program, args) = match &options.shell {
        Some(shell) => (shell.clone(), options.args.clone()),
        None => default_shell(),
    };

    let pair = native_pty_system()
        .openpty(size(options.cols, options.rows))
        .map_err(other)?;
    let mut command = CommandBuilder::new(&program);
    command.args(&args);
    if let Some(cwd) = &cwd {
        command.cwd(cwd);
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "inser");
    for (key, value) in &options.env {
        command.env(key, value);
    }
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(|e| other(format!("{program} : {e}")))?;
    // Le côté esclave appartient désormais au shell.
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().map_err(other)?;
    let writer: Shared<Box<dyn Write + Send>> =
        Arc::new(Mutex::new(Some(pair.master.take_writer().map_err(other)?)));
    let pid = child.process_id().filter(|pid| *pid != 0);
    let killer: Shared<Killer> = Arc::new(Mutex::new(Some(wrap(child.clone_killer()))));
    let master: Shared<Box<dyn MasterPty + Send>> = Arc::new(Mutex::new(Some(pair.master)));

    let (drained_tx, drained_rx) = mpsc::channel::<()>();
    let output_sink = sink.clone();
    thread::Builder::new()
        .name("pty-reader".into())
        .spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => output_sink.output(&buf[..n]),
                }
            }
            let _ = drained_tx.send(());
        })
        .map_err(other)?;

    let (waiter_master, waiter_writer, waiter_killer) = (master.clone(), writer.clone(), killer.clone());
    thread::Builder::new()
        .name("pty-waiter".into())
        .spawn(move || {
            // macOS : la fin est attendue sans récolte, la poignée retirée, puis le shell récolté.
            #[cfg(target_os = "macos")]
            if let Some(pid) = pid {
                wait_exit_unreaped(pid);
                waiter_killer.lock().unwrap().take();
            }
            let code = child.wait().ok().map(|status| status.exit_code() as i32);
            // Ailleurs : retrait juste après la récolte (Windows : la poignée tient le processus).
            waiter_killer.lock().unwrap().take();
            // ConPTY ne ferme sa sortie qu'à la fermeture du pseudo-terminal :
            // on le ferme pour que le lecteur atteigne la fin.
            waiter_writer.lock().unwrap().take();
            waiter_master.lock().unwrap().take();
            let _ = drained_rx.recv_timeout(Duration::from_secs(2));
            sink.exit(code);
        })
        .map_err(other)?;

    Ok(LocalPty {
        pid,
        shell: shell_name(&program),
        writer,
        master,
        killer,
    })
}

/// Attend la fin de `pid`, enfant de ce processus, sans le récolter (`WNOWAIT`) : tant qu'il n'est
/// pas récolté, son PID reste le sien. Rend la main aussi si l'attente est impossible (enfant
/// déjà récolté ailleurs) : aucun signal ne doit alors partir.
#[cfg(target_os = "macos")]
fn wait_exit_unreaped(pid: u32) {
    loop {
        // SAFETY : `info` est un tampon à zéro de la taille attendue, rempli par le noyau.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let done = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if done == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
}

impl LocalPty {
    /// Signal au shell, seulement s'il n'a pas encore été récolté.
    fn signal(&self) {
        if let Some(killer) = self.killer.lock().unwrap().as_mut() {
            let _ = killer.kill();
        }
    }
}

#[async_trait]
impl Pty for LocalPty {
    fn local_process_id(&self) -> Option<u32> {
        self.pid
    }

    fn shell_name(&self) -> String {
        self.shell.clone()
    }

    async fn write(&self, data: &[u8]) -> Result<()> {
        let writer = self.writer.clone();
        let data = data.to_vec();
        // Écriture bloquante si le shell ne lit plus : hors du runtime async.
        tokio::task::spawn_blocking(move || {
            if let Some(writer) = writer.lock().unwrap().as_mut() {
                writer.write_all(&data)?;
                writer.flush()?;
            }
            Ok::<_, std::io::Error>(())
        })
        .await
        .map_err(other)??;
        Ok(())
    }

    async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        if let Some(master) = self.master.lock().unwrap().as_ref() {
            master.resize(size(cols, rows)).map_err(other)?;
        }
        Ok(())
    }

    async fn kill(&self) -> Result<()> {
        // Déjà terminé : rien à faire.
        self.signal();
        Ok(())
    }
}

impl Drop for LocalPty {
    fn drop(&mut self) {
        self.signal();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    #[derive(Default)]
    struct Collect {
        output: Mutex<Vec<u8>>,
        exit: Mutex<Option<Option<i32>>>,
    }

    impl PtySink for Collect {
        fn output(&self, data: &[u8]) {
            self.output.lock().unwrap().extend_from_slice(data);
        }
        fn exit(&self, code: Option<i32>) {
            *self.exit.lock().unwrap() = Some(code);
        }
    }

    impl Collect {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
        }

        fn wait_for(&self, needle: &str, timeout: Duration) -> bool {
            let start = Instant::now();
            while start.elapsed() < timeout {
                if self.text().contains(needle) {
                    return true;
                }
                thread::sleep(Duration::from_millis(50));
            }
            false
        }

        fn wait_exit(&self, timeout: Duration) -> Option<Option<i32>> {
            let start = Instant::now();
            while start.elapsed() < timeout {
                if let Some(code) = *self.exit.lock().unwrap() {
                    return Some(code);
                }
                thread::sleep(Duration::from_millis(50));
            }
            None
        }
    }

    /// ConPTY demande la position du curseur (`ESC[6n`) au démarrage et attend
    /// la réponse, que xterm.js donne d'office côté application.
    async fn answer_cursor_query(pty: &LocalPty, sink: &Collect) {
        if cfg!(windows) && sink.wait_for("[6n", Duration::from_secs(10)) {
            pty.write(b"[1;1R").await.unwrap();
        }
    }

    fn options(cwd: &Path) -> PtyOptions {
        let mut options = PtyOptions {
            cwd: Some(cwd.to_path_buf()),
            cols: 80,
            rows: 24,
            ..PtyOptions::default()
        };
        if cfg!(windows) {
            let (shell, mut args) = default_shell();
            args.push("-NoProfile".into());
            options.shell = Some(shell);
            options.args = args;
        } else {
            options.shell = Some("/bin/sh".into());
        }
        options
    }

    #[test]
    fn default_shell_is_found() {
        let (shell, _) = default_shell();
        if cfg!(windows) {
            assert!(shell == "pwsh.exe" || shell == "powershell.exe");
        } else {
            assert!(!shell.is_empty());
        }
        assert_eq!(
            shell_name("C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
            "pwsh"
        );
        assert_eq!(shell_name("/bin/bash"), "bash");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shell_round_trip_resize_and_kill() {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(Collect::default());
        let pty = spawn(&options(dir.path()), sink.clone()).unwrap();
        answer_cursor_query(&pty, &sink).await;

        #[cfg(target_os = "macos")]
        {
            let pid = pty.local_process_id().expect("processus du terminal local");
            assert_ne!(pid, std::process::id());
            assert!(crate::usage::processes().unwrap().iter().any(|p| p.pid == pid));
        }

        // La commande produit un texte qui n'apparaît pas dans son écho.
        let (command, expected) = if cfg!(windows) {
            ("Write-Output ('inser' + '-pty-ok')\r", "inser-pty-ok")
        } else {
            ("echo inser''-pty-ok\n", "inser-pty-ok")
        };
        pty.write(command.as_bytes()).await.unwrap();
        assert!(
            sink.wait_for(expected, Duration::from_secs(30)),
            "sortie : {}",
            sink.text()
        );

        // Le cwd est celui demandé.
        let marker = dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let pwd = if cfg!(windows) {
            "(Get-Location).Path\r"
        } else {
            "pwd\n"
        };
        pty.write(pwd.as_bytes()).await.unwrap();
        assert!(
            sink.wait_for(&marker, Duration::from_secs(15)),
            "sortie : {}",
            sink.text()
        );

        pty.resize(100, 30).await.unwrap();
        let query = if cfg!(windows) {
            "Write-Output ('cols=' + $Host.UI.RawUI.WindowSize.Width)\r"
        } else {
            // `stty` lit la taille du terminal sur son entrée. `tput cols`, lui, la lit sur sa
            // sortie : dans une substitution de commande (un tube), il rend la valeur par
            // défaut de terminfo (80) et ne voit jamais le redimensionnement.
            "echo cols=$(stty size | cut -d' ' -f2)\n"
        };
        pty.write(query.as_bytes()).await.unwrap();
        assert!(
            sink.wait_for("cols=100", Duration::from_secs(15)),
            "sortie : {}",
            sink.text()
        );

        pty.kill().await.unwrap();
        assert!(
            sink.wait_exit(Duration::from_secs(10)).is_some(),
            "pas de notification de fin"
        );
        // Écrire après la fin ne panique pas.
        let _ = pty.write(b"x").await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn exit_reports_code() {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(Collect::default());
        let pty = spawn(&options(dir.path()), sink.clone()).unwrap();
        answer_cursor_query(&pty, &sink).await;
        let command = if cfg!(windows) {
            "exit 7\r"
        } else {
            "exit 7\n"
        };
        pty.write(command.as_bytes()).await.unwrap();
        assert_eq!(sink.wait_exit(Duration::from_secs(30)), Some(Some(7)));
        drop(pty);
    }

    /// Compte les signaux demandés au shell ; ne les transmet que si `forward`.
    struct Counting {
        inner: Killer,
        sent: Arc<std::sync::atomic::AtomicUsize>,
        forward: bool,
    }

    impl std::fmt::Debug for Counting {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Counting")
        }
    }

    impl ChildKiller for Counting {
        fn kill(&mut self) -> std::io::Result<()> {
            self.sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.forward {
                self.inner.kill()
            } else {
                Ok(())
            }
        }

        fn clone_killer(&self) -> Killer {
            Box::new(Counting { inner: self.inner.clone_killer(), sent: self.sent.clone(), forward: self.forward })
        }
    }

    fn counted(dir: &Path, sink: Arc<Collect>, forward: bool) -> (LocalPty, Arc<std::sync::atomic::AtomicUsize>) {
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = sent.clone();
        let pty = spawn_with(&options(dir), sink, move |inner| Box::new(Counting { inner, sent: counter, forward })).unwrap();
        (pty, sent)
    }

    /// I83-A03 · une fois la fin rapportée par `pty-waiter`, le shell est récolté : son PID peut
    /// déjà nommer un autre processus. Ni `kill()` ni la destruction ne demandent plus de signal.
    /// Le compteur ne transmet rien : le rouge ne produit lui-même aucun signal périmé.
    #[tokio::test(flavor = "multi_thread")]
    async fn local_pty_sends_nothing_after_the_reported_exit() {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(Collect::default());
        let (pty, sent) = counted(dir.path(), sink.clone(), false);
        answer_cursor_query(&pty, &sink).await;
        let command = if cfg!(windows) { "exit 7\r" } else { "exit 7\n" };
        pty.write(command.as_bytes()).await.unwrap();
        assert_eq!(sink.wait_exit(Duration::from_secs(30)), Some(Some(7)));
        pty.kill().await.unwrap();
        assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 0, "kill() après la fin rapportée");
        drop(pty);
        assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 0, "destruction après la fin rapportée");
    }

    /// Un arrêt demandé avant la fin part aussitôt, une seule fois, et la fin suit.
    #[tokio::test(flavor = "multi_thread")]
    async fn local_pty_kill_before_the_exit_is_immediate() {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(Collect::default());
        let (pty, sent) = counted(dir.path(), sink.clone(), true);
        answer_cursor_query(&pty, &sink).await;
        assert_eq!(*sink.exit.lock().unwrap(), None, "le shell tourne encore");
        pty.kill().await.unwrap();
        assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(sink.wait_exit(Duration::from_secs(10)).is_some(), "pas de notification de fin");
        drop(pty);
        assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 1, "rien après la fin");
    }
}
