//! Processus distant qui vit longtemps (serveur de langage) : un canal
//! « exec » ouvert pour toute sa durée, entrée et sorties en flux.
//!
//! Ce canal n'est pas compté dans la limite des commandes courtes : un
//! serveur de langage ne doit pas bloquer git ou la recherche.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use russh::client::Msg;
use russh::{ChannelMsg, ChannelWriteHalf};
use tokio::sync::{Mutex, Notify};
use tokio::time::Instant;

use super::quote::{exec_command, sh_script};
use super::Session;
use crate::tr_format;
use crate::backend::{
    BackendError, CancelToken, ExecRequest, Process, ProcessRequest, ProcessSink, Result,
};

/// Repère des lignes utiles : les profils et les shells interactifs peuvent
/// écrire n'importe quoi sur la sortie (bannières, avertissements, titres).
const WHICH_MARK: &str = "@@inser-which@@";

/// Recherche d'un programme, `$1`, en trois temps :
/// 1. `command -v` (PATH des commandes non interactives) ;
/// 2. un shell de connexion (`-l` : PATH complété par les profils, ex.
///    `~/.cargo/bin` ajouté dans `~/.profile`) ;
/// 3. un shell interactif (`-i` : `~/.bashrc`, `~/.zshrc`, où nvm, fnm, asdf
///    ou pyenv complètent le PATH), borné par `timeout` s'il existe.
///
/// Les shells 2 et 3 sont celui de l'utilisateur s'il est compatible POSIX,
/// sinon `bash`. Chaque réponse est une ligne `<repère> <voie> <chemin>` ; le
/// PATH non interactif (`base`) est donné avant les étapes 2 et 3.
const WHICH_SCRIPT: &str = r#"M='@@inser-which@@'
p=$(command -v "$1" 2>/dev/null) && [ -n "$p" ] && { printf '%s direct %s\n' "$M" "$p"; exit 0; }
printf '%s base %s\n' "$M" "$PATH"
probe='p=$(command -v "$1" 2>/dev/null) && case $p in /*) [ -x "$p" ] && printf "\n%s %s %s\n" "$2" "$3" "$p";; *) false;; esac'
s=${SHELL:-/bin/sh}
case ${s##*/} in
  sh|bash|zsh|ksh|mksh|dash|ash|yash) ;;
  *) s=$(command -v bash 2>/dev/null) || exit 1 ;;
esac
"$s" -lc "$probe" sh "$1" "$M" login </dev/null 2>/dev/null && exit 0
t=
command -v timeout >/dev/null 2>&1 && t='timeout 10'
$t "$s" -ic "$probe" sh "$1" "$M" interactive </dev/null 2>/dev/null && exit 0
exit 1"#;

/// Comment un programme distant a été trouvé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Via {
    Direct,
    Login,
    Interactive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Which {
    pub path: String,
    pub via: Via,
    /// PATH des commandes non interactives, s'il a été relevé.
    pub base_path: Option<String>,
}

/// Lit la sortie de `WHICH_SCRIPT` : seules comptent les lignes portant le
/// repère, où qu'il soit dans la ligne (une bannière sans fin de ligne peut
/// le précéder) ; la dernière réponse l'emporte.
pub(super) fn parse_which(text: &str) -> Option<Which> {
    let mut found = None;
    let mut base_path = None;
    for line in text.lines() {
        let Some(at) = line.rfind(WHICH_MARK) else { continue };
        let rest = &line[at + WHICH_MARK.len()..];
        let Some(rest) = rest.strip_prefix(' ') else { continue };
        let (kind, value) = rest.split_once(' ').unwrap_or((rest, ""));
        let value = value.trim_end_matches(['\r', '\n']);
        let via = match kind {
            "direct" => Via::Direct,
            "login" => Via::Login,
            "interactive" => Via::Interactive,
            "base" => {
                base_path = Some(value.to_string());
                continue;
            }
            _ => continue,
        };
        if !value.is_empty() {
            found = Some((value.to_string(), via));
        }
    }
    found.map(|(path, via)| Which { path, via, base_path })
}

