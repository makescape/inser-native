//! Changer le moteur d'une session ouverte (`harness_send` avec `engine`, `engineSwitchProtocol`)
//! sur le mock instantané : le protocole lu du statut, le moteur choisi pour le prochain message,
//! ce qui part (moteur, modèle du nouveau moteur), ce que le fil montre, et les cas de Murphy :
//! tour qui démarre avant l'envoi, message en file écrit avant le choix, harness relancé entre le
//! choix et l'envoi, harness rétrogradé.

use std::sync::Arc;

use gpui_kit::{Entity, TestAppContext};
use serde_json::Value;

use super::common::*;
use crate::compose::queue::{Hold, QueueState, QueuedMessage};
use crate::harness::mock::{MockHarness, MockOptions, Override};
use crate::harness::*;
use crate::model_choice::ModelChoice;
use crate::store::*;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

async fn connected_with(cx: &mut TestAppContext, options: MockOptions) -> Entity<AgentsStore> {
    let s = fresh_with(cx, options);
    connect(&s, cx).await;
    s
}

async fn connected(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    connected_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() }).await
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(s, cx, |s, cx| s.connect(cx));
    settle(s, cx);
    t.await;
    settle(s, cx);
}

/// Une session Claude Code dont le premier tour est fini.
async fn idle_task(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    let t = act(s, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                placement: Some(Placement::Worktree),
                mode: Some(PermissionMode::Auto),
                consigne: "Premier tour.".into(),
                model: Some("claude-opus-5-5".into()),
                effort: Some("high".into()),
                ..Default::default()
            },
            cx,
        )
    });
    settle(s, cx);
    let id = t.await.expect("démarrée");
    settle(s, cx);
    assert_eq!(read(s, cx, |s| s.tasks[&id].state), TaskState::Idle);
    id
}

/// Ce que le compositeur envoie : le texte, et le modèle qu'il montre (celui du moteur affiché).
fn write(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, text: &str) -> bool {
    act(s, cx, |s, cx| {
        let shown = s.task_choice(id);
        s.queue_message(id, ComposedMessage { text: text.into(), files: vec![], mode: None, choice: shown }, cx)
    })
}

fn choose_engine(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, engine: &str) {
    act(s, cx, |s, cx| {
        let shown = s.task_choice(id);
        s.choose_engine(id, engine, None, ModelChoice { model: shown.model, effort: shown.effort }, cx)
    });
    settle(s, cx);
}

fn sends(cx: &mut TestAppContext) -> Vec<Value> {
    mock(cx).calls_to("harness_send")
}

