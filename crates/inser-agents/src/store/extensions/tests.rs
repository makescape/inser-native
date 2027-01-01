//! Les gestes sur les extensions : l'accord porte l'empreinte lue, une fiche fermée ne revient pas,
//! et une révision périmée relit la liste.

use gpui_kit::{AppContext as _, Entity, TestAppContext};

use super::*;
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::{ExtensionHookState, ExtensionState, set_harness_client};
use crate::persist::Storage;

fn store(cx: &mut TestAppContext, on: bool) -> (Entity<AgentsStore>, MockHarness) {
    let flags = [("extensions".to_string(), on)].into_iter().collect();
    let mock = MockHarness::new(MockOptions { flags_file: Some(flags), ..MockOptions::instant() });
    let client = HarnessClient::new(mock.clone());
    let store = cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(client));
        let mut s = AgentsStore::empty();
        s.connected = true;
        cx.new(|_| s)
    });
    (store, mock)
}

fn run<T: 'static>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, f: impl FnOnce(&mut AgentsStore, &mut Context<AgentsStore>) -> Task<T>) -> T {
    let task = store.update(cx, f);
    cx.run_until_parked();
    cx.foreground_executor().block_test(task)
}

fn git(url: &str) -> ExtensionReviewCall {
    ExtensionReviewCall { source: Some(ExtensionSource::Git { url: url.into(), reference: None, subdir: None }), id: None }
}

const URL: &str = "https://github.com/exemple/outils";

/// La lecture en cours rend la liste fournie après le geste. La suivante échoue.
fn delayed_list(store: &Entity<AgentsStore>, mock: &MockHarness, cx: &mut TestAppContext, list: serde_json::Value) -> impl FnOnce(&mut TestAppContext) + use<> {
    let (release, wait) = futures::channel::oneshot::channel();
    let pending = std::sync::Mutex::new(Some((wait, list)));
    mock.set_override("harness_extensions", Some(std::sync::Arc::new(move |_, _| {
        let (wait, list) = pending.lock().unwrap().take().unwrap();
        Box::pin(async move {
            wait.await.unwrap();
            Ok(serde_json::json!({ "extensions": list }))
        })
    })));
    let old = store.update(cx, |s, cx| s.load_extensions(true, cx));
    cx.run_until_parked();
    mock.set_override("harness_extensions", Some(std::sync::Arc::new(|_, _| Box::pin(async { Err("connexion perdue".into()) }))));
    move |cx| {
        release.send(()).unwrap();
        cx.run_until_parked();
        cx.foreground_executor().block_test(old);
    }
}

#[gpui_kit::test]
fn l_accord_porte_sur_l_empreinte_de_la_fiche_affichee(cx: &mut TestAppContext) {
    let (store, mock) = store(cx, true);
    assert!(run(&store, cx, |s, cx| s.review_extension(git(URL), cx)));
    let (id, digest) = store.read_with(cx, |s, _| {
        let review = s.extensions.review.as_ref().unwrap();
        (review.review_id.clone(), review.digest.clone())
    });
    assert!(mock.calls_to("harness_extension_install").is_empty(), "lire n'installe rien");
    let finish = delayed_list(&store, &mock, cx, serde_json::json!([{
        "id": "autre", "name": "Autre", "digest": "abc", "source": { "kind": "folder", "path": "/projets/autre" },
        "scope": { "kind": "all" }, "state": "off", "revision": 7, "installedMs": 1, "updatedMs": 2
    }]));
    let scope = ExtensionScope::Projects { projects: vec!["/projets/app".into()] };
    assert!(run(&store, cx, |s, cx| s.install_extension(Some(scope), cx)));
    finish(cx);
    let sent = &mock.calls_to("harness_extension_install")[0];
    assert_eq!((sent["reviewId"].as_str(), sent["digest"].as_str()), (Some(id.as_str()), Some(digest.as_str())));
    store.read_with(cx, |s, _| {
        assert!(s.extensions.review.is_none() && s.extensions.op.is_none());
        let installed = s.extensions.entry("outils").unwrap();
        assert_eq!(installed.state, ExtensionState::Active);
        assert!(installed.contents.as_ref().unwrap().hooks.iter().any(|h| h.state == ExtensionHookState::Undecided));
        assert_eq!(s.extensions.entry("autre").map(|e| e.state), Some(ExtensionState::Off));
        assert!(s.extensions.error.is_some());
    });
    // Sans fiche, rien ne part.
    assert!(!run(&store, cx, |s, cx| s.install_extension(Some(ExtensionScope::All), cx)));
    assert_eq!(mock.calls_to("harness_extension_install").len(), 1);
}

