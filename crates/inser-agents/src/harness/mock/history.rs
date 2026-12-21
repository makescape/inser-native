//! Édition du sommet de la conversation dans le harness simulé (`harness_undo_turn`,
//! `harness_redo_turn`, `turnEditProtocol` 1, US05). Absente par défaut : ni annoncée ni servie,
//! comme Bash ou un Kernel plus ancien. Activée ([`super::MockOptions::turn_edit`],
//! `INSER_MOCK_TURN_EDIT` au lancement, [`super::MockHarness::set_turn_edit`] dans un test), le
//! double annonce `turnEditProtocol`, sert les deux méthodes et répond selon [`TurnEditReply`].
//!
//! Les deux appels prennent seulement `taskId` (tout autre champ est refusé) et rendent
//! `{turn, prompt}`. L'annulation retire du transcript toutes les entrées du dernier tour qui porte
//! un message de l'utilisateur ; le rétablissement les remet, une fois. Les fichiers ne bougent pas
//! (sauf [`TurnEditReply::TouchesFiles`], pour vérifier que le client voit l'écart). Tout nouveau
//! tour ouvert efface ce qui pouvait être rétabli : une nouvelle branche d'historique commence.
//!
//! [`MockTurnEdit::exclusive`] est la seule preuve d'écrivain exclusif que le client accepte, et
//! elle n'existe que sur ce double : aucun hôte réel ne la déclare, aucun réglage ne la force
//! ailleurs (voir `HarnessClient::turn_edit_exclusive`).

use serde::Deserialize;
use serde_json::{Value, json};

use super::state::*;
use crate::harness::contract::*;

/// Ce que répond le double à une édition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEditReply {
    /// Comme l'hôte : session au repos exigée, effet puis `{turn, prompt}`.
    Natural,
    /// Refus avant tout effet.
    FailBefore,
    /// Effet produit, puis la réponse se perd (erreur du transport).
    LostAfter,
    /// Effet produit sur le fil et, à tort, sur les fichiers (un écart que le client doit voir).
    TouchesFiles,
}

/// L'édition annoncée par le double.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MockTurnEdit {
    /// Le double se déclare seul écrivain du fil (essai strict). Sans elle, le client bloque
    /// l'édition comme sur un hôte réel.
    pub exclusive: bool,
    pub reply: TurnEditReply,
}

impl Default for MockTurnEdit {
    fn default() -> Self {
        Self {
            exclusive: true,
            reply: TurnEditReply::Natural,
        }
    }
}

/// Un tour retiré du fil, prêt à être rétabli.
#[derive(Debug, Clone, PartialEq)]
pub struct Undone {
    pub turn: i64,
    pub prompt: String,
    pub entries: Vec<Entry>,
}

/// Un effet produit par le double (comptage des effets, jamais deux pour un appel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEdited {
    pub task_id: String,
    pub undo: bool,
    pub turn: i64,
}

/// La réponse perdue d'une édition appliquée.
pub const TURN_EDIT_LOST: &str = "le harness simulé n'a pas répondu à l'édition du tour";

/// `INSER_MOCK_TURN_EDIT` : absent ou `off`, pas d'édition ; `exclusive` (ou `on`), le double
/// exclusif ; `shared`, servi mais sans exclusivité (comme un hôte réel) ; `lost`, `fail`,
/// `files` : le double exclusif avec cette réponse. Illisible : pas d'édition.
pub fn parse_turn_edit(raw: Option<&str>) -> Option<MockTurnEdit> {
    let exclusive = |reply| Some(MockTurnEdit { exclusive: true, reply });
    match raw.map(str::trim)? {
        "on" | "exclusive" => exclusive(TurnEditReply::Natural),
        "shared" => Some(MockTurnEdit {
            exclusive: false,
            reply: TurnEditReply::Natural,
        }),
        "lost" => exclusive(TurnEditReply::LostAfter),
        "fail" => exclusive(TurnEditReply::FailBefore),
        "files" => exclusive(TurnEditReply::TouchesFiles),
        _ => None,
    }
}

/// `{taskId}` seul : un tour attendu ou une clé ne font pas partie du contrat.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EditCall {
    task_id: String,
}

/// Le message de l'utilisateur qui ouvre un tour.
fn prompt_of(entries: &[Entry], turn: i64) -> Option<String> {
    entries
        .iter()
        .filter(|e| e.role == Role::User && e.turn == Some(turn))
        .flat_map(|e| e.content.iter().filter_map(Block::message_text))
        .find(|t| !t.trim().is_empty())
        .map(str::to_string)
}

impl State {
    /// `turnEditProtocol` de `harness_status`, si l'édition est activée.
    pub(super) fn turn_edit_status(&self, status: &mut Value) {
        if self.turn_edit.is_some() {
            status["turnEditProtocol"] = json!(1);
        }
    }

