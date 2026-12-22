//! US51, variante réduite du 18 décembre : changer de moteur ou de compte dans le fil existant.
//! Un seul message explicite part vers la destination confirmée (`confirmedTo`), sous une seule
//! clé ; les messages antérieurs restent en pause, dans leur ordre, jusqu'à « Reprendre » ; la
//! notice `task.engine_changed` du harness dit la provenance. La pause de la file est visible et
//! persistée ; un seul relais à la fois. Harness simulé, moteurs simulés.

use parking_lot::Mutex;

use super::*;
use crate::compose::queue::key_digest;
use crate::store::PreparedContext;
use crate::store::relay::RelayFailure;

const CONTINUE: &str = "Continue where you left off.";

/// L'aperçu manuel s'ouvre : la file se met en pause. `Some` : la marque de la pause qu'il a posée.
fn open_preview(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Option<u64> {
    let mark = act(s, cx, |s, cx| s.pause_for_relay_preview(A, cx));
    cx.run_until_parked();
    mark
}

/// Le tour de A tourne ; « B » et « C » sont écrits pendant lui ; Codex est choisi au compositeur.
fn manual(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        s.echoes.clear();
        for text in ["B", "C"] {
            let message = ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
            assert!(s.queue_message(A, message, cx));
        }
    });
    cx.run_until_parked();
    // Codex choisi au menu des moteurs : sans compte nommé (`None`), comme le compositeur.
    act(s, cx, |s, cx| s.choose_engine(A, "codex", None, ModelChoice::default(), cx));
    cx.run_until_parked();
}

/// Le tour finit sans erreur, par le chemin réel (la file avance).
fn end_turn(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, cx| s.on_update(Update::Status { task_id: A.into(), state: TaskState::Idle, error: None }, cx));
    cx.run_until_parked();
}

/// Les textes en attente dans l'ordre, la suspension de la file et sa pause de relais.
fn paused(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> (Vec<String>, Option<Hold>, bool) {
    read(s, cx, |s| {
        let q = &s.queues[A];
        let waiting = q.items.iter().filter(|m| m.state == QueueState::Waiting).map(|m| m.text.clone()).collect();
        (waiting, q.hold, q.relay_pause.is_some())
    })
}

fn bc() -> Vec<String> {
    vec!["B".to_string(), "C".to_string()]
}

fn continued_on_codex() -> (String, Option<String>, Option<String>) {
    (CONTINUE.to_string(), Some("codex".to_string()), Some("default".to_string()))
}

/// AC-51.1, forme réduite : deux messages en file, quota de A épuisé. La confirmation fait partir
/// un seul envoi, vers B, sous une seule clé ; les deux messages restent en pause dans l'ordre ; la
/// notice du harness fait passer le fil sur B sans nouveau tour.
#[gpui_kit::test]
async fn ac_51_1_un_seul_envoi_vers_b_et_la_file_en_pause_dans_l_ordre(cx: &mut TestAppContext) {
    let (s, preview) = two_waiting(cx).await;
    assert!(preview.offered, "Kernel avec changement de moteur et idempotence : confirmation offerte");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert!(matches!(confirm(&s, cx, preview.fingerprint), RelayDecision::Stale(_)), "un second clic ne fait rien partir");
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    let keys: Vec<Value> = mock(cx).calls_to("harness_send").iter().map(|p| p["idempotencyKey"].clone()).collect();
    assert!(keys[1].as_str().is_some_and(|k| !k.is_empty()) && keys[1] != keys[0], "{keys:?}");
    assert_eq!(paused(&s, cx), (bc(), None, true));
    assert_eq!(hold_entry(cx), Some(json!({"relayPause": true})), "la pause, persistée");
    // Provenance : la notice existante, telle que le harness l'écrit. Rien d'autre ne part.
    let notice = json!([{"v": 1, "seq": 40, "tsMs": 40, "role": "system", "content": [
        {"type": "notice", "kind": "task.engine_changed", "text": "claude:cli>claude:perso"}]}]);
    act(&s, cx, |s, cx| s.on_update(Update::Entries { task_id: A.into(), seq: 40, entries: serde_json::from_value(notice).unwrap() }, cx));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.tasks[A].account.clone()).as_deref(), Some("perso"));
    assert_eq!(paused(&s, cx), (bc(), None, true));
    assert_eq!(sent(cx).len(), 2);
}

/// Correction 2 : le relais garde le compte affiché à la confirmation. Un autre choix entre le
/// dépôt et le départ le suspend ; « Reprendre » ne passe pas outre ; la destination confirmée
/// choisie de nouveau, il part là, une fois.
#[gpui_kit::test]
async fn manuel_un_autre_choix_entre_depot_et_depart_suspend_le_relais(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    write(&s, cx, "A");
    let echo = read(&s, cx, |s| s.echoes.get(A).cloned()).expect("l'écho de A");
    manual(&s, cx);
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    // L'écho de A attend encore son transcript : le relais confirmé attendra derrière lui.
    act(&s, cx, |s, _| {
        s.echoes.insert(A.into(), echo);
    });
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx).len(), 1, "rien ne part avant l'écho de A");
    let stored = storage(cx).all(StoreName::Queue).unwrap();
    let relay = stored.iter().find(|(_, v)| v["text"] == CONTINUE).expect("le relais écrit").1.clone();
    assert_eq!((relay["confirmedTo"]["engine"].as_str(), relay["confirmedTo"]["account"].as_str()), (Some("codex"), Some("default")));
    choose(&s, cx, "claude", "perso");
    echo_read(&s, cx);
    assert_eq!(sent(cx).len(), 1, "rien ne part vers un compte non confirmé");
    read(&s, cx, |s| {
        let q = &s.queues[A];
        assert_eq!(q.hold, Some(Hold::Failed));
        let first = &q.items[0];
        assert_eq!((first.text.as_str(), first.state), (CONTINUE, QueueState::Waiting));
        assert!(first.reason.as_deref().unwrap_or_default().contains("confirmed for Codex"), "{:?}", first.reason);
    });
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    // Codex rechoisi au menu des moteurs : compte implicite (`None`), résolu au compte confirmé.
    act(&s, cx, |s, cx| s.choose_engine(A, "codex", None, ModelChoice::default(), cx));
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx)[1..], [continued_on_codex()]);
    // « Reprendre » a levé la suspension et la pause : B et C suivent le relais, à leur tour.
    assert_eq!(paused(&s, cx), (bc(), None, false));
}

