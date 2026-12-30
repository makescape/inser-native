//! Le transport local sur de vrais sockets et de vraies clés. `two_processes` refait l'essentiel entre
//! deux processus. Aucun port, aucun réseau ; chaque profil est temporaire.

mod bed;
mod far;
mod messages;
mod receipts;
mod sharing;
mod two_processes;
mod vectors;

use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::super::client::{Blocked, LinkState};
use super::super::live::{Unserved, REMOTE_DECISION_MS};
use super::super::pairing::{InvitationState, PairCode};
use super::super::{ClientKind, Code, Command, Decision, DeviceState, Target, CONTRACT};
use super::device::{connect, JoinError, Signal};
use super::host::{answering, reading, sending, Folder, Host, Invite};
use super::keys::{Keys, Role};
use super::tls::Purpose;
use super::tunnel::Route;
use super::wire::{self, Ask, Tell, ASK_MAX, TELL_MAX};
use super::*;
use crate::harness::mobile::ResolvedBy;
use bed::*;

const HOST: &str = "hote";
const DEVICE: &str = "appareil";

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn nothing_listens_before_the_owner_opens_and_everything_is_private() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.host(HOST, &harness);
    assert!(!host.is_listening() && !host.was_open() && !host.socket().exists());
    // Fermé, il n'émet aucun code : personne ne pourrait le présenter.
    assert_eq!(host.invite(invite(answering())).err(), Some(PairCode::HostOffline));
    host.start().unwrap();
    assert_eq!((mode(&host.socket()), mode(host.socket().parent().unwrap())), (0o600, 0o700));
    let mut device = bed.device(DEVICE);
    let host_id = pair(&host, &mut device).host_id;
    for (folder, file) in [(HOST, "host.key"), (HOST, "host.json"), (DEVICE, "device.key"), (DEVICE, "device.json")] {
        assert_eq!(mode(&bed.profile(folder).join(FOLDER).join(file)), 0o600, "{file}");
    }
    host.stop().unwrap();
    assert!(!host.socket().exists() && !host.was_open());
    assert_eq!(device.sync(&host_id, &[]), Err(Code::HostOffline));
    assert_eq!(device.remote(&host_id).unwrap().state(), LinkState::Offline);
    // Une seule fenêtre tient le dossier d'un profil.
    assert!(Folder::open(&bed.profile(HOST)).is_err());
}

#[test]
fn a_code_pairs_one_key_once_and_the_host_reads_the_identity_from_the_key() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    let code = code(&host);
    let paired = device.join(&code).unwrap();
    assert_eq!((paired.device.as_str(), paired.account.as_str()), (device.id(), own_account().as_str()));
    assert_eq!(paired.host_id, host.id());
    let mut other = bed.device("autre");
    assert_eq!(other.join(&code), Err(JoinError::Refused(PairCode::InvitationUsed)));
    assert_eq!(host.overview().devices.len(), 1);
    // Une clé inconnue qui s'annonce sous le nom d'une autre n'existe pas dans le protocole : la
    // demande n'a aucun champ d'identité, et l'hôte ne trouve pas cette clé.
    let keys = Keys::ephemeral(Role::Device).unwrap();
    let target = Target { host_id: host.id().into(), owner_generation: 1, grant_version: paired.grant_version };
    let ask = Ask::Call { contract: CONTRACT.into(), target, command: Command::Sessions };
    let told = device::exchange(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop), &ask).unwrap().1;
    assert!(matches!(told, Ok(Tell::Refused(r)) if r.code == Code::NotPaired));
    // Le secret n'est écrit ni sur l'hôte, ni sur l'appareil une fois l'association faite.
    let secret = super::code::read_ticket(&code).unwrap().0.secret().expose().to_owned();
    for (folder, file) in [(HOST, "host.json"), (DEVICE, "device.json")] {
        assert!(!std::fs::read_to_string(bed.profile(folder).join(FOLDER).join(file)).unwrap().contains(&secret));
    }
}

#[test]
fn a_code_for_another_key_expired_or_foreign_joins_nothing() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let (host, other) = (bed.open_host(HOST, &harness), bed.open_host("voisin", &harness));
    let mut device = bed.device(DEVICE);
    // Le code de l'un présenté au socket de l'autre : la clé ne correspond pas, rien n'est remis.
    let misled = through(&code(&host), &other.socket());
    assert_eq!(device.join(&misled), Err(JoinError::Refused(PairCode::HostOffline)));
    assert!(device.joining().is_none() && other.overview().devices.is_empty());
    let late = code(&host);
    bed.advance(10 * MINUTE);
    assert_eq!(device.join(&late), Err(JoinError::Refused(PairCode::InvitationExpired)));
    let cancelled = host.invite(invite(reading())).unwrap();
    assert_eq!(host.cancel(&cancelled.view.id), Ok(true));
    assert_eq!(device.join(&cancelled.code), Err(JoinError::Refused(PairCode::InvitationCancelled)));
    assert_eq!(device.join("inser-simulation://guest/x"), Err(JoinError::NotACode));
    let own = Folder::open(&bed.profile("seul")).unwrap();
    let alone = Host::open(&own, "Atelier", "profil", harness.clone(), bed.clock(), Box::new(|| ())).unwrap();
    alone.start().unwrap();
    let mut itself = device::Device::open(&own, ClientKind::Desktop, bed.clock()).unwrap();
    assert_eq!(itself.join(&code(&alone)), Err(JoinError::Own));
    // Un profil rangé au même chemin sur un autre ordinateur n'est pas cette copie.
    let same_path = through(&code(&host), &alone.socket());
    assert_eq!(itself.join(&same_path), Err(JoinError::Elsewhere));
    let absent = through(&code(&host), std::path::Path::new("/Users/ailleurs/nearby/s"));
    assert_eq!(itself.join(&absent), Err(JoinError::Elsewhere));
    assert!(host.overview().devices.is_empty());
}