    /// Les méthodes d'édition servies (inventaire `harness_methods`).
    pub(super) fn turn_edit_methods(&self) -> &'static [&'static str] {
        if self.turn_edit.is_some() {
            &["harness_undo_turn", "harness_redo_turn"]
        } else {
            &[]
        }
    }

    /// Un nouveau tour commence une nouvelle branche : rien n'est plus à rétablir.
    pub(super) fn forget_redo(&mut self, id: &str) {
        self.undone.remove(id);
    }

    fn edit_setup(&self, method: &str, params: &Value) -> R<(MockTurnEdit, String)> {
        let Some(edit) = self.turn_edit.filter(|_| !self.unknown_methods.contains(method)) else {
            return Err(format!("méthode inconnue : {method}"));
        };
        let call: EditCall = parse(params)?;
        let rec = self.task(&call.task_id)?;
        if rec.run.is_some() || rec.view.state != TaskState::Idle {
            return Err("session occupée : l’édition du tour exige une session au repos".into());
        }
        Ok((edit, call.task_id))
    }

    /// Émet la réécriture du fil (`transcriptChanged`).
    fn rewritten(&mut self, id: &str, turn: i64, reverted: bool) {
        self.seq += 1;
        let seq = self.seq;
        let kind = if reverted { "turn.reverted" } else { "turn.restored" };
        self.fact(id, Some(turn), kind, Default::default());
        self.emit(Update::TranscriptChanged {
            task_id: id.into(),
            seq,
            turn: turn.max(0) as u32,
            reverted,
        });
    }

    fn edit_reply(&mut self, edit: MockTurnEdit, id: &str, undo: bool, turn: i64, prompt: String) -> R<Value> {
        self.turn_edits.push(TurnEdited {
            task_id: id.into(),
            undo,
            turn,
        });
        if edit.reply == TurnEditReply::TouchesFiles
            && let Some(rec) = self.tasks.get_mut(id)
        {
            rec.changes.files.pop();
        }
        if edit.reply == TurnEditReply::LostAfter {
            return Err(TURN_EDIT_LOST.into());
        }
        Ok(json!({ "turn": turn, "prompt": prompt }))
    }

    /// `harness_undo_turn`.
    pub(super) fn undo_turn(&mut self, params: &Value) -> R<Value> {
        let (edit, id) = self.edit_setup("harness_undo_turn", params)?;
        let rec = self.task(&id)?;
        let Some(turn) = rec
            .transcript
            .iter()
            .filter(|e| {
                e.role == Role::User
                    && e.content
                        .iter()
                        .any(|b| b.message_text().is_some_and(|t| !t.trim().is_empty()))
            })
            .filter_map(|e| e.turn)
            .max()
        else {
            return Err("aucun tour à annuler".into());
        };
        if edit.reply == TurnEditReply::FailBefore {
            return Err("annulation refusée par le harness simulé".into());
        }
        let prompt = prompt_of(&rec.transcript, turn).unwrap_or_default();
        let Some(rec) = self.tasks.get_mut(&id) else {
            return Err(format!("tâche inconnue : {id}"));
        };
        let (entries, kept): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut rec.transcript)
            .into_iter()
            .partition(|e| e.turn == Some(turn));
        rec.transcript = kept;
        self.undone.entry(id.clone()).or_default().push(Undone {
            turn,
            prompt: prompt.clone(),
            entries,
        });
        self.rewritten(&id, turn, true);
        self.edit_reply(edit, &id, true, turn, prompt)
    }

    /// `harness_redo_turn`.
    pub(super) fn redo_turn(&mut self, params: &Value) -> R<Value> {
        let (edit, id) = self.edit_setup("harness_redo_turn", params)?;
        if self.undone.get(&id).is_none_or(Vec::is_empty) {
            return Err("rien à rétablir".into());
        }
        if edit.reply == TurnEditReply::FailBefore {
            return Err("rétablissement refusé par le harness simulé".into());
        }
        let Some(Undone { turn, prompt, entries }) = self.undone.get_mut(&id).and_then(Vec::pop) else {
            return Err("rien à rétablir".into());
        };
        if let Some(rec) = self.tasks.get_mut(&id) {
            rec.transcript.extend(entries);
            rec.transcript.sort_by_key(|e| e.seq);
        }
        self.rewritten(&id, turn, false);
        self.edit_reply(edit, &id, false, turn, prompt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_de_lancement() {
        assert_eq!(parse_turn_edit(None), None);
        assert_eq!(parse_turn_edit(Some("off")), None);
        assert_eq!(parse_turn_edit(Some("n'importe")), None);
        assert_eq!(parse_turn_edit(Some("exclusive")), Some(MockTurnEdit::default()));
        assert_eq!(parse_turn_edit(Some("shared")).map(|e| e.exclusive), Some(false));
        assert_eq!(
            parse_turn_edit(Some("lost")).map(|e| e.reply),
            Some(TurnEditReply::LostAfter)
        );
    }
}
