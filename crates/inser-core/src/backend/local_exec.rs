//! `exec` local : un processus enfant, sans shell, sorties capturées.

use crate::tr_format;
use std::io;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{BackendError, CancelToken, ExecOutput, ExecRequest, Result};

/// Pas de fenêtre console pour les enfants d'une application graphique.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Intervalle de vérification de l'annulation et du délai.
const POLL: Duration = Duration::from_millis(25);
/// Après la fin (ou la mise à mort) du processus, temps laissé aux lectures :
/// un petit-enfant qui a hérité des tubes ne doit pas bloquer l'appelant.
const DRAIN_GRACE: Duration = Duration::from_secs(3);

fn read_all<R: AsyncRead + Unpin + Send + 'static>(reader: Option<R>) -> JoinHandle<Vec<u8>> {
    tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut reader) = reader {
            let _ = reader.read_to_end(&mut buf).await;
        }
        buf
    })
}

async fn collect(handle: JoinHandle<Vec<u8>>) -> Vec<u8> {
    match tokio::time::timeout(DRAIN_GRACE, handle).await {
        Ok(Ok(buf)) => buf,
        Ok(Err(_)) => Vec::new(),
        Err(_) => Vec::new(),
    }
}

pub(super) async fn exec(request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput> {
    // Vérifié d'abord : sinon un dossier absent passe pour un programme absent.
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
        .stdin(if request.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if request.clear_env {
        command.env_clear();
    }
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

    if let (Some(mut stdin), Some(data)) = (child.stdin.take(), request.stdin.clone()) {
        tokio::spawn(async move {
            // Un programme qui n'a pas tout lu ferme le tube : ce n'est pas une erreur ici.
            let _ = stdin.write_all(&data).await;
            let _ = stdin.shutdown().await;
        });
    }
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());

    let deadline = request.timeout.map(|t| Instant::now() + t);
    let mut output = ExecOutput::default();
    let status = loop {
        tokio::select! {
            status = child.wait() => break Some(status?),
            _ = tokio::time::sleep(POLL) => {
                if cancel.is_cancelled() {
                    output.cancelled = true;
                    break None;
                }
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    output.timed_out = true;
                    break None;
                }
            }
        }
    };
    if status.is_none() {
        let _ = child.kill().await;
    }

    output.code = status.and_then(|s| s.code());
    output.stdout = collect(stdout).await;
    output.stderr = collect(stderr).await;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Commande de shell système, pour les tests seulement.
    fn shell(cwd: &Path, script: &str) -> ExecRequest {
        #[cfg(windows)]
        let request = ExecRequest::new("cmd.exe", cwd).args(["/D", "/C", script]);
        #[cfg(not(windows))]
        let request = ExecRequest::new("sh", cwd).args(["-c", script]);
        request
    }

    #[tokio::test]
    async fn captures_stdout_stderr_and_code() {
        let dir = tempfile::tempdir().unwrap();
        let out = exec(&shell(dir.path(), "echo hello"), CancelToken::default())
            .await
            .unwrap();
        assert!(out.success());
        assert_eq!(out.stdout_text().trim(), "hello");
        assert!(out.stderr.is_empty());

        let out = exec(&shell(dir.path(), "echo oops 1>&2"), CancelToken::default())
            .await
            .unwrap();
        assert_eq!(out.stderr_text().trim(), "oops");
        assert!(out.stdout.is_empty());

        let out = exec(&shell(dir.path(), "exit 3"), CancelToken::default())
            .await
            .unwrap();
        assert_eq!(out.code, Some(3));
        assert!(!out.success());
    }

    #[tokio::test]
    async fn runs_in_cwd() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("marker-file.txt"), "x").unwrap();
        #[cfg(windows)]
        let script = "dir /b";
        #[cfg(not(windows))]
        let script = "ls";
        let out = exec(&shell(dir.path(), script), CancelToken::default())
            .await
            .unwrap();
        assert!(out.stdout_text().contains("marker-file.txt"));
    }

    #[tokio::test]
    async fn args_are_not_interpolated() {
        // Un argument avec espaces, guillemets et métacaractères arrive intact.
        let dir = tempfile::tempdir().unwrap();
        let tricky = "a b \"c\" $HOME %PATH% & | ; é";
        let out = exec(
            &ExecRequest::new("git", dir.path()).args([
                "-c",
                &format!("x.y={tricky}"),
                "config",
                "x.y",
            ]),
            CancelToken::default(),
        )
        .await;
        match out {
            Ok(out) => assert_eq!(out.stdout_text().trim_end_matches(['\r', '\n']), tricky),
            // Sans git, le test n'a rien à vérifier.
            Err(BackendError::ProgramNotFound(_)) => {}
            Err(e) => panic!("{e}"),
        }
    }

    #[tokio::test]
    async fn feeds_stdin() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let script = "more";
        #[cfg(not(windows))]
        let script = "cat";
        let mut request = shell(dir.path(), script);
        request.stdin = Some(b"from stdin\n".to_vec());
        let out = exec(&request, CancelToken::default()).await.unwrap();
        assert_eq!(out.stdout_text().trim(), "from stdin");
    }

    #[tokio::test]
    async fn timeout_kills() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let script = "ping -n 30 127.0.0.1 >nul 2>&1";
        #[cfg(not(windows))]
        let script = "exec sleep 30";
        let mut request = shell(dir.path(), script);
        request.timeout = Some(Duration::from_millis(300));
        let started = std::time::Instant::now();
        let out = exec(&request, CancelToken::default()).await.unwrap();
        assert!(out.timed_out);
        assert_eq!(out.code, None);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn cancel_kills() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let script = "ping -n 30 127.0.0.1 >nul 2>&1";
        #[cfg(not(windows))]
        let script = "exec sleep 30";
        let cancel = CancelToken::default();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            trigger.cancel();
        });
        let out = exec(&shell(dir.path(), script), cancel).await.unwrap();
        assert!(out.cancelled);
    }

    #[tokio::test]
    async fn missing_program_and_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let err = exec(
            &ExecRequest::new("inser-no-such-program-42", dir.path()),
            CancelToken::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, BackendError::ProgramNotFound(_)), "{err:?}");

        let err = exec(
            &shell(&dir.path().join("nope"), "echo x"),
            CancelToken::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, BackendError::Io(_)));
    }
}
