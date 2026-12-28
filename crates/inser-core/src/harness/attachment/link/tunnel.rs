//! Le tuyau vers un hôte situé sur **un autre ordinateur** : OpenSSH relie un socket privé d'ici au
//! socket privé de l'hôte.
//!
//! OpenSSH ne fait que transporter. L'identité, l'association, les droits et le retrait restent ceux de
//! [`super`] : TLS mutuel à clés épinglées, de bout en bout à travers le tuyau. Un accès SSH ne donne
//! aucun droit, et un code sans accès SSH n'atteint personne.
//!
//! - Aucun port n'est ouvert, ni ici, ni là-bas. Un alias qui en ouvre est refusé avant la connexion :
//!   OpenSSH ne sait pas écarter ses transferts en gardant le nôtre.
//! - Un seul processus par hôte, partagé par les appels et le suivi, relancé à l'appel suivant s'il
//!   est tombé. Un échec récent est rendu tel quel : un hôte absent ne ralentit pas les autres.
//! - Le processus finit avec Inser, même tué : un gardien `sh` attend la fin de son entrée standard.
//! - Ce que dit OpenSSH cite des machines, des comptes et des chemins. Il est lu en mémoire pour
//!   choisir un [`Trouble`], jamais journalisé ni montré.

use std::collections::BTreeMap;
use std::io::{self, Read as _};
use std::os::unix::fs::FileTypeExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::harness::private_files as files;
use crate::harness::ssh::program::{refusal, Program, Refusal};
use crate::i18n::tr;

/// De la résolution du nom au socket prêt.
const OPENING: Duration = Duration::from_secs(20);
/// Un échec vaut pour les appels qui suivent de près.
const PAUSE: Duration = Duration::from_secs(3);
/// `ssh` s'arrête sur demande ; passé ce délai, il est tué.
const ENDING: Duration = Duration::from_secs(2);
/// Le temps que le motif d'un refus arrive après la coupure.
const REASON: Duration = Duration::from_millis(400);
const STEP: Duration = Duration::from_millis(10);
/// Ce qui est gardé de ce que dit OpenSSH.
const SAID_MAX: usize = 16 * 1024;
/// Le socket d'ici, dans le dossier privé du profil.
const PREFIX: &str = "t-";

/// Lance `ssh`, attend sa fin, et l'arrête dès que l'entrée standard se ferme : Inser quitté ou tué.
const GUARDIAN: &str = r#"exec 3<&0
"$@" </dev/null 3<&- & s=$!
trap 'kill "$s" 2>/dev/null' TERM HUP INT
(read -r _ <&3; kill "$s" 2>/dev/null) & w=$!
exec 3<&-
wait "$s"; r=$?
while kill -0 "$s" 2>/dev/null; do wait "$s"; r=$?; done
kill "$w" 2>/dev/null
exit "$r""#;

const OPTIONS: &[&str] = &[
    // Les refus de transfert se disent à ce niveau.
    "LogLevel=INFO",
    "ServerAliveInterval=5",
    "ServerAliveCountMax=3",
    "ClearAllForwardings=no",
    "ExitOnForwardFailure=yes",
    "StreamLocalBindUnlink=yes",
    "StreamLocalBindMask=0177",
];

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Pourquoi l'autre ordinateur n'a pas été joint. Rien n'a été remis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// Pas d'OpenSSH ici, ou une configuration de recette refusée.
    Missing,
    HostKey,
    Login,
    /// Le serveur SSH dit qu'il interdit de relier un socket.
    Forbidden,
    /// SSH répond, pas Inser : accès fermé là-bas, ou transfert interdit. Le serveur OpenSSH répond la
    /// même chose dans les deux cas.
    Closed,
    /// L'alias ouvre aussi des ports.
    Ports,
    Network,
    /// Un chemin que `ssh -L` ne sait pas nommer.
    Path,
    /// Retiré ou fermé pendant l'ouverture.
    Stopped,
    Other,
}

