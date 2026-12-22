//! Un changement de compte, même chez un seul fournisseur, attend un accord.

use std::sync::Arc;

use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};

use super::common::{A, act, fresh, last_error, read, view};
use crate::compose::queue::{Hold, QueueState};
use crate::compose::storage::StoreName;
use crate::model_choice::ModelChoice;
use crate::harness::mock::{MockHarness, Override};
use crate::harness::{AccountView, Entry, PermissionMode, TaskState, Update, UsageWindow, current_harness_client};
use crate::store::{AgentsStore, ComposedMessage, HarnessLink, TurnChoice};
use crate::usage::UsageSlot;

mod us51;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(|cx| current_harness_client(cx).and_then(|c| c.mock().cloned()).expect("harness simulé"))
}

fn reply(value: Value) -> Option<Override> {
    Some(Arc::new(move |_, _| {
        let value = value.clone();
        Box::pin(async move { Ok(value) })
    }))
}

/// Le journal d'un tour de A refusé par `refusal`.
fn journal(refusal: Value) -> Value {
    json!([
        {"seq": 5, "tsMs": 5, "taskId": A, "turn": 1, "kind": "turn.failed", "payload": {"error": "limite", "refusal": refusal}},
        {"seq": 2, "tsMs": 2, "taskId": A, "turn": 1, "kind": "turn.started", "payload": {}},
    ])
}

/// Rend `value`, la première réponse dont les paramètres contiennent `only` retenue jusqu'à
/// l'ouverture de la porte rendue (les autres passent tout de suite).
fn gated(value: Value, only: &'static str) -> (futures::channel::oneshot::Sender<()>, Override) {
    let (open, gate) = futures::channel::oneshot::channel::<()>();
    let gate = Arc::new(parking_lot::Mutex::new(Some(gate)));
    let late: Override = Arc::new(move |params, _| {
        let gate = if params.to_string().contains(only) { gate.lock().take() } else { None };
        let value = value.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(value)
        })
    });
    (open, late)
}

fn usage(s: &mut AgentsStore, key: &str, week: f64) {
    let main = s.usage.values().find_map(|u| u.view.clone()).expect("un compte lu");
    let windows = vec![UsageWindow { id: "w".into(), limit: "seven_day".into(), minutes: Some(10080), used: Some(week), resets_at_ms: Some(crate::now_ms() + 86_400_000) }];
    let view = AccountView { connected: true, error: None, windows, ..main };
    s.usage.insert(key.into(), UsageSlot { view: Some(view), ..Default::default() });
}

/// Le login du CLI (`cli`, sur lequel la session tourne), « personal » et Codex, tous connectés ;
/// `harness_send` accepte tout, et le journal dit un tour refusé par `refusal`.
async fn session(cx: &mut TestAppContext, refusal: Value) -> Entity<AgentsStore> {
    let s = fresh(cx);
    let connect = act(&s, cx, |s, cx| s.connect(cx));
    connect.await;
    cx.run_until_parked();
    assert!(read(&s, cx, |s| s.link == HarnessLink::Ready));
    act(&s, cx, |s, cx| s.load_meters(true, cx)).await;
    cx.run_until_parked();
    let m = mock(cx);
    m.set_override("harness_send", reply(json!(null)));
    m.set_override("harness_journal", reply(journal(refusal)));
    act(&s, cx, |s, _| {
        // Comme Kernel 0.6.1 et 0.6.8 : l'admission par clé est annoncée.
        s.session_protocols.idempotency_protocol = Some(1);
        let accounts = s.meter_accounts.get_mut("claude").expect("comptes");
        let mut cli = accounts[0].clone();
        (cli.account.id, cli.account.label, cli.duplicate_of) = ("cli".into(), None, None);
        let mut own = cli.clone();
        (own.account.id, own.account.label) = ("perso".into(), Some("personal".into()));
        *accounts = vec![cli, own];
        for key in ["claude|a:cli", "claude|a:perso", "chatgpt|a:"] {
            usage(s, key, 20.0);
        }
        let mut task = view(A);
        task.account = Some("cli".into());
        s.tasks.insert(A.into(), task);
        s.logs.insert(A.into(), crate::store::TaskLog { loaded: true, ..Default::default() });
        s.meta.entry(A.into()).or_default().mode = Some(PermissionMode::Auto);
    });
    s
}

fn write(s: &Entity<AgentsStore>, cx: &mut TestAppContext, text: &str) {
    let message = ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    assert!(act(s, cx, |s, cx| s.queue_message(A, message, cx)));
    cx.run_until_parked();
}

/// Le tour commence, puis finit sur `error`.
fn turn(s: &Entity<AgentsStore>, cx: &mut TestAppContext, entries: Value, error: Option<&str>) {
    let entries: Vec<Entry> = serde_json::from_value(entries).unwrap();
    act(s, cx, |s, cx| {
        let status = |state, error: Option<&str>| Update::Status { task_id: A.into(), state, error: error.map(str::to_string) };
        s.on_update(status(TaskState::Running, None), cx);
        s.echoes.clear();
        s.on_update(Update::Entries { task_id: A.into(), seq: 3, entries }, cx);
        s.on_update(status(TaskState::Idle, error), cx);
    });
    cx.run_until_parked();
}

fn sent(cx: &mut TestAppContext) -> Vec<(String, Option<String>, Option<String>)> {
    let field = |p: &Value, name: &str| p.get(name).and_then(Value::as_str).map(str::to_string);
    mock(cx).calls_to("harness_send").iter().map(|p| (field(p, "consigne").unwrap_or_default(), field(p, "engine"), field(p, "account"))).collect()
}

fn asked(seq: i64) -> Value {
    json!({"v": 1, "seq": seq, "tsMs": seq, "turn": 1, "role": "user", "content": [{"type": "text", "text": "Fais-le"}]})
}

fn week() -> Value {
    json!({"kind": "quota", "limit": "seven_day", "resetsAtMs": crate::now_ms() + 3 * 86_400_000})
}

#[gpui_kit::test]
async fn un_quota_epuise_ne_change_de_compte_claude_qu_apres_accord(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "Fais-le");
    assert_eq!(sent(cx), [("Fais-le".to_string(), None, None)]);
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    assert_eq!(sent(cx).len(), 1);
    let question = read(&s, cx, |s| s.quota_offers[A].confirmation());
    assert!(question.contains("personal") && question.contains("attachments (0)") && !question.contains("Fais-le"));
    act(&s, cx, |s, cx| {
        s.accept_quota_offer(A, cx);
        s.accept_quota_offer(A, cx);
    });
    cx.run_until_parked();
    let relayed = ("Fais-le".to_string(), Some("claude".to_string()), Some("perso".to_string()));
    assert_eq!(sent(cx)[1..], [relayed]);
    assert!(read(&s, cx, |s| s.quota_offers.is_empty()));
    // La suggestion évite le compte épuisé, puis le reprend une fois rouvert.
    // (Le harness simulé, relu en fin de tour, ne connaît pas « perso » : ses compteurs sont remis.)
    act(&s, cx, |s, _| ["claude|a:cli", "claude|a:perso"].map(|key| usage(s, key, 20.0)));
    let start = |s: &AgentsStore| s.account_with_quota("claude", Some("cli".into()), None);
    assert_eq!(read(&s, cx, start).as_deref(), Some("perso"));
    act(&s, cx, |s, _| s.rt.used_up.clear());
    assert_eq!(read(&s, cx, start).as_deref(), Some("cli"));
}

#[gpui_kit::test]
async fn un_tour_qui_a_agi_n_est_pas_rejoue(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "Fais-le");
    let tool = json!({"v": 1, "seq": 2, "tsMs": 2, "turn": 1, "role": "assistant", "content": [
        {"type": "tool_use", "id": "t", "name": "run_code", "input": {"code": "x"}, "executor": "harness"}]});
    turn(&s, cx, json!([asked(1), tool]), Some("limite"));
    assert_eq!(sent(cx).len(), 1, "rien ne repart tout seul");
    let offer = read(&s, cx, |s| s.quota_offers.get(A).cloned()).expect("un bouton");
    assert!(offer.cause.starts_with("Weekly quota used up on CLI sign-in. It resets "), "{}", offer.cause);
    assert_eq!(offer.to.label, "Claude Code · personal");
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    let relayed = ("Continue where you left off.".to_string(), Some("claude".to_string()), Some("perso".to_string()));
    assert_eq!(sent(cx)[1..], [relayed]);
}

