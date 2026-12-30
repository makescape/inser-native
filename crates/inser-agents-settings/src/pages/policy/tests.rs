//! La page des règles, rendue sur le harness simulé.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{TestAppContext, VisualTestContext};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

fn view(state: &str, rules: serde_json::Value) -> PolicyView {
    serde_json::from_value(json!({"state": state, "organization": "Exemple", "digest": "d1", "problem": null, "rules": rules})).unwrap()
}

/// `connect` : faux, la page s'ouvre sans moteur.
fn open(cx: &mut TestAppContext, policy: PolicyView, connect: bool) -> (Entity<AgentsStore>, Entity<PolicyPage>, &mut VisualTestContext) {
    let mock = MockHarness::new(MockOptions { policy: Some(policy.clone()), rpc_protocol: Some(4), ..MockOptions::instant() });
    let store = crate::test_support::fresh(cx);
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock))));
    store.update(cx, |s, _| s.policy.file = Some(policy));
    if connect {
        store.update(cx, |s, cx| s.connect(cx)).detach();
        cx.run_until_parked();
    }
    let (page, cx) = cx.add_window_view(|_, cx| PolicyPage::new(cx));
    cx.run_until_parked();
    cx.update(|w, cx| w.render_frame(cx));
    (store, page, cx)
}

fn label(w: &mut Window, id: &str) -> String {
    w.find(id.to_string()).label().unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn la_page_s_ouvre_sans_moteur(cx: &mut TestAppContext) {
    assert!(!crate::screen::needs_harness(&SettingsPage::Named(NamedPage::Policy)));
    with_language(Language::French, || {
        let (store, _, cx) = open(cx, view("applied", json!({"engines": ["claude", "claude:api"], "maxMode": "auto", "updates": "off"})), false);
        cx.update(|w, _| {
            assert_eq!(label(w, "policy-managed"), "Réglé par Exemple.");
            assert_eq!(label(w, "policy-rule-0"), "Moteurs : Claude Code, Claude Code par clé API");
            assert_eq!(label(w, "policy-rule-1"), "Mode le plus large : Auto");
            assert_eq!(label(w, "policy-rule-2"), "Mises à jour depuis Inser : Fermées : ton organisation les installe");
        });
        store.update(cx, |s, cx| {
            s.policy.file = Some(view("none", json!(null)));
            s.reread_policy_file(cx);
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(label(w, "policy-none"), "Aucune règle sur cet ordinateur.");
        });
    });
}

#[gpui_kit::test]
fn le_journal_se_lit_et_s_exporte(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let (_, _, cx) = open(cx, view("applied", json!({"audit": {"retentionDays": 90}})), true);
        cx.update(|w, _| {
            assert_eq!(label(w, "policy-audit-kept"), "Exemple garde la trace des actions 90 jours, sans tes messages.");
            assert!(label(w, "policy-audit-2").contains("turn.started · termorcharness"), "{}", label(w, "policy-audit-2"));
            assert!(label(w, "policy-audit-promise").contains("avant le premier, rien ne peut le prouver"));
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        cx.update(|w, cx| w.click("policy-audit-export", cx));
        cx.run_until_parked();
        cx.simulate_new_path_selection({
            let path = path.clone();
            move |_| Some(path)
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(label(w, "policy-audit-exported"), "3 lignes exportées dans audit.jsonl.");
        });
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.lines().last().unwrap().starts_with("{\"export\":1,\"lines\":3"), "{text}");
    });
}

#[gpui_kit::test]
fn un_etat_qui_arrete_les_tours_dit_quoi_faire(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let (store, _, cx) = open(cx, view("applied", json!({"engines": ["claude"]})), true);
        store.update(cx, |s, cx| {
            s.policy.file = Some(PolicyView { digest: Some("d2".into()), ..view("applied", json!({"engines": ["codex"]})) });
            s.reread_policy_file(cx);
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(label(w, "policy-changed"), "Les règles ont changé. Redémarre le moteur.");
            w.click("policy-restart", cx);
            w.render_frame(cx);
            // Le double ne se redémarre pas : la page dit pourquoi, sans rien arrêter.
            assert!(label(w, "policy-restart-guidance").starts_with("Redémarrage indisponible ici."));
        });
        store.update(cx, |s, cx| {
            s.session_protocols.policy_protocol = None;
            s.reread_policy_file(cx);
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(label(w, "policy-ignored"), "Ce moteur ignore les règles. Mets-le à jour.");
        });
    });
}

/// Les verrous des autres pages : atteignables au clavier, avec leur raison, et sans effet.
#[gpui_kit::test]
fn les_choix_verrouilles_des_reglages_gardent_le_clavier(cx: &mut TestAppContext) {
    use inser_agents::defaults::TaskDefaultsStore;
    use inser_agents::harness::{PermissionMode, PolicyMode, PolicyRules};
    with_language(Language::French, || {
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, cx| s.connect(cx)).detach();
        cx.run_until_parked();
        store.update(cx, |s, _| s.impose_policy(Some("Exemple"), PolicyRules { max_mode: Some(PolicyMode::Auto), ..Default::default() }));
        cx.update(|cx| TaskDefaultsStore::global(cx).update(cx, |d, cx| d.set_mode(PermissionMode::Auto, cx)));
        let (_, cx) = cx.add_window_view(crate::pages::defaults::DefaultsPage::new);
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            let yolo = (0..3).map(|i| format!("agents-default-mode-{i}")).find(|id| label(w, id).starts_with("Yolo")).unwrap();
            assert_eq!(label(w, &yolo), "Yolo · Réglé par Exemple.");
            w.click(yolo.clone(), cx);
            assert_eq!(TaskDefaultsStore::global(cx).read(cx).mode_preference(), Some(PermissionMode::Auto));
        });
    });
}

/// Un export qui ne peut pas finir laisse le précédent entier, et aucun reste ; réussi, il remplace tout,
/// droits compris.
#[test]
fn un_export_rate_garde_le_precedent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    std::fs::write(&path, "ancien").unwrap();
    super::write_private(&path, "nouveau").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "nouveau");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // Un dossier à cette place : la mise en place échoue après l'écriture.
    let taken = dir.path().join("pris");
    std::fs::create_dir_all(taken.join("plein")).unwrap();
    assert!(super::write_private(&taken, "x").is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}
