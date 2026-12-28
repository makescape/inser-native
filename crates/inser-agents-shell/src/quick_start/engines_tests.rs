//! Premier parcours moteur de « Nouvelle session », à 720 × 480 avec un texte de 17 px, en
//! français : liste vide, lecture refusée puis réessayée, compte absent, programme absent, et les
//! cas normaux. Le harness simulé est préparé avant l'ouverture de la fenêtre.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::attachments::draft_file;
use inser_agents::compose::drafts::Draft;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::defaults::TASK_DEFAULTS_KEY;
use inser_agents::harness::{
    HarnessClient, ProgramSource,
    mock::{MockHarness, MockOptions},
    set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::toasts::ToastsStore;
use inser_core::i18n::{Language, with_language};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Ouvre le mode Agents sur une nouvelle session. `engine` : le moteur retenu dans les réglages
/// (un choix explicite), `None` : un profil vierge.
fn open(cx: &mut TestAppContext, engine: Option<&str>, prepare: impl FnOnce(&MockHarness)) -> (AnyWindowHandle, MockHarness) {
    open_with(cx, engine.map(|engine| json!({ "engine": engine })), prepare)
}

/// [`open`] avec les réglages des nouvelles sessions `defaults` tels que gardés.
fn open_with(
    cx: &mut TestAppContext,
    defaults: Option<serde_json::Value>,
    prepare: impl FnOnce(&MockHarness),
) -> (AnyWindowHandle, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    prepare(&mock);
    let storage = Storage::memory();
    if let Some(defaults) = defaults {
        storage.set_json(TASK_DEFAULTS_KEY, &defaults).unwrap();
    }
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        inser_ui::appearance::set(cx, |a| a.font_size = 17);
        set_storage(cx, storage);
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    settle(cx, &mock);
    store.update(cx, |s, cx| {
        s.nav_open = false;
        s.context_open = false;
        s.new_session(None, cx);
    });
    settle(cx, &mock);
    (window, mock)
}

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..4 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

fn label(w: &mut Window, id: &'static str) -> String {
    w.find(id).label().unwrap_or_default().to_string()
}

/// L'élément tient dans la fenêtre de 720 × 480 (pas de perte de place).
fn visible(w: &mut Window, id: &'static str) {
    let b = w.find(id).bounds();
    let view = w.viewport_size();
    assert!(b.origin.x >= px(0.) && b.origin.y >= px(0.), "{id} hors de la fenêtre : {b:?}");
    assert!(
        b.origin.x + b.size.width <= view.width && b.origin.y + b.size.height <= view.height,
        "{id} coupé : {b:?} dans {view:?}"
    );
}

fn toasts(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| ToastsStore::global(cx).read(cx).stack.items.iter().map(|t| t.text.clone()).collect())
}

/// Envoie la consigne du champ et rend le moteur demandé au harness.
fn send(cx: &mut TestAppContext, window: AnyWindowHandle, mock: &MockHarness, text: &str) -> String {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input(text, cx);
        assert!(mock.calls_to("harness_start").is_empty(), "rien ne part avant Entrée");
        w.press("enter", cx);
    })
    .unwrap();
    settle(cx, mock);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["consigne"], text);
    starts[0]["engine"].as_str().unwrap_or_default().to_string()
}

fn saisie(cx: &mut TestAppContext, window: AnyWindowHandle, mock: &MockHarness, text: &str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input(text, cx);
    })
    .unwrap();
    settle(cx, mock);
}

fn entrer_sans_depart(cx: &mut TestAppContext, window: AnyWindowHandle, mock: &MockHarness, text: &str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-engine-guide").is_some());
        w.press("enter", cx);
    })
    .unwrap();
    settle(cx, mock);
    assert!(mock.calls_to("harness_start").is_empty());
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, text));
}

/// Le bogue d'origine : un registre vide laissait le lien prêt et le champ sur « Connexion au harness… ».
#[gpui_kit::test]
fn liste_vide_dit_qu_aucun_moteur_n_est_propose(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let (window, mock) = open(cx, None, |mock| {
            mock.set_override("harness_engines", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let store = AgentsStore::global(cx);
            assert_eq!(store.read(cx).link, HarnessLink::Ready);
            assert_eq!(store.read(cx).engines_read, EnginesRead::Loaded);
            let line = label(w, "quick-start-engines");
            assert!(line.starts_with("Le harness ne propose aucun moteur"), "{line}");
            assert!(line.contains("Réglages › Application") && !line.contains("Réglages › Agents"), "{line}");
            assert!(w.try_find("engine-chip").is_none(), "aucun sélecteur sans moteur");
            for id in ["quick-start-engines", "quick-start-engines-retry", "quick-start-engines-settings", "quick-start-attach"] {
                visible(w, id);
            }
            w.click("quick-start-engines-settings", cx);
        })
        .unwrap();
        settle(cx, &mock);
        cx.update(|cx| {
            let s = AgentsStore::global(cx);
            let s = s.read(cx);
            assert_eq!(s.view, View::Settings);
            // Réglages › Agents n'y montrerait qu'une liste vide : la page du paquet du harness.
            assert_eq!(s.settings_page, SettingsPage::Named(NamedPage::Harness));
            assert!(s.connected, "ouvrir les réglages ne déconnecte rien");
        });
        assert!(mock.calls_to("harness_start").is_empty());
    });
}

