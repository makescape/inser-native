//! Le projet de la session affichée survit au harness qui la connaissait : changement de harness,
//! relance de l'application, redémarrage. Chaque harness a ses propres sessions ; le mock qui
//! remplace le premier n'en connaît aucune.

use std::sync::Arc;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use serde_json::json;

use super::common::*;
use crate::compose::drafts::{Draft, DraftsStore, NEW_DRAFT};
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::{HarnessClient, TaskView, set_harness_client};
use crate::store::*;

const PROJECT: &str = "/dev/projet";
const OTHER: &str = "/dev/autre";

fn on(id: &str, repo: &str) -> TaskView {
    TaskView { repo: repo.into(), ..view(id) }
}

/// Une fenêtre qui montre les sessions `shown` (tâche, dossier), la première active, aucun projet
/// choisi pour le fil à venir.
fn watching(cx: &mut TestAppContext, shown: &[(&str, &str)]) -> Entity<AgentsStore> {
    let store = fresh(cx);
    act(&store, cx, |s, cx| {
        s.panes = shown.iter().map(|(id, _)| id.to_string()).collect();
        s.tasks = shown.iter().map(|(id, repo)| (id.to_string(), on(id, repo))).collect();
        s.changed(cx);
    });
    store
}

async fn connect(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let task = act(store, cx, |s, cx| s.connect(cx));
    settle(store, cx);
    task.await;
    settle(store, cx);
    assert_eq!(read(store, cx, |s| s.link.clone()), HarnessLink::Ready);
}

fn another_harness(cx: &mut TestAppContext) -> MockHarness {
    let mock = MockHarness::new(MockOptions::instant());
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock.clone()))));
    mock
}

/// Réglages › Application : l'autre harness, puis sa connexion.
async fn switch(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    another_harness(cx);
    act(store, cx, |s, _| s.rt.switching = true);
    connect(store, cx).await;
}

/// Le brouillon affiché et son projet.
fn start_screen(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> (DraftSlot, Option<String>) {
    read(store, cx, |s| {
        let slot = s.draft_slot(s.active_pane()).expect("un brouillon est affiché");
        (slot, s.draft_project(slot).cloned())
    })
}

fn write_draft(cx: &mut TestAppContext, slot: DraftSlot, text: &str) {
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(slot.key(), Draft::text(text), cx)));
}

fn repository_drafts(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let store = fresh(cx);
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.load(cx)));
    act(&store, cx, |s, cx| {
        s.link = HarnessLink::Ready;
        s.connected = true;
        s.new_session(Some(PROJECT.into()), cx);
    });
    store
}

#[gpui_kit::test]
fn session_roots_drafts_preserve_hidden_text_focus_and_screen(cx: &mut TestAppContext) {
    let store = repository_drafts(cx);
    write_draft(cx, DraftSlot::Primary, "consigne API");
    write_draft(cx, DraftSlot::Second, "texte existant");
    act(&store, cx, |s, cx| {
        s.set_draft_project(DraftSlot::Second, Some("/dev/avant".into()), cx);
        s.open_repository_drafts(DraftSlot::Primary, PROJECT, &[OTHER.into()], cx).unwrap();
        assert_eq!(s.pane_count(), 2);
        assert_eq!(s.draft_slot(s.active_pane()), Some(DraftSlot::Primary));
        assert_eq!(s.draft_slot(1), Some(DraftSlot::Third));
        assert_eq!(s.draft_project(DraftSlot::Third).map(String::as_str), Some(OTHER));
        assert_eq!(s.draft_project(DraftSlot::Second).map(String::as_str), Some("/dev/avant"));
        let drafts = DraftsStore::global(cx);
        for (slot, text) in [(DraftSlot::Primary, "consigne API"), (DraftSlot::Second, "texte existant"), (DraftSlot::Third, "")] {
            assert_eq!(drafts.read(cx).draft(slot.key()).text, text);
        }
        let split = s.screen();
        assert_eq!(AgentsStore::from_storage(&crate::persist::storage(cx)).screen(), split);
        s.go_back(cx);
        assert_eq!(s.pane_count(), 1);
        assert_eq!(s.draft_project(DraftSlot::Primary).map(String::as_str), Some(PROJECT));
        s.go_forward(cx);
        assert_eq!(s.screen(), split);
    });
}