impl Trouble {
    fn of(said: &str) -> Self {
        match refusal(said) {
            Some(Refusal::HostKey) => return Self::HostKey,
            Some(Refusal::Login) => return Self::Login,
            None => {}
        }
        let said = said.to_ascii_lowercase();
        let has = |any: &[&str]| any.iter().any(|text| said.contains(text));
        if has(&["administratively prohibited"]) {
            Self::Forbidden
        } else if has(&["open failed"]) {
            Self::Closed
        } else if has(&[
            "could not resolve", "connection refused", "timed out", "timeout", "no route to host",
            "network is unreachable", "connection closed", "connection reset", "host is down",
        ]) {
            Self::Network
        } else {
            Self::Other
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Self::Missing => tr(
                "OpenSSH is not available on this computer.",
                "OpenSSH n’est pas disponible sur cet ordinateur.",
            ),
            Self::HostKey => Refusal::HostKey.explain(),
            Self::Login => Refusal::Login.explain(),
            Self::Forbidden => tr(
                "The SSH server refuses to link sockets. Its owner must allow AllowTcpForwarding and AllowStreamLocalForwarding.",
                "Le serveur SSH refuse de relier des sockets. Son propriétaire doit autoriser AllowTcpForwarding et AllowStreamLocalForwarding.",
            ),
            Self::Closed => tr(
                "SSH answers, but Inser does not. Over there, Inser must be open, with access open, and the SSH server must allow forwarding, as it does by default (AllowTcpForwarding and AllowStreamLocalForwarding).",
                "SSH répond, mais pas Inser. Sur l’autre ordinateur, Inser doit être ouvert, avec l’accès ouvert, et le serveur SSH doit autoriser les transferts, comme à l’origine (AllowTcpForwarding et AllowStreamLocalForwarding).",
            ),
            Self::Ports => tr(
                "This SSH alias also opens ports (LocalForward, RemoteForward or DynamicForward). Use an alias without them.",
                "Cet alias SSH ouvre aussi des ports (LocalForward, RemoteForward ou DynamicForward). Utilise un alias qui n’en ouvre pas.",
            ),
            Self::Network => tr(
                "The other computer cannot be reached over SSH. Check its address, the network and, on a Mac, that Inser may use the local network.",
                "L’autre ordinateur est injoignable par SSH. Vérifie son adresse, le réseau et, sur Mac, l’autorisation « Réseau local » d’Inser.",
            ),
            Self::Path => tr(
                "The folder of a profile is too long, or has a character that SSH cannot name.",
                "Le dossier d’un profil est trop long, ou contient un caractère que SSH ne sait pas nommer.",
            ),
            Self::Stopped => tr("The connection was closed here.", "La connexion a été fermée ici."),
            Self::Other => tr(
                "The SSH connection failed. Try the same alias in a terminal to see why.",
                "La connexion SSH a échoué. Essaie le même alias dans un terminal pour voir pourquoi.",
            ),
        }
    }
}

/// Un chemin que `ssh -L` lit tel quel : ni séparateur, ni échappement, ni variable à développer.
fn nameable(path: &Path) -> Option<&str> {
    let text = path.to_str().filter(|text| text.starts_with('/') && text.len() <= super::SOCKET_MAX)?;
    let plain = !text.chars().any(|c| c.is_control() || matches!(c, ':' | '\\' | '$' | '%' | '[' | ']'));
    plain.then_some(text)
}

/// Un `ssh` en marche et son gardien.
struct Line {
    child: Child,
    /// Fermée, le gardien arrête `ssh`.
    held: Option<ChildStdin>,
    said: Arc<Mutex<String>>,
}

