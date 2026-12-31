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
    // Le détail d'une extension est long, et un bouton hors de la fenêtre ne se clique pas.
    cx.simulate_resize(gpui_kit::size(px(1000.0), px(2400.0)));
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

/// Les deux commandes du double, en 1.0.0 : le garde, et le rappel avant chaque message.
const GUARD: &str = "9e77100";
const REMINDER: &str = "51c0100";
const INSTALLED: &str = "extensions-of-outils";

fn hook_id(key: &str, start: &str, part: &str) -> String {
    let id = format!("{key}-hook-{start:0<64}");
    if part.is_empty() { id } else { format!("{id}-{part}") }
}

fn click(id: String, cx: &mut VisualTestContext) {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.click(id, cx)
    });
    // Deux fois : une confirmation prend le clavier après son premier dessin.
    for _ in 0..2 {
        cx.run_until_parked();
        cx.update(|w, cx| w.render_frame(cx));
    }
}

fn label(w: &mut Window, id: &str) -> String {
    w.find(id.to_string()).label().unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn la_fiche_dit_ce_qui_tourne_et_ce_qui_n_est_pas_charge(cx: &mut TestAppContext) {
    for (language, runs, receives, hooks, risk, bash) in [
        (Language::English, "Runs: node ./server.js --titre 'Mes notes'", "Receives the variable OUTILS_TOKEN.", "To decide", "Unchecked code.", "Not loaded with Bash"),
        (Language::French, "Lance : node ./server.js --titre 'Mes notes'", "Reçoit la variable OUTILS_TOKEN.", "À décider", "Code non vérifié.", "Non chargée sous Bash"),
    ] {
        with_language(language, || {
            let (_, page, mock, cx) = open(cx, true);
            read(&page, URL, cx);
            cx.update(|w, _| {
                assert_eq!(label(w, "extensions-sheet-ext_outils_notes-fact-0"), runs);
                assert_eq!(label(w, "extensions-sheet-ext_outils_notes-fact-1"), receives);
                assert!(label(w, &hook_id("extensions-sheet", GUARD, "state")).starts_with(hooks));
                assert_eq!(label(w, &hook_id("extensions-sheet", GUARD, "")), "node ./hooks/garde.js --refuser 'git push'", "la commande entière");
                // Avant l'installation, tout se lit et rien ne se décide.
                for key in ["allow", "refuse"] {
                    assert!(w.try_find(hook_id("extensions-sheet", GUARD, key)).is_none(), "{key}");
                }
                assert!(label(w, "extensions-sheet-ignored-0").starts_with("bin · bin"), "les hooks montrés ne se redisent pas");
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

/// Installer ne lance aucune commande et ouvre le détail. Chacune se décide seule : l'accord après une
/// confirmation qui a le clavier sur « Annuler », le refus tout de suite.
#[gpui_kit::test]
fn chaque_commande_se_decide_seule(cx: &mut TestAppContext) {
    for (language, waiting, confirm, allowed, refused, allow, refuse) in [
        (Language::English, "2 hooks wait for your decision. They do not run.", "Allow this command",
            "Allowed: it runs by itself.", "Refused: it never runs.", "Allow…", "Refuse"),
        (Language::French, "2 hooks attendent ta décision. Ils ne partent pas.", "Autoriser cette commande",
            "Autorisé : il part seul.", "Refusé : il ne part jamais.", "Autoriser…", "Refuser"),
    ] {
        with_language(language, || {
            let (store, page, mock, cx) = open(cx, true);
            install(&page, cx);
            let id = |start: &str, part: &str| hook_id(INSTALLED, start, part);
            let sent = |mock: &MockHarness| mock.calls_to("harness_extension_hook").iter().map(|c| (c["digest"].as_str().unwrap()[..7].to_string(), c["decision"].as_str().unwrap().to_string())).collect::<Vec<_>>();
            let when = if language == Language::French { "Avant un outil, qu’il peut refuser · Bash" } else { "Before a tool, which it may refuse · Bash" };
            cx.update(|w, _| {
                assert_eq!(label(w, "extensions-waiting-outils"), waiting);
                assert_eq!(label(w, &id(GUARD, "allow")), format!("{allow} · {when} · node ./hooks/garde.js --refuser 'git push'"), "le nom dit laquelle, et quand");
                assert_eq!(label(w, &id(GUARD, "refuse")), format!("{refuse} · {when} · node ./hooks/garde.js --refuser 'git push'"));
                assert!(w.try_find(id(GUARD, "bash")).is_none(), "les deux harness la lancent");
            });
            assert!(sent(&mock).is_empty(), "installer n'accorde rien");

            // La confirmation montre la commande. Entrée n'accorde rien, Échap la ferme.
            click(id(GUARD, "allow"), cx);
            cx.update(|w, _| {
                assert_eq!(label(w, &id(GUARD, "allow-do")), confirm);
                assert_eq!(label(w, &id(GUARD, "asked")), "node ./hooks/garde.js --refuser 'git push'");
                assert_eq!(label(w, &id(GUARD, "asked-when")), when);
            });
            for key in ["enter", "escape"] {
                cx.simulate_keystrokes(key);
                cx.run_until_parked();
                assert!(sent(&mock).is_empty(), "{key} n'accorde rien");
            }
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.try_find(id(GUARD, "allow-do")).is_none());
            });

            click(id(GUARD, "allow"), cx);
            click(id(GUARD, "allow-do"), cx);
            assert_eq!(sent(&mock), [("9e77100".into(), "allow".into())]);
            cx.update(|w, cx| {
                assert_eq!(label(w, &id(GUARD, "state")), allowed);
                assert!(label(w, &id(REMINDER, "state")).ends_with(hook_ends(language)), "l'autre attend toujours");
                assert!(w.try_find(id(GUARD, "allow")).is_none() && w.try_find(id(GUARD, "refuse")).is_some());
                assert!(page.read(cx).hooks_focus.is_focused(w), "le clavier reste dans le bloc");
            });
            // Le même accord vu sous Bash : actif s'il annonce qu'il les lance, sinon l'état ne le dit pas.
            for serves in [None, Some(1)] {
                store.update(cx, |s, cx| {
                    s.bash = true;
                    s.session_protocols.extension_hooks_protocol = serves;
                    cx.notify();
                });
                cx.update(|w, cx| {
                    w.render_frame(cx);
                    assert_eq!(label(w, &id(GUARD, "state")).contains("Bash"), serves.is_none());
                    assert_eq!(label(w, &id(GUARD, "state")) == allowed, serves.is_some());
                    assert_eq!(w.try_find(id(GUARD, "bash")).is_some(), serves.is_none());
                });
            }
            store.update(cx, |s, cx| {
                s.bash = false;
                cx.notify();
            });
            click(id(REMINDER, "refuse"), cx);
            cx.update(|w, _| {
                assert_eq!(label(w, &id(REMINDER, "state")), refused);
                assert!(w.try_find("extensions-waiting-outils").is_none(), "tout est décidé");
            });
            assert_eq!(sent(&mock).len(), 2);
        });
    }
}

fn hook_ends(language: Language) -> &'static str {
    if language == Language::French { "sans ton accord." } else { "without your agreement." }
}

/// Fait lire à la page une liste changée par `change`, comme une autre fenêtre ou une règle la changerait.
fn reread(store: &gpui_kit::Entity<AgentsStore>, mock: &MockHarness, change: impl FnOnce(&mut inser_agents::harness::ExtensionEntry), cx: &mut VisualTestContext) {
    let mut list = store.read_with(cx, |s, _| s.extensions.list.clone().unwrap());
    change(&mut list[0]);
    mock.set_override("harness_extensions", Some(std::sync::Arc::new(move |_, _| {
        let list = serde_json::json!({ "extensions": list });
        Box::pin(async move { Ok(list) })
    })));
    store.update(cx, |s, cx| s.load_extensions(true, cx)).detach();
    cx.run_until_parked();
    cx.update(|w, cx| w.render_frame(cx));
}

/// Sous le bas de la fenêtre, une confirmation ouverte ne se verrait pas : elle est amenée en vue, une
/// fois, puis la molette reste libre.
#[gpui_kit::test]
fn une_confirmation_ouverte_est_amenee_en_vue_une_fois(cx: &mut TestAppContext) {
    let (_, page, _, cx) = open(cx, true);
    install(&page, cx);
    for (button, confirm) in [(hook_id(INSTALLED, REMINDER, "allow"), hook_id(INSTALLED, REMINDER, "allow-do")), ("extensions-remove-outils".to_string(), "extensions-remove-outils-do".to_string())] {
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(crate::reveal::asked(cx).is_none(), "{button} : rien n'est ouvert");
            w.click(button.clone(), cx);
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            let shown = w.find(confirm.clone()).bounds();
            let asked = crate::reveal::asked(cx).unwrap_or_else(|| panic!("{confirm} : pas amenée en vue"));
            assert!(asked.top() < shown.top() && shown.bottom() < asked.bottom(), "{asked:?} {shown:?}");
            w.render_frame(cx);
            assert!(crate::reveal::asked(cx).is_none(), "{confirm} : redemandé à chaque rendu");
        });
    }
    cx.update(|w, _| assert!(w.try_find(hook_id(INSTALLED, REMINDER, "allow-do")).is_none(), "une seule question à la fois"));
}

/// La confirmation ne vaut que pour ce qu'elle a montré : une autre révision (une autre portée), une
/// règle, un accord déjà donné ou un état inconnu la ferment, et rien ne part.
#[gpui_kit::test]
fn la_confirmation_ne_vaut_que_pour_ce_qu_elle_a_montre(cx: &mut TestAppContext) {
    use inser_agents::harness::ExtensionHookState;
    for case in ["portée", "règle", "accordé", "inconnu"] {
        let (store, page, mock, cx) = open(cx, true);
        install(&page, cx);
        let shown = store.read_with(cx, |s, _| s.extensions.list.clone().unwrap().remove(0));
        click(hook_id(INSTALLED, GUARD, "allow"), cx);
        let asked = page.read_with(cx, |p, _| p.allowing.clone().unwrap());
        assert_eq!(asked.1, shown.revision, "{case}");
        reread(&store, &mock, |entry| {
            let hook = &mut entry.contents.as_mut().unwrap().hooks[1];
            match case {
                "portée" => (entry.revision, entry.scope) = (entry.revision + 1, ExtensionScope::Projects { projects: vec!["/projets/app".into()] }),
                "règle" => hook.blocked = Some("policy:hostCommands: Exemple".into()),
                "accordé" => hook.state = ExtensionHookState::Allowed,
                _ => hook.state = ExtensionHookState::Other,
            }
        }, cx);
        cx.update(|w, _| {
            assert!(w.try_find(hook_id(INSTALLED, GUARD, "allow-do")).is_none(), "{case} : encore ouverte");
            assert_eq!(w.try_find(hook_id(INSTALLED, GUARD, "allow")).is_some(), case == "portée", "{case}");
            assert_eq!(w.try_find(hook_id(INSTALLED, GUARD, "refuse")).is_some(), case != "inconnu", "{case}");
        });
        // Un clic parti juste avant la relecture.
        cx.update(|w, cx| page.update(cx, |p, cx| p.decide(asked, ExtensionHookDecision::Allow, w, cx)));
        cx.run_until_parked();
        assert!(mock.calls_to("harness_extension_hook").is_empty(), "{case} : envoyé");
        // Ce qui la fermait s'en va : elle ne se rouvre pas seule.
        reread(&store, &mock, |entry| *entry = shown, cx);
        cx.update(|w, _| assert!(w.try_find(hook_id(INSTALLED, GUARD, "allow-do")).is_none(), "{case} : rouverte"));
    }
}

/// Éteinte, l'extension garde l'accord sans le dire actif. La même commande à deux moments a deux noms.
/// Une réponse perdue n'affirme rien et n'offre rien.
#[gpui_kit::test]
fn l_etat_affiche_est_celui_qui_agit(cx: &mut TestAppContext) {
    use inser_agents::harness::ExtensionState;
    let (store, page, mock, cx) = open(cx, true);
    install(&page, cx);
    click(hook_id(INSTALLED, GUARD, "allow"), cx);
    click(hook_id(INSTALLED, GUARD, "allow-do"), cx);
    let state = |cx: &mut VisualTestContext| cx.update(|w, cx| {
        w.render_frame(cx);
        label(w, &hook_id(INSTALLED, GUARD, "state"))
    });
    assert_eq!(state(cx), "Allowed: it runs by itself.");
    reread(&store, &mock, |entry| entry.state = ExtensionState::Off, cx);
    assert_eq!(state(cx), "Allowed, but the extension is not loaded: it does not run.");
    reread(&store, &mock, |entry| {
        entry.state = ExtensionState::Active;
        let hooks = &mut entry.contents.as_mut().unwrap().hooks;
        hooks[0].command = hooks[1].command.clone();
    }, cx);
    cx.update(|w, _| {
        let (one, other) = (label(w, &hook_id(INSTALLED, REMINDER, "refuse")), label(w, &hook_id(INSTALLED, GUARD, "refuse")));
        assert!(one != other && one.contains("Before each of your messages"), "{one} / {other}");
    });
    let lost: inser_agents::harness::mock::Override = std::sync::Arc::new(|_, _| Box::pin(async { Err("connexion perdue".to_string()) }));
    for method in ["harness_extension_hook", "harness_extensions"] {
        mock.set_override(method, Some(lost.clone()));
    }
    click(hook_id(INSTALLED, GUARD, "refuse"), cx);
    assert_eq!(state(cx), "Unknown for now: read the list again.");
    cx.update(|w, _| {
        for (start, part) in [(GUARD, "refuse"), (REMINDER, "allow"), (REMINDER, "refuse")] {
            assert!(w.try_find(hook_id(INSTALLED, start, part)).is_none(), "{start} {part}");
        }
    });
}

/// Une commande qui a changé depuis la lecture : rien n'est accordé, et le refus se lit sous elle. Une
/// nouvelle version redemande, en disant ce qui avait été décidé.
#[gpui_kit::test]
fn une_commande_changee_redemande(cx: &mut TestAppContext) {
    let (store, page, mock, cx) = open(cx, true);
    install(&page, cx);
    mock.set_override("harness_extension_hook", Some(std::sync::Arc::new(|_, _| Box::pin(async { Err("extension_changed: a file of the extension changed".to_string()) }))));
    click(hook_id(INSTALLED, GUARD, "allow"), cx);
    click(hook_id(INSTALLED, GUARD, "allow-do"), cx);
    cx.update(|w, _| {
        assert_eq!(label(w, &hook_id(INSTALLED, GUARD, "refused")), "This command changed since you read it. Nothing was done.");
        assert!(w.try_find("extensions-refused-outils").is_none(), "dit une fois");
        assert!(label(w, &hook_id(INSTALLED, GUARD, "state")).starts_with("To decide"));
    });
    mock.set_override("harness_extension_hook", None);
    click(hook_id(INSTALLED, GUARD, "allow-do"), cx);
    cx.update(|w, _| assert!(w.try_find(hook_id(INSTALLED, GUARD, "refused")).is_none()));

    cx.update(|w, cx| page.update(cx, |p, cx| p.review(ExtensionReviewCall { source: None, id: Some("outils".into()) }, w, cx)));
    cx.run_until_parked();
    cx.update(|w, cx| page.update(cx, |p, cx| p.install(w, cx)));
    cx.run_until_parked();
    store.read_with(cx, |s, _| assert_eq!(s.extensions.entry("outils").unwrap().version.as_deref(), Some("1.1.0")));
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "extensions-waiting-outils"), "2 hooks wait for your decision. They do not run.");
        let state = label(w, &hook_id(INSTALLED, "9e77110", "state"));
        assert_eq!(state, "To decide: you allowed it in another version, whose files were different.");
    });
}

