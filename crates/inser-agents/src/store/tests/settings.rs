//! `store.test.ts` : la partie des réglages (catalogues, programme et comptes des moteurs,
//! fournisseurs, MCP, places, drapeaux, point d'accès, budget partagé, confiance, modules), sur
//! le MockHarness instantané.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::FutureExt;
use gpui_kit::{Entity, TestAppContext};

use super::common::*;
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::*;
use crate::store::*;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

/// Les options de `connected()` de l'original : instantané, graine 7, sans reprise.
fn options(fixtures: bool) -> MockOptions {
    MockOptions { instant: true, fixtures, live: false, seed: Some(7), ..Default::default() }
}

async fn connect(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let task = act(store, cx, |s, cx| s.connect(cx));
    settle(store, cx);
    task.await;
    settle(store, cx);
}

/// Un store neuf branché sur un mock instantané (avec ou sans la démonstration), connecté.
async fn connected(cx: &mut TestAppContext, fixtures: bool) -> Entity<AgentsStore> {
    connected_with(cx, options(fixtures)).await
}

async fn connected_with(cx: &mut TestAppContext, options: MockOptions) -> Entity<AgentsStore> {
    let s = fresh_with(cx, options);
    connect(&s, cx).await;
    s
}

/// Attend la fin d'une action du store (les tours simulés et les relectures compris).
async fn done<T: 'static>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, task: gpui_kit::Task<T>) -> T {
    settle(store, cx);
    let out = task.await;
    settle(store, cx);
    out
}

/// Agit sur le store et attend la fin de l'action.
async fn run<T: 'static>(
    store: &Entity<AgentsStore>,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut AgentsStore, &mut gpui_kit::Context<AgentsStore>) -> gpui_kit::Task<T>,
) -> T {
    let task = act(store, cx, f);
    done(store, cx, task).await
}

/// Attend qu'une condition sur le store devienne vraie.
fn until(store: &Entity<AgentsStore>, cx: &mut TestAppContext, check: impl Fn(&AgentsStore) -> bool) {
    for _ in 0..200 {
        if read(store, cx, &check) {
            return;
        }
        cx.run_until_parked();
        if let Some(m) = cx.update(harness_client).mock() {
            m.step();
        }
        cx.executor().advance_clock(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }
    assert!(read(store, cx, &check));
}

fn setup_of(store: &Entity<AgentsStore>, cx: &mut TestAppContext, engine: &str) -> EngineSetup {
    read(store, cx, |s| s.setup.get(engine).cloned().expect("réglages lus"))
}

fn new_task(store: &Entity<AgentsStore>, cx: &mut TestAppContext, mode: PermissionMode) -> gpui_kit::Task<Option<String>> {
    act(store, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                placement: Some(Placement::Worktree),
                mode: Some(mode),
                consigne: "Corrige le filtre des sessions fermées.".into(),
                ..Default::default()
            },
            cx,
        )
    })
}

fn ids<T>(items: &[T], id: impl Fn(&T) -> &str) -> Vec<String> {
    items.iter().map(|x| id(x).to_string()).collect()
}

fn sv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Ce que le store garde des réglages, en texte : une clé ou une valeur secrète n'y entre jamais.
fn settings_text(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    read(store, cx, |s| format!("{:?}{:?}{:?}{:?}", s.providers, s.secrets, s.setup, s.mcp))
}

/// Une méthode du mock qui échoue tant que `fail` est vrai.
fn failing(m: &MockHarness, method: &'static str, error: &'static str, fail: Arc<AtomicBool>) {
    m.set_override(
        method,
        Some(Arc::new(move |params, m: &MockHarness| {
            if fail.load(Ordering::SeqCst) { futures::future::ready(Err(error.to_string())).boxed() } else { m.real_call(method, params) }
        })),
    );
}

// « catalogue : une erreur est retenue par moteur, un nouvel essai l'efface »
#[gpui_kit::test]
async fn catalogue_erreur_retenue_par_moteur(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let fail = Arc::new(AtomicBool::new(true));
    failing(&mock(cx), "harness_models", "catalogue injoignable", fail.clone());
    run(&s, cx, |s, cx| s.load_models("claude", false, None, cx)).await;
    assert_eq!(read(&s, cx, |s| s.models.get("claude").cloned()), Some(vec![]));
    assert_eq!(read(&s, cx, |s| s.model_errors.get("claude").cloned()).as_deref(), Some("catalogue injoignable"));
    fail.store(false, Ordering::SeqCst);
    run(&s, cx, |s, cx| s.load_models("claude", false, None, cx)).await;
    assert_eq!(read(&s, cx, |s| s.models["claude"].len()), 0);
    run(&s, cx, |s, cx| s.load_models("claude", true, None, cx)).await;
    assert_eq!(read(&s, cx, |s| s.model_errors.get("claude").cloned()), None);
    assert!(read(&s, cx, |s| !s.models["claude"].is_empty()));
}

// « loadModels : le catalogue de chaque moteur, chargé une fois »
#[gpui_kit::test]
async fn load_models_une_fois(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    m.clear_calls();
    let tasks = act(&s, cx, |s, cx| [s.load_models("claude", false, None, cx), s.load_models("claude", false, None, cx), s.load_models("codex", false, None, cx)]);
    for t in tasks {
        done(&s, cx, t).await;
    }
    run(&s, cx, |s, cx| s.load_models("claude", false, None, cx)).await;
    assert_eq!(read(&s, cx, |s| ids(&s.models["claude"], |x| &x.id)), sv(&["claude-opus-5-5", "claude-sonnet-5", "claude-haiku-4-5"]));
    assert_eq!(read(&s, cx, |s| ids(&s.models["codex"], |x| &x.id)), sv(&["gpt-6.1-sol", "gpt-6.1-mini"]));
    assert_eq!(m.calls_to("harness_models").len(), 2);
    // Catalogue refusé (moteur pas installé, pas connecté) : liste vide, et la raison gardée pour le
    // sélecteur sans alerte. Une relecture demandée, elle, dit son échec.
    run(&s, cx, |s, cx| s.load_models("inconnu", false, None, cx)).await;
    assert_eq!(read(&s, cx, |s| s.models.get("inconnu").cloned()), Some(vec![]));
    assert!(read(&s, cx, |s| s.model_errors["inconnu"].contains("moteur inconnu non branché au harness")));
    assert_eq!(last_error(cx), None);
    run(&s, cx, |s, cx| s.load_models("inconnu", true, None, cx)).await;
    assert!(last_error(cx).unwrap_or_default().contains("moteur inconnu non branché au harness"));
}

// « moteur compatible OpenAI : catalogue par instance, startTask avec l'instance, ni programme ni comptes lus »
#[gpui_kit::test]
async fn moteur_compatible_openai(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let client = HarnessClient::new(mock(cx));
    client.set_flag(FlagSet { name: "providers.declarative".into(), on: Some(true) }).await.unwrap();
    let added = client
        .add_provider_endpoint(EndpointAdd {
            label: "Groq".into(),
            base_url: "https://api.groq.com/openai/v1".into(),
            models: Some(vec![EndpointModel { id: "llama-3.3-70b".into(), ..Default::default() }]),
            api_key: "gsk-0123456789abcdef".into(),
        })
        .await
        .unwrap();
    let engines = client.engines().await.unwrap();
    act(&s, cx, |s, _| s.engines = engines);
    run(&s, cx, |s, cx| s.load_models("openai-compatible", false, Some(&added.id), cx)).await;
    let key = format!("openai-compatible@{}", added.id);
    assert_eq!(read(&s, cx, |s| ids(&s.models[&key], |x| &x.id)), sv(&["llama-3.3-70b"]));
    assert!(read(&s, cx, |s| !s.models.contains_key("openai-compatible")));
    // Pas de `harness_engine_maintenance` pour un pilote d'API : il le refuserait.
    run(&s, cx, |s, cx| s.load_setup("openai-compatible", false, cx)).await;
    assert!(read(&s, cx, |s| !s.setup.contains_key("openai-compatible")));
    let started = act(&s, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "openai-compatible".into(),
                instance: Some(added.id.clone()),
                placement: Some(Placement::Worktree),
                mode: Some(PermissionMode::Auto),
                consigne: "Corrige le filtre.".into(),
                model: Some("llama-3.3-70b".into()),
                ..Default::default()
            },
            cx,
        )
    });
    let id = done(&s, cx, started).await.expect("démarrée");
    assert_eq!(read(&s, cx, |s| (s.tasks[&id].engine.clone(), s.tasks[&id].instance.clone())), ("openai-compatible".into(), added.id.clone()));
}

// « setFlag relit le registre : le moteur compatible OpenAI apparaît puis disparaît »
#[gpui_kit::test]
async fn set_flag_relit_le_registre(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let has = |s: &AgentsStore| s.engines.iter().any(|e| e.id == "openai-compatible");
    assert!(!read(&s, cx, has));
    assert!(run(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(true), cx)).await);
    assert!(read(&s, cx, has));
    assert!(run(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(false), cx)).await);
    assert!(!read(&s, cx, has));
}

// « send transmet model et effort ; le mock les reflète en fin de tour »
#[gpui_kit::test]
async fn send_transmet_model_et_effort(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let started = act(&s, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                placement: Some(Placement::Worktree),
                mode: Some(PermissionMode::Auto),
                consigne: "Corrige le filtre.".into(),
                model: Some("claude-opus-5-5".into()),
                effort: Some("max".into()),
                ..Default::default()
            },
            cx,
        )
    });
    let id = done(&s, cx, started).await.expect("démarrée");
    let last_final = |s: &AgentsStore| {
        s.logs[&id]
            .entries
            .iter()
            .flat_map(|e| e.content.iter())
            .filter_map(|b| match b {
                Block::Text { text } if text.starts_with("Updated ") => Some(text.clone()),
                _ => None,
            })
            .next_back()
            .unwrap_or_default()
    };
    assert!(read(&s, cx, last_final).ends_with("_Claude Opus 5.5 · effort max_"));
    let sent = |m: &MockHarness| m.calls_to("harness_send").last().map(|c| (c["model"].clone(), c.get("effort").cloned().unwrap_or(serde_json::Value::Null)));

    // Choix explicite pour ce message : il part, et la tâche le retient.
    let choice = TurnChoice { model: Some("claude-sonnet-5".into()), effort: Some("low".into()), fast: None };
    assert!(run(&s, cx, |s, cx| s.send(&id, "Ajoute un test.".into(), None, Some(choice), cx)).await);
    assert_eq!(sent(&m), Some((serde_json::json!("claude-sonnet-5"), serde_json::json!("low"))));
    assert_eq!(read(&s, cx, |s| (s.meta[&id].model.clone(), s.meta[&id].effort.clone())), (Some("claude-sonnet-5".into()), Some("low".into())));
    assert!(read(&s, cx, last_final).ends_with("_Claude Sonnet 5 · effort low_"));

    // Choix retenu par `choose`, sans choix explicite au send.
    act(&s, cx, |s, cx| s.choose(&id, TurnChoice { model: Some("claude-haiku-4-5".into()), effort: None, fast: None }, cx));
    assert!(run(&s, cx, |s, cx| s.send(&id, "Encore un.".into(), None, None, cx)).await);
    assert_eq!(sent(&m), Some((serde_json::json!("claude-haiku-4-5"), serde_json::Value::Null)));
    assert!(read(&s, cx, last_final).ends_with("_Claude Haiku 4.5_"));

    // Un effort que le modèle ne propose pas est refusé par le harness.
    let choice = TurnChoice { model: Some("claude-haiku-4-5".into()), effort: Some("high".into()), fast: None };
    assert!(!run(&s, cx, |s, cx| s.send(&id, "Et là ?".into(), None, Some(choice), cx)).await);
    assert!(last_error(cx).unwrap_or_default().contains("effort non proposé"));
}

// ---------- réglages des moteurs : programme et comptes ----------

#[gpui_kit::test]
async fn us79_moteur_maintenance_exige_le_contrat_au_depart(cx: &mut TestAppContext) {
    let store = connected(cx, false).await;
    let m = mock(cx);
    m.clear_calls();
    act(&store, cx, |s, _| s.harness_methods = None);
    assert!(!run(&store, cx, |s, cx| s.refresh_program("codex", cx)).await);
    act(&store, cx, |s, _| s.harness_methods = Some(Default::default()));
    run(&store, cx, |s, cx| s.load_setup("codex", true, cx)).await;
    assert!(m.calls_to("harness_engine_maintenance").is_empty());
    act(&store, cx, |s, _| s.harness_methods = Some(["harness_engine_maintenance".into()].into()));
    run(&store, cx, |s, cx| s.install_engine("opencode", cx)).await;
    run(&store, cx, |s, cx| s.cancel_install(cx)).await;
    assert!(!run(&store, cx, |s, cx| s.update_engine("codex", true, cx)).await);
    for method in ["harness_engine_install", "harness_install_cancel", "harness_engine_update"] {
        assert!(m.calls_to(method).is_empty(), "{method}");
    }
    run(&store, cx, |s, cx| s.load_setup("codex", true, cx)).await;
    assert_eq!(m.calls_to("harness_engine_maintenance").len(), 1);
}

