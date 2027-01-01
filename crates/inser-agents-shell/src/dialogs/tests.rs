//! Le clavier des fenêtres posées par la vue principale : l'action faite, Échap ferme encore, puis la
//! frappe retourne au champ de message.

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::TestAppContext;
use inser_agents::harness::release::{PREVIEW_METHOD, RELEASE_METHOD};
use inser_agents::harness::mock::MockHarness;
use inser_agents::harness::{Placement, TaskState};
use inser_agents::review::actions::release::RELEASE_PROTOCOL;
use serde_json::{Value, json};

use super::*;
use crate::view::panel_tests::{FIRST, Fixture, SECOND};

fn replies(mock: &MockHarness, method: &'static str, reply: Value) {
    mock.set_override(method, Some(Arc::new(move |_, _| {
        let reply = reply.clone();
        Box::pin(async move { Ok(reply) })
    })));
}

/// Le champ de message tient le clavier, comme avant d'ouvrir une fenêtre.
fn app(cx: &mut TestAppContext) -> Fixture {
    let app = Fixture::new(cx, 1300., 838.);
    app.fall_back(cx);
    cx.update_window(app.window, |_, w, cx| w.click("composer-field", cx)).unwrap();
    app.settle(cx);
    app
}

fn here(app: &Fixture, cx: &mut TestAppContext, id: &'static str) -> bool {
    cx.update_window(app.window, |_, w, _| w.try_find(id).is_some()).unwrap()
}

fn click(app: &Fixture, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(app.window, |_, w, cx| w.click(id, cx)).unwrap();
    app.settle(cx);
}

fn press(app: &Fixture, cx: &mut TestAppContext, key: &str) {
    cx.update_window(app.window, |_, w, cx| w.press(key, cx)).unwrap();
    app.settle(cx);
}

/// Ce qui s'écrit maintenant arrive dans le brouillon de la session.
fn types_in_the_composer(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window, |_, w, cx| w.input("suite", cx)).unwrap();
    app.settle(cx);
    cx.update(|cx| {
        let drafts = inser_agents::compose::drafts::DraftsStore::global(cx);
        assert_eq!(drafts.read(cx).draft(FIRST).text, "suite", "le champ de message a retrouvé le clavier");
    });
}

fn preview() -> Value {
    json!({
        "taskId": FIRST, "path": "/copies-simulees/essai-a", "managed": true, "taskClosed": true, "branch": null, "head": "c0ffee1",
        "tracked": [], "untracked": [], "ignored": [], "ignoredGroups": [], "ignoredFiles": 0, "ignoredBytes": 0, "ignoredPrivate": [],
        "submodules": [], "links": [], "unrecoverable": [], "recovery": [{"name": "checkpoint 1", "saved": true}],
        "activities": [], "sharedWith": [], "kept": [], "previewToken": "v2", "expiresAtMs": 1,
        "guarantees": {"exclusive": true, "revalidated": true, "keepsOnDrift": true},
    })
}

fn releasable(app: &Fixture, cx: &mut TestAppContext) {
    replies(&app.mock, PREVIEW_METHOD, preview());
    replies(&app.mock, RELEASE_METHOD, json!({"outcome": "released", "receipt": "receipt-1", "path": "/copies-simulees/essai-a", "checkpoint": "c0ffee1"}));
    app.store.update(cx, |s, _| {
        s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD].into_iter().map(String::from).collect());
        s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL);
        s.tasks.get_mut(FIRST).unwrap().state = TaskState::Closed;
        s.meta.entry(FIRST.into()).or_default().placement = Some(Placement::Worktree);
    });
}

/// `method` répond `reply` quand le test le décide.
fn held(mock: &MockHarness, method: &'static str, reply: Value) -> futures::channel::oneshot::Sender<()> {
    let (open, gate) = futures::channel::oneshot::channel::<()>();
    let gate = std::sync::Mutex::new(Some(gate));
    mock.set_override(method, Some(Arc::new(move |_, _| {
        let (reply, gate) = (reply.clone(), gate.lock().unwrap().take());
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(reply)
        })
    })));
    open
}

fn label(app: &Fixture, cx: &mut TestAppContext, id: &'static str) -> String {
    cx.update_window(app.window, |_, w, _| w.find(id).label().unwrap_or_default().to_owned()).unwrap()
}

