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
        s.bash = true;
        assert!(!s.agent_interrupt_offered());
        assert!(!s.plan_decision_offered() && !s.compaction_offered());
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
fn une_reponse_indisponible_ou_sans_protocole_nactive_rien() {
    let mut st = status();
    st.available = false;
    assert_eq!(SessionProtocols::from_status(&st), SessionProtocols::default());
    st.available = true;
    st.rpc_protocol = None;
    assert_eq!(SessionProtocols::from_status(&st), SessionProtocols::default());
    st.rpc_protocol = Some(4);
    st.version = "orcharness-bash 0.5.2".into();
    assert_eq!(SessionProtocols::from_status(&st), SessionProtocols::default());
}
