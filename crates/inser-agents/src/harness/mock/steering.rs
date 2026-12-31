//! Guidage du tour dans le harness simulé (`harness_steer`, `steerProtocol` 1). Absent par
//! défaut : `harness_status` ne l'annonce pas et la méthode est inconnue, comme Bash ou un Kernel
//! plus ancien. Activé (`MockOptions::steering`, `INSER_MOCK_STEER` au lancement,
//! [`super::MockHarness::set_steering`] dans un test), le double annonce `steerProtocol`,
//! `steeringEngines` et l'inventaire de ses méthodes (`harness_methods`), puis répond selon
//! [`SteerReply`] : la réponse d'un hôte réel (`natural`), un statut imposé, ou une réponse
//! perdue après réception. Chaque consigne reçue est comptée ([`super::MockHarness::steered`]) et
//! inscrite au transcript du tour, sans clé ni identifiant de tentative.

use serde_json::{Value, json};

use super::state::*;
use crate::harness::contract::*;

/// Ce que répond le double à `harness_steer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerReply {
    /// Comme l'hôte : `steered` sur le tour attendu en cours d'un moteur listé, `unavailable` si le
    /// tour est fini ou remplacé, `unsupported` pour un moteur absent de la liste.
    Natural,
    /// Ce statut, quel que soit le tour. `steered` et `uncertain` sont reçus par le moteur.
    Status(SteerStatus),
    /// Reçue par le moteur, puis la réponse se perd (erreur du transport).
    Lost,
}

/// Le guidage annoncé par le double.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockSteering {
    /// `steeringEngines`.
    pub engines: Vec<String>,
    pub reply: SteerReply,
}

impl Default for MockSteering {
    fn default() -> Self {
        Self { engines: vec!["codex".into(), "claude".into()], reply: SteerReply::Natural }
    }
}

/// Une consigne reçue par le moteur simulé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Steered {
    pub task_id: String,
    pub turn: i64,
    pub text: String,
}

/// La réponse perdue d'un guidage reçu.
pub const STEER_LOST: &str = "le harness simulé n'a pas répondu à harness_steer";

/// `INSER_MOCK_STEER` : absent ou `off`, pas de guidage ; `on` ou `natural`, la réponse de
/// l'hôte ; `steered`, `unsupported`, `unavailable`, `busy`, `rejected`, `uncertain` : ce statut ;
/// `lost` : reçu, réponse perdue. `INSER_MOCK_STEER_ENGINES` : les moteurs, séparés par des
/// virgules (défaut `codex,claude`). Une valeur illisible : pas de guidage.
pub fn parse_steering(mode: Option<&str>, engines: Option<&str>) -> Option<MockSteering> {
    let reply = match mode.map(str::trim)? {
        "on" | "natural" => SteerReply::Natural,
        "lost" => SteerReply::Lost,
        other => SteerReply::Status(serde_json::from_value(json!(other)).ok()?),
    };
    let engines = match engines {
        Some(list) => list.split(',').map(str::trim).filter(|e| !e.is_empty()).map(String::from).collect(),
        None => MockSteering::default().engines,
    };
    Some(MockSteering { engines, reply })
}

/// Les méthodes du contrat que sert le double (`dispatch`), pour `harness_methods`.
pub(super) const SERVED: &[&str] = &[
    "harness_start", "harness_send", "harness_answer", "harness_card_payload", "harness_answer_question",
    "harness_question_left",
    "harness_interrupt", "harness_stop", "harness_close", "harness_delete", "harness_resume", "harness_fork_task",
    "harness_apply_changes", "harness_restore_checkpoint", "harness_publish_changes", "harness_rebase_task",
    "harness_goal_set", "harness_goal_get", "harness_goal_control", "harness_journal", "harness_folder_kind",
    "harness_status", "harness_kernels", "harness_session_folder", "harness_transcript", "harness_changes",
    "harness_list_dir", "harness_read_file", "harness_engines", "harness_models", "harness_engine_accounts",
    "harness_engine_account_add", "harness_engine_account_rename", "harness_engine_account_remove", "harness_account",
    "harness_login", "harness_login_url", "harness_login_cancel", "harness_logout",
    "harness_engine_maintenance", "harness_engine_install", "harness_install_cancel", "harness_engine_update",
    "harness_provider_instances", "harness_provider_instance_add", "harness_provider_instance_update",
    "harness_provider_instance_remove", "harness_provider_endpoint_add", "harness_mcp_servers", "harness_mcp_add",
    "harness_mcp_remove", "harness_mcp_enable", "harness_mcp_probe", "harness_engine_places",
    "harness_set_engine_limit", "harness_trusted_projects",
    "harness_project_trust", "harness_trust_project", "harness_distrust_project", "harness_memory",
    "harness_memory_add", "harness_memory_decide", "harness_memory_forget", "harness_memory_resume", "harness_policy", "harness_audit",
    "harness_audit_note",
    "harness_extensions", "harness_extension_review", "harness_extension_install", "harness_extension_set",
    "harness_extension_remove", "harness_extension_hook", "harness_catalog", "harness_flags", "harness_flag_set",
    "harness_flags_file_set", "harness_diagnose",
    "harness_secret_identities", "harness_secret_identities_save", "harness_secret_value_set",
    "harness_secret_value_remove", "harness_usage_summary", "harness_activity",
];