#[gpui_kit::test]
async fn us79_moteur_maintenance_deconnectee_avant_envoi(cx: &mut TestAppContext) {
    let store = connected_with(cx, MockOptions { steering: Some(Default::default()), ..options(false) }).await;
    let m = mock(cx);
    m.clear_calls();
    let (read, update) = act(&store, cx, |s, cx| {
        assert!(s.harness_announces("harness_engine_update"));
        let read = s.load_setup("claude", true, cx);
        let update = s.update_engine("codex", true, cx);
        s.disconnect(cx);
        (read, update)
    });
    done(&store, cx, read).await;
    let updated = done(&store, cx, update).await;
    assert!(m.calls_to("harness_engine_update").is_empty());
    assert!(m.calls_to("harness_engine_maintenance").is_empty());
    assert!(!updated);
}

// « réglages : programme, comptes et état de chaque compte, lus une fois »
#[gpui_kit::test]
async fn reglages_lus_une_fois(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    let claude = setup_of(&s, cx, "claude");
    assert!(!claude.loading && claude.program_error.is_none() && claude.accounts_error.is_none() && claude.op.is_none() && claude.error.is_none());
    assert_eq!(claude.program.as_ref().map(|p| p.source), Some(ProgramSource::Machine));
    assert_eq!(ids(claude.accounts.as_deref().unwrap(), |a| &a.account.id), sv(&["default", "client-atelier-7p2x9d"]));
    let connected: BTreeMap<String, bool> = claude.views.iter().map(|(id, v)| (id.clone(), v.connected)).collect();
    assert_eq!(connected, BTreeMap::from([("default".to_string(), true), ("client-atelier-7p2x9d".to_string(), false)]));

    // OpenCode : un seul compte, et pas de programme pour le lire.
    run(&s, cx, |s, cx| s.load_setup("opencode", false, cx)).await;
    let opencode = setup_of(&s, cx, "opencode");
    assert!(opencode.accounts.is_none() && opencode.views.is_empty() && opencode.view_errors.is_empty());
    assert_eq!(opencode.program.as_ref().map(|p| p.source), Some(ProgramSource::Missing));

    // Déjà lu : pas de nouvel appel sans `force`.
    let m = mock(cx);
    m.clear_calls();
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    assert!(m.calls().is_empty());
    assert_eq!(setup_of(&s, cx, "claude"), claude);
}

// « réglages : une lecture en échec garde le message du harness, et se réessaie »
#[gpui_kit::test]
async fn reglages_lecture_en_echec(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let fail = Arc::new(AtomicBool::new(true));
    failing(&mock(cx), "harness_engine_maintenance", "Le harness ne répond pas", fail.clone());
    run(&s, cx, |s, cx| s.load_setup("codex", false, cx)).await;
    let codex = setup_of(&s, cx, "codex");
    assert!(codex.program.is_none() && !codex.loading);
    assert_eq!(codex.program_error.as_deref(), Some("Le harness ne répond pas"));
    fail.store(false, Ordering::SeqCst);
    run(&s, cx, |s, cx| s.load_setup("codex", true, cx)).await;
    let codex = setup_of(&s, cx, "codex");
    assert_eq!(codex.program_error, None);
    assert_eq!(codex.program.and_then(|p| p.version).as_deref(), Some("0.171.0"));
}

// « réglages : installer OpenCode, annuler sans erreur, puis installer pour de bon »
#[gpui_kit::test]
async fn reglages_installer_opencode(cx: &mut TestAppContext) {
    let s = connected_with(cx, MockOptions { steering: Some(Default::default()), ..options(false) }).await;
    run(&s, cx, |s, cx| s.load_setup("opencode", false, cx)).await;
    let first = act(&s, cx, |s, cx| s.install_engine("opencode", cx));
    assert_eq!(setup_of(&s, cx, "opencode").op, Some(EngineOp::Install));
    run(&s, cx, |s, cx| s.cancel_install(cx)).await;
    done(&s, cx, first).await;
    let o = setup_of(&s, cx, "opencode");
    assert!(o.op.is_none() && o.error.is_none());
    assert_eq!(o.program.as_ref().map(|p| p.source), Some(ProgramSource::Missing));

    let second = act(&s, cx, |s, cx| s.install_engine("opencode", cx));
    done(&s, cx, second).await;
    let o = setup_of(&s, cx, "opencode");
    assert_eq!(o.program.as_ref().map(|p| (p.source, p.version.clone())), Some((ProgramSource::Termorcharness, Some("2.2.6".into()))));
    assert_eq!(o.views.get(ONLY_ACCOUNT).and_then(|v| v.configured.as_ref()).map(|c| c.providers.clone()), Some(sv(&["anthropic", "openai"])));
}

// « réglages : reconnecter le compte Claude déconnecté (lien, puis code collé) »
#[gpui_kit::test]
async fn reglages_reconnecter_claude(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    let account = "client-atelier-7p2x9d";
    let signing = act(&s, cx, |s, cx| s.sign_in("claude", account, cx));
    until(&s, cx, |s| matches!(s.setup.get("claude").and_then(|st| st.op.as_ref()), Some(EngineOp::Login { url: Some(_), .. })));
    let Some(EngineOp::Login { url: Some(url), .. }) = setup_of(&s, cx, "claude").op else { panic!("connexion en cours") };
    assert!(url.starts_with("https://claude.ai/oauth/authorize"));

    assert!(!run(&s, cx, |s, cx| s.send_login_code("claude", account, " ", cx)).await);
    assert_eq!(setup_of(&s, cx, "claude").error.as_deref(), Some("code de connexion invalide"));
    assert!(run(&s, cx, |s, cx| s.send_login_code("claude", account, "code-colle#etat", cx)).await);
    done(&s, cx, signing).await;
    let claude = setup_of(&s, cx, "claude");
    assert!(claude.op.is_none() && claude.error.is_none());
    assert!(claude.views[account].connected);
}

// « réglages : ajouter un compte lance sa connexion ; l'annuler n'est pas une erreur »
#[gpui_kit::test]
async fn reglages_ajouter_un_compte(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_setup("codex", false, cx)).await;
    // La connexion lancée attend l'utilisateur (ici, jusqu'à son annulation) : le mock instantané
    // la finirait seul dès qu'on l'attend.
    let cancel: Arc<parking_lot::Mutex<Option<futures::channel::oneshot::Sender<()>>>> = Arc::default();
    let m = mock(cx);
    let slot = cancel.clone();
    m.set_override(
        "harness_login",
        Some(Arc::new(move |_params, _m: &MockHarness| {
            let (tx, rx) = futures::channel::oneshot::channel();
            *slot.lock() = Some(tx);
            async move {
                let _ = rx.await;
                Ok(serde_json::json!("cancelled"))
            }
            .boxed()
        })),
    );
    let slot = cancel.clone();
    m.set_override(
        "harness_login_cancel",
        Some(Arc::new(move |_params, _m: &MockHarness| {
            if let Some(tx) = slot.lock().take() {
                let _ = tx.send(());
            }
            futures::future::ready(Ok(serde_json::Value::Null)).boxed()
        })),
    );
    assert!(run(&s, cx, |s, cx| s.add_account("codex", "Client Nova", cx)).await);
    let codex = setup_of(&s, cx, "codex");
    let added = codex.accounts.as_ref().unwrap().iter().find(|a| a.account.label.as_deref() == Some("Client Nova")).cloned().expect("ajouté");
    assert!(added.account.id.starts_with("client-nova-"));
    assert!(!codex.views[&added.account.id].connected);
    until(&s, cx, |s| matches!(s.setup["codex"].op, Some(EngineOp::Login { .. })));
    run(&s, cx, |s, cx| s.cancel_sign_in("codex", &added.account.id, cx)).await;
    until(&s, cx, |s| s.setup["codex"].op.is_none());
    assert_eq!(setup_of(&s, cx, "codex").error, None);

    assert!(!run(&s, cx, |s, cx| s.add_account("codex", "   ", cx)).await);
    assert_eq!(setup_of(&s, cx, "codex").error.as_deref(), Some("nom de compte invalide : 1 à 60 caractères, sans retour à la ligne"));
}

// « réglages : renommer, se déconnecter, retirer ; un refus du harness s'affiche tel quel »
#[gpui_kit::test]
async fn reglages_renommer_deconnecter_retirer(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_setup("codex", false, cx)).await;
    let work = "travail-4k9m2x";
    assert!(run(&s, cx, |s, cx| s.rename_account("codex", work, "Atelier", cx)).await);
    let label = |st: &EngineSetup| st.accounts.as_ref().unwrap().iter().find(|a| a.account.id == work).and_then(|a| a.account.label.clone());
    assert_eq!(label(&setup_of(&s, cx, "codex")).as_deref(), Some("Atelier"));

    run(&s, cx, |s, cx| s.sign_out("codex", work, cx)).await;
    assert!(!setup_of(&s, cx, "codex").views[work].connected);

    assert!(!run(&s, cx, |s, cx| s.remove_account("codex", "default", cx)).await);
    assert_eq!(setup_of(&s, cx, "codex").error.as_deref(), Some("le compte ChatGPT principal ne se retire pas : il peut seulement se déconnecter"));
    act(&s, cx, |s, cx| s.dismiss_setup_error("codex", cx));
    assert!(run(&s, cx, |s, cx| s.remove_account("codex", work, cx)).await);
    let codex = setup_of(&s, cx, "codex");
    assert_eq!(ids(codex.accounts.as_deref().unwrap(), |a| &a.account.id), sv(&["default"]));
    assert!(!codex.views.contains_key(work));
}

// « réglages : une mise à jour est suivie jusqu'à son résultat ; à confirmer, refusée sans confirmation »
#[gpui_kit::test]
async fn reglages_mise_a_jour_suivie(cx: &mut TestAppContext) {
    let s = connected_with(cx, MockOptions { steering: Some(Default::default()), ..options(false) }).await;
    run(&s, cx, |s, cx| s.load_setup("codex", false, cx)).await;
    run(&s, cx, |s, cx| s.update_engine("codex", false, cx)).await;
    let codex = setup_of(&s, cx, "codex");
    assert!(codex.op.is_none() && codex.error.is_none());
    let update = codex.program.and_then(|p| p.update).expect("mise à jour");
    assert!(!update.updating);
    assert_eq!(update.last.as_ref().map(|l| (l.ok, l.after.clone())), Some((true, Some("0.176.0".into()))));

    let note = "Après cette mise à jour, termorcharness ne pourra plus faire tourner Claude Code sur cette machine.";
    mock(cx).patch_program("claude", |p| {
        if let Some(u) = p.update.as_mut() {
            u.target = UpdateTarget { afterwards: Afterwards::Nothing, note: Some(note.into()), confirm: true, ..u.target.clone() };
        }
    });
    run(&s, cx, |s, cx| s.load_setup("claude", true, cx)).await;
    run(&s, cx, |s, cx| s.update_engine("claude", false, cx)).await;
    assert_eq!(setup_of(&s, cx, "claude").error.as_deref(), Some(note));
    run(&s, cx, |s, cx| s.update_engine("claude", true, cx)).await;
    let claude = setup_of(&s, cx, "claude");
    assert_eq!(claude.error, None);
    assert_eq!(claude.program.and_then(|p| p.update).and_then(|u| u.last).map(|l| l.ok), Some(true));
}

// ---------- fournisseurs, serveurs MCP, places ----------

// « fournisseurs : lus une fois ; une clé ajoutée n'entre jamais dans l'état, même refusée »
#[gpui_kit::test]
async fn fournisseurs_cle_jamais_dans_l_etat(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_providers(false, cx)).await;
    assert!(read(&s, cx, |s| s.providers.instances.as_ref().unwrap().iter().any(|v| v.id == "claude-cli")));
    let key = "sk-ant-api03-store-0123456789";
    let add = |endpoint| InstanceAdd { driver: "claude".into(), label: "Clé atelier".into(), auth: AuthMethod::ApiKey, endpoint, api_key: Some(key.into()) };
    let added = run(&s, cx, |s, cx| s.add_provider_instance(add(None), cx)).await;
    assert_eq!(added.map(|v| v.id).as_deref(), Some("claude-cle-atelier"));
    assert!(read(&s, cx, |s| s.providers.op.is_none() && s.providers.action_error.is_none()));
    assert!(read(&s, cx, |s| s.providers.instances.as_ref().unwrap().iter().any(|v| v.id == "claude-cle-atelier")));
    assert!(!settings_text(&s, cx).contains(key));

    let refused = InstanceAdd { label: "x".into(), ..add(Some(ApiEndpointId::Openai)) };
    assert!(run(&s, cx, |s, cx| s.add_provider_instance(refused, cx)).await.is_none());
    assert_eq!(read(&s, cx, |s| s.providers.action_error.clone()).as_deref(), Some("Claude Code n’atteint pas ce point d’accès"));
    assert!(!settings_text(&s, cx).contains(key));
}

// « fournisseurs : un message qui citerait la clé est expurgé avant d'entrer dans l'état »
#[test]
fn fournisseurs_message_expurge() {
    assert_eq!(scrub("refusée : sk-live-0123456789 invalide", Some("  sk-live-0123456789 ")), "refusée : *** invalide");
    assert_eq!(scrub("rien à cacher", Some("abc")), "rien à cacher");
}

