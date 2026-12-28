//! `store.test.ts` : état de vue (volets, historique, réglages, panneaux), réducteur, écran gardé,
//! journal relu, catalogue et archivage — sans tours simulés.

use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::json;

use super::common::*;
use crate::catalog::CatalogEntry;
use crate::harness::*;
use crate::review::tabs::{ReviewTab, ReviewTabs, active_tab, tab_key, tabs_of};
use crate::settings::pages::{NamedPage, SettingsPage};
use crate::store::*;
use crate::toasts::activate_toast;

fn named(p: NamedPage) -> SettingsPage {
    SettingsPage::Named(p)
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

// historique : précédent et suivant parcourent les vues et les tâches
#[gpui_kit::test]
fn historique_precedent_et_suivant(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.show_board(cx);
        s.open_session(C, false, cx);
        s.go_back(cx);
    });
    assert_eq!(read(&s, cx, |s| s.view), View::Board);
    act(&s, cx, |s, cx| s.go_back(cx));
    assert_eq!(read(&s, cx, |s| s.view), View::Sessions);
    assert_eq!(read(&s, cx, |s| s.panes.clone()), ids(&[A, B]));
    assert!(read(&s, cx, |s| s.past.is_empty()));
    act(&s, cx, |s, cx| {
        s.go_forward(cx);
        s.go_forward(cx);
    });
    assert_eq!(read(&s, cx, |s| s.panes.clone()), ids(&[C, B]));
    assert!(read(&s, cx, |s| s.future.is_empty()));
    // Une nouvelle navigation efface la suite ; rester au même endroit n'ajoute rien.
    act(&s, cx, |s, cx| {
        s.go_back(cx);
        s.new_session(None, cx);
    });
    assert!(read(&s, cx, |s| s.future.is_empty()));
    let depth = read(&s, cx, |s| s.past.len());
    act(&s, cx, |s, cx| s.new_session(None, cx));
    assert_eq!(read(&s, cx, |s| s.past.len()), depth);
}

#[gpui_kit::test]
fn historique_distingue_deux_brouillons_isoles_du_meme_projet(cx: &mut TestAppContext) {
    let store = fresh(cx);
    act(&store, cx, |s, cx| {
        s.new_session(Some("/projet".into()), cx);
        assert!(s.open_draft(DraftSlot::Second, Some("/projet".into()), cx));
        s.go_back(cx);
        assert_eq!(s.draft_slot(0), Some(DraftSlot::Primary));
        assert_eq!(s.draft_repo.as_deref(), Some("/projet"));
        s.go_forward(cx);
        assert_eq!(s.draft_slot(0), Some(DraftSlot::Second));
        assert_eq!(s.draft_project(DraftSlot::Second).map(String::as_str), Some("/projet"));
    });
}

#[gpui_kit::test]
fn historique_reglages_pages_et_bifurcation(cx: &mut TestAppContext) {
    let store = fresh(cx);
    let drafts = cx.update(crate::compose::drafts::DraftsStore::global);
    act(&store, cx, |s, cx| {
        assert_eq!(s.history_available(drafts.read(cx)), (false, false));
        s.show_board(cx);
        s.open_settings(Some(named(NamedPage::Appearance)), cx);
        s.show_settings_page(named(NamedPage::Harness), cx);
        s.show_settings_page(named(NamedPage::Harness), cx);
        assert_eq!(s.past.len(), 3);
        assert!(s.screen_json().get("settingsPage").is_none());
        s.go_back(cx);
        assert_eq!(s.settings_page, named(NamedPage::Appearance));
        assert_eq!(s.history_available(drafts.read(cx)), (true, true));
        s.go_back(cx);
        assert_eq!(s.view, View::Board);
        s.go_forward(cx);
        assert_eq!(s.settings_page, named(NamedPage::Appearance));
        s.go_forward(cx);
        assert_eq!(s.settings_page, named(NamedPage::Harness));
        s.go_back(cx);
        s.show_settings_page(named(NamedPage::Defaults), cx);
        assert_eq!(s.history_available(drafts.read(cx)), (true, false));
        s.go_forward(cx);
        assert_eq!(s.settings_page, named(NamedPage::Defaults));
    });
}

#[gpui_kit::test]
fn historique_ne_propose_que_les_destinations_accessibles(cx: &mut TestAppContext) {
    let store = fresh(cx);
    with_panes(&store, cx);
    let drafts = cx.update(crate::compose::drafts::DraftsStore::global);
    act(&store, cx, |s, cx| {
        s.panes = ids(&[A]);
        s.open_session(B, false, cx);
        s.open_session(C, false, cx);
        s.deleting.insert(B.into());
        assert_eq!(s.history_available(drafts.read(cx)), (true, false));
        s.go_back(cx);
        assert_eq!(s.panes, [A]);
        assert_eq!(s.history_available(drafts.read(cx)), (false, true));
        assert!(s.detach_session(C, cx));
        let before = (s.screen(), s.past.clone(), s.future.clone());
        assert_eq!(s.history_available(drafts.read(cx)), (false, false));
        s.go_forward(cx);
        assert_eq!((s.screen(), s.past.clone(), s.future.clone()), before);
        assert!(s.forget_detached(C, cx));
        s.tasks.shift_remove(C);
        assert_eq!(s.history_available(drafts.read(cx)), (false, false));
        s.open_settings(Some(SettingsPage::engine("absent")), cx);
        s.show_settings_page(named(NamedPage::Models), cx);
        s.harness_methods = Some(Default::default());
        s.show_board(cx);
        s.go_back(cx);
        assert_eq!(s.view, View::Sessions);
        assert_eq!(s.panes, [A]);
    });
}

// ouvrir une tâche remplace le volet actif et passe en vue sessions
#[gpui_kit::test]
fn ouvrir_remplace_le_volet_actif(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| s.open_session(C, false, cx));
    assert_eq!(read(&s, cx, |s| (s.view, s.panes.clone(), s.active)), (View::Sessions, ids(&[C, B]), 0));
}

// le mode Agents s'ouvre sur le fil et son compositeur
#[gpui_kit::test]
fn s_ouvre_sur_le_fil(cx: &mut TestAppContext) {
    let s = fresh(cx);
    assert_eq!(read(&s, cx, |s| (s.view, s.panes.len())), (View::Sessions, 0));
}

// réglages : ouverts depuis le board ou les volets, refermés vers la vue précédente
#[gpui_kit::test]
fn reglages_ouverts_et_refermes(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| {
        s.show_board(cx);
        s.open_settings(None, cx);
    });
    assert_eq!(read(&s, cx, |s| s.view), View::Settings);
    act(&s, cx, |s, cx| {
        s.open_settings(None, cx);
        s.close_settings(cx);
    });
    assert_eq!(read(&s, cx, |s| s.view), View::Board);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.open_session(A, false, cx);
        s.toggle_settings(cx);
    });
    assert_eq!(read(&s, cx, |s| s.view), View::Settings);
    act(&s, cx, |s, cx| s.toggle_settings(cx));
    assert_eq!(read(&s, cx, |s| s.view), View::Sessions);
    act(&s, cx, |s, cx| s.close_settings(cx));
    assert_eq!(read(&s, cx, |s| s.view), View::Sessions);
}

// réglages : Board ou une tâche en sortent
#[gpui_kit::test]
fn reglages_board_ou_tache_en_sortent(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.open_settings(None, cx);
        s.show_board(cx);
    });
    assert_eq!(read(&s, cx, |s| s.view), View::Board);
    act(&s, cx, |s, cx| {
        s.open_settings(None, cx);
        s.open_session(C, false, cx);
    });
    assert_eq!(read(&s, cx, |s| s.view), View::Sessions);
}

// réglages : page « Nouvelles sessions » à l'ouverture, page demandée sinon
#[gpui_kit::test]
fn reglages_page_a_l_ouverture(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| s.open_settings(None, cx));
    assert_eq!(read(&s, cx, |s| s.settings_page.clone()), named(NamedPage::Defaults));
    act(&s, cx, |s, cx| {
        s.show_settings_page(SettingsPage::engine("claude"), cx);
        s.close_settings(cx);
        s.open_settings(None, cx);
    });
    assert_eq!(read(&s, cx, |s| s.settings_page.clone()), named(NamedPage::Defaults));
    act(&s, cx, |s, cx| s.open_settings(Some(named(NamedPage::Engines)), cx));
    assert_eq!(read(&s, cx, |s| s.settings_page.clone()), named(NamedPage::Engines));
    act(&s, cx, |s, cx| {
        s.close_settings(cx);
        s.open_settings(Some(SettingsPage::engine("codex")), cx);
    });
    assert_eq!(read(&s, cx, |s| (s.view, s.settings_page.clone())), (View::Settings, SettingsPage::engine("codex")));
}

// réglages : la page d'un moteur déplie la liste des moteurs
#[gpui_kit::test]
fn reglages_page_moteur_deplie(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| {
        s.open_settings(None, cx);
        s.toggle_settings_engines(None, cx);
    });
    assert!(!read(&s, cx, |s| s.settings_engines_open));
    act(&s, cx, |s, cx| s.show_settings_page(named(NamedPage::Engines), cx));
    assert!(!read(&s, cx, |s| s.settings_engines_open));
    act(&s, cx, |s, cx| s.show_settings_page(SettingsPage::engine("claude"), cx));
    assert!(read(&s, cx, |s| s.settings_engines_open));
    act(&s, cx, |s, cx| s.toggle_settings_engines(Some(true), cx));
    assert!(read(&s, cx, |s| s.settings_engines_open));
}

// sans volet, ouvrir une tâche crée le premier
#[gpui_kit::test]
fn sans_volet_ouvrir_cree_le_premier(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| s.open_session(A, false, cx));
    assert_eq!(read(&s, cx, |s| (s.panes.clone(), s.view)), (ids(&[A]), View::Sessions));
}

// Alt+clic ouvre dans l'autre volet et l'active
#[gpui_kit::test]
fn alt_clic_autre_volet(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| s.open_session(C, true, cx));
    assert_eq!(read(&s, cx, |s| (s.panes.clone(), s.active)), (ids(&[A, C]), 1));
}

// Alt+clic en un volet divise côte à côte
#[gpui_kit::test]
fn alt_clic_en_un_volet_divise(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.set_layout(Layout::One, cx);
        s.open_session(C, true, cx);
    });
    assert_eq!(read(&s, cx, |s| (s.layout, s.panes.clone(), s.active)), (Layout::Cols, ids(&[A, C]), 1));
}

// une tâche déjà affichée reçoit le focus au lieu d'être dupliquée
#[gpui_kit::test]
fn tache_affichee_recoit_le_focus(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| s.open_session(B, false, cx));
    assert_eq!(read(&s, cx, |s| (s.panes.clone(), s.active)), (ids(&[A, B]), 1));
}

// fermer un volet repasse en un volet ; diviser rouvre la tâche la plus récente
#[gpui_kit::test]
fn fermer_puis_diviser(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| s.close_pane(0, cx));
    assert_eq!(read(&s, cx, |s| (s.layout, s.panes.clone())), (Layout::One, ids(&[B])));
    act(&s, cx, |s, cx| s.split_pane(0, cx));
    assert_eq!(read(&s, cx, |s| (s.layout, s.panes.clone(), s.active)), (Layout::Cols, ids(&[B, C]), 1));
}