impl State {
    /// Les champs de guidage de `harness_status`, si le guidage est activé.
    pub(super) fn steering_status(&self, status: &mut Value) {
        if let Some(steering) = &self.steering {
            status["steerProtocol"] = json!(1);
            status["steeringEngines"] = json!(steering.engines);
        }
    }

    /// `harness_methods` : un seul inventaire pour les capacités négociées de ce double.
    pub(super) fn served_methods(&self) -> R<Value> {
        if self.steering.is_none() && !self.plan_decision && self.compaction.is_none() && self.turn_edit.is_none() {
            return Err("méthode inconnue : harness_methods".into());
        }
        let methods: Vec<_> = SERVED.iter().copied()
            .chain(self.steering.is_some().then_some("harness_steer"))
            .chain(self.plan_decision.then_some("harness_plan_decide"))
            .chain(self.compaction.is_some().then_some("harness_compact"))
            .chain(self.turn_edit_methods().iter().copied())
            .filter(|m| !self.unknown_methods.contains(*m)).collect();
        Ok(json!(methods))
    }

    pub(super) fn confirm_steer(&mut self, task_id: &str) {
        let last = self.facts.iter().rfind(|e| e.task_id == task_id && e.kind == "turn.steered").map(|e| (e.seq, e.turn));
        if let Some((seq, turn)) = last {
            self.fact(task_id, turn, "turn.steer_confirmed", [("messageSeq".to_string(), json!(seq))].into_iter().collect());
        }
    }