// « fournisseurs : désactiver, renommer, retirer ; un abonnement ajouté rafraîchit les comptes du moteur »
#[gpui_kit::test]
async fn fournisseurs_desactiver_ajouter_retirer(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_providers(false, cx)).await;
    run(&s, cx, |s, cx| s.load_setup("codex", false, cx)).await;
    let off = InstanceUpdate { instance: "codex".into(), enabled: Some(false), ..Default::default() };
    assert!(run(&s, cx, |s, cx| s.update_provider_instance(off, cx)).await);
    let availability = |s: &AgentsStore, id: &str| s.providers.instances.as_ref().unwrap().iter().find(|v| v.id == id).map(|v| v.availability.clone());
    assert_eq!(read(&s, cx, |s| availability(s, "codex")), Some(InstanceAvailability::Disabled));

    let add = InstanceAdd { driver: "codex".into(), label: "Client Nova".into(), auth: AuthMethod::Subscription, endpoint: None, api_key: None };
    let added = run(&s, cx, |s, cx| s.add_provider_instance(add, cx)).await.expect("ajoutée");
    let legacy = added.legacy_account.clone().expect("compte du moteur");
    assert!(ids(setup_of(&s, cx, "codex").accounts.as_deref().unwrap(), |a| &a.account.id).contains(&legacy));

    assert!(!run(&s, cx, |s, cx| s.remove_provider_instance("codex", cx)).await);
    assert_eq!(read(&s, cx, |s| s.providers.action_error.clone()).as_deref(), Some("l’instance par défaut de Codex ne se retire pas : désactive-la"));
    act(&s, cx, |s, cx| s.dismiss_providers_error(cx));
    assert!(run(&s, cx, |s, cx| s.remove_provider_instance(&added.id, cx)).await);
    assert_eq!(read(&s, cx, |s| availability(s, &added.id)), None);
}

// « fournisseurs : un compte ajouté depuis la page du moteur apparaît dans la liste des fournisseurs »
#[gpui_kit::test]
async fn fournisseurs_compte_ajoute_depuis_le_moteur(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_providers(false, cx)).await;
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    let before = read(&s, cx, |s| s.providers.instances.as_ref().unwrap().len());
    assert!(run(&s, cx, |s, cx| s.add_account("claude", "Client Nova", cx)).await);
    let last = setup_of(&s, cx, "claude").accounts.unwrap().last().unwrap().account.id.clone();
    run(&s, cx, |s, cx| s.cancel_sign_in("claude", &last, cx)).await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.providers.instances.as_ref().unwrap().len()), before + 1);
}

#[gpui_kit::test]
async fn mcp_projets_ajoutes_sans_session_et_reponse_tardive(cx: &mut TestAppContext) {
    // Transport sans catalogue de démonstration ; les appels restent en mémoire.
    struct Machine(MockHarness);
    impl HarnessTransport for Machine {
        fn call(&self, method: &str, params: serde_json::Value) -> HarnessFuture<serde_json::Value> {
            self.0.call(method, params)
        }
        fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
            self.0.subscribe(sink)
        }
        fn is_real(&self) -> bool {
            true
        }
    }

    const METHOD: &str = "harness_mcp_servers";
    let s = fresh(cx);
    let m = mock(cx);
    install(cx, Machine(m.clone()));
    run(&s, cx, |s, cx| s.load_mcp(false, cx)).await;
    run(&s, cx, |s, cx| s.load_mcp(false, cx)).await;
    assert_eq!(m.calls_to(METHOD), [serde_json::json!({"folders": []})]);

    let (release, wait) = futures::channel::oneshot::channel::<()>();
    let wait = wait.shared();
    m.set_override(METHOD, Some(Arc::new(move |_, _| {
        let wait = wait.clone();
        async move {
            wait.await.expect("débloqué");
            Err("réponse dépassée".into())
        }.boxed()
    })));
    let delayed = act(&s, cx, |s, cx| {
        s.add_project("/Users/dev/Été", cx);
        s.load_mcp(false, cx)
    });
    m.set_override(METHOD, None);
    assert_eq!(m.calls_to(METHOD)[1]["folders"], serde_json::json!(["/Users/dev/Été"]));
    act(&s, cx, |s, cx| {
        s.add_project("/Users/dev/Été/", cx);
        s.add_project("C:/Projets/inser", cx);
    });
    run(&s, cx, |s, cx| s.load_mcp(false, cx)).await;
    assert_eq!(m.calls_to(METHOD)[2]["folders"], serde_json::json!(["C:/Projets/inser", "/Users/dev/Été"]));
    release.send(()).expect("lecture en attente");
    done(&s, cx, delayed).await;
    assert!(read(&s, cx, |s| s.mcp.settings.is_some() && s.mcp.error.is_none() && !s.mcp.loading));
    act(&s, cx, |s, cx| s.forget_project(Some("/Users/dev/Été"), cx));
    run(&s, cx, |s, cx| s.load_mcp(false, cx)).await;
    assert_eq!(m.calls_to(METHOD)[3]["folders"], serde_json::json!(["C:/Projets/inser"]));
}

// « MCP : serveurs et projets des dépôts connus ; ajouter, couper, tester, retirer ; refus tel quel »
#[gpui_kit::test]
async fn mcp_ajouter_couper_tester_retirer(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    run(&s, cx, |s, cx| s.load_mcp(false, cx)).await;
    let names = |s: &AgentsStore| ids(&s.mcp.settings.as_ref().unwrap().servers, |x| &x.name);
    assert_eq!(read(&s, cx, names), sv(&["docs", "fetch", "github"]));
    assert_eq!(
        read(&s, cx, |s| s.mcp.settings.as_ref().unwrap().projects.iter().map(|p| p.state).collect::<Vec<_>>()),
        [TrustState::Changed, TrustState::Trusted]
    );

    let linear = McpServerConfig { kind: Some("sse".into()), url: Some("https://mcp.linear.app/sse".into()), ..Default::default() };
    assert!(run(&s, cx, |s, cx| s.add_mcp_server("linear", linear, cx)).await);
    assert_eq!(read(&s, cx, names), sv(&["docs", "fetch", "github", "linear"]));
    let npx = McpServerConfig { command: Some("npx".into()), ..Default::default() };
    assert!(!run(&s, cx, |s, cx| s.add_mcp_server("linear", npx, cx)).await);
    assert_eq!(read(&s, cx, |s| s.mcp.action_error.clone()).as_deref(), Some("serveurs MCP : un serveur linear existe déjà"));
    act(&s, cx, |s, cx| s.dismiss_mcp_error(cx));

    let probing = act(&s, cx, |s, cx| s.probe_mcp_server("github", cx));
    assert_eq!(read(&s, cx, |s| s.mcp.probes.get("github").cloned()), Some(ProbeSlot::Running));
    done(&s, cx, probing).await;
    match read(&s, cx, |s| s.mcp.probes.get("github").cloned()) {
        Some(ProbeSlot::Done(probe)) => assert_eq!(probe.tools.len(), 3),
        other => panic!("test du serveur : {other:?}"),
    }

    assert!(run(&s, cx, |s, cx| s.enable_mcp_server("github", false, cx)).await);
    assert!(read(&s, cx, |s| s.mcp.settings.as_ref().unwrap().servers.iter().find(|x| x.name == "github").unwrap().disabled));
    assert!(read(&s, cx, |s| !s.mcp.probes.contains_key("github")));

    assert!(run(&s, cx, |s, cx| s.remove_mcp_server("linear", cx)).await);
    assert!(!read(&s, cx, names).iter().any(|i| i == "linear"));
}

// « places : lues, limite enregistrée (la dernière demandée gagne), refus par moteur »
#[gpui_kit::test]
async fn places_limite_et_refus(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    run(&s, cx, |s, cx| s.load_places(false, cx)).await;
    let limit = |s: &AgentsStore, engine: &str| s.places.view.as_ref().unwrap().engines.iter().find(|e| e.engine == engine).map(|e| e.limit);
    assert_eq!(read(&s, cx, |s| limit(s, "claude")), Some(Some(3)));

    let first = act(&s, cx, |s, cx| s.set_engine_limit("codex", Some(2), cx));
    let second = act(&s, cx, |s, cx| s.set_engine_limit("codex", Some(4), cx));
    assert_eq!(read(&s, cx, |s| s.places.saving.get("codex").copied()), Some(Some(4)));
    done(&s, cx, first).await;
    done(&s, cx, second).await;
    assert_eq!(read(&s, cx, |s| limit(s, "codex")), Some(Some(4)));
    assert!(read(&s, cx, |s| s.places.saving.is_empty()));

    assert!(!run(&s, cx, |s, cx| s.set_engine_limit("codex", Some(12), cx)).await);
    assert_eq!(read(&s, cx, |s| s.places.action_errors.get("codex").cloned()).as_deref(), Some("une limite de places va de 1 à 8, ou sans limite : pas 12"));
    assert_eq!(read(&s, cx, |s| limit(s, "codex")), Some(Some(4)));
    assert!(run(&s, cx, |s, cx| s.set_engine_limit("codex", None, cx)).await);
    assert!(read(&s, cx, |s| !s.places.action_errors.contains_key("codex")));
    assert_eq!(read(&s, cx, |s| limit(s, "codex")), Some(None));
}

// ---------- drapeaux, point d'accès, budget partagé, confiance ----------

// « drapeaux : lus une fois ; un drapeau réglable s'écrit, un verrouillé est refusé tel quel »
#[gpui_kit::test]
async fn drapeaux_reglable_et_verrouille(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_flags(false, cx)).await;
    let flag = |s: &AgentsStore, name: &str| s.flags.flags.as_ref().unwrap().iter().find(|f| f.name == name).cloned();
    assert_eq!(read(&s, cx, |s| s.flags.flags.as_ref().map(Vec::len)), Some(39));
    assert!(run(&s, cx, |s, cx| s.set_flag("schedules", Some(true), cx)).await);
    assert_eq!(read(&s, cx, |s| flag(s, "schedules").map(|f| (f.on, f.next))), Some((false, true)));
    assert_eq!(read(&s, cx, |s| s.flags.saving.clone()), None);
    assert!(!run(&s, cx, |s, cx| s.set_flag("engine.sandbox", Some(false), cx)).await);
    assert!(read(&s, cx, |s| s.flags.action_error.clone()).unwrap_or_default().contains("le flag engine.sandbox ne se règle pas depuis la fenêtre"));
    act(&s, cx, |s, cx| s.dismiss_flags_error(cx));
    assert!(run(&s, cx, |s, cx| s.set_flag("schedules", None, cx)).await);
    assert_eq!(read(&s, cx, |s| flag(s, "schedules").map(|f| f.next)), Some(false));
}

// « point d'accès : proposé une fois le drapeau allumé ; la clé n'entre jamais dans l'état »
#[gpui_kit::test]
async fn point_d_acces_cle_jamais_dans_l_etat(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    run(&s, cx, |s, cx| s.load_providers(false, cx)).await;
    let key = "sk-compat-store-0123456789";
    let add = |url: &str| EndpointAdd { label: "Passerelle".into(), base_url: url.into(), models: None, api_key: key.into() };
    assert!(run(&s, cx, |s, cx| s.add_provider_endpoint(add("https://llm.exemple.dev/v1"), cx)).await.is_none());
    assert_eq!(
        read(&s, cx, |s| s.providers.action_error.clone()).as_deref(),
        Some("instance déclarative : le drapeau providers.declarative est coupé sur cette machine")
    );
    act(&s, cx, |s, cx| s.dismiss_providers_error(cx));

    run(&s, cx, |s, cx| s.load_flags(false, cx)).await;
    assert!(run(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(true), cx)).await);
    let added = run(&s, cx, |s, cx| s.add_provider_endpoint(add("https://llm.exemple.dev/v1"), cx)).await.expect("ajoutée");
    assert_eq!(added.id, "openai-compatible-passerelle");
    assert!(read(&s, cx, |s| s.providers.instances.as_ref().unwrap().iter().any(|v| v.id == added.id)));
    assert!(run(&s, cx, |s, cx| s.add_provider_endpoint(add("http://llm.exemple.dev"), cx)).await.is_none());
    assert!(read(&s, cx, |s| s.providers.action_error.clone()).unwrap_or_default().contains("baseUrl en http:// refusée"));
    assert!(!settings_text(&s, cx).contains(key));
}

