//! Un hôte sur un autre ordinateur, à travers `ssh`. Les échecs se jouent avec un faux programme : un
//! script, et ce même binaire de test comme tuyau. [`real_openssh`] refait l'essentiel avec le vrai
//! OpenSSH et un `sshd` jetable, lié à 127.0.0.1 seulement ; il ne tourne que sur demande.

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::super::super::client::{Blocked, LinkState};
use super::super::super::pairing::{InvitationState, PairCode};
use super::super::super::{ClientKind, Code, Decision};
use super::super::code::{read_ticket, ticket_code};
use super::super::device::{Device, JoinError, Signal, Stop};
use super::super::host::{Folder, Host};
use super::super::tunnel::Trouble;
use super::super::FOLDER;
use super::bed::*;
use crate::harness::ssh::program::Program;

const NAME: &str = "harness::attachment::link::tests::far::fake_ssh";
const FORWARD: &str = "INSER_TEST_FAKE_SSH_FORWARD";
const PLAN: &str = "INSER_TEST_FAKE_SSH_PLAN";

/// Le tuyau du faux `ssh`. Sans la variable, ce n'est pas un essai : rien ne se passe.
#[test]
fn fake_ssh() {
    let Some(forward) = std::env::var_os(FORWARD).and_then(|f| f.into_string().ok()) else { return };
    let plan = PathBuf::from(std::env::var_os(PLAN).unwrap());
    let (near, far) = forward.split_once(':').unwrap();
    let listener = UnixListener::bind(near).unwrap();
    std::fs::set_permissions(near, std::fs::Permissions::from_mode(0o600)).unwrap();
    for stream in listener.incoming().flatten() {
        let forbidden = std::fs::read_to_string(&plan).unwrap() == "forbidden";
        match UnixStream::connect(far) {
            Ok(host) if !forbidden => relay(stream, host, usize::MAX),
            _ => {
                let why = if forbidden { "administratively prohibited" } else { "connect failed" };
                eprintln!("channel 2: open failed: {why}: open failed");
            }
        }
    }
}

/// Le faux programme et ce qu'il a reçu.
struct FakeSsh(PathBuf);

impl FakeSsh {
    fn new(bed: &Bed) -> Self {
        let dir = bed.profile("ssh");
        let fake = Self(dir.clone());
        fake.plan("ok");
        fake.config("hostname atelier.example\n");
        let script = format!(
            r#"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = -G ]; then echo "$*" >>'{dir}/asked'; cat '{dir}/config'; exit 0; fi
done
echo "$*" >>'{dir}/calls'
case $(cat '{dir}/plan') in
  hostkey) echo "Host key verification failed." >&2; exit 255 ;;
  login) echo "compte-secret@machine-secrete: Permission denied (publickey)." >&2; exit 255 ;;
  network) echo "ssh: connect to host machine-secrete port 22: Connection refused" >&2; exit 255 ;;
  odd) echo "panne de machine-secrete" >&2; exit 255 ;;
  stuck) exec sleep 60 ;;
esac
while [ "$1" != -L ]; do shift; done
{FORWARD}="$2" {PLAN}='{dir}/plan' exec '{test}' --exact {NAME} --nocapture --test-threads=1
"#,
            dir = dir.display(),
            test = std::env::current_exe().unwrap().display(),
        );
        std::fs::write(dir.join("ssh"), script).unwrap();
        std::fs::set_permissions(dir.join("ssh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        fake
    }

    fn plan(&self, plan: &str) {
        std::fs::write(self.0.join("plan"), plan).unwrap();
    }

    fn config(&self, config: &str) {
        std::fs::write(self.0.join("config"), config).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.0.join("calls")).unwrap_or_default().lines().map(Into::into).collect()
    }

    fn program(&self) -> Option<Program> {
        Some(Program { path: self.0.join("ssh"), config: None })
    }
}

fn device_with(bed: &Bed, program: Option<Program>) -> Device {
    let folder = Folder::open(&bed.profile("appareil")).unwrap();
    Device::open_with(&folder, ClientKind::Desktop, bed.clock(), program).unwrap()
}