/// Une file écrite par un Inser antérieur (sans `confirmedTo` ni moteur) : ses messages restent en
/// pause derrière le relais, dans leur ordre, et gardent leur format.
#[gpui_kit::test]
async fn ancien_fichier_de_file_sans_destination(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    for (id, at, text) in [("old-b", 1, "B"), ("old-c", 2, "C")] {
        storage(cx).put(StoreName::Queue, id, &json!({"id": id, "taskId": A, "text": text, "at": at, "state": "waiting"})).unwrap();
    }
    act(&s, cx, |s, cx| {
        s.queues.clear();
        s.rt.queue_loaded = false;
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
    });
    cx.run_until_parked();
    choose(&s, cx, "codex", "default");
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    assert!(sent(cx).is_empty());
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(texts(&preview), [("B", MessageFate::Paused), ("C", MessageFate::Paused)]);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    cx.run_until_parked();
    assert_eq!(sent(cx), [continued_on_codex()]);
    assert_eq!(paused(&s, cx), (bc(), None, true));
    let stored = storage(cx).all(StoreName::Queue).unwrap();
    assert!(stored.iter().all(|(_, v)| v.get("confirmedTo").is_none()), "{stored:?}");
}

/// Sans `idempotencyProtocol`, la confirmation n'est pas offerte et l'écran le dit ; la file garde
/// son comportement antérieur. Le relais de quota non plus ne se confirme pas.
#[gpui_kit::test]
async fn sans_l_annonce_d_idempotence_la_confirmation_est_absente_et_dite(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    act(&s, cx, |s, _| s.session_protocols.idempotency_protocol = None);
    manual(&s, cx);
    assert_eq!(open_preview(&s, cx), None, "rien ne se confirme : pas de pause");
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert!(!preview.offered);
    assert!(preview.blocked.as_deref().unwrap_or_default().contains("idempotencyProtocol"), "{:?}", preview.blocked);
    assert_eq!(preview.prepared, None);
    assert_eq!(texts(&preview), [("B", MessageFate::ToDestination), ("C", MessageFate::ToDestination)]);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Refused);
    end_turn(&s, cx);
    assert_eq!(sent(cx), [("B".to_string(), Some("codex".to_string()), None)], "comportement antérieur");

    let (s, _) = two_waiting(cx).await;
    act(&s, cx, |s, _| s.session_protocols.idempotency_protocol = None);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert!(!preview.offered && preview.blocked.is_some());
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Refused);
    assert!(!act(&s, cx, |s, cx| s.accept_quota_offer(A, cx)));
    assert_eq!(sent(cx).len(), 1);
}

/// Bash : la confirmation dans le fil existant n'est pas offerte pour un choix manuel.
#[gpui_kit::test]
async fn sous_bash_la_confirmation_manuelle_n_est_pas_offerte(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    act(&s, cx, |s, _| s.bash = true);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert!(!preview.offered);
    assert!(preview.blocked.as_deref().unwrap_or_default().starts_with("Bash"), "{:?}", preview.blocked);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Refused);
    assert!(sent(cx).is_empty());
}

/// AC-51.3 : la réponse d'admission du relais est perdue, la première vérification impossible.
/// Ni la vue ni le store ne le renvoient, ni n'arrêtent de tour ; un journal tronqué sans preuve
/// positive garde l'incertitude ; la vérification qui trouve l'admission le retire, sans second
/// envoi.
#[gpui_kit::test]
async fn ac_51_3_reponse_perdue_relue_avant_tout_nouvel_essai(cx: &mut TestAppContext) {
    let (s, preview) = two_waiting(cx).await;
    let key: Arc<Mutex<Option<String>>> = Arc::default();
    let seen = key.clone();
    mock(cx).set_override("harness_send", Some(Arc::new(move |params, _| {
        *seen.lock() = params["idempotencyKey"].as_str().map(str::to_string);
        Box::pin(async move { Err("connexion perdue".to_string()) })
    })));
    mock(cx).set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal indisponible".to_string()) }))));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    let id = read(&s, cx, |s| s.queues[A].items.iter().find(|m| m.confirmed_to.is_some()).map(|m| (m.id.clone(), m.state)));
    let (id, state) = id.expect("le relais reste en file");
    assert_eq!(state, QueueState::Uncertain);
    assert_eq!(key.lock().as_deref(), Some(id.as_str()), "la clé est l'identifiant du message");
    assert_eq!(mock(cx).calls_to("harness_send").len(), 2);
    // Renvoi demandé (autre fenêtre, raccourci) : refusé dans le store, aucun tour arrêté.
    act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().state = TaskState::Running);
    act(&s, cx, |s, cx| s.send_queued_now(A, &id, cx));
    cx.run_until_parked();
    assert_eq!(mock(cx).calls_to("harness_send").len(), 2);
    assert!(mock(cx).calls_to("harness_stop").is_empty() && mock(cx).calls_to("harness_interrupt").is_empty());
    assert!(last_error(cx).unwrap_or_default().contains("Check"), "{:?}", last_error(cx));
    act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().state = TaskState::Idle);
    // Journal tronqué : une autre empreinte dans un objet imbriqué, la vraie valeur coupée.
    let other = key_digest("autre");
    let cut = format!("{{\"x\":{{\"idempotencyKeyDigest\":\"{other}\"}},\"idempotencyKeyDig");
    let truncated = json!([{"seq": 9, "tsMs": 9, "taskId": A, "kind": "turn.queued_by_user", "payload": {"truncated": cut}}]);
    mock(cx).set_override("harness_journal", reply(truncated));
    act(&s, cx, |s, cx| s.check_queued(A, &id, cx)).await;
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.queues[A].items.iter().find(|m| m.id == id).map(|m| m.state)), Some(QueueState::Uncertain));
    // L'admission est au journal : livré, sans second envoi ; B et C restent en pause.
    let admitted = json!([{"seq": 9, "tsMs": 9, "taskId": A, "kind": "turn.queued_by_user", "payload": {"idempotencyKeyDigest": key_digest(&id)}}]);
    mock(cx).set_override("harness_journal", reply(admitted));
    act(&s, cx, |s, cx| s.check_queued(A, &id, cx)).await;
    cx.run_until_parked();
    assert!(read(&s, cx, |s| s.queues[A].items.iter().all(|m| m.id != id)));
    assert_eq!(mock(cx).calls_to("harness_send").len(), 2);
    assert_eq!(paused(&s, cx), (bc(), None, true));
}