fn queued(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<QueuedMessage> {
    read(s, cx, |s| s.queues.get(id).map(|q| q.items.clone()).unwrap_or_default())
}

fn notices(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<String> {
    read(s, cx, |s| {
        s.logs[id]
            .entries
            .iter()
            .flat_map(|e| e.content.iter())
            .filter_map(|b| match b {
                Block::Notice { kind, text } if kind == "task.engine_changed" => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

// ---------- pur ----------

#[test]
fn ce_qui_part_selon_le_choix_et_le_protocole() {
    let codex = EngineChoice { engine: "codex".into(), account: None, model: Some("gpt-6.1-sol".into()), effort: Some("low".into()), fast: None };
    let opus = TurnChoice { model: Some("claude-opus-5-5".into()), effort: Some("high".into()), fast: Some(None) };
    // Protocole annoncé : le moteur choisi et SON modèle, jamais celui écrit pour l'autre.
    assert_eq!(
        send_target("claude", None, Some(1), Some(&codex), Some("claude"), opus.clone()),
        SendTarget::Send { engine: Some("codex".into()), account: None, choice: Some(codex.turn_choice()) }
    );
    // Protocole pas encore lu : il attend.
    assert_eq!(send_target("claude", None, None, Some(&codex), Some("claude"), opus.clone()), SendTarget::Wait);
    // Harness ancien : jamais `engine` ; le message écrit pour Codex ne porte pas son modèle à Claude Code.
    assert_eq!(
        send_target("claude", None, Some(0), Some(&codex), Some("codex"), codex.turn_choice()),
        SendTarget::Send { engine: None, account: None, choice: None }
    );
    // Aucun choix (ou le moteur de la session) : le message tel qu'écrit.
    assert_eq!(send_target("claude", None, Some(1), None, Some("claude"), opus.clone()), SendTarget::Send { engine: None, account: None, choice: Some(opus.clone()) });
    let same = EngineChoice { engine: "claude".into(), ..Default::default() };
    assert_eq!(send_target("claude", None, Some(1), Some(&same), None, opus.clone()), SendTarget::Send { engine: None, account: None, choice: Some(opus) });
}

/// Un autre compte du même moteur part comme un autre moteur ; celui de la session ne change rien.
#[test]
fn un_autre_compte_du_meme_moteur_part_avec_le_message() {
    let opus = TurnChoice { model: Some("claude-opus-5-5".into()), effort: None, fast: Some(None) };
    let work = EngineChoice { engine: "claude".into(), account: Some("travail-1".into()), model: opus.model.clone(), ..Default::default() };
    let sent = SendTarget::Send { engine: Some("claude".into()), account: Some("travail-1".into()), choice: Some(opus.clone()) };
    assert_eq!(send_target("claude", None, Some(1), Some(&work), Some("claude"), opus.clone()), sent);
    assert_eq!(send_target("claude", Some("cli"), Some(1), Some(&work), Some("claude"), opus.clone()), sent);
    assert_eq!(send_target("claude", None, None, Some(&work), Some("claude"), opus.clone()), SendTarget::Wait);
    let plain = SendTarget::Send { engine: None, account: None, choice: Some(opus.clone()) };
    assert_eq!(send_target("claude", Some("travail-1"), Some(1), Some(&work), Some("claude"), opus.clone()), plain);
    // Sans compte dit, c'est le compte par défaut.
    let default = EngineChoice { engine: "claude".into(), account: Some("default".into()), ..Default::default() };
    assert_eq!(send_target("claude", None, Some(1), Some(&default), Some("claude"), opus), plain);
}

#[test]
fn la_notice_dit_le_moteur_atteint() {
    let n = |text: &str| Entry {
        v: 1,
        seq: 1,
        ts_ms: 0,
        turn: None,
        role: Role::System,
        message: None,
        content: vec![Block::Notice { kind: "task.engine_changed".into(), text: text.into() }],
        origin: None,
    };
    assert_eq!(observed_switch("claude", None, &[n("claude>codex")]), Some(("codex".into(), None)));
    // Un aller-retour (changement repris) ramène au moteur de départ.
    assert_eq!(observed_switch("claude", None, &[n("claude>codex"), n("codex>claude")]), Some(("claude".into(), None)));
    // Une notice déjà appliquée (rejouée) ne change rien.
    assert_eq!(observed_switch("codex", None, &[n("claude>codex")]), None);
    assert_eq!(observed_switch("claude", None, &[n("claude:default>codex:pro")]), Some(("codex".into(), Some("pro".into()))));
    // Un autre compte du même moteur : suivi depuis le compte connu, ignoré s'il est rejoué.
    let work = Some(("claude".to_string(), Some("travail-1".to_string())));
    for text in ["claude:default>claude:travail-1", "claude>claude:travail-1"] {
        assert_eq!(observed_switch("claude", None, &[n(text)]), work, "{text}");
        assert_eq!(observed_switch("claude", Some("default"), &[n(text)]), work, "{text}");
        assert_eq!(observed_switch("claude", Some("travail-1"), &[n(text)]), None, "{text}");
        assert_eq!(observed_switch("claude", Some("perso-2"), &[n(text)]), None, "{text}");
    }
    let back = [n("claude:default>claude:travail-1"), n("claude:travail-1>claude:default")];
    assert_eq!(observed_switch("claude", None, &back), Some(("claude".into(), Some("default".into()))));
}

#[test]
fn sendcall_ne_porte_engine_que_s_il_est_nomme() {
    let plain = serde_json::to_value(SendCall { task_id: "t".into(), ..Default::default() }).expect("json");
    assert!(plain.get("engine").is_none() && plain.get("account").is_none() && plain.get("instance").is_none());
    let switch = serde_json::to_value(SendCall { task_id: "t".into(), engine: Some("codex".into()), ..Default::default() }).expect("json");
    assert_eq!(switch["engine"], "codex");
    assert!(switch.get("account").is_none());
    let status: HarnessStatus = serde_json::from_value(serde_json::json!({ "available": true, "engineSwitchProtocol": 1 })).expect("statut");
    assert_eq!(status.engine_switch_protocol, Some(1));
    let old: HarnessStatus = serde_json::from_value(serde_json::json!({ "available": true })).expect("statut");
    assert_eq!(old.engine_switch_protocol, None);
}

#[test]
fn moteurs_proposes_en_cours_de_session() {
    let engines = crate::harness::mock::fixtures::engines();
    let ids: Vec<String> = switchable_engines(&engines, "claude").into_iter().map(|e| e.id).collect();
    // OpenCode est un agent natif : le harness refuserait.
    assert_eq!(ids, ["codex", "claude"]);
    assert_eq!(engine_locked_reason(Some(1), engines.iter().find(|e| e.id == "claude")), None);
    assert_eq!(engine_locked_reason(Some(0), None), Some(engine_switch_update()));
    // Protocole inconnu (harness arrêté, liaison coupée) : pas « Mets à jour le harness » (U51-C01).
    assert_eq!(engine_locked_reason(None, None), Some(engine_switch_unreachable()));
    assert_eq!(engine_locked_reason(Some(1), engines.iter().find(|e| e.id == "opencode")), Some(engine_native()));
}

// ---------- store ----------

// « engineSwitchProtocol vient de harness_status ; absent : 0, et oublié à la déconnexion »
#[gpui_kit::test]
async fn protocole_lu_du_statut(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    assert_eq!(read(&s, cx, |s| s.engine_switch_protocol), Some(1));
    act(&s, cx, |s, cx| s.disconnect(cx));
    assert_eq!(read(&s, cx, |s| s.engine_switch_protocol), None);
    install(cx, MockHarness::new(MockOptions { no_engine_switch: true, ..MockOptions::instant() }));
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.engine_switch_protocol), Some(0));
}

// « choisir Codex : le prochain message part avec engine=codex et le modèle de Codex ; la
// session passe sur Codex quand le harness le dit, et le choix est consommé »
#[gpui_kit::test]
async fn changer_de_moteur_au_prochain_message(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    assert_eq!(read(&s, cx, |s| s.shown_engine(&id)), Some("codex".into()));
    // La session est encore sur Claude Code : rien ne change avant l'envoi.
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "claude");
    // Le modèle de Codex se choisit pour ce message ; celui de Claude Code reste à la session.
    act(&s, cx, |s, cx| s.choose(&id, TurnChoice { model: Some("gpt-6.1-mini".into()), effort: Some("low".into()), fast: None }, cx));
    assert_eq!(read(&s, cx, |s| s.meta[&id].model.clone()).as_deref(), Some("claude-opus-5-5"));
    assert!(write(&s, cx, &id, "Sur Codex."));
    settle(&s, cx);
    let sent = sends(cx);
    let last = sent.last().expect("envoyé");
    assert_eq!((last["engine"].as_str(), last["model"].as_str(), last["effort"].as_str()), (Some("codex"), Some("gpt-6.1-mini"), Some("low")));
    assert!(last.get("account").is_none() && last.get("instance").is_none());
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "codex");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].instance.clone()), "codex", "l'instance relue au journal");
    assert!(read(&s, cx, |s| s.engine_choice.is_empty()));
    assert_eq!(notices(&s, cx, &id), ["claude>codex"]);
    assert_eq!(read(&s, cx, |s| (s.meta[&id].model.clone(), s.meta[&id].engine.clone())), (Some("gpt-6.1-mini".into()), Some("codex".into())));
    // Le message suivant reste sur Codex, sans `engine`.
    assert!(write(&s, cx, &id, "Toujours Codex."));
    settle(&s, cx);
    let last = sends(cx).last().cloned().expect("envoyé");
    assert!(last.get("engine").is_none());
    assert_eq!(last["model"], "gpt-6.1-mini");
}

