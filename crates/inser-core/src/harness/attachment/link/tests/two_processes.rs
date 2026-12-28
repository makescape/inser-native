//! Deux vrais processus : celui-ci est l'appareil ou le lecteur, l'enfant est l'hôte. L'enfant est ce
//! même binaire de test, relancé sur le seul [`host_process`] avec un profil temporaire. Ils ne
//! partagent que le socket et les codes copiés, comme deux copies d'Inser.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

use super::super::super::client::{Blocked, LinkState};
use super::super::super::{Code, Decision};
use super::super::code::ThreadLink;
use super::super::device::{Signal, Stop};
use super::super::host::{answering, Folder, Host};
use super::super::reader::{ReadError, Reader};
use super::super::system_clock;
use super::bed::*;
use crate::harness::guest::thread::{prepare, Author, Capture, Message};
use crate::harness::guest::Refusal;
use crate::harness::mobile::ResolvedBy;

const PROFILE: &str = "INSER_TEST_NEARBY_HOST";
const NAME: &str = "harness::attachment::link::tests::two_processes::host_process";
/// Distingue les réponses de l'enfant de ce que le banc de test écrit lui-même.
const MARK: &str = "@hote ";

/// Le processus hôte. Sans la variable, ce n'est pas un essai : rien ne se passe.
#[test]
fn host_process() {
    let Some(profile) = std::env::var_os(PROFILE).map(PathBuf::from) else { return };
    let harness = FakeHarness::new("cerise");
    let folder = Folder::open(&profile).unwrap();
    let host = Host::open(&folder, "Atelier", "profil", harness.clone(), system_clock(), Box::new(|| ())).unwrap();
    host.start().unwrap();
    let say = |line: String| {
        println!("{MARK}{line}");
        std::io::stdout().flush().unwrap();
    };
    say(format!("{} {}", host.id(), std::process::id()));
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let (verb, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        say(match verb {
            "code" => host.invite(invite(answering())).unwrap().code.to_string(),
            "say" => {
                harness.say("ses-1", rest);
                host.poke();
                "ok".into()
            }
            "ask" => {
                harness.ask(rest, "+ligne");
                host.poke();
                "ok".into()
            }
            "deny" => harness.answer_here(rest, Decision::Deny).to_string(),
            "effects" => harness.effects.load(Ordering::SeqCst).to_string(),
            "revoke" => host.revoke(rest).unwrap().to_string(),
            "share" => {
                let message = Message { turn: 1, author: Author::Agent, text: "partagé".into() };
                let capture = Capture { session: "ses-1".into(), title: "Fil".into(), messages: vec![message], ..Capture::default() };
                host.share(&prepare(&capture, 1, &[]).unwrap(), HOUR).unwrap().url().unwrap()
            }
            "unshare" => host.revoke_share(rest).unwrap().to_string(),
            _ => break,
        });
    }
}

struct HostProcess {
    child: Child,
    ask: ChildStdin,
    told: BufReader<ChildStdout>,
    id: String,
}

impl HostProcess {
    fn start(profile: &std::path::Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .env(PROFILE, profile)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (ask, told) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        let mut host = Self { child, ask, told, id: String::new() };
        let hello = host.read();
        let (id, pid) = hello.split_once(' ').unwrap();
        assert_eq!(pid, host.child.id().to_string());
        assert_ne!(pid, std::process::id().to_string(), "l'hôte est un autre processus");
        host.id = id.into();
        host
    }

    fn read(&mut self) -> String {
        loop {
            let mut line = String::new();
            assert!(self.told.read_line(&mut line).unwrap() > 0, "l'hôte s'est arrêté");
            if let Some(at) = line.find(MARK) {
                return line[at + MARK.len()..].trim_end().to_owned();
            }
        }
    }

    fn tell(&mut self, line: &str) -> String {
        writeln!(self.ask, "{line}").unwrap();
        self.ask.flush().unwrap();
        self.read()
    }
}