/// Le budget partagé n'est appelé que sur annonce explicite (AC-5.1) : le mock, sans
/// inventaire, reçoit celui d'un harness qui l'annonce, avec ce que ces parcours appellent.
fn announce_budget(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, _| {
        s.harness_methods = Some(
            ["harness_budget_pool", "harness_budget_set", "harness_send", "harness_resume", "harness_journal", "harness_transcript"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
    });
}

// « budget partagé : refus du harness tel quel quand le drapeau est coupé »
#[gpui_kit::test]
async fn budget_refus_drapeau_coupe(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let t = new_task(&s, cx, PermissionMode::Plan);
    let id = done(&s, cx, t).await.expect("démarrée");
    announce_budget(&s, cx);
    run(&s, cx, |s, cx| s.load_budget(&id, false, cx)).await;
    let slot = read(&s, cx, |s| s.budgets[&id].clone());
    assert!(slot.pool.is_none() && !slot.loading);
    assert_eq!(slot.error.as_deref(), Some("Le flag orchestration.pool est désactivé"));
}

// « budget partagé : plafonds enregistrés, refus en ligne, consommation suivie par poolChanged »
#[gpui_kit::test]
async fn budget_plafonds_et_consommation(cx: &mut TestAppContext) {
    let s = connected_with(cx, MockOptions { flags_env: Some("orchestration.pool=on".into()), ..options(false) }).await;
    let t = new_task(&s, cx, PermissionMode::Auto);
    let id = done(&s, cx, t).await.expect("démarrée");
    announce_budget(&s, cx);
    run(&s, cx, |s, cx| s.load_budget(&id, false, cx)).await;
    let pool = |s: &AgentsStore| s.budgets[&id].pool.clone().expect("budget lu");
    let used = read(&s, cx, pool).known_tokens;
    assert!(used > 0);

    assert!(!run(&s, cx, |s, cx| s.set_budget(&id, Some(0), None, cx)).await);
    assert_eq!(read(&s, cx, |s| s.budgets[&id].action_error.clone()).as_deref(), Some("budget en jetons : un entier positif"));
    act(&s, cx, |s, cx| s.dismiss_budget_error(&id, cx));
    assert!(run(&s, cx, |s, cx| s.set_budget(&id, Some(1_000_000), None, cx)).await);
    assert_eq!(read(&s, cx, |s| (pool(s).tokens, pool(s).usd)), (Some(1_000_000), None));
    assert!(read(&s, cx, |s| !s.budgets[&id].saving && s.budgets[&id].action_error.is_none()));

    // Un nouveau tour consomme : le budget affiché suit sans relecture demandée.
    run(&s, cx, |s, cx| s.send(&id, "Encore un tour.".into(), None, None, cx)).await;
    assert!(read(&s, cx, pool).known_tokens > used);

    assert!(run(&s, cx, |s, cx| s.set_budget(&id, None, None, cx)).await);
    assert_eq!(read(&s, cx, |s| (pool(s).tokens, pool(s).usd)), (None, None));
}

// « confiance : décisions lues ; lire puis approuver un dossier ; MCP suit la même décision »
#[gpui_kit::test]
async fn confiance_lire_puis_approuver(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    run(&s, cx, |s, cx| s.load_trust(false, cx)).await;
    run(&s, cx, |s, cx| s.load_mcp(false, cx)).await;
    assert_eq!(
        read(&s, cx, |s| s.trust.projects.as_ref().unwrap().iter().map(|p| p.state).collect::<Vec<_>>()),
        [TrustState::Trusted, TrustState::Changed, TrustState::Nothing]
    );
    let inser = "C:\\Projets\\inser";
    let read_trust = run(&s, cx, |s, cx| s.read_project_trust(inser, cx)).await.expect("lu");
    assert_eq!(read_trust.state, TrustState::Changed);
    assert_eq!(read(&s, cx, |s| s.trust.reading.as_ref().map(|r| r.project.clone())).as_deref(), Some(inser));
    assert!(!run(&s, cx, |s, cx| s.trust_project(inser, vec!["0".repeat(64)], cx)).await);
    assert_eq!(
        read(&s, cx, |s| s.trust.action_error.clone()).as_deref(),
        Some("confiance du projet : les déclarations du projet ont changé depuis leur lecture : relis-les avant de décider")
    );
    act(&s, cx, |s, cx| s.dismiss_trust_error(cx));

    let digests: Vec<String> = read_trust.declarations.iter().map(|d| d.sha256.clone()).collect();
    assert!(run(&s, cx, |s, cx| s.trust_project(inser, digests, cx)).await);
    assert_eq!(read(&s, cx, |s| s.trust.reading.as_ref().map(|r| r.state)), Some(TrustState::Trusted));
    assert_eq!(read(&s, cx, |s| s.trust.projects.as_ref().unwrap()[0].clone()).project, inser);
    assert_eq!(read(&s, cx, |s| s.trust.projects.as_ref().unwrap()[0].state), TrustState::Trusted);
    assert_eq!(
        read(&s, cx, |s| s.mcp.settings.as_ref().unwrap().projects.iter().find(|p| p.project == inser).map(|p| p.state)),
        Some(TrustState::Trusted)
    );
    act(&s, cx, |s, cx| s.clear_project_read(cx));
    assert!(read(&s, cx, |s| s.trust.reading.is_none()));

    assert!(run(&s, cx, |s, cx| s.read_project_trust("relatif", cx)).await.is_none());
    assert_eq!(read(&s, cx, |s| s.trust.action_error.clone()).as_deref(), Some("le dossier doit être un chemin absolu : relatif"));
}

// « confiance : la retirer enlève le projet, ferme ses sessions et met « Serveurs MCP » à jour »
#[gpui_kit::test]
async fn confiance_la_retirer(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    run(&s, cx, |s, cx| s.load_trust(false, cx)).await;
    run(&s, cx, |s, cx| s.load_mcp(false, cx)).await;
    let inser = "C:\\Projets\\inser";
    assert!(run(&s, cx, |s, cx| s.distrust_project(inser, cx)).await);
    assert!(read(&s, cx, |s| s.trust.projects.as_ref().unwrap().iter().all(|p| p.project != inser)));
    assert!(read(&s, cx, |s| s.trust.op.is_none()));
    let states: Vec<TaskState> = read(&s, cx, |s| s.tasks.values().filter(|t| t.repo == "C:/Projets/inser").map(|t| t.state).collect());
    assert!(!states.is_empty());
    assert!(states.iter().all(|st| *st == TaskState::Closed));
    assert_eq!(
        read(&s, cx, |s| s.mcp.settings.as_ref().unwrap().projects.iter().find(|p| p.project == inser).map(|p| p.state)),
        Some(TrustState::Undecided)
    );
}

// ---------- modules expérimentaux ----------

/// Un mock instantané avec démo, les trois modules allumés (ou non), et le store connecté dessus.
async fn with_modules(cx: &mut TestAppContext, on: bool) -> Entity<AgentsStore> {
    let flags = if on {
        BTreeMap::from([("quota.fallback".to_string(), true), ("schedules".to_string(), true), ("secrets.broker".to_string(), true)])
    } else {
        BTreeMap::new()
    };
    connected_with(cx, MockOptions { flags_file: Some(flags), ..options(true) }).await
}

// « modules : un drapeau coupé est un refus de lecture tel quel ; « Réessayer » relit »
#[gpui_kit::test]
async fn modules_drapeau_coupe(cx: &mut TestAppContext) {
    let s = with_modules(cx, false).await;
    run(&s, cx, |s, cx| s.load_fallbacks(false, cx)).await;
    assert!(read(&s, cx, |s| s.fallbacks.view.is_none() && !s.fallbacks.loading));
    assert!(read(&s, cx, |s| s.fallbacks.error.clone()).unwrap_or_default().contains("Active le flag quota.fallback"));
    run(&s, cx, |s, cx| s.load_schedules(false, cx)).await;
    assert!(read(&s, cx, |s| s.schedules.error.clone()).unwrap_or_default().contains("Active le flag schedules"));
    run(&s, cx, |s, cx| s.load_secrets(false, cx)).await;
    assert!(read(&s, cx, |s| s.secrets.error.clone()).unwrap_or_default().contains("Active le flag secrets.broker"));
    // Lu une fois : sans `force`, rien n'est redemandé.
    let m = mock(cx);
    m.clear_calls();
    run(&s, cx, |s, cx| s.load_secrets(false, cx)).await;
    assert!(m.calls_to("harness_secret_identities").is_empty());
    assert!(read(&s, cx, |s| s.secrets.error.clone()).unwrap_or_default().contains("secrets.broker"));
}

// « relais de quota : lu, remplacé, refus du harness gardé tel quel jusqu'à « Masquer » »
#[gpui_kit::test]
async fn relais_de_quota(cx: &mut TestAppContext) {
    let s = with_modules(cx, true).await;
    run(&s, cx, |s, cx| s.load_fallbacks(false, cx)).await;
    let policy = |s: &AgentsStore| s.fallbacks.view.as_ref().unwrap().fallbacks.clone();
    assert_eq!(read(&s, cx, policy).get("claude").cloned(), Some(sv(&["claude-client-atelier-7p2x9d", "codex"])));
    let mut next = read(&s, cx, policy);
    next.insert("codex-cli".into(), sv(&["codex"]));
    assert!(run(&s, cx, |s, cx| s.save_fallbacks(next.clone(), "codex-cli", cx)).await);
    assert_eq!(read(&s, cx, policy).get("codex-cli").cloned(), Some(sv(&["codex"])));
    assert!(read(&s, cx, |s| s.fallbacks.op.is_none() && s.fallbacks.action_error.is_none()));

    let mut bad = next.clone();
    bad.insert("codex".into(), sv(&["codex"]));
    assert!(!run(&s, cx, |s, cx| s.save_fallbacks(bad, "codex", cx)).await);
    assert_eq!(read(&s, cx, |s| s.fallbacks.action_error.clone()).as_deref(), Some("codex ne peut pas se secourir lui-même"));
    assert!(!read(&s, cx, policy).contains_key("codex"));
    act(&s, cx, |s, cx| s.dismiss_fallbacks_error(cx));
    assert!(read(&s, cx, |s| s.fallbacks.action_error.is_none()));
}

// « secrets : une valeur envoyée n'entre jamais dans l'état, ni acceptée ni refusée »
#[gpui_kit::test]
async fn secrets_valeur_jamais_dans_l_etat(cx: &mut TestAppContext) {
    let s = with_modules(cx, true).await;
    run(&s, cx, |s, cx| s.load_secrets(false, cx)).await;
    let identities = |s: &AgentsStore| s.secrets.view.as_ref().unwrap().identities.iter().map(|i| (i.entry.name.clone(), i.stored)).collect::<Vec<_>>();
    assert_eq!(read(&s, cx, identities), [("gh".to_string(), true), ("corp-api".to_string(), false)]);
    let value = "corp-0123456789-secret";
    assert!(run(&s, cx, |s, cx| s.set_secret_value("corp-api", value.into(), cx)).await);
    assert!(read(&s, cx, identities)[1].1);
    assert!(read(&s, cx, |s| s.secrets.op.is_none() && s.secrets.action_error.is_none()));
    assert!(!settings_text(&s, cx).contains(value));

    assert!(!run(&s, cx, |s, cx| s.set_secret_value("inconnue", value.into(), cx)).await);
    assert_eq!(
        read(&s, cx, |s| s.secrets.action_error.clone()).as_deref(),
        Some("identité inconnue non déclarée dans secret-identities.json (déclarées : gh, corp-api)")
    );
    assert!(!run(&s, cx, |s, cx| s.set_secret_value("gh", " espaces-autour ".into(), cx)).await);
    assert_eq!(
        read(&s, cx, |s| s.secrets.action_error.clone()).as_deref(),
        Some("valeur de gh : espaces au début ou à la fin, refusée plutôt que retouchée")
    );
    let text = settings_text(&s, cx);
    assert!(!text.contains(value) && !text.contains("espaces-autour"));

    assert!(run(&s, cx, |s, cx| s.remove_secret_value("gh", cx)).await);
    assert!(!read(&s, cx, identities)[0].1);
    // Une identité retirée de la déclaration perd sa valeur.
    let kept: Vec<SecretIdentityEntry> =
        read(&s, cx, |s| s.secrets.view.as_ref().unwrap().identities.iter().map(|i| i.entry.clone()).filter(|e| e.name != "corp-api").collect());
    assert!(run(&s, cx, |s, cx| s.save_secret_identities(kept, "corp-api", cx)).await);
    assert_eq!(read(&s, cx, identities).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), sv(&["gh"]));
}

// « secrets : un refus qui citerait la valeur est expurgé avant d'entrer dans l'état »
#[gpui_kit::test]
async fn secrets_refus_expurge(cx: &mut TestAppContext) {
    let s = with_modules(cx, true).await;
    run(&s, cx, |s, cx| s.load_secrets(false, cx)).await;
    let value = "fuite-0123456789";
    // Un client fautif : le vrai harness ne cite jamais la valeur.
    mock(cx).set_override(
        "harness_secret_value_set",
        Some(Arc::new(|params, _m: &MockHarness| {
            let v = params["value"].as_str().unwrap_or_default().to_string();
            futures::future::ready(Err(format!("refusée : {v} ne convient pas"))).boxed()
        })),
    );
    assert!(!run(&s, cx, |s, cx| s.set_secret_value("gh", value.into(), cx)).await);
    assert_eq!(read(&s, cx, |s| s.secrets.action_error.clone()).as_deref(), Some("refusée : *** ne convient pas"));
    assert!(!settings_text(&s, cx).contains(value));
}

