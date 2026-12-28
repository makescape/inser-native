//! US29 (I53-A02) : objectif borné défini depuis le compositeur (`harness_goal_set`, jamais
//! `/goal`), carte de l'objectif sans message posée au-dessus du compositeur, pause et reprise
//! confirmée sur l'état montré. Tout passe par le double `GoalHost` branché sur le harness
//! simulé : aucun harness réel, aucun fournisseur, aucune commande exécutée.

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Focusable as _, SharedString, TestAppContext};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::goals::install_goal_host;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{GoalStatus, HarnessClient, PermissionMode, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{AgentsStore, HarnessLink};
use serde_json::json;

use super::Composer;

const GOAL_METHODS: [&str; 3] = ["harness_goal_set", "harness_goal_get", "harness_goal_control"];

/// Un store connecté à un hôte qui annonce le contrat complet des objectifs, la session « a »
/// au repos en mode Auto, son journal lu (sans message `/goal`).
fn setup(cx: &mut TestAppContext, mock: &MockHarness, methods: &[&str]) -> Entity<AgentsStore> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.tasks.insert(
                "a".into(),
                serde_json::from_value(json!({ "taskId": "a", "repo": "/r", "engine": "codex", "state": "idle" })).unwrap(),
            );
            s.models.insert("codex".into(), vec![]);
            s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.goal_protocol = Some(2);
            s.harness_methods = Some(methods.iter().map(|m| m.to_string()).collect());
            s.logs.entry("a".into()).or_default().loaded = true;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    })
}

fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Composer>) {
    cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap())
}

#[gpui_kit::test]
fn dev_ins_198_objectif_retrouve_dans_le_fil_avant_toute_confirmation(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    let (window, composer) = open(cx);
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("/goal", cx);
        w.press("enter", cx);
        w.render_frame(cx);
        w.input("COING", cx);
    }).unwrap();
    cx.run_until_parked();
    assert!(composer.read_with(cx, |c, cx| c.goal_mode(cx)));
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| {
        assert!(d.flush("a", cx));
        d.reset(cx);
        d.load(cx);
    });
    store.update(cx, |s, _| s.goals.clear());
    let (window, composer) = open(cx);
    assert_eq!(composer.read_with(cx, |c, cx| c.text(cx)), "COING");
    assert!(composer.read_with(cx, |c, cx| c.goal_mode(cx)), "la relance a retiré la pastille");
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("goal-confirm-ok").is_some());
    }).unwrap();
    assert!(mock.calls_to("harness_goal_set").is_empty() && mock.calls_to("harness_send").is_empty());
}

/// Pastille Objectif allumée, l'objectif saisi, Entrée.
fn submit_goal(cx: &mut TestAppContext, store: &Entity<AgentsStore>, window: AnyWindowHandle, composer: &Entity<Composer>, objective: &str) {
    store.update(cx, |s, cx| s.arm_goal_draft("a", true, cx));
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input(objective, cx);
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> Option<String> {
    let id = SharedString::from(id.to_string());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|e| e.label().map(String::from))
    })
    .unwrap()
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
    let id = SharedString::from(id.to_string());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn paused_coing(id: &str) -> inser_agents::harness::GoalState {
    serde_json::from_value(json!({
        "id":id, "objective":"COING", "limits":{"continuations":2, "seconds":300},
        "status":"paused", "continuations":1, "createdMs":200, "tokensUsed":321
    })).unwrap()
}