/// Le tour 2, de l'utilisateur, après le refus de quota du tour 1 : son message et une réponse au
/// fil ; `finished` : le journal porte son `turn.finished`.
fn user_turn(s: &Entity<AgentsStore>, cx: &mut TestAppContext, finished: bool) {
    let mut events = journal(week()).as_array().cloned().unwrap_or_default();
    if finished {
        events.push(json!({"seq": 22, "tsMs": 22, "taskId": A, "turn": 2, "kind": "turn.finished", "payload": {}}));
    }
    mock(cx).set_override("harness_journal", reply(Value::Array(events)));
    let served = json!([
        {"v": 1, "seq": 20, "tsMs": 20, "turn": 2, "role": "user", "content": [{"type": "text", "text": "Autre demande"}]},
        {"v": 1, "seq": 21, "tsMs": 21, "turn": 2, "role": "assistant", "content": [{"type": "text", "text": "Fait."}]},
    ]);
    act(s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        s.on_update(Update::Entries { task_id: A.into(), seq: 21, entries: serde_json::from_value(served).unwrap() }, cx);
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Idle, error: None }, cx);
    });
    cx.run_until_parked();
    assert!(read(s, cx, |s| !s.rt.sent.contains_key(A) && s.quota_offers.contains_key(A)));
}

/// Correction 5 : un tour de l'utilisateur réussi depuis le refus de quota, prouvé par le
/// `turn.finished` de ce même tour au journal. La proposition se confirme encore, sans rejouer le
/// message du tour refusé : une demande de poursuite.
#[gpui_kit::test]
async fn apres_un_tour_reussi_le_relais_de_quota_demande_la_suite(cx: &mut TestAppContext) {
    let (s, _) = two_waiting(cx).await;
    user_turn(&s, cx, true);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.blocked, None);
    assert_eq!(preview.prepared, Some(PreparedContext { text: CONTINUE.into(), attachments: 0, resend: false }));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[1..], [(CONTINUE.to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    assert_eq!(paused(&s, cx), (bc(), None, true));
}

/// Correction 5, contre-épreuve : le même tour, message et réponse au fil, sans `turn.finished` au
/// journal (fin non prouvée réussie). La demande refusée est reprise telle quelle.
#[gpui_kit::test]
async fn un_tour_sans_fin_reussie_prouvee_garde_la_demande_refusee(cx: &mut TestAppContext) {
    let (s, _) = two_waiting(cx).await;
    user_turn(&s, cx, false);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.prepared, Some(PreparedContext { text: "A".into(), attachments: 0, resend: true }));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

// ---------- Gardes de U51-B02 (revue RU51B-R01) ----------

/// Le tour de A tourne ; « B » et « C » sont écrits pendant lui ; `engine` (et `account`, `None` :
/// le moteur choisi seul, comme au menu du compositeur) est choisi.
fn manual_to(s: &Entity<AgentsStore>, cx: &mut TestAppContext, engine: &str, account: Option<&str>) {
    act(s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        s.echoes.clear();
        for text in ["B", "C"] {
            let message = ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
            assert!(s.queue_message(A, message, cx));
        }
    });
    cx.run_until_parked();
    act(s, cx, |s, cx| s.choose_engine(A, engine, account, ModelChoice::default(), cx));
    cx.run_until_parked();
}

fn refuse_sends(cx: &mut TestAppContext, refusal: &'static str) {
    mock(cx).set_override("harness_send", Some(Arc::new(move |_, _| Box::pin(async move { Err(refusal.to_string()) }))));
}

const SWITCH_REFUSED: &str = "le changement de moteur a échoué : résumé impossible";

/// Le relais manuel vers Codex est confirmé à la fin du tour, puis refusé par le harness (0.6.1 :
/// résumé impossible). Il reste en tête de file, sa raison dite, B et C derrière lui ; le fil reste
/// sur A. Rend son identifiant.
fn refused_relay(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    manual_to(s, cx, "codex", None);
    assert!(open_preview(s, cx).is_some());
    end_turn(s, cx);
    refuse_sends(cx, SWITCH_REFUSED);
    let preview = read(s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(s, cx, preview.fingerprint), RelayDecision::Queued);
    cx.run_until_parked();
    read(s, cx, |s| {
        let q = &s.queues[A];
        assert_eq!(q.items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), [CONTINUE, "B", "C"]);
        assert_eq!((q.items[0].state, q.items[0].reason.as_deref(), q.hold), (QueueState::Waiting, Some(SWITCH_REFUSED), Some(Hold::Failed)));
        assert_eq!(s.tasks[A].engine, "claude", "le fil reste sur A");
        q.items[0].id.clone()
    })
}

/// Point 4 : un compte Codex autre que le principal, connecté et sélectionnable, se confirme ; le
/// compte choisi est vérifié directement et le relais part là.
#[gpui_kit::test]
async fn point_4_un_compte_codex_choisi_se_confirme(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    work_account(&s, cx);
    manual_to(&s, cx, "codex", Some("travail"));
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!((preview.to.engine.as_str(), preview.to.account.as_deref()), ("codex", Some("travail")));
    assert_eq!(preview.blocked, None);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    cx.run_until_parked();
    assert_eq!(sent(cx), [(CONTINUE.to_string(), Some("codex".to_string()), Some("travail".to_string()))]);
    assert_eq!(paused(&s, cx), (bc(), None, true));
}

/// « Travail », second compte Codex connecté, avec du quota.
fn work_account(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, _| {
        let codex = s.meter_accounts.get_mut("codex").expect("comptes Codex");
        let mut work = codex[0].clone();
        (work.account.id, work.account.label, work.duplicate_of) = ("travail".into(), Some("Travail".into()), None);
        codex.push(work);
        usage(s, "chatgpt|a:travail", 20.0);
    });
}