impl Line {
    fn start(ssh: &Command) -> io::Result<Self> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", GUARDIAN, "inser-ssh"]).arg(ssh.get_program()).args(ssh.get_args()).env_clear();
        for (name, value) in ssh.get_envs() {
            if let Some(value) = value {
                command.env(name, value);
            }
        }
        let mut child =
            command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0).spawn()?;
        let said: Arc<Mutex<String>> = Arc::default();
        if let Some(mut errors) = child.stderr.take() {
            let heard = said.clone();
            std::thread::Builder::new().name("inser-nearby-ssh".into()).spawn(move || {
                let mut buffer = [0u8; 4096];
                while let Ok(n @ 1..) = errors.read(&mut buffer) {
                    let mut said = guard(&heard);
                    if said.len() < SAID_MAX {
                        said.push_str(&String::from_utf8_lossy(&buffer[..n]));
                    }
                }
            })?;
        }
        Ok(Self { held: child.stdin.take(), child, said })
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        drop(self.held.take());
        let until = Instant::now() + ENDING;
        while self.alive() && Instant::now() < until {
            std::thread::sleep(STEP);
        }
        if self.alive() {
            // Le groupe est à lui seul, et le gardien n'a pas encore été récolté : son numéro est sûr.
            if let Ok(group) = i32::try_from(self.child.id()) {
                // SAFETY : un signal à un groupe créé par ce processus.
                unsafe { libc::kill(-group, libc::SIGKILL) };
            }
            let _ = self.child.wait();
        }
    }
}

#[derive(Default)]
struct Slot {
    line: Option<Line>,
    failed: Option<(Instant, Trouble)>,
}

/// Le tuyau vers un hôte.
pub(super) struct Tunnel {
    program: Option<Program>,
    destination: String,
    /// Le socket de l'hôte, sur l'autre ordinateur.
    far: PathBuf,
    /// Son bout ici.
    near: PathBuf,
    ended: AtomicBool,
    slot: Mutex<Slot>,
    /// Lu sans attendre une ouverture en cours.
    trouble: Mutex<Option<Trouble>>,
}

impl Tunnel {
    /// Le bout d'ici, prêt : celui du tuyau en marche, ou d'un nouveau.
    fn open(&self) -> Result<PathBuf, Trouble> {
        let mut slot = guard(&self.slot);
        if self.ended.load(Ordering::SeqCst) {
            return Err(Trouble::Stopped);
        }
        // Sans son bout d'ici, un tuyau en marche ne mène nulle part : il est refait.
        if slot.line.as_mut().is_some_and(Line::alive) && self.bound() {
            return Ok(self.near.clone());
        }
        if let Some((_, trouble)) = slot.failed.filter(|(at, _)| at.elapsed() < PAUSE) {
            return Err(trouble);
        }
        slot.line = None;
        match self.start() {
            Ok(line) => {
                (slot.line, slot.failed) = (Some(line), None);
                *guard(&self.trouble) = None;
                Ok(self.near.clone())
            }
            Err(trouble) => {
                slot.failed = Some((Instant::now(), trouble));
                *guard(&self.trouble) = Some(trouble);
                Err(trouble)
            }
        }
    }

    fn bound(&self) -> bool {
        std::fs::symlink_metadata(&self.near).is_ok_and(|m| m.file_type().is_socket())
    }

    fn start(&self) -> Result<Line, Trouble> {
        let program = self.program.as_ref().filter(|p| p.path.is_file()).ok_or(Trouble::Missing)?;
        let (Some(near), Some(far)) = (nameable(&self.near), nameable(&self.far)) else { return Err(Trouble::Path) };
        self.no_port(program)?;
        files::remove(&self.near).map_err(|_| Trouble::Other)?;
        let mut ssh = program.command(OPTIONS);
        ssh.args(["-N", "-L", &format!("{near}:{far}"), "--", &self.destination]);
        let mut line = Line::start(&ssh).map_err(|_| Trouble::Missing)?;
        let until = Instant::now() + OPENING;
        loop {
            if self.ended.load(Ordering::SeqCst) {
                return Err(Trouble::Stopped);
            }
            // `ssh` ne crée ce socket qu'une fois le compte ouvert.
            if self.bound() {
                // L'accueil du serveur n'explique aucun refus à venir.
                guard(&line.said).clear();
                return Ok(line);
            }
            if !line.alive() {
                // Le dernier mot peut arriver juste après la fin.
                std::thread::sleep(STEP * 3);
                return Err(Trouble::of(&guard(&line.said)));
            }
            if Instant::now() > until {
                return Err(Trouble::Network);
            }
            std::thread::sleep(STEP);
        }
    }