/// Une ligne isolée, avec le transcript complet où le même objectif apparaît à deux dates.
struct Coing(&'static str, i64);

impl gpui_kit::Render for Coing {
    fn render(&mut self, w: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
        use crate::thread::rows_view::{RowEnv, row_content};
        use inser_agents::thread::rows::{DisplayRow, UserRow};
        use std::rc::Rc;
        let env = RowEnv {
            th: crate::theme::ThreadTheme::get(cx), task_id: "a".into(), open: Default::default(),
            toggle: Rc::new(|_, _| {}), now: 300, find: None,
        };
        let row = UserRow { id: self.0.into(), ts: self.1, text: "/goal COING".into(), quoted: None, origin: None };
        row_content(&DisplayRow::User { row, time_break: false }, &env, w, cx)
    }
}

#[gpui_kit::test]
fn dev_ins_201_deux_coing_une_seule_carte_pilote(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, _| {
        s.goals.entry("a".into()).or_default().goal = Some(paused_coing("g1078"));
        // Le seq est global au journal. Un autre fil a pu écrire entre l'attribution de g1078 et son événement.
        s.logs.get_mut("a").unwrap().entries = [(1036, 100), (1083, 200)].into_iter().map(|(seq, ts)| {
            serde_json::from_value(json!({"seq":seq,"tsMs":ts,"role":"user","content":[{"type":"text","text":"/goal COING"}]})).unwrap()
        }).collect();
    });
    for (id, ts, current) in [("1036:0", 100, false), ("kept:b>a/1083:0", 200, false), ("1083:0", 200, true)] {
        let (window, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Coing(id, ts))).unwrap());
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            for key in ["goal-Reprendre".to_owned(), "goal-Effacer".into(), format!("goal-outcome-{ts}"), format!("goal-usage-{ts}")] {
                assert_eq!(w.try_find(SharedString::from(key.clone())).is_some(), current, "{id} : {key}");
            }
        }).unwrap();
    }
    assert!(mock.calls_to("harness_goal_control").is_empty());
}

#[gpui_kit::test]
fn dev_ins_201_effacer_ne_vise_pas_le_nouveau_coing(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, _| s.goals.entry("a".into()).or_default().goal = Some(paused_coing("g1078")));
    let (window, _) = open(cx);
    mock.set_override("harness_goal_get", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(paused_coing("g1111"))) }))));
    click(cx, window, "goal-Effacer");
    assert!(mock.calls_to("harness_goal_control").is_empty(), "la carte affichée est périmée");
    assert_eq!(store.read_with(cx, |s, _| s.goals["a"].goal.as_ref().unwrap().id.clone()), "g1111");
}

#[gpui_kit::test]
fn dev_ins_201_accord_sur_une_ancienne_carte_ne_repart_pas(cx: &mut TestAppContext) {
    use inser_agents::harness::GoalAction;
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    let shown = paused_coing("g1078");
    let now = paused_coing("g1111");
    let epoch = store.update(cx, |s, _| {
        s.goals.entry("a".into()).or_default().goal = Some(shown.clone());
        s.epoch
    });
    let (window, _) = open(cx);
    click(cx, window, "goal-Reprendre");
    assert!(label(cx, window, "goal-confirm-title").is_some());
    store.update(cx, |s, cx| {
        s.goals.get_mut("a").unwrap().goal = Some(now.clone());
        s.goal_card_action("a", epoch, &shown, GoalAction::Resume, true, cx).detach();
        s.goal_card_action("a", epoch.wrapping_add(1), &now, GoalAction::Clear, false, cx).detach();
        cx.notify();
    });
    cx.run_until_parked();
    assert!(label(cx, window, "goal-confirm-title").is_none());
    assert!(mock.calls_to("harness_goal_control").is_empty());
    assert!(!store.read_with(cx, |s, _| s.goals_confirmed.contains("a")));
}

#[gpui_kit::test]
fn dev_ins_203_auto_en_attente_ne_leve_pas_le_plan_de_la_session(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, _| {
        s.meta.get_mut("a").unwrap().mode = Some(PermissionMode::Plan);
        s.mode_choice.insert("a".into(), PermissionMode::Auto);
    });
    let (window, composer) = open(cx);
    submit_goal(cx, &store, window, &composer, "COING");
    if label(cx, window, "goal-confirm-title").is_some() {
        click(cx, window, "goal-confirm-ok");
    }
    assert!(mock.calls_to("harness_goal_set").is_empty(), "le mode de la session est encore Plan");
    assert!(mock.calls_to("harness_send").is_empty());
    assert!(label(cx, window, "goal-refusal").is_some_and(|text| text.contains("Plan")));
    assert_eq!(composer.read_with(cx, |c, cx| c.text(cx)), "COING");
}

#[gpui_kit::test]
fn dev_ins_203_reverifie_le_mode_de_session_a_la_confirmation(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    let (window, composer) = open(cx);
    submit_goal(cx, &store, window, &composer, "COING");
    assert!(label(cx, window, "goal-confirm-session").unwrap().contains("permission mode"));
    assert!(label(cx, window, "goal-confirm-consumption").unwrap().contains("extra turn"));
    store.update(cx, |s, cx| {
        s.meta.get_mut("a").unwrap().mode = Some(PermissionMode::Plan);
        s.mode_choice.insert("a".into(), PermissionMode::Auto);
        cx.notify();
    });
    click(cx, window, "goal-confirm-ok");
    assert!(label(cx, window, "goal-confirm-error").unwrap().contains("Plan"));
    assert!(mock.calls_to("harness_goal_set").is_empty());
    assert!(!store.read_with(cx, |s, _| s.goals_confirmed.contains("a")));
}