#[gpui_kit::test]
fn une_fiche_abandonnee_ne_revient_pas(cx: &mut TestAppContext) {
    let (store, _) = store(cx, true);
    let task = store.update(cx, |s, cx| s.review_extension(git(URL), cx));
    store.update(cx, |s, cx| s.close_extension_review(cx));
    cx.run_until_parked();
    assert!(!cx.foreground_executor().block_test(task));
    store.read_with(cx, |s, _| assert!(s.extensions.review.is_none() && s.extensions.op.is_none()));
    // La source suivante se lit normalement.
    assert!(run(&store, cx, |s, cx| s.review_extension(git(URL), cx)));
}

#[gpui_kit::test]
fn une_revision_perimee_relit_la_liste(cx: &mut TestAppContext) {
    let (store, mock) = store(cx, true);
    run(&store, cx, |s, cx| s.review_extension(git(URL), cx));
    run(&store, cx, |s, cx| s.install_extension(Some(ExtensionScope::All), cx));
    store.update(cx, |s, _| s.extensions.list.as_mut().unwrap()[0].revision = 99);
    let reads = mock.calls_to("harness_extensions").len();
    assert!(!run(&store, cx, |s, cx| s.set_extension("outils", Some(false), None, cx)));
    assert_eq!(mock.calls_to("harness_extensions").len(), reads + 1);
    store.read_with(cx, |s, _| {
        assert_eq!(s.extensions.refused.as_deref(), Some("outils"));
        assert_ne!(s.extensions.entry("outils").unwrap().revision, 99, "la vraie révision est relue");
    });
    assert!(run(&store, cx, |s, cx| s.set_extension("outils", Some(false), None, cx)));
    store.read_with(cx, |s, _| assert_eq!(s.extensions.entry("outils").unwrap().state, ExtensionState::Off));
    let before = store.read_with(cx, |s, _| serde_json::json!(s.extensions.list));
    let finish = delayed_list(&store, &mock, cx, before);
    assert!(run(&store, cx, |s, cx| s.remove_extension("outils", cx)));
    finish(cx);
    store.read_with(cx, |s, _| assert!(s.extensions.list.as_ref().unwrap().is_empty()));
}

