//! US06 · T029 « ouvrir uniquement le brouillon résultant », dans la vraie vue du mode Agents
//! (`AgentsView`, harness simulé avec ses deux sessions de démonstration, double strict de la
//! variante). Quand la variante devient prête sous ce volet, son seul brouillon s'ouvre dans un
//! emplacement libre, avec le projet de la source, sans rien envoyer ni démarrer ; jamais rouvert,
//! refus explicite sans emplacement libre, rien d'ouvert après un changement d'époque ou de profil.
//! Stockage, brouillons et harness restent en mémoire.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions, px, size};
use inser_agents::compose::drafts::{Draft, DraftsStore, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::imports::NewDraftRefusal;
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::variant::double::{Fault, VariantDouble, install_for_tests};
use inser_agents::store::{AgentsStore, DraftSlot, Layout};
use inser_agents::toasts::ToastsStore;
use inser_core::i18n::{Language, with_language};

use super::variant_open_refusal;

/// La première session au repos des données de démonstration du harness simulé ; son fil de
/// démonstration a plusieurs messages.
const SOURCE: &str = "desk-1795932000000-a41c09";
const DRAFT: &str = "Brouillon existant de la source.";

fn settle(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle) {
    for _ in 0..6 {
        cx.run_until_parked();
        mock.settle();
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    }
    cx.run_until_parked();
}

struct Fixture {
    window: AnyWindowHandle,
    mock: MockHarness,
    store: Entity<AgentsStore>,
    double: VariantDouble,
}

/// La session source : son fil lu, un brouillon, affichée seule dans le volet unique.
async fn open(cx: &mut TestAppContext) -> Fixture {
    let mock = MockHarness::new(MockOptions { fixtures: true, ..MockOptions::instant() });
    let double = VariantDouble::new();
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        assert!(install_for_tests(cx, double.clone()), "double posé sur le harness simulé seulement");
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        DraftsStore::global(cx).update(cx, |d, _| {
            d.loaded = true;
            d.save_delay = std::time::Duration::ZERO;
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1100.0), px(800.0)) })),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    settle(cx, &mock, window);
    store.update(cx, |s, cx| {
        assert!(s.tasks.contains_key(SOURCE), "session de démonstration");
        s.nav_open = false;
        s.context_open = false;
        s.set_layout(Layout::One, cx);
        s.open_session(SOURCE, false, cx);
    });
    settle(cx, &mock, window);
    let read = store.update(cx, |s, cx| s.load_transcript(SOURCE, true, cx));
    settle(cx, &mock, window);
    read.await;
    settle(cx, &mock, window);
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(SOURCE, Draft::text(DRAFT), cx)));
    settle(cx, &mock, window);
    mock.clear_calls();
    Fixture { window, mock, store, double }
}

impl Fixture {
    fn draft(&self, cx: &mut TestAppContext, key: &str) -> String {
        cx.update(|cx| DraftsStore::global(cx).read(cx).draft(key).text)
    }

    fn set_draft(&self, cx: &mut TestAppContext, key: &str, text: &str) {
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(key, Draft::text(text), cx)));
        settle(cx, &self.mock, self.window);
    }

    /// Les textes des quatre emplacements de brouillon, dans l'ordre.
    fn slots(&self, cx: &mut TestAppContext) -> Vec<String> {
        DraftSlot::ALL.iter().map(|slot| self.draft(cx, slot.key())).collect()
    }

    /// Ce que montrent les volets : les tâches et les brouillons, puis l'emplacement actif.
    fn shown(&self, cx: &mut TestAppContext) -> (Vec<String>, Option<DraftSlot>) {
        self.store.read_with(cx, |s, _| (s.shown_panes(), s.draft_slot(s.active_pane())))
    }

    fn warnings(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| ToastsStore::global(cx).read(cx).items().iter().map(|t| t.text.clone()).collect())
    }

    fn present(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(id).is_some()
        })
        .unwrap()
    }

    /// Ouvre la comparaison depuis le deuxième message et la confirme (Conserver mes fichiers) ;
    /// rend aussi le texte de ce message.
    fn start(&self, cx: &mut TestAppContext) -> (gpui_kit::Task<()>, String) {
        self.store.update(cx, |s, cx| s.edit_from_message(SOURCE, 2, cx)).expect("aperçu");
        let (token, text) = self.store.read_with(cx, |s, _| {
            let p = s.variant(SOURCE).and_then(|v| v.preview.as_ref()).expect("aperçu");
            (p.token, p.text.clone())
        });
        assert!(!text.trim().is_empty(), "le deuxième message a un texte");
        (self.store.update(cx, |s, cx| s.confirm_variant(SOURCE, token, cx)), text)
    }

    async fn confirm(&self, cx: &mut TestAppContext) -> String {
        let (task, text) = self.start(cx);
        settle(cx, &self.mock, self.window);
        task.await;
        settle(cx, &self.mock, self.window);
        text
    }

    /// Une notification du store sans changement de la variante : « le même événement ».
    fn poke(&self, cx: &mut TestAppContext) {
        self.store.update(cx, |_, cx| cx.notify());
        settle(cx, &self.mock, self.window);
    }

    /// Rien n'est parti : ni démarrage, ni envoi, ni bifurcation, ni édition du fil.
    fn no_host_effect(&self) {
        for method in ["harness_start", "harness_send", "harness_fork_task", "harness_undo_turn", "harness_redo_turn", "harness_restore_checkpoint"] {
            assert!(self.mock.calls_to(method).is_empty(), "{method} : {:?}", self.mock.calls());
        }
    }
}