#[gpui_kit::test]
fn dev_ins_203_reprise_sans_annoncer_le_choix_du_prochain_message(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, _| {
        s.meta.get_mut("a").unwrap().model = Some("sonnet".into());
        s.mode_choice.insert("a".into(), PermissionMode::Plan);
        s.goals.entry("a".into()).or_default().goal = Some(paused_coing("g1078"));
    });
    let (window, _) = open(cx);
    click(cx, window, "goal-Reprendre");
    let text = label(cx, window, "goal-confirm-session").expect("réglages appliqués à la reprise");
    assert!(label(cx, window, "goal-confirm-consumption").unwrap().contains("extra turn"));
    assert!(text.contains("session") && text.contains("permission") && text.contains("model"), "{text}");
    assert!(!text.to_lowercase().contains("sonnet"));
    click(cx, window, "goal-cancel");
    assert!(mock.calls_to("harness_goal_control").is_empty());
    assert!(store.read_with(cx, |s, _| s.task_choice("a").model.as_deref() == Some("sonnet")));
}

fn claude_catalog(cx: &mut TestAppContext, mock: &MockHarness) -> Entity<AgentsStore> {
    let store = setup(cx, mock, &GOAL_METHODS);
    store.update(cx, |s, cx| {
        s.engines = MockHarness::block_on(inser_agents::harness::harness_client(cx).engines()).unwrap();
        s.tasks.get_mut("a").unwrap().engine = "claude".into();
        s.models.insert("claude".into(), serde_json::from_value(json!([
            {"id":"opus","name":"Opus 5.6","resolvedId":"claude-opus-5-6","efforts":["medium","high"],"defaultEffort":"high","modes":["auto"]},
            {"id":"haiku","name":"Haiku 5.5","resolvedId":"claude-haiku-5-5","efforts":["medium","high"],"defaultEffort":"medium","modes":["auto"]},
            {"id":"simple","name":"Simple","efforts":["low"],"defaultEffort":"low","modes":["auto"]}
        ])).unwrap());
    });
    store
}

#[gpui_kit::test]
fn d47_le_choix_du_modele_garde_son_propre_effort_par_defaut_a_la_reprise(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = claude_catalog(cx, &mock);
    let (window, _) = open(cx);
    assert!(label(cx, window, "model-chip").unwrap().contains("Opus 5.6"));
    click(cx, window, "model-chip");
    click(cx, window, "model-haiku");
    let before = label(cx, window, "model-chip").unwrap();
    assert!(before.contains("Haiku 5.5"), "{before}");
    assert_eq!(store.read_with(cx, |s, _| s.task_choice("a").effort), None);
    // Au redémarrage, task.model_selected ne donne que l'identifiant concret.
    store.update(cx, |s, cx| {
        let meta = s.meta.get_mut("a").unwrap();
        meta.model = Some("claude-haiku-5-5".into());
        meta.effort = None;
        cx.notify();
    });
    let after = label(cx, window, "model-chip").unwrap();
    assert!(after.contains(&inser_agents::model_choice::effort_label("medium")), "{after}");
    assert_eq!(before, after);
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn d47_seul_un_cran_choisi_et_compatible_suit_le_changement_de_modele(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = claude_catalog(cx, &mock);
    let (window, _) = open(cx);
    click(cx, window, "model-chip");
    // Revenir explicitement sur le cran du défaut reste un choix.
    for i in [1usize, 2] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(("notch", i), cx);
        }).unwrap();
        cx.run_until_parked();
    }
    click(cx, window, "model-haiku");
    assert_eq!(store.read_with(cx, |s, _| s.task_choice("a").effort).as_deref(), Some("high"));
    click(cx, window, "model-chip");
    click(cx, window, "model-simple");
    assert_eq!(store.read_with(cx, |s, _| s.task_choice("a").effort), None);
    assert!(label(cx, window, "model-chip").unwrap().contains(&inser_agents::model_choice::effort_label("low")));
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn apres_reouverture_le_message_ordinaire_garde_le_modele_confirme(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = setup(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, cx| {
        s.engines = MockHarness::block_on(inser_agents::harness::harness_client(cx).engines()).unwrap();
        s.tasks.get_mut("a").unwrap().engine = "claude".into();
        s.meta.get_mut("a").unwrap().model = Some("claude-haiku-5-5".into());
        s.models.insert("claude".into(), serde_json::from_value(json!([
            {"id":"opus","name":"Opus 5.6","resolvedId":"claude-opus-5-6","efforts":["high"],"defaultEffort":"high","modes":["auto"]},
            {"id":"haiku","name":"Haiku 5.5","resolvedId":"claude-haiku-5-5","modes":["auto"]}
        ])).unwrap());
    });
    let (window, composer) = open(cx);
    assert!(label(cx, window, "model-chip").unwrap().contains("Haiku 5.5"));
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Continue", cx);
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    let sent = mock.calls_to("harness_send");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["model"], "haiku");
    assert!(sent[0]["effort"].is_null());
}

