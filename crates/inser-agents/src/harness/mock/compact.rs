//! Réduction du contexte dans le harness simulé (`harness_compact`, `compactionProtocol` 1).
//! Absente par défaut : ni annoncée ni servie, comme Bash ou un Kernel plus ancien. Activée
//! (`MockOptions::compaction`, `INSER_MOCK_COMPACT` au lancement,
//! [`super::MockHarness::set_compaction`] dans un test), le double l'annonce et l'inscrit à
//! l'inventaire (`harness_methods`), puis répond comme l'hôte : seule une session ouverte au repos
//! est réduite, la réponse est `null`, et le journal reçoit `engine.<id>.context_compacted`, puis
//! éventuellement une nouvelle mesure du même moteur, de même nature. Ni le transcript, ni les
//! fichiers, ni la file ne changent. Chaque réduction effective est comptée
//! ([`super::MockHarness::compacted`]).

use serde_json::{Map, Value, json};

use super::state::*;
use crate::harness::JournalEvent;
use crate::harness::contract::*;
use crate::thread::context_usage::{compacted_kind, latest_sample};

/// Ce que fait le double d'une demande sur une session ouverte au repos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactReply {
    /// Réduite, `null`.
    Natural,
    /// Le moteur ne sait pas résumer (outils natifs, `runtime.context` coupé) : erreur, rien ne change.
    Refused,
    /// Réduite, puis la réponse se perd.
    Lost,
}

/// La mesure que journalise le moteur simulé après la réduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterCompaction {
    /// Aucune.
    Unmeasured,
    /// `used` sur `size`.
    Measured { used: u64, size: u64 },
    /// La moitié de la dernière mesure, dans la même fenêtre (démonstration).
    Halved,
}

/// La réduction annoncée par le double.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MockCompaction {
    pub reply: CompactReply,
    pub after: AfterCompaction,
}

impl Default for MockCompaction {
    fn default() -> Self {
        Self { reply: CompactReply::Natural, after: AfterCompaction::Measured { used: 400, size: 1_000 } }
    }
}

/// La réponse perdue d'une réduction effectuée.
pub const COMPACT_LOST: &str = "le harness simulé n'a pas répondu à harness_compact";
/// Le refus de l'hôte hors d'une session ouverte au repos.
pub const COMPACT_NOT_IDLE: &str = "la réduction exige une session ouverte au repos";
/// Le refus d'un moteur qui ne sait pas résumer.
pub const COMPACT_REFUSED: &str = "ce moteur ne sait pas résumer son historique";

/// `INSER_MOCK_COMPACT` : absent ou `off`, rien ; `on` ou `measured`, réduite, puis la moitié de
/// la dernière mesure dans la même fenêtre ; `unmeasured`, réduite sans mesure ; `refused` ;
/// `lost` (réduite, réponse perdue). Une valeur illisible : rien.
pub fn parse_compaction(mode: Option<&str>) -> Option<MockCompaction> {
    let base = MockCompaction { after: AfterCompaction::Halved, ..MockCompaction::default() };
    Some(match mode.map(str::trim)? {
        "on" | "measured" => base,
        "unmeasured" => MockCompaction { after: AfterCompaction::Unmeasured, ..base },
        "refused" => MockCompaction { reply: CompactReply::Refused, ..base },
        "lost" => MockCompaction { reply: CompactReply::Lost, ..base },
        _ => return None,
    })
}

/// Le relevé que journalise le moteur `engine` : même forme que celui d'une fin de tour.
fn measure(engine: &str, used: u64, size: u64) -> (String, Value) {
    match engine {
        "claude" => ("engine.claude.context".into(), json!({ "usedTokens": used, "totalTokens": used, "maxTokens": size })),
        "codex" => ("engine.codex.usage".into(), json!({ "tokenUsage": { "last": { "totalTokens": used }, "modelContextWindow": size } })),
        other => (format!("engine.{other}.context"), json!({ "measured": true, "used": used, "size": size })),
    }
}