#[test]
fn two_homonymous_hosts_with_the_same_projects_and_threads_never_mix() {
    let bed = Bed::new();
    let (a, b) = (FakeHarness::new("pomme"), FakeHarness::new("cerise"));
    let (host_a, host_b) = (bed.open_host("a", &a), bed.open_host("b", &b));
    let mut device = bed.device(DEVICE);
    pair(&host_a, &mut device);
    pair(&host_b, &mut device);
    assert_ne!(host_a.id(), host_b.id());
    for host in [&host_a, &host_b] {
        device.sync(host.id(), &["ses-1"]).unwrap();
        let remote = device.remote(host.id()).unwrap();
        assert_eq!((remote.label(), remote.sessions().len()), ("Atelier", 1));
        assert_eq!(remote.sessions()[0].project_id, "proj-1");
    }
    assert_eq!(texts(&device, host_a.id(), "ses-1"), ["pomme"]);
    assert_eq!(texts(&device, host_b.id(), "ses-1"), ["cerise"]);
    // Une décision sur B n'atteint que B, même avec la même carte sur les deux.
    a.ask("card-1", "+a");
    b.ask("card-1", "+b");
    device.sync(host_b.id(), &["ses-1"]).unwrap();
    let view = device.request(host_b.id(), &open_request(&device, host_b.id())).unwrap();
    assert_eq!(view.diff.lines, ["+b"]);
    device.decide(host_b.id(), &view, Decision::Allow).unwrap();
    assert_eq!((a.effects.load(Ordering::SeqCst), b.effects.load(Ordering::SeqCst)), (0, 1));
    // Retirer l'appareil de A ne touche pas B.
    assert_eq!(host_a.revoke(device.id()), Ok(true));
    assert_eq!(device.sync(host_a.id(), &["ses-1"]), Err(Code::Revoked));
    device.sync(host_b.id(), &["ses-1"]).unwrap();
    assert_eq!(texts(&device, host_b.id(), "ses-1"), ["cerise"]);
}

#[test]
fn a_host_that_hides_its_name_later_leaves_no_trace_of_it_on_the_device() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    device.sync(host.id(), &[]).unwrap();
    let kept = || std::fs::read_to_string(bed.profile(DEVICE).join(FOLDER).join("device.json")).unwrap();
    assert!(kept().contains("Atelier"));
    host.relabel("Cet ordinateur");
    device.sync(host.id(), &[]).unwrap();
    assert_eq!(device.remote(host.id()).unwrap().label(), "Cet ordinateur");
    assert!(!kept().contains("Atelier"), "l'ancien nom n'est plus écrit");
}

#[test]
fn a_thread_outside_the_granted_projects_is_neither_served_nor_read() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    let paired = pair(&host, &mut device);
    device.sync(host.id(), &["ses-1", "ses-9"]).unwrap();
    assert!(device.remote(host.id()).unwrap().sessions().iter().all(|s| s.session_id == "ses-1"));
    let reads = harness.reads.load(Ordering::SeqCst);
    let keys = Keys::load_or_create(&bed.profile(DEVICE).join(FOLDER), Role::Device).unwrap();
    let target = Target { host_id: host.id().into(), owner_generation: 1, grant_version: paired.grant_version };
    let ask = Ask::Call { contract: CONTRACT.into(), target, command: Command::Snapshot { session: "ses-9".into() } };
    let told = device::exchange(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop), &ask).unwrap().1;
    assert!(matches!(told, Ok(Tell::Refused(r)) if r.code == Code::NotFound));
    assert_eq!(harness.reads.load(Ordering::SeqCst), reads, "le journal hors périmètre n'est pas lu");
    // La même clé sous un autre type de client n'a pas ces droits.
    let target = Target { host_id: host.id().into(), owner_generation: 1, grant_version: paired.grant_version };
    let ask = Ask::Call { contract: CONTRACT.into(), target, command: Command::Sessions };
    let told = device::exchange(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Mobile), &ask).unwrap().1;
    assert!(matches!(told, Ok(Tell::Refused(r)) if r.code == Code::NotPaired));
}

