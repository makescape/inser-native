//! MOB-02 · T235 · essais de l'association d'appareils sur doubles en mémoire : portée limitée,
//! invitation à usage unique, interruption, reçu après perte, expiration, annulation, retrait
//! concurrent, destination vérifiée à chaque geste, aucune extension de droits.

mod vectors;

use super::double::Line;
use super::*;
use crate::harness::attachment::client::{Blocked, Desk, LinkState};
use crate::harness::attachment::{
    availability, Call, Code, Command, Decision, DeviceState, Reply, Target, Transport, Unavailable, CONTRACT,
};
use crate::harness::mobile::{Event, HostSource, JournalSource, ProjectSource, RequestSource, SessionSource};
use crate::i18n::{with_language, Language};

const NOW: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;
const ACCOUNT: &str = "acct-owner";
const PHONE: &str = "dev-phone";
const TABLET: &str = "dev-tablet";
const SPARE: &str = "dev-spare";
const PROFILE: &str = "profil-recette";
const READ: &[Operation] = &[Operation::SessionsRead, Operation::ThreadRead, Operation::DiffRead];
const DECIDE: &[Operation] = &[
    Operation::SessionsRead,
    Operation::ThreadRead,
    Operation::DiffRead,
    Operation::DecisionOnce,
];

fn event(seq: u64, kind: &str, text: Option<&str>) -> Event {
    Event {
        seq,
        kind: kind.into(),
        turn: Some(1),
        request_id: None,
        revision: None,
        text: text.map(Into::into),
    }
}

fn session(id: &str, project: &str, witness: &str) -> SessionSource {
    SessionSource {
        id: id.into(),
        project: project.into(),
        title: format!("Fil {id}"),
        state: "running".into(),
        turn: 1,
        journal: JournalSource {
            epoch: format!("ep-{id}"),
            retained_from: 1,
            events: vec![event(1, "turn.started", None), event(2, "message", Some(witness))],
        },
    }
}