/// Le texte de la dernière notification, tel que la fenêtre l'affiche.
fn shown_toast(app: &Fixture, cx: &mut TestAppContext) -> Option<String> {
    let id = cx.update(|cx| inser_agents::toasts::ToastsStore::global(cx).read(cx).stack.next);
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(("toast-message", id)).filter(|t| t.visible()).and_then(|t| t.label().map(str::to_owned))
    })
    .unwrap()
}

fn toasts(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| inser_agents::toasts::ToastsStore::global(cx).read(cx).stack.items.iter().map(|t| t.text.to_string()).collect())
}

/// Libérée, la fenêtre se ferme d'elle-même : une seule notification, et le clavier revient au message.
#[gpui_kit::test]
fn la_copie_liberee_ferme_la_fenetre(cx: &mut TestAppContext) {
    let app = app(cx);
    releasable(&app, cx);
    cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
    app.settle(cx);
    click(&app, cx, "agents-release-confirm");
    assert!(!here(&app, cx, "agents-release-card"));
    let text = "Worktree freed. Reopening the session makes it again.";
    assert_eq!((toasts(cx), shown_toast(&app, cx).as_deref()), (vec![text.to_string()], Some(text)));
    types_in_the_composer(&app, cx);
}

/// Une fois le reçu arrivé, l'avis reprend la promesse de l'aperçu et reste quatre secondes.
#[gpui_kit::test]
fn la_notification_de_liberation_dure_quatre_secondes(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::French, || {
        let app = app(cx);
        releasable(&app, cx);
        cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
        app.settle(cx);
        assert_eq!(label(&app, cx, "agents-release-stays"), "Le fil reste. La copie sera recréée si tu rouvres la session.");
        // Dès le clic, seule cette mesure avance l'horloge. Fixture::settle ajoute la durée d'une animation.
        cx.update_window(app.window, |_, w, cx| w.click("agents-release-confirm", cx)).unwrap();
        cx.run_until_parked();
        let text = "Copie libérée. Elle sera recréée si tu rouvres la session.";
        assert_eq!(shown_toast(&app, cx).as_deref(), Some(text));
        cx.executor().advance_clock(std::time::Duration::from_millis(3500));
        cx.run_until_parked();
        assert_eq!(shown_toast(&app, cx).as_deref(), Some(text));
        cx.executor().advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked();
        assert_eq!((toasts(cx), shown_toast(&app, cx)), (vec![], None));
    });
}

/// Avant l'envoi (la session se ferme), « Conserver » tient parole : la demande ne part jamais.
#[gpui_kit::test]
fn conserver_pendant_la_fermeture_n_envoie_rien(cx: &mut TestAppContext) {
    for key in ["enter", "escape"] {
        let app = app(cx);
        releasable(&app, cx);
        app.store.update(cx, |s, _| s.tasks.get_mut(FIRST).unwrap().state = TaskState::Idle);
        let closed = held(&app.mock, "harness_close", Value::Null);
        cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
        app.settle(cx);
        click(&app, cx, "agents-release-confirm");
        assert_eq!(app.mock.calls_to("harness_close").len(), 1);
        assert_eq!(label(&app, cx, "agents-release-keep"), "Keep worktree");
        assert_eq!(label(&app, cx, "agents-release-title"), "Free this worktree?");
        assert!(focused(&app, cx, "agents-release-keep"));
        press(&app, cx, key);
        assert!(!here(&app, cx, "agents-release-card"), "{key}");
        closed.send(()).unwrap();
        app.store.update(cx, |s, _| s.tasks.get_mut(FIRST).unwrap().state = TaskState::Closed);
        app.settle(cx);
        assert!(app.mock.calls_to(RELEASE_METHOD).is_empty() && toasts(cx).is_empty(), "{key}");
    }
}