/// Recette du 31/12/2026 : une correction part sans modèle, et le compositeur passait de Haiku au premier modèle du
/// catalogue alors que le tour tournait toujours sur Haiku.
#[gpui_kit::test]
async fn un_message_sans_modele_garde_celui_de_la_session(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    let haiku = TurnChoice { model: Some("claude-haiku-5-5".into()), effort: Some("low".into()), fast: Some(None) };
    act(&s, cx, |s, cx| s.choose(&id, haiku.clone(), cx));
    let message = |text: &str| ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Corrige."), cx)));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.task_choice(&id)), haiku, "ce que montre le compositeur");
    let last = sends(cx).last().cloned().expect("envoyé");
    assert_eq!((last["consigne"].as_str(), last["model"].as_str(), last["effort"].as_str()), (Some("Corrige."), Some("claude-haiku-5-5"), Some("low")));
    // Un autre moteur choisi pour la suite : le modèle de celui-ci ne le suit pas.
    choose_engine(&s, cx, &id, "codex");
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Sur Codex."), cx)));
    settle(&s, cx);
    let last = sends(cx).last().cloned().expect("envoyé");
    assert_eq!(last["engine"], "codex");
    assert_ne!(last["model"], "claude-haiku-5-5");
    assert_ne!(read(&s, cx, |s| s.task_choice(&id).model), haiku.model);
}

