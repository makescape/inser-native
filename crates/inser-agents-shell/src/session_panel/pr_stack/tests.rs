//! US18 · T089 · Lignes de la pile (anglais puis français), fixture rendable de chaque état,
//! parcours piloté et interaction de la surface dans une vraie `SessionPanelView` (harness
//! simulé, double strict de pile, aucune commande, aucun réseau, pas de `Core`).

use std::cell::RefCell;

use gpui_kit::AppContext as _;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_link::{LinkOrigin, PrRef, PrSnapshot};
use inser_core::session_panel::pr_stack::double::StackDouble;

use super::*;

const NOW: i64 = 1_000_000;

fn states() -> Vec<(&'static str, StackView)> {
    stack_fixture_views(NOW)
}

fn state(name: &str) -> StackView {
    states().into_iter().find(|(n, _)| *n == name).map(|(_, v)| v).unwrap_or_else(|| panic!("état {name}"))
}

fn actions(lines: &[StackLine]) -> Vec<StackUiAction> {
    lines.iter().filter_map(|l| l.action).collect()
}

fn find<'a>(lines: &'a [StackLine], suffix: &str) -> Option<&'a StackLine> {
    lines.iter().find(|l| l.id.ends_with(suffix))
}

fn cells<'a>(lines: &'a [StackLine], suffix: &str) -> &'a LayerCells {
    find(lines, suffix).and_then(|l| l.layer.as_ref()).unwrap_or_else(|| panic!("couche {suffix}"))
}

fn slots(lines: &[StackLine], slot: StackSlot) -> Vec<&StackLine> {
    lines.iter().filter(|l| l.slot == slot).collect()
}

#[test]
fn us18_fermee_une_seule_entree_compacte_sans_lecture() {
    for language in [Language::English, Language::French] {
        let lines = with_language(language, || stack_lines(0, &StackView::default(), NOW));
        assert_eq!(lines.len(), 1, "aucun formulaire déplié par défaut");
        assert_eq!(lines[0].action, Some(StackUiAction::Open));
        assert_eq!((lines[0].slot, lines[0].role), (StackSlot::Entry, StackRole::Button));
        let expected = if language == Language::English { "Show the stack" } else { "Afficher la pile" };
        assert_eq!(lines[0].label, expected);
    }
    let summary = with_language(Language::French, || stack_lines(0, &state("ferme-resume"), NOW));
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].label, "Pile de 3 pull requests, #1 bloquée");
    assert_eq!((summary[0].text(), summary[0].detail.as_deref(), summary[0].tone), ("Pile de 3 pull requests", Some("#1 bloquée"), StackTone::Stop));
    let en = with_language(Language::English, || stack_lines(0, &state("ferme-resume"), NOW));
    assert_eq!(en[0].label, "Stack of 3 pull requests, #1 blocked");
    // Ouverte, la fiche ne garde que cette entrée, inerte : tout le reste va à la surface.
    let open = with_language(Language::French, || stack_lines(0, &state("a-rouge"), NOW));
    assert_eq!(slots(&open, StackSlot::Entry).len(), 1);
    assert_eq!(open[0].action, None);
    assert_eq!(open[0].label, summary[0].label);
}