#[gpui_kit::test]
async fn session_roots_drafts_preserve_projects_and_attachments_on_reconnect(cx: &mut TestAppContext) {
    use crate::compose::drafts::DraftFile;
    let store = repository_drafts(cx);
    let original = Draft {
        text: "texte du principal".into(),
        files: vec![DraftFile { name: "exemple.txt".into(), content: "pièce du principal".into(), size: 19 }],
    };
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, original.clone(), cx));
    act(&store, cx, |s, cx| {
        s.open_repository_drafts(DraftSlot::Primary, PROJECT, &[OTHER.into()], cx).unwrap();
        s.focus_pane(1, cx);
    });
    switch(&store, cx).await;
    assert_eq!(start_screen(&store, cx), (DraftSlot::Second, Some(OTHER.into())));
    assert_eq!(read(&store, cx, |s| s.draft_project(DraftSlot::Primary).cloned()), Some(PROJECT.into()));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), original);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(DraftSlot::Second.key())), Draft::default());
}

#[gpui_kit::test]
fn session_roots_drafts_refuse_partial_open_and_in_flight_slots(cx: &mut TestAppContext) {
    let store = repository_drafts(cx);
    act(&store, cx, |s, cx| {
        s.rt.starting_drafts.insert(A.into(), DraftSlot::Third);
        let drafts = DraftsStore::global(cx);
        let _read = drafts.update(cx, |d, cx| d.begin_attachment_read(DraftSlot::Fourth.key(), cx));
        let before = s.screen();
        assert!(s.open_repository_drafts(DraftSlot::Primary, PROJECT, &[OTHER.into(), "/dev/trois".into()], cx).is_err());
        assert_eq!(s.screen(), before);
        assert!(s.draft_project(DraftSlot::Second).is_none());
        s.open_repository_drafts(DraftSlot::Primary, PROJECT, &[OTHER.into()], cx).unwrap();
        assert_eq!(s.draft_slot(1), Some(DraftSlot::Second));
        assert!(drafts.read(cx).reading_attachments(DraftSlot::Fourth.key()));
    });
}

#[gpui_kit::test]
fn session_roots_drafts_refuse_a_different_project_or_link_and_never_steal_a_pane(cx: &mut TestAppContext) {
    let store = repository_drafts(cx);
    act(&store, cx, |s, cx| {
        s.add_pane(cx);
        s.set_draft_project(DraftSlot::Second, Some("/dev/avant".into()), cx);
        s.focus_pane(0, cx);
        s.set_draft_project(DraftSlot::Third, Some(OTHER.into()), cx);
        s.stage_worktree(DraftSlot::Third, Some("branche".into()), cx);
        let before = s.screen();
        assert!(s.open_repository_drafts(DraftSlot::Primary, OTHER, &[PROJECT.into()], cx).is_err());
        s.rt.switching = true;
        assert!(s.open_repository_drafts(DraftSlot::Primary, PROJECT, &[OTHER.into()], cx).is_err());
        s.rt.switching = false;
        assert_eq!(s.screen(), before);
        s.open_repository_drafts(DraftSlot::Primary, PROJECT, &[OTHER.into()], cx).unwrap();
        assert_eq!(s.draft_slot(1), Some(DraftSlot::Second));
        assert_eq!(s.draft_slot(2), Some(DraftSlot::Fourth));
        assert_eq!(s.staged_worktree(DraftSlot::Third).map(String::as_str), Some("branche"));
    });
}