/// La demande partie, plus rien ne propose de garder la copie : « Fermer » et Échap ferment, la
/// libération continue et s'annonce fenêtre fermée.
#[gpui_kit::test]
fn la_demande_partie_la_fenetre_ne_promet_plus_de_garder(cx: &mut TestAppContext) {
    for key in ["enter", "escape"] {
        let app = app(cx);
        releasable(&app, cx);
        cx.update(|cx| inser_agents::toasts::ToastsStore::global(cx).update(cx, |s, cx| s.clear(cx)));
        let freed = held(&app.mock, RELEASE_METHOD, json!({"outcome": "released", "receipt": "receipt-1", "path": "/copies-simulees/essai-a", "checkpoint": "c0ffee1"}));
        cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
        app.settle(cx);
        click(&app, cx, "agents-release-confirm");
        assert_eq!(app.mock.calls_to(RELEASE_METHOD).len(), 1);
        assert_eq!(label(&app, cx, "agents-release-keep"), "Close");
        assert_eq!(label(&app, cx, "agents-release-title"), "Freeing the worktree…");
        assert!(label(&app, cx, "agents-release-busy").contains("can no longer be stopped"));
        assert!(!here(&app, cx, "agents-release-confirm") && focused(&app, cx, "agents-release-keep"));
        press(&app, cx, key);
        assert!(!here(&app, cx, "agents-release-card") && toasts(cx).is_empty(), "{key}");
        freed.send(()).unwrap();
        app.settle(cx);
        assert_eq!(shown_toast(&app, cx).as_deref(), Some("Worktree freed. Reopening the session makes it again."), "{key}");
    }
}

/// Partie entre l'affichage et la frappe : la fenêtre, qui promettait de garder la copie, reste et le dit.
#[gpui_kit::test]
fn une_frappe_trop_tardive_ne_ferme_pas_sur_une_promesse(cx: &mut TestAppContext) {
    use inser_agents::review::actions::release::{Step, WorktreeReleases};
    let app = app(cx);
    releasable(&app, cx);
    cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
    app.settle(cx);
    assert_eq!(label(&app, cx, "agents-release-keep"), "Keep worktree");
    // GPUI peut redessiner avant chaque touche. La demande doit partir après ce dernier rendu,
    // juste avant que la fenêtre ne traite Échap.
    let sent = cx.update(|cx| cx.intercept_keystrokes(|event, _, cx| {
        if event.keystroke.key == "escape" {
            WorktreeReleases::global(cx).update(cx, |r, cx| {
                r.slots.get_mut(FIRST).unwrap().step = Step::Releasing;
                cx.notify();
            });
        }
    }));
    press(&app, cx, "escape");
    drop(sent);
    assert_eq!(label(&app, cx, "agents-release-keep"), "Close");
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "agents-release-card"));
}

/// Refusée par l'hôte au dernier moment : la fenêtre reste, dit pourquoi, et Échap la ferme.
#[gpui_kit::test]
fn une_liberation_refusee_se_lit_puis_se_ferme_par_echap(cx: &mut TestAppContext) {
    let app = app(cx);
    releasable(&app, cx);
    replies(&app.mock, RELEASE_METHOD, json!({"outcome": "kept", "reason": "changed"}));
    cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
    app.settle(cx);
    click(&app, cx, "agents-release-confirm");
    assert!(here(&app, cx, "agents-release-error") && here(&app, cx, "agents-release-again") && !here(&app, cx, "agents-release-confirm"));
    assert!(focused(&app, cx, "agents-release-keep") && toasts(cx).is_empty());
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "agents-release-card"));
    types_in_the_composer(&app, cx);
}

/// Un fichier non suivi : la raison et le fichier se lisent sans rien déplier, rien ne peut partir.
#[gpui_kit::test]
fn une_copie_retenue_nomme_ses_fichiers(cx: &mut TestAppContext) {
    let app = app(cx);
    releasable(&app, cx);
    let mut reply = preview();
    reply["untracked"] = json!(["notes.md"]);
    replies(&app.mock, PREVIEW_METHOD, reply);
    cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
    app.settle(cx);
    let reason = cx.update_window(app.window, |_, w, _| w.find(("agents-release-reason", 0usize)).label().map(str::to_owned)).unwrap();
    assert_eq!(reason.as_deref(), Some("1 untracked file, notes.md"));
    assert!(!here(&app, cx, "agents-release-confirm") && !here(&app, cx, "agents-release-stays"));
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "agents-release-card") && app.mock.calls_to(RELEASE_METHOD).is_empty());
    types_in_the_composer(&app, cx);
}