fn near_sockets(bed: &Bed) -> usize {
    let dir = bed.profile("appareil").join(FOLDER);
    std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("t-")).count()
}

fn group_alive(pid: u32) -> bool {
    // SAFETY : le signal 0 ne fait que vérifier l'existence du groupe.
    unsafe { libc::kill(-i32::try_from(pid).unwrap(), 0) == 0 }
}

#[track_caller]
fn soon(what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn stop_ssh(device: &Device, host: &str) {
    let pid = device.tunnels().pid(host).unwrap();
    // SAFETY : le groupe a été créé pour ce tuyau.
    unsafe { libc::kill(-i32::try_from(pid).unwrap(), libc::SIGKILL) };
    soon("le tuyau est tombé", || device.tunnels().pid(host).is_none());
}

#[test]
fn a_far_host_pairs_answers_once_and_is_revoked_through_one_ssh() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host("hote", &harness);
    let ssh = FakeSsh::new(&bed);
    let mut device = device_with(&bed, ssh.program());
    device.join_over_ssh(&code(&host), " atelier ").unwrap();
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(texts(&device, host.id(), "ses-1"), ["cerise"]);
    assert_eq!(device.ssh(host.id()), Some("atelier"));

    let watcher = device.watcher(host.id(), Stop::default()).unwrap();
    let (tell, told) = mpsc::channel();
    let follow = std::thread::spawn(move || watcher.run(|s| tell.send(s).unwrap()));
    assert_eq!(told.recv_timeout(Duration::from_secs(10)), Ok(Signal::Changed));
    harness.ask("card-1", "+a");
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    device.decide(host.id(), &view, Decision::Allow).unwrap();
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);

    // Un seul `ssh` pour les appels et le suivi, sans question, sans port, sans agent prêté.
    let calls = ssh.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    for option in [
        "BatchMode=yes", "StrictHostKeyChecking=yes", "ForwardAgent=no", "ControlMaster=no", "ControlPath=none",
        "ExitOnForwardFailure=yes", " -N ", " -T ", " -- atelier",
    ] {
        assert!(format!(" {}", calls[0]).contains(option), "{option} : {}", calls[0]);
    }
    assert_eq!(near_sockets(&bed), 1);

    let pid = device.tunnels().pid(host.id()).unwrap();
    assert_eq!(host.revoke(device.id()), Ok(true));
    assert_eq!(follow.join().unwrap(), Signal::Closed(Code::Revoked));
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::Revoked));
    assert_eq!(device.remote(host.id()).unwrap().state(), LinkState::Revoked);
    assert!(!group_alive(pid) && near_sockets(&bed) == 0, "plus rien ne reste d'un accès retiré");
}

#[test]
fn every_ssh_failure_is_named_delivers_nothing_and_leaves_the_code_usable() {
    let bed = Bed::new();
    let host = bed.open_host("hote", &FakeHarness::new("cerise"));
    let ssh = FakeSsh::new(&bed);
    let code = code(&host);
    for (plan, trouble) in [
        ("hostkey", Trouble::HostKey),
        ("login", Trouble::Login),
        ("network", Trouble::Network),
        ("odd", Trouble::Other),
        ("forbidden", Trouble::Forbidden),
    ] {
        ssh.plan(plan);
        let mut device = device_with(&bed, ssh.program());
        let refused = device.join_over_ssh(&code, "atelier").unwrap_err();
        assert_eq!(refused, JoinError::Ssh(trouble), "{plan}");
        assert!(!refused.explain().contains("secret"), "{}", refused.explain());
        assert!(device.joining().is_none() && device.remotes().next().is_none() && near_sockets(&bed) == 0, "{plan}");
    }
    let mut none = device_with(&bed, None);
    assert_eq!(none.join_over_ssh(&code, "atelier"), Err(JoinError::Ssh(Trouble::Missing)));
    for bad in ["", "-oProxyCommand=true", "a b", "x@-y", "x@y:22", "x;y"] {
        assert!(matches!(none.join_over_ssh(&code, bad), Err(JoinError::Destination(_))), "{bad}");
    }
    drop(none);

    // L'alias ouvre des ports : rien n'est lancé.
    ssh.plan("ok");
    ssh.config("hostname atelier.example\nlocalforward 9191 [127.0.0.1]:80\n");
    let started = ssh.calls().len();
    let mut device = device_with(&bed, ssh.program());
    assert_eq!(device.join_over_ssh(&code, "atelier"), Err(JoinError::Ssh(Trouble::Ports)));
    assert_eq!(ssh.calls().len(), started);
    drop(device);

    // SSH répond, l'accès d'Inser est fermé ; rouvert, le même code sert encore.
    ssh.config("");
    host.stop().unwrap();
    let mut device = device_with(&bed, ssh.program());
    assert_eq!(device.join_over_ssh(&code, "atelier"), Err(JoinError::Ssh(Trouble::Closed)));
    host.start().unwrap();
    assert_eq!(host.overview().invitations[0].state, InvitationState::Pending);
    device.join_over_ssh(&code, "atelier").unwrap();
    assert_eq!(device.trouble(host.id()), None);
}