#[gpui_kit::test]
fn volet_vierge_ne_prend_pas_une_autre_tache_et_se_remplit_a_la_demande(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.set_layout(Layout::One, cx);
        s.add_pane(cx);
        assert!(s.is_split() && s.has_draft_pane());
        assert_eq!(s.shown_panes(), [A]);
        assert_eq!(s.active_pane(), 1);
        assert!(s.shown_panes().get(s.active_pane()).is_none());
        s.set_layout(Layout::Rows, cx);
        assert!(s.has_draft_pane());
        let saved = parse_screen(&s.screen_json());
        assert_eq!(saved.draft_panes, [DraftPane { at: 1, slot: DraftSlot::Primary }]);
        assert_eq!(saved.panes, Some(ids(&[A])));
        s.open_session(C, false, cx);
        assert_eq!(s.shown_panes(), [A, C]);
        assert!(!s.has_draft_pane());
        assert_eq!(s.active_pane(), 1);
        s.go_back(cx);
        assert!(s.has_draft_pane());
        assert_eq!(s.active_pane(), 1);
        s.go_back(cx);
        assert!(!s.is_split());
        assert_eq!(s.panes, [A, B]);
        s.go_forward(cx);
        assert!(s.has_draft_pane());
        s.close_pane(0, cx);
        assert!(s.panes.is_empty() && !s.is_split());
    });
}

#[gpui_kit::test]
fn volet_vierge_deplace_garde_sa_place_et_son_focus(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.set_layout(Layout::One, cx);
        s.swap_panes(cx);
        assert_eq!(s.panes, [A, B]);
        s.add_pane(cx);
        s.swap_panes(cx);
        assert_eq!(s.pane_order(), [1, 0]);
        assert_eq!(s.active_pane(), 1);
        assert_eq!(parse_screen(&s.screen_json()).draft_panes[0].at, 0);
        s.set_layout(Layout::One, cx);
        s.set_layout(Layout::Rows, cx);
        assert_eq!(s.pane_order(), [1, 0]);
        s.focus_pane(1, cx);
        s.open_session(C, false, cx);
        assert_eq!(s.shown_panes(), [C, A]);
        assert_eq!(s.active_pane(), 0);
        s.go_back(cx);
        assert_eq!(s.pane_order(), [1, 0]);
        assert_eq!(s.active_pane(), 1);
        s.close_pane(1, cx);
        s.add_pane(cx);
        assert_eq!(s.pane_order(), [0, 1]);
    });
    let migrated = parse_screen(&json!({"draftFirst": true, "draftPane": true, "panes": [A]}));
    assert_eq!(migrated.draft_panes, [DraftPane { at: 0, slot: DraftSlot::Primary }]);
    assert!(parse_screen(&json!({"draftFirst": true, "panes": [A]})).draft_panes.is_empty());
    assert!(parse_screen(&json!({"draftFirst": true, "draftPane": true, "panes": [A, B]})).draft_panes.is_empty());
}

#[gpui_kit::test]
fn autre_volet_depuis_le_brouillon_conserve_ce_brouillon(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.set_layout(Layout::One, cx);
        s.add_pane(cx);
        s.open_session(C, true, cx);
        assert_eq!(s.shown_panes(), [C]);
        assert!(s.has_draft_pane());
        assert_eq!(s.active_pane(), 0);
        s.open_session(A, true, cx);
        assert_eq!(s.shown_panes(), [C, A]);
        assert_eq!(s.active_pane(), 1);
    });
}

#[gpui_kit::test]
fn volet_vierge_disposition_et_fermeture_sans_seconde_session(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| {
        s.tasks.insert(A.into(), view(A));
        s.open_session(A, false, cx);
        assert!(!s.is_split());
        s.set_layout(Layout::Rows, cx);
        assert!(s.has_draft_pane());
        s.set_layout(Layout::One, cx);
        assert!(!s.is_split());
        assert_eq!(s.active_pane(), 0);
        s.set_layout(Layout::Cols, cx);
        assert!(s.has_draft_pane());
        s.close_pane(1, cx);
        assert!(!s.has_draft_pane());
        assert_eq!(s.shown_panes(), [A]);
        s.add_pane(cx);
        assert!(s.detach_session(A, cx));
        assert!(!s.is_split());
        s.open_session(B, false, cx);
        assert_eq!(s.shown_panes(), [B]);
        assert!(!s.has_draft_pane());
    });
    for panes in [json!([]), json!([A, B]), json!([A, A]), json!(["?"])] {
        assert!(parse_screen(&json!({"draftPane": true, "panes": panes})).draft_panes.is_empty());
    }
}

// en un volet, seul le premier s'affiche et l'actif est borné
#[gpui_kit::test]
fn en_un_volet_seul_le_premier(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, _| {
        s.layout = Layout::One;
        s.active = 1;
    });
    assert_eq!(read(&s, cx, |s| (s.shown_panes(), s.active_pane())), (ids(&[A]), 0));
}

fn entry(seq: i64, role: Role, text: &str) -> Entry {
    Entry { v: 1, seq, ts_ms: 0, turn: None, role, message: None, content: vec![Block::text(text)], origin: None }
}

// réducteur : un delta s'accumule puis l'entrée définitive le remplace
#[test]
fn reducteur_delta_puis_entree() {
    let mut tasks = indexmap::IndexMap::new();
    tasks.insert(A.to_string(), view(A));
    let mut logs = std::collections::HashMap::new();
    let mut cards = indexmap::IndexMap::new();
    let delta = |text: &str| Update::Delta { task_id: A.into(), kind: DeltaKind::Text, text: text.into() };
    apply_update(&mut tasks, &mut logs, &mut cards, &delta("Bon"));
    apply_update(&mut tasks, &mut logs, &mut cards, &delta("jour"));
    assert_eq!(logs[A].delta, Some(Delta { kind: DeltaKind::Text, text: "Bonjour".into() }));
    let entries = Update::Entries { task_id: A.into(), seq: 3, entries: vec![entry(3, Role::Assistant, "Bonjour")] };
    apply_update(&mut tasks, &mut logs, &mut cards, &entries);
    assert_eq!(logs[A].delta, None);
    // Même seq : ignoré.
    assert!(!apply_update(&mut tasks, &mut logs, &mut cards, &entries));
    assert_eq!(logs[A].entries.len(), 1);
    // Status d'une tâche inconnue : rien.
    let unknown = Update::Status { task_id: "desk-inconnue-000".into(), state: TaskState::Idle, error: None };
    assert!(!apply_update(&mut tasks, &mut logs, &mut cards, &unknown));
}

#[test]
fn deltas_longs_unicode_puis_changement_de_nature() {
    let (mut tasks, mut logs, mut cards) = (Default::default(), Default::default(), Default::default());
    let delta = |kind, s: &str| Update::Delta { task_id: A.into(), kind, text: s.into() };
    let reasoning = delta(DeltaKind::Reasoning, "Été 🧭");
    for _ in 0..1000 {
        apply_update(&mut tasks, &mut logs, &mut cards, &reasoning);
    }
    assert_eq!(logs[A].delta.as_ref().unwrap().text, "Été 🧭".repeat(1000));
    apply_update(&mut tasks, &mut logs, &mut cards, &delta(DeltaKind::Text, "Du texte"));
    assert_eq!(logs[A].delta, Some(Delta { kind: DeltaKind::Text, text: "Du texte".into() }));
}

/// « Writing the sub-agents' instructions… » (aperçu du Kernel) s'efface quand les sous-agents partent :
/// le fil dit alors combien il en attend. Le texte d'une réponse en flux, lui, n'est jamais coupé.
#[test]
fn le_depart_des_sous_agents_clot_l_apercu_de_reflexion() {
    use crate::harness::{Block, Executor};
    let started = Block::Agent { agent_id: "d-1".into(), step: "started".into(), engine: None, agent: None, title: None, text: None, ok: None };
    let call = |name: &str| Block::ToolUse { id: "d".into(), name: name.into(), input: json!({}), executor: Executor::Harness };
    for (kind, block, kept) in [
        (DeltaKind::Reasoning, call("delegate"), false),
        (DeltaKind::Reasoning, started.clone(), false),
        (DeltaKind::Reasoning, call("run_code"), true),
        (DeltaKind::Text, call("delegate"), true),
        (DeltaKind::Text, started, true),
    ] {
        let (mut tasks, mut logs, mut cards) = (Default::default(), Default::default(), Default::default());
        apply_update(&mut tasks, &mut logs, &mut cards, &Update::Delta { task_id: A.into(), kind, text: "…".into() });
        let entry = Entry { v: 1, seq: 1, ts_ms: 1, turn: Some(1), role: Role::Assistant, message: None, content: vec![block.clone()], origin: None };
        apply_update(&mut tasks, &mut logs, &mut cards, &Update::Entries { task_id: A.into(), seq: 1, entries: vec![entry] });
        assert_eq!(logs[A].delta.is_some(), kept, "{kind:?} {block:?}");
    }
}

// fournisseurs : un message qui citerait la clé est expurgé avant d'entrer dans l'état
#[test]
fn scrub_expurge_la_cle() {
    assert_eq!(scrub("refusée : sk-live-0123456789 invalide", Some("  sk-live-0123456789 ")), "refusée : *** invalide");
    assert_eq!(scrub("rien à cacher", Some("abc")), "rien à cacher");
}

// panneaux : la barre latérale et le panneau de contexte (fermé au premier lancement) se masquent indépendamment
#[gpui_kit::test]
fn panneaux_independants(cx: &mut TestAppContext) {
    let s = fresh(cx);
    assert_eq!(read(&s, cx, |s| (s.nav_open, s.context_open)), (true, false));
    act(&s, cx, |s, cx| s.toggle_context(cx));
    assert_eq!(read(&s, cx, |s| (s.nav_open, s.context_open)), (true, true));
    act(&s, cx, |s, cx| s.toggle_context(cx));
    assert_eq!(read(&s, cx, |s| (s.nav_open, s.context_open)), (true, false));
    act(&s, cx, |s, cx| s.toggle_nav(cx));
    assert_eq!(read(&s, cx, |s| (s.nav_open, s.context_open)), (false, false));
    act(&s, cx, |s, cx| s.toggle_context(cx));
    assert!(read(&s, cx, |s| s.context_open));
    // Fermer (le dernier onglet fermé) : rien si c'est déjà fait.
    act(&s, cx, |s, cx| s.set_context_open(false, cx));
    assert!(!read(&s, cx, |s| s.context_open));
    act(&s, cx, |s, cx| s.set_context_open(false, cx));
    assert!(!read(&s, cx, |s| s.context_open));
}