// « planifications : lues, ajoutée, suspendue ; une approuvée refuse un autre changement »
#[gpui_kit::test]
async fn planifications(cx: &mut TestAppContext) {
    let s = with_modules(cx, true).await;
    run(&s, cx, |s, cx| s.load_schedules(false, cx)).await;
    let entries: Vec<ScheduleEntry> = read(&s, cx, |s| s.schedules.view.as_ref().unwrap().schedules.iter().map(|v| v.entry.clone()).collect());
    assert_eq!(ids(&entries, |e| &e.id), sv(&["revue-nocturne", "veille-dependances", "tests-instables", "point-hebdo"]));
    let doc = ScheduleEntry {
        id: "doc".into(),
        enabled: true,
        rule: ScheduleRule { every_minutes: Some(60), ..Default::default() },
        project: "C:\\Projets\\inser".into(),
        prompt: "Doc".into(),
        engine: "claude".into(),
        instance: None,
        mode: "plan".into(),
        model: None,
        effort: None,
        approval: None,
    };
    let mut with_doc = entries.clone();
    with_doc.push(doc);
    assert!(run(&s, cx, |s, cx| s.save_schedules(with_doc, "", cx)).await);
    let fifth = |s: &AgentsStore| s.schedules.view.as_ref().unwrap().schedules[4].clone();
    assert_eq!(read(&s, cx, fifth).entry.id, "doc");
    assert!(read(&s, cx, fifth).run.is_none());
    run(&s, cx, |s, cx| s.load_schedules(true, cx)).await;
    assert!(read(&s, cx, fifth).run.is_some());

    let approved: Vec<ScheduleEntry> =
        entries.iter().map(|e| if e.id == "point-hebdo" { ScheduleEntry { mode: "ask".into(), ..e.clone() } } else { e.clone() }).collect();
    assert!(!run(&s, cx, |s, cx| s.save_schedules(approved, "point-hebdo", cx)).await);
    assert!(read(&s, cx, |s| s.schedules.action_error.clone()).unwrap_or_default().contains("Une planification approuvée peut être activée, suspendue ou supprimée."));
    assert_eq!(read(&s, cx, |s| s.schedules.view.as_ref().unwrap().schedules.len()), 5);
}

// ---------- Grok : des comptes, pas de programme, connexion par code ----------

const GROK_SIGN_IN: &str = "Sign in to Grok with a device code or reconnect the official CLI";

/// Grok tel qu'orcharness 0.5.4 le sert : login du CLI connecté ou non, compte principal jamais
/// connecté, aucun programme, catalogue refusé à qui ne nomme pas d'instance.
fn grok(s: &Entity<AgentsStore>, cx: &mut TestAppContext, cli_connected: bool) -> MockHarness {
    let m = mock(cx);
    type Reply = Arc<dyn Fn(&serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync>;
    let answer = |method: &'static str, reply: Reply| {
        m.set_override(
            method,
            Some(Arc::new(move |params, m: &MockHarness| {
                let asked = params.get("engine").or_else(|| params.get("provider")).and_then(|v| v.as_str()) == Some("grok");
                if asked { futures::future::ready(reply(&params)).boxed() } else { m.real_call(method, params) }
            })),
        );
    };
    answer("harness_engine_maintenance", Arc::new(|_| Err("Grok has no program orcharness reads".into())));
    answer("harness_engine_accounts", Arc::new(|_| Ok(serde_json::json!([
        { "id": "cli", "label": null, "createdAtMs": null, "error": null, "borrowed": true },
        { "id": "default", "label": null, "createdAtMs": null, "error": null, "borrowed": false }
    ]))));
    answer("harness_account", Arc::new(move |p| {
        let account = p["account"].as_str().unwrap_or("default");
        Ok(serde_json::json!({
            "provider": "grok", "account": account, "borrowed": account == "cli", "connected": account == "cli" && cli_connected,
            "live": false, "windows": [], "runtime": { "state": "ready", "expected": "" }
        }))
    }));
    answer("harness_models", Arc::new(move |p| match p["instance"].as_str() {
        Some("grok") if cli_connected => Ok(serde_json::json!([
            { "id": "grok-4.7", "name": "grok-4.7", "description": "Grok subscription", "efforts": [], "defaultEffort": null, "fast": null, "modes": ["plan", "auto", "full"] }
        ])),
        _ => Err(GROK_SIGN_IN.into()),
    }));
    let engine: EngineDescriptor = serde_json::from_value(serde_json::json!({
        "id": "grok", "name": "Grok", "logo": "grok", "provider": "grok", "providerName": "Grok", "accounts": true,
        "modeNames": {}, "trial": false, "isolation": "kernel", "apiEndpoints": [], "loginMethods": ["device"]
    }))
    .unwrap();
    act(s, cx, |s, _| s.engines.push(engine));
    m
}

// « Grok : sans programme ce n'est pas une panne, et le login du CLI suffit »
#[gpui_kit::test]
async fn grok_sans_programme_sur_le_login_du_cli(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = grok(&s, cx, true);
    run(&s, cx, |s, cx| s.load_setup("grok", false, cx)).await;
    let setup = setup_of(&s, cx, "grok");
    assert!(setup.no_program && setup.program.is_none() && setup.program_error.is_none());
    let status = read(&s, cx, |s| crate::settings::setup::engine_status(s.engines.last().unwrap().into(), s.setup.get("grok"), None));
    assert_eq!((status.dot, status.label.as_str()), (crate::settings::setup::StatusDot::Ok, "CLI sign-in"));

    run(&s, cx, |s, cx| s.load_models("grok", false, None, cx)).await;
    assert_eq!(read(&s, cx, |s| ids(&s.models["grok"], |x| &x.id)), sv(&["grok-4.7"]));
    assert_eq!(read(&s, cx, |s| s.model_errors.get("grok").cloned()), None);

    // Déjà lu : pas de nouvel appel sans `force`.
    m.clear_calls();
    run(&s, cx, |s, cx| s.load_setup("grok", false, cx)).await;
    assert!(m.calls().is_empty());
}

// « Grok : la connexion demande un code, montré avec son lien ; le catalogue refusé se relit après »
#[gpui_kit::test]
async fn grok_connexion_par_code(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = grok(&s, cx, false);
    run(&s, cx, |s, cx| s.load_setup("grok", false, cx)).await;
    let status = read(&s, cx, |s| crate::settings::setup::engine_status(s.engines.last().unwrap().into(), s.setup.get("grok"), None));
    assert_eq!(status.dot, crate::settings::setup::StatusDot::Warn, "aucun compte ne sert");
    run(&s, cx, |s, cx| s.load_models("grok", false, None, cx)).await;
    assert_eq!(read(&s, cx, |s| s.model_errors.get("grok").cloned()).as_deref(), Some(GROK_SIGN_IN));

    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    let rx = Arc::new(parking_lot::Mutex::new(Some(rx)));
    m.set_override(
        "harness_login",
        Some(Arc::new(move |_, _: &MockHarness| {
            let rx = rx.lock().take();
            async move {
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
                Ok(serde_json::json!("connected"))
            }
            .boxed()
        })),
    );
    let page = "https://accounts.x.ai/oauth2/device";
    m.set_override("harness_login_url", Some(Arc::new(move |_, _: &MockHarness| futures::future::ready(Ok(serde_json::json!(page))).boxed())));
    m.set_override(
        "harness_login_device_code",
        Some(Arc::new(move |_, _: &MockHarness| futures::future::ready(Ok(serde_json::json!({ "url": page, "code": "ABCD-1234" }))).boxed())),
    );
    let signing = act(&s, cx, |s, cx| s.sign_in("grok", "default", cx));
    until(&s, cx, |s| matches!(s.setup["grok"].op, Some(EngineOp::Login { url: Some(_), .. })));
    assert_eq!(
        setup_of(&s, cx, "grok").op,
        Some(EngineOp::Login { account: "default".into(), url: Some(page.into()), code: Some("ABCD-1234".into()) })
    );
    assert_eq!(m.calls_to("harness_login")[0]["loginMethod"], "device");

    m.clear_calls();
    tx.send(()).unwrap();
    done(&s, cx, signing).await;
    until(&s, cx, |s| !s.rt.loading_models.contains("grok"));
    assert!(setup_of(&s, cx, "grok").op.is_none());
    assert_eq!(m.calls_to("harness_models").len(), 1);
}

// ---------- lectures de compte partagées par les réglages et les compteurs ----------

/// Une méthode du mock retenue appel par appel, dans l'ordre d'arrivée. Compte aussi les
/// appels simultanés par fournisseur, et peut refuser chaque réponse relâchée.
#[derive(Clone, Default)]
struct Gate {
    waiting: Arc<parking_lot::Mutex<std::collections::VecDeque<futures::channel::oneshot::Sender<()>>>>,
    running: Arc<parking_lot::Mutex<BTreeMap<String, usize>>>,
    most: Arc<parking_lot::Mutex<BTreeMap<String, usize>>>,
    refuse: Arc<parking_lot::Mutex<Option<String>>>,
}

impl Gate {
    fn on(m: &MockHarness, method: &'static str) -> Gate {
        let gate = Gate::default();
        let g = gate.clone();
        m.set_override(
            method,
            Some(Arc::new(move |params: serde_json::Value, m: &MockHarness| {
                let (tx, rx) = futures::channel::oneshot::channel();
                g.waiting.lock().push_back(tx);
                let provider = params["provider"].as_str().unwrap_or_default().to_string();
                let now = {
                    let mut running = g.running.lock();
                    let n = running.entry(provider.clone()).or_default();
                    *n += 1;
                    *n
                };
                let most = g.most.clone();
                most.lock().entry(provider.clone()).and_modify(|x| *x = (*x).max(now)).or_insert(now);
                let real = m.real_call(method, params);
                let g = g.clone();
                async move {
                    let _ = rx.await;
                    let out = real.await;
                    *g.running.lock().entry(provider).or_default() -= 1;
                    match g.refuse.lock().clone() {
                        Some(e) => Err(e),
                        None => out,
                    }
                }
                .boxed()
            })),
        );
        gate
    }

    fn pending(&self) -> usize {
        self.waiting.lock().len()
    }

    /// Relâche le plus ancien appel retenu ; `false` s'il n'y en a pas.
    fn release_one(&self) -> bool {
        let next = self.waiting.lock().pop_front();
        next.map(|tx| tx.send(())).is_some()
    }

    /// Relâche tout jusqu'à ce que plus rien n'attende, les appels suivants compris.
    fn drain(&self, store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
        for _ in 0..100 {
            settle(store, cx);
            if self.pending() == 0 {
                return;
            }
            while self.release_one() {}
        }
        panic!("des appels restent retenus");
    }

    fn most(&self) -> BTreeMap<String, usize> {
        self.most.lock().clone()
    }
}

/// Les comptes lus (`harness_account`), sous la clé de leur compteur, dans l'ordre des appels.
fn account_reads(m: &MockHarness) -> Vec<String> {
    m.calls_to("harness_account")
        .iter()
        .map(|p| {
            let target = crate::usage::UsageTarget {
                provider: p["provider"].as_str().unwrap_or_default().to_string(),
                account: p["account"].as_str().map(str::to_string),
                instance: p["instance"].as_str().map(str::to_string),
            };
            crate::usage::usage_key(&target)
        })
        .collect()
}