/// Un harness Kernel prêt qui ne déclare que des moteurs à l'essai : la ligne le dit, propose de
/// réessayer et mène à Réglages › Application, jamais à la liste vide de Réglages › Agents.
#[gpui_kit::test]
fn moteurs_a_l_essai_seulement_menent_au_paquet_du_harness(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let (window, mock) = open(cx, None, |mock| {
            mock.set_override(
                "harness_engines",
                Some(Arc::new(|params, mock| {
                    let read = mock.real_call("harness_engines", params);
                    Box::pin(async move {
                        let mut list = read.await?;
                        for engine in list.as_array_mut().into_iter().flatten() {
                            engine["trial"] = json!(true);
                        }
                        Ok(list)
                    })
                })),
            );
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let store = AgentsStore::global(cx);
            assert!(!store.read(cx).engines.is_empty() && store.read(cx).engines.iter().all(|e| e.trial));
            let line = label(w, "quick-start-engines");
            assert!(line.starts_with("Le harness ne propose que des moteurs à l'essai"), "{line}");
            assert!(!line.contains("Réglages › Agents"), "{line}");
            assert!(w.try_find("engine-chip").is_none());
            visible(w, "quick-start-engines-retry");
            visible(w, "quick-start-engines-settings");
            w.click("quick-start-engines-settings", cx);
        })
        .unwrap();
        settle(cx, &mock);
        cx.update(|cx| assert_eq!(AgentsStore::global(cx).read(cx).settings_page, SettingsPage::Named(NamedPage::Harness)));
        assert!(mock.calls_to("harness_start").is_empty());
    });
}

/// Les lectures de programme demandées pour `engine`.
fn program_reads(mock: &MockHarness, engine: &str) -> usize {
    mock.calls_to("harness_engine_maintenance").iter().filter(|p| p["engine"] == engine).count()
}

/// Avec un moteur retenu dans les réglages, seuls ses réglages sont lus. En choisir un autre lit
/// les siens tout de suite (sans attendre un rendu ni un changement du store), une seule fois :
/// l'écran peut dire que son programme manque.
#[gpui_kit::test]
fn changer_de_moteur_lit_ses_reglages(cx: &mut TestAppContext) {
    let (_, mock) = open(cx, Some("codex"), |mock| {
        mock.patch_program("claude", |p| {
            p.source = ProgramSource::Missing;
            p.machine = None;
            p.path = None;
            p.version = None;
        });
    });
    assert!(program_reads(&mock, "codex") >= 1);
    assert_eq!(program_reads(&mock, "claude"), 0, "choix explicite : seul Codex est lu");
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
        ..Default::default()
    };
    let (second, quick) = cx.update(|cx| {
        let (window, quick) =
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| QuickStart::new(DraftSlot::Second, w, cx))).unwrap();
        (window, quick)
    });
    // Le catalogue de Claude est déjà là : son rendu ne demandera rien au store.
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| s.load_models("claude", false, None, cx)).detach());
    settle(cx, &mock);
    assert!(
        cx.update(|cx| AgentsStore::global(cx).read(cx).models.contains_key(&inser_agents::store::catalog_key("claude", None)))
    );
    assert_eq!(program_reads(&mock, "claude"), 0, "un second écran sur le même choix ne lit rien de plus");
    quick.update(cx, |q, cx| q.pick_engine("claude", cx));
    // Ni rendu ni événement du store : la lecture part du choix lui-même.
    for _ in 0..3 {
        cx.run_until_parked();
        mock.settle();
    }
    assert_eq!(program_reads(&mock, "claude"), 1, "le moteur choisi est lu tout de suite");
    cx.update_window(second, |_, w, cx| {
        w.render_frame(cx);
        let line = label(w, "quick-start-engine-guide");
        assert!(line.starts_with("Claude Code isn't installed or can't run here."), "{line}");
    })
    .unwrap();
    // Revenir puis rechoisir ne relit rien sur le même abonnement.
    quick.update(cx, |q, cx| q.pick_engine("codex", cx));
    quick.update(cx, |q, cx| q.pick_engine("claude", cx));
    settle(cx, &mock);
    assert_eq!(program_reads(&mock, "claude"), 1);
    assert!(mock.calls_to("harness_start").is_empty());
}

/// `harness_account` simulé : une fois `out` levé, le fournisseur `provider` répond déconnecté
/// (une déconnexion faite dans le CLI, hors d'inser).
fn sign_out_later(mock: &MockHarness, provider: &'static str) -> Arc<std::sync::atomic::AtomicBool> {
    let out = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = out.clone();
    mock.set_override(
        "harness_account",
        Some(Arc::new(move |params, mock| {
            let signed_out = flag.load(Ordering::SeqCst) && params["provider"] == provider;
            let read = mock.real_call("harness_account", params);
            Box::pin(async move {
                let mut view = read.await?;
                if signed_out {
                    view["connected"] = json!(false);
                }
                Ok(view)
            })
        })),
    );
    out
}