#[gpui_kit::test]
async fn les_deux_comptes_epuises_codex_attend_un_clic(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    act(&s, cx, |s, _| usage(s, "claude|a:perso", 100.0));
    write(&s, cx, "Fais-le");
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    assert_eq!(sent(cx).len(), 1);
    let target = read(&s, cx, |s| s.quota_offers[A].to.clone());
    assert_eq!(target.engine, "codex");
    assert_eq!(target.account.as_deref(), Some("default"));
    assert_eq!(target.label, "Codex · Personal");
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx)[1..], [("Fais-le".to_string(), Some("codex".to_string()), Some("default".to_string()))]);
    assert!(read(&s, cx, |s| s.quota_offers.is_empty()));
}

#[gpui_kit::test]
async fn le_compte_codex_n_est_pas_remplace_en_attendant_l_accord(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    act(&s, cx, |s, _| usage(s, "claude|a:perso", 100.0));
    write(&s, cx, "Fais-le");
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    assert_eq!(read(&s, cx, |s| s.quota_offers[A].to.account.clone()).as_deref(), Some("default"));
    act(&s, cx, |s, cx| {
        s.meter_accounts.get_mut("codex").unwrap().retain(|a| a.account.id != "default");
        s.accept_quota_offer(A, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    assert!(read(&s, cx, |s| s.pending_engine(A).is_none()));
}

#[gpui_kit::test]
async fn un_message_refuse_car_occupe_ne_devient_pas_le_message_du_relais(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    let busy: Override = Arc::new(|_, _| Box::pin(async { Err("Un tour est déjà en cours".to_string()) }));
    mock(cx).set_override("harness_send", Some(busy));
    write(&s, cx, "À envoyer une fois");
    assert!(read(&s, cx, |s| s.queues[A].items[0].id == s.rt.sent[A].id));
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    assert!(read(&s, cx, |s| s.quota_offers.is_empty() && !s.rt.quota_seen.contains_key(A)));
    assert!(read(&s, cx, |s| s.queues[A].items.len() == 1));
    assert_eq!(sent(cx).len(), 1);
}

#[gpui_kit::test]
async fn un_compteur_plein_ne_change_pas_le_destinataire(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    act(&s, cx, |s, _| usage(s, "claude|a:cli", 100.0));
    write(&s, cx, "Fais-le");
    assert_eq!(sent(cx), [("Fais-le".to_string(), None, None)]);
}

#[gpui_kit::test]
async fn annuler_ou_perdre_le_compte_propose_ne_transmet_rien(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "Dossier confidentiel");
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    let offer = read(&s, cx, |s| s.quota_offers[A].clone());
    act(&s, cx, |s, cx| {
        s.dismiss_quota_offer(A, cx);
        s.accept_quota_offer(A, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    act(&s, cx, |s, cx| {
        s.quota_offers.insert(A.into(), offer);
        s.meter_accounts.clear();
        s.accept_quota_offer(A, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    assert!(read(&s, cx, |s| s.pending_engine(A).is_none()));
}

#[gpui_kit::test]
async fn une_autre_panne_ne_change_pas_de_compte(cx: &mut TestAppContext) {
    for refusal in [json!({"kind": "rate_limited"}), json!({"kind": "overloaded"}), json!({"kind": "spend_cap"}), Value::Null] {
        let s = session(cx, refusal).await;
        write(&s, cx, "Fais-le");
        turn(&s, cx, json!([asked(1)]), Some("panne"));
        assert_eq!(sent(cx).len(), 1);
        assert!(read(&s, cx, |s| s.quota_offers.is_empty() && s.rt.used_up.is_empty()));
    }
}

/// Le tour commence, `text` est écrit pendant lui (en file), puis le tour finit sur `error`.
fn turn_with_queued(s: &Entity<AgentsStore>, cx: &mut TestAppContext, text: &str, error: Option<&str>) {
    let entries: Vec<Entry> = serde_json::from_value(json!([asked(1)])).unwrap();
    act(s, cx, |s, cx| {
        let status = |state, error: Option<&str>| Update::Status { task_id: A.into(), state, error: error.map(str::to_string) };
        s.on_update(status(TaskState::Running, None), cx);
        s.echoes.clear();
        let message = ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
        assert!(s.queue_message(A, message, cx));
        s.on_update(Update::Entries { task_id: A.into(), seq: 3, entries }, cx);
        s.on_update(status(TaskState::Idle, error), cx);
    });
    cx.run_until_parked();
}

/// Quota épuisé pour A, B déjà en file : A repart seul, devant, sur l'autre compte ; B, écrit pour
/// le compte d'origine, attend « Reprendre ». Avant : A passait derrière B, et B partait sur l'autre
/// compte sans que personne l'ait choisi.
#[gpui_kit::test]
async fn le_relais_de_a_ne_fait_pas_partir_b_sur_l_autre_compte(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    turn_with_queued(&s, cx, "B", Some("limite"));
    assert_eq!(sent(cx).len(), 1);
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    let relayed = ("A".to_string(), Some("claude".to_string()), Some("perso".to_string()));
    assert_eq!(sent(cx)[1..], [relayed]);
    read(&s, cx, |s| {
        let q = &s.queues[A];
        assert_eq!((q.hold, q.relay_pause.is_some()), (None, true), "US51 : la pause du relais");
        assert_eq!(q.items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B"]);
    });
    // Le même refus relu (deuxième fin de tour, reconnexion) ne relance rien.
    act(&s, cx, |s, cx| s.check_quota(A, "limite", cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 2);
    // B part sur demande (le harness simulé n'écrit pas le transcript : l'écho de A est retiré ici).
    act(&s, cx, |s, cx| {
        s.echoes.clear();
        s.resume_queue(A, cx)
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 3);
    assert_eq!(sent(cx)[2].0, "B");
}

/// Un message parti après le tour refusé n'est pas celui du refus : rien n'est renvoyé seul.
#[gpui_kit::test]
async fn un_envoi_parti_depuis_n_est_pas_rejoue(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    act(&s, cx, |s, cx| {
        let status = |state, error: Option<&str>| Update::Status { task_id: A.into(), state, error: error.map(str::to_string) };
        s.on_update(status(TaskState::Running, None), cx);
        s.echoes.clear();
        s.on_update(Update::Entries { task_id: A.into(), seq: 3, entries: serde_json::from_value(json!([asked(1)])).unwrap() }, cx);
        s.on_update(status(TaskState::Idle, Some("limite")), cx);
        // « Envoyer » tout de suite, avant la lecture du journal : C part sur le compte d'origine.
        let message = ComposedMessage { text: "C".into(), files: vec![], mode: None, choice: TurnChoice::default() };
        assert!(s.queue_message(A, message, cx));
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["A", "C"]);
    assert!(read(&s, cx, |s| !s.quota_offers.contains_key(A)));
    assert!(read(&s, cx, |s| !s.rt.quota_seen.contains_key(A) && s.rt.used_up.is_empty()));
}

/// Compteur plein : un message qui attendait en file part sur le compte de la session.
#[gpui_kit::test]
async fn un_message_en_file_garde_son_compte(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    act(&s, cx, |s, _| usage(s, "claude|a:cli", 100.0));
    turn_with_queued(&s, cx, "B", None);
    assert_eq!(sent(cx), [("A".to_string(), None, None), ("B".to_string(), None, None)]);
}

/// `seven_day_opus` n'arrête qu'Opus : Sonnet continue sur le même compte.
#[gpui_kit::test]
async fn une_limite_d_un_modele_n_arrete_que_lui(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    act(&s, cx, |s, _| {
        let w = &mut s.usage.get_mut("claude|a:cli").unwrap().view.as_mut().unwrap().windows[0];
        (w.limit, w.used) = ("seven_day_opus".into(), Some(100.0));
    });
    let account = |s: &AgentsStore, model: &str| s.account_with_quota("claude", Some("cli".into()), Some(model));
    assert_eq!(read(&s, cx, |s| account(s, "sonnet")).as_deref(), Some("cli"));
    assert_eq!(read(&s, cx, |s| account(s, "claude-opus-5-5")).as_deref(), Some("perso"));
}

/// Revue : sous Bash, l'écho de A attend encore la relecture du transcript quand le relais est
/// confirmé. Avant : le relais passait derrière B dans la file suspendue ; l'écho retiré, rien ne
/// partait, et « Reprendre » envoyait B d'abord, sur le compte choisi pour A.
#[gpui_kit::test]
async fn le_relais_confirme_pendant_l_echo_passe_devant_la_file(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    let echo = read(&s, cx, |s| s.echoes.get(A).cloned()).expect("l'écho de A");
    turn_with_queued(&s, cx, "B", Some("limite"));
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A)));
    act(&s, cx, |s, cx| {
        s.echoes.insert(A.into(), echo);
        s.accept_quota_offer(A, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1, "rien ne part avant que l'écho de A soit relu");
    read(&s, cx, |s| {
        let q = &s.queues[A];
        assert_eq!(q.items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(q.urgent.as_deref(), Some(q.items[0].id.as_str()));
        assert_eq!((q.hold, q.relay_pause.is_some()), (None, true), "US51 : la pause du relais");
    });
    // La relecture du transcript retire l'écho : le relais part seul, sur le compte confirmé.
    act(&s, cx, |s, cx| {
        s.echoes.clear();
        s.pump(A, false, cx).detach();
    });
    cx.run_until_parked();
    let relayed = ("A".to_string(), Some("claude".to_string()), Some("perso".to_string()));
    assert_eq!(sent(cx)[1..], [relayed]);
    read(&s, cx, |s| {
        let q = &s.queues[A];
        assert_eq!(q.items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B"]);
        assert_eq!((q.hold, q.relay_pause.is_some()), (None, true), "US51 : la pause du relais");
    });
    act(&s, cx, |s, cx| {
        s.echoes.clear();
        s.resume_queue(A, cx)
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["A", "A", "B"]);
}

/// Revue : le tour admis peut finir, et son journal être relu, avant la réponse à
/// `harness_send`. Avant : le message encore « en vol » faisait écarter le refus de quota, et
/// la réponse arrivée ensuite ne faisait que relancer la file : la proposition était perdue.
#[gpui_kit::test]
async fn un_refus_relu_avant_la_reponse_a_l_envoi_est_tranche_a_l_admission(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    let (open, gate) = futures::channel::oneshot::channel::<()>();
    let gate = Arc::new(parking_lot::Mutex::new(Some(gate)));
    let late: Override = Arc::new(move |_, _| {
        let gate = gate.lock().take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(Value::Null)
        })
    });
    mock(cx).set_override("harness_send", Some(late));
    write(&s, cx, "Fais-le");
    assert!(read(&s, cx, |s| s.queues[A].items[0].state == crate::compose::queue::QueueState::Flying));
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    assert!(read(&s, cx, |s| s.quota_offers.is_empty() && !s.rt.quota_seen.contains_key(A)), "rien n'est tranché sans réponse");
    let _ = open.send(());
    cx.run_until_parked();
    let offer = read(&s, cx, |s| s.quota_offers.get(A).cloned()).expect("la proposition, une fois l'envoi admis");
    assert!(offer.confirmation().starts_with("Resend the last message"), "{}", offer.confirmation());
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx)[1..], [("Fais-le".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

/// Revue : un message refusé car occupé, puis retiré de la file par l'utilisateur, n'a jamais été
/// admis. Avant : absent de la file, il passait pour le message du tour refusé et le relais
/// proposait de le renvoyer.
#[gpui_kit::test]
async fn un_message_refuse_puis_retire_n_est_pas_propose_au_relais(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    let busy: Override = Arc::new(|_, _| Box::pin(async { Err("Un tour est déjà en cours".to_string()) }));
    mock(cx).set_override("harness_send", Some(busy));
    write(&s, cx, "Jamais admis");
    let id = read(&s, cx, |s| s.queues[A].items[0].id.clone());
    act(&s, cx, |s, cx| s.remove_queued(A, &id, cx));
    assert!(read(&s, cx, |s| !s.queues.contains_key(A)));
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    assert!(read(&s, cx, |s| s.quota_offers.is_empty() && !s.rt.quota_seen.contains_key(A)));
    assert_eq!(sent(cx).len(), 1);
}

/// A écrit, son tour refusé faute de quota, puis le relais confirmé pendant que l'écho de A
/// attend encore son transcript : le relais attend en file, prioritaire.
fn relay_behind_echo(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    write(s, cx, "A");
    let echo = read(s, cx, |s| s.echoes.get(A).cloned()).expect("l'écho de A");
    turn(s, cx, json!([asked(1)]), Some("limite"));
    assert!(read(s, cx, |s| s.quota_offers.contains_key(A)));
    act(s, cx, |s, cx| {
        s.echoes.insert(A.into(), echo);
        s.accept_quota_offer(A, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1, "rien ne part avant que l'écho de A soit relu");
    read(s, cx, |s| assert_eq!(s.queues[A].urgent.as_deref(), Some(s.queues[A].items[0].id.as_str())));
}

/// L'écho relu, la file avance.
fn echo_read(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, cx| {
        s.echoes.clear();
        s.pump(A, false, cx).detach();
    });
    cx.run_until_parked();
}

fn choose(s: &Entity<AgentsStore>, cx: &mut TestAppContext, engine: &str, account: &str) {
    act(s, cx, |s, cx| s.choose_engine(A, engine, Some(account), ModelChoice::default(), cx));
    cx.run_until_parked();
}

fn paused_for_destination(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    read(s, cx, |s| {
        let q = &s.queues[A];
        assert_eq!(q.items.len(), 1);
        assert_eq!(q.items[0].state, QueueState::Waiting);
        assert_eq!(q.hold, Some(Hold::Failed));
        assert_eq!(q.urgent, None);
        let reason = q.items[0].reason.clone().unwrap_or_default();
        assert!(reason.contains("confirmed for Claude Code · personal"), "{reason}");
    });
}

#[gpui_kit::test]
async fn le_quota_qui_s_epuise_pendant_la_confirmation_interdit_le_relais(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    act(&s, cx, |s, cx| {
        assert_eq!(s.quota_offers[A].to.account.as_deref(), Some("perso"));
        usage(s, "claude|a:perso", 100.);
        s.accept_quota_offer(A, cx);
        assert!(s.pending_engine(A).is_none());
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
}

#[gpui_kit::test]
async fn la_deconnexion_ou_le_quota_entre_l_accord_et_l_envoi_suspend_le_relais(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    relay_behind_echo(&s, cx);
    act(&s, cx, |s, _| {
        s.usage.get_mut("claude|a:perso").unwrap().view.as_mut().unwrap().connected = false;
    });
    echo_read(&s, cx);
    assert_eq!(sent(cx).len(), 1);
    paused_for_destination(&s, cx);
    act(&s, cx, |s, cx| {
        usage(s, "claude|a:perso", 100.);
        s.resume_queue(A, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    paused_for_destination(&s, cx);
    act(&s, cx, |s, cx| {
        usage(s, "claude|a:perso", 20.);
        s.resume_queue(A, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

#[gpui_kit::test]
async fn le_libelle_traduit_n_est_pas_l_identite_du_destinataire(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    relay_behind_echo(&s, cx);
    act(&s, cx, |s, _| {
        let to = s.queues.get_mut(A).unwrap().items[0].confirmed_to.as_mut().unwrap();
        to.label = "Claude Code · personnel".into();
    });
    echo_read(&s, cx);
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    assert!(read(&s, cx, |s| !s.queues.contains_key(A)));
}

#[gpui_kit::test]
async fn une_lecture_de_compte_sans_reponse_ne_rend_pas_l_envoi_incertain(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    relay_behind_echo(&s, cx);
    let reason = inser_core::harness::account_refusal();
    assert!(!crate::thread::mission::lost_answer(reason));
    mock(cx).set_override("harness_send", Some(Arc::new(move |_, _| Box::pin(async move { Err(reason.into()) }))));
    echo_read(&s, cx);
    read(&s, cx, |s| {
        let q = &s.queues[A];
        assert_eq!(q.items.len(), 1);
        assert_eq!(q.items[0].state, QueueState::Waiting);
        assert_eq!(q.hold, Some(Hold::Failed));
        assert_eq!(q.urgent, None);
        assert_eq!(q.items[0].reason.as_deref(), Some(reason));
    });
}

/// Revue : le compositeur change de compte entre la confirmation du relais et son départ
/// (écho de A encore en attente). Avant : le relais partait vers ce nouveau choix, que
/// l'utilisateur n'avait pas confirmé. Il attend désormais, suspendu, la destination confirmée.
#[gpui_kit::test]
async fn le_relais_retenu_ne_part_que_vers_la_destination_confirmee(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    relay_behind_echo(&s, cx);
    choose(&s, cx, "codex", "default");
    echo_read(&s, cx);
    assert_eq!(sent(cx).len(), 1, "rien ne part vers Codex");
    paused_for_destination(&s, cx);
    // « Reprendre » ne passe pas outre l'accord.
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    paused_for_destination(&s, cx);
    // La destination confirmée choisie de nouveau : le relais part là, une fois.
    choose(&s, cx, "claude", "perso");
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    assert!(read(&s, cx, |s| !s.queues.contains_key(A)));
}

/// Revue : la destination confirmée survit à une relecture de la file (redémarrage) ; le choix
/// du compositeur, lui, est perdu. Le relais relu ne part pas vers le compte d'origine.
#[gpui_kit::test]
async fn le_relais_relu_apres_redemarrage_ne_part_pas_ailleurs(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    relay_behind_echo(&s, cx);
    let stored = cx.update(crate::compose::storage::local_store).all(StoreName::Queue).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].1["confirmedTo"]["engine"], "claude");
    assert_eq!(stored[0].1["confirmedTo"]["account"], "perso");
    // La mémoire repart de zéro, le stockage reste : la reprise de connexion relit la file.
    act(&s, cx, |s, cx| {
        s.queues.clear();
        s.rt.queue_loaded = false;
        s.engine_choice.clear();
        s.echoes.clear();
        s.recover_queues(cx).detach();
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1, "rien ne part vers le compte d'origine");
    // Sans priorité, le tour refusé suspend d'abord la file ; « Reprendre » ne passe pas outre l'accord.
    assert_eq!(read(&s, cx, |s| s.queues[A].hold), Some(Hold::Failed));
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1, "rien ne part vers le compte d'origine");
    paused_for_destination(&s, cx);
    choose(&s, cx, "claude", "perso");
    act(&s, cx, |s, cx| s.resume_queue(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

/// Revue : le relais confirmé attend l'écho de A, puis la session est archivée ou sa file
/// suspendue. Avant : la priorité restait, et le relais partait de la session archivée dès
/// l'écho relu. La suspension prévaut : il attend « Reprendre ».
#[gpui_kit::test]
async fn une_suspension_ulterieure_retire_la_priorite_du_relais(cx: &mut TestAppContext) {
    for archive in [true, false] {
        let s = session(cx, week()).await;
        relay_behind_echo(&s, cx);
        act(&s, cx, |s, cx| {
            if archive {
                assert!(s.archive_session(A, cx));
            } else {
                s.hold_queue(A, cx);
            }
        });
        read(&s, cx, |s| {
            assert_eq!(s.queues[A].urgent, None, "archive : {archive}");
            assert_eq!(s.queues[A].hold, Some(Hold::Stopped), "archive : {archive}");
        });
        echo_read(&s, cx);
        assert_eq!(sent(cx).len(), 1, "archive : {archive}");
        if !archive {
            // Reprise explicite : le relais part vers la destination confirmée.
            act(&s, cx, |s, cx| s.resume_queue(A, cx));
            cx.run_until_parked();
            assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
        }
    }
}

/// Revue : un changement de moteur annonce `starting` puis `idle` avant d'admettre le message.
/// Avant : cet `idle` effaçait le suivi de l'envoi ; le vrai tour, refusé faute de quota avant la
/// réponse à l'envoi, ne retrouvait plus son message et la proposition était perdue.
#[gpui_kit::test]
async fn le_demarrage_du_nouveau_moteur_garde_le_suivi_de_l_envoi(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    let (open, late) = gated(Value::Null, "");
    mock(cx).set_override("harness_send", Some(late));
    choose(&s, cx, "claude", "perso");
    write(&s, cx, "Fais-le");
    assert!(read(&s, cx, |s| s.echoes[A].switching));
    act(&s, cx, |s, cx| {
        for state in [TaskState::Starting, TaskState::Idle] {
            s.on_update(Update::Status { task_id: A.into(), state, error: None }, cx);
        }
    });
    cx.run_until_parked();
    assert!(read(&s, cx, |s| s.rt.sent.contains_key(A) && s.rt.admissions.contains_key(A)), "l'envoi reste suivi");
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    assert!(read(&s, cx, |s| s.quota_offers.is_empty()), "rien n'est tranché sans réponse");
    // Le harness a mis la session sur le compte choisi (sa notice), puis répond à l'envoi.
    act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().account = Some("perso".into()));
    let _ = open.send(());
    cx.run_until_parked();
    let offer = read(&s, cx, |s| s.quota_offers.get(A).cloned()).expect("la proposition, une fois l'envoi admis");
    assert_ne!(offer.to.account.as_deref(), Some("perso"), "le compte épuisé est celui qui a servi");
    assert!(read(&s, cx, |s| s.rt.used_up.contains_key("claude|a:perso") && !s.rt.used_up.contains_key("claude|a:cli")));
    assert!(offer.confirmation().starts_with("Resend the last message"), "{}", offer.confirmation());
    // Sans changement de moteur en cours, une fin de tour sans erreur clôt toujours le suivi.
    act(&s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Starting, error: None }, cx);
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Idle, error: None }, cx);
    });
    assert!(read(&s, cx, |s| !s.rt.sent.contains_key(A) && !s.rt.admissions.contains_key(A)));
}

/// Revue : sous Bash, un tour sur le compte nouvellement choisi finit avant la réponse à son
/// envoi. Avant : journal relu d'abord, le choix encore en attente écartait le refus ; réponse
/// d'abord, le compte relevé à la fin du tour (l'ancien) l'écartait. Dans les deux ordres, le
/// refus est désormais examiné à l'admission, sur le compte qui a vraiment servi.
#[gpui_kit::test]
async fn un_refus_pendant_un_changement_de_compte_en_vol_attend_son_admission(cx: &mut TestAppContext) {
    for journal_first in [true, false] {
        let s = session(cx, week()).await;
        choose(&s, cx, "claude", "perso");
        let (open_send, late_send) = gated(Value::Null, "");
        let (open_journal, late_journal) = gated(journal(week()), "turn.failed");
        let mut open_journal = Some(open_journal);
        let mut open_journal = move || {
            if let Some(open) = open_journal.take() {
                let _ = open.send(());
            }
        };
        mock(cx).set_override("harness_send", Some(late_send));
        mock(cx).set_override("harness_journal", Some(late_journal));
        write(&s, cx, "Fais-le");
        assert_eq!(sent(cx), [("Fais-le".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
        turn(&s, cx, json!([asked(1)]), Some("limite"));
        assert!(read(&s, cx, |s| s.quota_offers.is_empty() && s.rt.deferred_quota.contains_key(A)), "journal d'abord : {journal_first}");
        if journal_first {
            open_journal();
            cx.run_until_parked();
            assert!(read(&s, cx, |s| s.quota_offers.is_empty()));
        }
        // La réponse à l'envoi met la session sur le compte choisi (comme `send_turn` sous Bash).
        act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().account = Some("perso".into()));
        let _ = open_send.send(());
        cx.run_until_parked();
        if !journal_first {
            open_journal();
            cx.run_until_parked();
        }
        let offer = read(&s, cx, |s| s.quota_offers.get(A).cloned());
        let offer = offer.unwrap_or_else(|| panic!("proposition perdue, journal d'abord : {journal_first}"));
        assert_ne!(offer.to.account.as_deref(), Some("perso"), "le compte épuisé est celui qui a servi");
        assert!(read(&s, cx, |s| s.rt.used_up.contains_key("claude|a:perso") && !s.rt.used_up.contains_key("claude|a:cli")));
    }
}

fn storage(cx: &mut TestAppContext) -> crate::compose::storage::LocalStore {
    cx.update(crate::compose::storage::local_store)
}

fn table_hold(cx: &mut TestAppContext) -> Option<Value> {
    storage(cx).all(StoreName::Holds).unwrap().into_iter().find(|(k, _)| k == A).map(|(_, v)| v)
}

/// La file gardée devient illisible pendant le tour de A, B déjà écrite en attente ; le tour finit
/// en échec de quota. Illisible, la file n'a pu être suspendue (ni en mémoire ni sur disque).
fn failed_with_unread_queue(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    write(s, cx, "A");
    act(s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        s.echoes.clear();
        let message = ComposedMessage { text: "B".into(), files: vec![], mode: None, choice: TurnChoice::default() };
        assert!(s.queue_message(A, message, cx));
        // Reconnexion avec le stockage illisible : la file en mémoire est vide.
        s.queues.remove(A);
        s.rt.queue_loaded = false;
    });
    storage(cx).set_failing_reads(Some("dossier illisible"));
    let entries: Vec<Entry> = serde_json::from_value(json!([asked(1)])).unwrap();
    act(s, cx, |s, cx| {
        s.on_update(Update::Entries { task_id: A.into(), seq: 3, entries }, cx);
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Failed, error: Some("limite".into()) }, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    assert!(read(s, cx, |s| s.quota_offers.contains_key(A) && !s.queues.contains_key(A)));
    storage(cx).set_failing_reads(None);
    assert_eq!(table_hold(cx), None, "B n'est pas suspendue sur disque");
    assert_eq!(storage(cx).all(StoreName::Queue).unwrap().len(), 1, "B est écrite");
    storage(cx).set_failing_reads(Some("dossier illisible"));
    // En échec, la session est rouverte par une reprise, acceptée ici sur le compte demandé.
    let mut reopened = view(A);
    (reopened.state, reopened.account) = (TaskState::Starting, Some("perso".into()));
    mock(cx).set_override("harness_resume", reply(serde_json::to_value(reopened).unwrap()));
}

/// Les reprises demandées (session en échec) : consigne, moteur, compte.
fn resumed(cx: &mut TestAppContext) -> Vec<(String, Option<String>, Option<String>)> {
    let field = |p: &Value, name: &str| p.get(name).and_then(Value::as_str).map(str::to_string);
    mock(cx).calls_to("harness_resume").iter().map(|p| (field(p, "consigne").unwrap_or_default(), field(p, "engine"), field(p, "account"))).collect()
}

/// Revue : la file gardée était illisible quand la session a fini en échec de quota, B en
/// attente sur disque. Avant : vide en mémoire, la file n'était pas suspendue ; B, relue seulement
/// à l'envoi du relais, partait ensuite sur le nouveau compte sans « Reprendre ». Maintenant :
/// illisible, rien ne part et l'offre reste ; relue, B est suspendue avant le relais.
#[gpui_kit::test]
async fn une_file_relue_au_relais_reste_suspendue(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    failed_with_unread_queue(&s, cx);
    // Toujours illisible : rien ne part, le bouton reste.
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    assert!(resumed(cx).is_empty());
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A) && s.pending_engine(A).is_none()));
    let e = last_error(cx).unwrap_or_default();
    assert!(e.contains("cannot be read") && e.contains("Nothing was sent"), "{e}");
    // Relisible : le relais part seul, B attend « Reprendre », y compris après la reprise des files.
    storage(cx).set_failing_reads(None);
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    let relayed = ("A".to_string(), Some("claude".to_string()), Some("perso".to_string()));
    assert_eq!(resumed(cx), [relayed]);
    assert_eq!(sent(cx).len(), 1);
    read(&s, cx, |s| {
        assert!(s.quota_offers.is_empty());
        assert_eq!((s.queues[A].hold, s.queues[A].relay_pause.is_some()), (None, true), "US51 : la pause du relais");
        assert_eq!(s.queues[A].items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B"]);
    });
    assert_eq!(table_hold(cx), Some(json!({"relayPause": true})));
    act(&s, cx, |s, _| s.echoes.clear());
    act(&s, cx, |s, cx| s.advance_queue(A, cx).detach());
    cx.run_until_parked();
    assert_eq!((sent(cx).len(), resumed(cx).len()), (1, 1), "B ne part pas sans « Reprendre »");
}

/// La file redevient lisible mais le stockage refuse encore d'écrire : la relecture ne peut être
/// réconciliée, rien ne part et l'offre reste ; une fois l'écriture rétablie, le relais part.
#[gpui_kit::test]
async fn une_file_relue_impossible_a_reecrire_garde_l_offre(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    failed_with_unread_queue(&s, cx);
    storage(cx).set_failing_reads(None);
    storage(cx).set_failing(Some("disque plein"));
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    assert!(resumed(cx).is_empty());
    let e = last_error(cx).unwrap_or_default();
    assert!(e.contains("disque plein"), "{e}");
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A) && s.pending_engine(A).is_none()));
    assert!(read(&s, cx, |s| s.queues[A].hold == Some(Hold::Failed)), "B ne part pas seule");
    storage(cx).set_failing(None);
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    let relayed = ("A".to_string(), Some("claude".to_string()), Some("perso".to_string()));
    assert_eq!(resumed(cx), [relayed]);
    assert_eq!(sent(cx).len(), 1);
    // US51 (B04) : la suspension vient de l'écriture refusée, pas du tour de quota : elle reste.
    assert_eq!(table_hold(cx), Some(json!({"relayPause": true, "hold": "failed"})));
    assert_eq!(read(&s, cx, |s| s.queues[A].items.iter().map(|m| m.text.clone()).collect::<Vec<_>>()), ["B"]);
}

/// Revue : la suspension de la file ne peut être écrite au moment du relais. Avant : l'offre était
/// retirée sans rien envoyer, et le même refus, déjà vu, n'en produisait pas d'autre. Maintenant
/// l'offre reste, et une nouvelle tentative après le retour du stockage relaie une seule fois.
#[gpui_kit::test]
async fn une_suspension_impossible_a_ecrire_garde_l_offre(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    turn_with_queued(&s, cx, "B", Some("limite"));
    // B attend sans suspension, comme une file relue tard (voir les tests précédents).
    act(&s, cx, |s, _| s.queues.get_mut(A).unwrap().hold = None);
    storage(cx).delete(StoreName::Holds, A).unwrap();
    storage(cx).set_failing(Some("disque plein"));
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
    let e = last_error(cx).unwrap_or_default();
    assert!(e.contains("disque plein") && e.contains("Not continued on Claude Code · personal"), "{e}");
    read(&s, cx, |s| {
        assert!(s.quota_offers.contains_key(A), "le bouton reste");
        assert!(s.pending_engine(A).is_none());
        assert_eq!(s.queues[A].hold, Some(Hold::Failed), "B ne part pas seule");
    });
    storage(cx).set_failing(None);
    act(&s, cx, |s, cx| {
        s.accept_quota_offer(A, cx);
        s.accept_quota_offer(A, cx);
    });
    cx.run_until_parked();
    let relayed = ("A".to_string(), Some("claude".to_string()), Some("perso".to_string()));
    assert_eq!(sent(cx)[1..], [relayed]);
    assert!(read(&s, cx, |s| s.quota_offers.is_empty()));
    // US51 (B04) : la suspension vient de l'écriture refusée, pas du tour de quota : elle reste.
    assert_eq!(table_hold(cx), Some(json!({"relayPause": true, "hold": "failed"})));
    assert_eq!(read(&s, cx, |s| s.queues[A].items.iter().map(|m| m.text.clone()).collect::<Vec<_>>()), ["B"]);

    // Le droit est perdu après le refus disque, avant de rendre la pause.
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    turn_with_queued(&s, cx, "B", Some("limite"));
    storage(cx).set_failing(Some("disque plein"));
    act(&s, cx, |s, cx| {
        s.service_link = Some(inser_core::harness::service::Connection {
            writer: true, generation: 1, cursor: 0, interrupted: false, uncertain: 0,
        });
        s.rt.revoke_after_pause_failure = true;
        assert!(!s.accept_quota_offer(A, cx));
        assert!(s.read_only_service().is_some() && s.quota_offers.contains_key(A));
        assert_eq!(s.queues[A].relay_pause, Some(crate::compose::queue::KEPT_PAUSE));
    });
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1);
}

// ---------- US04 · Aperçu de relais (T016) ----------

use crate::store::{MessageFate, Omission, RelayDecision, RelayKind, RelayPreview, RelayRefusal, SUMMARY_MAX_BYTES};

/// Le tour de « A » commence ; `queued` sont écrits pendant lui (en file), puis le tour finit
/// refusé faute de quota : la file est suspendue.
fn turn_with_queue(s: &Entity<AgentsStore>, cx: &mut TestAppContext, queued: &[&str], entries: Value) {
    let entries: Vec<Entry> = serde_json::from_value(entries).unwrap();
    act(s, cx, |s, cx| {
        let status = |state, error: Option<&str>| Update::Status { task_id: A.into(), state, error: error.map(str::to_string) };
        s.on_update(status(TaskState::Running, None), cx);
        s.echoes.clear();
        for text in queued {
            let message = ComposedMessage { text: (*text).into(), files: vec![], mode: None, choice: TurnChoice::default() };
            assert!(s.queue_message(A, message, cx));
        }
        s.on_update(Update::Entries { task_id: A.into(), seq: 3, entries }, cx);
        s.on_update(status(TaskState::Idle, Some("limite")), cx);
    });
    cx.run_until_parked();
}

/// AC-04.1 : « A » parti, « B » et « C » en file, quota de CLI sign-in épuisé.
async fn two_waiting(cx: &mut TestAppContext) -> (Entity<AgentsStore>, RelayPreview) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    turn_with_queue(&s, cx, &["B", "C"], json!([asked(1)]));
    assert_eq!(sent(cx).len(), 1);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("un aperçu du relais");
    (s, preview)
}

fn texts(preview: &RelayPreview) -> Vec<(&str, MessageFate)> {
    preview.queue.iter().map(|m| (m.excerpt.as_str(), m.fate)).collect()
}

fn confirm(s: &Entity<AgentsStore>, cx: &mut TestAppContext, fingerprint: u64) -> RelayDecision {
    let decision = act(s, cx, |s, cx| s.confirm_relay_preview(A, fingerprint, cx));
    cx.run_until_parked();
    decision
}

#[gpui_kit::test]
async fn ac_04_1_apercu_puis_annulation_ne_transmet_rien_a_b(cx: &mut TestAppContext) {
    let (s, preview) = two_waiting(cx).await;
    // FR-004 : source, destination, compte masqué, dossier, mode, contexte préparé, omissions.
    assert_eq!(preview.kind, RelayKind::Quota);
    assert_eq!((preview.from.engine.as_str(), preview.from.account.as_deref()), ("claude", Some("cli")));
    assert_eq!(preview.from.account_label.as_deref(), Some("CLI sign-in"));
    assert_eq!((preview.to.engine.as_str(), preview.to.account.as_deref()), ("claude", Some("perso")));
    assert_eq!(preview.to.account_label.as_deref(), Some("personal"));
    assert_eq!(preview.folder, "C:/Projets/inser");
    assert_eq!(preview.mode, Some(PermissionMode::Auto));
    let limit = preview.limit.clone().unwrap_or_default();
    assert!(limit.starts_with("Weekly quota used up on CLI sign-in."), "{limit}");
    let prepared = preview.prepared.clone().expect("le contenu préparé par Inser");
    assert_eq!((prepared.text.as_str(), prepared.attachments, prepared.resend), ("A", 0, true));
    // Les messages concernés, dans l'ordre, et leur sort : ils restent en pause.
    assert_eq!(texts(&preview), [("B", MessageFate::Paused), ("C", MessageFate::Paused)]);
    assert!(preview.omissions.contains(&Omission::QueuedNotSent(2)), "{:?}", preview.omissions);
    assert!(preview.omissions.contains(&Omission::EngineMemoryUnknown));
    assert_eq!(preview.blocked, None);
    // Lire l'aperçu ne change rien ; l'annuler (fermer) non plus.
    assert_eq!(read(&s, cx, |s| s.relay_preview(A)), Some(preview.clone()));
    cx.run_until_parked();
    assert_eq!(sent(cx).len(), 1, "rien n'est transmis à B");
    read(&s, cx, |s| {
        assert_eq!(s.tasks[A].account.as_deref(), Some("cli"), "A reste courant");
        assert!(s.pending_engine(A).is_none());
        assert!(s.quota_offers.contains_key(A), "la proposition reste");
        assert_eq!(s.queues[A].hold, Some(Hold::Failed));
        assert_eq!(s.queues[A].items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B", "C"]);
    });
    // Refuser la proposition : l'aperçu ne se confirme plus, rien ne part.
    act(&s, cx, |s, cx| s.dismiss_quota_offer(A, cx));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Stale(None));
    assert_eq!(sent(cx).len(), 1);
    assert!(read(&s, cx, |s| s.pending_engine(A).is_none() && s.tasks[A].account.as_deref() == Some("cli")));
}

/// `harness_start` accepté sur le compte demandé (le harness simulé ne connaît pas « perso »).
fn started() -> Override {
    Arc::new(|params, _| {
        let view = json!({"taskId": params["taskId"], "repo": params["repo"], "engine": params["engine"], "account": params["account"], "state": "starting"});
        Box::pin(async move { Ok(view) })
    })
}

/// Un long historique : `n` échanges d'environ 600 octets, un outil dans le dernier tour.
fn long_history(n: i64) -> Value {
    let mut entries = Vec::new();
    for i in 0..n {
        let text = format!("échange {i} {}", "x".repeat(600));
        entries.push(json!({"v": 1, "seq": 10 + 2 * i, "tsMs": 1, "turn": i + 1, "role": "user", "content": [{"type": "text", "text": text}]}));
        let answer = format!("réponse {i} {}", "y".repeat(600));
        entries.push(json!({"v": 1, "seq": 11 + 2 * i, "tsMs": 1, "turn": i + 1, "role": "assistant", "content": [{"type": "text", "text": answer}]}));
    }
    entries.push(json!({"v": 1, "seq": 10 + 2 * n, "tsMs": 1, "turn": n, "role": "assistant", "content": [
        {"type": "tool_use", "id": "t", "name": "run_code", "input": {"code": "x"}, "executor": "harness"}]}));
    Value::Array(entries)
}

#[gpui_kit::test]
async fn ac_04_2_resume_trop_long_omissions_signalees_et_nouveau_fil_borne(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    turn_with_queue(&s, cx, &["B"], long_history(30));
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    // Le tour a lancé un outil : seul « Continue » part, la mémoire du moteur reste inconnue.
    assert!(preview.omissions.contains(&Omission::NotReplayed), "{:?}", preview.omissions);
    assert!(preview.omissions.contains(&Omission::EngineMemoryUnknown));
    assert!(!preview.prepared.as_ref().unwrap().resend);
    // Le résumé préparé par Inser est borné ; les plus anciens échanges sont signalés omis.
    let summary = &preview.summary;
    assert_eq!(summary.max_bytes, SUMMARY_MAX_BYTES);
    assert!(summary.text.len() <= SUMMARY_MAX_BYTES, "{}", summary.text.len());
    assert!(summary.text.contains("réponse 29") && !summary.text.contains("échange 0 "), "le plus récent d'abord gardé");
    assert!(
        summary.omissions.iter().any(|o| matches!(o, Omission::SummaryTruncated { dropped } if *dropped > 0)),
        "{:?}",
        summary.omissions
    );
    assert!(summary.omissions.contains(&Omission::ToolStepsLeftOut(1)));
    assert!(summary.omissions.contains(&Omission::FilesNotCarried));
    // Le nouveau fil ne reçoit que le texte relu, borné.
    let fp = preview.fingerprint;
    let too_long = "z".repeat(SUMMARY_MAX_BYTES + 1);
    let refused = act(&s, cx, |s, cx| s.start_relay_thread(A, fp, &too_long, cx).err());
    assert_eq!(refused, Some(RelayRefusal::TooLong { bytes: SUMMARY_MAX_BYTES + 1, max: SUMMARY_MAX_BYTES }));
    assert_eq!(act(&s, cx, |s, cx| s.start_relay_thread(A, fp, "  \n", cx).err()), Some(RelayRefusal::Empty));
    assert!(mock(cx).calls_to("harness_start").is_empty());
    mock(cx).set_override("harness_start", Some(started()));
    let start = act(&s, cx, |s, cx| {
        let first = s.start_relay_thread(A, fp, "Résumé relu.", cx).ok();
        // Un second clic pendant le départ ne crée pas de second fil.
        let second = s.start_relay_thread(A, fp, "Résumé relu.", cx).err();
        assert!(matches!(second, Some(RelayRefusal::InFlight | RelayRefusal::Stale(_))), "{second:?}");
        first
    });
    cx.run_until_parked();
    let id = start.expect("départ normal").await;
    let id = id.unwrap_or_else(|| panic!("nouveau fil : {:?}", last_error(cx)));
    cx.run_until_parked();
    let starts = mock(cx).calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    let fields = (starts[0]["consigne"].as_str(), starts[0]["engine"].as_str(), starts[0]["account"].as_str());
    assert_eq!(fields, (Some("Résumé relu."), Some("claude"), Some("perso")));
    assert_ne!(id, A);
    // La session d'origine reste sur A, sa file intacte ; rien n'est parti dedans.
    assert_eq!(sent(cx).len(), 1);
    read(&s, cx, |s| {
        assert_eq!(s.tasks[A].account.as_deref(), Some("cli"));
        assert!(s.pending_engine(A).is_none() && !s.quota_offers.contains_key(A) && s.relay_threads.is_empty());
        assert_eq!(s.queues[A].items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B"]);
        assert_eq!(s.queues[A].hold, Some(Hold::Failed));
    });
    // Rejouer l'ancien aperçu : rien ne repart.
    let replay = act(&s, cx, |s, cx| s.start_relay_thread(A, fp, "Résumé relu.", cx).err());
    assert!(matches!(replay, Some(RelayRefusal::Stale(_))), "{replay:?}");
    cx.run_until_parked();
    assert_eq!(mock(cx).calls_to("harness_start").len(), 1);
}

#[gpui_kit::test]
async fn ac_04_3_compte_change_ou_message_ajoute_invalident_l_apercu(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write(&s, cx, "A");
    let echo = read(&s, cx, |s| s.echoes.get(A).cloned()).expect("l'écho de A");
    turn_with_queue(&s, cx, &["B", "C"], json!([asked(1)]));
    let first = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    // La seconde fenêtre change le compte cible : l'ancien écran ne se confirme plus.
    choose(&s, cx, "codex", "default");
    let RelayDecision::Stale(Some(changed)) = confirm(&s, cx, first.fingerprint) else { panic!("aperçu invalidé") };
    assert!(changed.blocked.is_some(), "un autre destinataire est choisi");
    assert_eq!(confirm(&s, cx, changed.fingerprint), RelayDecision::Refused);
    assert_eq!(sent(cx).len(), 1);
    // Revenir au compte de la session ne ressuscite pas l'ancien aperçu.
    choose(&s, cx, "claude", "cli");
    let back = read(&s, cx, |s| s.relay_preview(A)).unwrap();
    assert_eq!(back.blocked, None);
    assert_ne!(back.fingerprint, first.fingerprint);
    assert!(matches!(confirm(&s, cx, first.fingerprint), RelayDecision::Stale(Some(_))));
    // Un message rejoint la file pendant l'aperçu (l'écho de A attend encore son transcript) :
    // invalidé, et la relecture le montre.
    act(&s, cx, |s, _| s.echoes.insert(A.into(), echo));
    write(&s, cx, "D");
    let RelayDecision::Stale(Some(fresh)) = confirm(&s, cx, back.fingerprint) else { panic!("aperçu invalidé") };
    assert_eq!(texts(&fresh), [("B", MessageFate::Paused), ("C", MessageFate::Paused), ("D", MessageFate::Paused)]);
    assert!(fresh.omissions.contains(&Omission::QueuedNotSent(3)));
    assert_eq!(sent(cx).len(), 1);
    // Nouvelle confirmation : seul le relais part, vers la destination relue, une fois l'écho relu.
    assert_eq!(confirm(&s, cx, fresh.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx).len(), 1);
    echo_read(&s, cx);
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    // Pas de second effet sur le même écran.
    assert!(matches!(confirm(&s, cx, fresh.fingerprint), RelayDecision::Stale(_)));
    assert_eq!(sent(cx).len(), 2);
    // B n'est affiché qu'à la preuve du changement (notice `task.engine_changed`).
    assert_eq!(read(&s, cx, |s| s.tasks[A].account.clone()).as_deref(), Some("cli"));
    let notice = json!([{"v": 1, "seq": 40, "tsMs": 40, "role": "system", "content": [
        {"type": "notice", "kind": "task.engine_changed", "text": "claude:cli>claude:perso"}]}]);
    act(&s, cx, |s, cx| s.on_update(Update::Entries { task_id: A.into(), seq: 40, entries: serde_json::from_value(notice).unwrap() }, cx));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.tasks[A].account.clone()).as_deref(), Some("perso"));
    read(&s, cx, |s| assert_eq!(s.queues[A].items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B", "C", "D"]));
}

/// « Envoyer » pendant l'aperçu, session au repos : le message part sur A (règle actuelle), la
/// proposition disparaît ; l'ancien écran ne transmet rien à B.
#[gpui_kit::test]
async fn un_envoi_direct_pendant_l_apercu_retire_le_relais(cx: &mut TestAppContext) {
    let (s, preview) = two_waiting(cx).await;
    write(&s, cx, "D");
    assert_eq!(sent(cx), [("A".to_string(), None, None), ("D".to_string(), None, None)]);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Stale(None));
    assert_eq!(sent(cx).len(), 2);
    read(&s, cx, |s| {
        assert!(s.pending_engine(A).is_none() && s.tasks[A].account.as_deref() == Some("cli"));
        assert_eq!(s.queues[A].items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B", "C"]);
    });
}

/// SC-004 : changement de compte, changement de moteur, refus après quota.
#[gpui_kit::test]
async fn sc_004_le_destinataire_observe_est_celui_confirme_ou_rien_ne_part(cx: &mut TestAppContext) {
    let observed = |cx: &mut TestAppContext| sent(cx).get(1).map(|m| (m.1.clone(), m.2.clone()));
    // Compte.
    let (s, preview) = two_waiting(cx).await;
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(observed(cx), Some((Some(preview.to.engine.clone()), preview.to.account.clone())));
    // Moteur : l'autre compte Claude est épuisé, Codex est proposé.
    let s = session(cx, week()).await;
    act(&s, cx, |s, _| usage(s, "claude|a:perso", 100.0));
    write(&s, cx, "A");
    turn_with_queue(&s, cx, &["B"], json!([asked(1)]));
    let preview = read(&s, cx, |s| s.relay_preview(A)).unwrap();
    assert_eq!((preview.to.engine.as_str(), preview.to.account.as_deref()), ("codex", Some("default")));
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Queued);
    assert_eq!(observed(cx), Some((Some("codex".to_string()), Some("default".to_string()))));
    // Refus : la destination s'épuise pendant l'aperçu, rien ne part.
    let (s, preview) = two_waiting(cx).await;
    act(&s, cx, |s, _| usage(s, "claude|a:perso", 100.0));
    let RelayDecision::Stale(Some(now)) = confirm(&s, cx, preview.fingerprint) else { panic!("invalidé") };
    assert!(now.blocked.is_some());
    assert_eq!(confirm(&s, cx, now.fingerprint), RelayDecision::Refused);
    assert_eq!(observed(cx), None);
    assert!(read(&s, cx, |s| s.pending_engine(A).is_none() && s.tasks[A].account.as_deref() == Some("cli")));
}

/// Interruption : une reconnexion (génération) invalide l'aperçu ; un départ de nouveau fil refusé
/// par le harness laisse la session d'origine intacte, sans relance sur l'ancien écran.
#[gpui_kit::test]
async fn reconnexion_et_refus_du_depart_ne_perdent_rien(cx: &mut TestAppContext) {
    let (s, preview) = two_waiting(cx).await;
    act(&s, cx, |s, _| s.rt.generation += 1);
    assert!(matches!(confirm(&s, cx, preview.fingerprint), RelayDecision::Stale(_)));
    assert_eq!(sent(cx).len(), 1);
    let (s, preview) = two_waiting(cx).await;
    let refuse: Override = Arc::new(|_, _| Box::pin(async { Err("compte refusé".to_string()) }));
    mock(cx).set_override("harness_start", Some(refuse));
    let start = act(&s, cx, |s, cx| s.start_relay_thread(A, preview.fingerprint, "Résumé.", cx).ok()).expect("départ demandé");
    cx.run_until_parked();
    assert_eq!(start.await, None);
    cx.run_until_parked();
    read(&s, cx, |s| {
        assert!(s.relay_threads.is_empty(), "le départ n'est plus en cours");
        assert_eq!(s.tasks.len(), 1, "aucun fil fantôme");
        assert_eq!(s.queues[A].items.len(), 2, "la file reste");
        assert_eq!(s.tasks[A].account.as_deref(), Some("cli"));
    });
    assert_eq!(sent(cx).len(), 1);
    // La proposition revient ; l'ancien écran ne relance rien, il faut relire.
    assert!(read(&s, cx, |s| s.quota_offers.contains_key(A)));
    let replay = act(&s, cx, |s, cx| s.start_relay_thread(A, preview.fingerprint, "Résumé.", cx).err());
    let Some(RelayRefusal::Stale(Some(again))) = replay else { panic!("{replay:?}") };
    assert_eq!(mock(cx).calls_to("harness_start").len(), 1);
    // Relu, le relais reste possible vers la même destination, une fois.
    assert_eq!(confirm(&s, cx, again.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

/// Fixture du coordinateur : le refus simulé suit le chemin réel (même aperçu que le refus lu au
/// journal), n'envoie rien, et refuse une session occupée, un choix en attente ou un second appel.
#[gpui_kit::test]
async fn le_refus_de_quota_simule_suit_le_chemin_reel_sans_rien_envoyer(cx: &mut TestAppContext) {
    let (_, real) = two_waiting(cx).await;
    let s = session(cx, json!(null)).await;
    write(&s, cx, "A");
    turn_with_queue(&s, cx, &["B", "C"], json!([asked(1)]));
    assert!(read(&s, cx, |s| s.quota_offers.is_empty()), "pas de refus au journal");
    // Occupée, ou un autre destinataire déjà choisi : rien.
    act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().state = TaskState::Running);
    assert!(!act(&s, cx, |s, cx| s.simulate_quota_refusal(A, "seven_day", cx)));
    act(&s, cx, |s, _| s.tasks.get_mut(A).unwrap().state = TaskState::Idle);
    choose(&s, cx, "codex", "default");
    assert!(!act(&s, cx, |s, cx| s.simulate_quota_refusal(A, "seven_day", cx)));
    choose(&s, cx, "claude", "cli");
    assert!(read(&s, cx, |s| s.quota_offers.is_empty()));
    // Au repos : la même proposition que le refus réel, et une seule.
    assert!(act(&s, cx, |s, cx| s.simulate_quota_refusal(A, "seven_day", cx)));
    assert!(!act(&s, cx, |s, cx| s.simulate_quota_refusal(A, "seven_day", cx)));
    cx.run_until_parked();
    let simulated = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    let strip = |p: &RelayPreview| (p.kind, p.from.clone(), p.to.clone(), p.mode, p.prepared.clone(), texts(p).len(), p.omissions.clone(), p.blocked.clone());
    assert_eq!(strip(&simulated), strip(&real));
    assert!(simulated.limit.as_deref().is_some_and(|l| l.starts_with("Weekly quota used up on CLI sign-in.")));
    assert_eq!(sent(cx).len(), 1, "rien n'est envoyé par la fixture");
    assert_eq!(confirm(&s, cx, simulated.fingerprint), RelayDecision::Queued);
    assert_eq!(sent(cx)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

/// Changement manuel : confirmable (US51), sauf avec un relais déjà en file. Sans l'annonce
/// d'idempotence, la destination effective de la file est montrée, rien n'est à confirmer (le
/// choix au compositeur vaut accord) ; un message confirmé pour une autre destination attend.
#[gpui_kit::test]
async fn un_changement_manuel_montre_la_destination_effective_de_la_file(cx: &mut TestAppContext) {
    let s = session(cx, json!(null)).await;
    act(&s, cx, |s, cx| {
        s.on_update(Update::Status { task_id: A.into(), state: TaskState::Running, error: None }, cx);
        for text in ["B", "C"] {
            let message = ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
            assert!(s.queue_message(A, message, cx));
        }
        let to = crate::compose::queue::Destination { engine: "claude".into(), account: Some("perso".into()), label: "Claude Code · personal".into() };
        s.queues.get_mut(A).unwrap().items[1].confirmed_to = Some(to);
    });
    assert!(read(&s, cx, |s| s.relay_preview(A)).is_none(), "rien à prévisualiser sans changement");
    choose(&s, cx, "codex", "default");
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(preview.kind, RelayKind::Manual);
    assert_eq!((preview.to.engine.as_str(), preview.to.account.as_deref()), ("codex", Some("default")));
    // C, relais confirmé en file : un seul relais à la fois (US51), rien d'autre ne se confirme.
    assert!(preview.blocked.as_deref().is_some_and(|b| b.starts_with("A relay is already in the queue")), "{:?}", preview.blocked);
    assert_eq!(texts(&preview), [("B", MessageFate::Paused), ("C", MessageFate::Paused)]);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Refused);
    act(&s, cx, |s, _| s.session_protocols.idempotency_protocol = None);
    let preview = read(&s, cx, |s| s.relay_preview(A)).expect("aperçu");
    assert_eq!(texts(&preview), [("B", MessageFate::ToDestination), ("C", MessageFate::NeedsValidation)]);
    assert_eq!(preview.prepared, None);
    assert_eq!(preview.omissions, [Omission::EngineMemoryUnknown]);
    assert_eq!(confirm(&s, cx, preview.fingerprint), RelayDecision::Refused);
    assert!(sent(cx).is_empty());
}

/// US90 · un message écrit par le client MCP « X », sur un hôte qui annonce l'origine.
fn write_from_x(s: &Entity<AgentsStore>, cx: &mut TestAppContext, text: &str) {
    act(s, cx, |s, _| s.session_protocols.message_origin_protocol = Some(crate::harness::MESSAGE_ORIGIN_PROTOCOL));
    assert!(read(s, cx, |s| s.message_origin_offered()));
    let message = ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    let x = crate::harness::MessageOrigin { client: "X".into(), request: "r_1".into() };
    assert!(act(s, cx, |s, cx| s.queue_message_from(A, message, Some(x), cx)));
    cx.run_until_parked();
}

fn sent_origins(cx: &mut TestAppContext) -> Vec<Option<Value>> {
    mock(cx).calls_to("harness_send").iter().map(|p| p.get("origin").cloned()).collect()
}

fn sent_attended(cx: &mut TestAppContext) -> Vec<Option<Value>> {
    mock(cx).calls_to("harness_send").iter().map(|p| p.get("attended").cloned()).collect()
}

// US90 · le renvoi inchangé d'un message MCP refusé pour quota garde son origine.
#[gpui_kit::test]
async fn le_renvoi_inchange_garde_l_origine_du_message(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write_from_x(&s, cx, "Fais-le");
    turn(&s, cx, json!([asked(1)]), Some("limite"));
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx)[1..], [("Fais-le".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    let x = json!({ "client": "X", "request": "r_1" });
    assert_eq!(sent_origins(cx), [Some(x.clone()), Some(x)]);
    // Ni le message du client ni son renvoi ne disent qu'une personne répond aux cartes.
    assert_eq!(sent_attended(cx), [None, None]);
}

// US90 · la demande de continuation qu'inser rédige n'a jamais d'origine, même après un message MCP.
#[gpui_kit::test]
async fn la_demande_de_continuation_n_a_jamais_d_origine(cx: &mut TestAppContext) {
    let s = session(cx, week()).await;
    write_from_x(&s, cx, "Fais-le");
    let tool = json!({"v": 1, "seq": 2, "tsMs": 2, "turn": 1, "role": "assistant", "content": [
        {"type": "tool_use", "id": "t", "name": "run_code", "input": {"code": "x"}, "executor": "harness"}]});
    turn(&s, cx, json!([asked(1), tool]), Some("limite"));
    act(&s, cx, |s, cx| s.accept_quota_offer(A, cx));
    cx.run_until_parked();
    assert_eq!(sent(cx)[1].0, "Continue where you left off.");
    assert_eq!(sent_origins(cx), [Some(json!({ "client": "X", "request": "r_1" })), None]);
    // La continuation suit l'accord donné dans la fenêtre : une personne est là.
    assert_eq!(sent_attended(cx), [None, Some(json!(true))]);
}
