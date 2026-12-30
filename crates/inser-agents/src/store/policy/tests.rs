//! Les règles d'une organisation vues du store : elles verrouillent sans réécrire un choix, et rien ne
//! part vers un moteur qui les ignorerait.

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use serde_json::json;

use super::*;
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::{HarnessClient, HarnessStatus, SessionProtocols, set_harness_client};
use crate::persist::Storage;
use inser_core::i18n::{Language, with_language};

fn view(state: PolicyState, rules: serde_json::Value) -> PolicyView {
    serde_json::from_value(json!({
        "state": state, "organization": "Exemple", "digest": "d1", "problem": null,
        "rules": rules,
    })).unwrap()
}

fn applied(rules: serde_json::Value) -> PolicyView {
    view(PolicyState::Applied, rules)
}

fn store(cx: &mut TestAppContext, policy: Option<PolicyView>) -> (Entity<AgentsStore>, MockHarness) {
    let mock = MockHarness::new(MockOptions { policy, rpc_protocol: Some(4), fixtures: true, ..MockOptions::instant() });
    let client = HarnessClient::new(mock.clone());
    let store = cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(client));
        cx.new(|_| AgentsStore::empty())
    });
    let task = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    cx.foreground_executor().block_test(task);
    cx.run_until_parked();
    // Le fichier de cette machine n'a rien à voir avec l'essai : il dit ce que dit le moteur.
    store.update(cx, |s, cx| {
        s.policy.file = s.policy.view.clone();
        s.reread_policy_file(cx);
    });
    (store, mock)
}

#[test]
fn from_status_garde_la_regle_de_bash() {
    let status = |version: &str, more: serde_json::Value| -> SessionProtocols {
        let mut status = json!({"rpcProtocol": 4, "version": version, "available": true, "sandbox": "seatbelt", "dataDir": "/d",
            "policyProtocol": 1, "policyState": "applied", "policyDigest": "abc", "auditProtocol": 1});
        status.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        SessionProtocols::from_status(&serde_json::from_value::<HarnessStatus>(status).unwrap())
    };
    for version in ["orcharness-bash 0.1.6", "orcharness 0.1.6"] {
        let kept = status(version, json!({}));
        assert_eq!((kept.policy_protocol, kept.policy_state, kept.policy_digest.as_deref(), kept.audit_protocol), (Some(1), Some(PolicyState::Applied), Some("abc"), Some(1)), "{version}");
        // Un état inconnu ferme ; une annonce mal formée ne rend pas le statut illisible.
        assert_eq!(status(version, json!({"policyState": "lunaire"})).policy_state, Some(PolicyState::Other));
        let odd = status(version, json!({"policyProtocol": "1", "policyState": 3, "policyDigest": false}));
        assert_eq!((odd.policy_protocol, odd.policy_state, odd.policy_digest), (None, None, None));
    }
}

#[gpui_kit::test]
fn un_moteur_sans_annonce_est_refuse_si_une_regle_existe(cx: &mut TestAppContext) {
    let (store, _) = store(cx, None);
    store.update(cx, |s, _| {
        assert_eq!((s.policy_enforced(), s.policy_standing()), (false, Standing::Free));
        let rules = applied(json!({"engines": ["claude"]}));
        assert_eq!(s.standing(Some(&rules)), Standing::Ignored);
        s.policy.local = Some(rules);
        with_language(Language::French, || assert_eq!(s.policy_block().unwrap(), "Ce moteur ignore les règles. Mets-le à jour."));
        // Avant son premier statut, l'écran ne l'accuse pas, mais rien ne part encore.
        let read = s.engine_switch_protocol.take();
        s.policy.file = s.policy.local.clone();
        assert_eq!(s.policy_standing(), Standing::Free);
        assert!(s.check_policy(None, "claude", None).is_err());
        s.engine_switch_protocol = read;
        // Une règle illisible n'est pas mieux ignorée ; sans fichier, le moteur ancien sert comme avant.
        assert_eq!(s.standing(Some(&view(PolicyState::Invalid, json!(null)))), Standing::Ignored);
        assert_eq!(s.standing(Some(&PolicyView { state: PolicyState::None, organization: None, digest: None, rules: None, problem: None, audit: None })), Standing::Free);
    });
}