/// Relit les compteurs (comme leur rafraîchissement) : seule la lecture d'usage change.
fn refresh_meters(cx: &mut TestAppContext, mock: &MockHarness) {
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| s.load_meters(true, cx)).detach());
    settle(cx, mock);
}

/// Les réglages lus de Codex disent toujours son compte par défaut connecté.
fn setup_still_connected(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let s = AgentsStore::global(cx);
        let codex = s.read(cx).setup.get("codex").cloned().unwrap_or_default();
        assert!(codex.views.get("default").is_some_and(|v| v.connected), "les réglages de Codex ne sont pas relus");
    });
}

/// Profil vierge : Codex se déconnecte dans le CLI, seul le compteur le relit. Nouvelle session
/// le voit et part sur Claude Code, connecté, au lieu d'un moteur déconnecté.
#[gpui_kit::test]
fn profil_vierge_suit_la_deconnexion_vue_par_le_compteur(cx: &mut TestAppContext) {
    let mut out = None;
    let (window, mock) = open(cx, None, |mock| out = Some(sign_out_later(mock, "chatgpt")));
    let out = out.expect("remplacement posé");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-engine-guide").is_none(), "Codex est connecté");
    })
    .unwrap();
    out.store(true, Ordering::SeqCst);
    let reads = program_reads(&mock, "codex");
    refresh_meters(cx, &mock);
    setup_still_connected(cx);
    assert_eq!(program_reads(&mock, "codex"), reads, "aucune relecture des réglages : seule la lecture du compteur sert");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-engine-guide").is_none(), "Claude Code est utilisable : aucun avis");
    })
    .unwrap();
    assert_eq!(send(cx, window, &mock, "Bonjour"), "claude");
}

/// Choix explicite : la même déconnexion ne change jamais de moteur ; l'écran dit de se connecter.
#[gpui_kit::test]
fn choix_explicite_dit_la_deconnexion_vue_par_le_compteur(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let mut out = None;
        let (window, mock) = open(cx, Some("codex"), |mock| out = Some(sign_out_later(mock, "chatgpt")));
        let out = out.expect("remplacement posé");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("quick-start-engine-guide").is_none());
        })
        .unwrap();
        out.store(true, Ordering::SeqCst);
        refresh_meters(cx, &mock);
        setup_still_connected(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let line = label(w, "quick-start-engine-guide");
            assert_eq!(line, "Pour utiliser Codex, choisis un compte connecté ou connecte-toi dans Réglages › Agents › Codex.");
        })
        .unwrap();
        saisie(cx, window, &mock, "Bonjour");
        entrer_sans_depart(cx, window, &mock, "Bonjour");
    });
}

/// Le profil n'a pas de préférence. Après la première frappe, l'utilisateur
/// doit choisir lui-même d'envoyer le brouillon à un autre fournisseur.
#[gpui_kit::test]
fn la_deconnexion_ne_change_pas_le_destinataire_du_brouillon(cx: &mut TestAppContext) {
    let mut out = None;
    let (window, mock) = open(cx, None, |mock| out = Some(sign_out_later(mock, "chatgpt")));
    let out = out.unwrap();
    saisie(cx, window, &mock, "Texte pour Codex");
    out.store(true, Ordering::SeqCst);
    refresh_meters(cx, &mock);
    entrer_sans_depart(cx, window, &mock, "Texte pour Codex");
    out.store(false, Ordering::SeqCst);
    refresh_meters(cx, &mock);
    assert!(mock.calls_to("harness_start").is_empty());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-engine-guide").is_none());
        w.press("enter", cx);
    })
    .unwrap();
    settle(cx, &mock);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["engine"], "codex");
    assert_eq!(starts[0]["consigne"], "Texte pour Codex");
}