/// Point 4, contre-épreuve : la sélection automatique du quota ne change pas. Claude épuisé sur ses
/// deux comptes et le compte principal de Codex plein, « Travail » n'est pas proposé seul.
#[gpui_kit::test]
async fn point_4_la_selection_automatique_du_quota_ne_change_pas(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    work_account(&s, cx);
    act(&s, cx, |s, _| {
        usage(s, "claude|a:perso", 100.0);
        usage(s, "chatgpt|a:", 100.0);
    });
    write(&s, cx, "A");
    turn_with_queue(&s, cx, &[], json!([asked(1)]));
    assert!(read(&s, cx, |s| !s.quota_offers.contains_key(A)), "aucun relais proposé vers un compte hors de la chaîne");
}

/// Point 6 : après le refus de quota, une réduction du contexte finit un tour sans message de
/// l'utilisateur. Elle clôt le suivi `rt.sent` sans rien prouver : le relais renvoie toujours la
/// demande refusée et sa pièce jointe.
#[gpui_kit::test]
async fn point_6_une_reduction_du_contexte_garde_la_demande_refusee(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    let file = crate::compose::drafts::DraftFile { name: "notes.txt".into(), size: 2, content: "data:text/plain;base64,b2s=".into() };
    let message = ComposedMessage { text: "A".into(), files: vec![file], mode: None, choice: TurnChoice::default() };
    assert!(act(&s, cx, |s, cx| s.queue_message(A, message, cx)));
    cx.run_until_parked();
    turn_with_queue(&s, cx, &["B", "C"], json!([asked(1)]));
    let compacted = json!([{"v": 1, "seq": 20, "tsMs": 20, "role": "system", "content": [
        {"type": "notice", "kind": "runtime.compacted", "text": "Contexte réduit"}]}]);
    act(&s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        s.on_update(Update::Entries { task_id: A.into(), seq: 20, entries: serde_json::from_value(compacted).unwrap() }, cx);
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Idle, error: None }, cx);
    });
    cx.run_until_parked();
    assert!(read(&s, cx, |s| !s.rt.sent.contains_key(A) && s.quota_offers.contains_key(A)));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.prepared, Some(PreparedContext { text: "A".into(), attachments: 1, resend: true }));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    assert_eq!(mock(cx).calls_to("harness_send")[1]["attachments"].as_array().map(Vec::len), Some(1));
}

/// Point 7 : le harness refuse le relais et le journal relu est tronqué. Le motif du refus reste
/// lisible, à part du diagnostic de la vérification.
#[gpui_kit::test]
async fn point_7_un_journal_tronque_n_efface_pas_le_motif_du_refus(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual_to(&s, cx, "codex", None);
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    refuse_sends(cx, SWITCH_REFUSED);
    let cut = json!([{"seq": 9, "tsMs": 9, "taskId": A, "kind": "turn.queued_by_user", "payload": {"truncated": "{\"consigne\":\"très long…"}}]);
    mock(cx).set_override("harness_journal", reply(cut));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    cx.run_until_parked();
    read(&s, cx, |s| {
        let m = s.queues[A].items.iter().find(|m| m.confirmed_to.is_some()).expect("le relais reste");
        assert_eq!(m.state, QueueState::Uncertain);
        assert_eq!(m.reason.as_deref(), Some(SWITCH_REFUSED), "le motif du refus");
        assert_eq!(m.check.as_deref(), Some("The log is too long or truncated. The result is uncertain."), "le diagnostic, à part");
    });
}

/// Les relais confirmés de la file (`confirmedTo`) : identifiant et état.
fn relays(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Vec<(String, QueueState)> {
    read(s, cx, |s| s.queues.get(A).map_or_else(Vec::new, |q| q.items.iter().filter(|m| m.confirmed_to.is_some()).map(|m| (m.id.clone(), m.state)).collect()))
}

/// L'entrée `Holds` de A, telle qu'écrite.
fn hold_entry(cx: &mut TestAppContext) -> Option<Value> {
    storage(cx).all(StoreName::Holds).unwrap().into_iter().find(|(k, _)| k == A).map(|(_, v)| v)
}

fn draft(cx: &mut TestAppContext) -> crate::compose::drafts::Draft {
    cx.update(|cx| crate::compose::drafts::DraftsStore::global(cx).read(cx).draft(A))
}

const MOVED: &str = "A relay is already in the queue. Send it from the queue, or use “Edit” to put its text and attachments back in your draft.";

// ---------- U51-B03 · un seul relais, pause visible de la session ----------

/// Correction 1 : un relais refusé reste seul dans la file. Aucun autre ne se confirme, ni par
/// l'aperçu ni par le relais lui-même (rien écrit, rien envoyé) ; l'aperçu dit quoi faire.
/// « Modifier » rend son texte au brouillon, sans perdre ce qui y était ; un nouveau relais se
/// confirme alors, un seul.
#[gpui_kit::test]
async fn un_seul_relais_le_relais_refuse_se_recupere_par_modifier(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    let id = refused_relay(&s, cx);
    mock(cx).set_override("harness_send", reply(json!(null)));
    let ids: Vec<String> = read(&s, cx, |s| s.queues[A].items.iter().filter(|m| m.id != id).map(|m| m.id.clone()).collect());
    for other in &ids {
        act(&s, cx, |s, cx| s.remove_queued(A, other, cx));
    }
    cx.run_until_parked();
    assert_eq!(relays(&s, cx), [(id.clone(), QueueState::Waiting)], "le relais refusé, seul");
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.blocked.as_deref(), Some(MOVED));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Refused);
    let to = read(&s, cx, |s| s.relay_targets(true).into_iter().find(|t| t.engine == "codex")).expect("Codex");
    let message = ComposedMessage { text: CONTINUE.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    assert!(act(&s, cx, |s, cx| s.relay_to(A, &to, message, None, None, false, cx)).is_err());
    cx.run_until_parked();
    assert_eq!(relays(&s, cx), [(id.clone(), QueueState::Waiting)]);
    assert_eq!(mock(cx).calls_to("harness_send").len(), 1);
    // « Modifier » : le texte du relais revient au brouillon, après ce qui y était.
    cx.update(|cx| crate::compose::drafts::DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(A, crate::compose::drafts::Draft::text("Brouillon"), cx)));
    assert!(act(&s, cx, |s, cx| s.edit_queued(A, &id, cx)));
    cx.run_until_parked();
    let text = draft(cx).text;
    assert!(text.contains("Brouillon") && text.contains(CONTINUE), "{text:?}");
    assert!(relays(&s, cx).is_empty());
    choose(&s, cx, "codex", "default");
    assert!(open_preview(&s, cx).is_none(), "file vide, session au repos : rien à mettre en pause");
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.blocked, None);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[1..], [continued_on_codex()]);
}