// le panneau de contexte, ouvert ou fermé, et sa largeur choisie sont gardés et relus au lancement,
// chacun pour soi ; un écran d'avant ces champs : fermé, largeur proportionnelle ; le repli par la
// poignée garde l'état fermé et la largeur d'avant le geste
#[gpui_kit::test]
fn panneau_de_contexte_garde(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let storage = cx.update(|cx| crate::persist::storage(cx));
    let relu = |storage| {
        let s = AgentsStore::from_storage(storage);
        (s.context_open, s.context_width)
    };
    assert_eq!(relu(&storage), (false, None));
    // Ouvert, largeur jamais choisie : `contextOpen` écrit, pas `contextWidth`.
    act(&s, cx, |s, cx| s.toggle_context(cx));
    assert_eq!(storage.get_json(SCREEN_KEY)["contextOpen"], json!(true));
    assert!(storage.get_json(SCREEN_KEY).get("contextWidth").is_none());
    assert_eq!(relu(&storage), (true, None));
    // Largeur choisie : les deux relus.
    act(&s, cx, |s, cx| s.set_context_width(700.0, cx));
    assert_eq!(relu(&storage), (true, Some(700.0)));
    // Repli par la poignée (le glissement a ramené la largeur au minimum) : fermé, largeur d'avant.
    act(&s, cx, |s, cx| {
        s.set_context_width(320.0, cx);
        s.collapse_context(Some(700.0), cx);
    });
    assert_eq!(relu(&storage), (false, Some(700.0)));
    // Rouvert : la largeur d'avant.
    act(&s, cx, |s, cx| s.toggle_context(cx));
    assert_eq!(relu(&storage), (true, Some(700.0)));
    // Écran d'avant ces champs, ou valeurs illisibles : fermé, largeur proportionnelle ; un champ
    // illisible ne gâche pas l'autre.
    for (raw, want) in [
        (json!({"view": "sessions"}), (None, None)),
        (json!({"contextWidth": 400}), (None, Some(400.0))),
        (json!({"contextOpen": true}), (Some(true), None)),
        (json!({"contextOpen": "oui", "contextWidth": 500}), (None, Some(500.0))),
        (json!({"contextOpen": false, "contextWidth": "large"}), (Some(false), None)),
    ] {
        let got = parse_screen(&raw);
        assert_eq!((got.context_open, got.context_width), want, "{raw}");
    }
}

// « Ouvrir les changements » : l'onglet Changements de la session, son volet actif, la colonne ouverte
#[gpui_kit::test]
fn ouvrir_les_changements(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    let (first, second) = read(&s, cx, |s| {
        let shown = s.shown_panes();
        (shown[0].clone(), shown[1].clone())
    });
    act(&s, cx, |s, cx| {
        s.focus_pane(0, cx);
    });
    assert!(!read(&s, cx, |s| s.context_open));
    cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| t.show(&second, ReviewTab::Files, cx)));
    act(&s, cx, |s, cx| s.show_changes(&second, Some("src/a.ts".into()), cx));
    assert!(read(&s, cx, |s| s.context_open));
    assert_eq!(read(&s, cx, |s| s.active), 1);
    let focus = read(&s, cx, |s| s.changes_focus.clone()).unwrap();
    assert_eq!((focus.task_id.as_str(), focus.path.as_deref()), (second.as_str(), Some("src/a.ts")));
    let (key, other) = cx.update(|cx| {
        let tabs = ReviewTabs::global(cx);
        let t = tabs.read(cx);
        (tab_key(active_tab(&tabs_of(&t.sets, &second))), t.sets.contains_key(&first))
    });
    assert_eq!(key, "changes");
    // Les onglets de l'autre session ne bougent pas.
    assert!(!other);
}

// « + » ouvre le fil vide, sans projet ou rattaché à celui choisi
#[gpui_kit::test]
fn plus_ouvre_le_fil_vide(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| s.new_session(None, cx));
    assert_eq!(read(&s, cx, |s| (s.view, s.panes.len(), s.draft_repo.clone())), (View::Sessions, 0, None));
    act(&s, cx, |s, cx| s.new_session(Some("C:/Projets/inser".into()), cx));
    assert_eq!(read(&s, cx, |s| s.draft_repo.clone()), Some("C:/Projets/inser".into()));
}

// l'écran gardé est relu champ par champ ; une valeur inconnue revient au défaut
#[test]
fn ecran_garde_relu_champ_par_champ() {
    let got = parse_screen(&json!({"view": "board", "lastView": "sessions", "layout": "rows", "panes": [A, B], "active": 1, "draftRepo": null}));
    assert_eq!(
        got,
        StoredScreen {
            view: Some(View::Board),
            last_view: Some(WorkView::Sessions),
            layout: Some(Layout::Rows),
            panes: Some(ids(&[A, B])),
            active: Some(1),
            draft_repo: Some(None),
            ..Default::default()
        }
    );
    assert_eq!(
        parse_screen(&json!({"view": "ailleurs", "layout": "grille", "panes": ["pas-une-tache"], "active": 7, "draftRepo": 3})),
        StoredScreen::default()
    );
    assert_eq!(parse_screen(&json!({"panes": [A, B, C]})).panes, Some(ids(&[A, B, C])));
    assert_eq!(parse_screen(&json!({"panes": [A, B, C, A, B]})), StoredScreen::default());
    assert_eq!(parse_screen(&json!("texte")), StoredScreen::default());
    // Largeur de contexte : absente, jamais choisie ; présente (écran d'une version d'avant le
    // défaut proportionnel compris), choisie ; sans plafond fixe, seulement le plancher.
    assert_eq!(parse_screen(&json!({"view": "board"})).context_width, None);
    assert_eq!(parse_screen(&json!({"contextWidth": 400})).context_width, Some(400.0));
    assert_eq!(parse_screen(&json!({"contextWidth": 1500.4})).context_width, Some(1500.0));
    assert_eq!(parse_screen(&json!({"contextWidth": 12})).context_width, Some(320.0));
    assert_eq!(parse_screen(&json!({"contextWidth": "large"})).context_width, None);
}

// AC-1.4 : largeurs bornées (224–360 ; contexte : 320 au moins, plafond au rendu), retrouvées au
// lancement, hors de l'historique
#[gpui_kit::test]
fn largeurs_bornees(cx: &mut TestAppContext) {
    let s = fresh(cx);
    // Le contexte n'a pas de largeur choisie au départ : défaut proportionnel.
    assert_eq!(read(&s, cx, |s| (s.nav_width, s.context_width)), (NAV_WIDTH.initial, None));
    act(&s, cx, |s, cx| s.set_nav_width(100.0, cx));
    assert_eq!(read(&s, cx, |s| s.nav_width), 224.0);
    act(&s, cx, |s, cx| s.set_nav_width(300.6, cx));
    assert_eq!(read(&s, cx, |s| s.nav_width), 301.0);
    // Plus de plafond fixe de 960 px : la place laissée au fil borne au rendu.
    act(&s, cx, |s, cx| s.set_context_width(5000.0, cx));
    assert_eq!(read(&s, cx, |s| s.context_width), Some(5000.0));
    act(&s, cx, |s, cx| s.set_context_width(100.0, cx));
    assert_eq!(read(&s, cx, |s| s.context_width), Some(320.0));
    act(&s, cx, |s, cx| s.set_context_width(f64::NAN, cx));
    assert_eq!(read(&s, cx, |s| s.context_width), Some(320.0));
    // Relues bornées ; une valeur illisible revient au défaut.
    let got = parse_screen(&json!({"navWidth": 500, "contextWidth": 330}));
    assert_eq!((got.nav_width, got.context_width), (Some(360.0), Some(330.0)));
    assert_eq!(parse_screen(&json!({"navWidth": "large", "contextWidth": null})), StoredScreen::default());
    // Changer de largeur n'est pas changer d'écran.
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.show_board(cx);
        s.set_nav_width(250.0, cx);
        s.go_back(cx);
    });
    assert_eq!(read(&s, cx, |s| s.nav_width), 250.0);
}

#[gpui_kit::test]
fn dev_ins_301_proportion_des_volets_gardee_et_reinitialisee(cx: &mut TestAppContext) {
    let storage = crate::persist::Storage::memory();
    let s = cx.update(|cx| {
        crate::persist::set_storage(cx, storage.clone());
        cx.new(|_| AgentsStore::from_storage(&storage))
    });
    with_panes(&s, cx);
    act(&s, cx, |s, cx| s.set_context_width(420.0, cx));
    assert!(storage.get_json(SCREEN_KEY).get("paneLeftRatio").is_none());
    assert_eq!(read(&s, cx, |s| s.pane_left_ratio), None);

    act(&s, cx, |s, cx| s.set_pane_left_ratio(Some(0.375), cx));
    let saved = storage.get_json(SCREEN_KEY);
    assert_eq!(saved["paneLeftRatio"], json!(0.375));
    assert_eq!(AgentsStore::from_storage(&storage).pane_left_ratio, Some(0.375));
    for bad in [0.0, 1.0, -0.5, 1.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        act(&s, cx, |s, cx| s.set_pane_left_ratio(Some(bad), cx));
        assert_eq!(read(&s, cx, |s| s.pane_left_ratio), Some(0.375));
        assert_eq!(storage.get_json(SCREEN_KEY), saved);
    }

    act(&s, cx, |s, cx| s.set_pane_left_ratio(None, cx));
    assert!(storage.get_json(SCREEN_KEY).get("paneLeftRatio").is_none());
    let reopened = AgentsStore::from_storage(&storage);
    assert_eq!(reopened.pane_left_ratio, None);
    assert_eq!(reopened.context_width, Some(420.0));
    assert_eq!(reopened.panes, [A, B]);
}

// largeur du contexte : choisie puis gardée, remise au défaut proportionnel, et repli par la
// poignée qui rend la largeur d'avant le geste
#[gpui_kit::test]
fn largeur_du_contexte_choisie_ou_proportionnelle(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let storage = cx.update(|cx| crate::persist::storage(cx));
    // Jamais choisie : rien d'écrit, relue telle quelle.
    with_panes(&s, cx);
    assert_eq!(AgentsStore::from_storage(&storage).context_width, None);
    // Choisie : gardée et relue.
    act(&s, cx, |s, cx| s.set_context_width(812.0, cx));
    assert_eq!(AgentsStore::from_storage(&storage).context_width, Some(812.0));
    // Double-clic ou Entrée : de nouveau jamais choisie, y compris après relance.
    act(&s, cx, |s, cx| s.reset_context_width(cx));
    assert_eq!(read(&s, cx, |s| s.context_width), None);
    assert_eq!(AgentsStore::from_storage(&storage).context_width, None);
    // Repli : le glissement a ramené la largeur au minimum, le repli remet celle d'avant et ferme
    // par la bascule ; rouvrir la retrouve.
    act(&s, cx, |s, cx| {
        s.set_context_width(700.0, cx);
        s.toggle_context(cx);
        s.set_context_width(320.0, cx);
        s.collapse_context(Some(700.0), cx);
    });
    assert_eq!(read(&s, cx, |s| (s.context_open, s.context_width)), (false, Some(700.0)));
    // Une seconde demande (un autre mouvement du même glissement) ne rouvre rien.
    act(&s, cx, |s, cx| s.collapse_context(Some(320.0), cx));
    assert_eq!(read(&s, cx, |s| (s.context_open, s.context_width)), (false, Some(700.0)));
    act(&s, cx, |s, cx| s.toggle_context(cx));
    assert_eq!(read(&s, cx, |s| (s.context_open, s.context_width)), (true, Some(700.0)));
    // Un défaut proportionnel avant le geste le reste après le repli.
    act(&s, cx, |s, cx| {
        s.reset_context_width(cx);
        s.set_context_width(320.0, cx);
        s.collapse_context(None, cx);
    });
    assert_eq!(read(&s, cx, |s| (s.context_open, s.context_width)), (false, None));
}