/// Une décision nomme une commande et la révision lue. Une commande qui n'est plus là relit la liste, sans
/// rien accorder ; une nouvelle version redemande tout.
#[gpui_kit::test]
fn une_decision_porte_sur_une_seule_commande(cx: &mut TestAppContext) {
    use ExtensionHookState::{Allowed, Refused, Undecided};
    let (store, mock) = store(cx, true);
    run(&store, cx, |s, cx| s.review_extension(git(URL), cx));
    run(&store, cx, |s, cx| s.install_extension(Some(ExtensionScope::All), cx));
    let read = |cx: &mut TestAppContext| store.read_with(cx, |s, _| {
        let entry = s.extensions.entry("outils").unwrap();
        (entry.revision, entry.contents.as_ref().unwrap().hooks.clone())
    });
    let states = |cx: &mut TestAppContext| read(cx).1.iter().map(|hook| hook.state).collect::<Vec<_>>();
    assert_eq!(states(cx), [Undecided, Undecided], "installer n'accorde rien");
    let (revision, hooks) = read(cx);
    assert!(run(&store, cx, |s, cx| s.decide_extension_hook("outils", revision, &hooks[1].digest, ExtensionHookDecision::Allow, cx)));
    assert_eq!(mock.calls_to("harness_extension_hook"), [serde_json::json!({"id": "outils", "revision": revision, "digest": hooks[1].digest, "decision": "allow"})]);
    assert_eq!(states(cx), [Undecided, Allowed], "l'autre attend toujours");
    // La révision suivante est celle de la liste relue ; une plus ancienne est refusée.
    let (stale, revision) = (revision, read(cx).0);
    assert!(stale < revision);
    assert!(!run(&store, cx, |s, cx| s.decide_extension_hook("outils", stale, &hooks[0].digest, ExtensionHookDecision::Refuse, cx)));
    assert_eq!(states(cx), [Undecided, Allowed]);
    assert!(run(&store, cx, |s, cx| s.decide_extension_hook("outils", revision, &hooks[0].digest, ExtensionHookDecision::Refuse, cx)));
    assert_eq!(states(cx), [Refused, Allowed]);

    let revision = read(cx).0;
    let reads = mock.calls_to("harness_extensions").len();
    assert!(!run(&store, cx, |s, cx| s.decide_extension_hook("outils", revision, &"0".repeat(64), ExtensionHookDecision::Allow, cx)));
    assert_eq!(mock.calls_to("harness_extensions").len(), reads + 1, "elle a changé : relue");
    store.read_with(cx, |s, _| {
        assert_eq!(s.extensions.refused.as_deref(), Some("outils"));
        assert!(s.extensions.action_error.as_ref().unwrap().starts_with("extension_changed") && s.extensions.op.is_none());
    });
    // Refusé pendant qu'il tourne, et pas encore arrêté : le refus est écrit, la liste le montre.
    let reads = mock.calls_to("harness_extensions").len();
    let still: crate::harness::mock::Override = std::sync::Arc::new(|params, mock| {
        let written = mock.real_call("harness_extension_hook", params);
        Box::pin(async move {
            written.await?;
            Err("extension_failed: a hook of this extension was told to stop and has not ended yet".to_string())
        })
    });
    mock.set_override("harness_extension_hook", Some(still));
    assert!(!run(&store, cx, |s, cx| s.decide_extension_hook("outils", revision, &hooks[1].digest, ExtensionHookDecision::Refuse, cx)));
    mock.set_override("harness_extension_hook", None);
    assert_eq!(mock.calls_to("harness_extensions").len(), reads + 1);
    store.read_with(cx, |s, _| assert!(s.extensions.action_error.as_ref().unwrap().starts_with("extension_failed") && s.extensions.op.is_none() && !s.extensions.unsure("outils")));
    assert_eq!(states(cx), [Refused, Refused]);
    run(&store, cx, |s, cx| s.review_extension(ExtensionReviewCall { source: None, id: Some("outils".into()) }, cx));
    mock.set_override("harness_extensions", Some(std::sync::Arc::new(|_, _| Box::pin(async { Err("connexion perdue".into()) }))));
    assert!(run(&store, cx, |s, cx| s.install_extension(None, cx)));
    assert_eq!(states(cx), [Undecided, Undecided]);
    assert_eq!(read(cx).1.iter().map(|hook| hook.before).collect::<Vec<_>>(), [Some(ExtensionHookDecision::Refuse), Some(ExtensionHookDecision::Refuse)]);
}