/// La case des fichiers ignorés bascule une fois par frappe, et rend la libération possible.
#[gpui_kit::test]
fn les_fichiers_ignores_se_cochent_au_clavier(cx: &mut TestAppContext) {
    let app = app(cx);
    releasable(&app, cx);
    let mut reply = preview();
    (reply["ignored"], reply["ignoredFiles"], reply["ignoredBytes"]) = (json!(["target/"]), json!(12), json!(4096));
    replies(&app.mock, PREVIEW_METHOD, reply);
    cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
    app.settle(cx);
    assert!(!here(&app, cx, "agents-release-confirm"));
    for _ in 0..6 {
        if focused(&app, cx, "agents-release-discard-ignored") {
            break;
        }
        press(&app, cx, "tab");
    }
    press(&app, cx, "space");
    assert!(here(&app, cx, "agents-release-confirm"));
    assert!(focused(&app, cx, "agents-release-discard-ignored"), "cocher ne déplace pas le clavier");
    press(&app, cx, "space");
    assert!(!here(&app, cx, "agents-release-confirm"));
}

/// Rouverte sur une copie que l'hôte dit libérée : une phrase à lire, la fenêtre reste.
#[gpui_kit::test]
fn une_copie_deja_liberee_se_lit(cx: &mut TestAppContext) {
    let app = app(cx);
    releasable(&app, cx);
    let mut reply = preview();
    reply["released"] = json!({"receipt": "receipt-1", "path": "/copies-simulees/essai-a", "checkpoint": "c0ffee1"});
    replies(&app.mock, PREVIEW_METHOD, reply);
    cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
    app.settle(cx);
    assert!(here(&app, cx, "agents-release-notice") && !here(&app, cx, "agents-release-details"));
    press(&app, cx, "enter");
    assert!(!here(&app, cx, "agents-release-card"));
    types_in_the_composer(&app, cx);
}

fn focused(app: &Fixture, cx: &mut TestAppContext, id: &'static str) -> bool {
    cx.update_window(app.window, |_, w, _| w.try_find(id).is_some_and(|n| n.focused() == Some(true))).unwrap()
}

/// Tout au clavier : la libération part une fois.
#[gpui_kit::test]
fn la_copie_se_libere_au_clavier(cx: &mut TestAppContext) {
    let app = app(cx);
    releasable(&app, cx);
    cx.update(|cx| show_dialog(Dialog::ReleaseWorktree(FIRST.into()), cx));
    app.settle(cx);
    assert!(focused(&app, cx, "agents-release-keep"), "une Entrée de trop ne libère rien");
    press(&app, cx, "tab");
    assert!(focused(&app, cx, "agents-release-confirm"));
    press(&app, cx, "enter");
    assert!(!here(&app, cx, "agents-release-card"));
    assert_eq!(app.mock.calls_to(RELEASE_METHOD).len(), 1);
    types_in_the_composer(&app, cx);
}

/// Une suppression refusée reste montrée, puis se ferme ; réussie, la fenêtre rend le clavier seule.
#[gpui_kit::test]
fn une_suppression_refusee_se_ferme_par_echap(cx: &mut TestAppContext) {
    let app = app(cx);
    app.mock.set_override("harness_delete", Some(Arc::new(|_, _| Box::pin(async { Err("refus".to_string()) }))));
    cx.update(|cx| show_dialog(Dialog::Delete(SECOND.into()), cx));
    app.settle(cx);
    assert!(focused(&app, cx, "agents-delete-cancel"), "rien ne part sur une Entrée de trop");
    click(&app, cx, "agents-delete-confirm");
    assert!(here(&app, cx, "agents-delete-error"));
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "agents-delete-card"));
    types_in_the_composer(&app, cx);
}

/// Plusieurs sessions : le bouton s'atteint au clavier, et l'échec laisse Échap et Entrée agir.
#[gpui_kit::test]
fn plusieurs_suppressions_se_font_et_se_ferment_au_clavier(cx: &mut TestAppContext) {
    let app = app(cx);
    app.mock.set_override("harness_delete", Some(Arc::new(|_, _| Box::pin(async { Err("refus".to_string()) }))));
    cx.update(|cx| show_dialog(Dialog::DeleteSessions { ids: vec![SECOND.into()], project: None }, cx));
    app.settle(cx);
    assert!(focused(&app, cx, "delete-sessions-cancel"));
    press(&app, cx, "tab");
    assert!(focused(&app, cx, "delete-sessions-confirm"));
    press(&app, cx, "enter");
    assert_eq!(app.mock.calls_to("harness_delete").len(), 1);
    assert!(focused(&app, cx, "delete-sessions-cancel"), "après l'échec, une Entrée de trop ne supprime rien");
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "delete-sessions-dialog"));
    types_in_the_composer(&app, cx);
}