/// La puce du dossier : une copie faite par le harness se dit « copie de projet », un worktree de `/wt`
/// garde son nom.
#[gpui_kit::test]
fn la_puce_nomme_une_copie_de_projet(cx: &mut TestAppContext) {
    let store = setup(cx, &MockHarness::new(MockOptions::instant()), &GOAL_METHODS);
    let (window, _) = open(cx);
    for (repo, expected) in [
        ("/dev/app.worktrees/kernel-desk-1798224300000-169797603a7c", "project copy"),
        ("/dev/app.worktrees/essai", "essai"),
        ("/dev/app", "folder"),
    ] {
        store.update(cx, |s, cx| {
            s.tasks.get_mut("a").unwrap().repo = repo.into();
            s.meta.get_mut("a").unwrap().placement = Some(inser_agents::harness::Placement::Folder);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(label(cx, window, "placement-chip"), Some(format!("Session location: {expected}")), "{repo}");
    }
}

// « contrat complet : formulaire des contrôles et limites, refus sans effet, saisie au clavier,
// refus du harness gardé, double clic sans second départ, définition sans /goal, carte de
// l'objectif sans message, pause puis reprise confirmée sur l'état montré »
#[gpui_kit::test]
fn objectif_borne_depuis_le_compositeur_puis_reprise_confirmee(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let host = Arc::default();
    install_goal_host(&mock, Arc::clone(&host));
    let store = setup(cx, &mock, &GOAL_METHODS);
    let drafts = cx.update(DraftsStore::global);
    let (window, composer) = open(cx);
    submit_goal(cx, &store, window, &composer, "Rends la CI verte");

    // Le formulaire s'ouvre ; rien n'est parti, Annuler a le focus.
    let inputs = composer.read_with(cx, |c, _| c.defining.as_ref().map(|f| f.inputs.clone())).expect("formulaire ouvert");
    assert!(mock.calls_to("harness_goal_set").is_empty());
    assert_eq!(label(cx, window, "goal-confirm-objective").as_deref(), Some("Rends la CI verte"));
    assert!(label(cx, window, "goal-confirm-consumption").unwrap().contains("quota"));
    // La portée des contrôles est à portée de main, pas dans le texte.
    assert!(label(cx, window, "goal-field-checks-help").unwrap().contains("does not run"));
    for gone in ["goal-confirm-cost", "goal-confirm-limits-note", "goal-confirm-checks-scope", "goal-confirm-condition"] {
        assert!(label(cx, window, gone).is_none(), "{gone}");
    }
    assert_eq!(cx.read(|cx| inputs.fields(cx)).continuations, "40");
    cx.update_window(window, |_, w, _| assert_eq!(w.find("goal-cancel").focused(), Some(true))).unwrap();

    // Relances illisibles : refus montré, aucun appel.
    cx.update_window(window, |_, w, cx| {
        inputs.checks.update(cx, |s, cx| s.set_value("cargo test -p inser-agents", w, cx));
        inputs.continuations.update(cx, |s, cx| s.set_value("deux", w, cx));
        inputs.minutes.update(cx, |s, cx| s.set_value("30", w, cx));
    })
    .unwrap();
    click(cx, window, "goal-confirm-ok");
    assert!(label(cx, window, "goal-confirm-error").unwrap().starts_with("Continuations"));
    // Le refus est entre les champs et les boutons, tout contre eux.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let at = |id: &'static str| w.find(id).bounds();
        let (tokens, error, ok) = (at("goal-field-tokens"), at("goal-confirm-error"), at("goal-confirm-ok"));
        assert!(error.top() >= tokens.bottom() && error.bottom() <= ok.top(), "{error:?}");
        assert!(ok.top() - error.bottom() < gpui_kit::px(24.0), "{error:?} {ok:?}");
        assert!(error.top() >= at("goal-confirm-consumption").bottom());
    })
    .unwrap();
    assert!(mock.calls_to("harness_goal_set").is_empty());

    // Le clavier agit dans les champs du dialogue (frappe, effacement).
    cx.update_window(window, |_, w, cx| {
        inputs.continuations.update(cx, |s, cx| s.set_value("2", w, cx));
        w.focus(&inputs.tokens.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("90000", cx);
        w.press("backspace", cx);
    })
    .unwrap();
    assert_eq!(inputs.tokens.read_with(cx, |s, _| s.value().to_string()), "9000");
    assert!(composer.read_with(cx, |c, _| c.defining.is_some()), "Entrée ou frappe dans un champ ne referment rien");

    // Refus du harness : montré dans le dialogue, brouillon et mode gardés, rien de réessayé.
    host.lock().refuse_next_set = Some("paramètres invalides : checks".into());
    click(cx, window, "goal-confirm-ok");
    assert_eq!(label(cx, window, "goal-confirm-error").as_deref(), Some("The goal request failed: Paramètres invalides : checks."));
    assert_eq!(mock.calls_to("harness_goal_set").len(), 1);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), "Rends la CI verte");
    assert!(drafts.read_with(cx, |d, _| d.goal_mode("a")));

    // Double confirmation : une seule demande part.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("goal-confirm-ok", cx);
        composer.update(cx, |c, cx| c.confirm_definition(cx));
    })
    .unwrap();
    cx.run_until_parked();
    let sets = mock.calls_to("harness_goal_set");
    assert_eq!(sets.len(), 2, "{sets:?}");
    let key = &sets[1]["idempotencyKey"];
    assert!(key.is_string() && *key != sets[0]["idempotencyKey"], "un refus est fini : une autre demande, une autre clé");
    assert_eq!(
        sets[1],
        json!({"taskId": "a", "objective": "Rends la CI verte", "checks": ["cargo test -p inser-agents"], "limits": {"continuations": 2, "seconds": 1800, "tokens": 9000}, "attended": true, "idempotencyKey": key})
    );

    // Défini : dialogue fermé, aucun message `/goal`, brouillon vidé, mode Objectif éteint.
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()));
    assert!(mock.calls_to("harness_send").is_empty() && mock.calls_to("harness_start").is_empty());
    assert!(store.read_with(cx, |s, _| s.queues.get("a").is_none_or(|q| q.items.is_empty())));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), "");
    assert!(!drafts.read_with(cx, |d, _| d.goal_mode("a")));

    // La carte de l'objectif défini par RPC se pose au-dessus du compositeur.
    let ts = store.read_with(cx, |s, _| s.goals["a"].goal.as_ref().map(|g| g.created_ms)).expect("objectif relu");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("composer-goal-dock").is_some());
    })
    .unwrap();
    assert_eq!(label(cx, window, &format!("goal-outcome-{ts}")).as_deref(), Some("In progress"));
    assert_eq!(label(cx, window, &format!("goal-usage-{ts}")).as_deref(), Some("Continuation 0 of 2 · less than 1 min of 30 min · 9K tokens at most"));
    assert!(label(cx, window, &format!("goal-detail-{ts}")).is_none());

    // Pause : rien ne repart seul, la pastille le dit une fois.
    click(cx, window, "goal-Mettre en pause");
    assert_eq!(store.read_with(cx, |s, _| s.goals["a"].goal.as_ref().map(|g| g.status)), Some(GoalStatus::Paused));
    assert_eq!(label(cx, window, &format!("goal-outcome-{ts}")).as_deref(), Some("Paused"));
    assert!(label(cx, window, &format!("goal-detail-{ts}")).is_none());
    assert_eq!(host.lock().continuations("a"), 0);

    // Reprendre ouvre la confirmation sur l'état montré ; Annuler n'envoie rien.
    mock.clear_calls();
    click(cx, window, "goal-Reprendre");
    assert_eq!(label(cx, window, "goal-confirm-title").as_deref(), Some("Resume this goal?"));
    assert!(label(cx, window, "goal-confirm-stop").is_none());
    assert!(label(cx, window, "goal-confirm-limit-continuations").unwrap().contains("0 of 2"));
    assert_eq!(label(cx, window, "goal-confirm-check-0").as_deref(), Some("cargo test -p inser-agents"));
    click(cx, window, "goal-cancel");
    assert!(label(cx, window, "goal-confirm-title").is_none());
    assert!(mock.calls().iter().all(|(m, _)| !m.starts_with("harness_goal")));

    // Accord donné : l'état est relu, puis une seule reprise part.
    click(cx, window, "goal-Reprendre");
    click(cx, window, "goal-confirm-ok");
    let order: Vec<String> = mock.calls().into_iter().map(|(m, _)| m).filter(|m| m.starts_with("harness_goal")).collect();
    assert_eq!(order.first().map(String::as_str), Some("harness_goal_get"), "{order:?}");
    assert_eq!(mock.calls_to("harness_goal_control").len(), 1);
    assert_eq!(store.read_with(cx, |s, _| s.goals["a"].goal.as_ref().map(|g| g.status)), Some(GoalStatus::Active));
    assert_eq!(host.lock().continuations("a"), 1);
    assert!(mock.calls_to("harness_send").is_empty());
}