/// Un message sans modèle reprend celui de la session : c'est lui qui se vérifie, pas son absence.
#[gpui_kit::test]
async fn un_message_sans_modele_ne_part_pas_sur_un_modele_disparu(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    let correct = |s: &mut AgentsStore, cx: &mut gpui_kit::Context<AgentsStore>| {
        s.send_turn(&id, "Corrige.".into(), vec![], None, Some(TurnChoice::default()), None, None, None, None, cx)
    };
    act(&s, cx, |s, _| {
        s.tasks.get_mut(&id).unwrap().engine = "opencode".into();
        s.tasks.get_mut(&id).unwrap().instance = "opencode".into();
        let meta = s.meta.entry(id.clone()).or_default();
        (meta.engine, meta.model) = (Some("opencode".into()), Some("zen/parti".into()));
        s.models.insert("opencode".into(), serde_json::from_value(serde_json::json!([{ "id": "zen/ici", "name": "Ici" }])).unwrap());
    });
    let before = sends(cx).len();
    let sent = act(&s, cx, correct).await;
    assert!(sent.is_err_and(|why| why.contains("OpenCode")));
    // Déjà en file, la correction reste modifiable sans attendre de reçu.
    act(&s, cx, |s, cx| {
        let message = serde_json::from_value(serde_json::json!({
            "id": "m", "taskId": id, "text": "Corrige.", "at": 1, "state": "waiting",
            "correction": { "id": "c", "profile": s.draft_profile(), "source": "pr" },
            "conversationRevision": s.conversation_revision(&id),
        })).unwrap();
        s.queues.entry(id.clone()).or_default().items.push(message);
        s.pump(&id, true, cx)
    }).await;
    let pending = queued(&s, cx, &id);
    assert_eq!((pending[0].state.clone(), pending[0].sent_at), (QueueState::Waiting, None));
    assert!(pending[0].reason.as_deref().is_some_and(|why| why.contains("OpenCode")));
    assert_eq!(sends(cx).len(), before, "rien n'est parti");
    act(&s, cx, |s, _| s.meta.get_mut(&id).unwrap().model = Some("zen/ici".into()));
    // Encore là, il part. Le double, dont la session est sur Claude, le refuse ensuite : seul l'envoi compte ici.
    let _ = act(&s, cx, correct).await;
    assert_eq!((sends(cx).len(), sends(cx).last().unwrap()["model"].as_str()), (before + 1, Some("zen/ici")));
}

// « revenir au moteur de la session annule ; repasser par Codex retrouve son modèle »
#[gpui_kit::test]
async fn revenir_au_moteur_courant_annule(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    act(&s, cx, |s, cx| s.choose(&id, TurnChoice { model: Some("gpt-6.1-mini".into()), effort: Some("low".into()), fast: None }, cx));
    choose_engine(&s, cx, &id, "claude");
    assert!(read(&s, cx, |s| s.engine_choice.is_empty()));
    assert_eq!(read(&s, cx, |s| s.task_choice(&id).model), Some("claude-opus-5-5".into()));
    choose_engine(&s, cx, &id, "codex");
    assert_eq!(read(&s, cx, |s| s.task_choice(&id).model), Some("gpt-6.1-mini".into()));
    choose_engine(&s, cx, &id, "claude");
    assert!(write(&s, cx, &id, "Toujours Claude."));
    settle(&s, cx);
    assert!(sends(cx).last().expect("envoyé").get("engine").is_none());
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "claude");
}