#[gpui_kit::test]
fn largeur_par_defaut_du_template_et_reprise_des_224_px_choisis(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let storage = cx.update(|cx| crate::persist::storage(cx));
    act(&s, cx, |s, cx| {
        s.apply_nav_default(244., cx);
        s.show_board(cx);
    });
    assert_eq!(read(&s, cx, |s| s.nav_width), 244.);
    assert!(storage.get_json(SCREEN_KEY).get("navWidth").is_none());
    assert_eq!(AgentsStore::from_storage(&storage).nav_width, NAV_WIDTH.initial);
    act(&s, cx, |s, cx| s.set_nav_width(224., cx));
    assert_eq!(storage.get_json(SCREEN_KEY)["navWidth"].as_f64(), Some(224.));
    let loaded = cx.new(|_| AgentsStore::from_storage(&storage));
    act(&loaded, cx, |s, cx| s.apply_nav_default(244., cx));
    assert_eq!(read(&loaded, cx, |s| s.nav_width), 224.);
    act(&loaded, cx, |s, cx| s.reset_nav_width(244., cx));
    assert_eq!(read(&loaded, cx, |s| s.nav_width), 244.);
    assert!(storage.get_json(SCREEN_KEY).get("navWidth").is_none());
}

// l'écran, le catalogue et les projets sont gardés, et relus au lancement
#[gpui_kit::test]
fn ecran_et_catalogue_relus_au_lancement(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.set_nav_width(250.0, cx);
        s.pin_session(A, true, cx);
        s.add_project("C:/Projets/neuf", cx);
        s.show_board(cx);
    });
    let storage = cx.update(|cx| crate::persist::storage(cx));
    let again = AgentsStore::from_storage(&storage);
    assert_eq!(again.view, View::Board);
    assert_eq!(again.panes, ids(&[A, B]));
    assert_eq!(again.nav_width, 250.0);
    assert!(again.catalog[A].pinned);
    assert_eq!(again.projects, ids(&["C:/Projets/neuf"]));
}

fn created(task_id: &str, payload: serde_json::Value) -> JournalEvent {
    JournalEvent {
        seq: 1,
        ts_ms: 0,
        task_id: task_id.into(),
        turn: None,
        kind: "task.created".into(),
        payload: payload.as_object().cloned().unwrap_or_default(),
    }
}

// les tâches du journal reviennent fermées, coupées ou non ; pas celles d'ailleurs ni en double
#[test]
fn taches_du_journal_fermees() {
    let full = json!({"account": "default", "instance": "codex", "repo": r#"C:\tmp\"x""#, "rules": "y".repeat(5000)}).to_string();
    let long: String = full.chars().take(4096).collect();
    let tasks = past_tasks(&[
        created(A, json!({"repo": "C:/Projets/inser", "instance": "claude", "account": "default"})),
        created(B, json!({"truncated": long})),
        created("bench-run-1", json!({"repo": "C:/x", "instance": "codex"})),
        created(A, json!({"repo": "C:/ancien", "instance": "codex"})),
        created(C, json!({"instance": "codex"})),
    ]);
    let closed = |id: &str, repo: &str, engine: &str| TaskView {
        task_id: id.into(),
        repo: repo.into(),
        engine: engine.into(),
        account: Some("default".into()),
        instance: engine.into(),
        isolation: None,
        state: TaskState::Closed,
        error: None,
    };
    assert_eq!(tasks, vec![closed(A, "C:/Projets/inser", "claude"), closed(B, r#"C:\tmp\"x""#, "codex")]);
}

// une tâche du journal sans instance n'en reçoit pas d'inventée : le harness la résout à la reprise
#[test]
fn tache_du_journal_sans_instance() {
    let tasks = past_tasks(&[created(A, json!({"repo": "C:/p", "engine": "claude"}))]);
    assert_eq!(tasks.len(), 1);
    assert_eq!((tasks[0].engine.as_str(), tasks[0].instance.as_str(), tasks[0].account.clone()), ("claude", "", None));
}

// le placement journalisé : sur place, worktree, ou lu dans une charge coupée
#[test]
fn placements_du_journal() {
    let placements = past_placements(&[
        created(A, json!({"repo": "C:/p", "inPlace": true})),
        created(B, json!({"truncated": "{\"repo\":\"C:/q\",\"inPlace\":false,\"rules\":\"yyy"})),
        created(C, json!({"repo": "C:/r"})),
    ]);
    assert_eq!(placements.get(A), Some(&Placement::Folder));
    assert_eq!(placements.get(B), Some(&Placement::Worktree));
    assert_eq!(placements.get(C), None);
}

// une session Bash sans projet, rouverte, est dans son dossier : pas de worktree sans dépôt
#[test]
fn placement_du_journal_sans_projet() {
    let placements = past_placements(&[
        created(A, json!({"repo": "", "inPlace": false, "worktree": null, "base": null})),
        created(B, json!({"repo": "C:/p", "inPlace": false, "worktree": "C:/w", "base": "main"})),
    ]);
    assert_eq!(placements.get(A), Some(&Placement::Folder));
    assert_eq!(placements.get(B), Some(&Placement::Worktree));
}

// un écran gardé avec deux fois la même tâche n'a qu'un volet
#[test]
fn ecran_garde_meme_tache_un_volet() {
    assert_eq!(parse_screen(&json!({"panes": [A, A], "active": 1})).panes, Some(ids(&[A])));
}

fn said(seq: i64, text: &str) -> Entry {
    Entry { v: 1, seq, ts_ms: seq, turn: None, role: Role::User, message: None, content: vec![Block::text(text)], origin: None }
}

// catalogue : le titre choisi remplace celui du transcript
#[test]
fn titre_choisi_remplace_celui_du_transcript() {
    let mut logs = std::collections::HashMap::new();
    logs.insert(A.to_string(), TaskLog { entries: vec![said(1, "Première consigne")], delta: None, loaded: true });
    let mut catalog = crate::catalog::Catalog::new();
    assert_eq!(title_of(&catalog, &logs, A), "Première consigne");
    catalog.insert(A.into(), CatalogEntry { title: Some("Mon nom".into()), ..Default::default() });
    assert_eq!(title_of(&catalog, &logs, A), "Mon nom");
    assert_eq!(title_of(&crate::catalog::Catalog::new(), &std::collections::HashMap::new(), B), B);
}

// renommer, épingler, marquer non lue ; ouvrir la session efface le point
#[gpui_kit::test]
fn renommer_epingler_non_lue(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| s.rename_session(A, Some("  Filtre des sessions "), cx));
    assert_eq!(read(&s, cx, |s| s.catalog[A].title.clone()), Some("Filtre des sessions".into()));
    act(&s, cx, |s, cx| s.rename_session(A, Some(""), cx));
    assert!(!read(&s, cx, |s| s.catalog.contains_key(A)));
    act(&s, cx, |s, cx| s.pin_session(B, true, cx));
    assert_eq!(read(&s, cx, |s| s.catalog[B].clone()), CatalogEntry { pinned: true, ..Default::default() });
    act(&s, cx, |s, cx| s.mark_unread(C, cx));
    assert_eq!(read(&s, cx, |s| s.catalog[C].clone()), CatalogEntry { unread: true, ..Default::default() });
    act(&s, cx, |s, cx| s.open_session(C, false, cx));
    assert!(!read(&s, cx, |s| s.catalog.contains_key(C)));
    // Une session inconnue n'entre pas au catalogue.
    act(&s, cx, |s, cx| s.pin_session("desk-1795949999999-zzzzzz", true, cx));
    assert!(!read(&s, cx, |s| s.catalog.contains_key("desk-1795949999999-zzzzzz")));
}

fn open_card(task_id: &str) -> Card {
    Card {
        root: None,
        id: format!("card-{task_id}"),
        task_id: task_id.into(),
        turn: 1,
        kind: RequestKind::Tool,
        name: "run_code".into(),
        summary: "x".into(),
        input: json!({}),
        groupable: true,
        taint: None,
        secret_request: None,
    }
}

// archiver : la session quitte les volets, « Annuler » la rend ; elle reste hors de la liste et du Board
#[gpui_kit::test]
fn archiver_puis_annuler(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, _| s.active = 1);
    assert!(act(&s, cx, |s, cx| s.archive_session(B, cx)));
    assert!(read(&s, cx, |s| s.catalog[B].archived.is_some()));
    assert_eq!(read(&s, cx, |s| (s.panes.clone(), s.active)), (ids(&[A]), 0));
    assert!(read(&s, cx, |s| !s.listed_tasks().iter().any(|t| t.task_id == B)));
    let (text, label, id) = last_toast(cx).unwrap();
    assert_eq!((text.as_str(), label.as_deref()), ("Session archived", Some("Undo")));
    cx.update(|cx| activate_toast(cx, id));
    assert!(!read(&s, cx, |s| s.catalog.contains_key(B)));
    assert!(read(&s, cx, |s| s.listed_tasks().iter().any(|t| t.task_id == B)));
    // Restaurée, elle ne revient pas d'elle-même dans un volet.
    assert_eq!(read(&s, cx, |s| s.panes.clone()), ids(&[A]));
}

// archiver : refusé pour une session qui attend une décision
#[gpui_kit::test]
fn archiver_refuse_si_attente(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, _| {
        s.cards.insert(format!("card-{A}"), open_card(A));
    });
    assert!(!act(&s, cx, |s, cx| s.archive_session(A, cx)));
    assert!(!read(&s, cx, |s| s.catalog.contains_key(A)));
    assert!(read(&s, cx, |s| s.panes.iter().any(|i| i == A)));
}

// AC-2.2 : archiver plusieurs sessions laisse en vue celles qui attendent et le dit ; « Annuler » les rend toutes
#[gpui_kit::test]
fn archiver_plusieurs(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, _| {
        s.cards.insert(format!("card-{A}"), open_card(A));
    });
    let report = act(&s, cx, |s, cx| s.archive_sessions(&ids(&[A, B, C]), cx));
    assert_eq!(report, ArchiveReport { archived: ids(&[B, C]), waiting: ids(&[A]) });
    assert!(!read(&s, cx, |s| s.catalog.contains_key(A)));
    assert!(read(&s, cx, |s| !s.listed_tasks().iter().any(|t| t.task_id == B)));
    assert_eq!(read(&s, cx, |s| s.panes.clone()), ids(&[A]));
    let (text, _, id) = last_toast(cx).unwrap();
    assert_eq!(text, "2 sessions archived · 1 needs a decision and will stay visible");
    cx.update(|cx| activate_toast(cx, id));
    assert!(read(&s, cx, |s| s.listed_tasks().iter().any(|t| t.task_id == B)));
    assert!(read(&s, cx, |s| s.listed_tasks().iter().any(|t| t.task_id == C)));
    // Toutes en attente : rien n'est archivé, et c'est dit.
    let report = act(&s, cx, |s, cx| s.archive_sessions(&ids(&[A]), cx));
    assert_eq!(report, ArchiveReport { archived: vec![], waiting: ids(&[A]) });
    assert_eq!(last_toast(cx).unwrap().0, "This session needs a decision. Nothing was archived.");
}

// dupliquer : le nom du checkpoint vient du tour, sinon du commit (partie pure)
#[test]
fn nom_du_checkpoint() {
    let event = |turn: Option<i64>, commit: serde_json::Value| JournalEvent {
        seq: 1,
        ts_ms: 0,
        task_id: A.into(),
        turn,
        kind: "checkpoint.created".into(),
        payload: json!({"commit": commit}).as_object().cloned().unwrap_or_default(),
    };
    assert_eq!(checkpoint_name(&[]), None);
    assert_eq!(checkpoint_name(&[event(Some(3), json!("abcdef0123"))]), Some("3".into()));
    assert_eq!(checkpoint_name(&[event(None, json!("abcdef0123"))]), Some("abcdef0123".into()));
    assert_eq!(checkpoint_name(&[event(None, json!("zz"))]), None);
}

// archiver : le retour en arrière ne rouvre pas une session archivée
#[gpui_kit::test]
fn retour_ne_rouvre_pas_une_archivee(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_panes(&s, cx);
    act(&s, cx, |s, cx| {
        s.open_session(C, false, cx);
        s.show_board(cx);
        s.archive_session(C, cx);
        s.go_back(cx);
    });
    assert_eq!(read(&s, cx, |s| (s.view, s.panes.clone())), (View::Sessions, ids(&[B])));
}

// AC-2.1 : recherche et filtre par projet, plusieurs projets possibles, « Tous les projets » vide le filtre
#[gpui_kit::test]
fn recherche_et_filtre(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| s.set_session_query("  filtre ", cx));
    assert_eq!(read(&s, cx, |s| s.session_query.clone()), "  filtre ");
    act(&s, cx, |s, cx| {
        s.toggle_project_filter(Some("c:/projets/inser"), cx);
        s.toggle_project_filter(Some(""), cx);
    });
    assert_eq!(read(&s, cx, |s| s.project_filter.clone()), ids(&["c:/projets/inser", ""]));
    act(&s, cx, |s, cx| s.toggle_project_filter(Some("c:/projets/inser"), cx));
    assert_eq!(read(&s, cx, |s| s.project_filter.clone()), ids(&[""]));
    act(&s, cx, |s, cx| s.toggle_project_filter(None, cx));
    assert!(read(&s, cx, |s| s.project_filter.is_empty()));
}