fn claude_keys(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Vec<String> {
    read(s, cx, |s| {
        crate::usage::meters_of(s.settings_engines(), &s.meter_accounts).into_iter().filter(|m| m.engine == "claude").map(|m| m.key).collect()
    })
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

// « démarrage : les compteurs et les réglages des moteurs proposés partagent chaque lecture de
// compte ; jamais deux lectures à la fois chez un fournisseur, jamais deux fois le même compte »
#[gpui_kit::test]
async fn demarrage_compteurs_et_reglages_sans_doublon(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options(false));
    let m = mock(cx);
    let gate = Gate::on(&m, "harness_account");
    let connecting = act(&s, cx, |s, cx| s.connect(cx));
    settle(&s, cx);
    // Les compteurs ont commencé leurs lectures (retenues) ; la nouvelle session ouvre maintenant
    // les réglages de chaque moteur proposé, comme QuickStart.
    assert!(gate.pending() > 0, "les compteurs lisent déjà");
    act(&s, cx, |s, cx| {
        let offered: Vec<String> = s.settings_engines().iter().filter(|e| !e.is_api()).map(|e| e.id.clone()).collect();
        for id in offered {
            s.load_setup(&id, false, cx).detach();
        }
    });
    gate.drain(&s, cx);
    connecting.await;
    gate.drain(&s, cx);

    let meters: Vec<String> = read(&s, cx, |s| {
        crate::usage::meters_of(s.settings_engines(), &s.meter_accounts).into_iter().map(|m| m.key).collect()
    });
    // Les fournisseurs à comptes (Claude, ChatGPT pour Codex) ; OpenCode se lit à part.
    let providers: Vec<String> = meters.iter().filter_map(|k| k.split('|').next()).map(str::to_string).collect();
    let reads: Vec<String> = account_reads(&m).into_iter().filter(|k| providers.iter().any(|p| k.starts_with(&format!("{p}|")))).collect();
    assert!(meters.len() >= 4, "deux comptes par moteur : {meters:?}");
    assert_eq!(sorted(reads), sorted(meters.clone()), "un appel par compte, ni plus ni moins");
    assert!(gate.most().values().all(|n| *n == 1), "une lecture à la fois par fournisseur : {:?}", gate.most());

    // Les deux côtés ont la même réponse : le compteur et la page du moteur.
    let claude = setup_of(&s, cx, "claude");
    assert!(!claude.loading);
    assert_eq!(claude.views.get("default").map(|v| v.connected), Some(true));
    assert_eq!(claude.views.get("client-atelier-7p2x9d").map(|v| v.connected), Some(false));
    for key in &meters {
        let slot = read(&s, cx, |s| s.usage[key].clone());
        assert!(slot.view.is_some() && !slot.loading && slot.error.is_none(), "{key}");
    }
    assert!(read(&s, cx, |s| s.rt.usage_reads.is_empty() && s.rt.usage_chains.is_empty() && s.rt.loading_setup.is_empty()));
}

// « réglages d'abord : les compteurs rejoignent la lecture en vol, et attendent sa réponse »
#[gpui_kit::test]
async fn compteurs_rejoignent_la_lecture_des_reglages(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    act(&s, cx, |s, _| s.usage.clear());
    let gate = Gate::on(&m, "harness_account");
    m.clear_calls();
    act(&s, cx, |s, cx| s.load_setup("claude", false, cx).detach());
    settle(&s, cx);
    assert_eq!(gate.pending(), 1, "le premier compte de Claude se lit");
    let meters = act(&s, cx, |s, cx| s.load_meters(false, cx));
    let usage = act(&s, cx, |s, cx| s.load_usage(UsageTarget { provider: "claude".into(), account: None, instance: None }, false, cx));
    settle(&s, cx);
    // Les compteurs de Codex se lisent à côté ; chez Claude, rien de neuf ne part.
    assert_eq!(account_reads(&m).iter().filter(|k| k.starts_with("claude|")).count(), 1, "{:?}", account_reads(&m));
    gate.drain(&s, cx);
    usage.await;
    meters.await;
    settle(&s, cx);
    let claude: Vec<String> = account_reads(&m).into_iter().filter(|k| k.starts_with("claude|")).collect();
    assert_eq!(sorted(claude), sorted(claude_keys(&s, cx)));
    assert!(gate.most().values().all(|n| *n == 1), "{:?}", gate.most());
}

// « un refus pendant la lecture partagée s'affiche des deux côtés, sans nouvel appel »
#[gpui_kit::test]
async fn refus_partage_par_les_reglages_et_le_compteur(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    act(&s, cx, |s, _| s.usage.clear());
    let gate = Gate::on(&m, "harness_account");
    *gate.refuse.lock() = Some("claude injoignable".into());
    m.clear_calls();
    let meter = act(&s, cx, |s, cx| s.load_usage(UsageTarget { provider: "claude".into(), account: None, instance: None }, false, cx));
    settle(&s, cx);
    act(&s, cx, |s, cx| s.load_setup("claude", false, cx).detach());
    gate.drain(&s, cx);
    meter.await;
    let claude = setup_of(&s, cx, "claude");
    assert_eq!(claude.view_errors.get("default").map(String::as_str), Some("claude injoignable"));
    assert!(!claude.views.contains_key("default") && !claude.loading);
    let slot = read(&s, cx, |s| s.usage["claude|a:"].clone());
    assert_eq!((slot.error.as_deref(), slot.loading), (Some("claude injoignable"), false));
    let reads = account_reads(&m);
    assert_eq!(reads.iter().filter(|k| *k == "claude|a:").count(), 1, "{reads:?}");

    // Le refus est frais : sans `force`, les réglages ne relisent pas ; avec, ils relisent.
    *gate.refuse.lock() = None;
    m.clear_calls();
    act(&s, cx, |s, cx| s.load_setup("claude", true, cx).detach());
    gate.drain(&s, cx);
    assert_eq!(sorted(account_reads(&m)), sorted(claude_keys(&s, cx)));
    let claude = setup_of(&s, cx, "claude");
    assert!(claude.view_errors.is_empty() && claude.views.get("default").is_some_and(|v| v.connected));
    assert_eq!(read(&s, cx, |s| s.usage["claude|a:"].error.clone()), None);
}

// « relecture voulue : une lecture partie avant la demande finit, puis une seule relecture
// répond aux deux demandes (compteur forcé et réglages forcés) »
#[gpui_kit::test]
async fn relecture_forcee_apres_la_lecture_en_vol(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let gate = Gate::on(&m, "harness_account");
    m.clear_calls();
    let target = UsageTarget { provider: "claude".into(), account: None, instance: None };
    let first = act(&s, cx, |s, cx| s.load_usage(target.clone(), true, cx));
    settle(&s, cx);
    act(&s, cx, |s, cx| {
        // Le compteur redemandé pendant la lecture, et la page du moteur relue (après une action).
        s.load_usage(target.clone(), true, cx).detach();
        s.load_setup("claude", true, cx).detach();
    });
    settle(&s, cx);
    assert_eq!(account_reads(&m), vec!["claude|a:".to_string()], "la lecture en vol n'est pas doublée");
    assert!(gate.release_one());
    settle(&s, cx);
    first.await;
    // Une seule relecture pour les deux demandes.
    assert_eq!(account_reads(&m), vec!["claude|a:".to_string(); 2]);
    gate.drain(&s, cx);
    let reads = account_reads(&m);
    assert_eq!(reads.iter().filter(|k| *k == "claude|a:").count(), 2, "{reads:?}");
    assert_eq!(reads.iter().filter(|k| *k == "claude|a:client-atelier-7p2x9d").count(), 1, "{reads:?}");
    assert!(gate.most().values().all(|n| *n == 1));
    assert!(setup_of(&s, cx, "claude").views.contains_key("default"));
}

// « TTL : une lecture de moins d'une minute sert aux réglages sans `force` ; plus vieille, relue »
#[gpui_kit::test]
async fn reglages_reprennent_une_lecture_fraiche(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    // La connexion a lu les compteurs : la page de Claude les reprend sans appel.
    let keys = claude_keys(&s, cx);
    assert!(read(&s, cx, |s| keys.iter().all(|k| s.usage.get(k).is_some_and(|u| u.view.is_some()))));
    m.clear_calls();
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    assert!(account_reads(&m).is_empty());
    assert_eq!(setup_of(&s, cx, "claude").views.len(), keys.len());

    // Vieillies d'une minute : relues, une fois chacune.
    act(&s, cx, |s, _| {
        s.setup.clear();
        for slot in s.usage.values_mut() {
            slot.at = slot.at.map(|at| at - crate::usage::USAGE_TIMING.fresh - 1);
        }
    });
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    assert_eq!(sorted(account_reads(&m)), sorted(keys.clone()));
}

// « reconnexion : la fin d'une lecture de l'ancienne connexion ne libère ni n'écrit celle de la
// nouvelle (réglages d'un moteur et compteur) »
#[gpui_kit::test]
async fn reconnexion_ancienne_lecture_ignoree(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let maintenance = Gate::on(&m, "harness_engine_maintenance");
    act(&s, cx, |s, cx| s.load_setup("codex", false, cx).detach());
    settle(&s, cx);
    assert_eq!(maintenance.pending(), 1);
    let old = read(&s, cx, |s| s.rt.generation);

    // Reconnexion pendant la lecture : la nouvelle connexion relit le moteur.
    act(&s, cx, |s, cx| s.disconnect(cx));
    connect(&s, cx).await;
    let generation = read(&s, cx, |s| s.rt.generation);
    assert!(generation > old);
    act(&s, cx, |s, cx| s.load_setup("codex", false, cx).detach());
    settle(&s, cx);
    assert_eq!(maintenance.pending(), 2);
    assert_eq!(read(&s, cx, |s| s.rt.loading_setup.get("codex").copied()), Some(generation));

    // L'ancienne répond : la lecture de la nouvelle reste inscrite, aucun doublon ne part.
    assert!(maintenance.release_one());
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.rt.loading_setup.get("codex").copied()), Some(generation));
    assert!(setup_of(&s, cx, "codex").loading);
    m.clear_calls();
    act(&s, cx, |s, cx| s.load_setup("codex", false, cx).detach());
    settle(&s, cx);
    assert!(m.calls_to("harness_engine_maintenance").is_empty(), "la lecture en vol n'est pas doublée");
    maintenance.drain(&s, cx);
    let codex = setup_of(&s, cx, "codex");
    assert!(!codex.loading && codex.program.is_some());
    assert!(read(&s, cx, |s| s.rt.loading_setup.is_empty()));

    // Même chose pour un compteur : la réponse ancienne n'écrit rien, ne retire pas la nouvelle.
    m.set_override("harness_engine_maintenance", None);
    let gate = Gate::on(&m, "harness_account");
    let target = UsageTarget { provider: "claude".into(), account: None, instance: None };
    act(&s, cx, |s, cx| s.load_usage(target.clone(), true, cx).detach());
    settle(&s, cx);
    act(&s, cx, |s, cx| s.disconnect(cx));
    connect(&s, cx).await;
    act(&s, cx, |s, cx| s.load_usage(target.clone(), true, cx).detach());
    settle(&s, cx);
    let current = read(&s, cx, |s| s.rt.usage_reads.get("claude|a:").map(|r| r.ticket));
    assert!(current.is_some());
    assert!(gate.release_one(), "l'ancienne lecture répond");
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.rt.usage_reads.get("claude|a:").map(|r| r.ticket)), current);
    gate.drain(&s, cx);
    let slot = read(&s, cx, |s| s.usage["claude|a:"].clone());
    assert!(slot.view.is_some() && !slot.loading && slot.error.is_none());
    assert!(read(&s, cx, |s| s.rt.usage_reads.is_empty() && s.rt.usage_chains.is_empty()));
}

#[gpui_kit::test]
async fn changer_de_harness_reprend_les_reglages_incomplets(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    let gate = Gate::on(&m, "harness_account");
    act(&s, cx, |s, cx| s.load_setup("codex", true, cx).detach());
    settle(&s, cx);
    let before = setup_of(&s, cx, "codex");
    assert!(gate.pending() > 0 && before.loading && before.program_read());
    act(&s, cx, |s, cx| {
        s.rt.switching = true;
        s.disconnect(cx);
    });
    assert!(read(&s, cx, |s| s.setup.contains_key("claude") && !s.setup.contains_key("codex")));
    connect(&s, cx).await;
    act(&s, cx, |s, cx| s.load_setup("codex", false, cx).detach());
    settle(&s, cx);
    assert!(setup_of(&s, cx, "codex").loading);
    assert!(gate.release_one());
    settle(&s, cx);
    assert!(setup_of(&s, cx, "codex").loading);
    gate.drain(&s, cx);
    let after = setup_of(&s, cx, "codex");
    assert!(after.program_read() && !after.loading && !after.views.is_empty());
}

// « connexion par le navigateur : aucune méthode nommée, aucun code demandé »
#[gpui_kit::test]
async fn connexion_par_navigateur_sans_code(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    run(&s, cx, |s, cx| s.load_setup("claude", false, cx)).await;
    let account = "client-atelier-7p2x9d";
    let signing = act(&s, cx, |s, cx| s.sign_in("claude", account, cx));
    until(&s, cx, |s| matches!(s.setup["claude"].op, Some(EngineOp::Login { url: Some(_), .. })));
    assert!(matches!(setup_of(&s, cx, "claude").op, Some(EngineOp::Login { code: None, .. })));
    assert!(m.calls_to("harness_login")[0].get("loginMethod").is_none());
    assert!(m.calls_to("harness_login_device_code").is_empty());
    run(&s, cx, |s, cx| s.cancel_sign_in("claude", account, cx)).await;
    done(&s, cx, signing).await;
}

// ---------- enregistrement de la configuration d'OpenCode ----------

/// Les lectures du programme d'OpenCode (`harness_engine_maintenance`).
fn opencode_program_reads(m: &MockHarness) -> usize {
    m.calls_to("harness_engine_maintenance").iter().filter(|c| c["engine"] == "opencode").count()
}

/// Le descripteur gardé d'OpenCode annonce `enabled`, comme un harness qui le dit.
fn opencode_announces(s: &Entity<AgentsStore>, cx: &mut TestAppContext, enabled: bool) {
    act(s, cx, |s, _| {
        for e in s.engines.iter_mut().filter(|e| e.id == "opencode") {
            e.enabled = Some(enabled);
        }
    });
}