/// Les copies gardées suivent la suppression : elles prennent le clavier de sa fenêtre et le rendent
/// au champ de message, y compris après avoir supprimé une sorte de copies.
#[gpui_kit::test]
fn les_copies_gardees_se_ferment_par_echap_apres_un_abandon(cx: &mut TestAppContext) {
    let app = app(cx);
    let agent = json!({"kind": "agent", "path": "/projet.worktrees/bash-1-2", "code": "files", "reason": "r", "files": ["a.rs"]});
    let session = json!({"kind": "session", "path": "/projet.worktrees/bash-1", "code": "commits", "reason": "r"});
    replies(&app.mock, "harness_delete", json!({"keptCopy": agent, "keptCopies": [agent, session]}));
    app.store.update(cx, |s, _| (s.rpc_protocol, s.session_protocols.kept_copies_protocol) = (Some(4), Some(1)));
    cx.update(|cx| show_dialog(Dialog::Delete(SECOND.into()), cx));
    app.settle(cx);
    click(&app, cx, "agents-delete-confirm");
    assert!(here(&app, cx, "kept-copies-card") && !focused(&app, cx, "kept-copies-close"), "une Entrée de trop ne cache pas ces chemins");
    replies(&app.mock, "harness_delete", json!({"keptCopy": session, "keptCopies": [session]}));
    click(&app, cx, "kept-discard-agents-0");
    assert!(focused(&app, cx, "kept-confirm-keep"));
    click(&app, cx, "kept-confirm-delete");
    assert!(!here(&app, cx, "kept-discard-agents-0") && focused(&app, cx, "kept-copies-close"));
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "kept-copies-card"));
    types_in_the_composer(&app, cx);
}

fn version_ready(app: &Fixture, cx: &mut TestAppContext, ready: bool) {
    use inser_agents::app_update::{AppUpdateModel, Phase};
    cx.update(|cx| {
        AppUpdateModel::global(cx).update(cx, |m, cx| {
            m.status.phase = if ready { Phase::Ready } else { Phase::Idle };
            m.status.release = ready.then(|| serde_json::from_value(json!({ "version": "0.1.9", "build": "0.1.9+abcdef0", "notes": [], "publishedAt": null })).unwrap());
            cx.notify();
        })
    });
    app.settle(cx);
}

/// Le bouton rond ouvre « Mise à jour prête », « Mettre à jour » déjà choisi si aucun agent ne
/// travaille. Un refus se lit dans la fenêtre, Échap la ferme et rien n'en reste derrière.
#[gpui_kit::test]
fn la_mise_a_jour_se_confirme_dans_sa_fenetre(cx: &mut TestAppContext) {
    let app = app(cx);
    assert!(!here(&app, cx, "app-update-pill"));
    version_ready(&app, cx, true);
    assert_eq!(label(&app, cx, "app-update-pill"), "Update Inser 0.1.9");
    // Un agent travaille : Entrée ne l'arrête pas.
    click(&app, cx, "app-update-pill");
    assert!(app.store.read_with(cx, |s, _| s.running_turns()) > 0 && focused(&app, cx, "app-update-dialog-cancel"));
    press(&app, cx, "escape");
    app.store.update(cx, |s, _| s.tasks.values_mut().for_each(|t| t.state = TaskState::Idle));
    app.settle(cx);
    click(&app, cx, "app-update-pill");
    assert!(here(&app, cx, "app-update-card") && focused(&app, cx, "app-update-dialog-confirm"));
    assert_eq!(label(&app, cx, "app-update-dialog-confirm"), "Update");
    press(&app, cx, "tab");
    assert!(focused(&app, cx, "app-update-dialog-cancel"));
    press(&app, cx, "enter");
    assert!(!here(&app, cx, "app-update-card") && here(&app, cx, "app-update-pill"));
    // Sans backend, le redémarrage est refusé : Inser reste ouvert et le dit.
    click(&app, cx, "app-update-pill");
    press(&app, cx, "enter");
    assert_eq!(label(&app, cx, "app-update-dialog-error"), "Inser has no backend to update.");
    assert_eq!(label(&app, cx, "app-update-dialog-confirm"), "Retry");
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "app-update-card") && here(&app, cx, "app-update-pill"));
    // La version retirée pendant ce temps ferme la fenêtre : rien à installer.
    click(&app, cx, "app-update-pill");
    version_ready(&app, cx, false);
    assert!(!here(&app, cx, "app-update-card") && !here(&app, cx, "app-update-pill"));
    types_in_the_composer(&app, cx);
}