/// La liste ne se relit pas après une décision : la réponse dit ce qu'il en est. Sans réponse non plus,
/// rien n'est affirmé jusqu'à la prochaine lecture.
#[gpui_kit::test]
fn une_decision_sans_relecture_ne_laisse_pas_l_ancien_etat(cx: &mut TestAppContext) {
    use crate::harness::mock::Override;
    use std::sync::Arc;
    let (store, mock) = store(cx, true);
    run(&store, cx, |s, cx| s.review_extension(git(URL), cx));
    run(&store, cx, |s, cx| s.install_extension(Some(ExtensionScope::All), cx));
    let read = |cx: &mut TestAppContext| store.read_with(cx, |s, _| {
        let entry = s.extensions.entry("outils").unwrap();
        (entry.revision, entry.contents.as_ref().unwrap().hooks.clone(), s.extensions.unsure("outils"))
    });
    let cut: Override = Arc::new(|_, _| Box::pin(async { Err("connexion perdue".to_string()) }));
    mock.set_override("harness_extensions", Some(cut.clone()));
    let (revision, hooks, _) = read(cx);
    assert!(run(&store, cx, |s, cx| s.decide_extension_hook("outils", revision, &hooks[1].digest, ExtensionHookDecision::Allow, cx)));
    let (revision, hooks, unsure) = read(cx);
    assert_eq!((hooks[1].state, unsure), (ExtensionHookState::Allowed, false));
    store.read_with(cx, |s, _| assert!(s.extensions.error.is_some()));

    let lost: Override = Arc::new(|params, mock| {
        let written = mock.real_call("harness_extension_hook", params);
        Box::pin(async move {
            written.await?;
            Err("connexion perdue".to_string())
        })
    });
    mock.set_override("harness_extension_hook", Some(lost));
    let before = store.read_with(cx, |s, _| serde_json::json!(s.extensions.list));
    let finish = delayed_list(&store, &mock, cx, before);
    assert!(!run(&store, cx, |s, cx| s.decide_extension_hook("outils", revision, &hooks[1].digest, ExtensionHookDecision::Refuse, cx)));
    finish(cx);
    assert!(read(cx).2, "la réponse et la relecture se sont perdues");
    store.read_with(cx, |s, _| assert_eq!(s.extensions.list.as_ref().unwrap().len(), 1, "l'entrée en cache ne doit pas être dupliquée"));
    mock.set_override("harness_extension_hook", Some(cut.clone()));
    assert!(!run(&store, cx, |s, cx| s.decide_extension_hook("autre", 1, &hooks[0].digest, ExtensionHookDecision::Allow, cx)));
    assert!(read(cx).2, "une autre décision perdue ne tranche pas la première");
    mock.set_override("harness_extension_install", Some(cut.clone()));
    assert!(run(&store, cx, |s, cx| s.review_extension(git(URL), cx)));
    assert!(!run(&store, cx, |s, cx| s.install_extension(None, cx)));
    store.read_with(cx, |s, _| assert!(s.extensions.unsure("outils") && s.extensions.unsure("autre")));
    mock.set_override("harness_extension_install", None);
    assert!(run(&store, cx, |s, cx| s.install_extension(None, cx)));
    store.read_with(cx, |s, _| assert!(!s.extensions.unsure("outils") && s.extensions.unsure("autre")));
    mock.set_override("harness_extensions", None);
    run(&store, cx, |s, cx| s.load_extensions(true, cx));
    let (_, hooks, unsure) = read(cx);
    assert_eq!((hooks[1].state, hooks[1].before, unsure), (ExtensionHookState::Undecided, Some(ExtensionHookDecision::Refuse), false));
    store.read_with(cx, |s, _| assert!(!s.extensions.unsure("autre")));

    // Mise à jour par la source avant que la première liste n'arrive.
    let initial = store.update(cx, |s, _| serde_json::json!(s.extensions.list.take()));
    let finish = delayed_list(&store, &mock, cx, initial);
    mock.set_override("harness_extension_install", Some(cut));
    assert!(run(&store, cx, |s, cx| s.review_extension(git(URL), cx)));
    assert!(!run(&store, cx, |s, cx| s.install_extension(None, cx)));
    finish(cx);
    store.read_with(cx, |s, _| assert!(s.extensions.entry("outils").is_some() && s.extensions.unsure("outils")));
}

#[gpui_kit::test]
fn eteintes_la_liste_est_vide_sans_panne(cx: &mut TestAppContext) {
    let (store, _) = store(cx, false);
    run(&store, cx, |s, cx| s.load_extensions(false, cx));
    store.read_with(cx, |s, _| assert!(s.extensions.error.is_none() && s.extensions.list.as_ref().unwrap().is_empty()));
    assert!(!run(&store, cx, |s, cx| s.review_extension(git(URL), cx)));
    store.read_with(cx, |s, _| assert!(s.extensions.action_error.as_ref().unwrap().starts_with("extension_off")));
}

#[gpui_kit::test]
fn le_catalogue_suit_les_projets_choisis_et_ne_se_relit_pas_a_chaque_touche(cx: &mut TestAppContext) {
    let (store, mock) = store(cx, true);
    run(&store, cx, |s, cx| s.review_extension(git(URL), cx));
    run(&store, cx, |s, cx| s.install_extension(Some(ExtensionScope::Projects { projects: vec!["/projets/app".into()] }), cx));
    let key = |folder: &str| (folder.to_string(), "claude".to_string());
    for _ in 0..3 {
        store.update(cx, |s, cx| {
            s.load_catalog(&key("/projets/app"), cx);
            s.load_catalog(&key("/projets/autre"), cx);
        });
        cx.run_until_parked();
    }
    assert_eq!(mock.calls_to("harness_catalog").len(), 2);
    store.read_with(cx, |s, _| {
        let names = |folder: &str| s.catalog_skills(&key(folder)).iter().map(|k| k.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("/projets/app"), ["bilan", "outils-relire", "outils-resume"]);
        assert_eq!(names("/projets/autre"), ["bilan"]);
    });
}