/// Un hôte « Atelier » à deux projets : alpha (A) et beta (B), un fil chacun, une demande sur B.
pub(super) fn host(id: &str) -> Authority {
    let source = HostSource {
        id: id.into(),
        label: "Atelier".into(),
        offered: Vec::new(),
        projects: vec![
            ProjectSource {
                id: "proj-a".into(),
                label: "alpha".into(),
            },
            ProjectSource {
                id: "proj-b".into(),
                label: "beta".into(),
            },
        ],
        sessions: vec![
            session("ses-a", "proj-a", "témoin A : pomme"),
            session("ses-b", "proj-b", "témoin B : cerise"),
        ],
        requests: vec![RequestSource {
            id: "req-b".into(),
            session: "ses-b".into(),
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
    Authority::new(source, PROFILE, 1, Operation::ALL, NOW)
}

fn scope(projects: &[&str], operations: &[Operation]) -> Scope {
    Scope {
        projects: projects.iter().map(|p| p.to_string()).collect(),
        operations: operations.iter().copied().collect(),
        duration_ms: HOUR,
    }
}

fn offer(client: ClientKind, projects: &[&str], operations: &[Operation]) -> Offer {
    Offer {
        account: ACCOUNT.into(),
        client,
        scope: scope(projects, operations),
        ttl_ms: 10 * MIN,
    }
}

fn secret(tag: &str) -> Secret {
    Secret::new(&format!("synthetic-secret-{tag}-0123456789abcdef")).expect("secret synthétique")
}

/// Deux hôtes homonymes : host-1 (celui du propriétaire) et host-2.
fn line() -> Line {
    Line::new(vec![host("host-1"), host("host-2")])
}

fn issue(line: &mut Line, host: &str, offer: Offer, tag: &str) -> Ticket {
    line.authority_mut(host)
        .unwrap()
        .invite(offer, secret(tag))
        .expect("invitation")
        .ticket
}

fn active(line: &Line, host: &str) -> Vec<String> {
    line.authority(host)
        .unwrap()
        .devices()
        .into_iter()
        .filter(|d| d.state == DeviceState::Active)
        .map(|d| d.device)
        .collect()
}

fn all_devices(line: &Line, host: &str) -> usize {
    line.authority(host).unwrap().devices().len()
}

/// Associe un appareil par invitation puis rattache l'hôte sur son poste et le lit.
fn paired(line: &mut Line, device: &str, projects: &[&str], operations: &[Operation], tag: &str) -> Desk {
    let ticket = issue(line, "host-1", offer(ClientKind::Mobile, projects, operations), tag);
    let mut enrollment = Enrollment::new(ticket, device, ACCOUNT, ClientKind::Mobile);
    enrollment.claim(line).expect("association");
    let mut desk = Desk::new(device, ACCOUNT, ClientKind::Mobile);
    assert!(enrollment.attach(&mut desk));
    desk.sync(line, "host-1", &["ses-a", "ses-b"], NOW).expect("lecture");
    let welcome = desk.remote("host-1").unwrap().welcome().unwrap().clone();
    enrollment.confirm(&welcome).expect("droits relus conformes au reçu");
    desk
}

/// Un appel brut de l'appareil, avec la cible qu'il vient de relire : seul l'hôte tranche.
fn raw(line: &Line, device: &str, command: Command) -> Call {
    let host = line.authority("host-1").unwrap();
    let grant = host.devices().into_iter().find(|d| d.device == device).unwrap();
    Call {
        contract: CONTRACT.into(),
        device: device.into(),
        account: ACCOUNT.into(),
        client: ClientKind::Mobile,
        target: Target {
            host_id: "host-1".into(),
            owner_generation: host.owner_generation(),
            grant_version: grant.grant_version,
        },
        command,
    }
}

fn answer(line: &mut Line, call: &Call) -> Result<Reply, Code> {
    match line.call(call) {
        Ok(r) => r.map_err(|refusal| refusal.code),
        Err(failure) => panic!("double injoignable : {failure:?}"),
    }
}

fn writes() -> [Command; 3] {
    [
        Command::Send {
            session: "ses-b".into(),
            turn: 1,
            text: "écriture refusée".into(),
            key: "k-send".into(),
        },
        Command::Decide {
            session: "ses-b".into(),
            request: "req-b".into(),
            revision: 1,
            decision: Decision::Allow,
            key: "k-decide".into(),
        },
        Command::Create {
            project: "proj-b".into(),
            title: "nouveau".into(),
            text: "création refusée".into(),
            key: "k-create".into(),
        },
    ]
}

fn sessions_seen(desk: &Desk) -> Vec<String> {
    desk.remote("host-1")
        .unwrap()
        .sessions()
        .iter()
        .map(|s| s.session_id.clone())
        .collect()
}

// ---------- MOB-02.1 ----------

#[test]
fn mob02_1_read_only_on_b_shows_b_only_and_the_host_refuses_every_mutation() {
    let mut line = line();
    let tablet = paired(&mut line, TABLET, &["proj-a", "proj-b"], DECIDE, "tablet");
    let phone = paired(&mut line, PHONE, &["proj-b"], READ, "phone");

    assert_eq!(sessions_seen(&phone), ["ses-b"]);
    assert_eq!(sessions_seen(&tablet), ["ses-a", "ses-b"]);
    let welcome = phone.remote("host-1").unwrap().welcome().unwrap();
    assert_eq!(welcome.projects, ["proj-b"]);
    assert!(!welcome.operations.iter().any(|o| o.writes()));
    // Le fil de A n'existe pas pour le téléphone, ni dans sa liste, ni à la demande.
    let snapshot_a = raw(
        &line,
        PHONE,
        Command::Snapshot {
            session: "ses-a".into(),
        },
    );
    assert_eq!(answer(&mut line, &snapshot_a).unwrap_err(), Code::NotFound);
    assert!(phone
        .remote("host-1")
        .unwrap()
        .timeline("ses-a")
        .is_none_or(|t| t.events().is_empty()));
    // Les mutations sont refusées par l'hôte lui-même, appel brut compris.
    for command in writes() {
        let op = command.needs().unwrap();
        let call = raw(&line, PHONE, command);
        assert_eq!(answer(&mut line, &call).unwrap_err(), Code::OperationMissing, "{op:?}");
    }
    assert_eq!(line.authority("host-1").unwrap().admitted(), 0);
    // Côté appareil, rien ne part non plus.
    let mut phone = phone;
    assert_eq!(
        phone.send(&mut line, "host-1", "ses-b", "texte", NOW).unwrap_err(),
        Blocked::Operation(Operation::TurnSend)
    );
    assert_eq!(line.authority("host-1").unwrap().admitted(), 0);
    // L'hôte voisin homonyme n'a rien vu.
    assert!(line.authority("host-2").unwrap().devices().is_empty());
}

// ---------- MOB-02.2 ----------

#[test]
fn mob02_2_expired_invitation_fails_and_adds_no_device() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "exp");
    line.authority_mut("host-1").unwrap().now_ms = NOW + 10 * MIN;
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::InvitationExpired);
    assert_eq!(phone.state(), EnrollState::Refused(PairCode::InvitationExpired));
    assert_eq!(all_devices(&line, "host-1"), 0);
    let invitations = line.authority("host-1").unwrap().invitations();
    assert_eq!(invitations[0].state, InvitationState::Expired);
    // Pas de nouvel essai à l'aveugle : le refus est rendu sans rien envoyer.
    line.set_online("host-1", false);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::InvitationExpired);
}

#[test]
fn mob02_2_consumed_invitation_cannot_be_reused_by_another_client() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "once");
    let mut phone = Enrollment::new(ticket.clone(), PHONE, ACCOUNT, ClientKind::Mobile);
    let receipt = phone.claim(&mut line).unwrap();
    assert_eq!(active(&line, "host-1"), [PHONE]);
    // Un autre appareil du même compte présente la même invitation.
    let mut spare = Enrollment::new(ticket.clone(), SPARE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(spare.claim(&mut line).unwrap_err(), PairCode::InvitationUsed);
    // Et sa relecture de reçu ne lui donne rien non plus.
    assert_eq!(all_devices(&line, "host-1"), 1);
    assert_eq!(
        line.authority("host-1").unwrap().invitations()[0].state,
        InvitationState::Consumed
    );
    // Le même téléphone qui rejoue la même réclamation obtient le même reçu, sans nouvelle version.
    let again = line
        .authority_mut("host-1")
        .unwrap()
        .pair(&PairCall::new(&ticket, PHONE, ACCOUNT, ClientKind::Mobile, Gesture::Claim))
        .unwrap();
    assert_eq!(again, receipt);
    assert_eq!(
        line.authority("host-1").unwrap().devices()[0].grant_version,
        receipt.grant_version
    );
}

