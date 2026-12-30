//! T229 · US44 : homonymes, changement de capacité, trou de journal, révocation, décision traitée
//! sur un autre poste, absence de transport. Tout passe par des doubles en mémoire.

mod web;

use super::client::{Blocked, Desk, LinkState};
use super::double::{Double, HostLink};
use super::*;
use crate::harness::mobile::{Event, JournalSource, ProjectSource, RequestSource, SessionSource};
use crate::i18n::{with_language, Language};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;
const DESK: &str = "dev-desk";
const WEB: &str = "dev-web";
const ALPHA: &str = "acct-alpha";

fn event(seq: u64, kind: &str, request: Option<&str>, text: Option<&str>) -> Event {
    Event {
        seq,
        kind: kind.into(),
        turn: Some(1),
        request_id: request.map(Into::into),
        revision: request.map(|_| 1),
        text: text.map(Into::into),
    }
}

/// Un hôte « Atelier » : même projet, même fil, même demande que son homonyme. Seul le texte
/// témoin et l'identifiant stable diffèrent.
fn host(id: &str, witness: &str) -> Authority {
    let source = mobile::HostSource {
        id: id.into(),
        label: "Atelier".into(),
        offered: Vec::new(),
        projects: vec![
            ProjectSource {
                id: "proj-1".into(),
                label: "demo".into(),
            },
            ProjectSource {
                id: "proj-2".into(),
                label: "réservé".into(),
            },
        ],
        sessions: vec![SessionSource {
            id: "ses-1".into(),
            project: "proj-1".into(),
            title: "Fil témoin".into(),
            state: "waiting".into(),
            turn: 1,
            journal: JournalSource {
                epoch: format!("ep-{id}"),
                retained_from: 1,
                events: vec![
                    event(1, "turn.started", None, None),
                    event(2, "message", None, Some(witness)),
                    event(3, "request.opened", Some("req-1"), None),
                ],
            },
        }],
        requests: vec![RequestSource {
            id: "req-1".into(),
            session: "ses-1".into(),
            turn: 1,
            revision: 1,
            effect: "run_code".into(),
            summary: "Lancer le script témoin".into(),
            sensitive: false,
            deny_only: false,
            expires_at_ms: NOW + HOUR,
            diff: vec!["+ témoin".into()],
            resolution: None,
        }],
    };
    Authority::new(source, "orcharness", 1, Operation::ALL, NOW)
}

fn consent(on: &Authority, device: &str, client: ClientKind, operations: &[Operation]) -> Consent {
    Consent {
        device: device.into(),
        account: ALPHA.into(),
        client,
        host_id: on.id().into(),
        profile: on.profile().into(),
        owner_generation: on.owner_generation(),
        projects: ["proj-1".to_string()].into(),
        operations: operations.iter().copied().collect(),
        duration_ms: HOUR,
    }
}

const ALL: &[Operation] = &Operation::ALL;
const READ: &[Operation] = &[Operation::SessionsRead, Operation::ThreadRead];

/// A et B homonymes ; le poste et le client Web sont associés selon `web_ops`.
fn two_hosts(desk_ops: &[Operation], web_ops: &[Operation]) -> Double {
    let mut a = host("host-a", "témoin-A : pomme");
    let mut b = host("host-b", "témoin-B : poire");
    for h in [&mut a, &mut b] {
        let c = consent(h, DESK, ClientKind::Desktop, desk_ops);
        h.consent(c).expect("consentement du poste");
    }
    let c = consent(&b, WEB, ClientKind::Web, web_ops);
    b.consent(c).expect("consentement du client Web");
    Double::new(vec![a, b])
}

fn desk() -> Desk {
    let mut desk = Desk::new(DESK, ALPHA, ClientKind::Desktop);
    desk.attach("host-a", "Atelier");
    desk.attach("host-b", "Atelier");
    desk
}

fn texts(journal: &[Event]) -> Vec<String> {
    journal.iter().filter_map(|e| e.text.clone()).collect()
}

fn journal(double: &Double, host: &str) -> Vec<Event> {
    double
        .authority(host)
        .unwrap()
        .session("ses-1")
        .unwrap()
        .journal
        .events
        .clone()
}

// ---------- AC-44.1 · SC-044 ----------

#[test]
fn homonymous_hosts_keep_each_message_on_the_chosen_host() {
    let mut double = two_hosts(
        ALL,
        &[Operation::SessionsRead, Operation::ThreadRead, Operation::TurnSend],
    );
    let mut desk = desk();
    for h in ["host-a", "host-b"] {
        desk.sync(&mut double, h, &["ses-1"], NOW).expect("synchronisation");
    }
    let seen = |desk: &Desk, h: &str| texts(desk.remote(h).unwrap().timeline("ses-1").unwrap().events());
    assert_eq!(seen(&desk, "host-a"), ["témoin-A : pomme"]);
    assert_eq!(seen(&desk, "host-b"), ["témoin-B : poire"]);
    let before_a = journal(&double, "host-a");

    // Le poste poursuit le fil de B.
    let receipt = desk
        .send(&mut double, "host-b", "ses-1", "suite depuis le poste", NOW)
        .expect("admis par B");
    assert_eq!(
        (receipt.host_id.as_str(), receipt.session_id.as_str(), receipt.turn),
        ("host-b", "ses-1", 2)
    );
    // Un second client, le client Web dédié, poursuit aussi B après relecture.
    let mut web = Desk::new(WEB, ALPHA, ClientKind::Web);
    web.attach("host-b", "Atelier");
    web.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    double.authority_mut("host-b").unwrap().work("ses-1", "réponse de B");
    web.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    web.send(&mut double, "host-b", "ses-1", "suite depuis le Web", NOW)
        .expect("admis par B");

    // Le journal, les réponses et les tours restent sur B ; A n'a rien reçu.
    assert_eq!(journal(&double, "host-a"), before_a);
    assert_eq!(double.authority("host-a").unwrap().admitted(), 0);
    let b = texts(&journal(&double, "host-b"));
    assert_eq!(
        b,
        [
            "témoin-B : poire",
            "suite depuis le poste",
            "réponse de B",
            "suite depuis le Web"
        ]
    );
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    assert_eq!(seen(&desk, "host-b"), b);
    desk.sync(&mut double, "host-a", &["ses-1"], NOW).unwrap();
    assert_eq!(seen(&desk, "host-a"), ["témoin-A : pomme"]);
    // Les deux machines restent distinguées par leur identité stable, jamais par le libellé.
    assert_eq!(
        desk.remote("host-a").unwrap().label(),
        desk.remote("host-b").unwrap().label()
    );
    assert_ne!(remote_key("host-a", "ses-1"), remote_key("host-b", "ses-1"));
}