// AC-2.5 / AC-2.6 : un projet ajouté est gardé ; l'oublier le retire du filtre
#[gpui_kit::test]
fn projet_ajoute_garde(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| {
        s.add_project("C:/Projets/neuf", cx);
        s.add_project("c:\\projets\\NEUF\\", cx);
    });
    assert_eq!(read(&s, cx, |s| s.projects.clone()), ids(&["C:/Projets/neuf"]));
    let stored = cx.update(|cx| crate::persist::storage(cx).get_json(crate::catalog::PROJECTS_KEY));
    assert_eq!(stored, json!(["C:/Projets/neuf"]));
    act(&s, cx, |s, cx| {
        s.toggle_project_filter(Some("c:/projets/neuf"), cx);
        s.toggle_project_filter(Some(""), cx);
        s.forget_project(Some("C:\\Projets\\neuf"), cx);
    });
    assert!(read(&s, cx, |s| s.projects.is_empty()));
    assert_eq!(read(&s, cx, |s| s.project_filter.clone()), ids(&[""]));
    // Les sessions sans projet n'ont rien au catalogue : seul le filtre change.
    act(&s, cx, |s, cx| s.forget_project(None, cx));
    assert!(read(&s, cx, |s| s.project_filter.is_empty()));
}

// AC-2.1 : la palette s'ouvre et se ferme ; elle n'est pas de l'historique
#[gpui_kit::test]
fn palette_hors_historique(cx: &mut TestAppContext) {
    let s = fresh(cx);
    assert!(!read(&s, cx, |s| s.palette_open));
    act(&s, cx, |s, cx| s.set_palette_open(true, cx));
    assert!(read(&s, cx, |s| s.palette_open && s.past.is_empty()));
    act(&s, cx, |s, cx| s.set_palette_open(false, cx));
    assert!(!read(&s, cx, |s| s.palette_open));
}

// lien : ce qu'un écran dit en attendant le harness
#[test]
fn attente_du_lien() {
    assert_eq!(link_waiting(&HarnessLink::Connecting { attempt: 1 }), "Connecting to the harness…");
    assert_eq!(link_waiting(&HarnessLink::Connecting { attempt: 2 }), "Retrying…");
    assert_eq!(link_waiting(&HarnessLink::Lost { reason: "x".into(), attempts: None }), "Harness stopped");
    // Aucun paquet installé : un état à installer, pas une panne.
    let missing = HarnessLink::Lost { reason: crate::harness::core::NO_PACKAGE.into(), attempts: Some(2) };
    assert!(missing.missing_package());
    assert_eq!(link_waiting(&missing), "No harness installed");
    assert!(!HarnessLink::Lost { reason: "x".into(), attempts: None }.missing_package());
    assert!(!HarnessLink::Ready.missing_package());
    // Le canal n'a rien pour cette machine : aussi un état à installer, qui se reconnaît.
    let empty = HarnessLink::Lost { reason: crate::harness::core::NO_RELEASE.into(), attempts: Some(1) };
    assert!(empty.missing_package() && empty.no_release() && !missing.no_release());
    assert_eq!(link_waiting(&empty), "No harness installed");
}

// Un redémarrage du harness arrête les tours en cours : ils se comptent.
#[gpui_kit::test]
fn les_tours_en_cours_se_comptent(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let view = |id: &str, state: &str| -> TaskView {
        serde_json::from_value(serde_json::json!({
            "taskId": id, "repo": "/src/app", "engine": "codex", "state": state,
        }))
        .unwrap()
    };
    s.update(cx, |s, _| {
        for (id, state) in [("desk-a", "running"), ("desk-b", "starting"), ("desk-c", "idle"), ("desk-d", "failed")] {
            s.tasks.insert(id.into(), view(id, state));
        }
    });
    assert_eq!(read(&s, cx, |s| s.running_turns()), 2);
}

// Sans harness connecté, les pages qui dépendent d'une méthode ne sont pas proposées.
#[gpui_kit::test]
fn pages_d_une_methode_masquees_sans_harness(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let hidden = |cx: &mut TestAppContext| s.read_with(cx, |s, _| s.hidden_settings_pages());
    s.update(cx, |s, _| s.link = HarnessLink::Lost { reason: crate::harness::core::NO_PACKAGE.into(), attempts: Some(2) });
    assert!(hidden(cx).contains(&NamedPage::Fallbacks));
    // Les brouillons et la simulation restent locaux, seul le transport historique disparaît.
    assert!(!hidden(cx).contains(&NamedPage::Schedules));
    assert!(s.read_with(cx, |s, _| !s.settings_method_offered("harness_schedules")));
    s.update(cx, |s, _| {
        s.link = HarnessLink::Ready;
        s.harness_methods = None;
    });
    assert!(!hidden(cx).contains(&NamedPage::Schedules));
    s.update(cx, |s, _| s.harness_methods = Some(["harness_quota_fallbacks".to_string()].into()));
    assert!(!hidden(cx).contains(&NamedPage::Fallbacks));
    assert!(s.read_with(cx, |s, _| !s.settings_method_offered("harness_schedules")));
}


#[gpui_kit::test]
fn nouvelle_session_depuis_un_brouillon_secondaire(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftFile, DraftsStore};
    let store = fresh(cx);
    let drafts = cx.update(DraftsStore::global);
    let fichier = DraftFile { name: "a.txt".into(), size: 1, content: "data:text/plain;base64,QQ==".into() };
    let premier = Draft { text: "projet A".into(), files: vec![fichier] };
    let second = Draft::text("autre projet");
    drafts.update(cx, |d, _| {
        d.drafts.insert(DraftSlot::Primary.key().into(), premier.clone());
        d.drafts.insert(DraftSlot::Second.key().into(), second.clone());
    });
    act(&store, cx, |s, cx| {
        for projet in [Some("atelier".to_string()), None] {
            s.new_session(Some("inser".into()), cx);
            s.add_pane(cx);
            let slot = s.draft_slot(s.active_pane()).unwrap();
            assert_eq!(slot, DraftSlot::Second);
            s.set_draft_project(slot, projet.clone(), cx);
            s.new_session_here(cx);
            assert_eq!(s.pane_count(), 1);
            assert_eq!(s.draft_slot(s.active_pane()), Some(slot));
            assert_eq!(s.draft_project(slot), projet.as_ref());
            assert_eq!(drafts.read(cx).draft(slot.key()), second);
            s.go_back(cx);
            assert_eq!(s.pane_count(), 2);
            assert_eq!(s.draft_repo.as_deref(), Some("inser"));
            assert_eq!(drafts.read(cx).draft(DraftSlot::Primary.key()), premier);
        }
    });
}

#[gpui_kit::test]
fn nouvelle_session_respecte_les_brouillons_occupes_et_leur_projet(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftFile, DraftsStore};
    use DraftSlot::*;
    let store = fresh(cx);
    with_panes(&store, cx);
    let drafts = cx.update(DraftsStore::global);
    let fichier = DraftFile { name: "a.txt".into(), size: 1, content: "data:text/plain;base64,QQ==".into() };
    drafts.update(cx, |d, _| {
        d.drafts.insert(Primary.key().into(), Draft { text: String::new(), files: vec![fichier] });
    });
    act(&store, cx, |s, cx| {
        s.set_draft_repo(Some("atelier".into()), cx);
        s.new_session_here(cx);
        assert_eq!(s.draft_slot(s.active_pane()), Some(Second));
        assert_eq!(s.draft_project(Second), Some(&s.tasks[A].repo));
        drafts.update(cx, |d, _| {
            d.drafts.insert(Second.key().into(), Draft::text("second projet"));
            d.drafts.insert(Third.key().into(), Draft::text("troisième"));
            d.drafts.insert(Fourth.key().into(), Draft::text("dernier"));
        });
        s.go_back(cx);
        assert_eq!(s.draft_project(Second), Some(&s.tasks[A].repo));
        assert_eq!(s.draft_repo.as_deref(), Some("atelier"));
        s.tasks.get_mut(B).unwrap().repo = "autre".into();
        let avant = s.screen();
        s.new_session_for_task(B, cx);
        assert_eq!(s.screen(), avant);
        let original = r"C:\Projets\Inser\";
        s.set_draft_project(Second, Some(original.into()), cx);
        s.new_session_for_task(A, cx);
        assert_eq!(s.draft_slot(0), Some(Second));
        assert_eq!(s.draft_project(Second).map(String::as_str), Some(original));
        assert_eq!(drafts.read(cx).draft(Second.key()).text, "second projet");
        assert_eq!(drafts.read(cx).draft(Primary.key()).files[0].name, "a.txt");
    });
}

#[gpui_kit::test]
fn nouvelle_session_garde_le_projet_pendant_la_lecture_d_une_piece(cx: &mut TestAppContext) {
    use crate::compose::drafts::DraftsStore;
    use DraftSlot::*;
    let store = fresh(cx);
    with_panes(&store, cx);
    let drafts = cx.update(DraftsStore::global);
    act(&store, cx, |s, cx| {
        s.set_draft_repo(Some("autre".into()), cx);
        s.new_session_here(cx);
        assert_eq!(s.draft_slot(0), Some(Primary));
        let reading = drafts.update(cx, |d, cx| d.begin_attachment_read(Primary.key(), cx));
        s.go_back(cx);
        assert_eq!(s.draft_project(Primary), Some(&s.tasks[A].repo));
        s.tasks.get_mut(B).unwrap().repo = "autre".into();
        s.new_session_for_task(B, cx);
        assert_eq!(s.draft_slot(0), Some(Second));
        let other = drafts.update(cx, |d, cx| d.begin_attachment_read(Second.key(), cx));
        s.go_back(cx);
        assert_eq!(s.draft_project(Second), Some(&s.tasks[B].repo));
        s.tasks.get_mut(C).unwrap().repo = "troisième".into();
        s.new_session_for_task(C, cx);
        assert_eq!(s.draft_slot(0), Some(Third));
        drafts.update(cx, |d, cx| {
            assert_eq!(d.finish_attachment_read(reading, cx).as_deref(), Some(Primary.key()));
            assert_eq!(d.finish_attachment_read(other, cx).as_deref(), Some(Second.key()));
        });
        assert_eq!(s.draft_project(Second), Some(&s.tasks[B].repo));
    });
}