// « hôte qui change pendant la saisie : aucun repli vers /goal ; l'ancien transport seul offert
// garde la confirmation et le message /goal d'avant »
#[gpui_kit::test]
fn ancien_transport_garde_goal_et_aucun_repli_silencieux(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let host = Arc::default();
    install_goal_host(&mock, Arc::clone(&host));
    let store = setup(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, _| s.rpc_protocol = Some(3));
    let (window, composer) = open(cx);
    submit_goal(cx, &store, window, &composer, "Rends la CI verte");
    assert!(composer.read_with(cx, |c, _| c.defining.is_some()));
    // L'hôte cesse d'annoncer la définition pendant la saisie : refus expliqué, rien ne part.
    store.update(cx, |s, _| s.harness_methods = Some(["harness_goal_get", "harness_goal_control"].map(String::from).into()));
    click(cx, window, "goal-confirm-ok");
    assert!(label(cx, window, "goal-confirm-error").unwrap().contains("harness_goal_set"));
    assert!(mock.calls_to("harness_goal_set").is_empty());
    assert!(store.read_with(cx, |s, _| s.queues.get("a").is_none_or(|q| q.items.is_empty())));
    assert!(host.lock().get("a").unwrap().is_none());
    click(cx, window, "goal-cancel");
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()));
    // Ancien transport seul offert : la confirmation d'avant, puis le message `/goal`.
    submit_goal(cx, &store, window, &composer, "");
    assert!(composer.read_with(cx, |c, _| c.defining.is_none() && c.asked.is_some()));
    assert_eq!(label(cx, window, "goal-confirm-ok").as_deref(), Some("Start goal"));
    assert!(label(cx, window, "goal-confirm-session").is_none());
    assert!(label(cx, window, "goal-field-checks").is_none(), "aucun champ de limite attribué à l'ancien transport");
    click(cx, window, "goal-confirm-ok");
    let sent: Vec<String> = store.read_with(cx, |s, _| s.queues.get("a").map(|q| q.items.iter().map(|m| m.text.clone()).collect()).unwrap_or_default());
    assert_eq!(sent, ["/goal Rends la CI verte"]);
    assert!(mock.calls_to("harness_goal_set").is_empty());
}