/// Un hôte d'un autre ordinateur connaît l'appareil sous le compte ouvert là-bas. Chaque hôte garde le
/// sien : celui de l'un ne sert jamais chez l'autre.
#[test]
fn each_host_knows_the_device_by_the_account_it_sees() {
    let (mut near, mut far) = (host("host-a", "pomme"), host("host-b", "poire"));
    let here = consent(&near, DESK, ClientKind::Desktop, READ);
    near.consent(here).unwrap();
    let there = Consent { account: "uid-1000".into(), ..consent(&far, DESK, ClientKind::Desktop, READ) };
    far.consent(there).unwrap();
    let mut double = Double::new(vec![near, far]);
    let mut desk = desk();
    assert_eq!(desk.sync(&mut double, "host-b", &["ses-1"], NOW), Err(Code::NotPaired));
    desk.detach("host-b");
    desk.known_as("host-b", Some("uid-1000"));
    desk.attach("host-b", "Atelier");
    for h in ["host-a", "host-b"] {
        desk.sync(&mut double, h, &["ses-1"], NOW).unwrap();
    }
    // Associé de nouveau depuis cet ordinateur, l'hôte retrouve le compte d'ici.
    desk.known_as("host-b", None);
    assert_eq!(desk.sync(&mut double, "host-b", &["ses-1"], NOW), Err(Code::NotPaired));
}

#[test]
fn a_command_for_one_host_is_never_served_by_another() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let welcome = desk.remote("host-b").unwrap().welcome().unwrap().clone();
    let call = Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: ALPHA.into(),
        client: ClientKind::Desktop,
        target: Target {
            host_id: "host-b".into(),
            owner_generation: welcome.owner_generation,
            grant_version: welcome.grant_version,
        },
        command: Command::Send {
            session: "ses-1".into(),
            turn: 1,
            text: "égaré".into(),
            key: "k-1".into(),
        },
    };
    // Remis par erreur à A : refusé, rien n'est écrit.
    let refused = double.authority_mut("host-a").unwrap().answer(&call).unwrap_err();
    assert_eq!(refused.code, Code::WrongHost);
    assert_eq!(double.authority("host-a").unwrap().admitted(), 0);
    // Une cible vide ne désigne aucune machine par défaut.
    let mut blank = call.clone();
    blank.target.host_id.clear();
    assert_eq!(double.call(&blank), Err(Failure::Unreachable));
}

// ---------- AC-44.2 ----------

#[test]
fn offline_incompatible_or_read_only_keep_the_text_local() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let before = (journal(&double, "host-a"), journal(&double, "host-b"));

    // Hors ligne : l'état et la dernière synchronisation restent visibles, rien ne part.
    double.set_link("host-b", HostLink::Offline);
    assert_eq!(
        desk.sync(&mut double, "host-b", &["ses-1"], NOW + 60_000),
        Err(Code::HostOffline)
    );
    let remote = desk.remote("host-b").unwrap();
    assert_eq!((remote.state(), remote.last_sync_ms()), (LinkState::Offline, Some(NOW)));
    assert!(
        remote.timeline("ses-1").is_some(),
        "le dernier état autorisé reste lisible"
    );
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "brouillon", NOW),
        Err(Blocked::Link(LinkState::Offline))
    );

    // Version incompatible : état explicite, aucune écriture.
    double.set_link("host-b", HostLink::Incompatible);
    assert_eq!(
        desk.sync(&mut double, "host-b", &["ses-1"], NOW),
        Err(Code::ContractIncompatible)
    );
    assert_eq!(desk.remote("host-b").unwrap().state(), LinkState::Incompatible);
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "brouillon", NOW),
        Err(Blocked::Link(LinkState::Incompatible))
    );

    // Lecture seule : refusé avant l'appel, puis par l'hôte s'il était appelé.
    double.set_link("host-b", HostLink::Online);
    let mut web = Desk::new(WEB, ALPHA, ClientKind::Web);
    web.attach("host-b", "Atelier");
    web.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    assert_eq!(
        web.send(&mut double, "host-b", "ses-1", "brouillon", NOW),
        Err(Blocked::Operation(Operation::TurnSend))
    );
    let w = web.remote("host-b").unwrap().welcome().unwrap().clone();
    let forced = Call {
        contract: CONTRACT.into(),
        device: WEB.into(),
        account: ALPHA.into(),
        client: ClientKind::Web,
        target: Target {
            host_id: "host-b".into(),
            owner_generation: w.owner_generation,
            grant_version: w.grant_version,
        },
        command: Command::Send {
            session: "ses-1".into(),
            turn: 1,
            text: "forcé".into(),
            key: "k".into(),
        },
    };
    let refused = double.authority_mut("host-b").unwrap().answer(&forced).unwrap_err();
    assert_eq!(
        (refused.code, refused.operation),
        (Code::OperationMissing, Some(Operation::TurnSend))
    );

    // Aucun travail n'est parti, ni sur B, ni sur A.
    assert_eq!((journal(&double, "host-a"), journal(&double, "host-b")), before);
    assert_eq!(double.authority("host-b").unwrap().admitted(), 0);
}