#[test]
fn an_answer_cut_midway_resumes_without_gap_or_duplicate() {
    let bed = Bed::new();
    let harness = FakeHarness::new("0");
    let host = bed.open_host(HOST, &harness);
    let wire = Wirecut::new(bed.base.path(), host.socket());
    let mut device = bed.device(DEVICE);
    device.join(&through(&code(&host), &wire.socket)).unwrap();
    device.sync(host.id(), &["ses-1"]).unwrap();
    for n in 1..=30 {
        harness.say("ses-1", &format!("{n} {}", "x".repeat(1000)));
    }
    // `hello` et `sessions` passent ; la page est coupée au milieu, deux fois de suite.
    for _ in 0..2 {
        wire.pass(2);
        wire.cut_after(9_000);
    }
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::HostOffline));
    assert_eq!(seqs(&device, host.id(), "ses-1"), [1], "rien d'incomplet n'est montré");
    harness.say("ses-1", "31");
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(seqs(&device, host.id(), "ses-1"), (1..=32).collect::<Vec<_>>());
    let firsts: Vec<String> =
        texts(&device, host.id(), "ses-1").iter().map(|t| t.split(' ').next().unwrap().to_owned()).collect();
    assert_eq!(firsts, (0..=31).map(|n| n.to_string()).collect::<Vec<_>>());
}

#[test]
fn revoking_cuts_a_read_in_progress_and_clears_the_device() {
    let bed = Bed::new();
    let harness = FakeHarness::new("0");
    for n in 0..50 {
        harness.say("ses-1", &format!("{n} {}", "x".repeat(16_000)));
    }
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    let paired = pair(&host, &mut device);
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert!(!texts(&device, host.id(), "ses-1").is_empty());
    // Un lecteur lent : il demande un instantané de près d'un mégaoctet et n'en lit que le début.
    let keys = Keys::load_or_create(&bed.profile(DEVICE).join(FOLDER), Role::Device).unwrap();
    let mut slow = connect(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop)).unwrap();
    let target = Target { host_id: host.id().into(), owner_generation: 1, grant_version: paired.grant_version };
    let ask = Ask::Call { contract: CONTRACT.into(), target, command: Command::Snapshot { session: "ses-1".into() } };
    wire::send(&mut slow.tls, &ask, ASK_MAX).unwrap();
    let mut start = [0u8; 4096];
    slow.tls.read_exact(&mut start).unwrap();
    let announced = u32::from_be_bytes(start[..4].try_into().unwrap()) as usize;
    assert!(announced > 700_000);
    let asked = Instant::now();
    assert_eq!(host.revoke(device.id()), Ok(true));
    assert!(asked.elapsed() < Duration::from_secs(2), "le retrait n'attend pas le lecteur");
    let mut rest = Vec::new();
    let ended = slow.tls.read_to_end(&mut rest);
    assert!(start.len() + rest.len() < announced / 2, "{} octets lus sur {announced}, {ended:?}", rest.len());
    // Le prochain appel dit pourquoi, et tout ce qui venait de l'hôte disparaît.
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::Revoked));
    let remote = device.remote(host.id()).unwrap();
    assert_eq!(remote.state(), LinkState::Revoked);
    assert!(remote.sessions().is_empty() && remote.timeline("ses-1").is_none() && remote.welcome().is_none());
    // Rien de l'hôte n'a jamais été écrit sur le disque de l'appareil, et le retrait survit à une relance.
    let kept = std::fs::read_to_string(bed.profile(DEVICE).join(FOLDER).join("device.json")).unwrap();
    assert!(!kept.contains("Fil de") && !kept.contains("xxxx"), "{kept}");
    let id = host.id().to_owned();
    drop(device);
    assert_eq!(bed.device(DEVICE).remote(&id).unwrap().state(), LinkState::Revoked);
    let row = &host.overview().devices[0];
    assert_eq!(row.view.state, DeviceState::Revoked);
    assert!(row.rights.as_ref().unwrap().applied_at_ms.is_some(), "l'appareil a reçu son retrait");
}

#[test]
fn a_follower_is_told_about_changes_then_about_the_revocation() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    let watcher = device.watcher(host.id(), device::Stop::default()).unwrap();
    let (tell, told) = mpsc::channel();
    let follow = std::thread::spawn(move || watcher.run(|s| tell.send(s).unwrap()));
    let next = || told.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), Signal::Changed);
    assert!(host.overview().devices[0].connected);
    host.poke();
    assert_eq!(next(), Signal::Changed);
    host.revoke(device.id()).unwrap();
    assert_eq!(next(), Signal::Closed(Code::Revoked));
    assert_eq!(follow.join().unwrap(), Signal::Closed(Code::Revoked));
    assert!(!host.overview().devices[0].connected);
}

/// Un hôte dont chaque annonce au propriétaire se compte.
fn told_host(bed: &Bed) -> (Host, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let told = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = told.clone();
    let folder = Folder::open(&bed.profile(HOST)).unwrap();
    let on_change = Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    let host = Host::open(&folder, "Atelier", "profil", FakeHarness::new("cerise"), bed.clock(), on_change).unwrap();
    host.start().unwrap();
    (host, told)
}