/// Le compte d'un code est le numéro d'un utilisateur, propre à chaque ordinateur. Ici, un autre numéro
/// est une erreur sans appel. De là-bas, seul l'hôte sait lequel est le sien.
#[test]
fn only_the_host_judges_the_account_of_a_far_device() {
    let bed = Bed::new();
    let host = bed.open_host("hote", &FakeHarness::new("cerise"));
    let ssh = FakeSsh::new(&bed);
    let (mut ticket, socket) = read_ticket(&code(&host)).unwrap();
    ticket.destination.account = "uid-99999".into();
    let foreign = ticket_code(&ticket, &socket).unwrap();
    let mut device = device_with(&bed, ssh.program());
    assert_eq!(device.join(&foreign), Err(JoinError::Refused(PairCode::DestinationMismatch)));
    assert!(ssh.calls().is_empty());
    assert_eq!(device.join_over_ssh(&foreign, "atelier"), Err(JoinError::Refused(PairCode::DestinationMismatch)));
    assert_eq!((ssh.calls().len(), host.overview().devices.len()), (1, 0), "l'hôte a tranché, et refusé");
}

#[test]
fn a_fallen_tunnel_comes_back_and_a_lost_answer_is_reconciled_not_sent_again() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host("hote", &harness);
    let ssh = FakeSsh::new(&bed);
    let mut device = device_with(&bed, ssh.program());
    device.join_over_ssh(&code(&host), "atelier").unwrap();
    device.sync(host.id(), &["ses-1"]).unwrap();
    stop_ssh(&device, host.id());
    harness.say("ses-1", "suite");
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(texts(&device, host.id(), "ses-1"), ["cerise", "suite"]);
    assert_eq!(ssh.calls().len(), 2);

    // Son bout d'ici effacé, le tuyau est refait lui aussi.
    let nearby = bed.profile("appareil").join(FOLDER);
    for entry in std::fs::read_dir(&nearby).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("t-")) {
        std::fs::remove_file(entry.path()).unwrap();
    }
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!((ssh.calls().len(), near_sockets(&bed)), (3, 1));

    // Coupé pendant que l'hôte tranche : l'effet a eu lieu, la réponse s'est perdue.
    harness.ask("card-1", "+a");
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    *harness.delay.lock().unwrap() = Duration::from_millis(400);
    let pid = device.tunnels().pid(host.id()).unwrap();
    let cut = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        // SAFETY : le groupe a été créé pour ce tuyau.
        unsafe { libc::kill(-i32::try_from(pid).unwrap(), libc::SIGKILL) }
    });
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Uncertain));
    assert_eq!(cut.join().unwrap(), 0);
    soon("l'hôte a tranché", || harness.effects.load(Ordering::SeqCst) == 1);
    assert!(device.remote(host.id()).unwrap().uncertain().is_some());
    soon("l'hôte a écrit son reçu", || host.overview().uncertain.is_empty());
    assert!(device.reconcile(host.id()).unwrap().is_ok());
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);

    // Hors ligne, la raison est dite, et l'hôte absent ne coûte qu'un essai.
    ssh.plan("network");
    stop_ssh(&device, host.id());
    let tries = ssh.calls().len();
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::HostOffline));
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::HostOffline));
    assert_eq!((device.trouble(host.id()), ssh.calls().len()), (Some(Trouble::Network), tries + 1));
}