#[test]
fn a_missing_host_is_never_replaced_by_another_machine() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let before_a = journal(&double, "host-a");
    // B disparaît : ni A ni une machine locale ne prennent la commande.
    double.remove("host-b");
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "pour B seulement", NOW),
        Err(Blocked::Link(LinkState::Offline))
    );
    assert_eq!(journal(&double, "host-a"), before_a);
    assert_eq!(double.authority("host-a").unwrap().admitted(), 0);
    // Un hôte jamais rattaché n'est jamais joint.
    assert_eq!(
        desk.send(&mut double, "host-z", "ses-1", "x", NOW),
        Err(Blocked::Link(LinkState::Unknown))
    );
}

// ---------- AC-44.3 · SC-044 ----------

#[test]
fn a_decision_handled_on_the_main_computer_disappears_and_nothing_replays() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    assert_eq!(
        desk.remote("host-b").unwrap().timeline("ses-1").unwrap().active().len(),
        1
    );

    // B se déconnecte pendant la décision : rien n'est mis en file.
    double.set_link("host-b", HostLink::Offline);
    assert_eq!(
        desk.decide(&mut double, "host-b", "ses-1", "req-1", 1, Decision::Allow, NOW),
        Err(Blocked::Link(LinkState::Offline))
    );
    // Le poste principal traite la décision, le travail de B continue.
    assert!(double
        .authority_mut("host-b")
        .unwrap()
        .resolve_here("req-1", Decision::Deny));
    double.authority_mut("host-b").unwrap().work("ses-1", "B continue");
    double.set_link("host-b", HostLink::Online);

    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let timeline = desk.remote("host-b").unwrap().timeline("ses-1").unwrap();
    assert!(timeline.active().is_empty(), "la décision disparaît");
    assert_eq!(texts(timeline.events()).last().map(String::as_str), Some("B continue"));
    // Une tentative tardive est refusée : l'hôte garde la décision du poste.
    assert_eq!(
        desk.decide(&mut double, "host-b", "ses-1", "req-1", 1, Decision::Allow, NOW),
        Err(Blocked::Refused(Code::RequestResolved))
    );
    let resolved = journal(&double, "host-b")
        .iter()
        .filter(|e| e.kind == "request.resolved")
        .count();
    assert_eq!((resolved, double.authority("host-b").unwrap().admitted()), (1, 0));
}

#[test]
fn a_revoked_device_receives_no_more_data_and_the_host_keeps_working() {
    let mut double = two_hosts(
        ALL,
        &[Operation::SessionsRead, Operation::ThreadRead, Operation::TurnSend],
    );
    let mut desk = desk();
    let mut web = Desk::new(WEB, ALPHA, ClientKind::Web);
    web.attach("host-b", "Atelier");
    for h in ["host-a", "host-b"] {
        desk.sync(&mut double, h, &["ses-1"], NOW).unwrap();
    }
    web.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();

    assert!(double.authority_mut("host-b").unwrap().revoke(DESK));
    double
        .authority_mut("host-b")
        .unwrap()
        .work("ses-1", "secret après retrait");
    assert_eq!(desk.sync(&mut double, "host-b", &["ses-1"], NOW), Err(Code::Revoked));
    let remote = desk.remote("host-b").unwrap();
    assert_eq!(remote.state(), LinkState::Revoked);
    assert!(
        remote.timeline("ses-1").is_none() && remote.sessions().is_empty() && remote.welcome().is_none(),
        "purgé"
    );
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "x", NOW),
        Err(Blocked::Link(LinkState::Revoked))
    );
    // Même un appel forgé avec l'ancienne autorisation ne reçoit rien.
    let forged = Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: ALPHA.into(),
        client: ClientKind::Desktop,
        target: Target {
            host_id: "host-b".into(),
            owner_generation: 1,
            grant_version: 1,
        },
        command: Command::Snapshot {
            session: "ses-1".into(),
        },
    };
    assert_eq!(
        double
            .authority_mut("host-b")
            .unwrap()
            .answer(&forged)
            .unwrap_err()
            .code,
        Code::Revoked
    );

    // L'autre appareil et l'autre hôte continuent.
    web.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    assert!(texts(web.remote("host-b").unwrap().timeline("ses-1").unwrap().events())
        .iter().any(|i| i == "secret après retrait"));
    desk.sync(&mut double, "host-a", &["ses-1"], NOW).unwrap();
    assert_eq!(desk.remote("host-a").unwrap().state(), LinkState::Online);
    let devices = double.authority("host-b").unwrap().devices();
    let state = |d: &str| devices.iter().find(|v| v.device == d).map(|v| v.state);
    assert_eq!(
        (state(DESK), state(WEB)),
        (Some(DeviceState::Revoked), Some(DeviceState::Active))
    );
}