/// Attend sans rien demander à l'hôte : c'est à lui de prévenir.
fn until(what: &str, limit: Duration, done: impl Fn() -> bool) {
    let limit = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < limit, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_owner_learns_a_first_read_a_follow_and_its_end_and_nothing_else() {
    let bed = Bed::new();
    let (host, told) = told_host(&bed);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    let seen = || told.load(Ordering::SeqCst);
    let before = seen();
    device.sync(host.id(), &["ses-1"]).unwrap();
    let first = seen();
    assert!(first <= before + 1 && host.overview().devices[0].last_seen_ms.is_some());
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(seen(), first, "une lecture de plus n'annonce rien");
    assert!(!host.overview().devices[0].connected && host.followers().is_empty(), "lire n'est pas suivre");

    let stop = device::Stop::default();
    let watcher = device.watcher(host.id(), stop.clone()).unwrap();
    let follow = std::thread::spawn(move || watcher.run(drop));
    until("la connexion", Duration::from_secs(5), || seen() == first + 1);
    assert_eq!(host.followers(), [device.id().to_owned()].into());
    // Le premier suivi part ; le second du même appareil le remplace sans rien annoncer de sa fin.
    let again = device.watcher(host.id(), device::Stop::default()).unwrap();
    let next = std::thread::spawn(move || again.run(drop));
    follow.join().unwrap();
    until("le remplaçant", Duration::from_secs(5), || seen() == first + 2);
    assert!(host.overview().devices[0].connected);
    // Le retrait, puis sa remise à l'appareil.
    host.revoke(device.id()).unwrap();
    next.join().unwrap();
    until("la fin", Duration::from_secs(5), || host.overview().devices[0].rights.as_ref().unwrap().applied_at_ms.is_some());
    assert!(host.followers().is_empty() && seen() > first + 2);
}

#[test]
fn a_device_that_leaves_without_a_word_is_gone_within_seconds() {
    let bed = Bed::new();
    let (host, told) = told_host(&bed);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    let stop = device::Stop::default();
    let watcher = device.watcher(host.id(), stop.clone()).unwrap();
    let follow = std::thread::spawn(move || watcher.run(drop));
    until("la connexion", Duration::from_secs(5), || !host.followers().is_empty());
    let before = told.load(Ordering::SeqCst);
    // Rien ne change chez l'hôte : le prochain signe n'aurait lieu que dans une demi-minute.
    stop.stop();
    follow.join().unwrap();
    until("la coupure", Duration::from_secs(8), || host.followers().is_empty());
    until("elle s'annonce", Duration::from_secs(1), || told.load(Ordering::SeqCst) == before + 1);
}

/// Une app gelée garde sa ligne ouverte et ne dit plus rien.
#[test]
fn a_frozen_device_is_gone_and_one_that_never_answered_keeps_its_follow() {
    let bed = Bed::new();
    let (host, _told) = told_host(&bed);
    let follow = |name: &str, answers: bool| {
        let mut device = bed.device(name);
        pair(&host, &mut device);
        let keys = Keys::load_or_create(&bed.profile(name).join(FOLDER), Role::Device).unwrap();
        let mut line = connect(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop)).unwrap();
        let ask = Ask::Watch { contract: CONTRACT.into(), target: first_target(host.id()), name: None };
        wire::send(&mut line.tls, &ask, ASK_MAX).unwrap();
        assert!(matches!(wire::receive::<Tell>(&mut line.tls, TELL_MAX).unwrap(), Tell::Changed));
        if answers {
            wire::echo(&mut line.tls).unwrap();
        }
        (device.id().to_owned(), line)
    };
    let (frozen, _one) = follow("gelé", true);
    let (older, _two) = follow("ancien", false);
    // La première réponse est entendue ; ensuite, plus rien ne vient, sauf les signes de l'hôte.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(host.followers(), [frozen.clone(), older.clone()].into());
    host.poke();
    until("le silence se voit", Duration::from_secs(12), || !host.followers().contains(&frozen));
    assert_eq!(host.followers(), [older].into(), "un appareil d'avant ne sait pas répondre");
}

#[test]
fn a_name_is_shown_kept_and_forgotten_with_the_access() {
    let bed = Bed::new();
    let (host, _told) = told_host(&bed);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    let keys = Keys::load_or_create(&bed.profile(DEVICE).join(FOLDER), Role::Device).unwrap();
    let follow = |host: &Host, name: Option<&str>| {
        let mut line = connect(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop)).unwrap();
        let ask = Ask::Watch { contract: CONTRACT.into(), target: first_target(host.id()), name: name.map(str::to_owned) };
        wire::send(&mut line.tls, &ask, ASK_MAX).unwrap();
        assert!(matches!(wire::receive::<Tell>(&mut line.tls, TELL_MAX).unwrap(), Tell::Changed), "le suivi marche toujours");
        host.overview().devices[0].name.clone()
    };
    assert_eq!(follow(&host, None), None);
    assert_eq!(follow(&host, Some("iPhone Duo")).as_deref(), Some("iPhone Duo"));
    // Sans nom, ou avec un nom qui ne s'affiche pas, le précédent reste.
    let long = "é".repeat(41);
    for bad in [None, Some(""), Some("  "), Some(" iPhone"), Some("a\nb"), Some("a\u{202e}b"), Some("a\u{2028}b"), Some(long.as_str())] {
        assert_eq!(follow(&host, bad).as_deref(), Some("iPhone Duo"), "{bad:?}");
    }
    let family = "👩‍👩‍👧 été";
    assert_eq!(follow(&host, Some(family)).as_deref(), Some(family));
    assert_eq!(follow(&host, Some(&long[2..])).map(|n| n.chars().count()), Some(40));
    follow(&host, Some("iPhone Duo"));
    drop(host);
    let host = bed.open_host(HOST, &FakeHarness::new("cerise"));
    assert_eq!(host.overview().devices[0].name.as_deref(), Some("iPhone Duo"), "gardé d'une relance à l'autre");
    host.revoke(device.id()).unwrap();
    assert_eq!(host.overview().devices[0].name, None);
    let kept = std::fs::read_to_string(bed.profile(HOST).join(FOLDER).join("host.json")).unwrap();
    assert!(!kept.contains("iPhone Duo"), "{kept}");
}