impl State {
    /// `compactionProtocol` dans `harness_status`, si la réduction est activée.
    pub(super) fn compaction_status(&self, status: &mut Value) {
        if self.compaction.is_some() {
            status["compactionProtocol"] = json!(1);
        }
    }

    /// Un événement de contexte de la tâche, après tout ce que son journal porte déjà.
    pub(super) fn push_context(&mut self, task_id: &str, kind: String, payload: Value) -> R<()> {
        self.seq += 1;
        self.advance_clock(1_000);
        let (seq, clock) = (self.seq, self.clock);
        let rec = self.task_mut(task_id)?;
        let turn = Some(rec.turn);
        let payload: Map<String, Value> = payload.as_object().cloned().unwrap_or_default();
        rec.context.push(JournalEvent { seq, ts_ms: clock, task_id: task_id.into(), turn, kind, payload });
        Ok(())
    }

    /// Un relevé `used` sur `size` du moteur de la tâche (préparation d'une recette).
    pub(super) fn record_context(&mut self, task_id: &str, used: u64, size: u64) -> R<()> {
        let engine = self.task(task_id)?.view.engine.clone();
        let (kind, payload) = measure(&engine, used, size);
        self.push_context(task_id, kind, payload)
    }

    /// `harness_compact`.
    pub(super) fn compact(&mut self, params: &Value) -> R<Value> {
        let Some(compaction) = self.compaction.filter(|_| !self.unknown_methods.contains("harness_compact")) else {
            return Err("méthode inconnue : harness_compact".into());
        };
        let call: TaskCall = parse(params)?;
        let rec = self.task(&call.task_id)?;
        if rec.run.is_some() || rec.view.state != TaskState::Idle {
            return Err(COMPACT_NOT_IDLE.into());
        }
        if compaction.reply == CompactReply::Refused {
            return Err(COMPACT_REFUSED.into());
        }
        let engine = rec.view.engine.clone();
        let after = match compaction.after {
            AfterCompaction::Unmeasured => None,
            AfterCompaction::Measured { used, size } => Some((used, size)),
            AfterCompaction::Halved => {
                let newest: Vec<JournalEvent> = rec.context.iter().rev().cloned().collect();
                latest_sample(&newest, &call.task_id, &engine, None).and_then(|s| s.usage.total.map(|size| (s.usage.used / 2, size)))
            }
        };
        self.push_context(&call.task_id, compacted_kind(&engine), json!({}))?;
        if let Some((used, size)) = after {
            let (kind, payload) = measure(&engine, used, size);
            self.push_context(&call.task_id, kind, payload)?;
        }
        self.compacted.push(call.task_id);
        match compaction.reply {
            CompactReply::Lost => Err(COMPACT_LOST.into()),
            _ => Ok(Value::Null),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::super::MockOptions;
    use super::*;

    const T: &str = "desk-1795942800000-abc123";

    fn fixture(compaction: Option<MockCompaction>) -> Fixture {
        let f = Fixture::new(MockOptions { compaction, ..MockOptions::instant() });
        f.subscribe();
        f
    }

    fn compact(f: &Fixture) -> Result<Value, String> {
        f.call("harness_compact", json!({ "taskId": T }))
    }

    fn context(f: &Fixture) -> Vec<(String, Value)> {
        let events: Vec<JournalEvent> = serde_json::from_value(
            f.call("harness_journal", json!({ "taskId": T, "kinds": crate::thread::context_usage::context_kinds("claude"), "limit": 64 })).unwrap(),
        )
        .unwrap();
        events.into_iter().map(|e| (e.kind, Value::Object(e.payload))).collect()
    }

    #[test]
    fn sans_option_ni_annonce_ni_methode() {
        let f = fixture(None);
        assert!(f.call("harness_status", Value::Null).unwrap().get("compactionProtocol").is_none());
        f.start("auto", T).unwrap();
        f.settle();
        assert_eq!(compact(&f).unwrap_err(), "méthode inconnue : harness_compact");
        assert!(f.mock.compacted().is_empty());
    }

    // Annoncée, inscrite à l'inventaire ; refusée pendant un tour ; au repos, `null`, la marque
    // puis la mesure ; transcript inchangé.
    #[test]
    fn au_repos_seulement_reponse_vide_marque_et_mesure() {
        let f = fixture(Some(MockCompaction::default()));
        assert_eq!(f.call("harness_status", Value::Null).unwrap()["compactionProtocol"], json!(1));
        let methods: Vec<String> = serde_json::from_value(f.call("harness_methods", Value::Null).unwrap()).unwrap();
        assert!(methods.iter().any(|m| m == "harness_compact") && !methods.iter().any(|m| m == "harness_steer"));
        f.start("auto", T).unwrap();
        f.step_until(|f| f.states().contains(&TaskState::Running));
        assert_eq!(compact(&f).unwrap_err(), COMPACT_NOT_IDLE);
        f.settle();
        let transcript = f.call("harness_transcript", json!({ "taskId": T })).unwrap();
        assert_eq!(compact(&f).unwrap(), Value::Null);
        let kinds: Vec<String> = context(&f).into_iter().map(|(k, _)| k).collect();
        assert_eq!(&kinds[..2], ["engine.claude.context", "engine.claude.context_compacted"]);
        assert_eq!(context(&f)[0].1["usedTokens"], json!(400));
        assert_eq!(f.call("harness_transcript", json!({ "taskId": T })).unwrap(), transcript);
        assert_eq!(f.mock.compacted(), [T.to_string()]);
    }

    #[test]
    fn refus_du_moteur_et_reponse_perdue() {
        let f = fixture(Some(MockCompaction { reply: CompactReply::Refused, after: AfterCompaction::Unmeasured }));
        f.start("auto", T).unwrap();
        f.settle();
        assert_eq!(compact(&f).unwrap_err(), COMPACT_REFUSED);
        assert!(f.mock.compacted().is_empty());
        f.mock.set_compaction(Some(MockCompaction { reply: CompactReply::Lost, after: AfterCompaction::Unmeasured }));
        assert_eq!(compact(&f).unwrap_err(), COMPACT_LOST);
        assert_eq!(f.mock.compacted().len(), 1, "perdue après l'effet");
        assert_eq!(context(&f)[0].0, "engine.claude.context_compacted", "aucune mesure après");
    }

    // Démonstration (`INSER_MOCK_COMPACT=on`) : la moitié de la mesure de fin de tour, même fenêtre.
    #[test]
    fn moitie_de_la_derniere_mesure_dans_la_meme_fenetre() {
        let f = fixture(parse_compaction(Some("on")));
        f.start("auto", T).unwrap();
        f.settle();
        let before = context(&f)[0].1.clone();
        let used = before["usedTokens"].as_u64().unwrap();
        assert_eq!(compact(&f).unwrap(), Value::Null);
        let after = context(&f)[0].1.clone();
        assert_eq!((after["usedTokens"].as_u64(), after["maxTokens"].clone()), (Some(used / 2), before["maxTokens"].clone()));
    }

    #[test]
    fn parametres_de_lancement() {
        assert_eq!(parse_compaction(None), None);
        assert_eq!(parse_compaction(Some("off")), None);
        assert_eq!(parse_compaction(Some("on")), Some(MockCompaction { after: AfterCompaction::Halved, ..MockCompaction::default() }));
        assert_eq!(parse_compaction(Some("unmeasured")).map(|c| c.after), Some(AfterCompaction::Unmeasured));
        assert_eq!(parse_compaction(Some("refused")).map(|c| c.reply), Some(CompactReply::Refused));
        assert_eq!(parse_compaction(Some("lost")).map(|c| c.reply), Some(CompactReply::Lost));
        assert_eq!(parse_compaction(Some("?")), None);
    }
}