#[test]
fn a_lost_answer_is_reconciled_by_receipt_and_reconnection_adds_no_turn() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    double.lose_next_answer("host-b");
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "une seule fois", NOW),
        Err(Blocked::Uncertain)
    );
    assert_eq!(
        double.authority("host-b").unwrap().session("ses-1").unwrap().turn,
        2,
        "admis avant la perte"
    );
    // Ni un second appui, ni la reconnexion ne renvoient l'ordre.
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "une seule fois", NOW),
        Err(Blocked::Uncertain)
    );
    assert_eq!(desk.sync(&mut double, "host-b", &["ses-1"], NOW), Ok(()));
    let receipt = desk.reconcile(&mut double, "host-b").expect("incertain").expect("reçu");
    assert_eq!((receipt.turn, receipt.host_id.as_str()), (2, "host-b"));
    assert!(desk.remote("host-b").unwrap().uncertain().is_none());
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let sent = journal(&double, "host-b")
        .iter()
        .filter(|e| e.text.as_deref() == Some("une seule fois"))
        .count();
    assert_eq!((sent, double.authority("host-b").unwrap().admitted()), (1, 1));
    // Le même ordre rejoué tel quel donne le même reçu, jamais un second tour.
    let w = desk.remote("host-b").unwrap().welcome().unwrap().clone();
    let replay = Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: ALPHA.into(),
        client: ClientKind::Desktop,
        target: Target {
            host_id: "host-b".into(),
            owner_generation: w.owner_generation,
            grant_version: w.grant_version,
        },
        command: Command::Send {
            session: "ses-1".into(),
            turn: 1,
            text: "une seule fois".into(),
            key: receipt.key.clone(),
        },
    };
    assert_eq!(
        double.authority_mut("host-b").unwrap().answer(&replay),
        Ok(Reply::Receipt(receipt))
    );
    assert_eq!(double.authority("host-b").unwrap().session("ses-1").unwrap().turn, 2);
    // Un ordre préparé sur l'ancien tour est refusé : il faut relire.
    let stale = desk.send(&mut double, "host-b", "ses-1", "autre", NOW);
    assert!(
        stale.is_ok(),
        "le tour relu est 2 : un nouvel envoi explicite est admis"
    );
    assert_eq!(double.authority("host-b").unwrap().session("ses-1").unwrap().turn, 3);
}

// ---------- Trou de journal et pagination bornée ----------

#[test]
fn a_journal_gap_forces_a_snapshot_before_any_event() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    assert_eq!(
        desk.remote("host-b")
            .unwrap()
            .timeline("ses-1")
            .unwrap()
            .cursor()
            .unwrap()
            .seq,
        3
    );
    // B produit 80 événements puis ne garde que les 30 derniers : le curseur 3 tombe dans le trou.
    {
        let b = double.authority_mut("host-b").unwrap();
        for n in 0..80 {
            b.work("ses-1", &format!("ligne {n}"));
        }
        b.compact("ses-1", 54);
    }
    let w = desk.remote("host-b").unwrap().welcome().unwrap().clone();
    let page = |after: u64, limit: u64| Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: ALPHA.into(),
        client: ClientKind::Desktop,
        target: Target {
            host_id: "host-b".into(),
            owner_generation: w.owner_generation,
            grant_version: w.grant_version,
        },
        command: Command::Events {
            session: "ses-1".into(),
            after: Cursor {
                epoch: "ep-host-b".into(),
                seq: after,
            },
            limit,
        },
    };
    assert_eq!(
        double
            .authority_mut("host-b")
            .unwrap()
            .answer(&page(3, 10))
            .unwrap_err()
            .code,
        Code::CursorGap
    );
    // Une page demandée trop grande reste bornée.
    let Ok(Reply::Page(bounded)) = double.authority_mut("host-b").unwrap().answer(&page(60, 1000)) else {
        panic!()
    };
    assert_eq!(bounded.limit, LIMITS.events_per_page);
    assert!(bounded.events.len() <= LIMITS.events_per_page as usize);

    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let timeline = desk.remote("host-b").unwrap().timeline("ses-1").unwrap();
    assert_eq!(timeline.cursor().unwrap().seq, 83);
    assert!(timeline.events().len() <= LIMITS.snapshot_events as usize);
    assert!(
        timeline.events().windows(2).all(|p| p[0].seq + 1 == p[1].seq),
        "aucun trou dans ce qui est montré"
    );
    assert!(
        !texts(timeline.events()).iter().any(|i| i == "témoin-B : poire"),
        "l'ancien état a été remplacé"
    );

    // Une nouvelle époque invalide aussi le curseur.
    double.authority_mut("host-b").unwrap().new_epoch("ses-1");
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    assert_eq!(
        desk.remote("host-b")
            .unwrap()
            .timeline("ses-1")
            .unwrap()
            .cursor()
            .unwrap()
            .epoch,
        "ep-host-b-2"
    );
}

// ---------- Droits, génération, consentement ----------

#[test]
fn a_rights_change_or_a_new_owner_invalidates_older_commands() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let old = desk.remote("host-b").unwrap().welcome().unwrap().clone();
    // Le propriétaire réduit les droits du poste : nouvelle version d'autorisation.
    let c = consent(double.authority("host-b").unwrap(), DESK, ClientKind::Desktop, READ);
    let grant = double.authority_mut("host-b").unwrap().consent(c).unwrap();
    assert!(grant.grant_version > old.grant_version);
    let stale = Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: ALPHA.into(),
        client: ClientKind::Desktop,
        target: Target {
            host_id: "host-b".into(),
            owner_generation: old.owner_generation,
            grant_version: old.grant_version,
        },
        command: Command::Send {
            session: "ses-1".into(),
            turn: 1,
            text: "ancien droit".into(),
            key: "k".into(),
        },
    };
    assert_eq!(
        double.authority_mut("host-b").unwrap().answer(&stale).unwrap_err().code,
        Code::GrantChanged
    );
    // Le client relit l'autorisation avant tout envoi et applique la nouvelle portée.
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    assert_eq!(
        desk.remote("host-b").unwrap().welcome().unwrap().grant_version,
        grant.grant_version
    );
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "x", NOW),
        Err(Blocked::Operation(Operation::TurnSend))
    );

    // Nouveau propriétaire : l'ancienne génération ne sert plus rien, le cache est purgé.
    double.authority_mut("host-b").unwrap().change_owner();
    assert_eq!(
        desk.sync(&mut double, "host-b", &["ses-1"], NOW),
        Err(Code::GenerationChanged)
    );
    let remote = desk.remote("host-b").unwrap();
    assert_eq!(remote.state(), LinkState::Unpaired);
    assert!(remote.timeline("ses-1").is_none() && remote.welcome().is_none());
    assert_eq!(double.authority("host-b").unwrap().admitted(), 0);
}