fn set_files(cx: &mut TestAppContext, drafts: &Entity<DraftsStore>, files: Vec<inser_agents::compose::drafts::DraftFile>) {
    drafts.update(cx, |d, cx| {
        let mut draft = d.draft("a");
        draft.files = files;
        d.set_draft("a", draft, cx);
    });
}

// Revue INT-64 : `harness_goal_set` ne porte que l'objectif, ses contrôles et ses limites. Une
// pièce jointe du brouillon n'est jamais omise en silence : l'envoi est bloqué avec une
// explication, avant le formulaire comme à sa confirmation ; rien ne part, rien n'est vidé.
#[gpui_kit::test]
fn objectif_structure_refuse_les_pieces_du_brouillon(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let host = Arc::default();
    install_goal_host(&mock, Arc::clone(&host));
    let store = setup(cx, &mock, &GOAL_METHODS);
    let drafts = cx.update(DraftsStore::global);
    let (window, composer) = open(cx);
    let file = inser_agents::compose::drafts::DraftFile { name: "journal.txt".into(), size: 1, content: "data:,x".into() };
    set_files(cx, &drafts, vec![file.clone()]);
    // Saisie puis Entrée dans deux trames : la saisie n'efface pas le refus après coup.
    store.update(cx, |s, cx| s.arm_goal_draft("a", true, cx));
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Rends la CI verte", cx);
    })
    .unwrap();
    cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
    cx.run_until_parked();
    let refusal = composer.read_with(cx, |c, _| c.refusal.clone().map(|r| r.0));
    assert!(refusal.as_deref().is_some_and(|r| r.contains("attachments")), "{refusal:?}");
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()), "aucun formulaire");
    assert!(mock.calls_to("harness_goal_set").is_empty() && mock.calls_to("harness_send").is_empty());
    let draft = drafts.read_with(cx, |d, _| d.draft("a"));
    assert_eq!((draft.text.as_str(), draft.files.len()), ("Rends la CI verte", 1), "brouillon intact");

    // Sans pièce, le formulaire s'ouvre ; une pièce jointe pendant la saisie bloque la confirmation.
    set_files(cx, &drafts, vec![]);
    submit_goal(cx, &store, window, &composer, "");
    let inputs = composer.read_with(cx, |c, _| c.defining.as_ref().map(|f| f.inputs.clone())).expect("formulaire ouvert");
    cx.update_window(window, |_, w, cx| {
        inputs.checks.update(cx, |s, cx| s.set_value("cargo test -p inser-agents", w, cx));
        inputs.continuations.update(cx, |s, cx| s.set_value("2", w, cx));
        inputs.minutes.update(cx, |s, cx| s.set_value("30", w, cx));
    })
    .unwrap();
    set_files(cx, &drafts, vec![file]);
    click(cx, window, "goal-confirm-ok");
    assert!(label(cx, window, "goal-confirm-error").is_some_and(|e| e.contains("attachments")));
    assert!(mock.calls_to("harness_goal_set").is_empty());
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").files.len()), 1);

    // Pièce retirée : la définition part, une seule fois.
    set_files(cx, &drafts, vec![]);
    click(cx, window, "goal-confirm-ok");
    assert_eq!(mock.calls_to("harness_goal_set").len(), 1);
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()));
}