// « Murphy : un tour démarre entre le choix et l'envoi : le refus « travaille encore » fait
// attendre le message, le choix reste, et il part à la fin de ce tour »
#[gpui_kit::test]
async fn refus_pendant_un_tour_garde_le_choix(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    let m = mock(cx);
    let refused: Override = Arc::new(|_, _| Box::pin(async { Err("l’agent travaille encore : attends la fin du tour pour changer de moteur".to_string()) }));
    m.set_override("harness_send", Some(refused));
    assert!(write(&s, cx, &id, "Après le tour."));
    settle(&s, cx);
    assert_eq!(queued(&s, cx, &id).iter().map(|x| (x.state, x.reason.clone())).collect::<Vec<_>>(), [(QueueState::Waiting, None)]);
    assert_eq!(read(&s, cx, |s| s.queues[&id].hold), None, "un refus de tour en cours ne suspend pas la file");
    assert_eq!(read(&s, cx, |s| s.pending_engine(&id).map(|c| c.engine.clone())), Some("codex".into()));
    // Le tour fini, il part, avec le moteur choisi.
    m.set_override("harness_send", None);
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    assert!(queued(&s, cx, &id).is_empty());
    assert_eq!(sends(cx).last().expect("envoyé")["engine"], "codex");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "codex");
}

// « le harness refuse pendant un vrai tour : refus de tour en cours, message en attente »
#[gpui_kit::test]
async fn le_mock_refuse_un_changement_pendant_un_tour(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    let client = cx.update(harness_client);
    // Un tour en cours (sans attendre sa fin).
    let first = client.send(SendCall { turn: TurnFields { consigne: "Long.".into(), ..Default::default() }, task_id: id.clone(), ..Default::default() });
    cx.run_until_parked();
    first.await.expect("admis");
    let switch = client.send(SendCall {
        turn: TurnFields { consigne: "Sur Codex.".into(), ..Default::default() },
        task_id: id.clone(),
        engine: Some("codex".into()),
        ..Default::default()
    });
    let refused = switch.await.expect_err("refusé pendant le tour");
    assert!(crate::compose::queue::occupied_refusal(&refused), "{refused}");
    let unknown = client.send(SendCall { task_id: id.clone(), engine: Some("gemini".into()), ..Default::default() });
    assert!(unknown.await.expect_err("inconnu").contains("non branché"));
    let alone = client.send(SendCall { task_id: id.clone(), account: Some("pro".into()), ..Default::default() });
    assert!(alone.await.expect_err("seul").contains("accompagnent `engine`"));
    settle(&s, cx);
}

// « Murphy : un message mis en file avant le choix part avec le moteur choisi au moment de son
// envoi, et le modèle de ce moteur (jamais celui de Claude Code) »
#[gpui_kit::test]
async fn message_en_file_avant_le_choix(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    // Un tour en cours : le message attend dans la file, écrit pour Claude Code.
    let client = cx.update(harness_client);
    let first = client.send(SendCall { turn: TurnFields { consigne: "Tour.".into(), ..Default::default() }, task_id: id.clone(), ..Default::default() });
    cx.run_until_parked();
    first.await.expect("admis");
    cx.run_until_parked();
    assert!(write(&s, cx, &id, "Écrit avant."));
    let written = queued(&s, cx, &id);
    assert_eq!((written[0].engine.as_deref(), written[0].model.as_deref()), (Some("claude"), Some("claude-opus-5-5")));
    act(&s, cx, |s, cx| s.choose_engine(&id, "codex", None, ModelChoice { model: Some("claude-opus-5-5".into()), effort: Some("high".into()) }, cx));
    act(&s, cx, |s, cx| s.choose(&id, TurnChoice { model: Some("gpt-6.1-sol".into()), effort: Some("medium".into()), fast: None }, cx));
    settle(&s, cx);
    let last = sends(cx).last().cloned().expect("envoyé");
    assert_eq!((last["consigne"].as_str(), last["engine"].as_str(), last["model"].as_str()), (Some("Écrit avant."), Some("codex"), Some("gpt-6.1-sol")));
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "codex");
}

// « Murphy : le harness relancé entre le choix et l'envoi : le choix tient, relu le protocole,
// le message part sur le moteur choisi »
#[gpui_kit::test]
async fn harness_relance_entre_le_choix_et_l_envoi(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    act(&s, cx, |s, cx| s.lose("termorcharness s'est arrêté".into(), None, cx));
    settle(&s, cx);
    // Écrit pendant la coupure : il attend la reconnexion.
    assert!(write(&s, cx, &id, "Après la relance."));
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.engine_switch_protocol), Some(1));
    settle(&s, cx);
    assert_eq!(sends(cx).last().expect("envoyé")["engine"], "codex");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "codex");
    assert!(queued(&s, cx, &id).is_empty());
}

