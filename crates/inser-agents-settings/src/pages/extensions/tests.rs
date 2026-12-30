//! La page des extensions, rendue sur le harness simulé : la fiche dit tout, et rien n'est installé
//! sans un geste sur elle.

use super::*;
use gpui_kit::TestAppContext;
use gpui_kit::VisualTestContext;
use gpui_kit::test::TestWindowExt as _;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_core::i18n::{Language, with_language};

const URL: &str = "https://github.com/exemple/outils";

fn open<'a>(cx: &'a mut TestAppContext, on: bool) -> (Entity<AgentsStore>, Entity<ExtensionsPage>, MockHarness, &'a mut VisualTestContext) {
    let flags = [("extensions".to_string(), on)].into_iter().collect();
    let mock = MockHarness::new(MockOptions { flags_file: Some(flags), ..MockOptions::instant() });
    let store = crate::test_support::fresh(cx);
    let client = HarnessClient::new(mock.clone());
    cx.update(|cx| set_harness_client(cx, Some(client)));
    let (page, cx) = cx.add_window_view(ExtensionsPage::new);
    cx.run_until_parked();
    (store, page, mock, cx)
}

fn read(page: &Entity<ExtensionsPage>, address: &str, cx: &mut VisualTestContext) {
    cx.update(|w, cx| {
        page.update(cx, |p, cx| {
            p.address.update(cx, |s, cx| s.set_value(address.to_string(), w, cx));
            p.read_source(w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| w.render_frame(cx));
}

fn install(page: &Entity<ExtensionsPage>, cx: &mut VisualTestContext) {
    read(page, URL, cx);
    cx.update(|w, cx| page.update(cx, |p, cx| {
        p.scope.all = true;
        p.install(w, cx);
    }));
    cx.run_until_parked();
    cx.update(|w, cx| w.render_frame(cx));
}

fn label(w: &mut Window, id: &str) -> String {
    w.find(id.to_string()).label().unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn la_fiche_dit_ce_qui_tourne_et_ce_qui_n_est_pas_charge(cx: &mut TestAppContext) {
    for (language, runs, receives, hooks, risk, bash) in [
        (Language::English, "Runs: node ./server.js --titre 'Mes notes'", "Receives the variable OUTILS_TOKEN.", "hooks are not loaded", "Unchecked code.", "Not loaded with Bash"),
        (Language::French, "Lance : node ./server.js --titre 'Mes notes'", "Reçoit la variable OUTILS_TOKEN.", "les hooks ne sont pas chargés", "Code non vérifié.", "Non chargée sous Bash"),
    ] {
        with_language(language, || {
            let (_, page, mock, cx) = open(cx, true);
            read(&page, URL, cx);
            cx.update(|w, _| {
                assert_eq!(label(w, "extensions-sheet-ext_outils_notes-fact-0"), runs);
                assert_eq!(label(w, "extensions-sheet-ext_outils_notes-fact-1"), receives);
                assert!(label(w, "extensions-sheet-ignored-0").ends_with(hooks));
                assert!(label(w, "extensions-sheet-ignored-1").starts_with("bin · bin"));
                assert!(label(w, "extensions-sheet-risk").starts_with(risk));
                assert!(label(w, "extensions-sheet-outils-relire-line-0").starts_with(bash));
            });
            assert!(mock.calls_to("harness_extension_install").is_empty());
        });
    }
}

/// La fiche a le clavier à l'ouverture : Entrée n'accorde rien, Échap la ferme.
#[gpui_kit::test]
fn la_fiche_a_le_clavier_a_l_ouverture(cx: &mut TestAppContext) {
    let (store, page, mock, cx) = open(cx, true);
    read(&page, URL, cx);
    assert!(cx.update(|w, cx| page.read(cx).sheet.is_focused(w)));
    // Même portée choisie, Entrée n'installe pas.
    cx.update(|_, cx| page.update(cx, |p, cx| {
        p.scope.all = true;
        cx.notify();
    }));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(mock.calls_to("harness_extension_install").is_empty());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    store.read_with(cx, |s, _| assert!(s.extensions.review.is_none()));
}

#[gpui_kit::test]
fn sans_projet_choisi_rien_ne_part(cx: &mut TestAppContext) {
    let (store, page, mock, cx) = open(cx, true);
    read(&page, URL, cx);
    cx.update(|w, cx| {
        assert_eq!(label(w, "extensions-sheet-hint"), "Choose at least one project.");
        page.update(cx, |p, cx| p.install(w, cx));
    });
    cx.run_until_parked();
    assert!(mock.calls_to("harness_extension_install").is_empty());
    cx.update(|w, cx| page.update(cx, |p, cx| {
        p.scope.toggle("/projets/app", true);
        p.install(w, cx);
    }));
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_extension_install")[0]["scope"], serde_json::json!({"kind": "projects", "projects": ["/projets/app"]}));
    store.read_with(cx, |s, _| assert_eq!(s.extensions.list.as_ref().unwrap().len(), 1));
}

/// La mise à jour montre d'abord le serveur ajouté, garde les projets, et l'ancienne sert jusqu'à l'accord.
#[gpui_kit::test]
fn une_mise_a_jour_montre_le_serveur_ajoute(cx: &mut TestAppContext) {
    let (store, page, mock, cx) = open(cx, true);
    install(&page, cx);
    cx.update(|w, _| assert!(label(w, "extensions-state-outils").starts_with("On · In all your projects")));
    cx.update(|w, cx| page.update(cx, |p, cx| p.review(ExtensionReviewCall { source: None, id: Some("outils".into()) }, w, cx)));
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "extensions-change-0"), "Added · MCP server · ext_outils_recherche");
        assert!(label(w, "extensions-sheet-update").contains("until you accept this one"));
        assert!(w.try_find("extensions-scope-all").is_none(), "une mise à jour garde ses projets");
        assert!(label(w, "extensions-sheet-ext_outils_recherche-fact-3").contains("outside the fingerprint"));
    });
    store.read_with(cx, |s, _| assert_eq!(s.extensions.entry("outils").unwrap().version.as_deref(), Some("1.0.0")));
    cx.update(|w, cx| page.update(cx, |p, cx| p.install(w, cx)));
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_extension_install")[1].get("scope"), None);
    store.read_with(cx, |s, _| assert_eq!(s.extensions.entry("outils").unwrap().version.as_deref(), Some("1.1.0")));
}

#[gpui_kit::test]
fn un_refus_garde_l_adresse_et_nomme_le_fichier(cx: &mut TestAppContext) {
    let (_, page, _, cx) = open(cx, true);
    read(&page, "https://exemple.org/lien", cx);
    cx.update(|w, cx| {
        assert_eq!(label(w, "extensions-refused"), "This source is refused. `docs/guide.md` is a link");
        assert_eq!(page.read(cx).address.read(cx).value().to_string(), "https://exemple.org/lien");
    });
}

#[gpui_kit::test]
fn retirer_demande_une_confirmation(cx: &mut TestAppContext) {
    let (store, page, mock, cx) = open(cx, true);
    install(&page, cx);
    cx.update(|_, cx| page.update(cx, |p, cx| {
        p.removing = Some("outils".into());
        cx.notify();
    }));
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "extensions-remove-outils-do"), "Remove this extension");
    });
    assert!(mock.calls_to("harness_extension_remove").is_empty());
    page.update(cx, |p, cx| p.remove("outils".into(), cx));
    cx.run_until_parked();
    store.read_with(cx, |s, _| assert!(s.extensions.list.as_ref().unwrap().is_empty()));
}