#[gpui_kit::test]
fn une_regle_illisible_bloque_l_envoi_et_laisse_lire(cx: &mut TestAppContext) {
    let mut broken = view(PolicyState::Invalid, json!(null));
    broken.organization = None;
    broken.problem = Some(crate::harness::PolicyProblem { key: "engines".into(), reason: "x".into() });
    let (store, mock) = store(cx, Some(broken));
    let task = store.read_with(cx, |s, _| s.tasks.values().find(|t| !t.repo.is_empty()).unwrap().task_id.clone());
    store.read_with(cx, |s, _| {
        assert_eq!(s.policy_standing(), Standing::Unreadable("engines".into()));
        assert!(!s.tasks.is_empty(), "les fils se lisent");
    });
    let sent = store.update(cx, |s, cx| s.send_turn(&task, "bonjour".into(), vec![], Some(PermissionMode::Auto), None, None, None, None, None, cx));
    cx.run_until_parked();
    let refused = cx.foreground_executor().block_test(sent).unwrap_err();
    assert_eq!(refused, "Organization rules cannot be read (engines). No turn can start. Contact your administrator.");
    assert!(mock.calls_to("harness_send").is_empty());
    let read = store.update(cx, |_, cx| AgentsStore::client(cx).transcript(crate::harness::TaskCall::new(&task)));
    assert!(cx.foreground_executor().block_test(read).is_ok());
}

#[gpui_kit::test]
fn la_regle_retiree_rend_le_choix(cx: &mut TestAppContext) {
    let (store, _) = store(cx, Some(applied(json!({"engines": ["claude", "claude:openrouter"], "maxMode": "auto", "network": "cards"}))));
    store.update(cx, |s, _| {
        with_language(Language::French, || {
            assert_eq!(s.mode_lock(PermissionMode::Full).unwrap(), "Exemple n’autorise pas le mode Yolo.");
            assert_eq!(s.engine_lock("codex", None).unwrap(), "Exemple n’autorise pas Codex.");
        });
        assert_eq!((s.mode_lock(PermissionMode::Auto), s.mode_lock(PermissionMode::Plan)), (None, None));
        assert_eq!(s.mode_instead(PermissionMode::Full), Some(PermissionMode::Auto));
        // Claude de Bash est le même moteur.
        assert_eq!((s.engine_lock("claude", None), s.engine_lock("claude-bash", None)), (None, None));
        assert!(s.flag_lock("engine.sandbox").is_some() && s.flag_lock("memory.notes").is_none());
        // La règle ne dit rien des serveurs MCP : aucun n'est retenu.
        assert_eq!(s.mcp_lock("docs"), None);

        let free = PolicyView { state: PolicyState::None, organization: None, digest: None, rules: None, problem: None, audit: None };
        s.policy.view = Some(free.clone());
        s.policy.local = Some(free);
        s.session_protocols.policy_digest = None;
        s.session_protocols.policy_state = Some(PolicyState::None);
        assert_eq!((s.policy_standing(), s.mode_lock(PermissionMode::Full), s.engine_lock("codex", None)), (Standing::Free, None, None));
    });
}

/// Une règle illisible, réparée par l'administrateur : au retour dans la fenêtre, l'écran demande de
/// redémarrer le moteur au lieu de renvoyer encore vers lui.
#[gpui_kit::test]
fn une_regle_reparee_demande_de_redemarrer_au_retour_dans_la_fenetre(cx: &mut TestAppContext) {
    let mut broken = view(PolicyState::Invalid, json!(null));
    broken.problem = Some(crate::harness::PolicyProblem { key: "remote".into(), reason: "x".into() });
    let (store, _) = store(cx, Some(broken));
    store.update(cx, |s, cx| {
        let mut repaired = applied(json!({"engines": ["codex"]}));
        repaired.digest = Some("d2".into());
        s.policy.file = Some(repaired);
        s.set_window_focused(false, cx);
        assert_eq!(s.policy_standing(), Standing::Unreadable("remote".into()));
        s.set_window_focused(true, cx);
        assert_eq!(s.policy_standing(), Standing::Changed);
        with_language(Language::French, || assert_eq!(s.policy_block().unwrap(), "Les règles ont changé. Redémarre le moteur."));
    });
}