/// Codex a aussi le login de son CLI (`cli`), connecté. Une fois `out` levé, son compte par défaut
/// répond déconnecté (déconnexion faite dans le CLI) ; le login du CLI reste connecté.
fn codex_cli_with_default_out(mock: &MockHarness) -> Arc<std::sync::atomic::AtomicBool> {
    mock.set_override(
        "harness_engine_accounts",
        Some(Arc::new(|params, mock| {
            let codex = params["engine"] == "codex";
            let read = mock.real_call("harness_engine_accounts", params);
            Box::pin(async move {
                let mut list = read.await?;
                if codex && let Some(accounts) = list.as_array_mut() {
                    let mut cli = accounts.iter().find(|a| a["id"] == "default").cloned().expect("compte par défaut");
                    cli["id"] = json!("cli");
                    cli["label"] = json!(null);
                    cli["borrowed"] = json!(true);
                    accounts.insert(0, cli);
                }
                Ok(list)
            })
        })),
    );
    let out = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = out.clone();
    mock.set_override(
        "harness_account",
        Some(Arc::new(move |params, mock| {
            let codex = params["provider"] == "chatgpt" && params["instance"].is_null();
            let cli = codex && params["account"] == "cli";
            let default = codex && (params["account"].is_null() || params["account"] == "default");
            let signed_out = default && flag.load(Ordering::SeqCst);
            // Le login du CLI se lit comme le compte par défaut, sous son propre nom.
            let mut params = params.clone();
            if cli {
                params["account"] = json!(null);
            }
            let read = mock.real_call("harness_account", params);
            Box::pin(async move {
                let mut view = read.await?;
                if cli {
                    view["connected"] = json!(true);
                }
                if signed_out {
                    view["connected"] = json!(false);
                    view["error"] = json!(null);
                }
                Ok(view)
            })
        })),
    );
    out
}

/// Le compte par défaut de Codex se déconnecte dans le CLI, le login du CLI reste connecté :
/// seul le compteur le relit. Le sélecteur passe sur le login du CLI ; l'envoi, l'avis et le
/// choix du moteur le suivent au lieu de croire l'instantané des réglages.
fn default_out_cli_serves(cx: &mut TestAppContext, engine: Option<&str>) {
    with_language(Language::French, || {
        let mut out = None;
        let (window, mock) = open(cx, engine, |mock| out = Some(codex_cli_with_default_out(mock)));
        let out = out.expect("remplacement posé");
        out.store(true, Ordering::SeqCst);
        refresh_meters(cx, &mock);
        setup_still_connected(cx);
        cx.update(|cx| {
            let store = AgentsStore::global(cx);
            let s = store.read(cx);
            let codex = s.setup.get("codex").cloned().unwrap_or_default();
            // L'instantané des réglages ne masquerait pas le compte par défaut : le bogue d'origine.
            let snapshot =
                inser_agents::settings::setup::shown_accounts(&codex).iter().map(|a| a.account.id.clone()).collect::<Vec<_>>();
            assert!(snapshot.iter().any(|a| a == "default"), "{snapshot:?}");
            let picker = s.accounts_of("codex").iter().map(|a| a.account.id.clone()).collect::<Vec<_>>();
            assert!(picker.iter().any(|a| a == "cli") && !picker.iter().any(|a| a == "default"), "{picker:?}");
            assert_eq!(s.account_on("codex", None).map(|a| a.account.id.as_str()), Some("cli"));
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("quick-start-engine-guide").is_none(), "le login du CLI sert Codex : aucun avis");
        })
        .unwrap();
        assert_eq!(send(cx, window, &mock, "Bonjour"), "codex");
    });
}

#[gpui_kit::test]
fn choix_explicite_part_sur_le_login_du_cli(cx: &mut TestAppContext) {
    default_out_cli_serves(cx, Some("codex"));
}

/// Profil vierge : Codex reste le destinataire, sans bascule vers Claude Code.
#[gpui_kit::test]
fn profil_vierge_garde_codex_servi_par_le_cli(cx: &mut TestAppContext) {
    default_out_cli_serves(cx, None);
}

/// OpenCode, désactivé, est choisi dans les réglages. `harness_engines` dit `enabled` d'après le
/// dernier enregistrement de sa configuration, lu au départ de chaque lecture ; une lecture peut
/// être retenue par `gate`.
type Gate = Arc<Mutex<Option<futures::channel::oneshot::Receiver<()>>>>;

/// Le harness simulé d'OpenCode : la nouvelle session, le harness, le verrou des lectures des
/// moteurs et `enabled` tel que le dernier enregistrement l'a laissé.
struct OpenCode {
    window: AnyWindowHandle,
    mock: MockHarness,
    gate: Gate,
    on: Arc<std::sync::atomic::AtomicBool>,
}

fn opencode_disabled(cx: &mut TestAppContext) -> OpenCode {
    let gate: Gate = Arc::new(Mutex::new(None));
    let on = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (window, mock) = open_with(cx, Some(json!({ "engine": "opencode", "mode": "full" })), |mock| {
        mock.patch_program("opencode", |p| p.source = ProgramSource::Machine);
        let (gate, on) = (gate.clone(), on.clone());
        mock.set_override(
            "harness_engines",
            Some(Arc::new(move |params, mock| {
                let enabled = on.load(Ordering::SeqCst);
                let wait = gate.lock().unwrap().take();
                let read = mock.real_call("harness_engines", params);
                Box::pin(async move {
                    if let Some(wait) = wait {
                        let _ = wait.await;
                    }
                    let mut list = read.await?;
                    for engine in list.as_array_mut().into_iter().flatten().filter(|e| e["id"] == "opencode") {
                        engine["enabled"] = json!(enabled);
                    }
                    Ok(list)
                })
            })),
        );
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "quick-start-engine-guide"), "OpenCode est désactivé. Active-le dans Réglages › Agents › OpenCode.");
        w.click("engine-chip", cx);
        w.render_frame(cx);
        assert_eq!(label(w, "engine-opencode"), "OpenCode · Désactivé");
        visible(w, "engine-opencode");
        w.click("engine-opencode", cx);
        w.render_frame(cx);
    })
    .unwrap();
    saisie(cx, window, &mock, "Bonjour");
    entrer_sans_depart(cx, window, &mock, "Bonjour");
    OpenCode { window, mock, gate, on }
}