    /// `harness_steer`.
    pub(super) fn steer(&mut self, params: &Value) -> R<Value> {
        let Some(steering) = self.steering.clone().filter(|_| !self.unknown_methods.contains("harness_steer")) else {
            return Err("méthode inconnue : harness_steer".into());
        };
        let (origin, params) = self.take_origin(params)?;
        let call: SteerTurn = parse(&params)?;
        if let Some(reason) = steer_text_refusal(&call.text) {
            return Err(format!("consigne invalide : {reason}"));
        }
        let rec = self.task(&call.task_id)?;
        let running = rec.run.is_some() && rec.view.state == TaskState::Running;
        let current = rec.turn == i64::from(call.expected_turn);
        let listed = steering.engines.contains(&rec.view.engine);
        let natural = if !listed {
            SteerStatus::Unsupported
        } else if !running || !current {
            SteerStatus::Unavailable
        } else {
            SteerStatus::Steered
        };
        let (status, received) = match steering.reply {
            SteerReply::Natural => (Some(natural), natural == SteerStatus::Steered),
            SteerReply::Status(status) => (Some(status), matches!(status, SteerStatus::Steered | SteerStatus::Uncertain)),
            SteerReply::Lost => (None, true),
        };
        if received {
            let turn = self.task(&call.task_id)?.turn;
            self.fact(&call.task_id, Some(turn), "turn.steer_requested", Default::default());
            let kind = if status == Some(SteerStatus::Uncertain) { "turn.steer_refused" } else { "turn.steered" };
            self.fact(&call.task_id, Some(turn), kind, Default::default());
            self.steered.push(Steered { task_id: call.task_id.clone(), turn, text: call.text.clone() });
            // La consigne apparaît dans le tour, comme une entrée de l'utilisateur : un texte
            // identique au transcript ne prouve pourtant rien de la tentative qui l'a envoyé.
            if running {
                self.event_from(&call.task_id, vec![(Role::User, vec![Block::text(call.text)], None)], true, origin);
            }
        }
        match status {
            Some(status) => Ok(to_value(&SteerResult { status })),
            None => Err(STEER_LOST.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::super::{MockHarness, MockOptions};
    use super::*;

    const T: &str = "desk-1795942800000-abc123";

    fn fixture(steering: Option<MockSteering>) -> Fixture {
        let f = Fixture::new(MockOptions { steering, ..MockOptions::instant() });
        f.subscribe();
        f
    }

    /// Une session `engine` dont le premier tour travaille.
    fn running(f: &Fixture, engine: &str) {
        f.start_with(json!({ "taskId": T, "engine": engine })).expect("démarrée");
        f.step_until(|f| f.states().contains(&TaskState::Running));
    }

    fn steer(f: &Fixture, turn: u32, text: &str) -> Result<Value, String> {
        f.call("harness_steer", json!({ "taskId": T, "expectedTurn": turn, "text": text }))
    }

    // Par défaut, rien n'est annoncé ni servi : la capacité absente reste absente.
    #[test]
    fn sans_option_ni_annonce_ni_methode() {
        let f = fixture(None);
        let status = f.call("harness_status", Value::Null).unwrap();
        assert!(status.get("steerProtocol").is_none() && status.get("steeringEngines").is_none());
        running(&f, "codex");
        assert_eq!(steer(&f, 1, "x").unwrap_err(), "méthode inconnue : harness_steer");
        assert_eq!(f.call("harness_methods", Value::Null).unwrap_err(), "méthode inconnue : harness_methods");
        assert!(f.mock.steered().is_empty());
    }

    // Activé : l'annonce, et un inventaire qui ne cite que des méthodes réellement servies.
    #[test]
    fn active_annonce_et_inventaire_honnete() {
        let f = Fixture::new(MockOptions {
            steering: Some(MockSteering::default()),
            unknown_methods: vec!["harness_kernels".into()],
            ..MockOptions::instant()
        });
        let status = f.call("harness_status", Value::Null).unwrap();
        assert_eq!((status["steerProtocol"].clone(), status["steeringEngines"].clone()), (json!(1), json!(["codex", "claude"])));
        let methods: Vec<String> = serde_json::from_value(f.call("harness_methods", Value::Null).unwrap()).unwrap();
        assert!(methods.iter().any(|m| m == "harness_steer") && !methods.iter().any(|m| m == "harness_kernels"));
        for method in methods {
            let refused = f.call(&method, json!({})).err().unwrap_or_default();
            assert!(!refused.starts_with("méthode inconnue"), "{method} annoncée mais non servie");
        }
        f.mock.set_steering(None);
        assert!(f.call("harness_status", Value::Null).unwrap().get("steerProtocol").is_none());
    }

    // `natural` : reçue par le tour attendu ; tour remplacé ou fini : `unavailable` ; moteur hors
    // liste : `unsupported`. Rien n'est reçu hors `steered`.
    #[test]
    fn une_methode_desactivee_ne_peut_pas_guider() {
        let f = Fixture::new(MockOptions {
            steering: Some(MockSteering::default()), unknown_methods: vec!["harness_steer".into()], ..MockOptions::instant()
        });
        let methods: Vec<String> = serde_json::from_value(f.call("harness_methods", Value::Null).unwrap()).unwrap();
        assert!(!methods.iter().any(|m| m == "harness_steer"));
        assert_eq!(steer(&f, 1, "x").unwrap_err(), "méthode inconnue : harness_steer");
    }

    #[test]
    fn reponses_naturelles_et_comptage() {
        let f = fixture(Some(MockSteering::default()));
        running(&f, "codex");
        assert_eq!(steer(&f, 2, "trop tôt").unwrap(), json!({"status": "unavailable"}));
        assert_eq!(steer(&f, 1, "garde l’API publique").unwrap(), json!({"status": "steered"}));
        assert_eq!(f.mock.steered(), [Steered { task_id: T.into(), turn: 1, text: "garde l’API publique".into() }]);
        f.settle();
        assert_eq!(steer(&f, 1, "fini").unwrap(), json!({"status": "unavailable"}));
        f.mock.set_steering(Some(MockSteering { engines: vec!["claude".into()], reply: SteerReply::Natural }));
        assert_eq!(steer(&f, 1, "autre moteur").unwrap(), json!({"status": "unsupported"}));
        assert_eq!(f.mock.steered().len(), 1);
        assert!(steer(&f, 1, &"x".repeat(STEER_TEXT_MAX + 1)).unwrap_err().starts_with("consigne invalide"));
    }

    // Statuts imposés et réponse perdue : la consigne perdue est bien reçue, puis l'appel échoue.
    #[test]
    fn statuts_imposes_et_reponse_perdue() {
        let f = fixture(Some(MockSteering { reply: SteerReply::Status(SteerStatus::Busy), ..MockSteering::default() }));
        running(&f, "claude");
        assert_eq!(steer(&f, 1, "a").unwrap(), json!({"status": "busy"}));
        assert!(f.mock.steered().is_empty());
        f.mock.set_steering(Some(MockSteering { reply: SteerReply::Lost, ..MockSteering::default() }));
        assert_eq!(steer(&f, 1, "b").unwrap_err(), STEER_LOST);
        assert_eq!(f.mock.steered().len(), 1);
        assert_eq!(MockHarness::block_on(f.client.steer(SteerTurn { task_id: T.into(), expected_turn: 1, text: "c".into(), origin: None })).unwrap_err(), STEER_LOST);
    }

    #[test]
    fn parametres_de_lancement() {
        assert_eq!(parse_steering(None, None), None);
        assert_eq!(parse_steering(Some("off"), None), None);
        assert_eq!(parse_steering(Some("on"), None), Some(MockSteering::default()));
        assert_eq!(parse_steering(Some("lost"), Some("codex")).map(|s| (s.reply, s.engines)), Some((SteerReply::Lost, vec!["codex".to_string()])));
        for (raw, status) in [("steered", SteerStatus::Steered), ("busy", SteerStatus::Busy), ("uncertain", SteerStatus::Uncertain)] {
            assert_eq!(parse_steering(Some(raw), None).map(|s| s.reply), Some(SteerReply::Status(status)));
        }
        assert_eq!(parse_steering(Some("n'importe"), None), None);
    }
}