#[test]
fn us18_ac181_chaine_et_blocage_de_a_visibles_aucune_fusion_proposee() {
    let view = state("a-rouge");
    let en = with_language(Language::English, || stack_lines(0, &view, NOW));
    let fr = with_language(Language::French, || stack_lines(0, &view, NOW));
    // De haut en bas : la branche de base, puis l'ancêtre, jusqu'à la PR active.
    let order: Vec<&str> = en.iter().filter(|l| matches!(l.slot, StackSlot::Trunk | StackSlot::Layer)).map(|l| l.id.as_str()).collect();
    assert_eq!(order, ["agents-sp-stack-0-trunk", "agents-sp-stack-0-layer-1", "agents-sp-stack-0-layer-2", "agents-sp-stack-0-layer-3"]);
    assert_eq!(find(&en, "trunk").unwrap().label, "Base branch main");
    assert_eq!(find(&en, "layer-1").unwrap().label, "#1 stack/a on main, Checks failing");
    assert_eq!(find(&fr, "layer-2").unwrap().label, "#2 stack/b sur stack/a, lien confirmé, Contrôles réussis, Attend #1");
    assert_eq!(find(&en, "layer-3").unwrap().label, "#3 stack/c on stack/b, confirmed link, Checks pass, Waits for #1, this pull request");
    let a = cells(&fr, "layer-1");
    assert_eq!((a.number.as_str(), a.head.as_str(), a.base.as_str(), a.link, a.state), ("#1", "stack/a", "sur main", LinkMark::Base, StateMark::Failing));
    assert_eq!((a.state_text.as_str(), a.hold.as_deref(), a.active.as_deref()), ("Contrôles en échec", None, None));
    let c = cells(&fr, "layer-3");
    assert_eq!((c.link, c.link_text.as_deref(), c.state), (LinkMark::Confirmed, Some("lien confirmé"), StateMark::Passing));
    assert_eq!((c.hold.as_deref(), c.active.as_deref()), (Some("Attend #1"), Some("cette pull request")));
    assert_eq!(find(&en, "layer-1").unwrap().tone, StackTone::Stop);
    assert!(!actions(&en).contains(&StackUiAction::Confirm));
    assert!(en.iter().all(|l| !l.label.contains("Merge on GitHub")), "aucune couche dépendante proposée à la fusion");
    let step = find(&en, "step").unwrap();
    assert_eq!((step.slot, step.action), (StackSlot::Primary, Some(StackUiAction::Preview)));
    assert_eq!((step.label.as_str(), step.text()), ("Preview a child pull request from stack/d", "Create a child PR from stack/d…"));
    assert_eq!(find(&fr, "step").unwrap().text(), "Créer une PR enfant depuis stack/d…");
    assert_eq!(find(&fr, "title").unwrap().label, "Pile de pull requests");
    assert_eq!(find(&fr, "pr").unwrap().label, "acme/app#3");
    assert_eq!(find(&fr, "header").unwrap().label, "Lue à l’instant");
    assert_eq!(find(&en, "close").unwrap().label, "Close (Esc)");
    assert!(en.iter().zip(fr.iter()).filter(|(a, b)| a.label != b.label).count() > 6, "libellés traduits");
}

/// Écart de présentation (capture pile.png) : la cause racine se lit une fois, pas par couche.
#[test]
fn us18_la_cause_racine_se_lit_une_seule_fois() {
    let lines = with_language(Language::French, || stack_lines(0, &state("a-rouge"), NOW));
    let stops: Vec<&str> = lines.iter().filter(|l| l.tone == StackTone::Stop).map(|l| l.id.as_str()).collect();
    assert_eq!(stops, ["agents-sp-stack-0-open", "agents-sp-stack-0-layer-1"], "le rouge : l'état de la fiche et la couche en cause");
    let causes = lines.iter().filter(|l| l.slot != StackSlot::Entry && (l.label.contains("échec") || l.label.contains("échouent"))).count();
    assert_eq!(causes, 1, "{lines:#?}");
    for n in [2, 3] {
        assert_eq!(cells(&lines, &format!("layer-{n}")).hold.as_deref(), Some("Attend #1"));
    }
    // Aucun texte ne se répète d'une ligne à l'autre.
    for name in ["a-rouge", "reecriture", "boucle", "a-verifier", "longue"] {
        let lines = with_language(Language::French, || stack_lines(0, &state(name), NOW));
        let mut labels: Vec<&str> = lines.iter().filter(|l| l.slot != StackSlot::Entry).map(|l| l.label.as_str()).collect();
        let all = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), all, "{name} : {lines:#?}");
        assert!(lines.iter().all(|l| !l.label.trim().is_empty()), "{name} : chaque ligne a un nom accessible");
    }
}