#[gpui_kit::test]
async fn changer_de_harness_garde_le_projet_de_la_session_affichee(cx: &mut TestAppContext) {
    let store = watching(cx, &[(A, PROJECT)]);
    switch(&store, cx).await;
    assert!(read(&store, cx, |s| s.panes.is_empty()));
    assert_eq!(start_screen(&store, cx), (DraftSlot::Primary, Some(PROJECT.into())));
    // ⌘N le garde aussi.
    act(&store, cx, |s, cx| s.new_session_here(cx));
    assert_eq!(start_screen(&store, cx), (DraftSlot::Primary, Some(PROJECT.into())));
}

#[gpui_kit::test]
async fn nouvelle_session_pendant_le_changement_de_harness(cx: &mut TestAppContext) {
    let store = watching(cx, &[(A, PROJECT)]);
    act(&store, cx, |s, cx| {
        s.rt.switching = true;
        s.disconnect(cx);
        assert!(s.tasks.is_empty());
        s.new_session_here(cx);
    });
    assert_eq!(start_screen(&store, cx).1.as_deref(), Some(PROJECT));
}

#[gpui_kit::test]
async fn changer_de_harness_depuis_une_copie_propose_son_projet(cx: &mut TestAppContext) {
    let kernel = format!("{PROJECT}.worktrees/kernel-{A}");
    let bash = format!("{PROJECT}.worktrees/bash-0b9e6a52-6c1f-4f3e-9d0a-5a1c2b3d4e5f");
    for copy in [kernel, bash] {
        let store = watching(cx, &[(A, &copy)]);
        switch(&store, cx).await;
        assert_eq!(start_screen(&store, cx).1.as_deref(), Some(PROJECT), "{copy}");
    }
}

#[gpui_kit::test]
async fn changer_de_harness_depuis_une_session_sans_projet(cx: &mut TestAppContext) {
    let store = watching(cx, &[(A, &format!("/donnees/sessions/{A}"))]);
    // Le projet d'un fil précédent n'est pas celui de la session qu'on regarde.
    act(&store, cx, |s, cx| s.set_draft_repo(Some(OTHER.into()), cx));
    switch(&store, cx).await;
    assert_eq!(start_screen(&store, cx), (DraftSlot::Primary, None));
}

/// Seuls le texte ou l'envoi en cours protègent le brouillon de l'écran de départ : vide, il suit la
/// session.
#[gpui_kit::test]
async fn changer_de_harness_laisse_un_brouillon_ecrit_intact(cx: &mut TestAppContext) {
    for own in [Some(OTHER), None] {
        for (text, starting) in [("", false), ("déjà écrit", false), ("", true)] {
            let store = watching(cx, &[(A, PROJECT)]);
            act(&store, cx, |s, cx| {
                s.set_draft_repo(own.map(Into::into), cx);
                if starting {
                    s.rt.starting_drafts.insert(B.into(), DraftSlot::Primary);
                }
            });
            write_draft(cx, DraftSlot::Primary, text);
            switch(&store, cx).await;
            let project = if text.is_empty() && !starting { Some(PROJECT) } else { own };
            assert_eq!(start_screen(&store, cx), (DraftSlot::Primary, project.map(Into::into)), "{own:?} {text} {starting}");
            assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT)), Draft::text(text));
            write_draft(cx, DraftSlot::Primary, "");
        }
    }
}

#[gpui_kit::test]
async fn changer_de_harness_avec_plusieurs_volets_suit_le_volet_actif(cx: &mut TestAppContext) {
    for (active, project) in [(0, PROJECT), (1, OTHER)] {
        let store = watching(cx, &[(A, PROJECT), (B, OTHER)]);
        act(&store, cx, |s, cx| s.focus_pane(active, cx));
        switch(&store, cx).await;
        assert_eq!(start_screen(&store, cx), (DraftSlot::Primary, Some(project.into())));
    }
}

