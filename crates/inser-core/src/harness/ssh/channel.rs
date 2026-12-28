use super::program::{Program, refusal};
use super::{ORCHARNESS_RPC, Report, Target, incompatible};
use crate::i18n::tr;
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

const PROGRAM: &str = include_str!("preflight.py");
const MAX_FRAME: usize = 16 * 1024 * 1024;
fn command(target: &Target) -> Result<Command, String> {
    target.validate()?;
    // Ce fil ne passe aucun port : ceux de l'alias sont écartés.
    let mut command = Command::from(Program::system()?.command(&["ClearAllForwardings=yes"]));
    command.kill_on_drop(true);
    // La commande distante est constante. Les champs saisis sont acheminés en JSON sur
    // l'entrée standard, sans interpolation dans le shell et hors de la liste des processus.
    let script = PROGRAM.replace('\'', "'\\''");
    command.arg("--").arg(&target.destination)
        .arg(format!("exec /usr/bin/python3 -I -B -S -c '{script}'"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(command)
}

fn unavailable() -> String {
    tr(
        "SSH connection failed. Check the trusted host key, public key access and Python 3 on Linux.",
        "Connexion SSH impossible. Vérifie la clé d’hôte connue, l’accès par clé publique et Python 3 sur Linux.",
    ).into()
}

fn diagnosis(text: &[u8]) -> String {
    match refusal(&String::from_utf8_lossy(text)) {
        Some(refusal) => refusal.explain().into(),
        None => unavailable(),
    }
}

fn rejected(reason: &str) -> String {
    match reason {
        "system" => tr(
            "Use a non-root Linux account with a private home and glibc 2.35 or later.",
            "Utilise un compte Linux non root avec un dossier personnel protégé et glibc 2.35 ou ultérieure.",
        ),
        "project" => tr(
            "Choose a writable Linux project without symbolic links, outside the package and profile.",
            "Choisis un dossier Linux modifiable, sans lien symbolique, hors du paquet et du profil.",
        ),
        "profile" => tr(
            "Check the owner, permissions and location of the Linux Orcharness profile.",
            "Vérifie le propriétaire, les droits et l’emplacement du profil Orcharness sur Linux.",
        ),
        "package" => tr(
            "Could not verify the Linux server package. Check its location, manifest fingerprint and files.",
            "Paquet serveur Linux non vérifié. Contrôle son emplacement, l’empreinte du manifeste et ses fichiers.",
        ),
        "version" => return incompatible(),
        _ => return unavailable(),
    }.into()
}

/// Un refus RPC ne se confond pas avec une coupure après l'écriture d'un ordre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Refused,
    Lost,
}

impl Failure {
    pub fn explain(self) -> String {
        match self {
            Self::Refused => tr(
                "The SSH server refused this request. Check the remote session and account.",
                "Le serveur SSH a refusé la demande. Vérifie la session et le compte distants.",
            ),
            Self::Lost => tr(
                "Lost the SSH connection. Reconnect to check the remote session before trying again.",
                "Liaison SSH perdue. Reconnecte-toi pour vérifier la session distante avant tout nouvel essai.",
            ),
        }.into()
    }
}

pub(super) struct Wire {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
    lost: bool,
}

async fn line<R: AsyncBufRead + Unpin>(read: &mut R, max: usize) -> Result<Value, Failure> {
    let mut bytes = vec![];
    let size = (&mut *read).take(max as u64 + 1).read_until(b'\n', &mut bytes).await.map_err(|_| Failure::Lost)?;
    if size > max || bytes.last() != Some(&b'\n') {
        return Err(Failure::Lost);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::Lost)
}

fn response(frame: Value, id: u64) -> Result<Option<Value>, Failure> {
    if frame.get("id").is_none() && frame["event"].is_object() {
        // Les événements d'autres tâches n'alimentent pas le fil. Le relevé suivant
        // relit le journal, y compris les événements survenus pendant une coupure.
        return Ok(None);
    }
    if frame["id"] != id || frame.get("event").is_some() {
        return Err(Failure::Lost);
    }
    if frame["error"].is_string() {
        return Err(Failure::Refused);
    }
    if !frame["error"].is_null() {
        return Err(Failure::Lost);
    }
    frame.get("result").cloned().map(Some).ok_or(Failure::Lost)
}

impl Wire {
    pub(super) async fn begin(target: &Target) -> Result<(Self, Report), String> {
        let mut child = command(target)?.spawn().map_err(|_| unavailable())?;
        let input = child.stdin.take().ok_or_else(unavailable)?;
        let output = BufReader::new(child.stdout.take().ok_or_else(unavailable)?);
        let mut errors = child.stderr.take().ok_or_else(unavailable)?;
        // Aucun chemin, message du fournisseur ou texte du serveur dans le journal local.
        let diagnostic = tokio::spawn(async move {
            let mut first = Vec::new();
            let _ = (&mut errors).take(16_384).read_to_end(&mut first).await;
            let _ = tokio::io::copy(&mut errors, &mut tokio::io::sink()).await;
            diagnosis(&first)
        });
        let mut wire = Self { child, input, output, next: 1, lost: false };
        let hello = json!({
            "project":target.project, "package":target.package, "kind":target.kind,
            "sha256":target.manifest_sha256.to_ascii_lowercase(), "rpc":ORCHARNESS_RPC,
        });
        let reply = timeout(Duration::from_secs(30), async {
            wire.write(hello).await?;
            line(&mut wire.output, 32_768).await
        }).await;
        let Ok(Ok(reply)) = reply else {
            let _ = wire.child.start_kill();
            return Err(timeout(Duration::from_secs(1), diagnostic).await.ok()
                .and_then(Result::ok).unwrap_or_else(unavailable));
        };
        if let Some(reason) = reply["refused"].as_str() {
            return Err(rejected(reason));
        }
        let info = serde_json::from_value(reply).map_err(|_| unavailable())?;
        Ok((wire, info))
    }

    pub(super) async fn attach(&mut self) -> Result<(), String> {
        timeout(Duration::from_secs(3), self.input.write_all(b"attach\n"))
            .await.map_err(|_| unavailable())?.map_err(|_| unavailable())
    }

    async fn write(&mut self, message: Value) -> Result<(), Failure> {
        let mut frame = serde_json::to_vec(&message).map_err(|_| Failure::Refused)?;
        frame.push(b'\n');
        self.input.write_all(&frame).await.map_err(|_| Failure::Lost)
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        if self.lost {
            return Err(Failure::Lost);
        }
        let id = self.next;
        self.next += 1;
        let delay = match method {
            "harness_start" | "harness_send" | "harness_resume_after_turn" => 90,
            "harness_account" | "harness_stop_turn" => 45,
            _ => 18,
        };
        let answer = timeout(Duration::from_secs(delay), async {
            self.write(json!({"id":id, "method":method, "params":params})).await?;
            loop {
                let frame = line(&mut self.output, MAX_FRAME).await?;
                if let Some(value) = response(frame, id)? {
                    return Ok(value);
                }
            }
        }).await.unwrap_or(Err(Failure::Lost));
        if matches!(answer, Err(Failure::Lost)) {
            self.lost = true;
            let _ = self.child.start_kill();
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use super::super::tests::target;

    #[cfg(unix)]
    #[test]
    fn only_a_fixed_command_reaches_the_remote_shell() {
        let t = target();
        let launch = command(&t).expect("SSH command");
        assert!(launch.as_std().get_envs().all(|(name, _)| {
            matches!(name.to_str(), Some("PATH" | "LC_ALL" | "HOME" | "USER" | "LOGNAME" | "SSH_AUTH_SOCK"))
        }));
        let args: Vec<_> = launch.as_std().get_args().filter_map(|s| s.to_str()).collect();
        for required in ["StrictHostKeyChecking=yes", "BatchMode=yes", "ControlPath=none", "ForwardAgent=no", "ClearAllForwardings=yes"] {
            assert!(args.contains(&required));
        }
        assert_eq!(args[args.len() - 2], t.destination);
        assert!(args.last().unwrap().starts_with("exec /usr/bin/python3 -I -B -S -c "));
        assert!(!args.last().unwrap().contains(&t.project));
        assert!(!args.last().unwrap().contains(&t.package));
    }

    #[test]
    fn ssh_responses_are_correlated_and_transport_loss_is_distinct_from_a_refusal() {
        assert_eq!(response(json!({"event":{"type":"entries"}}), 9), Ok(None));
        assert_eq!(response(json!({"id":9,"result":null}), 9), Ok(Some(Value::Null)));
        assert_eq!(response(json!({"id":9,"error":"private text"}), 9), Err(Failure::Refused));
        for frame in [json!({"id":8,"result":"unrelated"}), json!({"id":9}), json!({"result":"banner"})] {
            assert_eq!(response(frame, 9), Err(Failure::Lost));
        }
        assert!(!diagnosis(b"private host: Host key verification failed").contains("private"));
    }

    #[test]
    fn ssh_frames_are_bounded_and_complete() {
        futures::executor::block_on(async {
            let mut good = &b"{}\n[]\n"[..];
            assert_eq!(line(&mut good, 3).await, Ok(json!({})));
            assert_eq!(line(&mut good, 3).await, Ok(json!([])));
            for mut raw in [&b"{}"[..], &b"{} \n"[..], &b"banner\n"[..]] {
                assert_eq!(line(&mut raw, 3).await, Err(Failure::Lost));
            }
        });
    }
}