/// La file relue du stockage, comme au démarrage (même disque, mémoire vide).
fn reread(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, cx| {
        s.queues.clear();
        s.rt.queue_loaded = false;
        s.recover_queues(cx).detach();
    });
    cx.run_until_parked();
}

/// Relecture avec une pause : l'aperçu ouvert, la vue disparue (aucun « Annuler »), Inser relit sa
/// file. La pause est toujours là, rien ne part, « Reprendre » la lève. Une pause sur une file vide
/// relue reste jusqu'au repos de la session.
#[gpui_kit::test]
async fn relecture_avec_une_pause(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    assert!(open_preview(&s, cx).is_some());
    assert_eq!(hold_entry(cx), Some(json!({"relayPause": true})));
    reread(&s, cx);
    assert_eq!(paused(&s, cx), (bc(), None, true));
    end_turn(&s, cx);
    assert!(sent(cx).is_empty());
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx), [("B".to_string(), Some("codex".to_string()), None)]);
    // Une pause écrite avec un arrêt, sur une file vide, pendant un tour : relue telle quelle.
    storage(cx).put(StoreName::Holds, A, &json!({"relayPause": true, "hold": "stopped"})).unwrap();
    for m in storage(cx).all(StoreName::Queue).unwrap() {
        storage(cx).delete(StoreName::Queue, &m.0).unwrap();
    }
    act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().state = TaskState::Running);
    reread(&s, cx);
    assert!(read(&s, cx, |s| s.queues.get(A).is_some_and(|q| q.items.is_empty() && q.relay_pause.is_some() && q.hold == Some(Hold::Stopped))));
    end_turn(&s, cx);
    assert!(read(&s, cx, |s| !s.queues.contains_key(A)), "au repos, la pause d'une file vide tombe");
    assert_eq!(hold_entry(cx), None);
}

/// La lecture des suspensions de `1350968` (`store/queue.rs`, `load_queue`), recopiée : une entrée
/// `Holds` lisible donne sa suspension ; illisible, la session est incertaine, et une file qui a des
/// messages en attente est suspendue « échec », son premier message disant pourquoi.
fn hold_read_by_1350968(raw: Value, waiting: usize) -> (Option<Hold>, bool) {
    let mut unsure = false;
    let mut hold = None;
    match serde_json::from_value::<Hold>(raw) {
        Ok(h) => hold = Some(h),
        Err(_) => unsure = true,
    }
    let unsure_pause = unsure && waiting > 0;
    if unsure_pause {
        hold = Some(Hold::Failed);
    }
    (hold, unsure_pause)
}

/// Correction 4 : l'entrée `Holds` écrite ici, relue par le code de `1350968`. Une pause, seule ou
/// avec un arrêt, y est une suspension : rien ne part sans « Reprendre ». Les suspensions d'avant
/// gardent leur forme.
#[gpui_kit::test]
async fn une_pause_ecrite_ici_suspend_la_file_relue_par_1350968(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    assert!(open_preview(&s, cx).is_some());
    let paused_entry = hold_entry(cx).expect("écrite");
    assert_eq!(hold_read_by_1350968(paused_entry, 2), (Some(Hold::Failed), true));
    act(&s, cx, |s, cx| s.hold_queue(A, cx));
    let stopped = hold_entry(cx).expect("écrite");
    assert_eq!(stopped, json!({"relayPause": true, "hold": "stopped"}));
    assert_eq!(hold_read_by_1350968(stopped, 2), (Some(Hold::Failed), true));
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    act(&s, cx, |s, cx| s.hold_queue(A, cx));
    let plain = hold_entry(cx).expect("écrite");
    assert_eq!(plain, json!("stopped"));
    assert_eq!(hold_read_by_1350968(plain, 1), (Some(Hold::Stopped), false));
}

/// Corrections 1 et 4, relais incertain : peut-être reçu, il bloque toute autre confirmation. Une
/// offre de quota arrivée depuis n'est pas consommée par la tentative, et la raison est dite.
#[gpui_kit::test]
async fn un_relais_incertain_bloque_l_offre_sans_la_consommer(cx: &mut TestAppContext) {
    const UNSURE: &str = "A relay in the queue may already have been received. Check it or remove it first.";
    let s = session(cx, json!(null)).await;
    manual_to(&s, cx, "codex", None);
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    refuse_sends(cx, "connexion perdue");
    mock(cx).set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal indisponible".to_string()) }))));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(relays(&s, cx).iter().map(|r| r.1).collect::<Vec<_>>(), [QueueState::Uncertain]);
    mock(cx).set_override("harness_send", reply(json!(null)));
    choose(&s, cx, "claude", "cli");
    assert!(act(&s, cx, |s, cx| s.simulate_quota_refusal(A, "seven_day", cx)), "une offre de quota");
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.blocked.as_deref(), Some(UNSURE));
    assert!(!act(&s, cx, |s, cx| s.accept_quota_offer(A, cx)));
    assert_eq!(last_error(cx).as_deref(), Some(UNSURE));
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A)), "l'offre n'est pas consommée");
    assert_eq!(mock(cx).calls_to("harness_send").len(), 1);
}

// ---------- U51-B04 · liste fermée (revue RU51B-R03) ----------