/// Un brouillon ouvert à côté de la session active reste seul à l'écran, sans second écran de départ :
/// il garde le projet qu'on lui a choisi, même vide ; sans projet et vide, il suit la session. Actif, il
/// n'a rien à suivre.
#[gpui_kit::test]
async fn changer_de_harness_avec_un_brouillon_a_cote(cx: &mut TestAppContext) {
    for (active, own, text, project) in [
        (0, None, "", Some(PROJECT)),
        (0, Some(OTHER), "", Some(OTHER)),
        (0, None, "déjà écrit", None),
        (0, Some(OTHER), "déjà écrit", Some(OTHER)),
        (1, None, "", None),
    ] {
        let store = watching(cx, &[(A, PROJECT)]);
        act(&store, cx, |s, cx| {
            s.draft_panes = vec![DraftPane { at: 1, slot: DraftSlot::Second }];
            s.assign_draft_project(DraftSlot::Second, own.map(Into::into));
            s.focus_pane(active, cx);
            s.changed(cx);
        });
        write_draft(cx, DraftSlot::Second, text);
        switch(&store, cx).await;
        assert_eq!(start_screen(&store, cx), (DraftSlot::Second, project.map(Into::into)), "{active} {own:?} {text}");
        assert_eq!(read(&store, cx, |s| s.pane_count()), 1);
        write_draft(cx, DraftSlot::Second, "");
    }
}

/// L'application se ferme sur une session, puis se rouvre sur un harness qui ne la connaît pas.
#[gpui_kit::test]
async fn relance_de_l_application_avec_un_autre_harness(cx: &mut TestAppContext) {
    watching(cx, &[(A, PROJECT)]);
    let storage = cx.update(|cx| crate::persist::storage(cx));
    assert_eq!(storage.get_json(SCREEN_KEY)["paneProject"], json!({"task": A, "repo": PROJECT}));
    another_harness(cx);
    let store = cx.new(|_| {
        let mut s = AgentsStore::from_storage(&storage);
        (s.link_retry_ms, s.liveness_ms) = (0, None);
        s
    });
    cx.update(|cx| AgentsStore::set_global(cx, store.clone()));
    assert_eq!(read(&store, cx, |s| s.panes.clone()), [A]);
    connect(&store, cx).await;
    assert_eq!(start_screen(&store, cx), (DraftSlot::Primary, Some(PROJECT.into())));
}

/// Le projet gardé vaut pour sa session seule ; illisible, il n'en invente pas.
#[gpui_kit::test]
async fn projet_garde_illisible_ou_d_une_autre_session(cx: &mut TestAppContext) {
    for (kept, project) in [
        (json!({"task": A, "repo": PROJECT}), Some(PROJECT)),
        (json!({"task": B, "repo": PROJECT}), None),
        (json!({"task": A, "repo": 3}), None),
        (json!("x"), None),
    ] {
        fresh(cx);
        let storage = cx.update(|cx| crate::persist::storage(cx));
        storage.set_json(SCREEN_KEY, &json!({"panes": [A], "paneProject": kept})).unwrap();
        let store = cx.new(|_| AgentsStore::from_storage(&storage));
        act(&store, cx, |s, cx| s.new_session_here(cx));
        assert_eq!(start_screen(&store, cx).1.as_deref(), project, "{kept}");
    }
}

/// Le même harness redémarre : il rend la session, ou l'a perdue, ou ne sait pas encore le dire.
#[gpui_kit::test]
async fn redemarrage_du_harness(cx: &mut TestAppContext) {
    let created = json!([{"taskId": A, "seq": 1, "tsMs": 1, "kind": "task.created", "payload": {"repo": PROJECT, "engine": "codex"}}]);
    for (journal, kept) in [(Ok(created), true), (Ok(json!([])), false), (Err("indisponible".to_string()), true)] {
        let store = watching(cx, &[(A, PROJECT)]);
        let mock = another_harness(cx);
        let answer = journal.clone();
        mock.set_override("harness_journal", Some(Arc::new(move |_, _| Box::pin(std::future::ready(answer.clone())))));
        connect(&store, cx).await;
        assert_eq!(read(&store, cx, |s| s.panes == [A]), kept, "{journal:?}");
        act(&store, cx, |s, cx| s.new_session_here(cx));
        assert_eq!(start_screen(&store, cx).1.as_deref(), Some(PROJECT), "{journal:?}");
    }
}