impl Drop for HostProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_second_process_pairs_follows_decides_once_and_is_revoked() {
    let bed = Bed::new();
    bed.now.store((system_clock())(), Ordering::SeqCst);
    let mut host = HostProcess::start(&bed.profile("hote"));
    let id = host.id.clone();
    let mut device = bed.device("appareil");
    device.join(&host.tell("code")).unwrap();
    device.sync(&id, &["ses-1"]).unwrap();
    assert_eq!(texts(&device, &id, "ses-1"), ["cerise"]);

    let watcher = device.watcher(&id, Stop::default()).unwrap();
    let (tell, told) = mpsc::channel();
    let follow = std::thread::spawn(move || watcher.run(|s| tell.send(s).unwrap()));
    let next = || told.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(next(), Signal::Changed);
    host.tell("say suite");
    assert_eq!(next(), Signal::Changed);
    device.sync(&id, &["ses-1"]).unwrap();
    assert_eq!(texts(&device, &id, "ses-1"), ["cerise", "suite"]);

    host.tell("ask card-1");
    assert_eq!(next(), Signal::Changed);
    device.sync(&id, &["ses-1"]).unwrap();
    let view = device.request(&id, &open_request(&device, &id)).unwrap();
    device.decide(&id, &view, Decision::Allow).unwrap();
    assert_eq!(host.tell("deny card-1"), "false", "le poste arrive après");
    assert_eq!(host.tell("effects"), "1");

    // Dans l'autre sens : le poste répond le premier.
    host.tell("ask card-2");
    device.sync(&id, &["ses-1"]).unwrap();
    let view = device.request(&id, &open_request(&device, &id)).unwrap();
    assert_eq!(host.tell("deny card-2"), "true");
    assert_eq!(device.decide(&id, &view, Decision::Allow), Err(Blocked::Refused(Code::RequestResolved)));
    let resolution = device.request(&id, &view.request_id).unwrap().resolution.unwrap();
    assert_eq!((resolution.decision, resolution.by), (Decision::Deny, ResolvedBy::Host));
    assert_eq!(host.tell("effects"), "2");

    assert_eq!(host.tell(&format!("revoke {}", device.id())), "true");
    assert_eq!(follow.join().unwrap(), Signal::Closed(Code::Revoked));
    assert_eq!(device.sync(&id, &["ses-1"]), Err(Code::Revoked));
    let remote = device.remote(&id).unwrap();
    assert!(remote.state() == LinkState::Revoked && remote.sessions().is_empty() && remote.timeline("ses-1").is_none());
}

#[test]
fn a_killed_host_process_comes_back_with_the_same_rights_and_no_gap() {
    let bed = Bed::new();
    bed.now.store((system_clock())(), Ordering::SeqCst);
    let mut host = HostProcess::start(&bed.profile("hote"));
    let id = host.id.clone();
    let mut device = bed.device("appareil");
    device.join(&host.tell("code")).unwrap();
    device.sync(&id, &["ses-1"]).unwrap();
    // Arrêt brutal : le socket reste sur le disque, personne n'y répond.
    drop(host);
    assert_eq!(device.sync(&id, &["ses-1"]), Err(Code::HostOffline));
    assert_eq!(texts(&device, &id, "ses-1"), ["cerise"], "la dernière lecture reste visible hors ligne");
    let mut host = HostProcess::start(&bed.profile("hote"));
    assert_eq!(host.id, id);
    host.tell("say suite");
    device.sync(&id, &["ses-1"]).unwrap();
    assert_eq!((texts(&device, &id, "ses-1"), seqs(&device, &id, "ses-1")), (vec!["cerise".into(), "suite".into()], vec![1, 2]));
}

#[test]
fn a_reader_in_another_process_reads_one_thread_until_it_is_revoked() {
    let bed = Bed::new();
    let mut host = HostProcess::start(&bed.profile("hote"));
    let link = ThreadLink::parse(&host.tell("share")).unwrap();
    let reader = Reader::new().unwrap();
    assert_eq!(reader.open(&link).unwrap().pages, 1);
    assert_eq!(reader.page(&link, 0).unwrap().messages[0].text, "partagé");
    assert_eq!(host.tell(&format!("unshare {}", link.share())), "true");
    assert_eq!(reader.page(&link, 0), Err(ReadError::Refused(Refusal::Revoked)));
    drop(host);
    assert_eq!(reader.open(&link), Err(ReadError::Unreachable));
}