// « Murphy : le harness relancé dans une version plus ancienne : le choix est abandonné, notifié,
// la file suspendue ; « Reprendre » envoie sans `engine`, avec le modèle de Claude Code »
#[gpui_kit::test]
async fn harness_retrograde_jamais_engine(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    // Le daemon s'arrête et repart dans une version plus ancienne.
    act(&s, cx, |s, cx| s.lose("termorcharness s'est arrêté".into(), None, cx));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.engine_switch_protocol), None, "à relire sur le prochain lien");
    mock(cx).set_engine_switch(false);
    // Écrit pendant la coupure (pour Codex) : il relance le harness et attend sa reconnexion.
    assert!(write(&s, cx, &id, "Après la rétrogradation."));
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.engine_switch_protocol), Some(0));
    assert!(read(&s, cx, |s| s.engine_choice.is_empty()));
    assert!(last_toast(cx).expect("notifié").0.contains("Update the harness to switch engines"));
    assert!(sends(cx).is_empty(), "rien n'est parti sur un moteur non choisi");
    assert_eq!(read(&s, cx, |s| s.queues.get(&id).and_then(|q| q.hold)), Some(Hold::Failed));
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    let last = sends(cx).last().cloned().expect("envoyé");
    assert!(last.get("engine").is_none());
    // Écrit pour Codex : son modèle ne part pas ; celui de la session à sa place.
    assert_eq!(last["model"], "claude-opus-5-5");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "claude");
    // Et le compositeur ne propose plus de changer.
    choose_engine(&s, cx, &id, "codex");
    assert!(read(&s, cx, |s| s.engine_choice.is_empty()));
}

// « Murphy : un message en file écrit pour Codex quand le protocole disparaît : la file est
// suspendue ; « Reprendre » l'envoie sans `engine`, avec le modèle de Claude Code »
#[gpui_kit::test]
async fn protocole_absent_suspend_la_file(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    let client = cx.update(harness_client);
    let first = client.send(SendCall { turn: TurnFields { consigne: "Tour.".into(), ..Default::default() }, task_id: id.clone(), ..Default::default() });
    cx.run_until_parked();
    first.await.expect("admis");
    cx.run_until_parked();
    assert!(write(&s, cx, &id, "Écrit pour Codex."));
    assert_eq!(queued(&s, cx, &id)[0].engine.as_deref(), Some("codex"));
    // Le statut relu ne l'annonce plus.
    mock(cx).set_engine_switch(false);
    act(&s, cx, |s, cx| s.set_engine_switch_protocol(0, cx));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.engine_choice.is_empty()));
    assert_eq!(read(&s, cx, |s| s.queues[&id].hold), Some(Hold::Failed));
    assert_eq!(queued(&s, cx, &id).len(), 1, "rien n'est parti sur un moteur non choisi");
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    let last = sends(cx).last().cloned().expect("envoyé");
    assert_eq!(last["consigne"], "Écrit pour Codex.");
    assert!(last.get("engine").is_none());
    // Écrit pour Codex : son modèle ne part pas ; celui de la session à sa place.
    assert_eq!(last["model"], "claude-opus-5-5");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "claude");
}

// « le nouveau moteur refuse le modèle : la session reste sur Claude Code, le message revient
// avec l'erreur du harness telle quelle, le choix reste, et le fil dit le retour »
#[gpui_kit::test]
async fn changement_repris_par_le_harness(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    // Un modèle que Codex ne connaît pas.
    act(&s, cx, |s, cx| s.choose(&id, TurnChoice { model: Some("gpt-0-inconnu".into()), effort: None, fast: None }, cx));
    assert!(write(&s, cx, &id, "Sur Codex ?"));
    settle(&s, cx);
    let q = queued(&s, cx, &id);
    let reason = q[0].reason.clone().expect("raison");
    assert!(reason.starts_with("Codex n’a pas pu démarrer (modèle inconnu pour codex : gpt-0-inconnu) : la session reste sur Claude Code."), "{reason}");
    assert_eq!(q[0].state, QueueState::Waiting);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].engine.clone()), "claude");
    assert_eq!(read(&s, cx, |s| s.pending_engine(&id).map(|c| c.engine.clone())), Some("codex".into()));
    assert_eq!(notices(&s, cx, &id), ["claude>codex", "codex>claude"]);
    let reverts = read(&s, cx, |s| s.engine_reverts.get(&id).cloned()).expect("retour lu au journal");
    assert_eq!(reverts.values().cloned().collect::<Vec<_>>(), ["modèle inconnu pour codex : gpt-0-inconnu"]);
}