/// Enregistre `enabled` dans le harness puis le dit au store, comme `OpenCodePage::save`.
fn save_opencode(cx: &mut TestAppContext, o: &OpenCode, enabled: bool) {
    o.on.store(enabled, Ordering::SeqCst);
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| s.engine_enabled_saved("opencode", enabled, cx)).detach());
}

/// Activer OpenCode dans ses réglages suffit : sans reconnexion ni « Réessayer », la nouvelle
/// session lit ses réglages et part avec le brouillon gardé.
#[gpui_kit::test]
fn activer_opencode_dans_les_reglages_debloque_l_envoi(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let o = opencode_disabled(cx);
        let (window, mock) = (o.window, o.mock.clone());
        assert_eq!(program_reads(&mock, "opencode"), 0, "un moteur désactivé ne se lit pas");
        let epoch = cx.update(|cx| AgentsStore::global(cx).read(cx).epoch);
        save_opencode(cx, &o, true);
        settle(cx, &mock);
        cx.update(|cx| {
            let s = AgentsStore::global(cx);
            let s = s.read(cx);
            assert_eq!(s.engines.iter().find(|e| e.id == "opencode").and_then(|e| e.enabled), Some(true));
            assert_eq!(s.epoch, epoch, "aucune reconnexion");
        });
        assert_eq!(program_reads(&mock, "opencode"), 1, "ses réglages se lisent dès l'activation");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("quick-start-engine-guide").is_none());
            w.press("enter", cx);
        })
        .unwrap();
        settle(cx, &mock);
        let starts = mock.calls_to("harness_start");
        assert_eq!(starts.len(), 1);
        assert_eq!((starts[0]["engine"].as_str(), starts[0]["consigne"].as_str()), (Some("opencode"), Some("Bonjour")));
    });
}

/// Une lecture des moteurs partie avant l'enregistrement répond l'ancien état après lui : une
/// seconde lecture le corrige. Désactiver ensuite rebloque l'envoi sans perdre le brouillon.
#[gpui_kit::test]
fn lecture_en_vol_puis_desactivation(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let o = opencode_disabled(cx);
        let (window, mock) = (o.window, o.mock.clone());
        let before = mock.calls_to("harness_engines").len();
        let (release, wait) = futures::channel::oneshot::channel::<()>();
        *o.gate.lock().unwrap() = Some(wait);
        cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| s.reload_engines(cx)).detach());
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_engines").len(), before + 1, "lecture en vol, d'avant l'enregistrement");
        save_opencode(cx, &o, true);
        cx.run_until_parked();
        let enabled = |cx: &mut TestAppContext| {
            cx.update(|cx| AgentsStore::global(cx).read(cx).engines.iter().find(|e| e.id == "opencode").and_then(|e| e.enabled))
        };
        assert_eq!(enabled(cx), Some(true), "la réponse de l'enregistrement vaut tout de suite");
        assert_eq!(mock.calls_to("harness_engines").len(), before + 1, "la lecture en vol est rejointe");
        release.send(()).unwrap();
        settle(cx, &mock);
        assert_eq!(mock.calls_to("harness_engines").len(), before + 2, "l'ancienne réponse entraîne une seconde lecture");
        assert_eq!(enabled(cx), Some(true));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("quick-start-engine-guide").is_none());
        })
        .unwrap();
        // Désactivé de nouveau : l'avis revient, rien ne part, le brouillon reste.
        save_opencode(cx, &o, false);
        settle(cx, &mock);
        assert_eq!(enabled(cx), Some(false));
        entrer_sans_depart(cx, window, &mock, "Bonjour");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                label(w, "quick-start-engine-guide"),
                "OpenCode est désactivé. Active-le dans Réglages › Agents › OpenCode."
            );
        })
        .unwrap();
        // Le choix explicite reste OpenCode : aucune bascule vers un autre moteur.
        save_opencode(cx, &o, true);
        settle(cx, &mock);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
        })
        .unwrap();
        settle(cx, &mock);
        let starts = mock.calls_to("harness_start");
        assert_eq!(starts.len(), 1);
        assert_eq!((starts[0]["engine"].as_str(), starts[0]["consigne"].as_str()), (Some("opencode"), Some("Bonjour")));
    });
}