/// Les modes que proposent les modèles de `engine` (le catalogue lu du harness simulé).
async fn engine_modes(s: &Entity<AgentsStore>, cx: &mut TestAppContext, engine: &str, modes: &[PermissionMode]) {
    act(s, cx, |s, cx| s.load_models(engine, false, None, cx)).await;
    cx.run_until_parked();
    act(s, cx, |s, _| {
        let models = s.models.get_mut(engine).expect("le catalogue du moteur");
        for m in models.iter_mut() {
            m.modes = modes.to_vec();
        }
    });
}

/// Point 1 : un message de la file déjà prioritaire (`urgent`, comme une Entrée retenue par une
/// relecture de l'historique échouée, `store/history.rs`) perd cette priorité ordinaire à
/// l'ouverture de l'aperçu. La fin du tour ne fait rien partir vers Codex avant la confirmation.
#[gpui_kit::test]
async fn b04_1_l_ouverture_retire_la_priorite_ordinaire(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    let b = read(&s, cx, |s| s.queues[A].items[0].id.clone());
    act(&s, cx, |s, _| s.queues.get_mut(A).unwrap().urgent = Some(b));
    assert!(open_preview(&s, cx).is_some());
    assert_eq!(read(&s, cx, |s| s.queues[A].urgent.clone()), None, "la priorité ordinaire est retirée");
    end_turn(&s, cx);
    assert!(sent(cx).is_empty(), "rien ne part avant la confirmation");
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx), [continued_on_codex()]);
    assert_eq!(paused(&s, cx), (bc(), None, true));
}

/// Point 2, `Move` : le harness ne change pas de moteur (ici, la destination est le compte même de
/// la session). La marque de l'aperçu et la suspension d'avant reviennent, sur disque aussi :
/// « Annuler » lève encore la pause.
#[gpui_kit::test]
async fn b04_2_un_changement_refuse_rend_la_marque_de_l_apercu(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    let mark = open_preview(&s, cx).expect("la pause de l'aperçu");
    let to = read(&s, cx, |s| s.relay_targets(true).into_iter().find(|t| t.engine == "claude" && t.account.as_deref() == Some("cli"))).expect("cli");
    let message = ComposedMessage { text: CONTINUE.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    assert_eq!(act(&s, cx, |s, cx| s.relay_to(A, &to, message, None, None, false, cx)), Err(RelayFailure::Move));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| (s.queues[A].relay_pause, s.queues[A].hold)), (Some(mark), None));
    assert_eq!(hold_entry(cx), Some(json!({"relayPause": true})));
    act(&s, cx, |s, cx| s.lift_preview_pause(A, mark, cx));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.queues[A].relay_pause), None, "« Annuler » lève la pause");
    end_turn(&s, cx);
    assert_eq!(sent(cx).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["B"], "la file reprend son cours");
}

/// Point 2, mode invalide (`Enqueue`) après quota : la confirmation est refusée au dépôt. La
/// suspension « échec » du tour refusé revient, sans pause ; l'offre reste.
#[gpui_kit::test]
async fn b04_2_un_mode_invalide_rend_la_suspension_d_avant(cx: &mut TestAppContext) {
    let (s, preview) = two_waiting(cx).await;
    assert_eq!(read(&s, cx, |s| (s.queues[A].hold, s.queues[A].relay_pause)), (Some(Hold::Failed), None));
    engine_modes(&s, cx, "claude", &[PermissionMode::Plan]).await;
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Refused);
    assert_eq!(read(&s, cx, |s| (s.queues[A].hold, s.queues[A].relay_pause)), (Some(Hold::Failed), None));
    assert_eq!(hold_entry(cx), Some(json!("failed")));
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A)), "l'offre reste");
    assert_eq!(sent(cx).len(), 1);
}

/// Point 3 : un tour qui échoue (autre que le quota) pendant la pause de l'aperçu s'enregistre :
/// la file est suspendue « échec ». La confirmation du changement manuel ne le convertit pas en
/// pause ; seul le relais part.
#[gpui_kit::test]
async fn b04_3_un_echec_pendant_la_pause_s_enregistre_et_reste(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    assert!(open_preview(&s, cx).is_some());
    act(&s, cx, |s, cx| s.on_update(Update::Status { task_id: A.into(), state: TaskState::Idle, error: Some("panne du moteur".into()) }, cx));
    cx.run_until_parked();
    assert_eq!(paused(&s, cx), (bc(), Some(Hold::Failed), true));
    assert_eq!(hold_entry(cx), Some(json!({"relayPause": true, "hold": "failed"})));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx), [continued_on_codex()]);
    assert_eq!(paused(&s, cx), (bc(), Some(Hold::Failed), true), "l'échec reste, distinct de la pause");
}

/// Point 3, après quota : la file est déjà suspendue « échec » par un autre tour (A, une panne
/// sans motif) quand D, envoyé directement, se heurte au quota. Le relais de D ne convertit pas
/// cet échec-là en pause : il reste, distinct d'elle.
#[gpui_kit::test]
async fn b04_3_seul_l_echec_du_quota_traite_devient_la_pause(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    write(&s, cx, "A");
    turn_with_queue(&s, cx, &["B", "C"], json!([asked(1)]));
    assert!(read(&s, cx, |s| s.queues[A].hold == Some(Hold::Failed) && !s.quota_offers.contains_key(A)), "une panne, pas un quota");
    write(&s, cx, "D");
    assert_eq!(sent(cx).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["A", "D"]);
    mock(cx).set_override("harness_journal", reply(journal(week())));
    turn(&s, cx, json!([asked(2)]), Some("limite"));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("l'offre pour D");
    assert_eq!(preview.blocked, None);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[2..], [("D".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    assert_eq!(paused(&s, cx), (bc(), Some(Hold::Failed), true), "l'échec de A reste");
}

/// Point 4 : une confirmation refusée à la validation (la session repart entre l'aperçu et le
/// clic) ne consomme pas l'offre.
#[gpui_kit::test]
async fn b04_4_une_validation_refusee_garde_l_offre(cx: &mut TestAppContext) {
    let (s, _) = two_waiting(cx).await;
    act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().state = TaskState::Running);
    assert!(!act(&s, cx, |s, cx| s.accept_quota_offer(A, cx)));
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A)), "l'offre reste");
    assert_eq!(sent(cx).len(), 1);
}

