//! Le lien vers un seul fil, lu par le transport local sans association.

use std::io::Read as _;
use std::time::Duration;

use super::super::super::{ClientKind, Code, Command, Target, CONTRACT};
use super::super::code::ThreadLink;
use super::super::device::{connect, exchange};
use super::super::keys::{Keys, Role};
use super::super::reader::{ReadError, Reader};
use super::super::tls::Purpose;
use super::super::tunnel::Route;
use super::super::wire::{self, Ask, Tell, ASK_MAX};
use super::bed::*;
use crate::harness::guest::thread::{self, prepare, Author, Capture, Message, Preview};
use crate::harness::guest::{Refusal, State};

fn capture(turns: u32, text: &str) -> Capture {
    let messages = (1..=turns).map(|turn| Message { turn, author: Author::Agent, text: format!("{turn} {text}") });
    Capture { session: "ses-1".into(), title: "Fil témoin".into(), messages: messages.collect(), ..Capture::default() }
}

/// Un lecteur neuf, comme une autre copie d'Inser.
fn reader() -> Reader {
    Reader::new().unwrap()
}

fn preview(turns: u32, shared: u32, text: &str) -> Preview {
    prepare(&capture(turns, text), shared, &[]).unwrap()
}

#[test]
fn a_reader_opens_only_the_shared_thread_and_never_becomes_a_device() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host("hote", &harness);
    let link = host.share(&preview(3, 2, "mot"), HOUR).unwrap();
    let copied = ThreadLink::parse(&link.url().unwrap()).unwrap();
    let cover = reader().open(&copied).unwrap();
    assert_eq!((cover.title.as_str(), cover.last_turn, cover.pages), ("Fil témoin", 2, 1));
    let page = reader().page(&copied, 0).unwrap();
    assert_eq!(page.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["1 mot", "2 mot"]);
    // Le fil continue : le lien ne suit pas.
    harness.say("ses-1", "tour suivant");
    assert_eq!(reader().open(&copied).unwrap(), cover);
    for want in [
        thread::Ask::Turn { turn: 3 },
        thread::Ask::Thread { id: "ses-9".into() },
        thread::Ask::Version { id: "v2".into() },
        thread::Ask::Live,
        thread::Ask::Project,
        thread::Ask::Write,
    ] {
        assert_eq!(reader().ask(&copied, want.clone()), Err(ReadError::Refused(Refusal::Outside)), "{want:?}");
    }
    assert!(host.overview().devices.is_empty(), "un lecteur n'est pas un appareil");
    // Trois lecteurs jusqu'ici, refus exclus ; un autre qui vérifie son lien plusieurs fois compte une fois.
    assert_eq!(host.shares(Some("ses-1"))[0].opened, 3);
    let steady = reader();
    for _ in 0..3 {
        steady.open(&copied).unwrap();
        steady.page(&copied, 0).unwrap();
    }
    assert_eq!(host.shares(Some("ses-1"))[0].opened, 4);
    // Le lien masqué et `Debug` ne livrent pas le secret.
    assert!(!format!("{copied:?} {}", copied.masked()).contains(&copied.token));
}

#[test]
fn a_device_right_and_a_link_right_never_replace_each_other() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host("hote", &harness);
    let mut device = bed.device("appareil");
    let paired = pair(&host, &mut device);
    let link = host.share(&preview(1, 1, "mot"), HOUR).unwrap();
    let keys = Keys::load_or_create(&bed.profile("appareil").join(super::super::FOLDER), Role::Device).unwrap();
    // L'appareil associé, par son protocole, n'ouvre pas le lien, même avec son secret.
    let ask = Ask::Thread {
        contract: thread::CONTRACT.into(),
        share: link.share().into(),
        token: link.token.clone(),
        want: thread::Ask::Open,
    };
    let told = exchange(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop), &ask).unwrap().1;
    assert!(matches!(told, Ok(Tell::ThreadRefused(code)) if code == "outside"));
    // La même clé d'appareil, par le protocole d'un lecteur, n'atteint aucune méthode d'appareil.
    let target = Target { host_id: host.id().into(), owner_generation: 1, grant_version: paired.grant_version };
    let ask = Ask::Call { contract: CONTRACT.into(), target, command: Command::Sessions };
    let told = exchange(&keys, &Route::Here(host.socket()), host.id(), Purpose::Thread, &ask).unwrap().1;
    assert!(matches!(told, Ok(Tell::Refused(r)) if r.code == Code::NotPaired));
    // Retirer l'appareil ne ferme pas le lien, et l'inverse.
    host.revoke(device.id()).unwrap();
    assert!(reader().open(&link).is_ok());
    pair(&host, &mut device);
    host.revoke_share(link.share()).unwrap();
    assert!(device.sync(host.id(), &["ses-1"]).is_ok());
}

#[test]
fn a_link_revoked_during_a_read_stops_that_read() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host("hote", &harness);
    // Assez de messages courts pour une page plus grande que ce que le socket retient.
    let link = host.share(&preview(2, 2, &"é".repeat(16_000)), HOUR).unwrap();
    let keys = Keys::ephemeral(Role::Device).unwrap();
    let mut slow = connect(&keys, &Route::Here(host.socket()), host.id(), Purpose::Thread).unwrap();
    let ask = Ask::Thread {
        contract: thread::CONTRACT.into(),
        share: link.share().into(),
        token: link.token.clone(),
        want: thread::Ask::Page { index: 0 },
    };
    wire::send(&mut slow.tls, &ask, ASK_MAX).unwrap();
    let mut start = [0u8; 512];
    slow.tls.read_exact(&mut start).unwrap();
    let announced = u32::from_be_bytes(start[..4].try_into().unwrap()) as usize;
    assert_eq!(host.revoke_share(link.share()), Ok(true));
    let mut rest = Vec::new();
    let _ = slow.tls.read_to_end(&mut rest);
    // Sous Linux, le socket retient environ 200 Kio : la page entière a pu partir avant le retrait.
    let whole = cfg!(target_os = "linux") && start.len() + rest.len() == announced + 4;
    assert!(whole || start.len() + rest.len() < announced, "la page n'est jamais complète");
    assert_eq!(reader().page(&link, 0), Err(ReadError::Refused(Refusal::Revoked)));
    assert_eq!(host.shares(None)[0].state, State::Revoked);
}

#[test]
fn a_link_ends_with_time_with_access_and_with_a_wrong_secret() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.host("hote", &harness);
    assert_eq!(host.share(&preview(1, 1, "mot"), HOUR), Err(Refusal::NoService), "accès fermé");
    host.start().unwrap();
    let link = host.share(&preview(1, 1, "mot"), HOUR).unwrap();
    let mut wrong = link.clone();
    wrong.token = "0".repeat(64);
    assert_eq!(reader().open(&wrong), Err(ReadError::Refused(Refusal::NotFound)));
    host.stop().unwrap();
    assert_eq!(reader().open(&link), Err(ReadError::Unreachable));
    host.start().unwrap();
    assert!(reader().open(&link).is_ok(), "rouvrir l'accès rend un lien encore valable");
    // Le partage ne dépend pas du harness : la copie figée se lit même s'il est arrêté.
    harness.bench.lock().unwrap().offer = Err(super::super::super::live::Unserved::NotReady);
    assert!(reader().page(&link, 0).is_ok());
    bed.advance(HOUR);
    assert_eq!(reader().open(&link), Err(ReadError::Refused(Refusal::Expired)));
    std::thread::sleep(Duration::from_millis(1));
}
