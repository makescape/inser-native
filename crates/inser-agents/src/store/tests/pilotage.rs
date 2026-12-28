use super::common::*;
use crate::harness::{HarnessStatus, SessionProtocols};
use crate::store::HarnessLink;
use gpui_kit::TestAppContext;
use serde_json::json;

fn status() -> HarnessStatus {
    serde_json::from_value(json!({
        "available":true, "rpcProtocol":4,
        "steerProtocol":1, "steeringEngines":["codex","claude"],
        "planDecisionProtocol":1, "compactionProtocol":1, "turnEditProtocol":1, "agentInterruptProtocol":1
    })).unwrap()
}

#[gpui_kit::test]
async fn piloter_exige_une_methode_un_protocole_et_le_bon_moteur(cx: &mut TestAppContext) {
    let store = fresh(cx);
    act(&store, cx, |s, cx| s.connect(cx)).await;
    act(&store, cx, |s, cx| {
        let st = status();
        s.rpc_protocol = st.rpc_protocol;
        s.session_protocols = SessionProtocols::from_status(&st);
        s.harness_methods = None;
        assert!(!s.steering_offered("codex"));
        let methods = ["harness_steer", "harness_plan_decide", "harness_compact", "harness_undo_turn"]
            .map(String::from);
        s.harness_methods = Some(methods.into_iter().collect());
        assert!(s.steering_offered("codex") && s.steering_offered("claude"));
        assert!(!s.steering_offered("opencode"));
        assert!(s.plan_decision_offered() && s.compaction_offered());
        assert!(s.undo_turn_offered() && !s.redo_turn_offered());
        assert!(!s.agent_interrupt_offered());
        s.harness_methods.as_mut().unwrap().insert("harness_interrupt_agent".into());
        assert!(s.agent_interrupt_offered());
        s.session_protocols.agent_interrupt_protocol = Some(2);
        assert!(!s.agent_interrupt_offered());
        s.session_protocols.agent_interrupt_protocol = Some(1);
        s.session_protocols.steer_protocol = Some(2);
        assert!(!s.steering_offered("codex"));
        // Bash : le Kernel des réglages déclare ces méthodes, mais seules les annonces de Bash
        // comptent (`SessionProtocols::from_status`), et seulement pour les deux qu'il sert.
        s.bash = true;
        assert!(s.agent_interrupt_offered() && !s.steering_offered("codex"));
        assert!(!s.plan_decision_offered() && !s.compaction_offered() && !s.undo_turn_offered());
        s.bash = false;
        s.rpc_protocol = Some(2);
        assert!(!s.undo_turn_offered());
        s.rpc_protocol = Some(4);
        s.link = HarnessLink::Ready;
        s.disconnect(cx);
        assert!(!s.agent_interrupt_offered());
        assert_eq!(s.session_protocols, SessionProtocols::default());
        assert!(!s.compaction_offered());
    });
}

#[test]
fn fresh_context_exige_lannonce_du_bon_hote() {
    for version in ["orcharness-kernel 0.1.5", "orcharness-bash 0.1.5"] {
        let announced = |protocol, rpc| {
            let status: HarnessStatus = serde_json::from_value(json!({
                "version": version, "available":true, "rpcProtocol":rpc, "freshContextProtocol":protocol,
            })).unwrap();
            serde_json::to_value(SessionProtocols::from_status(&status)).unwrap()["freshContextProtocol"].clone()
        };
        assert!(announced(json!("1"), 4).is_null());
        assert!(announced(json!(1), 3).is_null());
        assert_eq!(announced(json!(1), 4), 1);
    }
}

#[test]
fn une_reponse_indisponible_ou_sans_protocole_nactive_rien() {
    let mut st = status();
    st.available = false;
    assert_eq!(SessionProtocols::from_status(&st), SessionProtocols::default());
    st.available = true;
    st.rpc_protocol = None;
    assert_eq!(SessionProtocols::from_status(&st), SessionProtocols::default());
    st.rpc_protocol = Some(4);
    // Bash : chaque annonce ouvre sa seule méthode, jamais le reste du bloc.
    st.version = "orcharness-bash 0.5.2".into();
    let bash = SessionProtocols::from_status(&st);
    assert_eq!((bash.steer_protocol, bash.agent_interrupt_protocol), (Some(1), Some(1)));
    assert_eq!(bash.steering_engines, ["codex", "claude"]);
    assert_eq!(SessionProtocols { steer_protocol: None, steering_engines: vec![], agent_interrupt_protocol: None, ..bash }, SessionProtocols::default());
}