/// `remote: off` : l'accès laissé ouvert ne se rouvre pas, celui qui est ouvert se coupe à la
/// lecture suivante, et la règle retirée rend le choix du propriétaire.
#[test]
fn un_acces_laisse_ouvert_ne_se_rouvre_pas() {
    const FERME: &str = r#"{"schema": 1, "organization": "Exemple", "remote": "off"}"#;
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    crate::policy::with_rules(FERME, || {
        assert_eq!(host.invite(invite(answering())).err(), Some(PairCode::HostOffline));
        host.overview();
        assert!(!host.is_listening() && !host.socket().exists() && host.was_open());
        assert_eq!(host.start(), Err("Exemple does not allow remote access to this computer.".into()));
        assert!(!host.socket().exists());
    });
    drop(host);
    let host = bed.host(HOST, &harness);
    crate::policy::with_rules(FERME, || assert!(host.was_open() && host.start().is_err() && !host.is_listening()));
    host.start().unwrap();
    assert!(host.is_listening());
}

#[test]
fn a_restart_keeps_rights_and_receipts_and_a_new_epoch_forces_a_snapshot() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    harness.ask("card-1", "+x");
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    let receipt = device.decide(host.id(), &view, Decision::Allow).unwrap();
    let id = host.id().to_owned();
    drop(host);
    assert_eq!(device.sync(&id, &["ses-1"]), Err(Code::HostOffline));
    harness.say("ses-1", "après");
    let host = bed.host(HOST, &harness);
    assert!(host.was_open() && !host.is_listening() && host.id() == id);
    host.start().unwrap();
    device.sync(&id, &["ses-1"]).unwrap();
    assert_eq!(texts(&device, &id, "ses-1"), ["cerise", "après"]);
    assert_eq!(seqs(&device, &id, "ses-1"), [1, 2]);
    let kept = guard_receipt(&bed, device.id(), &receipt.key);
    assert!(kept.contains("commandSha256") && !kept.contains("Écrire"), "le reçu ne garde pas le contenu");
    // Un fichier altéré n'ouvre rien et reste en place.
    drop(host);
    let file = bed.profile(HOST).join(FOLDER).join("host.json");
    std::fs::write(&file, "{}").unwrap();
    let folder = Folder::open(&bed.profile(HOST)).unwrap();
    assert!(Host::open(&folder, "Atelier", "profil", harness, bed.clock(), Box::new(|| ())).is_err());
    assert_eq!(std::fs::read_to_string(file).unwrap(), "{}");
}

fn guard_receipt(bed: &Bed, device: &str, key: &str) -> String {
    let file = std::fs::read_to_string(bed.profile(HOST).join(FOLDER).join("host.json")).unwrap();
    let file: serde_json::Value = serde_json::from_str(&file).unwrap();
    let receipts = file["authority"]["receipts"].as_array().unwrap();
    receipts.iter().find(|r| r["device"] == device && r["key"] == key).unwrap().to_string()
}

// ---------- décision unique ----------

/// Un hôte, un appareil associé, une demande ouverte relue.
fn asked(bed: &Bed) -> (Arc<FakeHarness>, Host, device::Device, super::super::RequestView) {
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    harness.ask("card-1", "+x");
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    (harness, host, device, view)
}