#[test]
fn mob02_2_cancelled_invitation_fails_and_adds_no_device() {
    let mut line = line();
    let issued = line
        .authority_mut("host-1")
        .unwrap()
        .invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret("cancel"))
        .unwrap();
    assert!(line.authority_mut("host-1").unwrap().cancel_invitation(&issued.view.id));
    assert!(!line.authority_mut("host-1").unwrap().cancel_invitation(&issued.view.id));
    let mut phone = Enrollment::new(issued.ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::InvitationCancelled);
    assert_eq!(all_devices(&line, "host-1"), 0);
    assert_eq!(
        line.authority("host-1").unwrap().invitations()[0].state,
        InvitationState::Cancelled
    );
}

// ---------- MOB-02.3 ----------

#[test]
fn mob02_3_revoking_one_device_refuses_it_while_the_other_and_the_host_continue() {
    let mut line = line();
    let mut tablet = paired(&mut line, TABLET, &["proj-a", "proj-b"], DECIDE, "tablet");
    let mut phone = paired(&mut line, PHONE, &["proj-b"], READ, "phone");
    let turn_before = line.authority("host-1").unwrap().session("ses-b").unwrap().turn;

    assert!(line.authority_mut("host-1").unwrap().revoke(PHONE));
    // Le travail de l'hôte continue pendant et après le retrait.
    line.authority_mut("host-1").unwrap().work("ses-b", "suite sur l'hôte");

    // Le téléphone : refusé, purgé, plus aucune donnée.
    assert_eq!(
        phone.sync(&mut line, "host-1", &["ses-b"], NOW + MIN),
        Err(Code::Revoked)
    );
    let remote = phone.remote("host-1").unwrap();
    assert_eq!(remote.state(), LinkState::Revoked);
    assert!(remote.sessions().is_empty() && remote.welcome().is_none() && remote.timeline("ses-b").is_none());
    for command in [
        Command::Hello,
        Command::Sessions,
        Command::Snapshot {
            session: "ses-b".into(),
        },
    ] {
        let call = raw(&line, PHONE, command);
        assert_eq!(answer(&mut line, &call).unwrap_err(), Code::Revoked);
    }
    // La tablette : toujours active, retrouve la même session en cours avec la suite de l'hôte.
    tablet.sync(&mut line, "host-1", &["ses-b"], NOW + MIN).unwrap();
    let texts: Vec<String> = tablet
        .remote("host-1")
        .unwrap()
        .timeline("ses-b")
        .unwrap()
        .events()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    assert_eq!(texts, ["témoin B : cerise", "suite sur l'hôte"]);
    assert_eq!(active(&line, "host-1"), [TABLET]);
    let host = line.authority("host-1").unwrap();
    assert_eq!(host.session("ses-b").unwrap().turn, turn_before);
    assert_eq!(host.session("ses-b").unwrap().state, "running");
    // Le reçu du retrait est pris en compte : le refus a été remis à l'appareil.
    let change = host.rights_receipt(PHONE).unwrap();
    assert_eq!(change.kind, ChangeKind::Revoked);
    assert!(change.applied_at_ms.is_some());
    assert_eq!(host.last_seen(TABLET), Some(NOW));
}

// ---------- interruption, perte, reprise ----------

#[test]
fn an_interrupted_claim_delivered_nothing_and_the_invitation_stays_usable() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "cut");
    line.set_online("host-1", false);
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::HostOffline);
    assert_eq!(phone.state(), EnrollState::Ready);
    assert_eq!(all_devices(&line, "host-1"), 0);
    assert_eq!(
        line.authority("host-1").unwrap().invitations()[0].state,
        InvitationState::Pending
    );
    line.set_online("host-1", true);
    phone.claim(&mut line).unwrap();
    assert_eq!(phone.state(), EnrollState::Paired);
    assert_eq!(active(&line, "host-1"), [PHONE]);
}

#[test]
fn a_lost_claim_reply_is_reconciled_by_receipt_and_never_grants_twice() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "lost");
    line.lose_next_pairing("host-1");
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::Uncertain);
    assert_eq!(phone.state(), EnrollState::Uncertain);
    let version = line.authority("host-1").unwrap().devices()[0].grant_version;
    // Rien ne repart à l'aveugle : une nouvelle réclamation est bloquée.
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::Uncertain);
    // Le rapprochement hors ligne laisse l'effet incertain.
    line.set_online("host-1", false);
    assert_eq!(phone.reconcile(&mut line).unwrap_err(), PairCode::HostOffline);
    assert_eq!(phone.state(), EnrollState::Uncertain);
    line.set_online("host-1", true);
    let receipt = phone.reconcile(&mut line).unwrap();
    assert_eq!(receipt.grant_version, version);
    assert_eq!(phone.state(), EnrollState::Paired);
    assert_eq!(all_devices(&line, "host-1"), 1);
    assert_eq!(line.authority("host-1").unwrap().devices()[0].grant_version, version);
    // Relire de nouveau rend le même reçu.
    assert_eq!(phone.reconcile(&mut line).unwrap(), receipt);
}