#[test]
fn the_access_is_kept_across_restarts_and_nothing_outlives_the_device() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host("hote", &harness);
    let (near, far) = (bed.open_host("proche", &harness), FakeSsh::new(&bed));
    let mut device = device_with(&bed, far.program());
    device.join(&code(&near)).unwrap();
    let file = bed.profile("appareil").join(FOLDER).join("device.json");
    // Un hôte de cet ordinateur s'écrit comme avant ce changement : l'ancien fichier est le même.
    assert!(!std::fs::read_to_string(&file).unwrap().contains("ssh"));
    device.join_over_ssh(&code(&host), "atelier").unwrap();
    let pid = device.tunnels().pid(host.id()).unwrap();
    drop(device);
    assert!(!group_alive(pid) && near_sockets(&bed) == 0);

    let mut device = device_with(&bed, far.program());
    let before = far.calls().len();
    assert_eq!((device.ssh(host.id()), device.ssh(near.id())), (Some("atelier"), None));
    device.sync(near.id(), &[]).unwrap();
    assert_eq!(far.calls().len(), before, "rien ne part vers l'autre ordinateur avant de le lire");
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(texts(&device, host.id(), "ses-1"), ["cerise"]);

    // Oublié : le tuyau s'arrête tout de suite. Fermé pour de bon : aucun ne se rouvre.
    let pid = device.tunnels().pid(host.id()).unwrap();
    assert_eq!(device.forget(host.id()), Ok(true));
    assert!(!group_alive(pid));
    host.revoke(device.id()).unwrap();
    device.join_over_ssh(&code(&host), "atelier").unwrap();
    let tunnels = device.tunnels();
    far.plan("stuck");
    stop_ssh(&device, host.id());
    let id = host.id().to_owned();
    let opening = std::thread::spawn({
        let tunnels = tunnels.clone();
        move || tunnels.warm(&id)
    });
    soon("une ouverture est en cours", || far.calls().last().is_some_and(|_| far.calls().len() >= before + 3));
    let asked = Instant::now();
    tunnels.close_all();
    opening.join().unwrap();
    assert!(asked.elapsed() < Duration::from_secs(5), "{:?}", asked.elapsed());
    assert_eq!(device.sync(host.id(), &[]), Err(Code::HostOffline));
}

// ---------- vrai OpenSSH ----------

/// Un `sshd` de ce compte, sur 127.0.0.1 et un port libre, avec ses propres clés. Rien dans `~/.ssh`.
struct Sshd {
    dir: PathBuf,
    port: u16,
    child: Child,
}