    /// Refuse un alias qui ouvre des ports : ils s'ouvriraient avec notre tuyau, à l'insu de
    /// l'utilisateur, et un port déjà pris le ferait échouer.
    fn no_port(&self, program: &Program) -> Result<(), Trouble> {
        // Avec la même valeur que le tuyau : un alias qui écarte ses propres ports les rouvrirait.
        let mut ask = program.command(&["ClearAllForwardings=no"]);
        ask.args(["-G", "--", &self.destination]);
        let mut child = ask.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| Trouble::Missing)?;
        let Some(mut out) = child.stdout.take() else { return Err(Trouble::Other) };
        let read = std::thread::spawn(move || {
            let mut said = String::new();
            let _ = (&mut out).take(1024 * 1024).read_to_string(&mut said);
            said
        });
        // Une directive « Match exec » peut attendre.
        let until = Instant::now() + OPENING;
        let done = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if Instant::now() < until && !self.ended.load(Ordering::SeqCst) => std::thread::sleep(STEP),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        let said = read.join().unwrap_or_default();
        if !done {
            return Err(Trouble::Other);
        }
        let opens = |line: &str| ["localforward ", "remoteforward ", "dynamicforward "].iter().any(|p| line.starts_with(p));
        if said.lines().any(opens) { Err(Trouble::Ports) } else { Ok(()) }
    }

    /// Une connexion par ce tuyau a abouti, ou non : OpenSSH a peut-être dit pourquoi.
    fn told(&self, reached: bool) {
        if reached {
            *guard(&self.trouble) = None;
            return;
        }
        let Some(said) = guard(&self.slot).line.as_ref().map(|l| l.said.clone()) else { return };
        let until = Instant::now() + REASON;
        let trouble = loop {
            let heard = std::mem::take(&mut *guard(&said));
            match Trouble::of(&heard) {
                Trouble::Other if Instant::now() < until => std::thread::sleep(STEP),
                Trouble::Other => break None,
                trouble => break Some(trouble),
            }
        };
        *guard(&self.trouble) = trouble;
    }

    fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
        guard(&self.slot).line = None;
        let _ = files::remove(&self.near);
    }

    /// Le gardien en marche.
    #[cfg(test)]
    pub(super) fn pid(&self) -> Option<u32> {
        guard(&self.slot).line.as_mut().and_then(|l| l.alive().then(|| l.child.id()))
    }
}

/// Par où joindre un hôte.
#[derive(Clone)]
pub(super) enum Route {
    /// Son socket, sur cet ordinateur.
    Here(PathBuf),
    Ssh(Arc<Tunnel>),
}

impl Route {
    pub(super) fn open(&self) -> io::Result<PathBuf> {
        match self {
            Self::Here(socket) => Ok(socket.clone()),
            Self::Ssh(tunnel) => tunnel.open().map_err(|_| io::ErrorKind::HostUnreachable.into()),
        }
    }

    pub(super) fn told(&self, reached: bool) {
        if let Self::Ssh(tunnel) = self {
            tunnel.told(reached);
        }
    }

    pub(super) fn far(&self) -> bool {
        matches!(self, Self::Ssh(_))
    }
}

struct Shared {
    dir: PathBuf,
    program: Option<Program>,
    ended: AtomicBool,
    known: Mutex<BTreeMap<String, Arc<Tunnel>>>,
}

/// Les tuyaux de cette copie d'Inser, un par hôte.
#[derive(Clone)]
pub struct Tunnels(Arc<Shared>);

