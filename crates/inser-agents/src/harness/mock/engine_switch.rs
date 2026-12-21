//! Le changement de moteur d'une session ouverte dans le harness simulé, d'après termorcharness
//! 0.2.21 (`harness_send` avec `engine`, `docs/agents/engine-switch.md`) : `engineSwitchProtocol`
//! annoncé par `harness_status` (sauf `MockOptions::no_engine_switch`, un harness plus ancien
//! qui ignore `engine`), refus sans rien admettre (tour en cours, moteur inconnu, agent natif,
//! travailleurs, `account`/`instance` sans `engine`), puis `task.engine_changed` au journal et au
//! transcript. Un modèle que le nouveau moteur ne connaît pas fait échouer le changement : un
//! second `task.engine_changed` en sens inverse porte `reverted` et l'erreur.

use serde_json::{Map, Value, json};

use super::state::*;
use crate::harness::client::JournalEvent;
use crate::harness::contract::*;

/// Le moteur demandé par un `harness_send`, lu de ses paramètres.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendEngine {
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    instance: Option<String>,
}

fn text(v: &Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

impl State {
    /// Le moteur d'un `harness_send` avant son admission : `Ok(None)` pour un envoi ordinaire
    /// (rien de nommé, le moteur et le compte de la session, ou un harness sans le protocole),
    /// `Ok(Some)` le moteur vers lequel passer et son compte ; un refus n'admet rien.
    pub fn send_engine(&self, id: &str, params: &Value) -> R<Option<(EngineDescriptor, String)>> {
        if !self.engine_switch {
            return Ok(None);
        }
        let asked: SendEngine = parse(params)?;
        let Some(engine) = asked.engine.filter(|e| !e.is_empty()) else {
            if asked.account.is_some() || asked.instance.is_some() {
                return Err("`account` et `instance` accompagnent `engine` : nomme le moteur".into());
            }
            return Ok(None);
        };
        let to = self.driver(&engine)?;
        let rec = self.task(id)?;
        let asked_account = asked.account.filter(|a| !a.is_empty());
        if let Some(account) = &asked_account {
            self.known_account(&to, account)?;
        }
        let held = rec.view.account.as_deref().unwrap_or("default");
        if to.id == rec.view.engine && asked_account.as_deref().is_none_or(|a| a == held) {
            return Ok(None);
        }
        if rec.run.is_some() {
            return Err("l’agent travaille encore : attends la fin du tour pour changer de moteur".into());
        }
        if rec.workers {
            return Err("cette session a des travailleurs : ferme-la, puis reprends-la sur l’autre moteur".into());
        }
        let from = self.driver(&rec.view.engine)?;
        if [&from, &to].iter().any(|e| e.isolation == Isolation::Native) {
            return Err(format!(
                "le changement de moteur en cours de session ne prend pas en charge un agent natif ({} → {}) : ferme la session, puis reprends-la sur l’autre moteur",
                from.name, to.name
            ));
        }
        Ok(Some((to, asked_account.unwrap_or_else(|| "default".into()))))
    }

    /// Passe la session `id` sur `to` (et son compte `to_account`) entre deux tours : `task.engine_changed` (journal et
    /// transcript), puis le nouveau moteur prend le modèle de `turn`. Un modèle refusé défait le
    /// changement (`reverted`) et rend l'erreur que donne termorcharness.
    pub fn switch_engine(&mut self, id: &str, to: &EngineDescriptor, to_account: &str, turn: &Turn) -> R<()> {
        let rec = self.task(id)?;
        let from = self.driver(&rec.view.engine)?;
        let from_account = rec.view.account.clone().unwrap_or_else(|| "default".into());
        let from_instance = rec.view.instance.clone();
        let after_turn = rec.turn;
        let to_account = to_account.to_string();
        let to_instance = if to_account == "default" { to.id.clone() } else { format!("{}-{to_account}", to.id) };
        let recap = format!(
            "The user switched this task from {} to you ({}) between two turns, in the same session.",
            from.name, to.name
        );
        self.engine_changed(
            id,
            json!({
                "from": from.id, "to": to.id, "fromAccount": from_account, "toAccount": to_account,
                "fromInstance": from_instance, "toInstance": to_instance,
                "inSession": true, "afterTurn": after_turn, "recap": recap,
            }),
        );
        if let Err(error) = self.check_choice(&to.id, turn, Some(&to_instance)) {
            self.engine_changed(
                id,
                json!({
                    "from": to.id, "to": from.id, "fromAccount": to_account, "toAccount": from_account,
                    "fromInstance": to_instance, "toInstance": from_instance,
                    "inSession": true, "reverted": true, "error": error,
                }),
            );
            return Err(format!(
                "{} n’a pas pu démarrer ({error}) : la session reste sur {}. Ton message n’est pas parti ; renvoie-le, ou choisis un autre moteur.",
                to.name, from.name
            ));
        }
        // Le vrai harness annonce le démarrage du nouveau moteur avant d'admettre le message :
        // `starting`, puis `idle` (relevé sur orcharness 0.5.4).
        for state in [TaskState::Starting, TaskState::Idle] {
            self.task_mut(id)?.view.state = state;
            self.status(id);
        }
        let rec = self.task_mut(id)?;
        rec.view.engine = to.id.clone();
        rec.view.instance = to_instance;
        rec.view.account = to.accounts.then_some(to_account);
        rec.view.isolation = Some(to.isolation);
        // Le modèle de l'ancien moteur ne passe jamais au nouveau.
        rec.model = None;
        rec.effort = None;
        Ok(())
    }

    /// `task.engine_changed` : au journal de la tâche (charge complète, même `seq` que sa notice)
    /// et au transcript (`from>to`, les comptes s'ils ne sont pas `default`).
    fn engine_changed(&mut self, id: &str, payload: Value) {
        let side = |engine: &str, account: &str| if account == "default" { engine.to_string() } else { format!("{engine}:{account}") };
        let s = |k: &str| payload[k].as_str().unwrap_or_default().to_string();
        let (from_account, to_account) = (s("fromAccount"), s("toAccount"));
        let notice = if from_account == "default" && to_account == "default" {
            format!("{}>{}", s("from"), s("to"))
        } else {
            format!("{}>{}", side(&s("from"), &from_account), side(&s("to"), &to_account))
        };
        self.notice(id, "task.engine_changed", &notice, false);
        let (seq, clock) = (self.seq, self.clock);
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.context.push(JournalEvent { seq, ts_ms: clock, task_id: id.into(), turn: None, kind: "task.engine_changed".into(), payload: text(&payload) });
        }
    }
}