#[test]
fn us18_ac182_apercu_montre_l_impact_et_bloque_la_reecriture() {
    let view = state("reecriture");
    let lines = with_language(Language::French, || stack_lines(0, &view, NOW));
    // L'aperçu prend la place de la liste : aucune couche, aucune étape de pile.
    assert!(slots(&lines, StackSlot::Layer).is_empty() && find(&lines, "step").is_none());
    assert_eq!(find(&lines, "title").unwrap().label, "Mettre à jour la base de #2");
    let branches = find(&lines, "preview-title").unwrap();
    assert_eq!(branches.label, "Mise à jour de la base de #2 : stack/a → main");
    assert_eq!(branches.values, ["Base", "stack/a", "devient", "main"]);
    assert_eq!(find(&lines, "preview-columns").unwrap().values, ["Avant", "Après"]);
    for name in ["preview-commits", "preview-files", "preview-behind"] {
        let figure = find(&lines, name).unwrap();
        assert_eq!((figure.slot, figure.values.len()), (StackSlot::Figure, 2), "{name} : avant et après");
    }
    let added = find(&lines, "preview-added").unwrap();
    assert_eq!(added.label, "Ajouté au diff : src/a.rs, tests/a.rs");
    assert_eq!((added.text(), added.values.as_slice()), ("Ajouté au diff", ["src/a.rs".to_string(), "tests/a.rs".to_string()].as_slice()));
    let limits = slots(&lines, StackSlot::Limit);
    assert_eq!(limits.len(), 1, "la limite se lit une fois");
    assert!(limits[0].label.contains("réintroduit 2 commit(s)") && limits[0].tone == StackTone::Stop);
    assert!(limits[0].detail.as_deref().is_some_and(|commits| commits.split(", ").count() == 2), "les commits réintroduits sont montrés");
    assert!(!actions(&lines).contains(&StackUiAction::Confirm), "aucune confirmation possible");
    assert!(find(&lines, "confirm").is_none());
    assert_eq!(find(&lines, "preview-effect").unwrap().label, "Rien n’est envoyé tant qu’une limite reste.");
    let back = find(&lines, "cancel").unwrap();
    assert_eq!((back.label.as_str(), back.action), ("Retour à la pile", Some(StackUiAction::Cancel)));
    let en = with_language(Language::English, || stack_lines(0, &view, NOW));
    assert_eq!(find(&en, "title").unwrap().label, "Update the base of #2");
    assert_eq!(find(&en, "cancel").unwrap().label, "Back to the stack");
}

#[test]
fn us18_ac183_liens_incertains_mis_a_part_et_recus_gardes() {
    let lines = with_language(Language::English, || stack_lines(0, &state("boucle"), NOW));
    let aside = find(&lines, "uncertain").unwrap();
    assert_eq!((aside.slot, aside.tone), (StackSlot::AsideTitle, StackTone::Warn));
    assert_eq!(aside.label, "Links to fix on GitHub. Operations wait until they are fixed.");
    let first = find(&lines, "uncertain-1").unwrap();
    assert_eq!((first.label.as_str(), first.text(), first.detail.as_deref()), ("#1: loop #1 → #2 → #3", "#1", Some("loop #1 → #2 → #3")));
    let step = find(&lines, "step").unwrap();
    assert_eq!((step.label.as_str(), step.slot, step.action), ("Fix the link of #3 on GitHub, then read again", StackSlot::FootNote, None));
    assert!(!actions(&lines).contains(&StackUiAction::Acknowledge), "une boucle ne s'accepte pas");
    assert!(!actions(&lines).contains(&StackUiAction::Preview), "les opérations attendent la correction du lien");
    assert_eq!(find(&lines, "receipts").unwrap().label, "1 earlier receipt kept");
    let fr = with_language(Language::French, || stack_lines(0, &state("boucle"), NOW));
    assert_eq!(find(&fr, "uncertain").unwrap().text(), "Liens à corriger sur GitHub");
    assert_eq!(find(&fr, "receipts").unwrap().label, "1 reçu précédent gardé");
    let pending = with_language(Language::English, || stack_lines(0, &state("a-verifier"), NOW));
    assert_eq!(find(&pending, "pending").unwrap().tone, StackTone::Warn);
    let verify = find(&pending, "verify").unwrap();
    assert_eq!((verify.slot, verify.action), (StackSlot::Primary, Some(StackUiAction::Verify)));
    assert!(!actions(&pending).contains(&StackUiAction::Reread), "une seule relecture proposée");
    // Pendant un échange, plus rien ne se lance : seule la fermeture reste.
    let busy = StackView { busy: true, ..state("a-rouge") };
    let lines = with_language(Language::English, || stack_lines(0, &busy, NOW));
    assert_eq!(actions(&lines), [StackUiAction::Close]);
    assert_eq!(find(&lines, "busy").unwrap().role, StackRole::Status);
}