#[gpui_kit::test]
async fn bash_fichiers_reconnexion_sur_un_ancien_daemon(cx: &mut TestAppContext) {
    let store = fresh(cx);
    let mock = cx.update(crate::harness::harness_client).mock().cloned().unwrap();
    for (profile, offered) in [("/profil-neuf", true), ("/autre-profil", false)] {
        mock.set_override("harness_status", Some(std::sync::Arc::new(move |_, _| Box::pin(async move {
            let mut status = json!({"available":true, "rpcProtocol":4, "version":"orcharness-bash dev", "dataDir":profile});
            if offered {
                status["taskFilesProtocol"] = json!(1);
            }
            Ok(status)
        }))));
        act(&store, cx, |s, cx| s.connect(cx)).await;
        settle(&store, cx);
        read(&store, cx, |s| {
            assert!(s.is_bash());
            assert_eq!(s.harness_offers("harness_list_dir"), offered);
            assert_eq!(s.harness_offers("harness_read_file"), offered);
        });
        mock.lose_harness();
        settle(&store, cx);
        read(&store, cx, |s| {
            assert!(!s.harness_offers("harness_list_dir") && !s.harness_offers("harness_read_file"));
        });
    }
}

#[gpui_kit::test]
fn bash_pieces_seul_le_daemon_des_sessions_peut_autoriser_la_relecture(cx: &mut TestAppContext) {
    use crate::harness::turn_history::TURN_ATTACHMENTS_METHOD;
    let store = fresh(cx);
    act(&store, cx, |s, _| {
        s.bash = true;
        s.rpc_protocol = Some(4);
        s.connected = true;
        s.link = HarnessLink::Ready;
        s.harness_methods = Some([TURN_ATTACHMENTS_METHOD.to_owned()].into_iter().collect());
        for value in [json!(null), json!("1"), json!(true), json!(2), json!(1)] {
            let status = serde_json::from_value::<HarnessStatus>(json!({
                "version":"orcharness-bash dev", "rpcProtocol":4, "available":true,
                "taskFilesProtocol":1, "turnAttachmentsProtocol":value,
                "conversationHistoryProtocol":1, "conversationHistoryEngines":[{"engine":"claude-bash","conversation":"recap"}]
            })).unwrap();
            s.session_protocols = SessionProtocols::from_status(&status);
            assert_eq!(s.harness_offers(TURN_ATTACHMENTS_METHOD), value == json!(1), "{value}");
            assert!(!s.rewind_offered() && !s.branch_offered());
        }
        s.harness_methods = None;
        assert!(s.harness_offers(TURN_ATTACHMENTS_METHOD));
        s.link = HarnessLink::Connecting { attempt: 1 };
        assert!(!s.harness_offers(TURN_ATTACHMENTS_METHOD));
    });
}

#[gpui_kit::test]
async fn bash_fichiers_du_seul_hote_de_session(cx: &mut TestAppContext) {
    let store = fresh(cx);
    act(&store, cx, |s, cx| s.connect(cx)).await;
    act(&store, cx, |s, cx| {
        let files = ["harness_list_dir", "harness_read_file"];
        let with = |more: serde_json::Value| -> HarnessStatus {
            let mut status = json!({"available":true, "rpcProtocol":4, "version":"orcharness-bash dev", "dataDir":"/bash"});
            status.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            serde_json::from_value(status).unwrap()
        };
        s.bash = true;
        s.rpc_protocol = Some(4);
        let offered = |s: &crate::store::AgentsStore| files.map(|method| s.harness_offers(method));
        // Déclarées par le Kernel des réglages, absentes du daemon Bash.
        s.harness_methods = Some(files.map(String::from).into_iter().collect());
        s.session_protocols = SessionProtocols::from_status(&with(json!({})));
        let old = offered(s);
        // Le daemon des sessions peut aussi ne pas avoir de Kernel à ses côtés.
        s.harness_methods = None;
        s.session_protocols = SessionProtocols::from_status(&with(json!({"taskFilesProtocol":1})));
        assert_eq!([old, offered(s)], [[false, false], [true, true]]);
        assert!(!s.conversation_history_offered() && !s.agent_interrupt_offered() && !s.steering_offered("codex"));
        for value in [json!(0), json!(2), json!("1"), json!(true), json!(null), json!({"v":1})] {
            s.session_protocols = SessionProtocols::from_status(&with(json!({"taskFilesProtocol":value})));
            assert_eq!(offered(s), [false, false], "{value}");
        }
        for extra in [json!({"available":false}), json!({"rpcProtocol":3}), json!({"version":"Kernel"})] {
            let mut mixed = json!({"taskFilesProtocol":1});
            mixed.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            s.session_protocols = SessionProtocols::from_status(&with(mixed));
            assert_eq!(offered(s), [false, false]);
        }
        s.session_protocols = SessionProtocols::from_status(&with(json!({
            "taskFilesProtocol":1, "conversationHistoryProtocol":1,
            "conversationHistoryEngines":[{"engine":"claude-bash","conversation":"recap"}]
        })));
        assert!(s.conversation_history_offered());
        assert_eq!(offered(s), [true, true]);
        s.link = HarnessLink::Connecting { attempt: 1 };
        assert_eq!(offered(s), [false, false]);
        s.link = HarnessLink::Ready;
        s.bash = false;
        s.harness_methods = Some([files[0].to_owned()].into_iter().collect());
        assert_eq!(offered(s), [true, false], "le Kernel conserve son inventaire");
        // Statut illisible après le lancement d'un Bash local. Aucun repli sur
        // le comportement historique d'un Kernel sans inventaire.
        use crate::harness::core::{HarnessKind, Launched};
        s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
        s.harness_methods = None;
        s.rpc_protocol = None;
        s.session_protocols = SessionProtocols::default();
        assert_eq!(offered(s), [false, false]);
        s.bash = true;
        s.lose("déconnecté".into(), None, cx);
        assert_eq!(offered(s), [false, false]);
        s.disconnect(cx);
        assert_eq!(offered(s), [false, false]);
    });
}