// Passage None → Some : le brouillon de la variante s'ouvre seul dans le premier emplacement libre
// (le brouillon de nouvelle session déjà rempli est gardé), avec le projet de la source ; rien n'est
// démarré ni envoyé. Une notification identique, le retour à la source puis « Masquer » ne
// rouvrent rien.
#[gpui_kit::test]
async fn variante_prete_ouvre_seulement_son_brouillon_puis_jamais_rouvert(cx: &mut TestAppContext) {
    let f = open(cx).await;
    f.set_draft(cx, NEW_DRAFT, "Brouillon de nouvelle session.");
    f.mock.clear_calls();
    let tasks = f.store.read_with(cx, |s, _| s.tasks.len());
    let repo = f.store.read_with(cx, |s, _| s.tasks[SOURCE].repo.clone());
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None));
    assert!(f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).is_none());

    let message = f.confirm(cx).await;
    let (variant_id, text) = f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).expect("variante prête");
    assert_eq!(text, message);
    // Le seul volet montré est le brouillon de la variante, dans l'emplacement libre suivant.
    let (shown, active) = f.shown(cx);
    assert_eq!(active, Some(DraftSlot::Second), "{shown:?}");
    assert_eq!(f.store.read_with(cx, |s, _| s.draft_project(DraftSlot::Second).cloned()), Some(repo));
    assert!(f.present(cx, "quick-start-mode"), "le compositeur du brouillon est rendu");
    assert_eq!(f.slots(cx), vec!["Brouillon de nouvelle session.".to_string(), message.clone(), String::new(), String::new()]);
    assert_eq!(f.draft(cx, &variant_id), message, "le brouillon de la variante reste sous sa clé");
    assert_eq!(f.draft(cx, SOURCE), DRAFT, "la source garde son brouillon");
    assert_eq!(f.store.read_with(cx, |s, _| s.tasks.len()), tasks, "aucune session créée");
    assert_eq!(f.double.copies(), vec![variant_id.clone()]);
    assert!(f.warnings(cx).is_empty(), "{:?}", f.warnings(cx));
    f.no_host_effect();

    // Le même événement ne rouvre rien, même après être revenu à la source.
    f.poke(cx);
    f.store.update(cx, |s, cx| s.open_session(SOURCE, false, cx));
    settle(cx, &f.mock, f.window);
    f.poke(cx);
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None));
    assert_eq!(f.slots(cx)[2..], [String::new(), String::new()]);
    // « Masquer » efface l'état : rien ne s'ouvre, le brouillon déjà ouvert reste.
    assert!(f.store.update(cx, |s, cx| s.dismiss_variant(SOURCE, cx)));
    settle(cx, &f.mock, f.window);
    f.poke(cx);
    assert!(f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).is_none());
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None));
    assert_eq!(f.slots(cx), vec!["Brouillon de nouvelle session.".to_string(), message, String::new(), String::new()]);
    f.no_host_effect();
}

// Aucun emplacement libre : refus explicite, une seule fois ; aucun brouillon n'est écrasé, aucun
// volet n'est ouvert, rien ne part ; le texte reste dans le panneau de la variante.
#[gpui_kit::test]
async fn variante_prete_sans_emplacement_libre_refus_explicite(cx: &mut TestAppContext) {
    let f = open(cx).await;
    let kept: Vec<String> = (1..=4).map(|n| format!("Brouillon gardé {n}.")).collect();
    for (slot, text) in DraftSlot::ALL.iter().zip(&kept) {
        f.set_draft(cx, slot.key(), text);
    }
    f.mock.clear_calls();
    let message = f.confirm(cx).await;
    let (variant_id, _) = f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).expect("variante prête");
    assert_eq!(f.slots(cx), kept, "aucun brouillon écrasé");
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None), "aucun volet ouvert");
    let warnings = f.warnings(cx);
    assert_eq!(warnings, vec![variant_open_refusal(NewDraftRefusal::NoFreeDraft)]);
    assert!(warnings[0].contains("all drafts are in use") && warnings[0].contains("nothing was sent"), "{warnings:?}");
    assert_eq!(f.draft(cx, &variant_id), message);
    assert_eq!(f.draft(cx, SOURCE), DRAFT);
    // Le même événement ne redit rien et n'ouvre rien, même si une place se libère ensuite.
    f.poke(cx);
    f.set_draft(cx, DraftSlot::Fourth.key(), "");
    f.poke(cx);
    assert_eq!(f.warnings(cx).len(), 1);
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None));
    assert_eq!(f.draft(cx, DraftSlot::Fourth.key()), "");
    f.no_host_effect();
}