/// Un refus du harness à la relecture laisse la réponse de l'enregistrement : l'envoi reste ouvert.
#[gpui_kit::test]
fn relecture_refusee_garde_la_reponse_de_l_enregistrement(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let o = opencode_disabled(cx);
        let (window, mock) = (o.window, o.mock.clone());
        mock.set_override("harness_engines", Some(Arc::new(|_, _| Box::pin(async { Err("registre illisible".into()) }))));
        save_opencode(cx, &o, true);
        settle(cx, &mock);
        cx.update(|cx| {
            let s = AgentsStore::global(cx);
            let s = s.read(cx);
            assert!(matches!(s.engines_read, EnginesRead::Failed(_)));
            assert_eq!(s.engines.iter().find(|e| e.id == "opencode").and_then(|e| e.enabled), Some(true));
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("quick-start-engine-guide").is_none());
        })
        .unwrap();
        assert!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text == "Bonjour"));
    });
}

/// Un refus se lit sans secret ; « Réessayer » relit sur le même lien, une fois malgré un double
/// appui, puis la session part avec la consigne et son fichier.
#[gpui_kit::test]
fn refus_puis_reessai_donne_une_liste_sans_perdre_la_consigne(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let reads = Arc::new(AtomicUsize::new(0));
        let gate: Arc<Mutex<Option<futures::channel::oneshot::Receiver<()>>>> = Arc::new(Mutex::new(None));
        let (window, mock) = open(cx, None, |mock| {
            let (reads, gate) = (reads.clone(), gate.clone());
            mock.set_override(
                "harness_engines",
                Some(Arc::new(move |params, mock| {
                    if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Box::pin(async {
                            Err("Registre illisible token=sk-live-abcdef1234567890 dans /Users/kevin/.orcharness/engines.json"
                                .into())
                        });
                    }
                    let wait = gate.lock().unwrap().take();
                    let mock = mock.clone();
                    Box::pin(async move {
                        if let Some(wait) = wait {
                            let _ = wait.await;
                        }
                        mock.real_call("harness_engines", params).await
                    })
                })),
            );
        });
        let file = draft_file("note.txt", b"contenu de la note");
        let draft = Draft { text: "Garde ma consigne".into(), files: vec![file] };
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(NEW_DRAFT, draft.clone(), cx)));
        settle(cx, &mock);
        let epoch = cx.update(|cx| AgentsStore::global(cx).read(cx).epoch);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let line = label(w, "quick-start-engines");
            assert!(line.starts_with("Lecture des moteurs impossible : Registre illisible"), "{line}");
            assert!(line.contains("Ton message est conservé"));
            assert!(!line.contains("sk-live") && !line.contains("kevin"), "{line}");
            visible(w, "quick-start-engines-retry");
        })
        .unwrap();
        assert!(toasts(cx).iter().all(|t| !t.contains("sk-live") && !t.contains("kevin")), "{:?}", toasts(cx));
        // Double appui pendant la lecture : un seul appel.
        let (release, wait) = futures::channel::oneshot::channel::<()>();
        *gate.lock().unwrap() = Some(wait);
        cx.update_window(window, |_, w, cx| {
            w.click("quick-start-engines-retry", cx);
            // Le bouton a disparu dès le premier appui ; un second appel direct rejoint la lecture.
            if w.try_find("quick-start-engines-retry").is_some() {
                w.click("quick-start-engines-retry", cx);
            }
            AgentsStore::global(cx).update(cx, |s, cx| s.reload_engines(cx)).detach();
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_engines").len(), 2, "une lecture à la connexion, une au réessai");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(AgentsStore::global(cx).read(cx).engines_read, EnginesRead::Pending);
            assert_eq!(label(w, "quick-start-engines"), "Lecture des moteurs du harness…");
            assert!(w.try_find("quick-start-engines-retry").is_none(), "pas de second réessai pendant la lecture");
        })
        .unwrap();
        release.send(()).unwrap();
        settle(cx, &mock);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let store = AgentsStore::global(cx);
            let s = store.read(cx);
            assert_eq!(s.engines_read, EnginesRead::Loaded);
            assert!(!s.engines.is_empty());
            assert_eq!((s.epoch, s.link.clone()), (epoch, HarnessLink::Ready), "le lien n'a pas été refait");
            assert!(w.try_find("quick-start-engines").is_none());
            assert!(w.try_find("engine-chip").is_some());
            assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT), draft);
        })
        .unwrap();
        assert_eq!(mock.calls_to("harness_engines").len(), 2);
        assert!(mock.calls_to("harness_start").is_empty(), "le réessai n'envoie rien");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
        })
        .unwrap();
        settle(cx, &mock);
        let starts = mock.calls_to("harness_start");
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["consigne"], "Garde ma consigne");
        assert_eq!(starts[0]["attachments"][0]["name"], "note.txt");
    });
}