#[gpui_kit::test]
fn nouvelle_session_reste_accessible_si_la_tache_restauree_manque(cx: &mut TestAppContext) {
    let store = fresh(cx);
    act(&store, cx, |s, cx| {
        s.set_draft_repo(Some("atelier".into()), cx);
        s.panes.push(A.into());
        s.new_session_for_task(A, cx);
        assert_eq!(s.panes, [A]);
        s.new_session_here(cx);
        assert_eq!(s.draft_slot(0), Some(DraftSlot::Primary));
        assert_eq!(s.draft_repo.as_deref(), Some("atelier"));
    });
}

#[gpui_kit::test]
fn quatre_volets_projets_distincts_ordre_focus_et_restauration(cx: &mut TestAppContext) {
    use DraftSlot::*;
    let store = fresh(cx);
    with_panes(&store, cx);
    act(&store, cx, |s, cx| {
        s.set_layout(Layout::One, cx);
        for slot in [Primary, Second, Third] {
            s.add_pane(cx);
            assert_eq!(s.draft_slot(s.active_pane()), Some(slot));
            s.set_draft_project(slot, Some(slot.key().into()), cx);
        }
        let full = s.screen();
        s.add_pane(cx);
        s.close_pane(4, cx);
        s.focus_pane(4, cx);
        s.move_pane(0, 4, Layout::Rows, cx);
        assert_eq!(s.screen(), full);
        s.move_pane(3, 0, Layout::Rows, cx);
        assert_eq!(s.pane_order(), [1, 2, 3, 0]);
        assert_eq!(s.draft_slot(s.active_pane()), Some(Third));
        s.focus_pane(2, cx);
        s.open_session(B, false, cx);
        assert_eq!(s.panes, [B, A]);
        assert_eq!(s.pane_order(), [2, 0, 3, 1]);
        s.focus_pane(3, cx);
        s.move_pane(0, 3, Layout::Cols, cx);
        assert_eq!(s.panes, [A, B]);
        assert_eq!(s.draft_slot(s.active_pane()), Some(Second));
        assert_eq!(s.draft_project(Second).map(String::as_str), Some(Second.key()));
        s.set_layout(Layout::One, cx);
        assert_eq!(s.shown_panes(), [A]);
        assert_eq!(s.pane_count(), 1);
        s.set_layout(Layout::Rows, cx);
        assert_eq!(s.pane_count(), 4);
        s.focus_pane(3, cx);
    });
    let restored = AgentsStore::from_storage(&cx.update(|cx| crate::persist::storage(cx)));
    assert_eq!(restored.screen(), read(&store, cx, |s| s.screen()));
    act(&store, cx, |s, cx| {
        assert!(s.detach_session(A, cx));
        assert_eq!(s.draft_slot(s.active_pane()), Some(Third));
        s.close_pane(0, cx);
        assert!(s.panes.is_empty());
        assert_eq!(s.pane_count(), 2);
        s.close_pane(0, cx);
        assert_eq!(s.draft_slot(0), Some(Third));
        assert!(!s.is_split());
        s.open_session(C, false, cx);
        assert_eq!(s.shown_panes(), [C]);
        assert_eq!(s.pane_count(), 1);
    });
}

#[test]
fn ecran_invalide_ne_duplique_ni_ne_deborde_les_brouillons() {
    let saved = parse_screen(&json!({"panes": [A, B], "draftPanes": [
        {"at": 1, "slot": "second"}, {"at": 2, "slot": "second"}, {"at": 0, "slot": "third"}
    ], "active": -1}));
    assert_eq!(saved.draft_panes, [DraftPane { at: 1, slot: DraftSlot::Second }]);
    assert_eq!(saved.active, None);
    let broken = parse_screen(&json!({"panes": [A], "draftPanes": [
        {"at": 8, "slot": "second"}, {"at": 1, "slot": "fifth"}, {"at": -1, "slot": "third"}
    ]}));
    assert!(broken.draft_panes.is_empty());
}

/// US36 (T181) · Éléments à traiter : événements répétés sur deux fenêtres, report, veille,
/// changement de fuseau, résolution ailleurs, redémarrage et mutation concurrente. Doubles
/// seulement : harness simulé, horloge et transport d'avis injectés, stockage en mémoire ou
/// dans un répertoire temporaire neuf.
mod attention_us36 {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{Entity, TestAppContext};
    use inser_core::i18n::{Language, with_language};

    use super::*;
    use crate::attention::*;
    use crate::backlog::Due;
    use crate::harness::mock::MockHarness;
    use crate::persist::{Storage, set_storage, storage};
    use crate::toasts::ToastsStore;
    use crate::zone::FixedZone;

    const T0: i64 = 1_797_400_000_000;
    const HOUR: i64 = 3_600_000;
    const PROJECT: &str = "C:/Projets/inser";
    const SECRET: &str = "Supprimer secret.txt du dépôt ?";

    struct Env {
        s: Entity<AgentsStore>,
        att: Entity<AttentionStore>,
        clock: Rc<Cell<i64>>,
        alerts: Rc<RecordingNotifier>,
        /// Rappels présentés dans l'application, tous processus simulés confondus.
        inapp: Rc<Cell<usize>>,
    }

    fn count_inapp(att: &Entity<AttentionStore>, counter: &Rc<Cell<usize>>, cx: &mut TestAppContext) {
        let counter = counter.clone();
        cx.update(|cx| {
            cx.subscribe(att, move |_, event: &AttentionEvent, _| {
                if matches!(event, AttentionEvent::Delivered { via: Delivery::InApp, .. }) {
                    counter.set(counter.get() + 1);
                }
            })
            .detach()
        });
    }

    fn mock(cx: &mut TestAppContext) -> MockHarness {
        cx.update(harness_client).mock().cloned().expect("mock")
    }

    async fn env(cx: &mut TestAppContext, store: Storage, permission: NotifyPermission) -> Env {
        let s = fresh(cx);
        cx.update(|cx| set_storage(cx, store));
        let t = act(&s, cx, |s, cx| s.connect(cx));
        settle(&s, cx);
        t.await;
        settle(&s, cx);
        let clock = Rc::new(Cell::new(T0));
        let alerts = Rc::new(RecordingNotifier::new(permission));
        let att = cx.update(AttentionStore::global);
        let inapp = Rc::new(Cell::new(0));
        count_inapp(&att, &inapp, cx);
        configure(&att, &clock, &alerts, cx);
        Env { s, att, clock, alerts, inapp }
    }

    fn configure(att: &Entity<AttentionStore>, clock: &Rc<Cell<i64>>, alerts: &Rc<RecordingNotifier>, cx: &mut TestAppContext) {
        let (clock, alerts) = (clock.clone(), alerts.clone());
        att.update(cx, |a, cx| {
            a.set_zone(Rc::new(FixedZone(60)));
            a.set_clock(Rc::new(move || clock.get()), cx);
            a.set_notifier(alerts, cx);
        });
    }

    fn card(task: &str, id: &str, turn: i64) -> Card {
        Card { id: id.into(), turn, summary: SECRET.into(), input: json!({ "cmd": "rm secret.txt" }), ..super::open_card(task) }
    }

    fn question(task: &str, id: &str, turn: u32) -> QuestionRequest {
        QuestionRequest {
            id: id.into(),
            task_id: task.into(),
            turn,
            questions: vec![Question { id: "q1".into(), header: "Choix".into(), question: SECRET.into(), multi_select: false, options: vec![] }],
        }
    }

    fn wake(e: &Env, cx: &mut TestAppContext, at: i64) {
        e.clock.set(at);
        e.att.update(cx, |a, cx| a.wake(cx));
        cx.run_until_parked();
    }

    fn items(att: &Entity<AttentionStore>, cx: &mut TestAppContext) -> Vec<AttentionItem> {
        att.read_with(cx, |a, _| a.items().to_vec())
    }

    fn find(att: &Entity<AttentionStore>, cx: &mut TestAppContext, kind: AttentionKind) -> AttentionItem {
        items(att, cx).into_iter().find(|i| i.kind() == kind).unwrap_or_else(|| panic!("{kind:?} absent"))
    }

    fn count(att: &Entity<AttentionStore>, cx: &mut TestAppContext) -> usize {
        att.read_with(cx, |a, _| a.count())
    }

    /// Les toasts de rappel montrés (un texte identique remplace le précédent).
    fn reminder_toasts(cx: &mut TestAppContext) -> Vec<(String, Option<String>)> {
        cx.update(|cx| {
            ToastsStore::global(cx)
                .read(cx)
                .items()
                .iter()
                .filter(|t| t.text.contains("A task is due"))
                .map(|t| (t.text.clone(), t.action.as_ref().map(|a| a.label.clone())))
                .collect()
        })
    }

    fn answers(cx: &mut TestAppContext) -> usize {
        let m = mock(cx);
        m.calls_to("harness_answer").len() + m.calls_to("harness_answer_question").len()
    }

    fn due_task(e: &Env, cx: &mut TestAppContext, title: &str, at: i64) -> String {
        let id = act(&e.s, cx, |s, cx| s.add_backlog_task(PROJECT, title, "", cx)).expect("tâche");
        act(&e.s, cx, |s, cx| s.set_backlog_due(&id, Some(Due::at(at, &FixedZone(60))), cx)).expect("échéance");
        cx.run_until_parked();
        id
    }