#[test]
fn consent_binds_device_host_profile_generation_projects_operations_duration_and_account() {
    let mut b = host("host-b", "témoin-B");
    let base = consent(&b, DESK, ClientKind::Desktop, ALL);
    let refused = |b: &mut Authority, c: Consent| b.consent(c).unwrap_err().code;
    assert_eq!(
        refused(
            &mut b,
            Consent {
                host_id: "host-a".into(),
                ..base.clone()
            }
        ),
        Code::WrongHost
    );
    assert_eq!(
        refused(
            &mut b,
            Consent {
                profile: "orcharness-bash".into(),
                ..base.clone()
            }
        ),
        Code::ConsentInvalid
    );
    assert_eq!(
        refused(
            &mut b,
            Consent {
                owner_generation: 0,
                ..base.clone()
            }
        ),
        Code::GenerationChanged
    );
    assert_eq!(
        refused(
            &mut b,
            Consent {
                projects: BTreeSet::new(),
                ..base.clone()
            }
        ),
        Code::ConsentInvalid
    );
    assert_eq!(
        refused(
            &mut b,
            Consent {
                projects: ["proj-9".to_string()].into(),
                ..base.clone()
            }
        ),
        Code::ConsentInvalid
    );
    assert_eq!(
        refused(
            &mut b,
            Consent {
                duration_ms: 0,
                ..base.clone()
            }
        ),
        Code::ConsentInvalid
    );
    assert_eq!(
        refused(
            &mut b,
            Consent {
                duration_ms: GRANT_MAX_MS + 1,
                ..base.clone()
            }
        ),
        Code::ConsentInvalid
    );
    assert_eq!(
        refused(
            &mut b,
            Consent {
                account: " ".into(),
                ..base.clone()
            }
        ),
        Code::InvalidParams
    );
    // Décider exige d'avoir pu relire la demande et son diff.
    let blind = [Operation::SessionsRead, Operation::DecisionOnce].into();
    assert_eq!(
        refused(
            &mut b,
            Consent {
                operations: blind,
                ..base.clone()
            }
        ),
        Code::ConsentInvalid
    );
    // Le mobile reste au contrat inser.mobile/1 jusqu'à DEV-INS-74 : ni création ni envoi.
    let phone_all = consent(&b, "dev-phone", ClientKind::Mobile, ALL);
    assert_eq!(refused(&mut b, phone_all), Code::ConsentInvalid);
    let phone = b
        .consent(consent(
            &b,
            "dev-phone",
            ClientKind::Mobile,
            &[
                Operation::SessionsRead,
                Operation::ThreadRead,
                Operation::DiffRead,
                Operation::DecisionOnce,
            ],
        ))
        .unwrap();
    assert_eq!(
        phone.mobile_access(b.offered()).capabilities,
        mobile::Capability::ALL.into_iter().collect()
    );
    // Un hôte qui n'offre pas une opération ne peut pas l'accorder.
    let mut narrow = Authority::new(
        b.source().clone(),
        "orcharness",
        1,
        [Operation::SessionsRead, Operation::ThreadRead],
        NOW,
    );
    let too_wide = consent(&narrow, DESK, ClientKind::Desktop, ALL);
    assert_eq!(refused(&mut narrow, too_wide), Code::ConsentInvalid);

    let first = b.consent(base.clone()).unwrap();
    let second = b.consent(base.clone()).unwrap();
    assert!(second.grant_version > first.grant_version && second.expires_at_ms == NOW + HOUR);
    // Une autorisation desktop ne sert ni au client Web, ni à un autre compte.
    let call = |client: ClientKind, account: &str| Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: account.into(),
        client,
        target: Target {
            host_id: "host-b".into(),
            owner_generation: 1,
            grant_version: second.grant_version,
        },
        command: Command::Hello,
    };
    assert!(b.answer(&call(ClientKind::Desktop, ALPHA)).is_ok());
    assert_eq!(
        b.answer(&call(ClientKind::Web, ALPHA)).unwrap_err().code,
        Code::NotPaired
    );
    assert_eq!(
        b.answer(&call(ClientKind::Desktop, "acct-beta")).unwrap_err().code,
        Code::NotPaired
    );
    // Expirée : refusée.
    b.now_ms = NOW + HOUR;
    assert_eq!(
        b.answer(&call(ClientKind::Desktop, ALPHA)).unwrap_err().code,
        Code::GrantExpired
    );
    // Une autre version du contrat est refusée.
    b.now_ms = NOW;
    let mut other = call(ClientKind::Desktop, ALPHA);
    other.contract = "inser.attach/2".into();
    assert_eq!(b.answer(&other).unwrap_err().code, Code::ContractIncompatible);
}

#[test]
fn hidden_projects_and_sessions_are_never_revealed() {
    let mut double = two_hosts(ALL, READ);
    {
        let b = double.authority_mut("host-b").unwrap();
        let mut hidden = b.session("ses-1").unwrap().clone();
        hidden.id = "ses-9".into();
        hidden.project = "proj-2".into();
        b.insert_session(hidden);
    }
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1", "ses-9"], NOW).unwrap();
    let remote = desk.remote("host-b").unwrap();
    assert_eq!(
        remote
            .sessions()
            .iter()
            .map(|s| s.session_id.as_str())
            .collect::<Vec<_>>(),
        ["ses-1"]
    );
    assert!(remote.timeline("ses-9").is_none());
    assert_eq!(
        desk.create(&mut double, "host-b", "proj-2", "nouveau", "x", "n-1", NOW),
        Err(Blocked::Refused(Code::NotFound))
    );
    let receipt = desk
        .create(
            &mut double,
            "host-b",
            "proj-1",
            "nouveau",
            "premier message",
            "n-1",
            NOW,
        )
        .unwrap();
    assert_eq!((receipt.host_id.as_str(), receipt.turn), ("host-b", 1));
    // Double appui sur la même création : un seul fil.
    let again = desk
        .create(
            &mut double,
            "host-b",
            "proj-1",
            "nouveau",
            "premier message",
            "n-1",
            NOW,
        )
        .unwrap();
    assert_eq!(again, receipt);
    assert_eq!(double.authority("host-b").unwrap().admitted(), 1);
}