fn opencode_enabled(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Option<bool> {
    read(s, cx, |s| s.engines.iter().find(|e| e.id == "opencode").and_then(|e| e.enabled))
}

// « enregistrement : un programme lu absent avant l'enregistrement se relit après lui »
#[gpui_kit::test]
async fn enregistrement_relit_les_reglages_deja_lus(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    run(&s, cx, |s, cx| s.load_setup("opencode", false, cx)).await;
    assert_eq!(setup_of(&s, cx, "opencode").program.map(|p| p.source), Some(ProgramSource::Missing));
    // Le chemin du programme enregistré : le harness le trouve désormais.
    m.patch_program("opencode", |p| p.source = ProgramSource::Machine);
    m.clear_calls();
    run(&s, cx, |s, cx| s.engine_enabled_saved("opencode", true, cx)).await;
    assert_eq!(opencode_program_reads(&m), 1);
    let o = setup_of(&s, cx, "opencode");
    assert_eq!(o.program.map(|p| p.source), Some(ProgramSource::Machine));
    assert!(!o.loading);
    assert!(read(&s, cx, |s| s.rt.loading_setup.is_empty() && s.rt.setup_again.is_empty()));

    // Jamais lus : rien ne part, la première lecture viendra en son temps.
    m.clear_calls();
    run(&s, cx, |s, cx| s.engine_enabled_saved("codex", true, cx)).await;
    assert!(m.calls_to("harness_engine_maintenance").is_empty());
}

// « enregistrement : une lecture des réglages en vol, partie avant, est refaite une fois à sa fin »
#[gpui_kit::test]
async fn enregistrement_refait_la_lecture_des_reglages_en_vol(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let gate = Gate::on(&m, "harness_engine_maintenance");
    m.clear_calls();
    act(&s, cx, |s, cx| s.load_setup("opencode", false, cx).detach());
    settle(&s, cx);
    assert_eq!(gate.pending(), 1);
    m.patch_program("opencode", |p| p.source = ProgramSource::Machine);
    // Deux enregistrements pendant la lecture : une seule relecture, après elle.
    act(&s, cx, |s, cx| {
        s.engine_enabled_saved("opencode", true, cx).detach();
        s.engine_enabled_saved("opencode", true, cx).detach();
    });
    settle(&s, cx);
    assert_eq!(opencode_program_reads(&m), 1, "la lecture en vol n'est pas doublée");
    assert!(gate.release_one());
    settle(&s, cx);
    assert_eq!(opencode_program_reads(&m), 2, "relue après la lecture d'avant l'enregistrement");
    assert!(setup_of(&s, cx, "opencode").loading);
    gate.drain(&s, cx);
    assert_eq!(opencode_program_reads(&m), 2);
    let o = setup_of(&s, cx, "opencode");
    assert_eq!(o.program.map(|p| p.source), Some(ProgramSource::Machine));
    assert!(!o.loading);
    assert!(read(&s, cx, |s| s.rt.loading_setup.is_empty() && s.rt.setup_again.is_empty()));
}

// « enregistrement : activer puis désactiver pendant une lecture des moteurs refusée garde le
// dernier ; la relecture du premier ne le rétablit pas »
#[gpui_kit::test]
async fn enregistrement_remplace_ne_retablit_pas_l_ancien(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    opencode_announces(&s, cx, false);
    let gate = Gate::on(&m, "harness_engines");
    *gate.refuse.lock() = Some("registre illisible".into());
    m.clear_calls();
    act(&s, cx, |s, cx| s.reload_engines(cx).detach());
    settle(&s, cx);
    assert_eq!(gate.pending(), 1);
    act(&s, cx, |s, cx| s.engine_enabled_saved("opencode", true, cx).detach());
    assert_eq!(opencode_enabled(&s, cx), Some(true));
    act(&s, cx, |s, cx| s.engine_enabled_saved("opencode", false, cx).detach());
    assert_eq!(opencode_enabled(&s, cx), Some(false));
    settle(&s, cx);
    assert_eq!(m.calls_to("harness_engines").len(), 1, "les deux rejoignent la lecture en vol");
    gate.drain(&s, cx);
    assert_eq!(m.calls_to("harness_engines").len(), 1, "aucune relecture pour un enregistrement remplacé");
    assert_eq!(opencode_enabled(&s, cx), Some(false), "le dernier enregistrement reste");
    assert!(matches!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Failed(_)));

    // Le dernier, seul, se rétablit après un refus de la relecture qu'il demande (l'état d'avant
    // l'enregistrement est remis à la main, comme l'aurait fait une réponse ancienne).
    opencode_announces(&s, cx, true);
    act(&s, cx, |s, cx| s.reload_engines(cx).detach());
    settle(&s, cx);
    act(&s, cx, |s, cx| s.engine_enabled_saved("opencode", false, cx).detach());
    opencode_announces(&s, cx, true);
    gate.drain(&s, cx);
    assert_eq!(m.calls_to("harness_engines").len(), 3, "la lecture en vol, puis une relecture");
    assert_eq!(opencode_enabled(&s, cx), Some(false));
}

// « enregistrement : une réponse d'une connexion abandonnée ne rétablit rien sur la suivante »
#[gpui_kit::test]
async fn enregistrement_d_une_connexion_abandonnee_ignore(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    opencode_announces(&s, cx, false);
    let gate = Gate::on(&m, "harness_engines");
    *gate.refuse.lock() = Some("registre illisible".into());
    act(&s, cx, |s, cx| s.engine_enabled_saved("opencode", true, cx).detach());
    settle(&s, cx);
    assert_eq!(gate.pending(), 1);
    act(&s, cx, |s, cx| s.disconnect(cx));
    *gate.refuse.lock() = None;
    m.set_override("harness_engines", None);
    connect(&s, cx).await;
    opencode_announces(&s, cx, false);
    m.clear_calls();
    while gate.release_one() {}
    settle(&s, cx);
    assert!(m.calls_to("harness_engines").is_empty(), "aucune relecture pour l'ancienne connexion");
    assert_eq!(opencode_enabled(&s, cx), Some(false));
}

// « enregistrement : numéroté à l'envoi, une réponse plus ancienne qu'une autre déjà appliquée,
// ou d'une connexion abandonnée, ne change rien »
#[gpui_kit::test]
async fn enregistrement_hors_ordre_ou_d_avant_la_reconnexion_ecarte(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    // Le registre du harness annonce l'état d'OpenCode que le harness a enregistré en dernier.
    let harness = Arc::new(AtomicBool::new(false));
    {
        let harness = harness.clone();
        m.set_override(
            "harness_engines",
            Some(Arc::new(move |params: serde_json::Value, m: &MockHarness| {
                let enabled = harness.load(Ordering::SeqCst);
                let real = m.real_call("harness_engines", params);
                async move {
                    let mut list = real.await?;
                    for e in list.as_array_mut().into_iter().flatten().filter(|e| e["id"] == "opencode") {
                        e["enabled"] = serde_json::json!(enabled);
                    }
                    Ok(list)
                }
                .boxed()
            })),
        );
    }
    opencode_announces(&s, cx, false);
    let first = act(&s, cx, |s, _| s.begin_engine_save("opencode"));
    let second = act(&s, cx, |s, _| s.begin_engine_save("opencode"));
    harness.store(true, Ordering::SeqCst);
    // Le second répond d'abord ; le premier, plus ancien, arrive ensuite.
    run(&s, cx, |s, cx| s.engine_save_applied(second, true, cx)).await;
    assert_eq!(opencode_enabled(&s, cx), Some(true));
    m.clear_calls();
    act(&s, cx, |s, cx| s.engine_save_applied(first, false, cx).detach());
    assert_eq!(opencode_enabled(&s, cx), Some(true), "la réponse la plus ancienne est écartée");
    settle(&s, cx);
    assert!(m.calls_to("harness_engines").is_empty(), "rien ne se relit pour elle");

    // Envoyé avant une reconnexion : sa réponse ne touche pas la nouvelle connexion.
    let before = act(&s, cx, |s, _| s.begin_engine_save("opencode"));
    act(&s, cx, |s, cx| s.disconnect(cx));
    connect(&s, cx).await;
    assert_eq!(opencode_enabled(&s, cx), Some(true));
    m.clear_calls();
    act(&s, cx, |s, cx| s.engine_save_applied(before, false, cx).detach());
    assert_eq!(opencode_enabled(&s, cx), Some(true));
    settle(&s, cx);
    assert!(m.calls_to("harness_engines").is_empty());
    // Un enregistrement de la nouvelle connexion s'applique, numéroté depuis le début.
    harness.store(false, Ordering::SeqCst);
    run(&s, cx, |s, cx| s.engine_enabled_saved("opencode", false, cx)).await;
    assert_eq!(opencode_enabled(&s, cx), Some(false));
}

/// Des réponses retenues, relâchées une à une dans l'ordre des appels.
type Waiting = Arc<parking_lot::Mutex<std::collections::VecDeque<futures::channel::oneshot::Sender<()>>>>;

fn release(waiting: &Waiting) -> bool {
    waiting.lock().pop_front().map(|tx| tx.send(())).is_some()
}

// « enregistrement : une lecture des moteurs partie avant la désactivation ne publie pas l'ancien
// état ; la relecture refusée laisse l'état confirmé, à aucun moment le moteur n'est activé »
#[gpui_kit::test]
async fn lecture_d_avant_la_desactivation_puis_relecture_refusee(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    opencode_announces(&s, cx, true);
    // Le registre du harness, lu à l'appel : OpenCode (et Codex, pour vérifier que le reste de
    // la liste se publie) activé tant que `on`.
    let on = Arc::new(AtomicBool::new(true));
    let refuse = Arc::new(AtomicBool::new(false));
    let waiting: Waiting = Arc::default();
    {
        let (on, refuse, waiting) = (on.clone(), refuse.clone(), waiting.clone());
        m.set_override(
            "harness_engines",
            Some(Arc::new(move |params: serde_json::Value, m: &MockHarness| {
                let enabled = on.load(Ordering::SeqCst);
                let (tx, rx) = futures::channel::oneshot::channel::<()>();
                waiting.lock().push_back(tx);
                let real = m.real_call("harness_engines", params);
                let refuse = refuse.clone();
                async move {
                    let _ = rx.await;
                    if refuse.load(Ordering::SeqCst) {
                        return Err("registre illisible".to_string());
                    }
                    let mut list = real.await?;
                    for e in list.as_array_mut().into_iter().flatten().filter(|e| e["id"] == "opencode" || e["id"] == "codex") {
                        e["enabled"] = serde_json::json!(enabled);
                    }
                    Ok(list)
                }
                .boxed()
            })),
        );
    }
    m.clear_calls();
    act(&s, cx, |s, cx| s.reload_engines(cx).detach());
    settle(&s, cx);
    assert_eq!(waiting.lock().len(), 1);
    // Chaque état publié aux observateurs, dès la désactivation.
    let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let _watch = {
        let seen = seen.clone();
        cx.update(|cx| {
            cx.observe(&s, move |s, cx| {
                seen.lock().push(s.read(cx).engines.iter().find(|e| e.id == "opencode").and_then(|e| e.enabled));
            })
        })
    };
    on.store(false, Ordering::SeqCst);
    let saved = act(&s, cx, |s, cx| s.engine_enabled_saved("opencode", false, cx));
    assert_eq!(opencode_enabled(&s, cx), Some(false));
    settle(&s, cx);
    assert_eq!(m.calls_to("harness_engines").len(), 1, "la lecture en vol est rejointe");
    // La lecture d'avant répond « activé » : l'état confirmé reste, la relecture part.
    assert!(release(&waiting));
    settle(&s, cx);
    assert_eq!(opencode_enabled(&s, cx), Some(false));
    assert_eq!(read(&s, cx, |s| s.engines.iter().find(|e| e.id == "codex").and_then(|e| e.enabled)), Some(true), "le reste se publie");
    assert_eq!(waiting.lock().len(), 1, "une relecture, partie après l'enregistrement");
    // Refusée : la réponse de l'enregistrement reste.
    refuse.store(true, Ordering::SeqCst);
    assert!(release(&waiting));
    done(&s, cx, saved).await;
    assert_eq!(opencode_enabled(&s, cx), Some(false));
    assert!(matches!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Failed(_)));
    assert_eq!(m.calls_to("harness_engines").len(), 2);
    assert!(!seen.lock().is_empty());
    assert!(seen.lock().iter().all(|e| *e == Some(false)), "jamais publié activé : {:?}", seen.lock());

    // Une lecture partie après fait foi : le harness réactivé, elle le publie.
    refuse.store(false, Ordering::SeqCst);
    on.store(true, Ordering::SeqCst);
    act(&s, cx, |s, cx| s.reload_engines(cx).detach());
    settle(&s, cx);
    assert!(release(&waiting));
    settle(&s, cx);
    assert_eq!(opencode_enabled(&s, cx), Some(true));
}

/// Relâche la réponse retenue la plus récente.
fn release_last(waiting: &Waiting) -> bool {
    waiting.lock().pop_back().map(|tx| tx.send(())).is_some()
}

/// Le registre du harness, lu à l'appel : OpenCode activé tant que `on`. Tant que `hold`, chaque
/// réponse de `harness_engines` est retenue jusqu'à sa libération, dans l'ordre voulu.
fn held_engines(m: &MockHarness, on: Arc<AtomicBool>, hold: Arc<AtomicBool>) -> Waiting {
    let waiting: Waiting = Arc::default();
    let queue = waiting.clone();
    m.set_override(
        "harness_engines",
        Some(Arc::new(move |params: serde_json::Value, m: &MockHarness| {
            let enabled = on.load(Ordering::SeqCst);
            let held = hold.load(Ordering::SeqCst).then(|| {
                let (tx, rx) = futures::channel::oneshot::channel::<()>();
                queue.lock().push_back(tx);
                rx
            });
            let real = m.real_call("harness_engines", params);
            async move {
                if let Some(rx) = held {
                    let _ = rx.await;
                }
                let mut list = real.await?;
                for e in list.as_array_mut().into_iter().flatten().filter(|e| e["id"] == "opencode") {
                    e["enabled"] = serde_json::json!(enabled);
                }
                Ok(list)
            }
            .boxed()
        })),
    );
    waiting
}