#[test]
fn us18_la_surface_tient_dans_la_fenetre() {
    // Grande fenêtre : large, haut fixe ; le corps défile dans la hauteur restante.
    assert_eq!(surface_frame(1440.0, 900.0), (640.0, 96.0, 788.0));
    // Petit écran de bureau, fenêtre étroite : toujours dans la fenêtre, marges gardées.
    for (width, height) in [(1024.0, 600.0), (520.0, 360.0), (320.0, 240.0), (20.0, 20.0)] {
        let (w, top, max_height) = surface_frame(width, height);
        assert!(w >= 0.0 && w <= (width - 32.0).max(0.0), "{width}×{height}");
        assert!(top >= 16.0 && top + max_height <= (height - 16.0).max(top), "{width}×{height}");
    }
}

/// La fixture rendue dans une fenêtre de test : l'entrée et la surface, comme dans la fiche.
struct Fixture {
    lines: Vec<StackLine>,
    focus: gpui_kit::FocusHandle,
    pressed: Rc<RefCell<Vec<StackUiAction>>>,
}

impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pressed = self.pressed.clone();
        div().size_full().flex().flex_col().children(render_stack_lines(
            self.lines.clone(),
            &self.focus,
            Rc::new(move |a, _| pressed.borrow_mut().push(a)),
            window,
            cx,
        ))
    }
}

#[gpui_kit::test]
fn us18_pr_stack_fixture_rendable_de_chaque_etat_en_anglais_et_en_francais(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
    });
    let all = states();
    assert_eq!(all.len(), 7, "fermée, A rouge, résumé, longue, réécriture, boucle, à vérifier");
    let long = with_language(Language::French, || stack_lines(0, &state("longue"), NOW));
    assert_eq!(slots(&long, StackSlot::Layer).len(), 14, "une longue pile pour le défilement");
    for language in [Language::English, Language::French] {
        for (_, view) in &all {
            let lines = with_language(language, || stack_lines(0, view, NOW));
            let pressed = Rc::new(RefCell::new(Vec::new()));
            let (window, _) = cx
                .update(|cx| {
                    gpui_kit::open_window(Default::default(), cx, |_, cx| {
                        cx.new(|cx| Fixture { lines, focus: cx.focus_handle(), pressed: pressed.clone() })
                    })
                })
                .unwrap();
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
            // Petit écran de bureau : la surface se replace, rien ne se déclenche.
            cx.simulate_window_resize(window, gpui_kit::size(px(520.), px(360.)));
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
            assert!(pressed.borrow().is_empty(), "le rendu ne déclenche aucune action");
        }
    }
}

/// Une fiche réelle sur la PR C d'une pile de trois, le double de pile imposé.
fn bench(cx: &mut gpui_kit::TestAppContext) -> (gpui_kit::AnyWindowHandle, Entity<SessionPanelView>, StackDouble, ActiveLink) {
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{HarnessLink, View};
    use serde_json::json;

    let forge = StackDouble::three("acme", "app", "synth-user", [1, 2, 3]);
    let mock = MockHarness::new(MockOptions::instant());
    let (window, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_agents_ui::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec!["tache".into()];
            s.tasks.insert(
                "tache".into(),
                serde_json::from_value(json!({"taskId":"tache","repo":"/synthetique/app","engine":"codex","state":"idle"})).unwrap(),
            );
            s
        });
        AgentsStore::set_global(cx, store);
        SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
        cx.default_global::<StackCards>().forge = Some(Arc::new(forge.clone()));
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
    });
    let window: gpui_kit::AnyWindowHandle = window;
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    let active = link_stack(cx, &view, &forge);
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    (window, view, forge, active)
}

pub(crate) fn assert_stack_released(cx: &mut gpui_kit::TestAppContext, view: &Entity<SessionPanelView>) {
    cx.read(|cx| {
        let stacks = cx.global::<StackCards>();
        assert!(!stacks.surfaces.contains_key(&view.entity_id()));
        assert!(!stacks.cards.keys().any(|key| key.entity == view.entity_id()));
    });
}