#[test]
fn a_device_decision_has_one_effect_and_both_sides_agree() {
    let bed = Bed::new();
    let (harness, host, mut device, view) = asked(&bed);
    let receipt = device.decide(host.id(), &view, Decision::Allow).unwrap();
    assert_eq!((receipt.request_id.as_deref(), receipt.revision), (Some(view.request_id.as_str()), Some(1)));
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
    // Le poste arrive ensuite : la carte n'est plus ouverte.
    assert!(!harness.answer_here("card-1", Decision::Deny));
    let after = device.request(host.id(), &view.request_id).unwrap();
    let resolution = after.resolution.unwrap();
    assert_eq!((resolution.decision, resolution.by), (Decision::Allow, ResolvedBy::Device));
    assert_eq!(device.decide(host.id(), &view, Decision::Deny), Err(Blocked::Refused(Code::RequestResolved)));
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert!(device.remote(host.id()).unwrap().timeline("ses-1").unwrap().active().is_empty());
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn a_mobile_client_answers_once_through_the_same_path_and_its_code_serves_no_computer() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mobile = || host.invite(Invite { client: ClientKind::Mobile, ..invite(answering()) }).unwrap().code.to_string();
    let mut computer = bed.device("poste");
    assert_eq!(computer.join(&mobile()), Err(JoinError::Refused(PairCode::DestinationMismatch)));
    let folder = Folder::open(&bed.profile("telephone")).unwrap();
    let mut phone = device::Device::open(&folder, ClientKind::Mobile, bed.clock()).unwrap();
    phone.join(&mobile()).unwrap();
    harness.ask("card-1", "+x");
    phone.sync(host.id(), &["ses-1"]).unwrap();
    let view = phone.request(host.id(), &open_request(&phone, host.id())).unwrap();
    let receipt = phone.decide(host.id(), &view, Decision::Deny).unwrap();
    assert_eq!((receipt.client, receipt.decision), (ClientKind::Mobile, Some(Decision::Deny)));
    assert!(!harness.answer_here("card-1", Decision::Allow));
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn an_answer_given_on_the_host_first_wins_and_says_so() {
    let bed = Bed::new();
    let (harness, host, mut device, view) = asked(&bed);
    assert!(harness.answer_here("card-1", Decision::Deny));
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Refused(Code::RequestResolved)));
    let after = device.request(host.id(), &view.request_id).unwrap();
    assert_eq!(after.resolution.map(|r| (r.decision, r.by)), Some((Decision::Deny, ResolvedBy::Host)));
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn simultaneous_answers_from_the_host_and_two_devices_have_one_effect() {
    for round in 0..12 {
        let bed = Bed::new();
        let (harness, host, mut device, view) = asked(&bed);
        *harness.delay.lock().unwrap() = Duration::from_millis(3);
        let mut second = bed.device("second");
        pair(&host, &mut second);
        second.sync(host.id(), &["ses-1"]).unwrap();
        let start = std::sync::Barrier::new(3);
        let (here, first, other) = std::thread::scope(|s| {
            let here = s.spawn(|| {
                start.wait();
                std::thread::sleep(Duration::from_millis(round));
                harness.answer_here("card-1", Decision::Deny)
            });
            let first = s.spawn(|| {
                start.wait();
                device.decide(host.id(), &view, Decision::Allow)
            });
            let other = s.spawn(|| {
                start.wait();
                second.decide(host.id(), &view, Decision::Deny)
            });
            (here.join().unwrap(), first.join().unwrap(), other.join().unwrap())
        });
        assert_eq!(harness.effects.load(Ordering::SeqCst), 1, "tour {round}");
        assert_eq!(usize::from(here) + usize::from(first.is_ok()) + usize::from(other.is_ok()), 1, "tour {round}");
        for lost in [first.err(), other.err()].into_iter().flatten() {
            assert_eq!(lost, Blocked::Refused(Code::RequestResolved));
        }
    }
}

#[test]
fn a_changed_stale_incomplete_or_revoked_request_is_refused_without_effect() {
    let bed = Bed::new();
    let (harness, host, mut device, view) = asked(&bed);
    // La demande change après la lecture.
    harness.bench.lock().unwrap().board.asked[0].detail = vec!["+y".into()];
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Refused(Code::RevisionChanged)));
    let view = device.request(host.id(), &view.request_id).unwrap();
    assert_eq!((view.revision, view.diff.lines.as_slice()), (2, &["+y".to_owned()][..]));
    // Lue en partie seulement par l'hôte.
    harness.bench.lock().unwrap().board.asked[0].incomplete = true;
    let partial = device.request(host.id(), &view.request_id).unwrap();
    assert!(partial.diff.truncated);
    assert_eq!(device.decide(host.id(), &partial, Decision::Allow), Err(Blocked::Refused(Code::DiffIncomplete)));
    harness.bench.lock().unwrap().board.asked[0].incomplete = false;
    let view = device.request(host.id(), &view.request_id).unwrap();
    // Trop ancienne pour une réponse à distance ; l'accès, lui, vaut encore.
    bed.advance(REMOTE_DECISION_MS);
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Refused(Code::RequestExpired)));
    // Appareil retiré.
    host.revoke(device.id()).unwrap();
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Link(LinkState::Revoked)));
    assert_eq!(harness.effects.load(Ordering::SeqCst), 0);
}

#[test]
fn a_request_that_commits_the_host_is_approved_there_and_can_only_be_denied_from_a_device() {
    let bed = Bed::new();
    let (harness, host, mut device, _) = asked(&bed);
    harness.bench.lock().unwrap().board.asked[0].deny_only = true;
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    // Dit avant la réponse : l'appareil n'a pas à proposer un accord qui sera refusé.
    assert!(view.deny_only);
    assert_eq!(serde_json::to_value(&view).unwrap()["denyOnly"], true);
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Refused(Code::DecideOnHost)));
    assert_eq!(harness.effects.load(Ordering::SeqCst), 0);
    assert!(device.remote(host.id()).unwrap().uncertain().is_none(), "rien n'est parti, rien n'est incertain");
    assert!(device.decide(host.id(), &view, Decision::Deny).is_ok());
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn a_replayed_answer_returns_the_same_receipt_and_never_acts_twice() {
    let bed = Bed::new();
    let (harness, host, device, view) = asked(&bed);
    let keys = Keys::load_or_create(&bed.profile(DEVICE).join(FOLDER), Role::Device).unwrap();
    let grant = host.overview().devices[0].view.grant_version;
    let send = |decision| {
        let command = Command::Decide {
            session: "ses-1".into(),
            request: view.request_id.clone(),
            revision: 1,
            decision,
            key: "k1".into(),
        };
        let target = Target { host_id: host.id().into(), owner_generation: 1, grant_version: grant };
        let ask = Ask::Call { contract: CONTRACT.into(), target, command };
        device::exchange(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop), &ask).unwrap().1.unwrap()
    };
    let receipt = |told| match told {
        Tell::Reply(reply) => serde_json::to_string(&reply).unwrap(),
        other => panic!("{other:?}"),
    };
    let first = receipt(send(Decision::Allow));
    assert_eq!(receipt(send(Decision::Allow)), first);
    assert!(matches!(send(Decision::Deny), Tell::Refused(r) if r.code == Code::KeyConflict));
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
    drop(device);
}