// « un harness sans le protocole : la puce reste figée, rien ne se retient, `engine` ne part pas »
#[gpui_kit::test]
async fn harness_ancien_moteur_fige(cx: &mut TestAppContext) {
    let s = connected_with(cx, MockOptions { seed: Some(7), no_engine_switch: true, ..MockOptions::instant() }).await;
    let id = idle_task(&s, cx).await;
    choose_engine(&s, cx, &id, "codex");
    assert!(read(&s, cx, |s| s.engine_choice.is_empty()));
    assert!(write(&s, cx, &id, "Rien ne change."));
    settle(&s, cx);
    assert!(sends(cx).iter().all(|p| p.get("engine").is_none()));
}

/// Le second compte Claude du harness simulé, hors du compte par défaut et du login du CLI.
fn second_account(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    read(s, cx, |s| {
        s.accounts_of("claude").iter().map(|a| a.account.id.clone()).find(|id| id != "default" && id != "cli").expect("un second compte Claude")
    })
}

fn choose_account(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, account: &str) {
    act(s, cx, |s, cx| {
        let shown = s.task_choice(id);
        s.choose_engine(id, "claude", Some(account), ModelChoice { model: shown.model, effort: shown.effort }, cx)
    });
    settle(s, cx);
}

// Changer de compte sur le même moteur : au prochain message, modèle gardé, puis retour.
#[gpui_kit::test]
async fn changer_de_compte_au_prochain_message(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    act(&s, cx, |s, cx| s.load_meters(true, cx)).await;
    settle(&s, cx);
    let work = second_account(&s, cx);
    assert_eq!(read(&s, cx, |s| s.session_account(&id).map(|a| a.account.id.clone())).as_deref(), Some("default"));

    // Le compte par défaut sans connexion n'est pas listé : le login du CLI le sert, et c'est son
    // quota que la session consomme.
    act(&s, cx, |s, _| {
        for a in s.meter_accounts.get_mut("claude").expect("comptes") {
            if a.account.id == "default" {
                a.account.id = "cli".into();
            }
        }
    });
    assert_eq!(read(&s, cx, |s| s.session_usage(&id).and_then(|t| t.account)).as_deref(), Some("cli"));
    choose_account(&s, cx, &id, "cli");
    assert!(read(&s, cx, |s| s.pending_engine(&id).is_none()), "déjà sur ce compte");
    act(&s, cx, |s, cx| s.load_meters(true, cx)).await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.session_usage(&id).and_then(|t| t.account)), None);

    // Listé mais déconnecté (Grok) : le login du CLI le sert aussi, s'il est connecté, et c'est lui
    // seul qu'on propose.
    act(&s, cx, |s, _| {
        let list = s.meter_accounts.get_mut("claude").expect("comptes");
        let mut cli = list.iter().find(|a| a.account.id == "default").expect("principal").clone();
        cli.account.id = "cli".into();
        list.insert(0, cli);
        let main = s.usage.values().find_map(|u| u.view.clone()).expect("un compte lu");
        let view = |connected| crate::usage::UsageSlot { view: Some(crate::harness::AccountView { connected, error: None, ..main.clone() }), ..Default::default() };
        s.usage.insert("claude|a:".into(), view(false));
        s.usage.insert("claude|a:cli".into(), view(true));
    });
    assert_eq!(read(&s, cx, |s| s.session_usage(&id).and_then(|t| t.account)).as_deref(), Some("cli"));
    let offered = |s: &AgentsStore| s.accounts_of("claude").iter().map(|a| a.account.id.clone()).collect::<Vec<_>>();
    assert_eq!(read(&s, cx, offered), ["cli".to_string(), work.clone()]);
    assert_eq!(read(&s, cx, |s| s.account_on("claude", None).map(|a| a.account.id.clone())).as_deref(), Some("cli"));
    act(&s, cx, |s, _| s.usage.get_mut("claude|a:cli").unwrap().view.as_mut().unwrap().connected = false);
    assert_eq!(read(&s, cx, |s| s.session_usage(&id).and_then(|t| t.account)), None);
    act(&s, cx, |s, cx| s.load_meters(true, cx)).await;
    settle(&s, cx);

    // Choisi puis annulé en revenant au compte de la session : rien ne part.
    choose_account(&s, cx, &id, &work);
    assert_eq!(read(&s, cx, |s| s.shown_account(&id).map(|a| a.account.id.clone())), Some(work.clone()));
    assert_eq!(read(&s, cx, |s| s.shown_engine(&id)).as_deref(), Some("claude"));
    choose_account(&s, cx, &id, "default");
    assert!(read(&s, cx, |s| s.pending_engine(&id).is_none()));

    choose_account(&s, cx, &id, &work);
    assert!(write(&s, cx, &id, "Sur l'autre compte."));
    settle(&s, cx);
    let last = sends(cx).last().cloned().expect("envoyé");
    assert_eq!((last["engine"].as_str(), last["account"].as_str(), last["instance"].as_str()), (Some("claude"), Some(work.as_str()), None));
    assert_eq!(last["model"], "claude-opus-5-5", "le modèle de la session reste");
    // L'`idle` du moteur qui démarre n'est pas la fin du tour : le message n'est pas rendu au champ.
    assert_eq!(cx.update(|cx| crate::compose::drafts::DraftsStore::global(cx).read(cx).draft(&id).text), "");
    // Le choix est consommé, la session est sur l'autre compte ; le message suivant y reste.
    assert!(read(&s, cx, |s| s.pending_engine(&id).is_none()));
    assert_eq!(read(&s, cx, |s| s.tasks[&id].account.clone()), Some(work.clone()));
    assert!(write(&s, cx, &id, "Encore."));
    settle(&s, cx);
    let last = sends(cx).last().cloned().expect("envoyé");
    assert_eq!((last.get("engine"), last.get("account")), (None, None));
}

