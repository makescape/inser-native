//! Terminal distant : un canal avec pseudo-terminal, qui lance le shell de
//! connexion de l'utilisateur.

use std::sync::Arc;

use async_trait::async_trait;
use russh::client::Msg;
use russh::{ChannelMsg, ChannelWriteHalf};

use super::quote::{is_env_name, quote};
use super::Session;
use crate::tr_format;
use crate::backend::{BackendError, Pty, PtyOptions, PtySink, Result};

pub(super) struct SshPty {
    shell: String,
    writer: Arc<ChannelWriteHalf<Msg>>,
    runtime: tokio::runtime::Handle,
}

fn dims(cols: u16, rows: u16) -> (u32, u32) {
    (u32::from(cols.max(1)), u32::from(rows.max(1)))
}

/// Commande lancée dans le pseudo-terminal : aller dans `cwd`, puis remplacer
/// le shell de la commande par le shell interactif voulu.
pub(super) fn command(options: &PtyOptions) -> Result<String> {
    let mut out = String::new();
    if let Some(cwd) = &options.cwd {
        out.push_str(&format!("cd -- {} || exit 1; ", quote(&cwd.to_string_lossy())));
    }
    let mut env = vec![
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "inser".to_string()),
    ];
    env.extend(options.env.iter().cloned());
    for (name, value) in &env {
        if !is_env_name(name) {
            return Err(BackendError::Other(tr_format!("Invalid variable name: {name}", "nom de variable invalide : {name}")));
        }
        out.push_str(&format!("{name}={} ", quote(value)));
    }
    match &options.shell {
        Some(shell) => {
            out.push_str("exec ");
            out.push_str(&quote(shell));
            for arg in &options.args {
                out.push(' ');
                out.push_str(&quote(arg));
            }
        }
        // Shell de connexion, en mode connexion (profils chargés comme avec `ssh`).
        None => out.push_str("exec \"${SHELL:-/bin/sh}\" -l"),
    }
    Ok(out)
}

pub(super) async fn spawn(
    session: &Arc<Session>,
    options: &PtyOptions,
    sink: Arc<dyn PtySink>,
) -> Result<SshPty> {
    if let Some(cwd) = &options.cwd {
        let dir = cwd.to_string_lossy().into_owned();
        let is_dir = session
            .sftp
            .metadata(dir.clone())
            .await
            .map(|m| m.file_type().is_dir())
            .map_err(|e| session.sftp_error(&dir, e))?;
        if !is_dir {
            return Err(BackendError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                tr_format!("Folder not found: {dir}", "dossier introuvable : {dir}"),
            )));
        }
    }
    let command = command(options)?;
    let channel = session.open_channel().await?;
    let (cols, rows) = dims(options.cols, options.rows);
    channel
        .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
        .await
        .map_err(|e| session.channel_error(e))?;
    channel
        .exec(true, command)
        .await
        .map_err(|e| session.channel_error(e))?;
    let (mut reader, writer) = channel.split();
    session.runtime.spawn(async move {
        let mut code = None;
        while let Some(message) = reader.wait().await {
            match message {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => sink.output(&data),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status as i32),
                ChannelMsg::ExitSignal { .. } => code = None,
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        sink.exit(code);
    });
    let shell = match &options.shell {
        Some(shell) => shell.rsplit('/').next().unwrap_or(shell).to_string(),
        None => session.shell.get().cloned().unwrap_or_else(|| "sh".into()),
    };
    Ok(SshPty {
        shell,
        writer: Arc::new(writer),
        runtime: session.runtime.clone(),
    })
}

#[async_trait]
impl Pty for SshPty {
    fn shell_name(&self) -> String {
        self.shell.clone()
    }

    async fn write(&self, data: &[u8]) -> Result<()> {
        self.writer
            .data(data)
            .await
            .map_err(|e| BackendError::Other(tr_format!("Terminal: {e}", "terminal : {e}")))
    }

    async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let (cols, rows) = dims(cols, rows);
        self.writer
            .window_change(cols, rows, 0, 0)
            .await
            .map_err(|e| BackendError::Other(tr_format!("Terminal: {e}", "terminal : {e}")))
    }

    async fn kill(&self) -> Result<()> {
        // Fermer le canal : le serveur envoie SIGHUP au shell.
        let _ = self.writer.close().await;
        Ok(())
    }
}

impl Drop for SshPty {
    fn drop(&mut self) {
        let writer = self.writer.clone();
        self.runtime.spawn(async move {
            let _ = writer.close().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn pty_command_quotes_cwd_and_env() {
        let options = PtyOptions {
            cwd: Some(PathBuf::from("/srv/my app")),
            cols: 80,
            rows: 24,
            ..PtyOptions::default()
        };
        assert_eq!(
            command(&options).unwrap(),
            "cd -- '/srv/my app' || exit 1; COLORTERM=truecolor TERM_PROGRAM=inser exec \"${SHELL:-/bin/sh}\" -l"
        );
        let custom = PtyOptions {
            shell: Some("/bin/bash".into()),
            args: vec!["--norc".into()],
            env: vec![("BAD NAME".into(), "x".into())],
            ..PtyOptions::default()
        };
        assert!(command(&custom).is_err());
        let custom = PtyOptions {
            shell: Some("/bin/bash".into()),
            args: vec!["--norc".into()],
            ..PtyOptions::default()
        };
        assert!(command(&custom).unwrap().ends_with("exec /bin/bash --norc"));
    }
}
