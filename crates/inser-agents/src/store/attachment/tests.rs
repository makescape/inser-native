//! T231 · Brouillons qualifiés par hôte : rupture, double envoi, réponse perdue, révocation.
//! Deux hôtes synthétiques en mémoire ; aucun réseau.

use super::*;
use inser_core::harness::attachment::{Authority, Call, ClientKind, Consent, Failure, Operation, Refusal, Reply};
use inser_core::harness::mobile::{Event, HostSource, JournalSource, ProjectSource, SessionSource};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

/// Achemine chaque appel vers l'hôte désigné et lui seul.
struct Hosts {
    hosts: Vec<Authority>,
    offline: bool,
    lose_next_write: bool,
    /// La prochaine mutation n'atteint pas l'hôte.
    drop_next_write: bool,
}

impl Transport for Hosts {
    fn call(&mut self, call: &Call) -> Result<Result<Reply, Refusal>, Failure> {
        if self.offline {
            return Err(Failure::Unreachable);
        }
        let host = self
            .hosts
            .iter_mut()
            .find(|h| h.id() == call.target.host_id)
            .ok_or(Failure::Unreachable)?;
        let writes = call.command.needs().is_some_and(|o| o.writes());
        if writes && std::mem::take(&mut self.drop_next_write) {
            return Err(Failure::Lost);
        }
        let answer = host.answer(call);
        if self.lose_next_write && call.command.needs().is_some_and(|o| o.writes()) {
            self.lose_next_write = false;
            return Err(Failure::Lost);
        }
        Ok(answer)
    }
}

impl Hosts {
    fn turn(&self, id: &str) -> u32 {
        self.hosts
            .iter()
            .find(|h| h.id() == id)
            .unwrap()
            .session("ses-1")
            .unwrap()
            .turn
    }
}

fn host(id: &str) -> Authority {
    let source = HostSource {
        id: id.into(),
        label: "Atelier".into(),
        offered: Vec::new(),
        projects: vec![ProjectSource {
            id: "proj-1".into(),
            label: "demo".into(),
        }],
        sessions: vec![SessionSource {
            id: "ses-1".into(),
            project: "proj-1".into(),
            title: "Fil".into(),
            state: "idle".into(),
            turn: 1,
            journal: JournalSource {
                epoch: format!("ep-{id}"),
                retained_from: 1,
                events: vec![Event {
                    seq: 1,
                    kind: "turn.started".into(),
                    turn: Some(1),
                    request_id: None,
                    revision: None,
                    text: None,
                }],
            },
        }],
        requests: Vec::new(),
    };
    let mut authority = Authority::new(source, "profil", 1, Operation::ALL, NOW);
    let consent = Consent {
        device: "desk".into(),
        account: "acct".into(),
        client: ClientKind::Desktop,
        host_id: id.into(),
        profile: "profil".into(),
        owner_generation: 1,
        projects: ["proj-1".to_string()].into(),
        operations: Operation::ALL.into_iter().collect(),
        duration_ms: HOUR,
    };
    authority.consent(consent).unwrap();
    authority
}

fn setup() -> (RemoteWork, Hosts) {
    let mut hosts = Hosts {
        hosts: vec![host("host-a"), host("host-b")],
        offline: false,
        lose_next_write: false,
        drop_next_write: false,
    };
    let mut work = RemoteWork::new(Desk::new("desk", "acct", ClientKind::Desktop));
    for h in ["host-a", "host-b"] {
        work.attach(h, "Atelier");
        work.sync(&mut hosts, h, &["ses-1"], NOW).unwrap();
    }
    (work, hosts)
}

#[test]
fn drafts_are_qualified_by_host_and_only_reach_their_own_host() {
    let (mut work, mut hosts) = setup();
    work.edit("host-a", "ses-1", "pour A", NOW);
    work.edit("host-b", "ses-1", "pour B", NOW);
    assert_eq!(work.draft("host-a", "ses-1").unwrap().text, "pour A");
    assert_eq!(work.draft("host-b", "ses-1").unwrap().text, "pour B");
    assert_eq!(work.drafts().count(), 2, "même session, deux hôtes : deux brouillons");
    let receipt = work.send(&mut hosts, "host-b", "ses-1", NOW).unwrap();
    assert_eq!(receipt.host_id, "host-b");
    assert_eq!((hosts.turn("host-a"), hosts.turn("host-b")), (1, 2));
    assert!(work.draft("host-b", "ses-1").is_none() && work.draft("host-a", "ses-1").is_some());
}

#[test]
fn a_break_keeps_the_draft_and_nothing_is_queued() {
    let (mut work, mut hosts) = setup();
    work.edit("host-b", "ses-1", "texte gardé", NOW);
    hosts.offline = true;
    assert_eq!(
        work.send(&mut hosts, "host-b", "ses-1", NOW),
        Err(Blocked::Link(LinkState::Offline))
    );
    let draft = work.draft("host-b", "ses-1").unwrap();
    assert_eq!(
        (draft.text.as_str(), draft.blocked),
        ("texte gardé", Some(Blocked::Link(LinkState::Offline)))
    );
    // Le retour du lien ne déclenche rien : seul un nouvel envoi explicite part.
    hosts.offline = false;
    work.sync(&mut hosts, "host-b", &["ses-1"], NOW).unwrap();
    assert_eq!(hosts.turn("host-b"), 1);
    work.send(&mut hosts, "host-b", "ses-1", NOW).unwrap();
    assert_eq!(hosts.turn("host-b"), 2);
}