/// Le moteur choisi dans les réglages n'a aucun compte : il reste choisi, et l'écran mène à sa page.
#[gpui_kit::test]
fn compte_absent_guide_vers_la_page_du_moteur(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let (window, mock) = open(cx, Some("codex"), |mock| {
            mock.set_override(
                "harness_engine_accounts",
                Some(Arc::new(|params, mock| {
                    if params["engine"] == "codex" {
                        return Box::pin(async { Ok(json!([])) });
                    }
                    mock.real_call("harness_engine_accounts", params)
                })),
            );
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let line = label(w, "quick-start-engine-guide");
            assert_eq!(line, "Pour utiliser Codex, choisis un compte connecté ou connecte-toi dans Réglages › Agents › Codex.");
            assert!(w.try_find("quick-start-engines").is_none(), "les moteurs sont lus");
            w.click("engine-chip", cx);
            w.render_frame(cx);
            assert_eq!(label(w, "engine-codex"), "Codex · À connecter");
            visible(w, "engine-codex");
            w.click("engine-codex", cx);
            w.render_frame(cx);
            visible(w, "quick-start-engine-settings");
            visible(w, "quick-start-attach");
            w.click("quick-start-engine-settings", cx);
        })
        .unwrap();
        settle(cx, &mock);
        cx.update(|cx| {
            let s = AgentsStore::global(cx);
            assert_eq!(s.read(cx).settings_page, SettingsPage::engine("codex"));
        });
        assert!(mock.calls_to("harness_start").is_empty());
    });
}

/// Profil vierge, premier moteur sans programme : la session part sur un moteur utilisable.
#[gpui_kit::test]
fn profil_vierge_prefere_un_moteur_utilisable(cx: &mut TestAppContext) {
    let (window, mock) = open(cx, None, |mock| {
        mock.patch_program("codex", |p| {
            p.source = ProgramSource::Missing;
            p.machine = None;
            p.path = None;
            p.version = None;
        });
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-engine-guide").is_none(), "Claude Code est utilisable");
    })
    .unwrap();
    assert_eq!(send(cx, window, &mock, "Bonjour"), "claude");
}

/// Le moteur retenu reste le destinataire, même s'il reste à installer.
#[gpui_kit::test]
fn choix_explicite_garde_meme_sans_programme(cx: &mut TestAppContext) {
    let (window, mock) = open(cx, Some("codex"), |mock| {
        mock.patch_program("codex", |p| {
            p.source = ProgramSource::Missing;
            p.machine = None;
        });
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let line = label(w, "quick-start-engine-guide");
        assert!(line.starts_with("Codex isn't installed or can't run here."), "{line}");
    })
    .unwrap();
    saisie(cx, window, &mock, "Bonjour");
    entrer_sans_depart(cx, window, &mock, "Bonjour");
}

/// Cas normal : rien à signaler, le premier moteur du harness, aucun avis en plus.
#[gpui_kit::test]
fn cas_normal_sans_avis(cx: &mut TestAppContext) {
    let (window, mock) = open(cx, None, |_| {});
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-engines").is_none());
        assert!(w.try_find("quick-start-engine-guide").is_none());
        assert!(w.try_find("engine-chip").is_some());
        visible(w, "quick-start-attach");
    })
    .unwrap();
    assert_eq!(send(cx, window, &mock, "Bonjour"), "codex");
}

fn mount_settings(cx: &mut TestAppContext) -> Entity<inser_agents::review::preview::settings::PreviewSettings> {
    use inser_agents::review::preview::settings::{self, Source};
    cx.update(|cx| {
        inser_agents_settings::init(cx);
        crate::set_settings_factory(cx, |window, cx| crate::view::SettingsViews {
            page: cx.new(|cx| inser_agents_settings::SettingsPanel::new(window, cx)).into(),
            nav: Some(cx.new(|cx| inser_agents_settings::SettingsNav::new(window, cx)).into()),
        });
        settings::install(cx, Source::Profile, vec![])
    })
}