// « enregistrement : la lecture des moteurs d'un drapeau, partie avant l'enregistrement et
// arrivée après sa relecture, ne rétablit pas l'ancien état »
#[gpui_kit::test]
async fn lecture_d_un_drapeau_d_avant_l_enregistrement_ecartee(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    opencode_announces(&s, cx, true);
    let on = Arc::new(AtomicBool::new(true));
    let waiting = held_engines(&m, on.clone(), Arc::new(AtomicBool::new(true)));
    m.clear_calls();
    let flag = act(&s, cx, |s, cx| s.set_flag("schedules", Some(true), cx));
    settle(&s, cx);
    assert_eq!(waiting.lock().len(), 1, "la lecture du drapeau part, retenue");
    // Désactivé dans le harness pendant qu'elle est en vol ; la réponse de l'enregistrement le dit.
    on.store(false, Ordering::SeqCst);
    let saved = act(&s, cx, |s, cx| s.engine_enabled_saved("opencode", false, cx));
    settle(&s, cx);
    assert_eq!(waiting.lock().len(), 2, "la relecture de l'enregistrement part à côté");
    // La relecture, partie après, répond la première : elle fait foi, la garde est levée.
    assert!(release_last(&waiting));
    done(&s, cx, saved).await;
    assert_eq!(opencode_enabled(&s, cx), Some(false));
    // La lecture du drapeau, partie avant, répond « activé » : écartée.
    assert!(release(&waiting));
    assert!(done(&s, cx, flag).await, "le drapeau reste enregistré");
    assert_eq!(opencode_enabled(&s, cx), Some(false), "l'ancien état n'est pas rétabli");
    assert_eq!(read(&s, cx, |s| s.flags.saving.clone()), None);
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Loaded);
    assert_eq!(m.calls_to("harness_engines").len(), 2, "aucune relecture de plus");

    // Une lecture partie ensuite fait foi : réactivé dans le harness, elle le publie.
    on.store(true, Ordering::SeqCst);
    act(&s, cx, |s, cx| s.reload_engines(cx).detach());
    settle(&s, cx);
    assert!(release(&waiting));
    settle(&s, cx);
    assert_eq!(opencode_enabled(&s, cx), Some(true));
}

// « lecture des moteurs : une relecture partie avant celle d'un drapeau, déjà publiée, ne la
// remplace pas ; l'état de la lecture ne reste pas en attente »
#[gpui_kit::test]
async fn relecture_d_avant_la_lecture_d_un_drapeau_ecartee(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    opencode_announces(&s, cx, true);
    let on = Arc::new(AtomicBool::new(true));
    let waiting = held_engines(&m, on.clone(), Arc::new(AtomicBool::new(true)));
    m.clear_calls();
    let reload = act(&s, cx, |s, cx| s.reload_engines(cx));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Pending);
    on.store(false, Ordering::SeqCst);
    let flag = act(&s, cx, |s, cx| s.set_flag("schedules", Some(true), cx));
    settle(&s, cx);
    assert_eq!(waiting.lock().len(), 2);
    // La lecture du drapeau, partie après, répond la première.
    assert!(release_last(&waiting));
    assert!(done(&s, cx, flag).await);
    assert_eq!(opencode_enabled(&s, cx), Some(false));
    // La relecture d'avant répond « activé » : sa liste est écartée, la lecture finit.
    assert!(release(&waiting));
    done(&s, cx, reload).await;
    assert_eq!(opencode_enabled(&s, cx), Some(false), "la liste plus récente reste");
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Loaded);
    assert!(read(&s, cx, |s| s.rt.engines_reading.is_none()));

    // Un refus d'une lecture reste visible, la liste publiée aussi.
    m.set_override("harness_engines", Some(Arc::new(|_, _: &MockHarness| futures::future::ready(Err("registre illisible".to_string())).boxed())));
    run(&s, cx, |s, cx| s.reload_engines(cx)).await;
    assert!(matches!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Failed(_)));
    assert_eq!(opencode_enabled(&s, cx), Some(false));
}

// « reconnexion : la lecture d'un drapeau de la connexion abandonnée ne touche pas la suivante,
// dont les lectures se publient »
#[gpui_kit::test]
async fn lecture_d_un_drapeau_d_avant_la_reconnexion_ignoree(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let on = Arc::new(AtomicBool::new(true));
    let hold = Arc::new(AtomicBool::new(true));
    let waiting = held_engines(&m, on.clone(), hold.clone());
    let flag = act(&s, cx, |s, cx| s.set_flag("schedules", Some(true), cx));
    settle(&s, cx);
    assert_eq!(waiting.lock().len(), 1);
    act(&s, cx, |s, cx| s.disconnect(cx));
    hold.store(false, Ordering::SeqCst);
    on.store(false, Ordering::SeqCst);
    connect(&s, cx).await;
    assert_eq!(opencode_enabled(&s, cx), Some(false), "la connexion suivante lit le registre");
    assert!(release(&waiting));
    done(&s, cx, flag).await;
    assert_eq!(opencode_enabled(&s, cx), Some(false), "l'ancienne réponse est ignorée");
    // Les lectures de la nouvelle connexion se publient toujours.
    on.store(true, Ordering::SeqCst);
    run(&s, cx, |s, cx| s.reload_engines(cx)).await;
    assert_eq!(opencode_enabled(&s, cx), Some(true));
    assert!(run(&s, cx, |s, cx| s.set_flag("schedules", None, cx)).await);
    assert_eq!(opencode_enabled(&s, cx), Some(true));
}

/// Relâche l'appel retenu le plus récent d'une porte.
fn release_newest(gate: &Gate) -> bool {
    gate.waiting.lock().pop_back().map(|tx| tx.send(())).is_some()
}

fn declarative(s: &AgentsStore) -> bool {
    s.engines.iter().any(|e| e.id == "openai-compatible")
}

// « lecture des moteurs : le refus d'une relecture partie avant celle d'un drapeau, déjà
// publiée, ne laisse ni l'échec ni l'attente ; un refus plus récent reste visible »
#[gpui_kit::test]
async fn refus_d_une_relecture_d_avant_la_lecture_d_un_drapeau_ecarte(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let gate = Gate::on(&m, "harness_engines");
    let reload = act(&s, cx, |s, cx| s.reload_engines(cx));
    settle(&s, cx);
    assert_eq!(gate.pending(), 1);
    let flag = act(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(true), cx));
    settle(&s, cx);
    assert_eq!(gate.pending(), 2);
    // La lecture du drapeau, partie après, répond la première et se publie.
    assert!(release_newest(&gate));
    assert!(done(&s, cx, flag).await);
    assert!(read(&s, cx, declarative));
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Pending, "la relecture d'avant est encore en vol");
    // La relecture d'avant est refusée : le registre publié, plus récent, fait foi.
    *gate.refuse.lock() = Some("registre illisible".into());
    assert!(gate.release_one());
    done(&s, cx, reload).await;
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Loaded);
    assert!(read(&s, cx, declarative));
    assert!(read(&s, cx, |s| s.rt.engines_reading.is_none()));

    // Une relecture partie ensuite et refusée, elle, se dit.
    let again = act(&s, cx, |s, cx| s.reload_engines(cx));
    gate.drain(&s, cx);
    done(&s, cx, again).await;
    assert!(matches!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Failed(d) if d.contains("registre illisible")));
    assert!(read(&s, cx, declarative), "les moteurs déjà connus restent");
}

// « lecture des moteurs : un refus déjà affiché est levé par la lecture réussie d'un drapeau,
// sauf si une relecture est en vol ; un drapeau dont la relecture échoue ne l'efface pas »
#[gpui_kit::test]
async fn lecture_d_un_drapeau_leve_un_refus_anterieur(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let fail = Arc::new(AtomicBool::new(true));
    failing(&m, "harness_engines", "registre illisible", fail.clone());
    run(&s, cx, |s, cx| s.reload_engines(cx)).await;
    assert!(matches!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Failed(_)));
    // La relecture du drapeau échoue aussi : le refus reste affiché.
    assert!(run(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(true), cx)).await);
    assert!(matches!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Failed(_)));
    assert!(!read(&s, cx, declarative));
    // Lisible de nouveau : la nouvelle session n'est plus bloquée par l'ancien refus.
    fail.store(false, Ordering::SeqCst);
    assert!(run(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(true), cx)).await);
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Loaded);
    assert!(read(&s, cx, declarative));

    // Une relecture en vol, partie après le drapeau, conclut seule : son refus reste visible.
    let gate = Gate::on(&m, "harness_engines");
    let flag = act(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(false), cx));
    settle(&s, cx);
    let reload = act(&s, cx, |s, cx| s.reload_engines(cx));
    settle(&s, cx);
    assert_eq!(gate.pending(), 2);
    assert!(gate.release_one());
    assert!(done(&s, cx, flag).await);
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Pending);
    *gate.refuse.lock() = Some("registre illisible".into());
    gate.drain(&s, cx);
    done(&s, cx, reload).await;
    assert!(matches!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Failed(_)));
}

/// Le store passe sous Bash avec un Kernel à côté : `harness_engines` répond à la façon de Bash
/// (noms suffixés, sans isolation ni comptes) ; `harness_machine_engines` donne le registre du
/// Kernel simulé, que les drapeaux changent, lu à l'appel et retenu par la porte rendue.
fn bash_beside(s: &Entity<AgentsStore>, m: &MockHarness, cx: &mut TestAppContext) -> Gate {
    m.set_override(
        "harness_engines",
        Some(Arc::new(|_, _: &MockHarness| {
            futures::future::ready(Ok(serde_json::json!([
                {"id": "claude-bash", "name": "Claude Code (Bash)", "provider": "claude", "enabled": true, "logo": "claude"},
                {"id": "codex", "name": "Codex (Bash)", "provider": "chatgpt", "enabled": true, "logo": "codex"},
            ])))
            .boxed()
        })),
    );
    let gate = Gate::default();
    let g = gate.clone();
    m.set_override(
        "harness_machine_engines",
        Some(Arc::new(move |params: serde_json::Value, m: &MockHarness| {
            let (tx, rx) = futures::channel::oneshot::channel();
            g.waiting.lock().push_back(tx);
            let real = m.real_call("harness_engines", params);
            let refuse = g.refuse.clone();
            async move {
                let _ = rx.await;
                let out = real.await;
                match refuse.lock().clone() {
                    Some(e) => Err(e),
                    None => out,
                }
            }
            .boxed()
        })),
    );
    act(s, cx, |s, _| {
        s.bash = true;
        let mut methods: std::collections::HashSet<String> = crate::harness::client::BASH_METHODS.iter().map(|m| m.to_string()).collect();
        methods.extend(["harness_engine_accounts", "harness_flags", "harness_flag_set"].map(String::from));
        s.harness_methods = Some(methods);
    });
    gate
}

/// Les moteurs des sessions sont ceux de Bash, adaptés ; ceux des réglages, ceux du Kernel.
fn provenance_kept(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    read(s, cx, |s| {
        let sessions: Vec<(&str, &str)> = s.engines.iter().map(|e| (e.id.as_str(), e.name.as_str())).collect();
        assert_eq!(sessions, [("claude-bash", "Claude Code"), ("codex", "Codex")]);
        assert!(s.engines.iter().all(|e| e.isolation == Isolation::Bash && !e.accounts));
        assert!(!s.machine_engines.is_empty() && s.machine_engines.iter().all(|e| e.isolation != Isolation::Bash));
        assert!(std::ptr::eq(s.settings_engines(), s.machine_engines.as_slice()));
    });
}

fn machine_offers(s: &AgentsStore) -> bool {
    s.machine_engines.iter().any(|e| e.id == "openai-compatible")
}

// « Bash : la lecture d'un drapeau garde la provenance des moteurs (Bash pour les sessions,
// Kernel d'à côté pour les réglages) et publie le registre du Kernel qu'il a changé »
#[gpui_kit::test]
async fn bash_lecture_d_un_drapeau_garde_la_provenance(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let machine = bash_beside(&s, &m, cx);
    let reload = act(&s, cx, |s, cx| s.reload_engines(cx));
    machine.drain(&s, cx);
    done(&s, cx, reload).await;
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Loaded);
    provenance_kept(&s, cx);
    assert!(!read(&s, cx, machine_offers));

    let flag = act(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(true), cx));
    machine.drain(&s, cx);
    assert!(done(&s, cx, flag).await);
    provenance_kept(&s, cx);
    assert!(read(&s, cx, machine_offers), "le moteur ajouté au Kernel apparaît dans les réglages");
    assert!(!read(&s, cx, declarative), "pas parmi les moteurs des sessions de Bash");
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Loaded);

    // Le Kernel d'à côté illisible : la liste de la machine en place reste.
    *machine.refuse.lock() = Some("kernel injoignable".into());
    let flag = act(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(false), cx));
    machine.drain(&s, cx);
    assert!(done(&s, cx, flag).await);
    provenance_kept(&s, cx);
    assert!(read(&s, cx, machine_offers));
}

// « Bash : une relecture partie avant celle d'un drapeau ne remplace pas les moteurs de la
// machine que celle-ci a publiés »
#[gpui_kit::test]
async fn bash_relecture_d_avant_un_drapeau_garde_la_machine_publiee(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let m = mock(cx);
    let machine = bash_beside(&s, &m, cx);
    let reload = act(&s, cx, |s, cx| s.reload_engines(cx));
    settle(&s, cx);
    assert_eq!(machine.pending(), 1);
    let flag = act(&s, cx, |s, cx| s.set_flag("providers.declarative", Some(true), cx));
    settle(&s, cx);
    assert_eq!(machine.pending(), 2);
    assert!(release_newest(&machine));
    assert!(done(&s, cx, flag).await);
    assert!(read(&s, cx, machine_offers));
    // La relecture d'avant, lue avant le drapeau, répond ensuite : écartée en entier.
    machine.drain(&s, cx);
    done(&s, cx, reload).await;
    provenance_kept(&s, cx);
    assert!(read(&s, cx, machine_offers), "la liste de la machine plus récente reste");
    assert_eq!(read(&s, cx, |s| s.engines_read.clone()), EnginesRead::Loaded);
}