#[test]
fn a_lost_answer_is_uncertain_survives_both_restarts_and_is_settled_by_its_receipt() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let wire = Wirecut::new(bed.base.path(), host.socket());
    let mut device = bed.device(DEVICE);
    device.join(&through(&code(&host), &wire.socket)).unwrap();
    harness.ask("card-1", "+x");
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    // `hello` et la relecture passent, puis la ligne tombe après la poignée de main de la décision.
    wire.pass(2);
    wire.cut_after(700);
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Uncertain));
    wait_for(|| harness.effects.load(Ordering::SeqCst) == 1);
    let id = host.id().to_owned();
    drop(device);
    drop(host);
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    assert!(device.remote(&id).unwrap().uncertain().is_some());
    device.sync(&id, &["ses-1"]).unwrap();
    assert_eq!(device.decide(&id, &view, Decision::Allow), Err(Blocked::Uncertain), "rien ne repart");
    let receipt = device.reconcile(&id).unwrap().unwrap();
    assert_eq!(receipt.decision, Some(Decision::Allow));
    assert!(device.remote(&id).unwrap().uncertain().is_none());
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
    drop(host);
}

#[test]
fn an_unreachable_host_leaves_nothing_uncertain() {
    let bed = Bed::new();
    let (harness, host, mut device, view) = asked(&bed);
    let id = host.id().to_owned();
    host.stop().unwrap();
    assert_eq!(device.decide(&id, &view, Decision::Allow), Err(Blocked::Link(LinkState::Offline)));
    assert!(device.remote(&id).unwrap().uncertain().is_none());
    host.start().unwrap();
    device.sync(&id, &["ses-1"]).unwrap();
    assert!(device.decide(&id, &view, Decision::Allow).is_ok());
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn a_decision_the_harness_never_confirmed_stays_uncertain_until_a_proof_or_the_owner() {
    for (fate, evidence, expected) in [
        (Fate::AppliedThenLost, Some(true), Ok(())),
        (Fate::LostBefore, Some(false), Err(Blocked::Refused(Code::ReceiptUnknown))),
    ] {
        let bed = Bed::new();
        let (harness, host, mut device, view) = asked(&bed);
        harness.bench.lock().unwrap().fate = fate;
        assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Uncertain));
        assert_eq!(device.reconcile(host.id()), Some(Err(Blocked::Uncertain)));
        assert_eq!(host.overview().uncertain.len(), 1);
        // L'hôte redémarre avant toute preuve : la question reste posée.
        let id = host.id().to_owned();
        drop(host);
        let host = bed.open_host(HOST, &harness);
        assert_eq!(host.overview().uncertain.len(), 1);
        assert_eq!(device.reconcile(&id), Some(Err(Blocked::Uncertain)));
        harness.bench.lock().unwrap().evidence = evidence;
        assert_eq!(device.reconcile(&id).unwrap().map(drop), expected);
        assert!(host.overview().uncertain.is_empty());
    }
    // Sans aucune preuve, le propriétaire tranche après avoir relu le fil.
    let bed = Bed::new();
    let (harness, host, mut device, view) = asked(&bed);
    harness.bench.lock().unwrap().fate = Fate::AppliedThenLost;
    assert_eq!(device.decide(host.id(), &view, Decision::Allow), Err(Blocked::Uncertain));
    let order = host.overview().uncertain[0].clone();
    assert_eq!(host.settle(order.device(), order.key(), true), Ok(true));
    assert_eq!(host.settle(order.device(), order.key(), true), Ok(false));
    assert!(device.reconcile(host.id()).unwrap().is_ok());
    assert_eq!(harness.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn the_prepared_notification_holds_nothing_private_and_opens_only_for_its_device() {
    let bed = Bed::new();
    let (_harness, host, mut device, view) = asked(&bed);
    let prepared = host.alerts(device.id());
    assert_eq!(prepared.len(), 1);
    let json = serde_json::to_value(&prepared[0]).unwrap();
    // L'ordre dépend des options de `serde_json` choisies par les paquets compilés ensemble.
    let mut fields: Vec<&String> = json.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["alert", "contract"]);
    let alert = prepared[0].alert.clone();
    assert!(alert.len() == 32 && alert.bytes().all(|b| b.is_ascii_hexdigit()));
    let private = ["Atelier", "Fil", "Écrire", "src/lib.rs", "ses-1", "proj-1", "demo", host.id(), device.id(), &view.request_id];
    for word in private {
        assert!(!json.to_string().contains(word), "{word} dans {json}");
    }
    // La même demande garde la même alerte ; un appareil retiré n'en a plus.
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(host.alerts(device.id()), prepared);
    host.revoke(device.id()).unwrap();
    assert!(host.alerts(device.id()).is_empty());
}