/// PATH de secours si le PATH non interactif n'a pas été relevé.
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// Variables pour lancer un programme trouvé : hors du PATH non interactif,
/// son dossier passe en tête du PATH, pour que ses voisins (`node` pour un
/// script `#!/usr/bin/env node` de nvm, `cargo` pour rust-analyzer) soient
/// trouvés aussi.
pub(super) fn launch_env(which: &Which) -> Vec<(String, String)> {
    if which.via == Via::Direct {
        return Vec::new();
    }
    let dir = match which.path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((dir, _)) => dir,
        None => return Vec::new(),
    };
    let base = which
        .base_path
        .as_deref()
        .filter(|p| !p.is_empty())
        .unwrap_or(DEFAULT_PATH);
    vec![("PATH".to_string(), format!("{dir}:{base}"))]
}

pub(super) async fn locate(session: &Session, program: &str) -> Result<Option<Which>> {
    if program.is_empty() || program.starts_with('-') {
        return Ok(None);
    }
    let command = sh_script(WHICH_SCRIPT, &[program])?;
    let mut out = Vec::new();
    let result = session
        .run(
            command,
            None,
            &CancelToken::default(),
            Some(Duration::from_secs(20)),
            &mut |data| {
                out.extend_from_slice(data);
                true
            },
        )
        .await?;
    if result.code != Some(0) {
        return Ok(None);
    }
    Ok(parse_which(&String::from_utf8_lossy(&out)))
}

pub(super) async fn which(session: &Session, program: &str) -> Result<Option<String>> {
    Ok(locate(session, program).await?.map(|w| w.path))
}

pub(super) struct SshProcess {
    writer: Arc<ChannelWriteHalf<Msg>>,
    /// Un bloc écrit d'un seul tenant, même avec des appels concurrents.
    lock: Mutex<()>,
    killed: Arc<Notify>,
    runtime: tokio::runtime::Handle,
}

/// Attente de la fermeture du canal après une mise à mort.
const KILL_GRACE: Duration = Duration::from_secs(2);

pub(super) async fn spawn(
    session: &Arc<Session>,
    request: &ProcessRequest,
    sink: Arc<dyn ProcessSink>,
) -> Result<SshProcess> {
    let dir = request.cwd.to_string_lossy().into_owned();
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
    // Vérifié d'abord : sinon l'absence ne se verrait qu'au code 127, après coup.
    if which(session, &request.program).await?.is_none() {
        return Err(BackendError::ProgramNotFound(request.program.clone()));
    }
    let exec = ExecRequest {
        program: request.program.clone(),
        args: request.args.clone(),
        cwd: request.cwd.clone(),
        env: request.env.clone(),
        ..ExecRequest::default()
    };
    let command = exec_command(&exec)?;
    let channel = session.open_channel().await?;
    channel
        .exec(true, command)
        .await
        .map_err(|e| session.channel_error(e))?;
    let (mut reader, writer) = channel.split();
    let killed = Arc::new(Notify::new());
    let watch = killed.clone();
    session.runtime.spawn(async move {
        let mut code = None;
        // Après une mise à mort, la fin du canal est attendue un temps borné :
        // tous les serveurs ne renvoient pas la fermeture.
        let mut deadline: Option<Instant> = None;
        loop {
            let message = match deadline {
                Some(at) => match tokio::time::timeout_at(at, reader.wait()).await {
                    Ok(message) => message,
                    Err(_) => break,
                },
                None => tokio::select! {
                    message = reader.wait() => message,
                    _ = watch.notified() => {
                        deadline = Some(Instant::now() + KILL_GRACE);
                        continue;
                    }
                },
            };
            match message {
                Some(ChannelMsg::Data { data }) => sink.stdout(&data),
                Some(ChannelMsg::ExtendedData { data, ext: 1 }) => sink.stderr(&data),
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status as i32),
                Some(ChannelMsg::ExitSignal { .. }) => code = None,
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            }
        }
        // Tué : pas de code de sortie, comme en local.
        sink.exit(if deadline.is_some() { None } else { code });
    });
    Ok(SshProcess {
        writer: Arc::new(writer),
        lock: Mutex::new(()),
        killed,
        runtime: session.runtime.clone(),
    })
}