pub(crate) fn link_stack(cx: &mut gpui_kit::TestAppContext, view: &Entity<SessionPanelView>, forge: &StackDouble) -> ActiveLink {
    let head = forge.with(|w| w.tip("stack/c")).unwrap();
    let pr = PrRef::github("acme", "app", 3).unwrap();
    let snapshot = PrSnapshot {
        pr: pr.clone(),
        title: "Couche C".into(),
        url: pr.url(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "stack/b".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "stack/c".into(),
        head_sha: head,
        observed_at_ms: 1_000,
        account: "synth-user".into(),
    };
    view.update(cx, |v, cx| {
        use inser_core::session_panel::pr_link::{ForgeState, LinkReport, Lookup};
        v.choose_link(snapshot.clone(), LinkOrigin::Manual, cx);
        v.card.as_mut().unwrap().link.report = Some(LinkReport { host: None, unread: None,
            read_at_ms: NOW,
            forge: ForgeState::Ready("synth-user".into()),
            remotes: Vec::new(),
            links: vec![(pr.clone(), Lookup::Found(snapshot.clone()))],
            published: None,
            suggestion: None,
        });
    });
    ActiveLink { pr, origin: LinkOrigin::Manual, saved: true, snapshot: Some(snapshot), fresh: true }
}

#[gpui_kit::test]
fn flo_a06_dialogue_avant_recherche_et_fiche_sur_tour_actif(cx: &mut gpui_kit::TestAppContext) {
    use crate::view::panel_tests::{RUNNING, deux_echap_sans_arret, sans_arret, touche, tour_actif};
    let app = tour_actif(cx);
    app.type_draft(cx, RUNNING);
    touche(app.window, cx, "ctrl-f");
    touche(app.window, cx, "ctrl-shift-b");
    let forge = StackDouble::three("acme", "app", "synth-user", [1, 2, 3]);
    cx.update(|cx| cx.default_global::<StackCards>().forge = Some(Arc::new(forge.clone())));
    let view = cx.read(|cx| app.panel(cx));
    let active = link_stack(cx, &view, &forge);
    app.settle(cx);
    view.update(cx, |v, cx| {
        let (key, step, _) = v.pr_stack_lines(0, &active, cx).unwrap();
        v.pr_stack_action(&key, step, StackUiAction::Open, cx);
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(view.update(cx, |v, cx| v.pr_stack_surface_holds_focus(w, cx)));
    }).unwrap();
    touche(app.window, cx, "escape");
    sans_arret(&app, cx);
    assert!(!view.update(cx, |v, cx| v.pr_stack_surface_open(cx)));
    deux_echap_sans_arret(&app, app.window, cx);
    app.check_draft(cx, RUNNING);
    assert_eq!(forge.effects().reads, 1);
    assert_eq!(forge.effects().children, 0);
}

/// Parcours piloté : fiche réelle, PR C liée, double de pile imposé. Ouverture sur demande,
/// clic périmé ignoré, A fusionnée puis B réécrite hors d'Inser, aperçu, confirmation unique,
/// chaîne recalculée, C intacte.
#[gpui_kit::test]
fn us18_pilote_gpui_pile_sur_double(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, view, forge, active) = bench(cx);
    let render = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    };
    let lines = |cx: &mut gpui_kit::TestAppContext| {
        view.update(cx, |v, cx| with_language(Language::English, || v.pr_stack_lines(0, &active, cx))).expect("carte de pile")
    };
    let act = |cx: &mut gpui_kit::TestAppContext, key: &StackKey, step: u64, action: StackUiAction| {
        view.update(cx, |v, cx| v.pr_stack_action(key, step, action, cx));
        cx.run_until_parked();
    };

    // Fermée : une ligne, aucune lecture ; le point d'entrée du coordinateur rend la même ligne.
    let rows = view.update(cx, |v, cx| v.pr_stack_rows(0, &active, cx).len());
    assert_eq!(rows, 1);
    assert!(!view.update(cx, |v, cx| v.stack_stops_squash(&active, cx)));
    let (key, step, first) = lines(cx);
    assert_eq!(first.len(), 1);
    assert_eq!(forge.effects().reads, 0, "rien n'est lu avant l'ouverture");
    act(cx, &key, step, StackUiAction::Open);
    let (key, step, open) = lines(cx);
    assert_eq!(forge.effects().reads, 1, "une seule lecture par action");
    // Ouverte, la fiche ne porte toujours qu'une ligne : le reste est dans la surface.
    assert_eq!(view.update(cx, |v, cx| v.pr_stack_rows(0, &active, cx).len()), 1);
    assert_eq!(cells(&open, "layer-1").state, StateMark::Failing);
    assert_eq!(cells(&open, "layer-3").hold.as_deref(), Some("Waits for #1"));
    assert!(!actions(&open).contains(&StackUiAction::Confirm));
    assert!(view.update(cx, |v, cx| v.stack_stops_squash(&active, cx)));
    // Un clic d'une étape antérieure est ignoré.
    act(cx, &key, step - 1, StackUiAction::Reread);
    assert_eq!(forge.effects().reads, 1);
    // A traitée et fusionnée (US17 simulée), B réécrite hors d'Inser.
    forge.with(|w| {
        w.set_verdict(1, inser_core::session_panel::pr_ci::Verdict::Passing);
        let receipt = w.squash_merge(1, NOW).unwrap();
        w.rebase_outside("stack/b", &receipt.head_sha, "main");
    });
    act(cx, &key, step, StackUiAction::Reread);
    let (key, step, reread) = lines(cx);
    assert_eq!(find(&reread, "step").unwrap().label, "Preview the base update of #2 to main");
    assert_eq!(find(&reread, "step").unwrap().text(), "Update the base of #2…");
    assert!(cells(&reread, "layer-2").hold.as_deref().is_some_and(|hold| hold.contains("update the base")), "{reread:#?}");
    act(cx, &key, step, StackUiAction::Preview);
    let (key, step, preview) = lines(cx);
    assert_eq!(find(&preview, "preview-title").unwrap().label, "Base update of #2: stack/a → main");
    assert_eq!(find(&preview, "preview-effect").unwrap().label, "Only the base of #2 changes on GitHub. No branch is rewritten.");
    let confirm = find(&preview, "confirm").unwrap();
    assert_eq!((confirm.label.as_str(), confirm.text(), confirm.action), ("Confirm: #2 targets main", "Update the base", Some(StackUiAction::Confirm)));
    assert_eq!(actions(&preview).iter().filter(|a| **a == StackUiAction::Confirm).count(), 1, "une seule confirmation");
    assert_eq!(forge.effects().retargets, 0, "l'aperçu n'a aucun effet");
    act(cx, &key, step, StackUiAction::Confirm);
    let (key, step, done) = lines(cx);
    assert_eq!(find(&done, "result").unwrap().label, "Done: #2 now targets main");
    assert_eq!(find(&done, "receipts").unwrap().label, "1 earlier receipt kept");
    assert_eq!(forge.effects().retargets, 1);
    // Un second clic sur l'ancienne confirmation n'envoie rien.
    act(cx, &key, step - 2, StackUiAction::Confirm);
    act(cx, &key, step, StackUiAction::Confirm);
    assert_eq!(forge.effects().retargets, 1);
    // Chaîne recalculée : B sur main, revalidée ; C toujours dépendante de B et intacte.
    assert!(find(&done, "layer-2").unwrap().label.starts_with("#2 stack/b on main"));
    assert_eq!(find(&done, "step").unwrap().label, "Next: #2 can be merged with “Merge on GitHub”");
    assert_eq!(cells(&done, "layer-3").hold.as_deref(), Some("Waits for #2 to merge"));
    assert_eq!(forge.with(|w| w.pr(3).map(|p| p.base_ref.clone())), Some("stack/b".into()));
    // Verrou aval exposé au coordinateur : C refusée, B admise.
    let (desk, gate_forge, scope) = view.update(cx, |v, cx| v.pr_stack_gate(&active, cx)).expect("verrou");
    let refused = futures::executor::block_on(inser_agents::review::pr_stack::squash_gate_fresh(desk.mutex(), &*gate_forge, &scope, NOW));
    assert!(refused.is_err(), "C ne se fusionne pas avant B");
    // Masquer : une ligne compacte, aucune lecture de plus.
    let reads = forge.effects().reads;
    act(cx, &key, step, StackUiAction::Close);
    let (_, _, closed) = lines(cx);
    assert_eq!(closed.len(), 1);
    assert!(view.update(cx, |v, cx| v.stack_stops_squash(&active, cx)), "replier ne doit pas lever le blocage");
    assert_eq!(forge.effects().reads, reads);
    // Une lecture perdue invalide aussi les clics d’un rendu précédent dans cette fiche.
    let (key, step, _) = lines(cx);
    view.update(cx, |v, _| v.card.as_mut().unwrap().link.report = None);
    act(cx, &key, step, StackUiAction::Reread);
    assert_eq!(forge.effects().reads, reads);
    let effects = forge.effects();
    assert_eq!((effects.squashes, effects.retargets, effects.children, effects.force_pushes), (1, 1, 0, 0));
    render(cx);
}