// ---------- Sans transport ----------

#[test]
fn without_a_transport_every_call_is_refused_with_an_explanation() {
    let mut none = Unavailable;
    let mut desk = desk();
    assert_eq!(
        desk.sync(&mut none, "host-b", &["ses-1"], NOW),
        Err(Code::TransportUnavailable)
    );
    assert_eq!(desk.remote("host-b").unwrap().state(), LinkState::Unavailable);
    assert_eq!(
        desk.send(&mut none, "host-b", "ses-1", "x", NOW),
        Err(Blocked::Link(LinkState::Unavailable))
    );
    let reason = availability().unwrap_err();
    assert!(reason.contains("inser.attach/1") && reason.contains("SSH"), "{reason}");
    with_language(Language::French, || {
        let raison = availability().unwrap_err();
        assert!(raison.contains("aucun droit Agents"), "{raison}");
        assert!(Code::Revoked.explain().contains("retiré"));
    });
    assert!(Code::Revoked.explain().contains("revoked"));
    for code in Code::KNOWN {
        assert!(!code.explain().is_empty());
    }
    // Un lien de service local n'offre jamais de rattachement distant.
    assert_eq!(Code::from_local_link(true), Code::TransportUnavailable);
    assert_eq!(Code::from_local_link(false), Code::TransportUnavailable);
}

#[test]
fn the_contract_reuses_mobile_v1_identities_and_bounds() {
    for op in Operation::ALL {
        let name = serde_json::to_value(op).unwrap();
        if let Some(cap) = op.mobile() {
            assert_eq!(name, serde_json::to_value(cap).unwrap(), "même nom qu'en v1");
        }
    }
    assert_eq!(Operation::ALL.iter().filter(|o| o.writes()).count(), 3);
    assert_eq!(serde_json::to_value(ClientKind::Web).unwrap(), "web");
    let code: Code = serde_json::from_value(serde_json::json!("future_code")).unwrap();
    assert_eq!((code, code.handling()), (Code::Unknown, Handling::Receipt));
    assert_eq!(Code::CursorGap.handling(), Handling::Snapshot);
    assert_eq!(Code::Revoked.handling(), Handling::Purge);
    assert!(remote_key("host-b", "ses-1").starts_with("remote:"));
}

// Des réponses émises côté hôte, puis mal rattachées ou retardées par le transport.
struct Altered<'a>(&'a mut Double, fn(&mut Reply));
impl Transport for Altered<'_> {
    fn call(&mut self, call: &Call) -> Result<Result<Reply, Refusal>, Failure> {
        let mut response = self.0.call(call)?;
        if let Ok(ref mut reply) = response {
            (self.1)(reply);
        }
        Ok(response)
    }
}
fn connected() -> (Double, Desk) {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    (double, desk)
}

#[test]
fn same_device_new_account_cannot_read_the_previous_receipt() {
    let (mut double, mut desk) = connected();
    let receipt = desk.send(&mut double, "host-b", "ses-1", "pour B", NOW).unwrap();
    let b = double.authority_mut("host-b").unwrap();
    let mut next = consent(b, DESK, ClientKind::Desktop, READ);
    next.account = "other".into();
    next.projects = ["proj-2".into()].into();
    let grant = b.consent(next).unwrap();
    let probe = Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: grant.account,
        client: grant.client,
        target: Target {
            host_id: b.id().into(),
            owner_generation: grant.owner_generation,
            grant_version: grant.grant_version,
        },
        command: Command::Receipt { key: receipt.key },
    };
    assert_eq!(b.answer(&probe).unwrap_err().code, Code::ReceiptUnknown);
}

/// Demande à `host-b` ce qu'est devenue `key`, sous l'autorisation en vigueur.
fn read_receipt(double: &mut Double, key: &str) -> Result<Reply, Code> {
    let b = double.authority_mut("host-b").unwrap();
    let grant = b.grants[DESK].clone();
    let probe = Call {
        contract: CONTRACT.into(),
        device: DESK.into(),
        account: grant.account,
        client: grant.client,
        target: Target {
            host_id: b.id().into(),
            owner_generation: grant.owner_generation,
            grant_version: grant.grant_version,
        },
        command: Command::Receipt { key: key.into() },
    };
    b.answer(&probe).map_err(|r| r.code)
}

#[test]
fn an_action_outlives_the_rights_that_allowed_it_and_is_never_denied() {
    let (mut double, mut desk) = connected();
    let receipt = desk.send(&mut double, "host-b", "ses-1", "pour B", NOW).unwrap();
    let renew = |double: &mut Double, projects: &[&str]| {
        let b = double.authority_mut("host-b").unwrap();
        let mut next = consent(b, DESK, ClientKind::Desktop, READ);
        next.projects = projects.iter().map(|p| (*p).to_owned()).collect();
        b.consent(next).unwrap();
    };
    // Lecture seule, puis retiré et associé de nouveau : c'est toujours le même reçu.
    renew(&mut double, &["proj-1"]);
    assert_eq!(read_receipt(&mut double, &receipt.key), Ok(Reply::Receipt(receipt.clone())));
    double.authority_mut("host-b").unwrap().revoke(DESK);
    assert_eq!(read_receipt(&mut double, &receipt.key), Err(Code::Revoked));
    renew(&mut double, &["proj-1"]);
    assert_eq!(read_receipt(&mut double, &receipt.key), Ok(Reply::Receipt(receipt.clone())));
    // Projet retiré : le reçu ne se montre plus, et l'hôte ne prétend pas que rien n'a eu lieu.
    renew(&mut double, &["proj-2"]);
    assert_eq!(read_receipt(&mut double, &receipt.key), Err(Code::Unknown));
    // Nouveau propriétaire : plus rien de l'ancien.
    let b = double.authority_mut("host-b").unwrap();
    b.change_owner();
    assert!(b.receipts.is_empty() && b.spent.is_empty());
}