/// Point 5 : Codex a deux comptes de même libellé, le principal et le login du CLI. Le choix sans
/// compte se résout au principal ; celui-ci retiré, il se résout au CLI, même libellé affiché.
/// L'empreinte change : l'aperçu lu ne se confirme plus, rien ne part.
#[gpui_kit::test]
async fn b04_5_le_compte_effectif_entre_dans_l_empreinte(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    act(&s, cx, |s, _| {
        let codex = s.meter_accounts.get_mut("codex").expect("comptes Codex");
        let mut cli = codex[0].clone();
        (cli.account.id, cli.duplicate_of) = ("cli".into(), None);
        codex.push(cli);
        usage(s, "chatgpt|a:cli", 20.0);
    });
    manual(&s, cx);
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(read(&s, cx, |s| s.account_on("codex", None).map(|a| a.account.id.clone())).as_deref(), Some("default"));
    act(&s, cx, |s, _| s.meter_accounts.get_mut("codex").unwrap().retain(|a| a.account.id != "default"));
    let again = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(read(&s, cx, |s| s.account_on("codex", None).map(|a| a.account.id.clone())).as_deref(), Some("cli"));
    assert_eq!((again.to.label(), again.blocked.as_deref()), (preview.to.label(), None), "le même écran");
    assert_ne!(again.fingerprint, preview.fingerprint);
    assert!(matches!(confirm(&s, cx, preview.fingerprint), RelayDecision::Stale(_)));
    assert!(sent(cx).is_empty());
}

/// Point 6 : le mode confirmé part toujours avec le relais, même égal au mode retenu pour la
/// session (noté à l'admission, avant que le moteur ne l'applique).
#[gpui_kit::test]
async fn b04_6_le_mode_confirme_part_avec_le_relais(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.mode, Some(PermissionMode::Auto));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(mock(cx).calls_to("harness_send")[0]["permissionMode"], json!("auto"), "relais manuel");
    let (s, preview) = two_waiting(cx).await;
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    let sends = mock(cx).calls_to("harness_send");
    assert_eq!(sends[0].get("permissionMode"), None, "un message ordinaire, inchangé");
    assert_eq!(sends[1]["permissionMode"], json!("auto"), "relais de quota");
}

/// Point 7 : X est incertain (réponse perdue, journal injoignable), B attend derrière lui, la
/// session au repos. Retirer X relance la file : B part, au lieu de rester sans relance ni statut.
#[gpui_kit::test]
async fn b04_7_retirer_le_dernier_incertain_relance_la_file(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    refuse_sends(cx, "connexion perdue");
    mock(cx).set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal indisponible".to_string()) }))));
    write(&s, cx, "X");
    let x = read(&s, cx, |s| s.queues[A].items.iter().find(|m| m.state == QueueState::Uncertain).map(|m| m.id.clone())).expect("X incertain");
    mock(cx).set_override("harness_send", reply(json!(null)));
    act(&s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        s.echoes.clear();
        let message = ComposedMessage { text: "B".into(), files: vec![], mode: None, choice: TurnChoice::default() };
        assert!(s.queue_message(A, message, cx));
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Idle, error: None }, cx);
    });
    cx.run_until_parked();
    assert_eq!(mock(cx).calls_to("harness_send").len(), 1, "B attend derrière X");
    act(&s, cx, |s, cx| s.remove_queued(A, &x, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["X", "B"]);
}


// ---------- U51-B05 · liste fermée (revue RU51B-R04) ----------

/// Le journal du harness injoignable : un message incertain le reste, sans verdict.
fn journal_down(cx: &mut TestAppContext) {
    mock(cx).set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal indisponible".to_string()) }))));
}

/// Point 1 : la file est déjà en pause (un premier aperçu ouvert, quitté sans « Annuler »).
/// « Envoyer maintenant » sur B pendant le tour, revenu au compte de la session, est retenu par
/// l'arrêt encore en transit ; Codex choisi, l'aperçu rouvert retire cette priorité ordinaire
/// sans remplacer la marque ni la pause. L'arrêt confirmé et le tour fini, rien ne part avant la
/// confirmation, qui fait partir le relais seul.
#[gpui_kit::test]
async fn b05_1_file_deja_en_pause_l_ouverture_retire_la_priorite(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    let mark = open_preview(&s, cx).expect("la pause du premier aperçu");
    choose(&s, cx, "claude", "cli");
    let (open, stop) = gated(json!(true), "");
    mock(cx).set_override("harness_stop", Some(stop));
    let b = read(&s, cx, |s| s.queues[A].items[0].id.clone());
    act(&s, cx, |s, cx| s.send_queued_now(A, &b, cx));
    cx.run_until_parked();
    assert_eq!(mock(cx).calls_to("harness_stop").len(), 1, "le tour est arrêté pour B");
    assert_eq!(read(&s, cx, |s| s.queues[A].urgent.clone()), Some(b), "« Envoyer maintenant » retenu par l'arrêt en transit");
    act(&s, cx, |s, cx| s.choose_engine(A, "codex", None, ModelChoice::default(), cx));
    cx.run_until_parked();
    assert_eq!(open_preview(&s, cx), None, "déjà en pause : aucune nouvelle marque");
    assert_eq!(read(&s, cx, |s| (s.queues[A].relay_pause, s.queues[A].hold, s.queues[A].urgent.clone())), (Some(mark), None, None));
    assert_eq!(hold_entry(cx), Some(json!({"relayPause": true})));
    let _ = open.send(());
    cx.run_until_parked();
    end_turn(&s, cx);
    assert!(sent(cx).is_empty(), "rien ne part vers Codex avant la confirmation");
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx), [continued_on_codex()]);
    assert_eq!(paused(&s, cx), (bc(), None, true));
}