// Une copie commencée avant un changement d'époque (reconnexion : la vue est remontée) ou de profil
// se termine sans rien ouvrir ni écrire dans les emplacements ; la variante reste lisible.
#[gpui_kit::test]
async fn variante_prete_apres_changement_d_epoque_ou_de_profil_n_ouvre_rien(cx: &mut TestAppContext) {
    let f = open(cx).await;
    let empty = vec![String::new(); 4];
    // Époque.
    f.double.push_fault(Fault::Delay(10_000));
    let (task, _) = f.start(cx);
    settle(cx, &f.mock, f.window);
    assert_eq!(f.store.read_with(cx, |s, _| s.busy_variant_sources()), vec![SOURCE.to_string()]);
    f.store.update(cx, |s, cx| {
        s.epoch += 1;
        cx.notify();
    });
    settle(cx, &f.mock, f.window);
    // D'autres changements arrivent pendant la copie : la source reste « déjà en copie ».
    f.poke(cx);
    assert_eq!(f.store.read_with(cx, |s, _| s.busy_variant_sources()), vec![SOURCE.to_string()]);
    cx.executor().advance_clock(std::time::Duration::from_secs(11));
    settle(cx, &f.mock, f.window);
    task.await;
    settle(cx, &f.mock, f.window);
    assert!(f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).is_some(), "la copie a abouti");
    assert_eq!(f.slots(cx), empty);
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None));

    // Profil : changé puis rétabli pendant la copie.
    assert!(f.store.update(cx, |s, cx| s.dismiss_variant(SOURCE, cx)));
    f.double.push_fault(Fault::Delay(10_000));
    let (task, _) = f.start(cx);
    settle(cx, &f.mock, f.window);
    assert_eq!(f.store.read_with(cx, |s, _| s.busy_variant_sources()), vec![SOURCE.to_string()]);
    f.store.update(cx, |s, cx| {
        s.bash = true;
        cx.notify();
    });
    settle(cx, &f.mock, f.window);
    f.store.update(cx, |s, cx| {
        s.bash = false;
        cx.notify();
    });
    settle(cx, &f.mock, f.window);
    f.poke(cx);
    assert_eq!(f.store.read_with(cx, |s, _| s.busy_variant_sources()), vec![SOURCE.to_string()]);
    cx.executor().advance_clock(std::time::Duration::from_secs(11));
    settle(cx, &f.mock, f.window);
    task.await;
    settle(cx, &f.mock, f.window);
    assert!(f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).is_some(), "la copie a abouti");
    assert_eq!(f.slots(cx), empty);
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None));
    assert!(f.warnings(cx).is_empty(), "{:?}", f.warnings(cx));
    f.no_host_effect();
}

// AC-06.3 : une copie incomplète n'ouvre rien ; « Reprendre la copie » la termine sous ce volet et
// ouvre alors son brouillon, une seule fois.
#[gpui_kit::test]
async fn variante_incomplete_puis_reprise_ouvre_une_fois(cx: &mut TestAppContext) {
    let f = open(cx).await;
    f.double.push_fault(Fault::Partial);
    let message = f.confirm(cx).await;
    assert!(f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).is_none());
    assert_eq!(f.shown(cx), (vec![SOURCE.to_string()], None));
    assert_eq!(f.slots(cx), vec![String::new(); 4]);
    let task = f.store.update(cx, |s, cx| s.resume_variant(SOURCE, cx));
    settle(cx, &f.mock, f.window);
    task.await;
    settle(cx, &f.mock, f.window);
    assert!(f.store.read_with(cx, |s, _| s.variant_draft(SOURCE)).is_some());
    assert_eq!(f.shown(cx).1, Some(DraftSlot::Primary));
    assert_eq!(f.slots(cx), vec![message, String::new(), String::new(), String::new()]);
    f.poke(cx);
    assert_eq!(f.slots(cx)[1..], [String::new(), String::new(), String::new()]);
    assert_eq!(f.double.copies().len(), 1);
    f.no_host_effect();
}

#[test]
fn refus_d_ouverture_en_anglais_et_en_francais() {
    assert!(variant_open_refusal(NewDraftRefusal::NoFreeDraft).starts_with("The variant’s draft is ready, but all drafts are in use"));
    assert!(variant_open_refusal(NewDraftRefusal::NotLoaded).contains("still loading"));
    assert!(variant_open_refusal(NewDraftRefusal::Empty).contains("empty"));
    with_language(Language::French, || {
        let text = variant_open_refusal(NewDraftRefusal::NoFreeDraft);
        assert!(text.starts_with("Le brouillon de la variante est prêt, mais tous les brouillons sont occupés"), "{text}");
        assert!(text.contains("rien n’est parti"), "{text}");
        assert!(variant_open_refusal(NewDraftRefusal::NotLoaded).contains("se chargent encore"));
    });
}