#[test]
fn a_receipt_read_before_any_admission_says_unknown_and_lets_the_owner_claim_explicitly() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "unk");
    let lookup = PairCall::new(&ticket, PHONE, ACCOUNT, ClientKind::Mobile, Gesture::Receipt);
    assert_eq!(
        line.authority_mut("host-1").unwrap().pair(&lookup).unwrap_err(),
        PairCode::ReceiptUnknown
    );
    // La relecture ne consomme rien et n'ajoute aucun appareil.
    assert_eq!(all_devices(&line, "host-1"), 0);
    assert_eq!(
        line.authority("host-1").unwrap().invitations()[0].state,
        InvitationState::Pending
    );
}

#[test]
fn a_revocation_racing_a_lost_claim_is_reported_on_reconcile_and_nothing_comes_back() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "race");
    line.lose_next_pairing("host-1");
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::Uncertain);
    // Le propriétaire voit l'appareil et le retire avant que l'appareil ne relise le reçu.
    assert!(line.authority_mut("host-1").unwrap().revoke(PHONE));
    assert_eq!(phone.reconcile(&mut line).unwrap_err(), PairCode::Revoked);
    assert_eq!(phone.state(), EnrollState::Refused(PairCode::Revoked));
    let mut desk = Desk::new(PHONE, ACCOUNT, ClientKind::Mobile);
    assert!(!phone.attach(&mut desk));
    assert!(desk.remote("host-1").is_none());
    assert!(active(&line, "host-1").is_empty());
}

#[test]
fn a_cancellation_racing_a_claim_has_a_single_winner() {
    // L'annulation arrive d'abord : la réclamation échoue.
    let mut line = line();
    let issued = line
        .authority_mut("host-1")
        .unwrap()
        .invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret("first"))
        .unwrap();
    line.authority_mut("host-1").unwrap().cancel_invitation(&issued.view.id);
    let mut phone = Enrollment::new(issued.ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::InvitationCancelled);
    assert_eq!(all_devices(&line, "host-1"), 0);
    // La réclamation arrive d'abord : l'annulation n'a plus d'effet, le retrait reste possible.
    let issued = line
        .authority_mut("host-1")
        .unwrap()
        .invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret("second"))
        .unwrap();
    let mut phone = Enrollment::new(issued.ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    phone.claim(&mut line).unwrap();
    assert!(!line.authority_mut("host-1").unwrap().cancel_invitation(&issued.view.id));
    assert_eq!(active(&line, "host-1"), [PHONE]);
}

#[test]
fn two_devices_racing_for_one_invitation_yield_a_single_device() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "two");
    let mut first = Enrollment::new(ticket.clone(), PHONE, ACCOUNT, ClientKind::Mobile);
    let mut second = Enrollment::new(ticket, SPARE, ACCOUNT, ClientKind::Mobile);
    line.lose_next_pairing("host-1");
    assert_eq!(first.claim(&mut line).unwrap_err(), PairCode::Uncertain);
    assert_eq!(second.claim(&mut line).unwrap_err(), PairCode::InvitationUsed);
    assert_eq!(second.reconcile(&mut line).unwrap_err(), PairCode::InvitationUsed);
    first.reconcile(&mut line).unwrap();
    assert_eq!(active(&line, "host-1"), [PHONE]);
}

// ---------- destination vérifiée à chaque geste ----------

#[test]
fn the_destination_is_checked_on_every_gesture_and_a_mismatch_consumes_nothing() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "dest");
    let base = PairCall::new(&ticket, PHONE, ACCOUNT, ClientKind::Mobile, Gesture::Claim);
    let refused = |line: &mut Line, host: &str, call: PairCall| line.authority_mut(host).unwrap().pair(&call).unwrap_err();

    // Une invitation de host-1 présentée à son homonyme host-2.
    assert_eq!(refused(&mut line, "host-2", base.clone()), PairCode::WrongHost);
    let mut elsewhere = base.clone();
    elsewhere.destination.host_id = "host-2".into();
    assert_eq!(refused(&mut line, "host-2", elsewhere), PairCode::InvitationUnknown);
    // Autre profil, autre compte, autre nature de client.
    let mut other = base.clone();
    other.destination.profile = "autre-profil".into();
    assert_eq!(refused(&mut line, "host-1", other), PairCode::DestinationMismatch);
    let mut other = base.clone();
    other.account = "acct-other".into();
    assert_eq!(refused(&mut line, "host-1", other), PairCode::DestinationMismatch);
    let mut other = base.clone();
    other.client = ClientKind::Desktop;
    assert_eq!(refused(&mut line, "host-1", other), PairCode::DestinationMismatch);
    // Projet, droits et durée attendus : exactement ceux de l'invitation, ni plus ni moins.
    for wider in [
        scope(&["proj-a", "proj-b"], READ),
        scope(&["proj-b"], DECIDE),
        scope(&["proj-b"], &[Operation::SessionsRead]),
        Scope {
            duration_ms: 2 * HOUR,
            ..scope(&["proj-b"], READ)
        },
    ] {
        let mut other = base.clone();
        other.scope = wider;
        assert_eq!(refused(&mut line, "host-1", other), PairCode::ScopeMismatch);
    }
    assert_eq!(all_devices(&line, "host-1"), 0);
    assert_eq!(
        line.authority("host-1").unwrap().invitations()[0].state,
        InvitationState::Pending
    );
    // Côté appareil : une identité qui ne correspond pas à l'invitation n'envoie rien.
    line.set_online("host-1", false);
    let mut desk_client = Enrollment::new(ticket.clone(), PHONE, ACCOUNT, ClientKind::Desktop);
    assert_eq!(desk_client.claim(&mut line).unwrap_err(), PairCode::DestinationMismatch);
    let mut other_account = Enrollment::new(ticket.clone(), PHONE, "acct-other", ClientKind::Mobile);
    assert_eq!(other_account.claim(&mut line).unwrap_err(), PairCode::DestinationMismatch);
    line.set_online("host-1", true);
    // Nouvelle génération du propriétaire : l'invitation ne vaut plus rien.
    line.authority_mut("host-1").unwrap().change_owner();
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut line).unwrap_err(), PairCode::GenerationChanged);
    assert_eq!(
        line.authority("host-1").unwrap().invitations()[0].state,
        InvitationState::Stale
    );
    assert_eq!(all_devices(&line, "host-1"), 0);
}