// ---------- hôte qui ne sert pas, écritures refusées ----------

#[test]
fn a_harness_that_lacks_what_is_needed_is_refused_with_its_reason() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    device.sync(host.id(), &["ses-1"]).unwrap();
    harness.bench.lock().unwrap().offer = Err(Unserved::Unsupported);
    assert_eq!(host.overview().unserved, Some(Unserved::Unsupported));
    assert!(host.invite(invite(reading())).is_err());
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(device.unserved(host.id()), Some(Unserved::Unsupported));
    assert!(device.remote(host.id()).unwrap().sessions().is_empty());
    // L'association n'est pas perdue : les fils reviennent avec le harness.
    harness.bench.lock().unwrap().offer = Ok(answering());
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!((device.unserved(host.id()), texts(&device, host.id(), "ses-1").len()), (None, 1));
    // Une opération que l'hôte n'offre pas ne peut pas être accordée.
    harness.bench.lock().unwrap().offer = Ok(reading());
    assert_eq!(host.invite(invite(answering())).err(), Some(PairCode::ConsentInvalid));
}

#[test]
fn a_right_that_cannot_be_written_is_not_given_and_a_removal_still_cuts() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    let code = code(&host);
    let dir = bed.profile(HOST).join(FOLDER);
    let lock = |mode| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    lock(0o500);
    assert!(host.invite(invite(reading())).is_err());
    let mut late = bed.device("second");
    let joined = late.join(&code);
    let revoked = host.revoke(device.id());
    lock(0o700);
    assert_eq!(joined, Err(JoinError::Refused(PairCode::Uncertain)));
    assert!(revoked.unwrap_err().contains("restart"));
    assert_eq!(device.sync(host.id(), &[]), Err(Code::Revoked));
    // L'association non écrite n'a pas eu lieu : le reçu le dit et le code reste utilisable.
    assert_eq!(late.resume_join(), Some(Err(JoinError::Refused(PairCode::ReceiptUnknown))));
    assert!(late.join(&code).is_ok());
}

#[test]
fn an_interrupted_pairing_is_settled_by_its_receipt_after_a_restart() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let wire = Wirecut::new(bed.base.path(), host.socket());
    let mut device = bed.device(DEVICE);
    wire.cut_after(700);
    let joined = device.join(&through(&code(&host), &wire.socket));
    assert_eq!(joined, Err(JoinError::Refused(PairCode::Uncertain)));
    assert_eq!(device.join(&code(&host)), Err(JoinError::Pending));
    wait_for(|| host.overview().devices.len() == 1);
    drop(device);
    let mut device = bed.device(DEVICE);
    assert_eq!(device.joining(), Some("Atelier"));
    let paired = device.resume_join().unwrap().unwrap();
    assert_eq!(paired.device, device.id());
    device.sync(host.id(), &["ses-1"]).unwrap();
    let states: Vec<InvitationState> = host.overview().invitations.iter().map(|i| i.state).collect();
    assert_eq!(states, [InvitationState::Consumed, InvitationState::Pending]);
}

#[test]
fn rights_shrink_expire_and_all_leave_at_once() {
    let bed = Bed::new();
    let (_harness, host, mut device, view) = asked(&bed);
    host.restrict(device.id(), ["proj-1".to_owned()].into(), reading()).unwrap();
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert!(!device.remote(host.id()).unwrap().can(super::super::Operation::DecisionOnce));
    assert!(device.decide(host.id(), &view, Decision::Allow).is_err());
    bed.advance(HOUR);
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::GrantExpired));
    assert!(device.remote(host.id()).unwrap().sessions().is_empty());
    pair(&host, &mut device);
    device.sync(host.id(), &["ses-1"]).unwrap();
    host.revoke_all().unwrap();
    assert_eq!(device.sync(host.id(), &["ses-1"]), Err(Code::GenerationChanged));
}

#[test]
fn a_silent_or_oversized_peer_is_dropped_without_blocking_the_others() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    let silent = std::os::unix::net::UnixStream::connect(host.socket()).unwrap();
    let mut noisy = std::os::unix::net::UnixStream::connect(host.socket()).unwrap();
    noisy.write_all(&[0xff; 512]).unwrap();
    device.sync(host.id(), &["ses-1"]).unwrap();
    let keys = Keys::ephemeral(Role::Device).unwrap();
    let mut large = connect(&keys, &Route::Here(host.socket()), host.id(), Purpose::Thread).unwrap();
    large.tls.write_all(&u32::MAX.to_be_bytes()).unwrap();
    large.tls.flush().unwrap();
    assert!(wire::receive::<Tell>(&mut large.tls, TELL_MAX).is_err());
    drop(silent);
    device.sync(host.id(), &["ses-1"]).unwrap();
}

fn wait_for(done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < until, "délai dépassé");
        std::thread::sleep(Duration::from_millis(5));
    }
}