#[test]
fn keys_declared_unknown_are_bounded_and_only_old_ones_leave() {
    let (mut double, _) = connected();
    for i in 0..MAX_SPENT_KEYS {
        assert_eq!(read_receipt(&mut double, &format!("k-{i:03}")), Err(Code::ReceiptUnknown));
    }
    // Plein : l'hôte ne peut plus promettre qu'une nouvelle clé n'agira pas. Il ne l'affirme donc pas.
    assert_eq!(read_receipt(&mut double, "k-new"), Err(Code::Unknown));
    assert_eq!(read_receipt(&mut double, "k-000"), Err(Code::ReceiptUnknown), "déjà promise");
    double.authority_mut("host-b").unwrap().now_ms += SPENT_MS;
    let b = double.authority_mut("host-b").unwrap();
    let expires = b.now_ms + HOUR;
    b.grants.get_mut(DESK).unwrap().expires_at_ms = expires;
    assert_eq!(read_receipt(&mut double, "k-new"), Err(Code::ReceiptUnknown));
    assert_eq!(double.authority("host-b").unwrap().spent.len(), MAX_SPENT_KEYS);
}

#[test]
fn a_full_register_forgets_only_receipts_of_past_rights() {
    let (mut hosts, mut desk) = connected();
    let receipt = desk.send(&mut hosts, "host-b", "ses-1", "first", NOW).unwrap();
    let b = hosts.authority_mut("host-b").unwrap();
    for i in 1..MAX_RECEIPTS {
        let old = Receipt { at_ms: NOW + i as i64, ..receipt.clone() };
        b.receipts.insert((DESK.into(), format!("other-{i:04}")), old);
    }
    let next = consent(b, DESK, ClientKind::Desktop, ALL);
    b.consent(next).unwrap();
    desk.sync(&mut hosts, "host-b", &["ses-1"], NOW).unwrap();
    let last = desk.send(&mut hosts, "host-b", "ses-1", "last", NOW).unwrap();
    let b = hosts.authority("host-b").unwrap();
    assert_eq!(b.receipts.len(), MAX_RECEIPTS);
    assert!(b.receipt_of(DESK, &receipt.key).is_none(), "le plus ancien a cédé sa place");
    assert!(b.receipt_of(DESK, &last.key).is_some() && b.receipt_of(DESK, "other-0001").is_some());

    // Oublié n'est pas « jamais reçu » : cette action a eu lieu. Rien n'est affirmé d'aucune clé qui
    // pourrait dater d'avant l'oubli, y compris après une relance.
    assert_eq!(read_receipt(&mut hosts, &receipt.key), Err(Code::Unknown));
    assert_eq!(read_receipt(&mut hosts, "never-sent"), Err(Code::Unknown));
    let b = hosts.authority_mut("host-b").unwrap();
    let kept: super::saved::SavedAuthority = serde_json::from_str(&serde_json::to_string(&b.save()).unwrap()).unwrap();
    let mut again = Authority::restore("host-b", "Atelier", &b.profile, kept, b.now_ms).unwrap();
    assert!(!again.spend(DESK, "never-sent"));
    // Le doute ne dure pas : passé la plus longue association, l'hôte répond de nouveau.
    let b = hosts.authority_mut("host-b").unwrap();
    b.now_ms = NOW + GRANT_MAX_MS;
    let expires = b.now_ms + HOUR;
    b.grants.get_mut(DESK).unwrap().expires_at_ms = expires;
    assert_eq!(read_receipt(&mut hosts, "never-sent"), Err(Code::ReceiptUnknown));
}

#[test]
fn shifted_turn_does_not_admit_a_previous_decision() {
    let (mut double, mut desk) = connected();
    double.authority_mut("host-b").unwrap().source.sessions[0].turn += 1;
    assert_eq!(
        desk.decide(&mut double, "host-b", "ses-1", "req-1", 1, Decision::Allow, NOW),
        Err(Blocked::Refused(Code::TurnChanged))
    );
    assert_eq!(double.authority("host-b").unwrap().admitted(), 0);
}

#[test]
fn mismatched_ack_keeps_uncertainty_until_exact_receipt() {
    let (mut double, mut desk) = connected();
    let mut other = Altered(&mut double, |r| {
        if let Reply::Receipt(rc) = r {
            rc.owner_generation += 1;
        }
    });
    assert_eq!(
        desk.send(&mut other, "host-b", "ses-1", "une fois", NOW),
        Err(Blocked::Uncertain)
    );
    let mut other = Altered(&mut double, |r| {
        if let Reply::Receipt(rc) = r {
            rc.turn += 1;
        }
    });
    assert_eq!(desk.reconcile(&mut other, "host-b"), Some(Err(Blocked::Uncertain)));
    assert_eq!(desk.reconcile(&mut double, "host-b").unwrap().unwrap().turn, 2);
    assert_eq!(double.authority("host-b").unwrap().admitted(), 1);
}