#[test]
fn an_already_paired_device_is_not_silently_replaced_by_another_invitation() {
    let mut line = line();
    let _phone = paired(&mut line, PHONE, &["proj-b"], READ, "phone");
    let wider = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-a", "proj-b"], DECIDE), "wider");
    let mut again = Enrollment::new(wider, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(again.claim(&mut line).unwrap_err(), PairCode::AlreadyPaired);
    let device = &line.authority("host-1").unwrap().devices()[0];
    assert_eq!(device.projects, ["proj-b"]);
    // Après un retrait explicite, une nouvelle invitation acceptée remplace l'accès.
    line.authority_mut("host-1").unwrap().revoke(PHONE);
    let fresh = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-a"], READ), "fresh");
    Enrollment::new(fresh, PHONE, ACCOUNT, ClientKind::Mobile)
        .claim(&mut line)
        .unwrap();
    assert_eq!(line.authority("host-1").unwrap().devices()[0].projects, ["proj-a"]);
}

// ---------- secret et horloge ----------

#[test]
fn the_invitation_secret_never_appears_in_diagnostics_and_guessing_locks_it() {
    let mut line = line();
    let issued = line
        .authority_mut("host-1")
        .unwrap()
        .invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret("hidden"))
        .unwrap();
    let raw_secret = issued.ticket.secret().expose().to_owned();
    let call = PairCall::new(&issued.ticket, PHONE, ACCOUNT, ClientKind::Mobile, Gesture::Claim);
    let enrollment = Enrollment::new(issued.ticket.clone(), PHONE, ACCOUNT, ClientKind::Mobile);
    let host = line.authority("host-1").unwrap();
    let shown = [
        format!("{:?}", issued.ticket),
        format!("{:?}", issued.ticket.secret()),
        format!("{call:?}"),
        format!("{enrollment:?}"),
        format!("{:?}", issued.view),
        serde_json::to_string(&issued.view).unwrap(),
        serde_json::to_string(&host.invitations()).unwrap(),
    ];
    let digest = crate::catalog::sha256_of_bytes(raw_secret.as_bytes());
    for text in &shown {
        assert!(!text.contains(&raw_secret), "{text}");
        assert!(!text.contains(&digest), "{text}");
    }
    assert!(Secret::new("court").is_none());
    assert!(Secret::new(&format!("{} avec espace", "x".repeat(40))).is_none());
    // Un même secret ne sert pas deux invitations.
    assert_eq!(
        line.authority_mut("host-1")
            .unwrap()
            .invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret("hidden"))
            .unwrap_err(),
        PairCode::InvalidParams
    );
    // Deviner : la même réponse qu'une invitation inconnue, puis verrouillage.
    let mut guess = call.clone();
    guess.secret = secret("guess");
    for _ in 0..MAX_ATTEMPTS {
        assert_eq!(
            line.authority_mut("host-1").unwrap().pair(&guess).unwrap_err(),
            PairCode::InvitationUnknown
        );
    }
    assert_eq!(
        line.authority_mut("host-1").unwrap().pair(&call).unwrap_err(),
        PairCode::InvitationCancelled
    );
    assert_eq!(
        line.authority("host-1").unwrap().invitations()[0].state,
        InvitationState::Locked
    );
    assert_eq!(all_devices(&line, "host-1"), 0);
}

#[test]
fn only_the_host_clock_judges_and_a_rewound_clock_admits_nothing() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "clock");
    // Horloge de l'hôte revenue avant l'émission : refusé, rien n'est consommé.
    line.authority_mut("host-1").unwrap().now_ms = NOW - 1;
    let call = PairCall::new(&ticket, PHONE, ACCOUNT, ClientKind::Mobile, Gesture::Claim);
    assert_eq!(
        line.authority_mut("host-1").unwrap().pair(&call).unwrap_err(),
        PairCode::InvitationExpired
    );
    // Juste avant l'échéance : admis. L'autorisation dure exactement la durée consentie.
    line.authority_mut("host-1").unwrap().now_ms = NOW + 10 * MIN - 1;
    let receipt = line.authority_mut("host-1").unwrap().pair(&call).unwrap();
    assert_eq!(receipt.expires_at_ms, NOW + 10 * MIN - 1 + HOUR);
    // Durées d'invitation hors bornes refusées.
    for ttl_ms in [0, -1, INVITATION_MAX_MS + 1] {
        let refused = line
            .authority_mut("host-1")
            .unwrap()
            .invite(
                Offer {
                    ttl_ms,
                    ..offer(ClientKind::Mobile, &["proj-b"], READ)
                },
                secret(&format!("ttl{ttl_ms}")),
            )
            .unwrap_err();
        assert_eq!(refused, PairCode::InvalidParams);
    }
}

