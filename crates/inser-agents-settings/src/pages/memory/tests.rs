//! La page de la mémoire, rendue sur le harness simulé : ce qu'elle dit, et ce qu'elle n'envoie pas
//! sans un geste.

use super::*;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, MemoryAdd, set_harness_client};
use inser_core::i18n::{Language, with_language};

/// Un harness simulé dont le drapeau vaut `on`.
fn harness(on: bool) -> MockHarness {
    let flags = [("memory.notes".to_string(), on)].into_iter().collect();
    MockHarness::new(MockOptions { flags_file: Some(flags), ..MockOptions::instant() })
}

fn add(client: &HarnessClient, scope: MemoryScopeName, folder: Option<&str>, text: &str) {
    let call = MemoryAdd { key: format!("cle-{text}"), scope, folder: folder.map(str::to_string), text: text.into() };
    futures::executor::block_on(client.add_memory(call)).unwrap();
}

fn open<'a>(cx: &'a mut TestAppContext, mock: &MockHarness) -> (Entity<AgentsStore>, Entity<MemoryPage>, &'a mut gpui_kit::VisualTestContext) {
    let store = crate::test_support::fresh(cx);
    let client = HarnessClient::new(mock.clone());
    cx.update(|cx| set_harness_client(cx, Some(client)));
    let (page, cx) = cx.add_window_view(MemoryPage::new);
    cx.run_until_parked();
    (store, page, cx)
}

#[gpui_kit::test]
fn la_page_dit_ce_qui_est_donne_et_n_accorde_rien_seule(cx: &mut TestAppContext) {
    for (language, size, active, forget) in [
        (Language::English, "42 / 6,144 bytes given", "Given to sessions until", "Forget"),
        (Language::French, "42 / 6\u{202f}144 octets donnés", "Donnée aux sessions jusqu’au", "Oublier"),
    ] {
        with_language(language, || {
            let mock = harness(true);
            add(&HarnessClient::new(mock.clone()), MemoryScopeName::Project, Some("/projets/app"), "Les tests demandent Docker");
            let (store, _, cx) = open(cx, &mock);
            let id = store.read_with(cx, |s, _| s.memory.view.as_ref().unwrap().scopes[1].notes[0].id.clone());
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("memory-size-/projets/app").label(), Some(size));
                assert_eq!(w.find(format!("memory-note-{id}")).label(), Some("Les tests demandent Docker"));
                assert!(w.find(format!("memory-state-{id}")).label().unwrap().starts_with(active));
                assert_eq!(w.find(format!("memory-forget-{id}")).label(), Some(format!("{forget} · Les tests demandent Docker").as_str()));
                assert!(w.try_find(format!("memory-approve-{id}")).is_none(), "rien à confirmer");
            });
            // Entrée à l'ouverture ne décide de rien.
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            assert!(mock.calls_to("harness_memory_decide").is_empty() && mock.calls_to("harness_memory_forget").is_empty());
        });
    }
}

#[gpui_kit::test]
fn une_saisie_refusee_reste_dans_le_champ(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let mock = harness(true);
        let (store, page, cx) = open(cx, &mock);
        let type_in = |cx: &mut gpui_kit::VisualTestContext, text: &str| {
            let field = page.read_with(cx, |p, _| p.editing.as_ref().unwrap().1.clone());
            cx.update(|w, cx| field.update(cx, |s, cx| s.set_value(text.to_string(), w, cx)));
        };
        cx.update(|w, cx| page.update(cx, |p, cx| p.edit(Editing::New(None), "", w, cx)));
        type_in(cx, "le jeton est ghp_abc");
        page.update(cx, |p, cx| p.save(cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("memory-editor-refused").label(), Some("Cette note semble contenir un secret. Non gardée."));
        });
        page.read_with(cx, |p, cx| assert_eq!(p.editing.as_ref().unwrap().1.read(cx).value().to_string(), "le jeton est ghp_abc"));
        // Trop longue : rien ne part.
        let sent = mock.calls_to("harness_memory_add").len();
        type_in(cx, &"é".repeat(513));
        page.update(cx, |p, cx| p.save(cx));
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_memory_add").len(), sent, "1 026 octets");
        type_in(cx, "Le jeton est dans le coffre.");
        page.update(cx, |p, cx| p.save(cx));
        cx.run_until_parked();
        assert!(page.read_with(cx, |p, _| p.editing.is_none()));
        store.read_with(cx, |s, _| assert_eq!(s.memory.view.as_ref().unwrap().scopes[0].notes.len(), 1));
    });
}

/// Deux refus sans saisie ouverte : sous la note tant qu'elle est là, en haut de page sinon.
#[gpui_kit::test]
fn un_refus_se_lit_a_cote_de_sa_note(cx: &mut TestAppContext) {
    let mock = harness(true);
    add(&HarnessClient::new(mock.clone()), MemoryScopeName::User, None, "Un fait");
    let (store, page, cx) = open(cx, &mock);
    let mut note = store.read_with(cx, |s, _| s.memory.view.as_ref().unwrap().scopes[0].notes[0].clone());
    note.version = 9;
    page.update(cx, |p, cx| p.decide(None, &note, MemoryDecision::Confirm, cx));
    cx.run_until_parked();
    let top = || inser_agents_ui::widgets::settings_ui::id_child(&"memory-error".into(), "message");
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(format!("memory-refused-{}", note.id)).label().unwrap().starts_with("This note changed since you read it."));
        assert!(w.try_find(top()).is_none());
    });
    let gone = MemoryNote { id: "m00000000".into(), ..note };
    page.update(cx, |p, cx| p.decide(None, &gone, MemoryDecision::Confirm, cx));
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find(top()).label().unwrap().starts_with("This note changed since you read it."));
    });
}