impl Tunnels {
    /// `dir` : le dossier privé que ce processus tient. Un socket déjà là vient d'un arrêt brutal.
    pub(super) fn new(dir: &Path, program: Option<Program>) -> Self {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let ours = entry.file_name().to_str().is_some_and(|name| name.starts_with(PREFIX));
            if ours && entry.file_type().is_ok_and(|t| t.is_socket()) {
                let _ = files::remove(&entry.path());
            }
        }
        Self(Arc::new(Shared { dir: dir.into(), program, ended: AtomicBool::new(false), known: Mutex::default() }))
    }

    /// Le tuyau vers `host_id`. Une autre destination ou un autre socket en fait un nouveau.
    pub(super) fn to(&self, host_id: &str, destination: &str, far: &Path) -> Route {
        let mut known = guard(&self.0.known);
        if let Some(tunnel) = known.get(host_id).filter(|t| t.destination == destination && t.far == far) {
            return Route::Ssh(tunnel.clone());
        }
        // L'identifiant est l'empreinte d'une clé : son début suffit à distinguer 32 hôtes.
        let mark: String = host_id.chars().filter(char::is_ascii_alphanumeric).skip(1).take(8).collect();
        let tunnel = Arc::new(Tunnel {
            program: self.0.program.clone(),
            destination: destination.into(),
            far: far.into(),
            near: self.0.dir.join(format!("{PREFIX}{mark}")),
            ended: AtomicBool::new(self.0.ended.load(Ordering::SeqCst)),
            slot: Mutex::default(),
            trouble: Mutex::default(),
        });
        let before = known.insert(host_id.into(), tunnel.clone());
        drop(known);
        if let Some(before) = before {
            before.end();
        }
        Route::Ssh(tunnel)
    }

    /// Ouvre le tuyau d'avance, sans rien demander à l'hôte : à faire sans tenir l'appareil.
    pub fn warm(&self, host_id: &str) {
        let tunnel = guard(&self.0.known).get(host_id).cloned();
        if let Some(tunnel) = tunnel {
            let _ = tunnel.open();
        }
    }

    pub fn trouble(&self, host_id: &str) -> Option<Trouble> {
        let tunnel = guard(&self.0.known).get(host_id).cloned()?;
        let trouble = *guard(&tunnel.trouble);
        trouble
    }

    pub fn close(&self, host_id: &str) {
        let tunnel = guard(&self.0.known).remove(host_id);
        if let Some(tunnel) = tunnel {
            tunnel.end();
        }
    }

    /// Ferme tout, pour de bon : Inser se ferme.
    pub fn close_all(&self) {
        self.0.ended.store(true, Ordering::SeqCst);
        let all = std::mem::take(&mut *guard(&self.0.known));
        for tunnel in all.values() {
            tunnel.ended.store(true, Ordering::SeqCst);
        }
        for tunnel in all.values() {
            tunnel.end();
        }
    }

    #[cfg(test)]
    pub(super) fn pid(&self, host_id: &str) -> Option<u32> {
        guard(&self.0.known).get(host_id).and_then(|t| t.pid())
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        for tunnel in guard(&self.known).values() {
            tunnel.end();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pipe_ends_when_its_owner_does() {
        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("60");
        let mut line = Line::start(&sleep).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(line.alive());
        // Ce que fait la mort d'Inser, même tué : l'entrée se ferme.
        drop(line.held.take());
        let until = Instant::now() + ENDING;
        while line.alive() && Instant::now() < until {
            std::thread::sleep(STEP);
        }
        assert!(!line.alive());
        // Aucun programme du groupe ne reste.
        let group = i32::try_from(line.child.id()).unwrap();
        // SAFETY : le signal 0 ne fait que vérifier l'existence du groupe.
        assert_eq!(unsafe { libc::kill(-group, 0) }, -1);
    }

    #[test]
    fn a_path_ssh_would_read_differently_is_refused() {
        for good in ["/Users/a/Library/Application Support/x/nearby/s", "/home/é/nearby/s"] {
            assert_eq!(nameable(Path::new(good)), Some(good));
        }
        let long = format!("/{}", "a".repeat(super::super::SOCKET_MAX));
        for bad in ["relatif/s", "/a:b/s", "/a%h/s", "/${HOME}/s", "/a\\b", "/a\nb", "[/a]", long.as_str()] {
            assert_eq!(nameable(Path::new(bad)), None, "{bad}");
        }
    }
}