// Session fermée : le compte choisi part avec la reprise.
#[gpui_kit::test]
async fn reprendre_sur_un_autre_compte(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = idle_task(&s, cx).await;
    act(&s, cx, |s, cx| s.load_meters(true, cx)).await;
    let work = second_account(&s, cx);
    let close = cx.update(harness_client).close(TaskCall { task_id: id.clone() });
    cx.run_until_parked();
    close.await.expect("fermée");
    settle(&s, cx);
    choose_account(&s, cx, &id, &work);
    assert!(write(&s, cx, &id, "Reprise."));
    settle(&s, cx);
    let last = mock(cx).calls_to("harness_resume").last().cloned().expect("reprise");
    assert_eq!((last["engine"].as_str(), last["account"].as_str(), last.get("instance")), (Some("claude"), Some(work.as_str()), None));
    assert_eq!(read(&s, cx, |s| s.tasks[&id].account.clone()), Some(work));
    assert!(read(&s, cx, |s| s.pending_engine(&id).is_none()));
}

// Nouvelle session : le compte nommé part au démarrage.
#[gpui_kit::test]
async fn demarrer_sur_un_compte(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    act(&s, cx, |s, cx| s.load_meters(true, cx)).await;
    let work = second_account(&s, cx);
    let task = NewTask {
        repo: Some("C:/Projets/inser".into()),
        engine: "claude".into(),
        account: Some(work.clone()),
        consigne: "Bonjour.".into(),
        ..Default::default()
    };
    let start = act(&s, cx, |s, cx| s.start_task(task, cx));
    settle(&s, cx);
    let id = start.await.expect("démarrée");
    settle(&s, cx);
    assert_eq!(mock(cx).calls_to("harness_start").last().expect("démarrage")["account"], work.as_str());
    assert_eq!(read(&s, cx, |s| s.tasks[&id].account.clone()), Some(work));
}

// Le compte par défaut sans connexion n'est pas listé : c'est le login du CLI qui sert.
#[test]
fn le_compte_par_defaut_se_montre_sous_celui_qui_le_sert() {
    let listed = |id: &str| ListedAccount {
        account: EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: id == "cli" },
        duplicate_of: None,
    };
    let (default, cli, work) = (listed("default"), listed("cli"), listed("travail-1"));
    let id = |list: &[&ListedAccount], account: Option<&str>| effective_account(list, account).map(|a| a.account.id.clone());
    assert_eq!(id(&[&cli, &work], None).as_deref(), Some("cli"));
    assert_eq!(id(&[&cli, &work], Some("default")).as_deref(), Some("cli"));
    assert_eq!(id(&[&default, &cli, &work], None).as_deref(), Some("default"));
    assert_eq!(id(&[&cli, &work], Some("travail-1")).as_deref(), Some("travail-1"));
    // Un compte retiré depuis n'est jamais montré comme un autre.
    assert_eq!(id(&[&cli], Some("travail-1")), None);
}