impl Sshd {
    fn keygen(path: &Path) {
        let made = Command::new("/usr/bin/ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "recette", "-f"]).arg(path).status();
        assert!(made.unwrap().success());
    }

    fn start(dir: &Path, forwarding: &str) -> Self {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        for key in ["hote", "client", "inconnue"] {
            Self::keygen(&dir.join(key));
        }
        std::fs::copy(dir.join("client.pub"), dir.join("autorisees")).unwrap();
        let folder = dir.display();
        let config = format!(
            "ListenAddress 127.0.0.1\nPort {port}\nHostKey {folder}/hote\nAuthorizedKeysFile {folder}/autorisees\n\
             PidFile none\nUsePAM no\nStrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
             {forwarding}\n"
        );
        std::fs::write(dir.join("sshd_config"), config).unwrap();
        let log = std::fs::File::create(dir.join("journal")).unwrap();
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(dir.join("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        let sshd = Self { dir: dir.into(), port, child };
        soon("sshd écoute", || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
        sshd
    }

    /// La configuration du client : `identity` et `host_key` peuvent être les mauvaises.
    fn client(&self, identity: &str, host_key: &str) -> Option<Program> {
        let public = std::fs::read_to_string(self.dir.join(format!("{host_key}.pub"))).unwrap();
        let known = format!("[127.0.0.1]:{} {public}", self.port);
        std::fs::write(self.dir.join(format!("connus-{host_key}")), known).unwrap();
        let folder = self.dir.display();
        let path = self.dir.join(format!("config-{identity}-{host_key}"));
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(
            file,
            "Host atelier\n  HostName 127.0.0.1\n  Port {}\n  IdentityFile {folder}/{identity}\n  IdentitiesOnly yes\n  \
             IdentityAgent none\n  UserKnownHostsFile {folder}/connus-{host_key}\n  GlobalKnownHostsFile /dev/null",
            self.port
        )
        .unwrap();
        Some(Program { path: "/usr/bin/ssh".into(), config: Some(path) })
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[ignore = "lance un vrai sshd jetable sur 127.0.0.1"]
fn real_openssh() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    // Une espace dans le chemin, comme « Application Support ».
    let host: Host = bed.open_host("un hote", &harness);
    let sshd = Sshd::start(&bed.profile("serveur"), "");
    let code = code(&host);
    for (identity, host_key, trouble) in [("inconnue", "hote", Trouble::Login), ("client", "inconnue", Trouble::HostKey)] {
        let mut device = device_with(&bed, sshd.client(identity, host_key));
        assert_eq!(device.join_over_ssh(&code, "atelier"), Err(JoinError::Ssh(trouble)));
    }
    for (folder, setting) in [("muet", "AllowStreamLocalForwarding no"), ("sourd", "AllowTcpForwarding no")] {
        let closed = Sshd::start(&bed.profile(folder), setting);
        let mut device = device_with(&bed, closed.client("client", "hote"));
        // Ce serveur interdit les sockets, et répond comme si personne n'écoutait.
        assert_eq!(device.join_over_ssh(&code, "atelier"), Err(JoinError::Ssh(Trouble::Closed)), "{setting}");
    }

    let mut device = device_with(&bed, sshd.client("client", "hote"));
    host.stop().unwrap();
    assert_eq!(device.join_over_ssh(&code, "atelier"), Err(JoinError::Ssh(Trouble::Closed)));
    host.start().unwrap();
    device.join_over_ssh(&code, "atelier").unwrap();
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(texts(&device, host.id(), "ses-1"), ["cerise"]);
    let asked = Instant::now();
    for _ in 0..20 {
        device.sync(host.id(), &["ses-1"]).unwrap();
    }
    println!("20 lectures : {:?}", asked.elapsed());

    let watcher = device.watcher(host.id(), Stop::default()).unwrap();
    let (tell, told) = mpsc::channel();
    let follow = std::thread::spawn(move || watcher.run(|s| tell.send(s).unwrap()));
    let next = || told.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(next(), Signal::Changed);
    harness.ask("card-1", "+a");
    host.poke();
    assert_eq!(next(), Signal::Changed);
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    device.decide(host.id(), &view, Decision::Allow).unwrap();
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);

    // Le tuyau tombe : le suivi le dit, la lecture suivante en ouvre un autre.
    stop_ssh(&device, host.id());
    while next() != Signal::Gone {}
    assert_eq!(follow.join().unwrap(), Signal::Gone);
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(host.revoke(device.id()), Ok(true));
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::Revoked));
    assert_eq!((device.tunnels().pid(host.id()), near_sockets(&bed)), (None, 0));

    // Plus de serveur : la raison est dite.
    drop(sshd);
    let host = bed.open_host("deux", &harness);
    let code = host.invite(invite(super::super::host::answering())).unwrap().code.to_string();
    let config = Program { path: "/usr/bin/ssh".into(), config: Some(bed.profile("serveur").join("config-client-hote")) };
    drop(device);
    let mut device = device_with(&bed, Some(config));
    assert_eq!(device.join_over_ssh(&code, "atelier"), Err(JoinError::Ssh(Trouble::Network)));
}