/// Le statut réel de Bash (`bash/src/daemon.rs`), et celui d'une version plus ancienne : guider et
/// arrêter un sous-agent s'offrent séparément, et l'ancienne garde l'interface actuelle. Grok, que
/// Bash ne sait pas guider, le dit à la place du bouton.
#[gpui_kit::test]
async fn bash_ouvre_methode_par_methode_ce_qu_il_annonce(cx: &mut TestAppContext) {
    use crate::harness::client::BASH_ANNOUNCED;
    use crate::harness::{Block, Role, TaskState};
    use crate::store::{SteerOffer, TaskLog};
    use inser_core::i18n::{Language, with_language};
    let base = json!({
        "rpcProtocol": 4, "version": "orcharness-bash 0.1.6", "available": true, "sandbox": "seatbelt", "dataDir": "/bash",
        "workersProtocol": 0, "engineSwitchProtocol": 1, "stopProtocol": 1, "noProjectProtocol": 1, "mcpProtocol": 1,
        "deleteProtocol": 2, "subagentsProtocol": 1, "idempotencyProtocol": 1
    });
    let with = |more: serde_json::Value| -> HarnessStatus {
        let mut status = base.clone();
        status.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(status).unwrap()
    };
    let store = fresh(cx);
    act(&store, cx, |s, cx| s.connect(cx)).await;
    const T: &str = "desk-1795940000000-aaaaaa";
    let cases = [
        (json!({}), false, false),
        (json!({ "steerProtocol": 1, "steeringEngines": ["claude-bash", "codex"] }), true, false),
        (json!({ "agentInterruptProtocol": 1 }), false, true),
        (json!({ "steerProtocol": 2, "steeringEngines": ["codex"], "agentInterruptProtocol": 2 }), false, false),
        (json!({ "steerProtocol": 1, "steeringEngines": ["claude-bash", "codex"], "agentInterruptProtocol": 1 }), true, true),
    ];
    act(&store, cx, |s, _| {
        for (more, steers, stops) in cases {
            let status = with(more.clone());
            s.bash = true;
            s.rpc_protocol = status.rpc_protocol;
            s.session_protocols = SessionProtocols::from_status(&status);
            // Le Kernel lancé à côté pour les réglages sert toutes ces méthodes : il n'en dit rien ici.
            s.harness_methods = Some(BASH_ANNOUNCED.iter().map(|m| m.to_string()).collect());
            assert_eq!((s.steering_offered("codex"), s.steering_offered("claude-bash"), s.steering_offered("grok")), (steers, steers, false), "{more}");
            assert_eq!((s.harness_offers("harness_steer"), s.harness_offers("harness_interrupt_agent")), (steers, stops), "{more}");
            assert_eq!(s.agent_interrupt_offered(), stops, "{more}");
            assert!(!s.compaction_offered() && !s.undo_turn_offered() && !s.plan_decision_offered() && !s.message_origin_offered(), "{more}");
        }
        let mut task = view(T);
        (task.engine, task.state) = ("grok".into(), TaskState::Running);
        let mut grok = s.engines[0].clone();
        (grok.id, grok.name) = ("grok".into(), "Grok (Bash)".into());
        s.engines.push(grok);
        s.tasks.insert(T.into(), task);
        let said = crate::harness::Entry { v: 1, seq: 1, ts_ms: 1, turn: Some(3), role: Role::User, message: None, content: vec![Block::text("Compare.")], origin: None };
        s.logs.insert(T.into(), TaskLog { loaded: true, entries: vec![said], ..Default::default() });
        for (language, text) in [(Language::English, "Grok can’t take guidance during a turn here."), (Language::French, "Grok ne peut pas être guidé pendant un tour ici.")] {
            let offer = with_language(language, || s.steer_offer(T));
            assert!(matches!(&offer, SteerOffer::Unavailable(why) if why.starts_with(text)), "{offer:?}");
        }
        s.tasks.get_mut(T).unwrap().engine = "codex".into();
        assert_eq!(s.steer_offer(T), SteerOffer::Ready { turn: 3 });
        s.session_protocols = SessionProtocols::from_status(&with(json!({})));
        assert_eq!(s.steer_offer(T), SteerOffer::Absent, "Bash plus ancien : aucune place réservée");
    });
}