    // AC-36.1 et SC-036 : trois événements dupliqués, deux fenêtres, trois entrées ; le report ne
    // répond à rien, la décision urgente reste visible, l'alerte ouvre une seule fois la demande.
    #[gpui_kit::test]
    async fn attention_trois_evenements_dupliques_sur_deux_fenetres_donnent_trois_entrees(cx: &mut TestAppContext) {
        let e = env(cx, Storage::memory(), NotifyPermission::Granted).await;
        let (w1, w2) = cx.update(|cx| (AttentionStore::global(cx), AttentionStore::global(cx)));
        assert_eq!(w1.entity_id(), w2.entity_id(), "une seule entité pour toutes les fenêtres");
        assert!(e.att.read_with(cx, |a, _| a.profile().is_some()), "profil du lien prêt");
        act(&e.s, cx, |s, cx| {
            s.tasks.insert(A.into(), view(A));
            s.tasks.insert(B.into(), view(B));
            for _ in 0..2 {
                s.on_update(Update::Card { card: card(A, "card-1", 1) }, cx);
                s.on_update(Update::Question { question: question(B, "question-1", 2) }, cx);
            }
        });
        let task = due_task(&e, cx, "Relire la démo", T0 - HOUR);
        act(&e.s, cx, |s, cx| s.set_backlog_due(&task, Some(Due::at(T0 - HOUR, &FixedZone(60))), cx)).expect("même échéance");
        wake(&e, cx, T0);
        for w in [&w1, &w2] {
            let mut kinds: Vec<_> = items(w, cx).iter().map(AttentionItem::kind).collect();
            kinds.sort();
            assert_eq!(kinds, [AttentionKind::Permission, AttentionKind::Question, AttentionKind::Due]);
            assert_eq!(count(w, cx), 3);
        }
        let ids: std::collections::HashSet<String> = items(&w1, cx).into_iter().map(|i| i.id).collect();
        assert_eq!(ids.len(), 3, "trois identités uniques");
        assert_eq!(e.inapp.get(), 1, "un seul rappel d'échéance, dans l'application (avis système non choisi)");
        assert_eq!(reminder_toasts(cx), [("A task is due".to_string(), Some("Open".to_string()))], "sans titre ni extrait");
        assert!(e.alerts.delivered().is_empty());
        // Activer les avis système ne rejoue pas les demandes déjà là.
        e.att.update(cx, |a, cx| a.set_settings(|s| s.system = true, cx)).expect("réglage");
        wake(&e, cx, T0 + 1);
        assert!(e.alerts.delivered().is_empty());

        // Reporter l'échéance : elle sort de la liste, aucune demande n'est tranchée.
        let due = find(&w1, cx, AttentionKind::Due);
        let permission = find(&w1, cx, AttentionKind::Permission);
        w2.update(cx, |a, cx| a.snooze(&due.id, Due::at(T0 + 2 * HOUR, &FixedZone(60)), cx)).expect("report");
        assert_eq!(count(&w1, cx), 2);
        assert!(!find(&w1, cx, AttentionKind::Due).active());
        // Une décision urgente reportée reste visible et comptée.
        w1.update(cx, |a, cx| a.snooze(&permission.id, Due::at(T0 + 2 * HOUR, &FixedZone(60)), cx)).expect("rappel différé");
        let urgent = find(&w2, cx, AttentionKind::Permission);
        assert!(urgent.snoozed && urgent.active() && urgent.counted());
        assert_eq!(count(&w2, cx), 2);
        assert_eq!(answers(cx), 0, "un report ne répond à aucune demande");
        assert!(read(&e.s, cx, |s| s.cards.contains_key("card-1") && s.questions.contains_key("question-1")));

        // L'alerte de permission ouvre le bon fil et la bonne demande, une seule fois.
        let reveals = Rc::new(Cell::new(0));
        let seen = reveals.clone();
        cx.update(|cx| {
            cx.subscribe(&e.s, move |_, event: &AgentsEvent, _| {
                if matches!(event, AgentsEvent::RevealRequest(k) if k.thread==A && k.kind==AttentionKind::Permission) {
                    seen.set(seen.get() + 1);
                }
            })
            .detach()
        });
        let first = cx.update(|cx| activate_alert(&permission.id, cx));
        let second = w2.update(cx, |a, cx| a.activate(&permission.id, cx));
        cx.run_until_parked();
        assert_eq!(first, Activation::Opened { key: permission.id.clone(), session: A.into() });
        assert_eq!(second, Activation::AlreadyOpen);
        assert_eq!(reveals.get(), 1);
        assert_eq!(read(&e.s, cx, |s| (s.view, s.panes.iter().filter(|p| *p == A).count())), (View::Sessions, 1));
        assert!(find(&w1, cx, AttentionKind::Permission).read(), "ouverte : lue, pas traitée");
        assert_eq!(answers(cx), 0);
    }