#[gpui_kit::test]
fn us79_moteur_r02_comptes_depuis_nouvelle_session(cx: &mut TestAppContext) {
    let (window, mock) = open(cx, Some("codex"), |mock| {
        mock.set_override("harness_engine_accounts", Some(Arc::new(|params, mock| {
            if params["engine"] == "codex" {
                return Box::pin(async { Ok(json!([])) });
            }
            mock.real_call("harness_engine_accounts", params)
        })));
    });
    let _settings = mount_settings(cx);
    let store = cx.update(AgentsStore::global);
    let inventory = |cx: &mut TestAppContext, methods| {
        store.update(cx, |s, cx| {
            s.harness_methods = methods;
            cx.notify();
        });
        settle(cx, &mock);
    };
    for lang in Language::ALL {
        with_language(lang, || {
            let before = mock.calls_to("harness_engine_maintenance").len();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click("quick-start-engine-settings", cx);
            }).unwrap();
            settle(cx, &mock);
            let accounts = |cx: &mut TestAppContext, expected, program| {
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    assert_eq!(w.try_find("agents-engine-accounts").is_some(), expected, "page des comptes");
                    assert_eq!(w.try_find("agents-engine-program").is_some(), program);
                }).unwrap();
            };
            accounts(cx, true, false);
            assert_eq!(mock.calls_to("harness_engine_maintenance").len(), before);
            inventory(cx, Some(Default::default()));
            accounts(cx, false, false);
            inventory(cx, Some(["harness_engine_maintenance".into()].into()));
            accounts(cx, true, true);
            inventory(cx, None);
            accounts(cx, true, false);
            cx.update_window(window, |_, w, cx| {
                assert_eq!(label(w, "engine-back"), tr("Back to Agents", "Retour aux agents"));
                if lang == Language::French {
                    w.click("engine-back", cx);
                } else {
                    w.press("escape", cx);
                }
            }).unwrap();
            settle(cx, &mock);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("preview-engine-path").is_some());
                w.press("escape", cx);
            }).unwrap();
            settle(cx, &mock);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("quick-start-engine-settings").is_some());
            }).unwrap();
        });
    }
    assert!(mock.calls_to("harness_start").is_empty());
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn us79_moteur_r02_brouillon_par_fenetre(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let (window, mock) = open(cx, None, |_| {});
    let settings = mount_settings(cx);
    let store = cx.update(AgentsStore::global);
    let other = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        cx.new(|cx| crate::AgentsView::new(w, cx))
    }).unwrap().0);
    let dir = tempfile::tempdir().unwrap();
    let [a, b, c] = ["a", "b", "c"].map(|name| {
        let folder = dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("chrome-headless-shell");
        std::fs::write(&path, "inerte").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    });
    let page = |cx: &mut TestAppContext, page| {
        store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(page)), cx));
        settle(cx, &mock);
    };
    let save = |cx: &mut TestAppContext, target| {
        cx.update_window(target, |_, w, cx| {
            w.render_frame(cx);
            w.click("preview-engine-save", cx);
        }).unwrap();
        settle(cx, &mock);
    };
    for lang in Language::ALL {
        with_language(lang, || {
            for conflict in [false, true] {
                page(cx, NamedPage::Appearance);
                settings.update(cx, |s, cx| s.save(Some(&a), cx)).unwrap();
                page(cx, NamedPage::Engines);
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    w.click("preview-engine-path", cx);
                }).unwrap();
                cx.update_window(window, |_, w, cx| {
                    w.press("cmd-a", cx);
                    w.input(b.to_str().unwrap(), cx);
                }).unwrap();
                settle(cx, &mock);
                let epoch = store.read_with(cx, |s, _| s.epoch);
                if conflict {
                    settings.update(cx, |s, cx| s.save(Some(&c), cx)).unwrap();
                }
                store.update(cx, |s, cx| {
                    s.disconnect(cx);
                    s.connect(cx).detach();
                });
                settle(cx, &mock);
                assert_ne!(store.read_with(cx, |s, _| s.epoch), epoch);
                page(cx, NamedPage::Appearance);
                page(cx, NamedPage::Engines);
                let expected = if conflict { &c } else { &a };
                assert_eq!(settings.read_with(cx, |s, _| s.path().map(ToOwned::to_owned)).as_ref(), Some(expected));
                save(cx, other);
                assert_eq!(settings.read_with(cx, |s, _| s.path().map(ToOwned::to_owned)).as_ref(), Some(expected));
                save(cx, window);
                if conflict {
                    cx.update_window(window, |_, w, cx| {
                        w.render_frame(cx);
                        assert_eq!(label(w, "preview-engine-status"), tr(
                            "The saved path changed. Reopen this page to review it.",
                            "Le chemin enregistré a changé. Rouvre cette page pour le vérifier.",
                        ));
                    }).unwrap();
                }
                let actual = settings.read_with(cx, |s, _| s.path().map(ToOwned::to_owned));
                assert_eq!(actual.as_ref(), Some(if conflict { &c } else { &b }), "brouillon et référence du profil");
            }
        });
    }
}

#[gpui_kit::test]
fn us79_moteur_p06_opencode_sans_inventaire(cx: &mut TestAppContext) {
    let (window, mock) = open_with(cx, Some(json!({"engine":"opencode","mode":"full"})), |mock| {
        mock.set_rpc_protocol(None);
        mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Err("méthode inconnue".into()) }))));
        mock.set_override("harness_engines", Some(Arc::new(|params, mock| {
            let read = mock.real_call("harness_engines", params);
            Box::pin(async move {
                let mut list = read.await?;
                for e in list.as_array_mut().unwrap().iter_mut().filter(|e| e["id"] == "opencode") {
                    e["enabled"] = json!(false);
                }
                Ok(list)
            })
        })));
    });
    let _settings = mount_settings(cx);
    cx.update(|cx| {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        assert!(s.harness_methods.is_none() && s.settings_method_offered("harness_opencode_settings"));
        assert!(!s.setup.contains_key("opencode"));
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-engine-settings", cx);
    }).unwrap();
    settle(cx, &mock);
    assert_eq!(mock.calls_to("harness_opencode_settings").len(), 1);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "agents-opencode-save"), tr("Save…", "Enregistrer…"));
        assert!(w.try_find("agents-engine-program").is_none());
    }).unwrap();
    assert!(mock.calls_to("harness_engine_maintenance").is_empty());
}