// ---------- aucune extension automatique des droits ----------

#[test]
fn rights_are_never_extended_automatically() {
    let mut line = line();
    let host = line.authority_mut("host-1").unwrap();
    // Un téléphone poursuit un fil si le propriétaire le choisit ; il n'en crée jamais.
    assert_eq!(
        host.invite(
            offer(
                ClientKind::Mobile,
                &["proj-b"],
                &[Operation::SessionsRead, Operation::ThreadRead, Operation::SessionCreate]
            ),
            secret("send")
        )
        .unwrap_err(),
        PairCode::ConsentInvalid
    );
    // Un projet inconnu, une opération sans prérequis : refusés avant toute invitation.
    assert_eq!(
        host.invite(offer(ClientKind::Mobile, &["proj-z"], READ), secret("z"))
            .unwrap_err(),
        PairCode::ConsentInvalid
    );
    assert_eq!(
        host.invite(
            offer(ClientKind::Mobile, &["proj-b"], &[Operation::DecisionOnce]),
            secret("blind")
        )
        .unwrap_err(),
        PairCode::ConsentInvalid
    );
    assert!(host.invitations().is_empty());

    let mut tablet = paired(&mut line, TABLET, &["proj-a", "proj-b"], DECIDE, "tablet");
    let host = line.authority_mut("host-1").unwrap();
    let before = host.devices()[0].clone();
    // Restreindre ne peut que réduire, et ne prolonge jamais l'échéance.
    host.now_ms = NOW + MIN;
    assert_eq!(
        host.restrict(TABLET, ["proj-a".to_string(), "proj-b".into()].into(), Operation::ALL.into_iter().collect())
            .unwrap_err()
            .code,
        Code::ConsentInvalid
    );
    let narrowed = host
        .restrict(TABLET, ["proj-b".to_string()].into(), READ.iter().copied().collect())
        .unwrap();
    assert_eq!(narrowed.expires_at_ms, before.expires_at_ms);
    assert!(narrowed.grant_version > before.grant_version);
    // La tablette relit : portée réduite, aucune mutation possible.
    tablet.sync(&mut line, "host-1", &["ses-a", "ses-b"], NOW + MIN).ok();
    tablet.sync(&mut line, "host-1", &["ses-a", "ses-b"], NOW + MIN).unwrap();
    assert_eq!(sessions_seen(&tablet), ["ses-b"]);
    let decide = raw(&line, TABLET, writes()[1].clone());
    assert_eq!(answer(&mut line, &decide).unwrap_err(), Code::OperationMissing);

    // Un reçu plus large que l'invitation est refusé par l'appareil et n'est jamais utilisé.
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "forged");
    let mut forged = Forger(line);
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut forged).unwrap_err(), PairCode::ReceiptMismatch);
    let mut desk = Desk::new(PHONE, ACCOUNT, ClientKind::Mobile);
    assert!(!phone.attach(&mut desk));
}

/// Un double qui élargit le reçu rendu par l'hôte : l'appareil doit le refuser.
struct Forger(Line);

impl PairTransport for Forger {
    fn pair(&mut self, call: &PairCall) -> Result<Result<Paired, PairCode>, crate::harness::attachment::Failure> {
        self.0.pair(call).map(|r| {
            r.map(|mut p| {
                p.projects.push("proj-a".into());
                p
            })
        })
    }
}

#[test]
fn a_wider_welcome_after_reconnection_is_not_taken_as_the_agreed_rights() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "confirm");
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    phone.claim(&mut line).unwrap();
    let mut desk = Desk::new(PHONE, ACCOUNT, ClientKind::Mobile);
    phone.attach(&mut desk);
    desk.sync(&mut line, "host-1", &[], NOW).unwrap();
    let welcome = desk.remote("host-1").unwrap().welcome().unwrap().clone();
    phone.confirm(&welcome).unwrap();
    let mut wider = welcome.clone();
    wider.projects.push("proj-a".into());
    assert_eq!(phone.confirm(&wider).unwrap_err(), PairCode::ScopeMismatch);
    let mut longer = welcome.clone();
    longer.expires_at_ms += HOUR;
    assert_eq!(phone.confirm(&longer).unwrap_err(), PairCode::ScopeMismatch);
    let mut elsewhere = welcome.clone();
    elsewhere.host.id = "host-2".into();
    assert_eq!(phone.confirm(&elsewhere).unwrap_err(), PairCode::DestinationMismatch);
    let mut narrower = welcome;
    narrower.operations.retain(|o| *o == Operation::SessionsRead);
    narrower.grant_version += 1;
    phone.confirm(&narrower).unwrap();
}