    // AC-36.2 : avis refusés ou demande traitée ailleurs ; l'ancienne alerte mène au Board qui
    // dit la décision actuelle, sans représenter l'approbation caduque.
    #[gpui_kit::test]
    async fn attention_ancienne_alerte_apres_traitement_ailleurs_sans_approbation_caduque(cx: &mut TestAppContext) {
        let e = env(cx, Storage::memory(), NotifyPermission::Denied).await;
        e.att.update(cx, |a, cx| a.set_settings(|s| s.system = true, cx)).expect("réglage");
        assert_eq!(e.att.read_with(cx, |a, _| a.permission()), NotifyPermission::Denied);
        act(&e.s, cx, |s, cx| {
            for id in [A, B, C] {
                s.tasks.insert(id.into(), view(id));
            }
            s.on_update(Update::Question { question: question(B, "question-1", 1) }, cx);
            s.on_update(Update::Card { card: card(A, "card-2", 1) }, cx);
        });
        wake(&e, cx, T0);
        assert!(e.alerts.delivered().is_empty(), "permission refusée : rien ne part");
        assert_eq!(count(&e.att, cx), 2, "le Board reste la référence");
        let old = find(&e.att, cx, AttentionKind::Question).id;

        // Traitée ailleurs : disparaît de toutes les vues actives.
        act(&e.s, cx, |s, cx| s.on_update(Update::QuestionClosed { task_id: B.into(), question_id: "question-1".into() }, cx));
        cx.run_until_parked();
        assert!(e.att.read_with(cx, |a, _| a.item(&old).is_none()));
        assert_eq!(count(&e.att, cx), 1);
        let outcome = cx.update(|cx| activate_alert(&old, cx));
        assert_eq!(outcome, Activation::Resolved { key: old.clone() });
        assert_eq!(read(&e.s, cx, |s| s.view), View::Board);
        let (filter, notice) = e.att.read_with(cx, |a, _| (a.filter(), a.notice().map(str::to_string)));
        assert!(filter, "le Board s'ouvre sur « À traiter »");
        let notice = notice.expect("décision actuelle annoncée");
        assert!(notice.contains("already handled") && !notice.contains(SECRET), "{notice}");
        assert_eq!(answers(cx), 0, "aucune réponse caduque");

        // Permission accordée : l'avis part, puis se retire quand la demande est tranchée ailleurs.
        e.alerts.set_permission(NotifyPermission::Granted);
        act(&e.s, cx, |s, cx| s.on_update(Update::Card { card: card(C, "card-3", 4) }, cx));
        wake(&e, cx, T0 + 1);
        let sent = e.alerts.delivered();
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].body.as_str(), sent[0].urgent), ("An agent is waiting for your approval", true));
        assert!(!sent[0].body.contains(SECRET) && !sent[0].body.contains("rm "));
        act(&e.s, cx, |s, cx| s.on_update(Update::CardClosed { task_id: C.into(), card_id: "card-3".into() }, cx));
        cx.run_until_parked();
        assert_eq!(e.alerts.withdrawn(), [sent[0].key.clone()]);
        assert_eq!(cx.update(|cx| activate_alert(&sent[0].key, cx)), Activation::Resolved { key: sent[0].key.clone() });
        wake(&e, cx, T0 + 2);
        assert_eq!(e.alerts.delivered().len(), 1, "aucun avis rejoué");

        // Une alerte d'un autre profil ou illisible ne fait rien d'autre que le dire.
        let mut foreign = AttentionKey::parse(&sent[0].key).expect("clé");
        foreign.profile = "kernel-autre".into();
        assert_eq!(cx.update(|cx| activate_alert(&foreign.encode(), cx)), Activation::OtherProfile);
        assert_eq!(cx.update(|cx| activate_alert("attn:v1:cassée", cx)), Activation::Invalid);
        assert_eq!(answers(cx), 0);
    }

    // AC-36.3 : veille pendant le report et changement de fuseau ; un seul rappel à l'instant
    // prévu, badge recalculé, aucun extrait dans l'avis.
    #[gpui_kit::test]
    async fn attention_veille_et_changement_de_fuseau_un_seul_rappel_a_l_instant_prevu(cx: &mut TestAppContext) {
        let e = env(cx, Storage::memory(), NotifyPermission::Granted).await;
        e.att.update(cx, |a, cx| a.set_settings(|s| s.system = true, cx)).expect("réglage");
        let title = "Payer la facture confidentielle";
        due_task(&e, cx, title, T0 + HOUR);
        wake(&e, cx, T0);
        assert_eq!((count(&e.att, cx), e.alerts.delivered().len()), (0, 0), "pas encore due");

        // Veille : aucune minuterie n'a tourné, l'horloge saute après l'échéance.
        wake(&e, cx, T0 + 3 * HOUR);
        wake(&e, cx, T0 + 3 * HOUR + 1);
        let sent = e.alerts.delivered();
        assert_eq!(sent.len(), 1, "une échéance manquée se présente une fois au réveil");
        assert_eq!(sent[0].body, "A task is due");
        assert!(!sent[0].body.contains(title));
        assert_eq!(count(&e.att, cx), 1);
        assert_eq!(e.inapp.get(), 0, "l'avis système suffit : pas de second rappel");

        // Report choisi à Paris, puis le fuseau change.
        let due = find(&e.att, cx, AttentionKind::Due);
        e.att.update(cx, |a, cx| a.snooze(&due.id, Due::at(T0 + 5 * HOUR, &FixedZone(60)), cx)).expect("report");
        assert_eq!(count(&e.att, cx), 0);
        e.att.update(cx, |a, _| a.set_zone(Rc::new(FixedZone(-300))));
        wake(&e, cx, T0 + 4 * HOUR);
        assert_eq!(e.alerts.delivered().len(), 1);

        // Retour après une longue veille : un seul rappel, à l'instant UTC prévu.
        e.att.update(cx, |a, cx| a.set_settings(|s| s.privacy = Privacy::Project, cx)).expect("réglage");
        with_language(Language::French, || {
            wake(&e, cx, T0 + 9 * HOUR);
            wake(&e, cx, T0 + 9 * HOUR);
        });
        let sent = e.alerts.delivered();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].body, "Une tâche arrive à échéance · inser");
        assert!(!sent[1].body.contains("facture"));
        let back = find(&e.att, cx, AttentionKind::Due);
        let snooze = back.state.snooze.clone().expect("report gardé");
        assert_eq!((snooze.until.at_ms, snooze.until.zone.as_str()), (T0 + 5 * HOUR, "UTC+01:00"), "instant UTC et fuseau d'origine");
        assert_eq!(back.state.delivered_for, Some(T0 + 5 * HOUR));
        assert_eq!(count(&e.att, cx), 1, "badge recalculé");

        // Saut d'horloge en arrière puis en avant : rien n'est rejoué.
        wake(&e, cx, T0 + 2 * HOUR);
        wake(&e, cx, T0 + 30 * HOUR);
        assert_eq!(e.alerts.delivered().len(), 2);
    }

    // Report et restauration après redémarrage, mutation concurrente entre deux processus,
    // verrou tenu ailleurs et fichier illisible : jamais de double avis ni d'écrasement.
    #[gpui_kit::test]
    async fn attention_report_restaure_apres_redemarrage_et_mutation_concurrente(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("répertoire temporaire");
        let disk = Storage::dir(dir.path());
        let e = env(cx, disk.clone(), NotifyPermission::Denied).await;
        act(&e.s, cx, |s, cx| {
            s.tasks.insert(A.into(), view(A));
            s.on_update(Update::Card { card: card(A, "card-1", 1) }, cx);
        });
        due_task(&e, cx, "Relire la démo", T0 - HOUR);
        wake(&e, cx, T0);
        assert_eq!(e.inapp.get(), 1, "avis système absent : rappel dans l'application");
        let profile = e.att.read_with(cx, |a, _| a.profile().map(str::to_string)).expect("profil");
        let key = crate::attention::attention_storage_key(&profile);

        // Un second processus sur les mêmes fichiers : il relit la dernière livraison.
        let other = cx.update(|cx| cx.new(|cx| AttentionStore::new(&e.s, cx)));
        let other_alerts = Rc::new(RecordingNotifier::new(NotifyPermission::Granted));
        count_inapp(&other, &e.inapp, cx);
        configure(&other, &e.clock, &other_alerts, cx);
        other.update(cx, |a, cx| a.wake(cx));
        cx.run_until_parked();
        assert_eq!(e.inapp.get() + other_alerts.delivered().len(), 1, "aucun rappel en double");

        // Mutations concurrentes : chaque écriture relit le fichier avant de l'écrire.
        let due = find(&e.att, cx, AttentionKind::Due);
        let permission = find(&e.att, cx, AttentionKind::Permission);
        e.att.update(cx, |a, cx| a.snooze(&due.id, Due::at(T0 + 2 * HOUR, &FixedZone(60)), cx)).expect("report");
        other.update(cx, |a, cx| a.mark_read(&permission.id, cx)).expect("lu");
        let saved = read_attention(&disk, &profile).expect("fichier");
        assert!(saved.entries[&due.id].snooze.is_some(), "le report n'est pas écrasé par l'autre processus");
        assert_eq!(saved.entries[&due.id].delivered_for, Some(T0 - HOUR));
        assert!(saved.entries[&permission.id].read_ms.is_some());

        // Verrou tenu par un autre écrivain : refus sans effet.
        let held = disk.guard(&key).expect("verrou");
        let refused = e.att.update(cx, |a, cx| a.unsnooze(&due.id, cx));
        assert!(refused.is_err());
        drop(held);
        assert!(read_attention(&disk, &profile).expect("fichier").entries[&due.id].snooze.is_some());

        // Redémarrage : le report est restauré, puis revient une seule fois à son instant.
        let restarted = cx.update(|cx| cx.new(|cx| AttentionStore::new(&e.s, cx)));
        let restarted_alerts = Rc::new(RecordingNotifier::new(NotifyPermission::Denied));
        count_inapp(&restarted, &e.inapp, cx);
        configure(&restarted, &e.clock, &restarted_alerts, cx);
        restarted.update(cx, |a, cx| a.wake(cx));
        let again = find(&restarted, cx, AttentionKind::Due);
        assert!(again.snoozed && !again.active());
        assert!(find(&restarted, cx, AttentionKind::Permission).read());
        e.clock.set(T0 + 3 * HOUR);
        for store in [&restarted, &other, &e.att] {
            store.update(cx, |a, cx| a.wake(cx));
        }
        cx.run_until_parked();
        assert_eq!(e.inapp.get() + other_alerts.delivered().len(), 2, "un report produit au plus un rappel, tous processus confondus");
        // Restaurer : le report est retiré, l'élément revient sans nouvel avis.
        restarted.update(cx, |a, cx| a.unsnooze(&due.id, cx)).expect("restauré");
        e.att.update(cx, |a, cx| a.wake(cx));
        assert!(find(&e.att, cx, AttentionKind::Due).active());
        assert_eq!(e.inapp.get() + other_alerts.delivered().len(), 2);

        // Fichier illisible : lecture seule, rien n'est réécrit ni avisé.
        cx.update(|cx| storage(cx).set(&key, "{").expect("corruption simulée"));
        let refused = e.att.update(cx, |a, cx| a.mark_read(&due.id, cx));
        assert!(refused.is_err());
        assert!(e.att.read_with(cx, |a, _| a.error().is_some()));
        assert_eq!(disk.get(&key).as_deref(), Some("{"));
        assert_eq!(answers(cx), 0);
    }

    #[gpui_kit::test]
    async fn attention_report_arme_une_echeance_meme_sans_autre_evenement(cx: &mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Denied).await;
        due_task(&e,cx,"Report",T0-HOUR);
        let id=find(&e.att,cx,AttentionKind::Due).id;
        assert_eq!(e.inapp.get(),1);
        e.att.update(cx,|a,cx|a.snooze(&id,Due::at(T0+50,&FixedZone(0)),cx)).unwrap();
        cx.run_until_parked();
        e.clock.set(T0+51);
        cx.background_executor.advance_clock(std::time::Duration::from_millis(55));
        cx.run_until_parked();
        assert_eq!(e.inapp.get(),2,"le rappel ne doit pas attendre une interaction");
    }

    #[gpui_kit::test]
    async fn attention_report_puis_retrait_ne_rejoue_pas_la_premiere_echeance(cx: &mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Denied).await;
        due_task(&e,cx,"Report",T0-HOUR);
        let id=find(&e.att,cx,AttentionKind::Due).id;
        e.att.update(cx,|a,cx|a.snooze(&id,Due::at(T0+HOUR,&FixedZone(0)),cx)).unwrap();
        wake(&e,cx,T0+HOUR);
        assert_eq!(e.inapp.get(),2);
        e.att.update(cx,|a,cx|a.unsnooze(&id,cx)).unwrap();
        wake(&e,cx,T0+2*HOUR);
        assert_eq!(e.inapp.get(),2);
    }

    #[gpui_kit::test]
    async fn attention_report_concurrent_ne_livre_pas_un_ancien_rappel(cx: &mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Denied).await;
        due_task(&e,cx,"Report",T0-HOUR);
        let id=find(&e.att,cx,AttentionKind::Due).id;
        e.att.update(cx,|a,cx|a.snooze(&id,Due::at(T0+HOUR,&FixedZone(0)),cx)).unwrap();
        let other=cx.update(|cx|cx.new(|cx|AttentionStore::new(&e.s,cx)));
        configure(&other,&e.clock,&e.alerts,cx);
        other.update(cx,|a,cx|a.snooze(&id,Due::at(T0+3*HOUR,&FixedZone(0)),cx)).unwrap();
        wake(&e,cx,T0+HOUR);
        assert_eq!(e.inapp.get(),1,"le report le plus récent fait foi");
        assert!(find(&e.att,cx,AttentionKind::Due).snoozed);
        wake(&e,cx,T0+3*HOUR);
        assert_eq!(e.inapp.get(),2);
    }

    fn introduce(e:&Env, cx:&mut TestAppContext)->String {
        act(&e.s,cx,|s,cx| {
            s.tasks.insert(A.into(),view(A));
            s.on_update(Update::Card{card:card(A,"card-1",7)},cx);
        });
        wake(e,cx,T0);
        find(&e.att,cx,AttentionKind::Permission).id
    }

    #[gpui_kit::test]
    async fn attention_activation_ancienne_apres_resolution_immediate(cx:&mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Denied).await;
        let old=introduce(&e,cx);
        assert!(matches!(cx.update(|cx|activate_alert(&old,cx)),Activation::Opened{..}));
        act(&e.s,cx,|s,cx|{s.cards.clear();cx.notify()});
        assert!(matches!(cx.update(|cx|activate_alert(&old,cx)),Activation::Resolved{..}));
        assert_eq!(answers(cx),0);
    }

    #[gpui_kit::test]
    async fn attention_meme_numero_meme_tour_nouvelle_demande(cx:&mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Denied).await;
        let old=introduce(&e,cx);
        act(&e.s,cx,|s,cx|{
            s.cards.get_mut("card-1").unwrap().summary="Autre demande".into();
            cx.notify()
        });
        assert!(matches!(cx.update(|cx|activate_alert(&old,cx)),Activation::Resolved{..}));
        assert!(!find(&e.att,cx,AttentionKind::Permission).read());
        assert_eq!(answers(cx),0);
    }

    #[gpui_kit::test]
    async fn attention_une_coupure_ne_doit_pas_ouvrir_une_demande_en_cache(cx:&mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Denied).await;
        let old=introduce(&e,cx);
        act(&e.s,cx,|s,cx|{s.link=HarnessLink::Lost{reason:"coupure".into(),attempts:None};cx.notify()});
        assert!(!matches!(cx.update(|cx|activate_alert(&old,cx)),Activation::Opened{..}));
        assert!(e.att.read_with(cx,|a,_|a.notice().is_some()));
        assert_eq!(answers(cx),0);
    }

    #[test]
    fn attention_aucune_cle_incomplete_ou_non_canonique() {
        for k in ["attn:v1:p::permission:t:r:7","attn:v1:p:local:permission:t:r:","attn:v1:p:local:permission:t:%2E:7"] {
           assert_eq!(AttentionKey::parse(k),None,"{k}");
        }
    }

    #[gpui_kit::test]
    async fn attention_activation_opaque_du_systeme_sans_reponse(cx:&mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Managed).await;
        e.att.update(cx, |a,cx|a.set_settings(|v|v.system=true,cx)).unwrap();
        let old=introduce(&e,cx);
        let tag=alert_tag(&old);
        assert_eq!(e.alerts.delivered().len(),1);
        assert!(!tag.contains(A));
        assert!(matches!(e.att.update(cx, |a,cx|a.activate_tag(&tag,cx)),Activation::Opened{..}));
        assert_eq!(e.att.update(cx, |a,cx|a.activate_tag(&tag,cx)),Activation::AlreadyOpen);
        act(&e.s,cx,|s,cx|{s.cards.clear();cx.notify()});
        assert!(matches!(e.att.update(cx, |a,cx|a.activate_tag(&tag,cx)),Activation::Resolved{..}));
        assert_eq!(e.alerts.withdrawn(),[old]);
        assert_eq!(answers(cx),0);
    }

    #[gpui_kit::test]
    async fn attention_activation_des_questions_ignore_les_demandes_deja_connues(cx:&mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Granted).await;
        e.att.update(cx,|a,cx|a.set_settings(|v|{v.system=true;v.decisions=false},cx)).unwrap();
        introduce(&e,cx);
        e.att.update(cx,|a,cx|a.set_settings(|v|v.decisions=true,cx)).unwrap();
        wake(&e,cx,T0+1);
        assert!(e.alerts.delivered().is_empty());
        act(&e.s,cx,|s,cx|s.on_update(Update::Question{question:question(A,"question-2",2)},cx));
        wake(&e,cx,T0+2);
        assert_eq!(e.alerts.delivered().len(),1);
    }

    #[gpui_kit::test]
    async fn attention_retrait_du_projet_retire_les_avis_visibles(cx:&mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Granted).await;
        e.att.update(cx,|a,cx|a.set_settings(|v|{v.system=true;v.privacy=Privacy::Project},cx)).unwrap();
        let id=introduce(&e,cx);
        assert_eq!(e.alerts.delivered().len(),1);
        e.att.update(cx,|a,cx|a.set_settings(|v|v.privacy=Privacy::Minimal,cx)).unwrap();
        wake(&e,cx,T0+1);
        assert_eq!(e.alerts.withdrawn(),[id]);
        assert_eq!(e.alerts.delivered().len(),1);
    }

    #[gpui_kit::test]
    async fn attention_reglage_ancien_profil_ne_modifie_pas_le_courant(cx: &mut TestAppContext) {
        let e=env(cx,Storage::memory(),NotifyPermission::Granted).await;
        e.att.update(cx,|a,cx|{
            assert!(a.edit_profile_settings(Some("autre"),|s|s.system=true,cx).is_err());
            assert!(!a.settings().system);
        });
    }
}
