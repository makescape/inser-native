//! Les gestes sur les extensions : l'accord porte l'empreinte lue, une fiche fermée ne revient pas,
//! et une révision périmée relit la liste.

use gpui_kit::{AppContext as _, Entity, TestAppContext};

use super::*;
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::{ExtensionState, set_harness_client};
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

#[gpui_kit::test]
fn l_accord_porte_sur_l_empreinte_de_la_fiche_affichee(cx: &mut TestAppContext) {
    let (store, mock) = store(cx, true);
    assert!(run(&store, cx, |s, cx| s.review_extension(git(URL), cx)));
    let (id, digest) = store.read_with(cx, |s, _| {
        let review = s.extensions.review.as_ref().unwrap();
        (review.review_id.clone(), review.digest.clone())
    });
    assert!(mock.calls_to("harness_extension_install").is_empty(), "lire n'installe rien");
    let scope = ExtensionScope::Projects { projects: vec!["/projets/app".into()] };
    assert!(run(&store, cx, |s, cx| s.install_extension(Some(scope), cx)));
    let sent = &mock.calls_to("harness_extension_install")[0];
    assert_eq!((sent["reviewId"].as_str(), sent["digest"].as_str()), (Some(id.as_str()), Some(digest.as_str())));
    store.read_with(cx, |s, _| {
        assert!(s.extensions.review.is_none() && s.extensions.op.is_none());
        assert_eq!(s.extensions.entry("outils").unwrap().state, ExtensionState::Active);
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
    assert!(run(&store, cx, |s, cx| s.remove_extension("outils", cx)));
    store.read_with(cx, |s, _| assert!(s.extensions.list.as_ref().unwrap().is_empty()));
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