/// Une règle de l'organisation : aucun accord n'est offert. Un Orcharness d'avant les hooks garde
/// l'affichage d'avant, sans bloc ni bouton.
#[gpui_kit::test]
fn une_regle_ou_un_orcharness_ancien_n_offre_aucun_accord(cx: &mut TestAppContext) {
    use futures::FutureExt as _;
    use serde_json::json;
    for old in [false, true] {
        let (store, page, mock, cx) = open(cx, true);
        install(&page, cx);
        let mut list = store.read_with(cx, |s, _| s.extensions.list.clone().unwrap());
        let contents = list[0].contents.as_mut().unwrap();
        if old {
            contents.hooks.clear();
        } else {
            contents.hooks[1].blocked = Some("policy:hostCommands: Exemple does not allow the hooks of an extension.".into());
        }
        mock.set_override("harness_extensions", Some(std::sync::Arc::new(move |_, _| {
            let list = list.clone();
            async move { Ok(json!({ "extensions": list })) }.boxed()
        })));
        store.update(cx, |s, cx| s.load_extensions(true, cx)).detach();
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(hook_id(INSTALLED, GUARD, "allow")).is_none());
            if old {
                assert!(w.try_find(format!("{INSTALLED}-hooks")).is_none() && w.try_find("extensions-waiting-outils").is_none());
                assert!(label(w, &format!("{INSTALLED}-ignored-0")).ends_with("hooks are not loaded"));
            } else {
                assert_eq!(label(w, &hook_id(INSTALLED, GUARD, "state")), "Your organization allows no hook of an extension.");
                assert_eq!(label(w, "extensions-waiting-outils"), "1 hook waits for your decision. It does not run.");
            }
        });
    }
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