#[test]
fn a_copy_of_mobile_access_never_serves_a_new_request() {
    let mut line = line();
    let _phone = paired(&mut line, PHONE, &["proj-b"], READ, "phone");
    // Une copie du périmètre prise avant le retrait…
    let host = line.authority("host-1").unwrap();
    let copy = host
        .grant(PHONE)
        .unwrap()
        .mobile_access(host.offered());
    assert!(copy.projects.contains("proj-b"));
    line.authority_mut("host-1").unwrap().revoke(PHONE);
    // …ne sert à rien : l'hôte relit l'autorisation à chaque appel.
    let call = raw(&line, PHONE, Command::Sessions);
    assert_eq!(answer(&mut line, &call).unwrap_err(), Code::Revoked);
    assert!(line.authority("host-1").unwrap().grant(PHONE).unwrap().revoked);
}

// ---------- reçu du changement de droits et dernière synchronisation ----------

#[test]
fn the_rights_change_receipt_is_shown_and_applied_after_reconnection() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-a", "proj-b"], DECIDE), "rights");
    let mut enrollment = Enrollment::new(ticket, TABLET, ACCOUNT, ClientKind::Mobile);
    enrollment.claim(&mut line).unwrap();
    let host = line.authority("host-1").unwrap();
    let granted = host.rights_receipt(TABLET).unwrap().clone();
    assert_eq!(granted.kind, ChangeKind::Granted);
    assert!(granted.applied_at_ms.is_none(), "pas encore relu par l'appareil");
    assert_eq!(host.last_seen(TABLET), None);

    let mut tablet = Desk::new(TABLET, ACCOUNT, ClientKind::Mobile);
    enrollment.attach(&mut tablet);
    tablet.sync(&mut line, "host-1", &["ses-b"], NOW).unwrap();
    let host = line.authority_mut("host-1").unwrap();
    assert_eq!(host.rights_receipt(TABLET).unwrap().applied_at_ms, Some(NOW));
    assert_eq!(host.last_seen(TABLET), Some(NOW));

    // Le propriétaire passe la tablette en lecture seule pendant qu'elle est hors ligne.
    host.now_ms = NOW + 5 * MIN;
    host.restrict(TABLET, ["proj-b".to_string()].into(), READ.iter().copied().collect())
        .unwrap();
    let change = host.rights_receipt(TABLET).unwrap().clone();
    assert_eq!(change.kind, ChangeKind::Restricted);
    assert_eq!(change.projects, ["proj-b"]);
    assert_eq!(change.applied_at_ms, None);
    line.set_online("host-1", false);
    assert_eq!(
        tablet.sync(&mut line, "host-1", &["ses-b"], NOW + 6 * MIN),
        Err(Code::HostOffline)
    );
    assert_eq!(line.authority("host-1").unwrap().rights_receipt(TABLET).unwrap().applied_at_ms, None);
    // Reconnexion : l'appareil relit, le reçu est pris en compte et les droits relus le confirment.
    line.set_online("host-1", true);
    line.authority_mut("host-1").unwrap().now_ms = NOW + 7 * MIN;
    tablet.sync(&mut line, "host-1", &["ses-b"], NOW + 7 * MIN).unwrap();
    let host = line.authority("host-1").unwrap();
    assert_eq!(host.rights_receipt(TABLET).unwrap().applied_at_ms, Some(NOW + 7 * MIN));
    assert_eq!(host.last_seen(TABLET), Some(NOW + 7 * MIN));
    let welcome = tablet.remote("host-1").unwrap().welcome().unwrap();
    assert_eq!(welcome.grant_version, change.grant_version);
    enrollment.confirm(welcome).unwrap();
    assert!(!welcome.operations.contains(&Operation::DecisionOnce));
}

// ---------- production, libellés, banc ----------

#[test]
fn production_serves_no_pairing_and_says_why() {
    let mut line = line();
    let ticket = issue(&mut line, "host-1", offer(ClientKind::Mobile, &["proj-b"], READ), "prod");
    let mut phone = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    assert_eq!(phone.claim(&mut Unavailable).unwrap_err(), PairCode::TransportUnavailable);
    assert_eq!(phone.state(), EnrollState::Ready);
    assert!(availability().is_err());
    assert!(pairing_availability().unwrap_err().contains("inser.attach/1"));
    with_language(Language::French, || {
        assert!(pairing_availability().unwrap_err().contains("Aucun transport"))
    });
    // Le banc n'existe que sous la feature `automation` avec INSER_PAIR_RECIPE=mob02.
    assert_eq!((RECIPE_ENV, RECIPE_VALUE), ("INSER_PAIR_RECIPE", "mob02"));
    if !cfg!(feature = "automation") {
        assert!(!recipe_requested());
        assert!(PairBench::open(NOW).is_none());
    }
}

#[test]
fn every_code_and_state_is_explained_in_english_and_french() {
    for code in PairCode::KNOWN {
        let en = code.explain();
        let fr = with_language(Language::French, || code.explain());
        assert!(!en.is_empty() && !fr.is_empty() && en != fr, "{code:?}");
        let json = serde_json::to_string(&code).unwrap();
        assert_eq!(serde_json::from_str::<PairCode>(&json).unwrap(), code);
    }
    assert_eq!(
        serde_json::from_str::<PairCode>("\"future_code\"").unwrap(),
        PairCode::Unknown
    );
    for state in [
        InvitationState::Pending,
        InvitationState::Consumed,
        InvitationState::Cancelled,
        InvitationState::Expired,
        InvitationState::Locked,
        InvitationState::Stale,
    ] {
        assert_ne!(state.label(), with_language(Language::French, || state.label()));
    }
    for kind in [ChangeKind::Granted, ChangeKind::Restricted, ChangeKind::Revoked] {
        assert_ne!(kind.label(), with_language(Language::French, || kind.label()));
    }
}