#[test]
fn pending_decision_never_accepts_another_verdict() {
    let (mut double, mut desk) = connected();
    let mut other = Altered(&mut double, |r| {
        if let Reply::Receipt(rc) = r {
            rc.decision = None;
        }
    });
    assert_eq!(
        desk.decide(&mut other, "host-b", "ses-1", "req-1", 1, Decision::Allow, NOW),
        Err(Blocked::Uncertain)
    );
    assert_eq!(desk.reconcile(&mut other, "host-b"), Some(Err(Blocked::Uncertain)));
    assert_eq!(
        desk.reconcile(&mut double, "host-b").unwrap().unwrap().decision,
        Some(Decision::Allow)
    );
}

#[test]
fn new_consent_cannot_clear_a_previous_uncertain_write() {
    let (mut double, mut desk) = connected();
    double.lose_next_answer("host-b");
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "une fois", NOW),
        Err(Blocked::Uncertain)
    );
    let host = double.authority_mut("host-b").unwrap();
    host.consent(consent(host, DESK, ClientKind::Desktop, ALL)).unwrap();
    assert!(desk.reconcile(&mut double, "host-b").unwrap().is_err());
    assert!(desk.remote("host-b").unwrap().uncertain().is_some());
    assert_eq!(host_count(&double), 1);
}
fn host_count(d: &Double) -> u32 {
    d.authority("host-b").unwrap().admitted()
}

#[test]
fn wrong_request_does_not_confirm_a_decision() {
    let (mut double, mut desk) = connected();
    let mut other = Altered(&mut double, |r| {
        if let Reply::Request(v) = r {
            v.request_id = "req-2".into();
        }
    });
    assert!(desk
        .decide(&mut other, "host-b", "ses-1", "req-1", 1, Decision::Allow, NOW)
        .is_err());
    assert_eq!(host_count(&double), 0);
}

#[test]
fn the_snapshot_project_is_bound_to_the_listing() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    let mut other = Altered(&mut double, |r| {
        if let Reply::Snapshot(v) = r {
            v.project_id = "proj-2".into();
        }
    });
    assert!(desk.sync(&mut other, "host-b", &["ses-1"], NOW).is_err());
    assert!(desk.remote("host-b").unwrap().timeline("ses-1").is_none());
}

#[test]
fn late_welcome_cannot_reopen_an_older_grant() {
    let (mut double, mut desk) = connected();
    let old = desk.remote("host-b").unwrap().welcome().unwrap().clone();
    let b = double.authority_mut("host-b").unwrap();
    b.consent(consent(b, DESK, ClientKind::Desktop, READ)).unwrap();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let mut delayed = Altered(&mut double, |r| {
        if let Reply::Welcome(w) = r {
            w.grant_version = 1;
        }
    });
    assert!(desk.sync(&mut delayed, "host-b", &["ses-1"], NOW).is_err());
    assert_ne!(
        desk.remote("host-b").unwrap().welcome().map(|w| w.grant_version),
        Some(old.grant_version)
    );
}

#[test]
fn no_false_sync_date_when_page_budget_is_spent() {
    let (mut double, mut desk) = connected();
    let b = double.authority_mut("host-b").unwrap();
    for _ in 0..=client::MAX_PAGES * LIMITS.events_per_page as usize {
        b.work("ses-1", "nouvelle ligne");
    }
    assert!(desk.sync(&mut double, "host-b", &["ses-1"], NOW + 10).is_err());
    assert_eq!(desk.remote("host-b").unwrap().last_sync_ms(), Some(NOW));
    desk.sync(&mut double, "host-b", &["ses-1"], NOW + 20).unwrap();
    assert_eq!(desk.remote("host-b").unwrap().last_sync_ms(), Some(NOW + 20));
}

#[test]
fn quota_never_evicts_an_admitted_action() {
    let (mut hosts, mut desk) = connected();
    let receipt = desk.send(&mut hosts, "host-b", "ses-1", "first", NOW).unwrap();
    let b = hosts.authority_mut("host-b").unwrap();
    for i in 1..MAX_RECEIPTS {
        b.receipts.insert((DESK.into(), format!("other-{i}")), receipt.clone());
    }
    assert_eq!(
        desk.send(&mut hosts, "host-b", "ses-1", "last", NOW),
        Err(Blocked::Refused(Code::ReceiptLimit))
    );
    let first = client::Draft {
        turn: Some(1),
        session: "ses-1",
        key: &receipt.key,
        text: "first",
        grant: None,
    };
    assert_eq!(desk.send_draft(&mut hosts, "host-b", first, NOW).unwrap(), receipt);
    assert_eq!(host_count(&hosts), 1);
}

#[test]
fn invalid_limits_never_advance_the_log() {
    let (mut hosts, mut desk) = connected();
    let b = hosts.authority_mut("host-b").unwrap();
    let bad = consent(b, DESK, ClientKind::Desktop, ALL);
    b.next_grant = u32::MAX;
    assert!(b.consent(bad).is_err());
    b.source.sessions[0].turn = u32::MAX;
    assert!(desk
        .send(&mut hosts, "host-b", "ses-1", &"a".repeat(MAX_MESSAGE_BYTES + 1), NOW)
        .is_err());
    desk.sync(&mut hosts, "host-b", &["ses-1"], NOW).unwrap();
    assert!(desk.send(&mut hosts, "host-b", "ses-1", "x", NOW).is_err());
    assert_eq!(host_count(&hosts), 0);
}

#[test]
fn duplicate_sessions_in_a_listing_are_not_a_successful_sync() {
    let (mut hosts, mut desk) = connected();
    let mut other = Altered(&mut hosts, |r| {
        if let Reply::Sessions(s) = r {
            s.sessions.push(s.sessions[0].clone());
        }
    });
    assert_eq!(
        desk.sync(&mut other, "host-b", &["ses-1"], NOW + 1),
        Err(Code::ContractIncompatible)
    );
    let r = desk.remote("host-b").unwrap();
    assert!(r.sessions().is_empty() && r.timeline("ses-1").is_none());
}