#[gpui_kit::test]
fn eteintes_la_page_n_offre_que_l_interrupteur(cx: &mut TestAppContext) {
    let (_, _, _, cx) = open(cx, false);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "extensions-switch-state"), "Off. Nothing written by others is loaded.");
        assert!(w.try_find("extensions-address").is_none() && w.try_find("extensions-read").is_none());
    });
}

/// Un service qui demande un compte : la connexion part du nom du serveur, sans session. Le lien ne
/// s'ouvre que sur son bouton, et une réponse arrivée après « Annuler » ferme la tentative.
#[gpui_kit::test]
fn on_se_connecte_au_service_d_une_extension(cx: &mut TestAppContext) {
    use futures::FutureExt as _;
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    const SERVER: &str = "ext_outils_notes";
    for (language, waiting, signed, none) in [
        (Language::English, "Finish in your browser. Inser waits for ten minutes.", "Signed in. New sessions use it.", "There was no sign-in to remove."),
        (Language::French, "Termine dans ton navigateur. Inser attend dix minutes.", "Connecté. Les nouvelles sessions s’en servent.", "Il n’y avait aucune connexion à retirer."),
    ] {
        with_language(language, || {
            let (store, page, mock, cx) = open(cx, true);
            install(&page, cx);
            let id = store.read_with(cx, |s, _| s.extensions.list.as_ref().unwrap()[0].id.clone());
            let button = format!("extensions-sign-{id}");
            cx.update(|w, _| assert!(w.try_find(button.clone()).is_none(), "aucun service distant : rien à connecter"));
            let methods = ["harness_mcp_login", "harness_mcp_login_status", "harness_mcp_login_cancel", "harness_mcp_logout"];
            let answer = |method: &'static str, value: Value| mock.set_override(method, Some(Arc::new(move |_, _| {
                let value = value.clone();
                async move { Ok(value) }.boxed()
            })));
            let state = |state: Value| json!({ "login": 4, "server": SERVER, "url": "https://compte.exemple.invalid/oauth?state=x", "registration": "dynamic", "state": state });
            answer(methods[0], state(json!({ "status": "waiting" })));
            answer(methods[1], state(json!({ "status": "waiting" })));
            answer(methods[2], state(json!({ "status": "failed", "error": "cancelled" })));
            answer(methods[3], json!({ "removed": false }));
            let opened = Rc::new(RefCell::new(Vec::new()));
            // Ce que le harness garde pour ce service ; `None` : il ne le dit pas.
            let kept = Arc::new(Mutex::new(None));
            let list = store.read_with(cx, |s, _| s.extensions.list.clone().unwrap());
            let said = kept.clone();
            mock.set_override("harness_extensions", Some(Arc::new(move |_, _| {
                let mut list = list.clone();
                let contents = list[0].contents.as_mut().unwrap();
                let server = contents.components.iter_mut().find(|c| c.name == SERVER).unwrap().server.as_mut().unwrap();
                (server.url, server.host) = (Some("https://docs.exemple.invalid/mcp".into()), Some("docs.exemple.invalid".into()));
                server.signed_in = *said.lock().unwrap();
                async move { Ok(json!({ "extensions": list })) }.boxed()
            })));
            store.update(cx, |s, cx| {
                s.harness_methods.get_or_insert_default().extend(methods.into_iter().chain(["harness_extensions"]).map(str::to_owned));
                s.load_extensions(true, cx).detach();
            });
            cx.run_until_parked();
            // Les gestes offerts, et l'état dit à côté du service.
            let offered = |cx: &mut VisualTestContext| cx.update(|w, cx| {
                w.render_frame(cx);
                let state = format!("extensions-service-state-{SERVER}");
                let state = w.try_find(state.clone()).is_some().then(|| label(w, &state));
                let there = |id: &str| w.try_find(format!("extensions-{id}-{SERVER}")).is_some();
                (there("sign-in"), there("sign-out"), state)
            });
            let seen = opened.clone();
            page.update(cx, |p, _| p.opener = Rc::new(move |link, _| { seen.borrow_mut().push(link.host().to_string()); true }));
            let click = |id: String, cx: &mut VisualTestContext| {
                cx.update(|w, cx| { w.render_frame(cx); w.click(id, cx) });
                cx.run_until_parked();
                cx.update(|w, cx| w.render_frame(cx));
            };
            click(button, cx);
            assert_eq!(offered(cx), (true, true, None), "un harness qui ne le dit pas");
            *kept.lock().unwrap() = Some(false);
            store.update(cx, |s, cx| s.load_extensions(true, cx)).detach();
            cx.run_until_parked();
            assert_eq!(offered(cx), (true, false, Some(tr("Not signed in", "Non connecté").into())));
            click(format!("extensions-sign-in-{SERVER}"), cx);
            assert_eq!(mock.calls_to(methods[0]), [json!({ "name": SERVER })], "ni session ni source");
            cx.update(|w, _| assert_eq!(label(w, "extensions-sign-state"), waiting));
            assert!(opened.borrow().is_empty(), "rien ne s'ouvre seul");
            click("extensions-sign-open".into(), cx);
            assert_eq!(*opened.borrow(), ["compte.exemple.invalid"]);

            answer(methods[1], state(json!({ "status": "done" })));
            *kept.lock().unwrap() = Some(true);
            cx.executor().advance_clock(std::time::Duration::from_secs(3));
            cx.run_until_parked();
            cx.update(|w, cx| w.render_frame(cx));
            cx.update(|w, _| {
                assert_eq!(label(w, "extensions-sign-state"), signed);
                assert!(w.try_find("extensions-sign-open").is_none(), "le lien est oublié");
            });
            assert_eq!(offered(cx), (false, true, None), "la tentative le dit déjà");
            click("extensions-sign-close".into(), cx);
            assert_eq!(offered(cx), (false, true, Some(tr("Signed in", "Connecté").into())));
            *kept.lock().unwrap() = Some(false);
            click(format!("extensions-sign-out-{SERVER}"), cx);
            cx.update(|w, _| assert_eq!(label(w, "extensions-sign-state"), none));
            assert_eq!(offered(cx), (true, false, None));

            // Annulée en attendant le navigateur : l'hôte l'apprend, une fois.
            click(format!("extensions-sign-in-{SERVER}"), cx);
            click("extensions-sign-cancel".into(), cx);
            cx.executor().advance_clock(std::time::Duration::from_secs(5));
            cx.run_until_parked();
            assert_eq!(mock.calls_to(methods[2]), [json!({ "login": 4 })]);
            assert!(store.read_with(cx, |s, _| s.extensions.sign_in.as_ref().unwrap().link().is_none()));

            // Un autre serveur a répondu : jamais son lien, et sa tentative est fermée.
            answer(methods[0], json!({ "login": 5, "server": "autre", "url": "https://autre.invalid/", "state": { "status": "waiting" } }));
            click(format!("extensions-sign-in-{SERVER}"), cx);
            assert_eq!(mock.calls_to(methods[2]).last(), Some(&json!({ "login": 5 })));
            cx.update(|w, _| assert!(w.try_find("extensions-sign-open").is_none()));
        });
    }
}