#[test]
fn pending_invitations_are_bounded() {
    let mut line = line();
    let host = line.authority_mut("host-1").unwrap();
    for n in 0..MAX_PENDING {
        host.invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret(&format!("n{n}")))
            .unwrap();
    }
    assert_eq!(
        host.invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret("over"))
            .unwrap_err(),
        PairCode::InvitationLimit
    );
    // Une invitation échue libère sa place.
    host.now_ms = NOW + 10 * MIN;
    host.invite(offer(ClientKind::Mobile, &["proj-b"], READ), secret("after"))
        .unwrap();
}

#[test]
fn the_recipe_bench_walks_mob02_without_network() {
    let mut bench = PairBench::sample(NOW);
    assert_eq!(bench.host_id(), "host-1");
    assert_eq!(bench.active_devices(), [TABLET_RECIPE]);
    // MOB-02.1
    let view = bench.invite_phone().unwrap();
    assert_eq!(view.state, InvitationState::Pending);
    bench.claim_phone().unwrap();
    assert_eq!(bench.seen_by(PHONE_RECIPE).sessions, ["ses-b"]);
    assert_eq!(bench.probe_write(PHONE_RECIPE), Some(Code::OperationMissing));
    // MOB-02.2
    assert_eq!(bench.reuse_invitation().unwrap_err(), PairCode::InvitationUsed);
    assert_eq!(bench.devices().len(), 2);
    bench.invite_phone().unwrap();
    assert!(bench.cancel_invitation());
    bench.advance_clock(16 * MIN);
    assert_eq!(bench.invitations().last().unwrap().state, InvitationState::Cancelled);
    // MOB-02.3
    assert!(bench.revoke(PHONE_RECIPE));
    bench.sync_devices();
    assert_eq!(bench.seen_by(PHONE_RECIPE).state, Some(LinkState::Revoked));
    assert!(bench.seen_by(PHONE_RECIPE).sessions.is_empty());
    let tablet = bench.seen_by(TABLET_RECIPE);
    assert_eq!(tablet.state, Some(LinkState::Online));
    assert_eq!(tablet.sessions, ["ses-a", "ses-b"]);
    assert!(bench.rights_receipt(PHONE_RECIPE).unwrap().applied_at_ms.is_some());
    assert_eq!(bench.active_devices(), [TABLET_RECIPE]);
    // Restriction de la tablette : reçu en attente puis pris en compte.
    bench.restrict_read_only(TABLET_RECIPE).unwrap();
    assert!(bench.rights_receipt(TABLET_RECIPE).unwrap().applied_at_ms.is_none());
    bench.sync_devices();
    assert!(bench.rights_receipt(TABLET_RECIPE).unwrap().applied_at_ms.is_some());
    assert_eq!(bench.seen_by(TABLET_RECIPE).sessions, ["ses-b"]);
}

#[test]
fn mob02_receipt_is_not_attached_to_a_different_account_on_the_same_device() {
    let mut line = line();
    let offer = offer(ClientKind::Mobile, &["proj-b"], READ);
    let ticket = issue(&mut line, "host-1", offer, "acct");
    let mut enrollment = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
    enrollment.claim(&mut line).unwrap();
    let mut other = Desk::new(PHONE, "other-account", ClientKind::Mobile);
    assert!(!enrollment.attach(&mut other));
    assert!(other.remote("host-1").is_none());
}

#[test]
fn mob02_receipt_must_be_issued_during_the_invitation_even_after_recovery() {
    for late in [false, true] {
        let mut line = line();
        let offer = offer(ClientKind::Mobile, &["proj-b"], READ);
        let ttl = offer.ttl_ms;
        let ticket = issue(&mut line, "host-1", offer, "dates");
        let mut enrollment = Enrollment::new(ticket.clone(), PHONE, ACCOUNT, ClientKind::Mobile);
        let mut response = enrollment.claim(&mut line).unwrap();
        let delta = if late { ttl } else { -1 };
        response.at_ms += delta;
        response.expires_at_ms += delta;
        let mut retry = Enrollment::new(ticket, PHONE, ACCOUNT, ClientKind::Mobile);
        assert_eq!(retry.accept(response), Err(PairCode::ReceiptMismatch));
        assert!(retry.receipt().is_none());
    }
}

#[test]
fn mob02_repeating_a_restriction_keeps_the_same_receipt() {
    let mut line = line();
    let _tablet = paired(&mut line, TABLET, &["proj-a", "proj-b"], DECIDE, "again");
    let host = line.authority_mut("host-1").unwrap();
    let narrowed = host.restrict(TABLET, ["proj-b".to_string()].into(), READ.iter().copied().collect()).unwrap();
    host.now_ms += MIN;
    let same = host.restrict(TABLET, ["proj-b".to_string()].into(), READ.iter().copied().collect()).unwrap();
    assert_eq!(same.grant_version, narrowed.grant_version);
    assert_eq!(same.granted_at_ms, narrowed.granted_at_ms);
    assert_eq!(same.expires_at_ms, narrowed.expires_at_ms);
}