fn failed(e: russh::Error) -> BackendError {
    BackendError::Other(tr_format!("Remote process: {e}", "processus distant : {e}"))
}

#[async_trait]
impl Process for SshProcess {
    async fn write(&self, data: &[u8]) -> Result<()> {
        let _guard = self.lock.lock().await;
        self.writer.data(data).await.map_err(failed)
    }

    async fn close_stdin(&self) -> Result<()> {
        let _guard = self.lock.lock().await;
        self.writer.eof().await.map_err(failed)
    }

    async fn kill(&self) -> Result<()> {
        // Le serveur relaie le signal (OpenSSH ≥ 7.9) ; fermer le canal ferme
        // aussi les tubes du programme.
        self.killed.notify_one();
        let _ = self.writer.signal(russh::Sig::KILL).await;
        let _ = self.writer.close().await;
        Ok(())
    }
}

impl Drop for SshProcess {
    fn drop(&mut self) {
        self.killed.notify_one();
        let writer = self.writer.clone();
        self.runtime.spawn(async move {
            let _ = writer.signal(russh::Sig::KILL).await;
            let _ = writer.close().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::backend::ssh::test_server::{posix, real_sh, shell_path};

    #[test]
    fn parse_which_ignores_noise_and_keeps_the_marked_answer() {
        // Réponse directe, après des lignes de profil.
        let out = "bonjour\n@@inser-which@@ direct /usr/bin/rust-analyzer\n";
        assert_eq!(
            parse_which(out),
            Some(Which { path: "/usr/bin/rust-analyzer".into(), via: Via::Direct, base_path: None })
        );
        // Shell interactif bavard : bannière sans fin de ligne collée au
        // repère, CRLF, avertissements après coup.
        let out = "@@inser-which@@ base /usr/bin:/bin\nBienvenue sur dev\r\n\x1b]0;titre\x07Last login: hier@@inser-which@@ interactive /home/u/.nvm/versions/node/v24/bin/yaml-language-server\r\nlogout\n";
        assert_eq!(
            parse_which(out),
            Some(Which {
                path: "/home/u/.nvm/versions/node/v24/bin/yaml-language-server".into(),
                via: Via::Interactive,
                base_path: Some("/usr/bin:/bin".into()),
            })
        );
        let out = "@@inser-which@@ base /usr/bin\n@@inser-which@@ login /home/u/.cargo/bin/rust-analyzer\n";
        assert_eq!(parse_which(out).unwrap().via, Via::Login);
        // Rien de marqué, réponse vide, voie inconnue : rien de trouvé.
        assert_eq!(parse_which("/usr/bin/gopls\n"), None);
        assert_eq!(parse_which("@@inser-which@@ base /usr/bin\n@@inser-which@@ interactive \n"), None);
        assert_eq!(parse_which("@@inser-which@@ alias ll\n"), None);
        assert_eq!(parse_which(""), None);
        // Le script et l'analyse partagent le même repère.
        assert!(WHICH_SCRIPT.contains(WHICH_MARK));
    }

    #[test]
    fn launch_env_puts_the_program_dir_first_unless_found_directly() {
        let which = |path: &str, via, base: Option<&str>| Which {
            path: path.into(),
            via,
            base_path: base.map(String::from),
        };
        assert!(launch_env(&which("/usr/bin/gopls", Via::Direct, None)).is_empty());
        assert_eq!(
            launch_env(&which("/home/u/.nvm/bin/x", Via::Interactive, Some("/usr/bin:/bin"))),
            vec![("PATH".to_string(), "/home/u/.nvm/bin:/usr/bin:/bin".to_string())]
        );
        assert_eq!(
            launch_env(&which("/home/u/.cargo/bin/ra", Via::Login, Some(""))),
            vec![("PATH".to_string(), format!("/home/u/.cargo/bin:{DEFAULT_PATH}"))]
        );
        assert_eq!(launch_env(&which("/x", Via::Login, None))[0].1, format!("/:{DEFAULT_PATH}"));
    }

    /// Chemin vu par le `sh` de test (`/c/…` pour le `sh` de Git sous Windows,
    /// dont le PATH est séparé par des `:`).
    fn sh_path(path: &Path) -> String {
        let posix = posix(path);
        let bytes = posix.as_bytes();
        if cfg!(windows) && bytes.len() > 2 && bytes[1] == b':' {
            format!("/{}{}", posix[..1].to_ascii_lowercase(), &posix[2..])
        } else {
            posix
        }
    }

    fn script(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    async fn run_sh(command: &str, shell: &str) -> (Option<i32>, String) {
        let out = tokio::process::Command::new(real_sh().unwrap())
            .arg("-c")
            .arg(command)
            .env("PATH", shell_path())
            .env("SHELL", shell)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Le vrai script, avec un faux shell de l'utilisateur : `-l` ajoute un
    /// dossier au PATH, `-i` un autre (comme nvm) en bavardant sur la sortie.
    #[tokio::test]
    async fn which_script_falls_back_to_login_then_interactive_shell() {
        if real_sh().is_none() {
            eprintln!("pas de sh : script de recherche non testé");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let login = dir.path().join("login").join("bin");
        let nvm = dir.path().join("nvm").join("bin");
        let shell = dir.path().join("shells").join("bash");
        script(
            &shell,
            &format!(
                "#!/bin/sh\nmode=$1; shift\ncase $mode in\n  -lc) echo 'profil bavard'; PATH=\"{}:$PATH\";;\n  -ic) echo 'Bienvenue'; printf 'bannière sans fin de ligne'; PATH=\"{}:$PATH\";;\nesac\nexport PATH\nexec sh -c \"$@\"\n",
                sh_path(&login),
                sh_path(&nvm)
            ),
        );
        script(&login.join("login-ls"), "#!/bin/sh\necho login\n");
        // Un serveur npm sous nvm : un script `env` qui a besoin de son
        // voisin `fakenode` dans le PATH.
        script(&nvm.join("nvm-ls"), "#!/usr/bin/env fakenode\n");
        script(&nvm.join("fakenode"), "#!/bin/sh\necho \"node:$*\"\n");
        let shell = sh_path(&shell);

        let find = |name: &str| {
            let command = sh_script(WHICH_SCRIPT, &[name]).unwrap();
            let shell = shell.clone();
            async move {
                let (code, out) = run_sh(&command, &shell).await;
                (code == Some(0)).then(|| parse_which(&out)).flatten()
            }
        };

        let direct = find("sh").await.expect("sh");
        assert_eq!(direct.via, Via::Direct);
        let login_ls = find("login-ls").await.expect("login-ls");
        assert_eq!(login_ls.via, Via::Login);
        assert!(login_ls.path.ends_with("/login/bin/login-ls"), "{}", login_ls.path);
        let nvm_ls = find("nvm-ls").await.expect("nvm-ls");
        assert_eq!(nvm_ls.via, Via::Interactive);
        assert!(nvm_ls.path.ends_with("/nvm/bin/nvm-ls"), "{}", nvm_ls.path);
        assert!(nvm_ls.base_path.as_deref().is_some_and(|p| !p.is_empty()));
        assert_eq!(find("inser-no-such-program-42").await, None);

        // Lancé par son chemin absolu avec le PATH complété : `env` trouve `fakenode`.
        let request = ExecRequest {
            program: nvm_ls.path.clone(),
            args: vec!["--stdio".into()],
            cwd: sh_path(dir.path()).into(),
            env: launch_env(&nvm_ls),
            ..ExecRequest::default()
        };
        let (code, out) = run_sh(&exec_command(&request).unwrap(), &shell).await;
        assert_eq!(code, Some(0), "{out}");
        assert!(out.starts_with("node:") && out.contains("--stdio"), "{out}");
    }
}
