//! Les notes gardées d'une session à l'autre (`memoryProtocol`, DEV-INS-311) : des faits que
//! l'utilisateur a écrits ou acceptés, tenus par le Kernel pour les deux harness. inser les montre
//! et transmet ses décisions ; il n'en garde aucune copie sur le disque.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::client::{HarnessClient, HarnessFuture};

/// La méthode sans laquelle ni la page ni la décision dans le fil n'ont de sens.
pub const MEMORY_METHOD: &str = "harness_memory";
/// Le drapeau du Kernel qui donne les notes aux sessions.
pub const MEMORY_FLAG: &str = "memory.notes";

/// Où vaut une note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryScopeName {
    /// Tous les projets de l'utilisateur.
    User,
    /// Un projet, tous ses worktrees compris.
    Project,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryAdd {
    /// Tirée par inser : renvoyée telle quelle, la même note répond.
    pub key: String,
    pub scope: MemoryScopeName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryDecision {
    Approve,
    Refuse,
    Confirm,
}

/// Une décision porte la version lue : un texte changé entre-temps ne s'enregistre pas.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDecide {
    pub id: String,
    pub version: u64,
    pub decision: MemoryDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<MemoryScopeName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryForget {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryResume {
    /// Le chemin d'avant, tel que la liste le donne.
    pub project: String,
    pub folder: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryView {
    /// Le Kernel qui tourne donne les notes ([`MEMORY_FLAG`]).
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Celles de l'utilisateur d'abord, puis les projets par chemin.
    pub scopes: Vec<MemoryScope>,
    /// Les fichiers illisibles : leurs notes ne sont pas données, et rien n'y est écrit.
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryScope {
    pub scope: MemoryScopeName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// `false` : plus rien à ce chemin.
    pub present: bool,
    pub used: u64,
    pub limit: u64,
    pub notes: Vec<MemoryNote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryState {
    Proposed,
    Active,
    /// Pas confirmée depuis 90 jours.
    Stale,
    Suspended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemorySuspended {
    /// Autre chose qu'Orcharness a changé le fichier.
    File,
    /// Un autre dossier occupe le chemin du projet.
    Folder,
    /// Ce disque ne distingue pas un dossier de son remplaçant : redemandé à chaque lancement.
    Launch,
    /// Reprise du chemin que le projet avait avant.
    Moved,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryNote {
    pub id: String,
    pub version: u64,
    pub text: String,
    pub state: MemoryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<MemorySuspended>,
    pub origin: MemoryOrigin,
    pub created_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_ms: Option<i64>,
    /// La fin de validité ; pour une proposition, le jour où elle s'efface.
    pub until_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<MemoryReplaced>,
}

impl std::fmt::Debug for MemoryNote {
    /// Jamais le texte : il ne doit pas finir dans un journal de diagnostic.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryNote").field("id", &self.id).field("version", &self.version).field("state", &self.state).finish_non_exhaustive()
    }
}

/// La note qu'une proposition corrige.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryReplaced {
    pub id: String,
    /// Absent une fois l'ancienne note partie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryOrigin {
    /// `false` : l'utilisateur.
    pub agent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<MemoryRecipient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u32>,
    /// Ce que la session avait reçu de l'extérieur de son projet.
    pub sources: Vec<String>,
    /// `false` : son harness n'en tient pas le compte, une liste vide ne dit alors rien.
    pub sources_known: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRecipient {
    /// `kernel` ou `bash`.
    pub harness: String,
    pub task_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDecided {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<MemoryNote>,
    pub refused: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryForgotten {
    pub forgotten: u32,
    /// Les sessions qui peuvent garder le texte.
    pub sessions: Vec<MemoryRecipient>,
    /// Les fichiers illisibles où une de ces notes peut encore être.
    pub unreadable: u32,
}

impl HarnessClient {
    /// `harness_memory` : toutes les notes, ou celles de l'utilisateur et d'un projet.
    pub fn memory(&self, call: MemoryQuery) -> HarnessFuture<MemoryView> {
        self.typed("harness_memory", encode(&call))
    }
    pub fn add_memory(&self, call: MemoryAdd) -> HarnessFuture<MemoryNote> {
        self.typed("harness_memory_add", encode(&call))
    }
    pub fn decide_memory(&self, call: MemoryDecide) -> HarnessFuture<MemoryDecided> {
        self.typed("harness_memory_decide", encode(&call))
    }
    pub fn forget_memory(&self, call: MemoryForget) -> HarnessFuture<MemoryForgotten> {
        self.typed("harness_memory_forget", encode(&call))
    }
    pub fn resume_memory(&self, call: MemoryResume) -> HarnessFuture<MemoryScope> {
        self.typed("harness_memory_resume", encode(&call))
    }
}

fn encode<T: Serialize>(call: &T) -> Value {
    serde_json::to_value(call).unwrap_or_default()
}