/// Interaction de la surface dans la fiche réelle : ouverture centrée, clavier piégé, Tab puis
/// Entrée ou Espace, Échap, clic dehors absorbé, clic dedans sans effet, aucune relecture
/// implicite, la fiche derrière reste ouverte.
#[gpui_kit::test]
fn us18_surface_centree_clavier_clic_dehors_et_fermeture(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, view, forge, active) = bench(cx);
    let render = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    };
    let lines = |cx: &mut gpui_kit::TestAppContext| {
        view.update(cx, |v, cx| with_language(Language::English, || v.pr_stack_lines(0, &active, cx))).expect("carte de pile")
    };
    let open = |cx: &mut gpui_kit::TestAppContext| {
        let (key, step, _) = lines(cx);
        view.update(cx, |v, cx| v.pr_stack_action(&key, step, StackUiAction::Open, cx));
        cx.run_until_parked();
        render(cx);
    };
    let shown = |cx: &mut gpui_kit::TestAppContext| view.update(cx, |v, cx| v.pr_stack_surface_open(cx));
    let holds = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| view.update(cx, |v, cx| v.pr_stack_surface_holds_focus(w, cx))).unwrap()
    };
    let panel_holds = |cx: &mut gpui_kit::TestAppContext| cx.update_window(window, |_, w, cx| view.read(cx).contains_focus(w, cx)).unwrap();
    let press = |cx: &mut gpui_kit::TestAppContext, key: &'static str| {
        cx.update_window(window, |_, w, cx| {
            w.press(key, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx);
    };
    let click = |cx: &mut gpui_kit::TestAppContext, x: f32, y: f32| {
        let mut window = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = gpui_kit::point(px(x), px(y));
        window.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
        window.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        cx.run_until_parked();
        render(cx);
    };
    let card_open = |cx: &mut gpui_kit::TestAppContext| view.read_with(cx, |v, _| v.card.is_some());

    // Repliée : rien n'est monté, rien n'est lu.
    render(cx);
    assert!(!shown(cx));
    assert_eq!(forge.effects().reads, 0);

    // Ouverte : la surface est montée par la fiche, tient le clavier, une seule lecture, même
    // après plusieurs rendus.
    open(cx);
    assert!(shown(cx) && holds(cx), "la surface est montée et tient le clavier");
    render(cx);
    render(cx);
    assert_eq!(forge.effects().reads, 1, "aucune relecture implicite");
    let (_, _, chain) = lines(cx);
    assert_eq!(find(&chain, "step").unwrap().action, Some(StackUiAction::Preview));

    // Le clavier avance d'un arrêt à l'autre, comme le fait Tab.
    let reach = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
        cx.update_window(window, |_, w, cx| {
            let target = gpui_kit::ElementId::Name(id.into());
            for _ in 0..12 {
                if w.find(target.clone()).focused() == Some(true) {
                    return true;
                }
                w.focus_next(cx);
                w.render_frame(cx);
            }
            false
        })
        .unwrap()
    };
    // Il atteint l'action ; Entrée ouvre l'aperçu, sans effet distant. (Le bouclage de Tab
    // dans la surface est celui du piège de gpui-kit, tenu par la racine de l'application.)
    assert!(reach(cx, "agents-sp-stack-0-step"), "l'action est un arrêt du clavier");
    assert!(holds(cx), "l'action est dans la surface");
    press(cx, "enter");
    let (_, _, preview) = lines(cx);
    assert!(find(&preview, "preview-title").is_some(), "Entrée lance l'aperçu : {preview:#?}");
    assert!(shown(cx) && holds(cx), "l'aperçu garde le clavier");
    assert_eq!(forge.effects().children, 0);

    // Espace sur « Annuler » : retour à la liste, rien n'est envoyé.
    assert!(reach(cx, "agents-sp-stack-0-cancel"), "« Annuler » est un arrêt du clavier");
    press(cx, "space");
    let (_, _, back) = lines(cx);
    assert!(find(&back, "preview-title").is_none() && find(&back, "layer-3").is_some(), "{back:#?}");
    assert_eq!(forge.effects().children, 0);
    assert!(shown(cx) && holds(cx));

    // Une touche ordinaire ne traverse pas la surface : la fiche reste ouverte, rien ne change.
    let reads = forge.effects().reads;
    press(cx, "j");
    assert!(shown(cx) && card_open(cx));

    // Échap referme la surface seule et rend le clavier à la fiche.
    press(cx, "escape");
    assert!(!shown(cx), "Échap referme la surface");
    assert!(card_open(cx), "la fiche reste ouverte");
    assert!(!holds(cx) && panel_holds(cx), "le clavier revient à la fiche");
    let (_, _, closed) = lines(cx);
    assert_eq!(closed.len(), 1);

    // Rouverte sans relecture. Un clic dans la surface ne la referme pas ; un clic dehors est
    // absorbé : il referme la surface, pas la fiche.
    open(cx);
    assert!(shown(cx));
    let (width, height) = cx.update_window(window, |_, w, _| (f32::from(w.viewport_size().width), f32::from(w.viewport_size().height))).unwrap();
    let (_, top, _) = surface_frame(width, height);
    click(cx, width / 2.0, top + 25.0);
    assert!(shown(cx) && card_open(cx), "un clic dans l'en-tête ne ferme rien");
    click(cx, 3.0, 3.0);
    assert!(!shown(cx), "le clic dehors referme la surface");
    assert!(card_open(cx), "le clic dehors n'atteint pas la fiche");
    assert_eq!(forge.effects().reads, reads, "ouvrir, fermer et cliquer ne relisent rien");

    // En étroit la fiche s’ouvre sur demande. Le voile de la pile ne la referme pas.
    cx.update(|cx| inser_agents::review::panel::SessionPanel::global(cx).update(cx, |p, cx| {
        p.set_inline("tache", false, cx);
        p.toggle_for("tache", cx);
    }));
    render(cx);
    let visible = |cx: &mut gpui_kit::TestAppContext| cx.update_window(window, |_, w, _| {
        w.try_find(crate::session_panel::SESSION_PANEL_ID).is_some()
    }).unwrap();
    assert!(visible(cx));
    open(cx);
    click(cx, 3.0, 3.0);
    assert!(!shown(cx) && visible(cx), "le clic sur le voile ne ferme que la pile");

    // Petit écran de bureau : la surface se replace dans la fenêtre et reste pilotable.
    cx.simulate_window_resize(window, gpui_kit::size(px(520.), px(360.)));
    open(cx);
    assert!(shown(cx) && holds(cx));
    press(cx, "escape");
    assert!(!shown(cx) && visible(cx));
    let effects = forge.effects();
    assert_eq!((effects.squashes, effects.retargets, effects.children, effects.force_pushes), (0, 0, 0, 0));
}

#[gpui_kit::test]
fn us18_la_pile_ne_propose_rien_si_la_pr_liee_a_change(cx: &mut gpui_kit::TestAppContext) {
    let (_window, view, forge, active) = bench(cx);
    let lines = |cx: &mut gpui_kit::TestAppContext| {
        view.update(cx, |v, cx| v.pr_stack_lines(0, &active, cx)).expect("carte de pile")
    };
    let (key, step, _) = lines(cx);
    forge.with(|w| w.push_commit("stack/c", "README.md"));
    view.update(cx, |v, cx| v.pr_stack_action(&key, step, StackUiAction::Open, cx));
    cx.run_until_parked();
    let (key, step, seen) = lines(cx);
    assert!(!actions(&seen).contains(&StackUiAction::Preview), "la tête ne correspond plus à la fiche");
    view.update(cx, |v, cx| v.pr_stack_action(&key, step, StackUiAction::Preview, cx));
    cx.run_until_parked();
    assert!(!actions(&lines(cx).2).contains(&StackUiAction::Confirm));
    assert_eq!(forge.effects().children, 0);
}