/// Revue RU51B-R05 : B et C en pause, « Envoyer maintenant » sur B arrête le tour. Cet arrêt voulu
/// n'est pas un échec : B part, C reste en pause, sans « échec ». Une vraie panne au même moment
/// reste un échec.
#[gpui_kit::test]
async fn b05_un_arret_voulu_pendant_la_pause_n_est_pas_un_echec(cx: &mut TestAppContext) {
    for (error, hold) in [("turn stopped before its end: stopped by the user", None), ("panne du moteur", Some(Hold::Failed))] {
        let s = session(cx, json!(null)).await;
        manual(&s, cx);
        open_preview(&s, cx).expect("pause");
        choose(&s, cx, "claude", "cli");
        mock(cx).set_override("harness_stop", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(true)) }))));
        let b = read(&s, cx, |s| s.queues[A].items[0].id.clone());
        act(&s, cx, |s, cx| s.send_queued_now(A, &b, cx));
        cx.run_until_parked();
        act(&s, cx, |s, cx| s.simulate_turn_end(A, Some(error), cx));
        cx.run_until_parked();
        assert_eq!(sent(cx).last().map(|m| m.0.clone()), Some("B".into()), "B part");
        assert_eq!(paused(&s, cx), (vec!["C".into()], hold, true), "{error}");
    }
}

/// Point 2 : l'offre de quota suit tous les messages partis depuis le refus. X reste incertain
/// (réponse perdue, journal injoignable) ; Y est refusé, X encore sans verdict : l'offre attend.
/// X déclaré absent au journal, tous les verdicts sont connus et ce sont des refus : l'offre revient,
/// confirmable, et le relais de A part vers « personal ».
#[gpui_kit::test]
async fn b05_2_l_offre_revient_au_dernier_refus(cx: &mut TestAppContext) {
    let (s, _) = two_waiting(cx).await;
    refuse_sends(cx, "connexion perdue");
    journal_down(cx);
    write(&s, cx, "X");
    let x = read(&s, cx, |s| s.queues[A].items.iter().find(|m| m.text == "X").map(|m| (m.id.clone(), m.state))).expect("X en file");
    assert_eq!(x.1, QueueState::Uncertain);
    refuse_sends(cx, "la tâche travaille déjà");
    write(&s, cx, "Y");
    assert_eq!(read(&s, cx, |s| s.queues[A].items.iter().find(|m| m.text == "Y").map(|m| m.state)), Some(QueueState::Waiting), "Y refusé");
    assert_eq!(sent(cx).len(), 3);
    let waiting = read(&s, cx, |s| s.relay_preview(A)).expect("l'offre reste");
    assert!(waiting.blocked.is_some(), "X attend encore son verdict");
    mock(cx).set_override("harness_send", reply(json!(null)));
    mock(cx).set_override("harness_journal", reply(journal(week())));
    act(&s, cx, |s, cx| s.check_queued(A, &x.0, cx)).await;
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.queues[A].items.iter().find(|m| m.id == x.0).map(|m| m.state)), Some(QueueState::Absent));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("l'offre revient");
    assert_eq!(preview.blocked, None, "tous les verdicts connus : jamais bloquée");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[3..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

/// Point 2 : X reste incertain ; Y part et il est admis. L'offre tombe à cette première
/// admission, sans attendre le verdict de X.
#[gpui_kit::test]
async fn b05_2_l_offre_tombe_a_la_premiere_admission(cx: &mut TestAppContext) {
    let (s, _) = two_waiting(cx).await;
    refuse_sends(cx, "connexion perdue");
    journal_down(cx);
    write(&s, cx, "X");
    assert!(read(&s, cx, |s| s.queues[A].items.iter().any(|m| m.text == "X" && m.state == QueueState::Uncertain)));
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A)), "X sans verdict : l'offre attend");
    mock(cx).set_override("harness_send", reply(json!(null)));
    write(&s, cx, "Y");
    assert_eq!(sent(cx)[2].0, "Y");
    assert!(read(&s, cx, |s| !s.quota_offers.contains_key(A)), "Y admis : l'offre tombe");
}

/// Point 3 : l'aperçu ouvert, le relais confirmé part ; son tour commence puis échoue avant la
/// réponse d'admission (message encore en vol). L'échec s'enregistre quand même : la file est
/// suspendue « échec », en plus de la pause, sur disque aussi ; il reste après l'admission.
#[gpui_kit::test]
async fn b05_3_un_echec_avant_l_admission_s_enregistre(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    manual(&s, cx);
    assert!(open_preview(&s, cx).is_some());
    end_turn(&s, cx);
    let (open, late) = gated(json!(null), CONTINUE);
    mock(cx).set_override("harness_send", Some(late));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert!(relays(&s, cx).iter().any(|r| r.1 == QueueState::Flying), "le relais attend sa réponse");
    act(&s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Idle, error: Some("panne du moteur".into()) }, cx);
    });
    cx.run_until_parked();
    assert_eq!(paused(&s, cx), (bc(), Some(Hold::Failed), true), "l'échec se constate pendant le vol");
    assert_eq!(hold_entry(cx), Some(json!({"relayPause": true, "hold": "failed"})));
    let _ = open.send(());
    cx.run_until_parked();
    assert!(relays(&s, cx).is_empty(), "le relais est admis");
    assert_eq!(sent(cx), [continued_on_codex()]);
    assert_eq!(paused(&s, cx), (bc(), Some(Hold::Failed), true), "l'échec reste après l'admission");
}

/// Point 2 : X reste incertain ; Y est refusé (l'offre attend encore X) ; Z part et il est admis.
/// L'offre tombe à cette admission, X toujours sans verdict.
#[gpui_kit::test]
async fn b05_2_l_offre_tombe_a_la_premiere_admission_meme_avec_un_refus(cx: &mut TestAppContext) {
    let (s, _) = two_waiting(cx).await;
    refuse_sends(cx, "connexion perdue");
    journal_down(cx);
    write(&s, cx, "X");
    refuse_sends(cx, "la tâche travaille déjà");
    write(&s, cx, "Y");
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A)), "Y refusé, X sans verdict : l'offre attend");
    mock(cx).set_override("harness_send", reply(json!(null)));
    write(&s, cx, "Z");
    assert_eq!(sent(cx).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["A", "X", "Y", "Z"]);
    assert!(read(&s, cx, |s| s.queues[A].items.iter().any(|m| m.text == "X" && m.state == QueueState::Uncertain)));
    assert!(read(&s, cx, |s| !s.quota_offers.contains_key(A)), "Z admis : l'offre tombe");
}