/// Le fichier a changé depuis le démarrage du moteur : rien ne part avant qu'il redémarre.
#[gpui_kit::test]
fn un_fichier_qui_n_est_plus_celui_du_moteur_arrete_l_envoi(cx: &mut TestAppContext) {
    let (store, _) = store(cx, Some(applied(json!({"engines": ["claude"]}))));
    store.update(cx, |s, _| {
        let mut other = s.policy.view.clone().unwrap();
        other.digest = Some("d2".into());
        assert_eq!(s.standing(Some(&other)), Standing::Changed);
        s.policy.local = Some(PolicyView { state: PolicyState::None, organization: None, digest: None, rules: None, problem: None, audit: None });
        assert_eq!(s.policy_standing(), Standing::Changed, "fichier retiré");
    });
}

#[gpui_kit::test]
fn yolo_verrouille_n_approuve_aucune_carte(cx: &mut TestAppContext) {
    let (store, mock) = store(cx, Some(applied(json!({"maxMode": "auto"}))));
    let card = store.read_with(cx, |s, _| s.cards.values().find(|c| crate::thread::approval::lifted_by(PermissionMode::Full, c)).cloned().expect("une carte attend"));
    store.update(cx, |s, cx| s.choose_mode(&card.task_id, PermissionMode::Full, cx));
    cx.run_until_parked();
    assert!(mock.calls_to("harness_answer").is_empty());
    store.read_with(cx, |s, _| {
        assert!(s.cards.contains_key(&card.id) && s.mode_choice.get(&card.task_id).is_none());
    });
    // La même demande, sans la règle : Yolo approuve la carte. C'est bien le verrou qui la retenait.
    let free = PolicyView { state: PolicyState::None, organization: None, digest: None, rules: None, problem: None, audit: None };
    store.update(cx, |s, cx| {
        s.session_protocols.policy_digest = None;
        (s.policy.view, s.policy.file) = (Some(free.clone()), Some(free));
        s.reread_policy_file(cx);
        s.choose_mode(&card.task_id, PermissionMode::Full, cx);
    });
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_answer").len(), 1);
}

#[gpui_kit::test]
fn le_journal_s_exporte_en_entier(cx: &mut TestAppContext) {
    let (store, _) = store(cx, Some(applied(json!({"audit": {"retentionDays": 365}}))));
    let load = store.update(cx, |s, cx| s.load_audit(false, cx));
    cx.run_until_parked();
    cx.foreground_executor().block_test(load);
    store.read_with(cx, |s, _| assert_eq!(s.policy.log.lines.iter().map(|l| l.seq).collect::<Vec<_>>(), [3, 2, 1]));
    let export = store.update(cx, |s, cx| s.export_audit(cx));
    cx.run_until_parked();
    let text = cx.foreground_executor().block_test(export).unwrap();
    assert_eq!(text.lines().count(), 4);
    assert!(text.lines().last().unwrap().contains("\"lastSeq\":3"));
}

/// Le journal d'audit nomme un appareil associé ou un client MCP ; la personne devant l'écran n'est
/// pas annoncée, et un moteur sans journal n'en reçoit rien.
#[gpui_kit::test]
fn une_action_a_distance_dit_qui_la_demande(cx: &mut TestAppContext) {
    use crate::harness::{AuditActor, SendCall};
    let (store, mock) = store(cx, Some(applied(json!({ "audit": { "retentionDays": 365 } }))));
    let sent = |actor: Option<AuditActor>, cx: &mut TestAppContext| {
        store.update(cx, |s, cx| {
            let client = s.client_for(actor, cx);
            drop(client.send(SendCall { task_id: "desk-1".into(), ..Default::default() }));
            drop(client.policy());
        });
        cx.run_until_parked();
        mock.calls_to("harness_send").last().unwrap().get("actor").cloned()
    };
    store.update(cx, |s, _| s.session_protocols.audit_protocol = Some(1));
    assert_eq!(sent(Some(AuditActor::Device), cx), Some(json!("device")));
    assert_eq!(sent(Some(AuditActor::Mcp), cx), Some(json!("mcp")));
    assert_eq!(sent(None, cx), None);
    assert!(mock.calls_to("harness_policy").iter().all(|call| call.get("actor").is_none()), "seules les actions sont signées");
    store.update(cx, |s, _| s.session_protocols.audit_protocol = None);
    assert_eq!(sent(Some(AuditActor::Device), cx), None);
}