#[gpui_kit::test]
fn l_oubli_demande_confirmation_puis_dit_ce_qui_reste(cx: &mut TestAppContext) {
    let mock = harness(true);
    add(&HarnessClient::new(mock.clone()), MemoryScopeName::User, None, "Un fait");
    let (store, page, cx) = open(cx, &mock);
    let id = store.read_with(cx, |s, _| s.memory.view.as_ref().unwrap().scopes[0].notes[0].id.clone());
    page.update(cx, |p, cx| {
        p.forgetting = Some(id.clone());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(mock.calls_to("harness_memory_forget").is_empty(), "ouvrir la confirmation n'oublie rien");
    page.update(cx, |p, cx| p.forget(id, cx));
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("memory-forgotten").label(), Some("Note forgotten. No session received it."));
    });
}

/// Sans réglage, la mémoire est allumée : la page le dit, et dit que rien n'y entre sans accord.
#[gpui_kit::test]
fn un_profil_neuf_dit_que_rien_n_est_retenu_sans_accord(cx: &mut TestAppContext) {
    for (language, said) in [
        (Language::English, "On. Nothing is kept without your agreement. Your notes go with the first message, then only what changed."),
        (Language::French, "Allumé. Rien n’est retenu sans ton accord. Tes notes partent avec le premier message, puis seulement ce qui change."),
    ] {
        with_language(language, || {
            let mock = MockHarness::new(MockOptions::instant());
            let (store, _, cx) = open(cx, &mock);
            store.read_with(cx, |s, _| assert!(s.memory.error.is_none() && !s.memory.serves() && s.memory.view.as_ref().unwrap().enabled));
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("memory-switch-state").label(), Some(said));
                assert!(w.try_find("memory-restart").is_none(), "rien à relancer");
            });
        });
    }
}

#[gpui_kit::test]
fn eteinte_la_page_lit_et_oublie_mais_n_ajoute_rien(cx: &mut TestAppContext) {
    let mock = harness(true);
    add(&HarnessClient::new(mock.clone()), MemoryScopeName::User, None, "Un fait");
    let (store, _, cx) = open(cx, &mock);
    let id = store.read_with(cx, |s, _| s.memory.view.as_ref().unwrap().scopes[0].notes[0].id.clone());
    store.update(cx, |s, cx| {
        s.memory.view.as_mut().unwrap().enabled = false;
        cx.notify();
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("memory-add-user").is_none() && w.try_find("memory-pick").is_none());
        assert!(w.try_find(format!("memory-edit-{id}")).is_none());
        assert!(w.try_find(format!("memory-forget-{id}")).is_some());
        // Le drapeau vaut encore « allumé » pour le prochain démarrage : la page le dit.
        assert_eq!(w.find("memory-switch-state").label(), Some("Turned on. Restart the harness to apply it."));
    });
}

/// Deux copies d'une note reprise ailleurs portent le même identifiant : la décision nomme le projet de la
/// ligne choisie, et la saisie ne s'ouvre que sous elle.
#[gpui_kit::test]
fn une_decision_porte_sur_la_copie_choisie(cx: &mut TestAppContext) {
    let mock = harness(true);
    add(&HarnessClient::new(mock.clone()), MemoryScopeName::Project, Some("/projets/app"), "Les tests demandent Docker");
    let (store, page, cx) = open(cx, &mock);
    let id = store.update(cx, |s, cx| {
        let view = s.memory.view.as_mut().unwrap();
        let mut copy = view.scopes[1].clone();
        view.scopes[1].notes[0].state = MemoryState::Suspended;
        (copy.project, copy.notes[0].state) = (Some("/projets/ailleurs".into()), MemoryState::Suspended);
        view.scopes.push(copy);
        cx.notify();
        view_id(s)
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("agents-memory-/projets/ailleurs").click(format!("memory-edit-{id}"), cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("memory-editor-save").len(), 1);
    });
    page.update(cx, |p, cx| p.close_editor(cx));
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("agents-memory-/projets/ailleurs").click(format!("memory-approve-{id}"), cx);
    });
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_memory_decide")[0]["folder"], "/projets/ailleurs");
}

/// Le dossier a disparu : l'avis, la note et la taille disent tous les trois qu'elle n'est pas donnée.
#[gpui_kit::test]
fn un_projet_absent_ne_dit_rien_de_donne(cx: &mut TestAppContext) {
    let mock = harness(true);
    add(&HarnessClient::new(mock.clone()), MemoryScopeName::Project, Some("/projets/app"), "Les tests demandent Docker");
    let (store, _, cx) = open(cx, &mock);
    let id = store.update(cx, |s, cx| {
        s.memory.view.as_mut().unwrap().scopes[1].present = false;
        cx.notify();
        view_id(s)
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("memory-missing-/projets/app").label().unwrap().contains("Its notes are not given"));
        assert_eq!(w.find("memory-size-/projets/app").label(), Some("42 / 6,144 bytes, not given"));
        assert!(w.find(format!("memory-state-{id}")).label().unwrap().contains("Not given while its folder is missing"));
    });
}

fn view_id(s: &AgentsStore) -> String {
    s.memory.view.as_ref().unwrap().scopes[1].notes[0].id.clone()
}