// Vu dans l'app sur un objectif bloqué : la raison écrite deux fois, dont une derrière un « · »
// orphelin, relances et durée deux fois avec deux valeurs, « 0 consommés » et un coût « Inconnu ».
// La carte, dans chaque état et dans les deux langues : la pastille, deux lignes au plus, rien
// deux fois, rien d'inconnu, et ses boutons.
#[gpui_kit::test]
fn la_carte_ne_dit_rien_deux_fois(cx: &mut TestAppContext) {
    use inser_agents::harness::GoalState;
    use inser_core::i18n::{Language, with_language};
    let store = setup(cx, &MockHarness::new(MockOptions::instant()), &GOAL_METHODS);
    let (window, _) = open(cx);
    let now = inser_agents::now_ms();
    let ts = now - 65_000;
    let long = "Il manque le mot de passe que Marie a donné par téléphone.\nDemande-le-lui.";
    let spent = "limit reached: continuations";
    let both = ["goal-Reprendre", "goal-Effacer"];
    for (status, reason, continuations, tokens, cost, buttons) in [
        ("active", None, 0, 0, None, &["goal-Mettre en pause", "goal-Effacer"][..]),
        ("active", Some(spent), 3, 48_200, Some(0.42), &["goal-Mettre en pause", "goal-Effacer"]),
        ("paused", Some("paused"), 1, 12_480, Some(0.42), &both),
        ("paused", Some("session closed: resume to continue"), 1, 12_480, None, &both),
        ("paused", Some("the turn could not start: codex exited"), 1, 0, None, &both),
        ("blocked", Some(long), 1, 12_480, Some(0.42), &both),
        ("blocked", None, 1, 0, None, &both),
        ("budget_limited", Some(spent), 3, 48_200, Some(1.5), &["goal-Effacer"]),
        ("completed", Some("done, no check declared"), 1, 12_480, Some(0.42), &[]),
        ("completed", None, 0, 12_480, None, &[]),
        ("error", Some("three turns in a row with no action and no answer"), 2, 900, None, &[]),
    ] {
        let mut state = json!({
            "id": "g1", "objective": "Lis le coffre", "checks": [], "status": status, "reason": reason, "createdMs": ts,
            "limits": { "continuations": 3, "seconds": 14_400, "tokens": null }, "continuations": continuations, "tokensUsed": tokens,
        });
        if let Some(cost) = cost {
            state["costUsd"] = json!(cost);
        }
        let goal: GoalState = serde_json::from_value(state).unwrap();
        store.update(cx, |s, cx| {
            s.goals.entry("a".into()).or_default().goal = Some(goal);
            cx.notify();
        });
        for language in [Language::English, Language::French] {
            with_language(language, || {
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    let case = format!("{status} {reason:?} {language:?}");
                    let text = |id: &str| w.try_find(SharedString::from(format!("{id}-{ts}"))).and_then(|e| e.label().map(String::from));
                    for gone in ["goal-stop", "goal-limit-continuations", "goal-limit-duration", "goal-limit-tokens", "goal-limit-cost"] {
                        assert!(text(gone).is_none(), "{case} : {gone}");
                    }
                    let (badge, detail, usage) = (text("goal-outcome").expect("état"), text("goal-detail"), text("goal-usage").expect("consommation"));
                    let lines: Vec<String> = [Some(badge), detail.clone(), Some(usage.clone())].into_iter().flatten().collect();
                    let mut seen = std::collections::BTreeSet::new();
                    for part in lines.iter().flat_map(|l| l.split(" · ")) {
                        let part = part.trim_matches(['.', ' ']).to_lowercase();
                        assert!(!part.is_empty(), "{case} : séparateur orphelin dans {lines:?}");
                        assert!(seen.insert(part.clone()), "{case} : « {part} » deux fois dans {lines:?}");
                    }
                    let all = lines.join(" · ").to_lowercase();
                    for unknown in ["unknown", "inconnu", "announced", "annoncé", " 0 tokens", " 0 jetons", "0 consommé"] {
                        assert!(!all.contains(unknown), "{case} : {unknown} dans {lines:?}");
                    }
                    for unit in ["min", "jetons", "tokens", "$"] {
                        assert!(all.matches(unit).count() <= 1, "{case} : {unit} dans {lines:?}");
                    }
                    assert_eq!(usage.contains('$'), cost.is_some(), "{case} : {usage}");
                    assert_eq!(usage.contains("tokens") || usage.contains("jetons"), tokens > 0, "{case} : {usage}");
                    assert!(detail.is_none_or(|d| !d.contains('\n')), "{case} : une seule ligne");
                    // Une ligne chacune, sous l'objectif, l'une sous l'autre.
                    let height = w.find(SharedString::from(format!("goal-usage-{ts}"))).bounds().size.height;
                    if let Some(shown) = w.try_find(SharedString::from(format!("goal-detail-{ts}"))) {
                        assert_eq!(shown.bounds().size.height, height, "{case}");
                    }
                    for id in ["goal-Mettre en pause", "goal-Reprendre", "goal-Effacer"] {
                        assert_eq!(w.try_find(id).is_some(), buttons.contains(&id), "{case} : {id}");
                    }
                })
                .unwrap();
            });
        }
    }
    // Le texte vu dans l'app, une fois corrigé.
    store.update(cx, |s, cx| {
        let goal = json!({
            "id": "g1", "objective": "Lis le coffre", "status": "blocked", "reason": "Il manque le mot de passe.", "createdMs": ts,
            "limits": { "continuations": 3, "seconds": 14_400, "tokens": null }, "continuations": 1, "tokensUsed": 0,
        });
        s.goals.entry("a".into()).or_default().goal = Some(serde_json::from_value(goal).unwrap());
        cx.notify();
    });
    with_language(Language::French, || {
        assert_eq!(label(cx, window, &format!("goal-outcome-{ts}")).as_deref(), Some("Bloqué"));
        assert_eq!(label(cx, window, &format!("goal-detail-{ts}")).as_deref(), Some("Il manque le mot de passe."));
        assert_eq!(label(cx, window, &format!("goal-usage-{ts}")).as_deref(), Some("Relance 1 sur 3 · 1 min sur 4 h"));
    });
}