#[test]
fn a_lost_answer_freezes_the_draft_until_its_receipt_is_read() {
    let (mut work, mut hosts) = setup();
    work.edit("host-b", "ses-1", "une fois", NOW);
    let key = work.draft("host-b", "ses-1").unwrap().key().to_owned();
    hosts.lose_next_write = true;
    assert_eq!(work.send(&mut hosts, "host-b", "ses-1", NOW), Err(Blocked::Uncertain));
    // Ni modification ni second envoi tant que le reçu n'est pas lu.
    work.edit("host-b", "ses-1", "une fois modifiée", NOW);
    assert_eq!(work.draft("host-b", "ses-1").unwrap().key(), key);
    assert_eq!(work.send(&mut hosts, "host-b", "ses-1", NOW), Err(Blocked::Uncertain));
    let receipt = work.reconcile(&mut hosts, "host-b").unwrap().unwrap();
    assert_eq!((receipt.key, receipt.turn), (key, 2));
    assert!(work.draft("host-b", "ses-1").is_none());
    assert_eq!(hosts.turn("host-b"), 2, "un seul tour");
}

/// L'hôte n'accepte plus une clé qu'il a dite inconnue : le renvoi en porte une autre et part une fois.
#[test]
fn a_draft_the_host_never_took_goes_again_under_another_key() {
    let (mut work, mut hosts) = setup();
    work.edit("host-b", "ses-1", "une fois", NOW);
    let first = work.draft("host-b", "ses-1").unwrap().key().to_owned();
    // La demande se perd avant l'hôte, mais l'appareil ne le sait pas.
    hosts.drop_next_write = true;
    assert_eq!(work.send(&mut hosts, "host-b", "ses-1", NOW), Err(Blocked::Uncertain));
    assert_eq!(work.reconcile(&mut hosts, "host-b"), Some(Err(Blocked::Refused(Code::ReceiptUnknown))));
    let draft = work.draft("host-b", "ses-1").unwrap();
    assert_eq!(draft.text, "une fois");
    assert_ne!(draft.key(), first);
    assert_eq!(hosts.turn("host-b"), 1);
    work.send(&mut hosts, "host-b", "ses-1", NOW).unwrap();
    assert_eq!(hosts.turn("host-b"), 2);
}

#[test]
fn a_double_send_of_the_same_draft_adds_one_turn_and_a_new_text_gets_a_new_key() {
    let (mut work, mut hosts) = setup();
    work.edit("host-b", "ses-1", "a", NOW);
    let first = work.draft("host-b", "ses-1").unwrap().key().to_owned();
    work.edit("host-b", "ses-1", "a", NOW);
    assert_eq!(
        work.draft("host-b", "ses-1").unwrap().key(),
        first,
        "même texte, même clé"
    );
    work.edit("host-b", "ses-1", "b", NOW);
    assert_ne!(work.draft("host-b", "ses-1").unwrap().key(), first);
    work.edit("host-b", "ses-1", "", NOW);
    assert!(work.draft("host-b", "ses-1").is_none());
    assert_eq!(work.send(&mut hosts, "host-b", "ses-1", NOW), Err(Blocked::Empty));
}

#[test]
fn revocation_purges_host_data_but_leaves_the_user_text_to_copy() {
    let (mut work, mut hosts) = setup();
    work.edit("host-b", "ses-1", "brouillon", NOW);
    hosts.hosts[1].revoke("desk");
    assert_eq!(work.sync(&mut hosts, "host-b", &["ses-1"], NOW), Err(Code::Revoked));
    let remote = work.desk().remote("host-b").unwrap();
    assert!(remote.sessions().is_empty() && remote.timeline("ses-1").is_none());
    let draft = work.draft("host-b", "ses-1").unwrap().clone();
    assert!(work.orphaned(&draft));
    assert_eq!(
        work.send(&mut hosts, "host-b", "ses-1", NOW),
        Err(Blocked::Link(LinkState::Revoked))
    );
    // A continue.
    work.edit("host-a", "ses-1", "A continue", NOW);
    assert!(work.send(&mut hosts, "host-a", "ses-1", NOW).is_ok());
}

#[test]
fn the_draft_does_not_follow_the_device_to_a_replacement_grant() {
    let (mut work, mut hosts) = setup();
    work.edit("host-b", "ses-1", "à garder", NOW);
    let b = &mut hosts.hosts[1];
    b.revoke("desk");
    b.consent(Consent {
        device: "desk".into(),
        account: "acct".into(),
        client: ClientKind::Desktop,
        host_id: "host-b".into(),
        profile: "profil".into(),
        owner_generation: 1,
        projects: ["proj-1".into()].into(),
        operations: Operation::ALL.into_iter().collect(),
        duration_ms: HOUR,
    })
    .unwrap();
    work.sync(&mut hosts, "host-b", &["ses-1"], NOW + 1).unwrap();
    assert_eq!(
        work.send(&mut hosts, "host-b", "ses-1", NOW + 2),
        Err(Blocked::Refused(Code::GrantChanged))
    );
    assert_eq!(work.draft("host-b", "ses-1").unwrap().text, "à garder");
    assert_eq!(hosts.turn("host-b"), 1);
}
