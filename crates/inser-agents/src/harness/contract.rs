//! Contrat du mode Agents : Orcharness RPC 4 et les anciens paquets RPC 1 et 2.
//!
//! Casse et noms de champs = sérialisation serde réelle du harness : un champ facultatif
//! (`?` en TypeScript) est un `Option` omis à la sérialisation ; un champ « `T | null` » est un
//! `Option` écrit `null`. Ne pas « améliorer » : le daemon parle exactement cette forme.

use inser_core::i18n::tr;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Pour `#[serde(skip_serializing_if = "is_false")]`.
fn is_false(b: &bool) -> bool {
    !*b
}

// ---------- tâches ----------

/// Vie d'une tâche. Une carte en attente ne change pas l'état (il reste `running`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    Starting,
    Running,
    Idle,
    Failed,
    Closed,
}

/// Où agit le modèle : le noyau isolé de termorcharness, ou les outils natifs du moteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Isolation {
    Kernel,
    Native,
    /// Outil Bash du daemon Linux, distinct du noyau Python et des outils natifs du moteur.
    Bash,
}

/// Une tâche telle que la fenêtre la liste (snapshot, retour de `harness_start` / `harness_resume`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub task_id: String,
    pub repo: String,
    /// Vide pour une session relue dont aucun moteur n'est établi.
    pub engine: String,
    /// Le compte Claude utilisé ; absent pour Codex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// L'instance de fournisseur, déduite du moteur et du compte.
    #[serde(default)]
    pub instance: String,
    /// Absent d'un serveur ancien : ne jamais lire son absence comme `kernel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<Isolation>,
    pub state: TaskState,
    #[serde(default)]
    pub error: Option<String>,
}

/// Une session durable. L'instance, le moteur et le compte peuvent avoir changé depuis
/// `task.created`, même si la tâche n'est plus ouverte dans le daemon courant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListing {
    pub task_id: String,
    pub repo: Option<String>,
    pub engine: Option<String>,
    pub instance: Option<String>,
    pub account: Option<String>,
    pub title: Option<String>,
    pub archived: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Combien une tâche peut faire sans carte. inser propose Auto, Plan et Yolo (`full` sur le fil,
/// voir `defaults::PERMISSION_MODES`) ; Ask reste lu dans les sessions et les réglages anciens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionMode {
    Plan,
    Ask,
    Auto,
    Full,
}

impl PermissionMode {
    pub const ALL: [PermissionMode; 4] = [Self::Plan, Self::Ask, Self::Auto, Self::Full];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Full => "full",
        }
    }

    /// Son nom à l'écran, le même pour tous les moteurs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Plan => "Plan",
            Self::Ask => "Ask",
            Self::Auto => "Auto",
            Self::Full => "Yolo",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == s)
    }
}

/// Où travaille une session : un worktree du dépôt, ou le dossier lui-même.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    Worktree,
    Folder,
}

/// Pourquoi une session travaille dans le dossier lui-même ; `missing` : le dossier n'existe plus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FolderReason {
    NoRepository,
    NoCommit,
    InPlace,
    Missing,
}

/// Réponse de `harness_folder_kind`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderKind {
    pub kind: Placement,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FolderReason>,
    /// La copie isolée serait-elle un worktree de coordinateur ? Une absence ne le garantit pas.
    #[serde(default, rename = "workerWorktree", skip_serializing_if = "Option::is_none")]
    pub worker_worktree: Option<bool>,
    /// Un dossier déjà utilisé sur place peut être un dossier simple, sans dépôt ou sans commit.
    #[serde(default, rename = "worktreeRefused", skip_serializing_if = "Option::is_none")]
    pub worktree_refused: Option<FolderReason>,
}

/// Pièce jointe telle que la fenêtre l'envoie : `content` est une URL data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInput {
    pub name: String,
    pub content: String,
}

// ---------- origine d'un message (`messageOriginProtocol` 1, US90) ----------

/// La seule version de l'origine d'un message qu'inser parle.
pub const MESSAGE_ORIGIN_PROTOCOL: u32 = 1;

/// Bornes de l'hôte pour chaque champ, en caractères Unicode (valeurs scalaires).
pub const MESSAGE_ORIGIN_MAX: usize = 64;

/// Qui a envoyé un message, tel que l'hôte le garde avec lui et le rend sur sa ligne utilisateur
/// (`Entry.origin`) : le nom local donné au client MCP dans les réglages, et l'identifiant opaque
/// de sa demande (jamais sa `requestKey`). Envoyé seulement si l'hôte annonce
/// [`MESSAGE_ORIGIN_PROTOCOL`] ; jamais transmis au moteur par l'hôte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageOrigin {
    pub client: String,
    pub request: String,
}

impl MessageOrigin {
    /// Une origine que l'hôte acceptera : deux chaînes de 1 à [`MESSAGE_ORIGIN_MAX`] caractères,
    /// sans caractère de contrôle. `None` sinon : rien n'est inventé ni tronqué.
    pub fn new(client: &str, request: &str) -> Option<Self> {
        let ok = |s: &str| (1..=MESSAGE_ORIGIN_MAX).contains(&s.chars().count()) && !s.chars().any(char::is_control);
        (ok(client) && ok(request)).then(|| Self { client: client.to_string(), request: request.to_string() })
    }

    /// Le nom du client tel que le fil le montre, en texte brut : chaque caractère qui se lirait
    /// mal (contrôle, marque de direction ou de largeur nulle, blanc autre que l'espace, espace
    /// de bord ou doublé) est échappé visiblement (`\u{202E}`), jamais retiré, et la barre
    /// oblique inverse est doublée : deux noms différents ne se montrent jamais pareil.
    /// [`MESSAGE_ORIGIN_MAX`] caractères d'origine au plus (l'hôte n'en rend pas plus).
    /// `None` : nom vide.
    pub fn shown_client(&self) -> Option<String> {
        shown_label(&self.client)
    }

    /// L'identifiant de la demande, montré de même.
    pub fn shown_request(&self) -> Option<String> {
        shown_label(&self.request)
    }
}

/// Caractères invisibles ou qui changent l'ordre, la jonction ou l'aspect du texte voisin :
/// marques de direction, de largeur nulle, de mise en forme, sélecteurs de variante, étiquettes.
fn invisible_mark(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E007F}'
            | '\u{E0100}'..='\u{E01EF}'
    )
}

/// Un caractère qu'on ne verrait pas tel qu'il est : contrôle, marque invisible, blanc autre que
/// l'espace (insécable, fine, de ligne…).
fn ambiguous(c: char) -> bool {
    c.is_control() || invisible_mark(c) || (c.is_whitespace() && c != ' ')
}

fn escaped(c: char) -> String {
    format!("\\u{{{:X}}}", c as u32)
}

/// US90 · la forme visible d'un texte venu d'ailleurs (nom d'un client MCP, charge du journal) :
/// chaque caractère ambigu devient `\u{XXXX}`, rien n'est retiré, le reste est inchangé, la barre
/// oblique inverse comprise (un texte déjà échappé, comme du JSON, la porte sans ambiguïté). Le
/// fil, le chat latéral et le journal des réglages la partagent.
pub fn escape_invisible(raw: &str) -> String {
    raw.chars().map(|c| if ambiguous(c) { escaped(c) } else { c.to_string() }).collect()
}

/// Comme [`escape_invisible`], pour une ligne de JSON déjà écrit : la forme d'échappement du JSON
/// (`\uXXXX`, en paire au-delà du plan de base), pour que le texte montré reste du JSON valide.
pub fn escape_invisible_json(line: &str) -> String {
    let unit = |c: char| c.encode_utf16(&mut [0; 2]).iter().map(|u| format!("\\u{u:04X}")).collect::<String>();
    line.chars().map(|c| if ambiguous(c) { unit(c) } else { c.to_string() }).collect()
}

/// Comme [`escape_invisible`], pour un texte libre : les barres obliques inverses qui précèdent
/// une marque ou un `u{` écrit à la main sont doublées. Un nombre impair de barres devant `u{`
/// est donc toujours une marque, un nombre pair toujours le texte tapé ; un chemin reste tel quel.
pub fn escape_invisible_text(raw: &str) -> String {
    escape_text(raw, |chars, i| ambiguous(chars[i]))
}

/// Comme [`escape_invisible_text`], pour un message entier, proposé par un client et lu avant
/// d'être approuvé : les lignes, les tabulations et les blancs typographiques (« 12 % ») restent,
/// ainsi que les marques qui composent un émoji. Tout autre caractère invisible se voit.
pub fn escape_invisible_message(raw: &str) -> String {
    escape_text(raw, |chars, i| match chars[i] {
        '\n' | '\t' => false,
        '\r' => chars.get(i + 1) != Some(&'\n'),
        '\u{2028}' | '\u{2029}' => true,
        '\u{FE0F}' => {
            let keycap = |c: char| matches!(c, '0'..='9' | '#' | '*') && chars.get(i + 1) == Some(&'\u{20E3}');
            !(i > 0 && (symbol(chars[i - 1]) || keycap(chars[i - 1])))
        }
        '\u{200D}' => {
            let before = if i > 1 && chars[i - 1] == '\u{FE0F}' { i - 2 } else { i.wrapping_sub(1) };
            !(chars.get(before).is_some_and(|&c| joined(c)) && chars.get(i + 1).is_some_and(|&c| joined(c)))
        }
        c => c.is_control() || invisible_mark(c),
    })
}

/// Un symbole que la marque de présentation émoji peut suivre.
fn symbol(c: char) -> bool {
    matches!(c, '©' | '®' | '‼' | '⁉' | '™' | 'ℹ' | '〰' | '〽' | '㊗' | '㊙' | '\u{2190}'..='\u{2BFF}' | '\u{1F000}'..='\u{1FAFF}')
}

/// Un émoji qui entre dans une séquence jointe (famille, métier, drapeau, cœur…).
fn joined(c: char) -> bool {
    matches!(c, '↔' | '↕' | '⬛' | '\u{2600}'..='\u{27BF}' | '\u{1F000}'..='\u{1FAFF}')
}

fn escape_text(raw: &str, mark: impl Fn(&[char], usize) -> bool) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut slashes = 0;
    for (i, &c) in chars.iter().enumerate() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        let marked = mark(&chars, i);
        let doubled = marked || (c == 'u' && chars.get(i + 1) == Some(&'{'));
        out.extend(std::iter::repeat_n('\\', if doubled { slashes * 2 } else { slashes }));
        slashes = 0;
        if marked { out.push_str(&escaped(c)) } else { out.push(c) }
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out
}

/// Le texte brut d'un nom ou d'une demande : barre oblique inverse doublée (un `\u{202E}` écrit à
/// la main ne se confond pas avec la marque), espaces de bord ou doublés échappés, puis
/// [`escape_invisible`].
pub fn shown_label(raw: &str) -> Option<String> {
    let count = raw.chars().count();
    let kept: Vec<char> = raw.chars().take(if count > MESSAGE_ORIGIN_MAX { MESSAGE_ORIGIN_MAX - 1 } else { count }).collect();
    let mut out = String::new();
    for (i, &c) in kept.iter().enumerate() {
        let edge_or_double = c == ' ' && (i == 0 || i + 1 == kept.len() || kept[i - 1] == ' ');
        match c {
            '\\' => out.push_str("\\\\"),
            ' ' if edge_or_double => out.push_str(&escaped(c)),
            _ => out.push_str(&escape_invisible(c.encode_utf8(&mut [0; 4]))),
        }
    }
    if count > MESSAGE_ORIGIN_MAX {
        out.push('…');
    }
    (!out.is_empty()).then_some(out)
}

/// Champs d'un tour, aplatis dans `harness_start`, `harness_send` et `harness_resume`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnFields {
    /// Non vide, sauf si des pièces jointes suffisent ; 64 Kio au plus.
    pub consigne: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<String>,
    /// Change le mode à partir de ce tour (`task.mode_changed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    /// Qui a envoyé ce message (`messageOriginProtocol` 1) ; absent : l'utilisateur, ou un hôte
    /// qui ne l'annonce pas (la requête est alors celle d'avant US90).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
    /// Une personne peut répondre aux cartes de ce tour : il part de la fenêtre (`Some(true)`).
    /// Absent : personne ne le dit (client MCP, tour sans fenêtre), et le harness garde la carte
    /// de Docker au lieu de laisser le classifieur du moteur trancher. Un harness plus ancien
    /// ignore le champ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attended: Option<bool>,
}

/// Paramètres de `harness_start`. `task_id` : `desk-…` (voir [`super::client::is_task_id`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartCall {
    pub consigne: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<String>,
    pub task_id: String,
    /// Chemin absolu d'un dossier existant.
    pub repo: String,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// L'emporte sur `account`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub placement: Placement,
    pub permission_mode: PermissionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_digest: Option<String>,
    /// Voir [`TurnFields::origin`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
    /// Voir [`TurnFields::attended`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attended: Option<bool>,
}

/// L’hôte confronte le tour physique et les deux coordonnées de `task.created`
/// à son journal avant de changer de conversation fournisseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreshContextGuard {
    pub expected_turn: u32,
    pub expected_created: i64,
    pub expected_created_ms: i64,
}

/// Paramètres de `harness_send` : un nouveau tour sur une tâche ouverte.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendCall {
    #[serde(flatten)]
    pub turn: TurnFields,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// Le dernier tour lu (0 : aucun), avec une clé : s'il y en a un autre, l'hôte refuse. Seulement
    /// si `harness_status` annonce `sendAdmissionProtocol` 1, un hôte plus ancien l'ignorerait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_turn: Option<u32>,
    pub task_id: String,
    /// Le moteur de ce message (`SendEngine`) : la session ouverte en change entre deux tours,
    /// et `model`, `effort`, `fast` sont alors ceux du nouveau moteur. Seulement si
    /// `harness_status` annonce `engineSwitchProtocol` ≥ 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Le compte et l'instance du nouveau moteur, seulement avec `engine` ; absents : ceux que la
    /// tâche a eus sur ce moteur, sinon ses défauts (le harness les résout).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

/// Paramètres de `harness_resume` : rouvre une tâche fermée (ou échouée) avec un nouveau tour.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeCall {
    #[serde(flatten)]
    pub turn: TurnFields,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// Comme pour [`SendCall::expected_turn`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_turn: Option<u32>,
    pub task_id: String,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<bool>,
}

/// Paramètres de `harness_interrupt`, `harness_stop`, `harness_close`, `harness_transcript`…
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCall {
    pub task_id: String,
}

impl TaskCall {
    pub fn new(task_id: impl Into<String>) -> Self {
        Self { task_id: task_id.into() }
    }
}

/// `harness_fork_task` : `checkpoint` = un tour, `base`, ou l'empreinte d'un commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkCall {
    pub task_id: String,
    pub checkpoint: String,
    pub fork_id: String,
}

/// Une tâche partie d'un checkpoint d'une autre, fermée jusqu'à son premier message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkView {
    pub task_id: String,
    /// La tâche d'origine.
    pub source: String,
    pub checkpoint: String,
    /// Le tour que ce checkpoint clôt, 0 pour le départ ; `None` pour une restauration.
    #[serde(default)]
    pub turn: Option<i64>,
    pub repo: String,
    pub worktree: bool,
}

// ---------- transcript ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Tool,
    System,
}

/// Qui a lancé un outil : le noyau de termorcharness, ou le moteur lui-même.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Executor {
    Harness,
    Engine,
}

/// Message explicitement adressé à l'utilisateur par le noyau (`termorcharness.say`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    Progress,
    Final,
}

/// Image montrée au modèle par un outil : jamais ses octets, seulement son sha256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageRef {
    pub sha256: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Où le harness l'a gardée, sur sa machine ; absent avant orcharness 0.6.8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Statuts connus d'un `tool_result` (le harness porte une chaîne libre : `Block::ToolResult.status`).
pub mod tool_status {
    pub const OK: &str = "ok";
    pub const ERROR: &str = "error";
    pub const INTERRUPTED: &str = "interrupted";
    pub const TIMED_OUT: &str = "timed_out";
    pub const CRASHED: &str = "crashed";
    pub const MEMORY_LIMIT: &str = "memory_limit";
    pub const CPU_LIMIT: &str = "cpu_limit";
    pub const DENIED: &str = "denied";
    pub const NO_RESULT: &str = "no_result";
}

/// Bloc d'une entrée, discriminé par `type` (snake_case) ; champs en camelCase.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Block {
    Text {
        text: String,
    },
    /// Le plan Markdown final de Codex ou Claude, après des deltas de texte.
    Plan {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolUse {
        id: String,
        /// `run_code` pour le noyau ; un nom d'outil natif sinon.
        name: String,
        /// Pour `run_code` : `{ code: string }`.
        #[serde(default)]
        input: Value,
        executor: Executor,
    },
    ToolResult {
        tool_use_id: String,
        /// Voir [`tool_status`].
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        images: Option<Vec<ImageRef>>,
    },
    /// `kind` : le type d'événement du journal d'origine (`turn.failed`, `task.closed`…).
    Notice {
        kind: String,
        text: String,
    },
    /// Une étape d'un sous-agent : `started`, `cell`, `output`, `message`, `finished`.
    Agent {
        agent_id: String,
        step: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        engine: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ok: Option<bool>,
    },
}

impl Block {
    pub fn text(text: impl Into<String>) -> Self {
        Block::Text { text: text.into() }
    }

    /// Le texte adressé à l'utilisateur, sans les raisonnements ni les sorties d'outil.
    pub fn message_text(&self) -> Option<&str> {
        match self {
            Block::Text { text } | Block::Plan { text } => Some(text),
            _ => None,
        }
    }
}

/// Une ligne du transcript, projetée d'un événement du journal dont elle porte le `seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Format du transcript (1).
    #[serde(default = "one")]
    pub v: u32,
    pub seq: i64,
    pub ts_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<i64>,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MessageKind>,
    #[serde(default)]
    pub content: Vec<Block>,
    /// Sur une ligne utilisateur : qui a envoyé ce message, porté par l'événement qui la produit
    /// (`messageOriginProtocol` 1). Absent pour un message de l'utilisateur, un tour automatique
    /// ou un hôte plus ancien.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
}

impl Entry {
    pub fn is_turn_interruption(&self) -> bool {
        self.role == Role::System && matches!(&self.content[..], [Block::Notice { kind, .. }] if kind == "turn.interrupted")
    }
}

fn one() -> u32 {
    1
}

// ---------- cartes d'approbation ----------

/// Nature d'une demande : outil du moteur, appel `termorcharness.*`, ou confiance dans un projet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    Tool,
    HostCall,
    Trust,
}

/// Appel de service sous une identité sans valeur dans le coffre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretRequest {
    pub identity: String,
    pub hosts: Vec<String>,
}

/// Carte d'approbation montrée à l'humain ; `input` est déjà expurgé. Id `card-N`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,
    pub task_id: String,
    pub turn: i64,
    pub kind: RequestKind,
    /// `run_code`, `fs.write`, `mcp.call`…
    pub name: String,
    /// Une ligne lisible.
    pub summary: String,
    #[serde(default)]
    pub input: Value,
    /// Si une réponse peut couvrir la même demande au-delà de cette carte.
    pub groupable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_request: Option<SecretRequest>,
    /// Session à droits par dossier : celui où la demande écrit. L'accord doit le nommer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<Box<super::roots::CardRoot>>,
}

/// Décision envoyée par la fenêtre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnswerDecision {
    Allow,
    Deny,
}

/// Portée d'une réponse : cette carte, le reste du tour, ou toute la tâche.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Once,
    Turn,
    Task,
}

/// Paramètres de `harness_answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerCall {
    pub card_id: String,
    pub decision: AnswerDecision,
    pub scope: Scope,
    /// Le dossier montré sur la carte ([`Card::root`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
}

/// Seule la modification proposée nous intéresse. Le reste de `harness_card_payload`
/// (arguments complets, règles de projet) n'est jamais conservé par le client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum CardWriteDiff {
    Text { diff: String, truncated: bool },
    Binary,
    Unavailable { truncated: bool },
}

/// Le moteur compte les caractères Unicode du texte reçu, espaces compris.
pub const DENIAL_NOTE_LIMIT: usize = 2_000;

pub fn valid_denial_note(note: &str) -> bool {
    !note.trim().is_empty() && note.chars().take(DENIAL_NOTE_LIMIT + 1).count() <= DENIAL_NOTE_LIMIT
}

// ---------- proposition de plan (`planDecisionProtocol` 1) ----------

/// La note d'une révision : en octets UTF-8, comme le Kernel la mesure.
pub const PLAN_NOTE_LIMIT: usize = 4_096;

/// Une note de révision vérifiée : 1 à 4 096 octets UTF-8, sans caractère nul.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PlanNote(String);

impl PlanNote {
    /// `Ok(None)` : rien à transmettre (vide ou blanc). La note part telle quelle.
    pub fn parse(text: &str) -> Result<Option<Self>, String> {
        if text.contains('\0') {
            return Err(tr("The note can’t contain a null character.", "La note ne peut pas contenir de caractère nul.").into());
        }
        if text.len() > PLAN_NOTE_LIMIT {
            return Err(tr("The note is limited to 4,096 bytes.", "La note est limitée à 4 096 octets.").into());
        }
        Ok((!text.trim().is_empty()).then(|| Self(text.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PlanNote {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text)?.ok_or_else(|| tr("The note is empty.", "La note est vide.").into())
    }
}

impl From<PlanNote> for String {
    fn from(note: PlanNote) -> String {
        note.0
    }
}

/// Les deux décisions, exclusives : l'approbation passe en Auto sans note, la révision reste
/// en Plan et peut porter une note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanDecision {
    Approve,
    KeepPlanning { note: Option<PlanNote> },
}

impl PlanDecision {
    pub fn kind(&self) -> PlanDecisionKind {
        match self {
            Self::Approve => PlanDecisionKind::Approve,
            Self::KeepPlanning { .. } => PlanDecisionKind::KeepPlanning,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanDecisionKind {
    Approve,
    KeepPlanning,
}

/// Le seul mode qu'une approbation nomme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanApprovalMode {
    Auto,
}

/// Paramètres de `harness_plan_decide`, construits par [`ProposedPlanDecisionCall::new`] : la
/// forme lue ([`ProposedPlanDecisionCall::check`]) refuse une clé de plus ou un mélange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposedPlanDecisionCall {
    pub task_id: String,
    pub plan_id: String,
    pub decision: PlanDecisionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PlanApprovalMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<PlanNote>,
    /// `dormantDecisionProtocol` : quelqu'un répond aux cartes du tour qui suit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attended: Option<bool>,
}

impl ProposedPlanDecisionCall {
    pub fn new(task_id: impl Into<String>, plan_id: impl Into<String>, decision: PlanDecision) -> Self {
        let (task_id, plan_id) = (task_id.into(), plan_id.into());
        match decision {
            PlanDecision::Approve => {
                Self { task_id, plan_id, decision: PlanDecisionKind::Approve, mode: Some(PlanApprovalMode::Auto), note: None, attended: None }
            }
            PlanDecision::KeepPlanning { note } => Self { task_id, plan_id, decision: PlanDecisionKind::KeepPlanning, mode: None, note, attended: None },
        }
    }

    /// `approve` impose `mode: auto` sans note ; `keep_planning` n'a jamais de mode.
    pub fn check(&self) -> Result<PlanDecision, String> {
        if !valid_plan_id(&self.plan_id) {
            return Err("planId invalide".into());
        }
        match (self.decision, self.mode, &self.note) {
            (PlanDecisionKind::Approve, Some(PlanApprovalMode::Auto), None) => Ok(PlanDecision::Approve),
            (PlanDecisionKind::KeepPlanning, None, note) => Ok(PlanDecision::KeepPlanning { note: note.clone() }),
            (PlanDecisionKind::Approve, ..) => Err("approve exige mode=auto et aucune note".into()),
            (PlanDecisionKind::KeepPlanning, ..) => Err("keep_planning n'accepte pas de mode".into()),
        }
    }
}

/// `plan-` suivi de 64 chiffres hexadécimaux en minuscules.
pub fn valid_plan_id(id: &str) -> bool {
    id.strip_prefix("plan-").is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

// Le protocole 1 ne rend pas un reçu d’exécution. Ces textes, confirmés par le journal
// Kernel, ne servent qu’à rapprocher le tour suivant. Ils ne sont jamais envoyés par Inser.
pub(crate) const PLAN_APPROVAL: &str =
    "The operator approved the following plan. Implement it now within the session's permissions.\n\n";
pub(crate) const PLAN_FEEDBACK: &str = "Continue planning and consider this operator feedback:\n";
pub(crate) const PREVIOUS_PLAN: &str = "\n\nPrevious proposal:\n";
pub(crate) const EMPTY_FEEDBACK: &str = "Continue refining the proposed plan.";

/// Une version exacte de plan, lue d'un événement `plan.proposed` du journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedPlan {
    pub task_id: String,
    pub turn: i64,
    pub seq: i64,
    pub plan_id: String,
    pub text: String,
    pub engine: String,
    /// Le checkpoint que la fin du tour doit porter exactement.
    pub revision: String,
}

impl ProposedPlan {
    /// `None` : pas une proposition, ou illisible (tour absent, charge coupée ou incomplète).
    pub fn from_event(event: &super::client::JournalEvent) -> Option<Self> {
        if event.kind != "plan.proposed" {
            return None;
        }
        let turn = event.turn?;
        let text = |key: &str| event.payload.get(key).and_then(Value::as_str).map(str::to_string);
        let plan_id = text("planId").filter(|id| valid_plan_id(id))?;
        let body = text("text").filter(|t| !t.trim().is_empty())?;
        let revision = text("revision").filter(|r| !r.is_empty())?;
        Some(Self { task_id: event.task_id.clone(), turn, seq: event.seq, plan_id, text: body, engine: text("engine")?, revision })
    }
}

// ---------- questions interactives ----------

/// Une question du moteur demande une précision. Aucune réponse ne donne une autorisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRequest {
    pub id: String,
    pub task_id: String,
    pub turn: u32,
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub multi_select: bool,
    pub options: Vec<QuestionOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

/// Libellés choisis ou texte libre, par identifiant de question. Une table vide passe la demande.
pub type QuestionAnswers = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerQuestion {
    pub question_id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: QuestionAnswers,
    /// `dormantDecisionProtocol` : la session qui l'a posée. Fermée depuis, elle se rouvre avec
    /// la réponse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attended: Option<bool>,
}

impl QuestionRequest {
    /// Les contraintes de `UiApprover::answer_question` : une réponse partielle est valide.
    pub fn validate_answers(&self, answers: &QuestionAnswers) -> Result<(), String> {
        for (id, values) in answers {
            let question = self.questions.iter().find(|q| q.id == *id).ok_or(tr("Unknown question.", "Question inconnue."))?;
            let max = if question.multi_select { 4 } else { 1 };
            if !(1..=max).contains(&values.len()) {
                return Err(if question.multi_select {
                    tr("Choose one to four answers per question.", "Choisis une à quatre réponses par question.").into()
                } else {
                    tr("Choose one answer per question.", "Choisis une seule réponse par question.").into()
                });
            }
            if values.iter().any(|value| value.chars().nth(2_000).is_some()) {
                return Err(tr("Limit each answer to 2,000 characters.", "Limite chaque réponse à 2 000 caractères.").into());
            }
        }
        Ok(())
    }
}

// ---------- événements poussés ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeltaKind {
    Text,
    Reasoning,
}

/// Ce que le serveur pousse à un client abonné, discriminé par `type` (camelCase).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Update {
    Entries { task_id: String, seq: i64, entries: Vec<Entry> },
    Delta { task_id: String, kind: DeltaKind, text: String },
    Status { task_id: String, state: TaskState, #[serde(default)] error: Option<String> },
    Card { card: Card },
    PoolChanged { task_id: String, seq: i64 },
    CardClosed { task_id: String, card_id: String },
    Question { question: QuestionRequest },
    QuestionClosed { task_id: String, question_id: String },
    SessionMetadataChanged {
        task_id: String,
        seq: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
    },
    TranscriptChanged { task_id: String, seq: i64, turn: u32, reverted: bool },
}

/// Réponse de `subscribe` : les tâches et les demandes encore en attente.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub tasks: Vec<TaskView>,
    #[serde(default)]
    pub cards: Vec<Card>,
    #[serde(default)]
    pub questions: Vec<QuestionRequest>,
}

// ---------- changements ----------

/// Genre d'une ligne de diff : ` `, `+` ou `-`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiffKind {
    #[serde(rename = " ")]
    Context,
    #[serde(rename = "+")]
    Add,
    #[serde(rename = "-")]
    Del,
}

/// Une ligne de diff. Un saut de numérotation sépare deux hunks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffLine {
    /// Numéro avant / après ; `None` du côté où la ligne n'existe pas.
    pub a: Option<i64>,
    pub b: Option<i64>,
    pub kind: DiffKind,
    pub text: String,
}

/// Statut d'un fichier changé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileStatus {
    A,
    M,
    D,
    R,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    #[serde(default, rename = "oldPath", skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub add: u32,
    pub del: u32,
    pub binary: bool,
    #[serde(default)]
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangesState {
    Ready,
    Starting,
    FolderMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryState {
    Before,
    After,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyRecovery {
    pub state: RecoveryState,
    pub reason: String,
    pub action: String,
    #[serde(default)]
    pub checkpoint: Option<String>,
}

/// Diff entre le commit de base et le dernier checkpoint de la tâche (`harness_changes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Changes {
    pub state: ChangesState,
    pub repo: String,
    pub base: String,
    /// `None` avant le premier checkpoint.
    #[serde(default)]
    pub checkpoint: Option<String>,
    /// Dernier checkpoint appliqué au dépôt.
    #[serde(default)]
    pub applied: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_recovery: Option<ApplyRecovery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly_recovery: Option<ApplyRecovery>,
    #[serde(default)]
    pub files: Vec<FileChange>,
    #[serde(default)]
    pub truncated: bool,
    /// Session à droits par dossier : les dossiers supplémentaires. Le reste est au projet seul.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<super::roots::RootChanges>>,
}

/// Tours visibles encore consultables sur ce daemon Bash. Le plus récent peut
/// manquer dans la liste si son relevé a échoué ou s’il a été évincé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnChangesIndex {
    pub created: u64,
    pub created_ms: u64,
    pub available: Vec<u32>,
    pub latest: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<TurnRetentionState>,
}

impl TurnChangesIndex {
    pub(crate) fn valid(&self) -> bool {
        self.created > 0 && self.created_ms > 0 && self.latest != Some(0)
            && self.available.len() <= 20
            && self.available.windows(2).all(|pair| pair[0] < pair[1])
            && self.available.iter().all(|n| *n > 0 && Some(*n) <= self.latest)
            && self.retention.as_ref().is_none_or(|r| r.revision > 0 && r.retained.len() <= 2
                && r.retained.len() <= r.revision as usize
                && r.retained.windows(2).all(|pair| pair[0] < pair[1])
                && r.retained.iter().all(|n| self.contains(*n)))
    }

    pub fn contains(&self, n: u32) -> bool {
        self.available.binary_search(&n).is_ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRetentionState {
    pub revision: u32,
    pub retained: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRetentionCall {
    pub task_id: String,
    pub turn: u32,
    pub created: u64,
    pub created_ms: u64,
    pub expected_revision: u32,
    pub retain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRetentionReceipt {
    pub task_id: String,
    pub turn: u32,
    pub created: u64,
    pub created_ms: u64,
    pub revision: u32,
    pub retained: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnChangesCall {
    pub task_id: String,
    pub turn: u32,
    pub created: u64,
    pub created_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnChanges {
    pub task_id: String,
    pub turn: u32,
    pub created: u64,
    pub created_ms: u64,
    pub repo: String,
    pub files: Vec<FileChange>,
    pub omitted: u32,
}

/// Copie liée dont le Kernel vient de vérifier le dossier et l’administration Git.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeProof {
    pub task_id: String,
    pub created: i64,
    pub created_ms: i64,
    pub generation: i64,
    pub origin: String,
    pub folder: String,
    pub admin_dir: String,
    pub identity: String,
}

/// N’envoie que l’identité vérifiée de la copie. Le Kernel résout le chemin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorktreeReader {
    pub task_id: String,
    pub created: i64,
    pub generation: i64,
    pub identity: String,
}

impl From<&WorktreeProof> for WorktreeReader {
    fn from(p: &WorktreeProof) -> Self {
        Self { task_id: p.task_id.clone(), created: p.created, generation: p.generation, identity: p.identity.clone() }
    }
}

/// Un champ présent à `null` se lit `Some("")` (distinct d'un champ absent, `None` par défaut).
fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?.unwrap_or_default()))
}

/// L’historique Bash est propre au moteur et au mode de reprise annoncé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationHistoryEngine {
    pub engine: String,
    pub conversation: String,
}

fn conversation_engines<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<ConversationHistoryEngine>, D::Error> {
    // Une capacité optionnelle mal formée ne doit pas rendre le statut entier illisible.
    let rows = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(rows).unwrap_or_default())
}

/// Protocoles du tour courant. Aucune valeur par défaut ne donne une capacité.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProtocols {
    /// Masquage des identifiants de l’hôte dans les sorties. Aucun état inféré depuis la fenêtre.
    #[serde(default, deserialize_with = "host_mask", skip_serializing_if = "Option::is_none")]
    pub host_identity_masked: Option<bool>,
    /// La méthode dédiée `harness_send_fresh` démarre une nouvelle conversation sans reprise.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub fresh_context_protocol: Option<u32>,
    /// Vérification de la création et du départ du tour par l'hôte au moment de l'arrêt.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub stop_turn_protocol: Option<u32>,
    /// Bash peut attester le dossier d’une session à l’ouverture manuelle d’un terminal local.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub verified_session_folder_protocol: Option<u32>,
    /// Les deux états visibles entourant un tour achevé sous Bash.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub turn_changes_protocol: Option<u32>,
    /// La mesure du tour ne vaut jamais consentement à sa conservation.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub turn_retention_protocol: Option<u32>,
    /// Le daemon Bash vérifie lui-même le dossier d'origine à chaque lecture.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub task_files_protocol: Option<u32>,
    /// Édition de la conversation seule, indépendante du retour de fichiers du Kernel.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub conversation_history_protocol: Option<u32>,
    /// Variante de conversation dans le même dossier attesté. Bash uniquement.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub conversation_fork_protocol: Option<u32>,
    #[serde(default, deserialize_with = "conversation_engines", skip_serializing_if = "Vec::is_empty")]
    pub conversation_history_engines: Vec<ConversationHistoryEngine>,
    /// `harness_rewrite_text` : un court texte réécrit par un modèle, hors de toute session.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub rewrite_text_protocol: Option<u32>,
    /// `1` : le harness donne à ses sessions les notes gardées par le Kernel ([`super::memory`]).
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub memory_protocol: Option<u32>,
    /// `1` : les sessions chargent les extensions du Kernel ([`super::extensions`]).
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub extensions_protocol: Option<u32>,
    /// `1` : les sessions lancent aussi les hooks que l'utilisateur autorise. Un Bash qui ne l'annonce pas n'en
    /// lance aucun.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub extension_hooks_protocol: Option<u32>,
    /// `1` : le moteur applique les règles de l'organisation de sa machine ([`super::policy`]). Absent :
    /// il les ignore, et rien ne part vers lui sur une machine qui en a.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub policy_protocol: Option<u32>,
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub policy_state: Option<super::policy::PolicyState>,
    /// SHA-256 du fichier que ce moteur a lu à son démarrage.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub policy_digest: Option<String>,
    /// `1` : le moteur sert son journal d'audit.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub audit_protocol: Option<u32>,
    /// `1` : `harness_start` accepte `offline`, une session sans aucune sortie que son modèle.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub offline_session_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steering_engines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_decision_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_edit_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_interrupt_protocol: Option<u32>,
    /// US54 · l'hôte garantit la libération d'une copie (aperçu lié à l'effet, revérification
    /// exclusive, conservation au moindre écart, reçu). Nom provisoire (AMONT-4), lu seulement par
    /// `review::actions::release::release_guaranteed` : le renommer ici suffit. Aucun Kernel publié
    /// (0.6.1, 0.6.8) ne l'annonce, même s'il déclare les deux méthodes dans `server_methods`.
    /// Une valeur qui n'est pas un entier `u32` (booléen, texte, `1.0`, négatif, `null`…) se lit
    /// comme une absence d'annonce, sans rendre le statut entier illisible.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub worktree_release_protocol: Option<u32>,
    /// US90 · l'hôte garde l'origine d'un message (`origin` des quatre méthodes) et la rend sur
    /// sa ligne utilisateur. Absent de 0.6.1, de 0.6.8 et de Bash, qui ignoreraient le champ sans
    /// rien dire : inser ne l'envoie alors jamais. Toute valeur autre qu'un entier vaut absence.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub message_origin_protocol: Option<u32>,
    /// `1` : `harness_send` et `harness_resume` n'admettent qu'une fois un `idempotencyKey`
    /// (Kernel 0.6.1 et 0.6.8). Sans lui, un relais n'est pas confirmé dans le fil existant
    /// (US51) : rien ne garantit un seul envoi après une réponse perdue. Lu comme l'annonce de
    /// libération : toute autre valeur qu'un entier vaut absence.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub idempotency_protocol: Option<u32>,
    /// `1` : une clé de `harness_start` couvre la création et le premier tour.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub start_admission_protocol: Option<u32>,
    /// `1` : un message peut nommer le dernier tour lu (`expectedTurn`), et
    /// `harness_send_admission` dit ensuite ce que sa clé est devenue.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub send_admission_protocol: Option<u32>,
    /// `1` : le champ `goal` de `harness_start` fixe les bornes avant le premier tour.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub start_goal_protocol: Option<u32>,
    /// `1` : une commande de carte peut exiger l’objectif relu juste avant son envoi.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub goal_identity_protocol: Option<u32>,
    /// `1` : `harness_undo_turn` et `harness_redo_turn` nomment le tour vu, disent ce que
    /// deviennent les fichiers et portent une clé ; `harness_turn_history` relit le reçu.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub turn_history_protocol: Option<u32>,
    /// `1` : l’hôte vérifie toutes les pièces du message par session et numéro de tour.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub turn_attachments_protocol: Option<u32>,
    /// `1` : `harness_fork_task` part d'un message sous un `variantId`.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub variant_fork_protocol: Option<u32>,
    /// `1` : un plan se décide et une question se répond sur une session fermée, que le harness
    /// rouvre ; `harness_question_left` lit celle qu'un arrêt a laissée.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub dormant_decision_protocol: Option<u32>,
    /// `1` : `harness_delete` nomme toutes les copies laissées et prend les deux abandons (Bash).
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub kept_copies_protocol: Option<u32>,
    /// Bash local vérifie une copie de session et la crée par une méthode distincte.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub managed_worktree_protocol: Option<u32>,
    /// La reprise d'une copie libérée requiert son reçu, la même création
    /// et un nouvel envoi humain. Un Bash antérieur ne doit pas voir cet envoi.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub managed_resume_protocol: Option<u32>,
    /// `1` : `harness_start` peut reprendre une conversation du CLI (`nativeImport`), pour les
    /// fournisseurs que l'hôte dit reprenables.
    #[serde(default, deserialize_with = "lenient_protocol", skip_serializing_if = "Option::is_none")]
    pub native_import_protocol: Option<u32>,
    #[serde(default, deserialize_with = "super::native_import::providers", skip_serializing_if = "Vec::is_empty")]
    pub native_import_providers: Vec<super::native_import::NativeImportProvider>,
}

/// Une annonce mal formée vaut absence, sans rendre le statut entier illisible.
fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

fn host_mask<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Answer {
        Known(bool),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Answer::deserialize(d)? {
        Answer::Known(masked) => Some(masked),
        Answer::Other(_) => None,
    })
}

/// Une version de protocole facultative : seul un entier JSON littéral tenant dans un `u32`
/// compte, toute autre valeur vaut absence. Réservé aux annonces ajoutées après les autres
/// (libération, US54 ; origine d'un message, US90 ; idempotence, US51). Lu sans `Value` : avec la
/// fonctionnalité `raw_value` de serde_json, `Value` prend l'objet
/// `{"$serde_json::private::RawValue":"1"}` pour l'entier 1.
fn lenient_protocol<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    d.deserialize_any(LiteralProtocol)
}

/// N'accepte que `visit_u64` et `visit_i64` positif ; ignore le reste en entier (`IgnoredAny`).
struct LiteralProtocol;

impl<'de> serde::de::Visitor<'de> for LiteralProtocol {
    type Value = Option<u32>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a protocol version, or anything else as no announcement")
    }

    fn visit_u64<E: serde::de::Error>(self, n: u64) -> Result<Option<u32>, E> {
        Ok(u32::try_from(n).ok())
    }

    fn visit_i64<E: serde::de::Error>(self, n: i64) -> Result<Option<u32>, E> {
        Ok(u32::try_from(n).ok())
    }

    fn visit_i128<E: serde::de::Error>(self, _: i128) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_u128<E: serde::de::Error>(self, _: u128) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_bytes<E: serde::de::Error>(self, _: &[u8]) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<Option<u32>, E> {
        Ok(None)
    }

    fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Option<u32>, D::Error> {
        serde::de::IgnoredAny::deserialize(d).map(|_| None)
    }

    fn visit_newtype_struct<D: serde::Deserializer<'de>>(self, d: D) -> Result<Option<u32>, D::Error> {
        serde::de::IgnoredAny::deserialize(d).map(|_| None)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<Option<u32>, A::Error> {
        serde::de::IgnoredAny.visit_seq(seq).map(|_| None)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Option<u32>, A::Error> {
        serde::de::IgnoredAny.visit_map(map).map(|_| None)
    }

    fn visit_enum<A: serde::de::EnumAccess<'de>>(self, data: A) -> Result<Option<u32>, A::Error> {
        serde::de::IgnoredAny.visit_enum(data).map(|_| None)
    }
}

impl SessionProtocols {
    pub(crate) fn from_status(status: &HarnessStatus) -> Self {
        if !status.available || status.rpc_protocol != Some(4) {
            return Self::default();
        }
        let announced = &status.session_protocols;
        if status.is_bash() {
            // Une à une : ce que Bash sert comme le Kernel et qu'inser sait lui demander
            // (`client::BASH_ANNOUNCED`). Un Bash plus ancien n'annonce rien de tout cela.
            let release = (announced.managed_worktree_protocol == Some(1)
                && announced.worktree_release_protocol == Some(1)
                && announced.managed_resume_protocol == Some(1)).then_some(1);
            return Self {
                host_identity_masked: announced.host_identity_masked,
                verified_session_folder_protocol: announced.verified_session_folder_protocol,
                turn_changes_protocol: announced.turn_changes_protocol,
                turn_retention_protocol: announced.turn_retention_protocol,
                task_files_protocol: announced.task_files_protocol,
                turn_attachments_protocol: announced.turn_attachments_protocol,
                conversation_history_protocol: announced.conversation_history_protocol,
                conversation_fork_protocol: announced.conversation_fork_protocol,
                conversation_history_engines: announced.conversation_history_engines.clone(),
                rewrite_text_protocol: announced.rewrite_text_protocol,
                offline_session_protocol: announced.offline_session_protocol,
                memory_protocol: announced.memory_protocol,
                extensions_protocol: announced.extensions_protocol,
                extension_hooks_protocol: announced.extension_hooks_protocol,
                policy_protocol: announced.policy_protocol,
                policy_state: announced.policy_state,
                policy_digest: announced.policy_digest.clone(),
                audit_protocol: announced.audit_protocol,
                steer_protocol: announced.steer_protocol,
                fresh_context_protocol: announced.fresh_context_protocol,
                stop_turn_protocol: announced.stop_turn_protocol,
                send_admission_protocol: announced.send_admission_protocol,
                steering_engines: announced.steering_engines.clone(),
                agent_interrupt_protocol: announced.agent_interrupt_protocol,
                kept_copies_protocol: announced.kept_copies_protocol,
                managed_worktree_protocol: announced.managed_worktree_protocol,
                managed_resume_protocol: release,
                worktree_release_protocol: release,
                native_import_protocol: announced.native_import_protocol,
                native_import_providers: announced.native_import_providers.clone(),
                ..Self::default()
            };
        }
        Self {
            verified_session_folder_protocol: None, turn_changes_protocol: None, turn_retention_protocol: None, task_files_protocol: None,
            managed_worktree_protocol: None,
            managed_resume_protocol: None,
            conversation_history_protocol: None, conversation_fork_protocol: None,
            conversation_history_engines: Vec::new(), ..announced.clone()
        }
    }
}

/// `harness_rewrite_text` (`rewriteTextProtocol` 1) : `text` réécrit selon `instructions`, sans
/// outil, projet ni session. Rien n'en est gardé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteText {
    /// `claude` ou `codex`, chez Bash aussi.
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub instructions: String,
    pub text: String,
}

/// Ce que le harness prend, en octets UTF-8.
pub const REWRITE_INSTRUCTIONS_MAX: usize = 16_384;
pub const REWRITE_TEXT_MAX: usize = 32_768;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RewrittenText { pub text: String }

/// Taille maximale d'une consigne de guidage, en octets UTF-8 (`harness_steer`).
pub const STEER_TEXT_MAX: usize = 16_384;

/// `harness_steer` (`steerProtocol` 1) : une consigne pour le tour `expected_turn` en cours,
/// texte seul. L'identifiant local de la tentative n'en fait jamais partie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerTurn {
    pub task_id: String,
    pub expected_turn: u32,
    pub text: String,
    /// Voir [`TurnFields::origin`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
}

/// Ce que l'hôte dit d'une consigne de guidage. Seul `Steered` atteste sa réception.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SteerStatus {
    Steered,
    Unsupported,
    Unavailable,
    Busy,
    Rejected,
    Uncertain,
}

/// Réponse de `harness_steer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteerResult {
    pub status: SteerStatus,
}

/// Pourquoi `text` ne peut partir en guidage ; `None` : texte non blanc, sans caractère nul, de 1
/// à [`STEER_TEXT_MAX`] octets UTF-8.
pub fn steer_text_refusal(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return Some(inser_core::i18n::tr("Write the instruction first.", "Écris d’abord la consigne.").into());
    }
    if text.contains('\0') {
        return Some(inser_core::i18n::tr(
            "The instruction contains a null character. Remove it, then try again.",
            "La consigne contient un caractère nul. Retire-le puis réessaie.",
        ).into());
    }
    if text.len() > STEER_TEXT_MAX {
        return Some(inser_core::tr_format!(
            "The instruction is {} bytes. Guidance accepts up to {} bytes: shorten it or queue it.",
            "La consigne fait {} octets. Le guidage en accepte {} au plus : raccourcis-la ou mets-la en file.",
            text.len(),
            STEER_TEXT_MAX
        ));
    }
    None
}

/// Ce qu'inser lit de `harness_status`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessStatus {
    #[serde(flatten)]
    pub session_protocols: SessionProtocols,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_payload_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_write_diff_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denial_note_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_control_protocol: Option<u32>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub data_dir: Option<String>,
    #[serde(default)]
    pub version: String,
    /// Absent : rien à dire ; `null` (isolation inconnue) : `Some("")`.
    #[serde(default, deserialize_with = "null_as_empty", skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// Absent : rien à dire ; `null` (aucun interpréteur) : `Some("")`.
    #[serde(default, deserialize_with = "null_as_empty", skip_serializing_if = "Option::is_none")]
    pub python: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_sandbox: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_sandbox_source: Option<String>,
    /// `1` : protocole des objectifs (drapeau `runtime.goal`) ; absent sinon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_protocol: Option<u32>,
    /// `1` : `harness_send` change le moteur d'une session ouverte (`SendCall::engine`). Absent
    /// d'un harness plus ancien, qui ignorerait `engine` sans rien dire (le message partirait sur
    /// le moteur de la session) : inser ne le nomme alors jamais.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_switch_protocol: Option<u32>,
    /// `1` : Bash démarre aussi une session sans projet, dans un dossier à elle (Bash 0.3.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_project_protocol: Option<u32>,
    /// `1` : les sessions Bash joignent les serveurs MCP qu'inser leur sert (Bash 0.4.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_protocol: Option<u32>,
    /// `1` : un message Bash porte fichiers, mode rapide et compte, et la session retient son mode
    /// et son modèle (Bash 0.5.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer_protocol: Option<u32>,
    /// Les moteurs que Bash lance sur un compte d'Inser, dans son dossier. Un Bash plus ancien n'en
    /// dit rien : Claude Code seul.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_engines: Option<Vec<String>>,
    /// Bash accepte le registre npm public pour un tour Yolo explicitement demandé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm_registry_protocol: Option<u32>,
    /// `1` : `harness_delete` efface une session Bash et ce qu’elle a laissé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_protocol: Option<u32>,
    /// `1` : le transcript Bash dit les sous-agents de Codex et de Claude Code (blocs `agent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents_protocol: Option<u32>,
    /// `1` : `harness_start` accepte `extraDirectories` (US19). Absent : le tableau serait ignoré
    /// sans rien dire, inser ne l'envoie jamais. Voir [`HarnessStatus::extra_directories`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_directories_protocol: Option<u32>,
    /// `1` : `harness_start` accepte `rootAttribution`, qui garde les droits dossier par dossier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_attribution_protocol: Option<u32>,
    /// Le Kernel accepte une copie liée comme source de lecture d'un chat en Plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_reader_protocol: Option<u32>,
}

impl HarnessStatus {
    /// Les deux daemons parlent RPC 4. Le protocole seul ne distingue pas leurs capacités.
    pub fn is_bash(&self) -> bool {
        self.rpc_protocol == Some(4) && self.version.split_whitespace().next() == Some("orcharness-bash")
    }

    /// Négociation des dossiers supplémentaires : seulement un hôte disponible en RPC 4 qui
    /// annonce exactement [`EXTRA_DIRECTORIES_PROTOCOL`].
    pub fn extra_directories(&self) -> ExtraDirectories {
        if !self.available {
            return ExtraDirectories::Unavailable;
        }
        if self.rpc_protocol != Some(4) {
            return ExtraDirectories::OtherRpc(self.rpc_protocol);
        }
        match self.extra_directories_protocol {
            None => ExtraDirectories::NotAnnounced,
            Some(EXTRA_DIRECTORIES_PROTOCOL) => ExtraDirectories::Negotiated,
            Some(other) => ExtraDirectories::OtherVersion(other),
        }
    }
}

// ---------- dossiers supplémentaires (`extraDirectoriesProtocol` 1, US19) ----------

/// Seule version des dossiers supplémentaires qu'inser parle.
pub const EXTRA_DIRECTORIES_PROTOCOL: u32 = 1;

/// Ce que `harness_status` permet pour `extraDirectories`. Seul `Negotiated` autorise l'envoi.
/// Le protocole porte une liste de chemins : il ne vaut ni isolation, ni autorisation par racine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtraDirectories {
    Negotiated,
    Unavailable,
    OtherRpc(Option<u32>),
    NotAnnounced,
    OtherVersion(u32),
}

/// `harness_start` avec les dossiers supplémentaires retenus. `extraDirectories` n'est écrit
/// que s'il n'est pas vide : une session mono-dépôt garde exactement les paramètres de
/// [`StartCall`]. Ne s'envoie qu'après [`ExtraDirectories::Negotiated`], avec les droits par
/// dossier ([`super::roots::RootedStart`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartWithRoots {
    #[serde(flatten)]
    pub start: StartCall,
    /// Chemins absolus et canoniques, validés sur l'hôte de la session, sans doublon ni imbrication.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_directories: Vec<String>,
}

/// Les résultats et écritures de revue nomment-ils la racine qu'ils visent ? Seule l'annonce
/// exacte de l'hôte le prouve (`rootAttributionProtocol`), jamais une supposition : sans elle, un
/// dossier supplémentaire s'écrirait sans carte ni trace.
pub fn review_names_roots(status: &HarnessStatus) -> bool {
    status.available && status.rpc_protocol == Some(4) && status.root_attribution_protocol == Some(super::roots::ROOT_ATTRIBUTION_PROTOCOL)
}

// ---------- missions du coordinateur ----------

/// Le dernier état des travailleurs du coordinateur, y compris les sessions fermées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerSessions {
    pub enabled: bool,
    pub workers: Vec<WorkerSession>,
    pub plan: Option<PlanControlState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerSession {
    pub task_id: String,
    pub title: String,
    pub engine: String,
    pub state: String,
    pub worktree: Option<String>,
    /// Le dernier point du travailleur, distinct du travail accepté par le coordinateur.
    pub checkpoint: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanControl {
    pub task_id: String,
    pub action: PlanAction,
}

/// `pause` et `resume` portent sur les admissions. `stop` (US28) suspend aussi les admissions et,
/// sur le Kernel de référence (0.6.1), peut interrompre le tour du coordinateur et ses
/// travailleurs : il ne part qu'après un accord distinct qui montre cette portée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    Pause,
    Resume,
    Stop,
}

impl PlanAction {
    /// L'état `paused` attendu après l'action (Kernel : `paused = action != resume`).
    pub fn leaves_paused(self) -> bool {
        !matches!(self, Self::Resume)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanControlState {
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<PlanHold>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanHold {
    pub plan: String,
    pub node: String,
    pub state: String,
    pub reason: String,
    pub action: String,
}

// ---------- objectifs (`runtime.goal`) ----------

/// L’accord sur les contrôles et les limites, dans une session existante ou dès son départ.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalDefinition {
    pub objective: String,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default)]
    pub limits: GoalLimits,
}

/// `harness_start` avec `startGoalProtocol: 1`. Une seule clé couvre la session et son objectif.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoalStartCall {
    #[serde(flatten)]
    pub start: StartCall,
    pub goal: GoalDefinition,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuations: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GoalAction {
    Pause,
    Resume,
    Clear,
}

/// Paramètres de `harness_goal_set` : la définition publiée (`objective`, `checks`, `limits`).
/// Aucun mode d'autorisation : la session garde le sien. Les limites absentes prennent les
/// défauts de l'hôte, que seule la relecture (`GoalState::limits`) dit appliqués.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalSet {
    pub task_id: String,
    pub objective: String,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default)]
    pub limits: GoalLimits,
    /// `goalProtocol: 2` : quelqu'un répond aux cartes de la session rouverte pour l'objectif.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attended: Option<bool>,
    /// `goalProtocol: 2` : la même clé envoyée deux fois pose un seul objectif, un seul tour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// Paramètres de `harness_goal_control`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalControl {
    pub task_id: String,
    pub action: GoalAction,
    /// Seulement avec `goalIdentityProtocol: 1`. Une nouvelle cible exige un nouvel accord.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_goal_id: Option<String>,
    /// Comme dans [`GoalSet`], pour une reprise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attended: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl GoalControl {
    pub fn new(task_id: impl Into<String>, action: GoalAction) -> Self {
        Self { task_id: task_id.into(), action, expected_goal_id: None, attended: None, idempotency_key: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Blocked,
    BudgetLimited,
    Completed,
    Error,
    Cleared,
}

/// Limites effectives d'un objectif posé.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalStateLimits {
    pub continuations: u32,
    pub seconds: u64,
    pub tokens: Option<u64>,
}

/// Quand une réponse a été lue, à l'horloge de la fenêtre. Deux lectures du même état sont égales.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadAt(pub i64);

impl ReadAt {
    pub fn now() -> Self {
        Self(crate::now_ms())
    }
}

impl PartialEq for ReadAt {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// L'objectif d'une tâche tel que son journal le dit (`harness_goal_get`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalState {
    pub id: String,
    pub objective: String,
    #[serde(default)]
    pub checks: Vec<String>,
    pub limits: GoalStateLimits,
    pub status: GoalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub continuations: u32,
    pub created_ms: i64,
    /// Le temps où il a été actif, à la lecture : ni en pause, ni bloqué, ni app fermée. Absent
    /// d'un harness plus ancien, qui compte depuis la création.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_seconds: Option<u64>,
    /// L'heure de cette lecture, pour la suite tant qu'il est actif.
    #[serde(skip, default = "ReadAt::now")]
    pub read_at: ReadAt,
    pub tokens_used: u64,
    /// Coût équivalent API de l'objectif (`goalProtocol: 2`). Absent : inconnu (aucune
    /// consommation publiée, ou un modèle sans tarif), jamais zéro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Une partie de ce coût est estimée.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cost_estimated: bool,
    /// Une déclaration d'objectif atteint pas encore vérifiée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
}

/// Ce que la copie de travail du projet a reçu de `harness_apply_changes`, sans commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub commit: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointFile {
    pub status: String,
    pub path: String,
}

/// Ce que `harness_restore_checkpoint` a fait du dossier de la tâche.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckpointRestored {
    pub target: String,
    #[serde(default)]
    pub turn: Option<i64>,
    pub backup: String,
    pub commit: String,
    pub files: Vec<CheckpointFile>,
    pub changes: Vec<CheckpointFile>,
}

/// Paramètres de `harness_restore_checkpoint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreCall {
    pub task_id: String,
    pub checkpoint: String,
}

// ---------- assemblage d'une mission ----------

/// L'action de `harness_plan_assembly`, aplatie à côté de `taskId`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum PlanAssemblyAction {
    Propose { plan: String },
    Materialize { proposal: Value },
    Reconcile,
}

/// Paramètres de `harness_plan_assembly`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanAssemblyCall {
    pub task_id: String,
    #[serde(flatten)]
    pub action: PlanAssemblyAction,
}

/// Réponse de `propose`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanAssemblyProposalView {
    pub proposal: Value,
    pub files: Vec<FileChange>,
    pub truncated: bool,
}

/// Réponse de `materialize`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssemblyCheckpoint {
    pub commit: String,
    pub parent: String,
    pub unchanged: bool,
    pub changes: Vec<CheckpointFile>,
}

/// Réponse de `reconcile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssemblyRecovery {
    NothingPending,
    NotStarted,
    Completed,
}

/// `harness_publish_changes` (drapeau `changes.publish`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishCall {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub allow_tainted: bool,
    /// Le dossier confirmé, exigé dans une session à droits par dossier : le projet seul.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
}

/// `harness_rebase_task` (drapeau `changes.rebase`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseCall {
    pub task_id: String,
    pub with_conflicts: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestKind {
    Draft,
    Compare,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedPullRequest {
    pub kind: PullRequestKind,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretScan {
    pub secret_files: u32,
    pub walk_cut: bool,
    pub scanned_files: u32,
    pub scanned_bytes: u64,
    #[serde(default)]
    pub unscanned: Vec<String>,
    pub unscanned_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_published: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_published_count: Option<u32>,
}

/// Ce que `harness_publish_changes` a publié.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Published {
    pub branch: String,
    pub commit: String,
    pub base: String,
    pub checkpoint: String,
    pub remote: String,
    pub files: Vec<String>,
    #[serde(default)]
    pub pull_request: Option<PublishedPullRequest>,
    #[serde(default)]
    pub pull_request_error: Option<String>,
    pub tainted: bool,
    pub allowed_tainted: bool,
    pub secret_scan: SecretScan,
}

/// Ce que `harness_rebase_task` a fait.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rebased {
    pub old_base: String,
    pub new_base: String,
    pub backup: String,
    pub commit: String,
    pub theirs: String,
    pub files: Vec<CheckpointFile>,
    pub changes: Vec<CheckpointFile>,
    pub conflicts: Vec<String>,
    pub project_dirty: Vec<String>,
}

// ---------- fichiers de la tâche ----------

/// Un fichier du dossier de la tâche (`harness_read_file`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFile {
    pub path: String,
    pub content: String,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DirEntryKind {
    Dir,
    File,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub kind: DirEntryKind,
    pub ignored: bool,
}

/// Un dossier de la tâche (`harness_list_dir`, 2000 entrées au plus).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDir {
    pub path: String,
    pub entries: Vec<DirEntry>,
    pub truncated: bool,
}

/// Paramètres de `harness_list_dir` et `harness_read_file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPathCall {
    pub task_id: String,
    pub path: String,
}

// ---------- moteurs et modèles ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiEndpointId {
    Anthropic,
    Openai,
    Openrouter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiEndpoint {
    pub id: ApiEndpointId,
    pub name: String,
    pub variable: String,
}

/// Un moteur du registre (`harness_engines`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineDescriptor {
    /// `codex`, `claude`, `opencode`… : le nom du journal, jamais renommé.
    pub id: String,
    pub name: String,
    pub logo: String,
    pub provider: String,
    pub provider_name: String,
    pub accounts: bool,
    /// Le nom propre au moteur d'un mode (clé : `plan`, `ask`, `auto`, `full`).
    #[serde(default)]
    pub mode_names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<bool>,
    /// Agent ACP à l'essai : proposé en mode dev seulement.
    #[serde(default)]
    pub trial: bool,
    pub isolation: Isolation,
    #[serde(default)]
    pub api_endpoints: Vec<ApiEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<bool>,
    /// `Some(false)` : désactivé par ses réglages (OpenCode). Absent : activé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Les façons de connecter un compte (`browser`, `device`). Vide : le harness n'en dit rien.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_methods: Vec<String>,
}

impl EngineDescriptor {
    /// La connexion peut passer par un code à saisir sur la page du fournisseur.
    pub fn device_login(&self) -> bool {
        self.login_methods.iter().any(|m| m == LOGIN_DEVICE)
    }
    /// La méthode à nommer dans `harness_login` : le code quand rien d'autre n'est offert (Grok,
    /// machine distante), sinon rien, et le harness prend celle de sa plateforme.
    pub fn login_method(&self) -> Option<String> {
        (!self.login_methods.is_empty() && self.login_methods.iter().all(|m| m == LOGIN_DEVICE)).then(|| LOGIN_DEVICE.to_string())
    }
    pub fn is_native(&self) -> bool {
        self.native == Some(true)
    }
    pub fn is_api(&self) -> bool {
        self.api == Some(true)
    }
    pub fn mode_name(&self, mode: PermissionMode) -> Option<&str> {
        self.mode_names.get(mode.as_str()).map(String::as_str)
    }
}

/// Mode rapide d'un modèle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FastTier {
    pub id: String,
    pub description: String,
}

/// Un modèle du catalogue d'un moteur (`harness_models`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    /// Modèle concret confirmé dans le journal derrière l'alias proposé par le moteur.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Limite estimée de ce modèle en jetons. Une mesure de session est prioritaire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Niveaux d'effort, du plus bas au plus haut.
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    #[serde(default)]
    pub fast: Option<FastTier>,
    /// Les modes proposés par ce modèle, du plus étroit au plus large.
    #[serde(default)]
    pub modes: Vec<PermissionMode>,
}

/// Paramètres de `harness_models`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelsCall {
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

// ---------- comptes des moteurs ----------

/// Paramètres d'un appel qui ne nomme qu'un moteur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineCall {
    pub engine: String,
}

/// Un compte d'un moteur qui en a plusieurs. `default` : le compte de termorcharness, `cli` : le login du CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineAccount {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub created_at_ms: Option<i64>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub borrowed: bool,
}

/// Un compte de la liste `harness_engine_accounts`, et l'instance qu'il double.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedAccount {
    #[serde(flatten)]
    pub account: EngineAccount,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountAddCall {
    pub engine: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRenameCall {
    pub engine: String,
    pub account: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRemoveCall {
    pub engine: String,
    pub account: String,
}

/// Un fournisseur et l'un de ses comptes ; `account` absent : le compte par défaut.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCall {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// Paramètres de `harness_account` ; `instance` l'emporte sur `account`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountCall {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

/// Connexion par code (`loginMethods`, `loginMethod`).
pub const LOGIN_DEVICE: &str = "device";

/// Une connexion par code en cours (`harness_login_device_code`) : la page et le code à y saisir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCode {
    pub url: String,
    pub code: String,
}

/// Paramètres de `harness_login`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginCall {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(rename = "loginMethod", default, skip_serializing_if = "Option::is_none")]
    pub login_method: Option<String>,
}

/// Comment s'est finie une connexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoginEnd {
    Connected,
    Cancelled,
}

pub use inser_core::harness::UsageWindow;

/// US33 · T164 : contrat proposé d'assemblage vérifié (interface dédiée, aucun RPC).
pub mod assembly;

#[cfg(test)]
mod origin_tests;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfiguredView {
    pub providers: Vec<String>,
    pub file: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeState {
    Ready,
    Missing,
    Outdated,
}

/// Le programme d'un moteur vu depuis un compte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeView {
    pub state: RuntimeState,
    #[serde(default)]
    pub found: Option<String>,
    #[serde(default)]
    pub expected: String,
    #[serde(default)]
    pub install_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConnection {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthProvider {
    pub id: String,
    pub name: String,
    pub connections: Vec<AuthConnection>,
}

/// Un compte lu (`harness_account`). Jamais de secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub connected: bool,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub organization: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub windows: Vec<UsageWindow>,
    #[serde(default)]
    pub observed_at_ms: Option<i64>,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub borrowed: bool,
    pub runtime: RuntimeView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connections: Option<Vec<AuthProvider>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured: Option<ConfiguredView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// La commande officielle qui connecte ce compte, à lancer dans un terminal de sa machine
    /// quand aucun navigateur n'y répond (Claude).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_command: Option<String>,
}

// ---------- programme des moteurs ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompatibilityStatus {
    Supported,
    Graceful,
    Unsupported,
    Broken,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Compatibility {
    pub status: CompatibilityStatus,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub recommended_version: Option<String>,
    #[serde(default)]
    pub recommended_range: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ManifestOrigin {
    Embedded,
    Online,
    Cache,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgramSource {
    Machine,
    #[serde(alias = "orcharness")]
    Termorcharness,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramView {
    pub path: String,
    #[serde(default)]
    pub version: Option<String>,
    pub compatibility: Compatibility,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedView {
    pub available: bool,
    pub installed: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestView {
    pub version: u32,
    #[serde(default)]
    pub updated_at: Option<String>,
    pub origin: ManifestOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Afterwards {
    Taken,
    #[serde(alias = "orcharness_copy")]
    TermorcharnessCopy,
    Nothing,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateTarget {
    #[serde(default)]
    pub version: Option<String>,
    pub pinned: bool,
    pub afterwards: Afterwards,
    #[serde(default)]
    pub note: Option<String>,
    pub confirm: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateOutcome {
    pub ok: bool,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAdvisory {
    BehindLatest,
    Current,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ManualVia {
    Mise,
    Winget,
    Chocolatey,
}

/// Qui a installé le programme d'un moteur sur la machine, discriminé par `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Owner {
    Native { installer: String, path: String },
    Npm { prefix: String, package: String },
    Bun { package: String },
    Pnpm { package: String },
    Yarn { package: String },
    Homebrew { cask: bool, name: String, prefix: String },
    #[serde(alias = "orcharness")]
    Termorcharness { path: String },
    Manual { path: String, #[serde(default)] via: Option<ManualVia> },
    Missing,
}

/// La mise à jour du programme de la machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub owner: Owner,
    #[serde(default)]
    pub latest_version: Option<String>,
    pub status: UpdateAdvisory,
    pub target: UpdateTarget,
    #[serde(default)]
    pub update_command: Option<String>,
    pub can_update: bool,
    pub updating: bool,
    #[serde(default)]
    pub manual_command: Option<String>,
    #[serde(default)]
    pub blocked: Option<String>,
    #[serde(default)]
    pub last: Option<UpdateOutcome>,
}

/// Le programme d'un moteur sur la machine (`harness_engine_maintenance`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineMaintenance {
    pub engine: String,
    pub source: ProgramSource,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    pub compatibility: Compatibility,
    #[serde(default)]
    pub machine: Option<ProgramView>,
    pub managed: ManagedView,
    pub manifest: ManifestView,
    #[serde(default)]
    pub update: Option<UpdateView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updating: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaintenanceRefresh {
    Focus,
    Manual,
}

/// Paramètres de `harness_engine_maintenance`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceCall {
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<MaintenanceRefresh>,
}

/// Paramètres de `harness_engine_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCall {
    pub engine: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirmed: bool,
}

// ---------- instances de fournisseur ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthMethod {
    Subscription,
    ApiKey,
    AgentProviders,
}

/// Si des sessions peuvent démarrer sur une instance, et sinon pourquoi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "reason", rename_all = "camelCase")]
pub enum InstanceAvailability {
    Ready,
    Disabled,
    Unavailable(String),
}

/// Une instance telle que la fenêtre la voit : ni secret ni chemin de la machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceView {
    pub id: String,
    pub driver: String,
    #[serde(default)]
    pub label: Option<String>,
    pub auth: AuthMethod,
    #[serde(default)]
    pub borrowed: bool,
    #[serde(default)]
    pub default: bool,
    pub availability: InstanceAvailability,
    #[serde(default)]
    pub created_at_ms: Option<i64>,
    #[serde(default)]
    pub legacy_account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<String>,
    #[serde(default)]
    pub endpoint: Option<ApiEndpointId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

/// Paramètres de `harness_provider_instance_add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceAdd {
    pub driver: String,
    pub label: String,
    pub auth: AuthMethod,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<ApiEndpointId>,
    /// Envoyée une fois, jamais rendue ni journalisée par le harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}

/// Paramètres de `harness_provider_instance_update` : ce qui est absent reste tel quel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceUpdate {
    pub instance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRemoveCall {
    pub instance: String,
}

/// Un modèle que déclare une instance déclarative.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
}

/// Paramètres de `harness_provider_endpoint_add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointAdd {
    pub label: String,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<EndpointModel>>,
    pub api_key: String,
}

// ---------- serveurs MCP ----------

/// Où en est un projet avec ses déclarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustState {
    Nothing,
    Undecided,
    Trusted,
    Changed,
}

/// Un serveur tel que la fenêtre le liste : jamais la valeur d'un en-tête ou d'une variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerView {
    pub name: String,
    pub source: String,
    pub transport: String,
    pub target: String,
    /// Étiquette des anciens serveurs stdio seulement. Orcharness ne l'annonce plus.
    #[serde(default)]
    pub network: bool,
    pub disabled: bool,
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub variables: Vec<String>,
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMcpServer {
    #[serde(flatten)]
    pub server: McpServerView,
    pub trusted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMcpServers {
    pub project: String,
    pub state: TrustState,
    pub present: bool,
    pub servers: Vec<ProjectMcpServer>,
}

/// Réponse de `harness_mcp_servers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSettings {
    pub file: String,
    pub servers: Vec<McpServerView>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub projects: Vec<ProjectMcpServers>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpTool {
    pub name: String,
    pub description: String,
}

/// Un serveur de l'utilisateur atteint depuis la fenêtre, hors tâche (`harness_mcp_probe`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpProbe {
    pub name: String,
    pub tools: Vec<McpTool>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Paramètres de `harness_mcp_servers`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServersCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<Vec<String>>,
}

/// Le réseau d'un serveur stdio (clé propre à termorcharness).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpTermorcharness {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<bool>,
}

/// Une entrée de `mcpServers` au format commun (stdio ou distant).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Dans l'ordre de saisie (`IndexMap` : l'objet JSON garde l'ordre des clés).
    pub env: Option<indexmap::IndexMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `stdio`, `http`, `streamable-http`, `sse`.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<indexmap::IndexMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub termorcharness: Option<McpTermorcharness>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAddCall {
    pub name: String,
    pub config: McpServerConfig,
}

impl McpAddCall {
    /// Depuis RPC 4, `harness_mcp_add` accepte la syntaxe OpenCode de `mcp.servers`.
    /// Le programme et ses arguments restent distincts, même s'ils contiennent des espaces.
    pub(super) fn orcharness_params(self) -> Result<Value, String> {
        let config = self.config;
        let server = if let Some(program) = config.command {
            let mut command = vec![program];
            command.extend(config.args.unwrap_or_default());
            let mut local = serde_json::json!({ "type":"local", "command":command });
            if let Some(env) = config.env {
                local["environment"] = serde_json::json!(env);
            }
            local
        } else {
            let url = config.url.ok_or(tr("Missing MCP server address.", "Adresse du serveur MCP manquante."))?;
            let transport = match config.kind.as_deref() {
                None | Some("http" | "streamable-http") => "http",
                Some("sse") => "sse",
                _ => return Err(tr("Unknown MCP transport.", "Transport MCP inconnu.").into()),
            };
            let mut remote = serde_json::json!({ "type":"remote", "transport":transport, "url":url });
            if let Some(headers) = config.headers {
                remote["headers"] = serde_json::json!(headers);
            }
            remote
        };
        Ok(serde_json::json!({ "name":self.name, "config":server }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpNameCall {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpEnableCall {
    pub name: String,
    pub enabled: bool,
}

// ---------- places des moteurs ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedTurn {
    pub task: String,
    pub since_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnginePlaces {
    pub engine: String,
    /// `None` : sans limite.
    #[serde(default)]
    pub limit: Option<u32>,
    pub running: Vec<String>,
    pub queued: Vec<QueuedTurn>,
}

/// Réponse de `harness_engine_places` et de `harness_set_engine_limit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacesView {
    pub engines: Vec<EnginePlaces>,
    #[serde(default)]
    pub error: Option<String>,
    pub file: String,
    pub min_limit: u32,
    pub max_limit: u32,
}

/// Paramètres de `harness_set_engine_limit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineLimitCall {
    pub engine: String,
    pub limit: Option<u32>,
}

// ---------- budget partagé d'un coordinateur ----------

/// Paramètres de `harness_budget_set`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetSet {
    pub task_id: String,
    pub tokens: Option<u64>,
    pub usd: Option<f64>,
    pub shared: bool,
}

/// Le budget partagé d'un coordinateur (`harness_budget_pool`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolView {
    pub tokens: Option<u64>,
    pub usd: Option<f64>,
    pub known_tokens: u64,
    pub known_usd: f64,
    pub tokens_complete: bool,
    pub usd_complete: bool,
}

// ---------- confiance des projets ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclarationKind {
    Mcp,
    Skill,
    Agent,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declaration {
    pub kind: DeclarationKind,
    pub name: String,
    pub source: String,
    pub sha256: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedDeclaration {
    pub source: String,
    pub reason: String,
}

/// Un projet tel que « Projets de confiance » le liste.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTrust {
    pub project: String,
    pub state: TrustState,
    #[serde(default)]
    pub declarations: Vec<Declaration>,
    #[serde(default)]
    pub skipped: Vec<SkippedDeclaration>,
    #[serde(default)]
    pub trusted: Vec<Declaration>,
    #[serde(default)]
    pub decided_at_ms: Option<i64>,
    pub present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectTrustCall {
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustProjectCall {
    pub folder: String,
    pub digests: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistrustProjectCall {
    pub project: String,
}

// ---------- drapeaux ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlagStage {
    Experimental,
    Beta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlagSource {
    Default,
    File,
    Env,
    Cli,
    Session,
}

/// Un drapeau de la machine (`harness_flags`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagView {
    pub name: String,
    pub summary: String,
    pub stage: FlagStage,
    /// Tel que le harness en cours l'applique.
    pub on: bool,
    pub source: FlagSource,
    /// Ce que le harness appliquera une fois relancé.
    pub next: bool,
    pub settable: bool,
}

/// Paramètres de `harness_flag_set` : `on` absent remet le drapeau à son défaut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagSet {
    pub name: String,
    #[serde(default)]
    pub on: Option<bool>,
}

/// Ce que `harness_flags_file_set` (commande d'inser) a fait de `flags.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagFileWritten {
    pub file: String,
    #[serde(default)]
    pub backup: Option<String>,
    pub changed: bool,
}

// ---------- modules expérimentaux ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleFileState {
    Absent,
    Ready,
    Refused,
}

/// `engine-fallbacks.json` (`harness_quota_fallbacks`, drapeau `quota.fallback`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaFallbacks {
    pub file: String,
    pub state: ModuleFileState,
    #[serde(default)]
    pub reason: Option<String>,
    pub fallbacks: BTreeMap<String, Vec<String>>,
    pub max_fallbacks: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaFallbacksSave {
    pub fallbacks: BTreeMap<String, Vec<String>>,
}

/// Quand une planification part.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleApproval {
    pub coordinator: String,
    #[serde(default)]
    pub common_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_identity: Option<String>,
    #[serde(default)]
    pub system: Option<String>,
    #[serde(default)]
    pub system_digest: Option<String>,
}

/// Une planification telle que `schedules.json` l'écrit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleEntry {
    pub id: String,
    pub enabled: bool,
    pub rule: ScheduleRule,
    pub project: String,
    pub prompt: String,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// `plan`, `ask` ou `auto`.
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ScheduleApproval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRun {
    pub since_ms: i64,
    #[serde(default)]
    pub last_slot_ms: Option<i64>,
    #[serde(default)]
    pub last_task: Option<String>,
    pub failures: u32,
    #[serde(default)]
    pub disabled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleView {
    pub entry: ScheduleEntry,
    #[serde(default)]
    pub run: Option<ScheduleRun>,
}

/// `schedules.json` et ses exécutions (`harness_schedules`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedules {
    pub file: String,
    pub state: ModuleFileState,
    #[serde(default)]
    pub reason: Option<String>,
    pub schedules: Vec<ScheduleView>,
    pub max_schedules: u32,
    pub min_every_minutes: u32,
    pub max_every_minutes: u32,
    pub max_failures: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulesSave {
    pub schedules: Vec<ScheduleEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretIdentityEntry {
    pub name: String,
    pub hosts: Vec<String>,
    /// `Nom: texte{secret}texte`.
    pub header: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretIdentityView {
    pub entry: SecretIdentityEntry,
    pub stored: bool,
    #[serde(default)]
    pub vault_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vault {
    Keychain,
    File,
}

/// Les identités et la présence de leur valeur (`harness_secret_identities`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretIdentities {
    pub file: String,
    pub state: ModuleFileState,
    #[serde(default)]
    pub reason: Option<String>,
    pub identities: Vec<SecretIdentityView>,
    pub vault: Vault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretIdentitiesSave {
    pub identities: Vec<SecretIdentityEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretValueSet {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretValueRemoveCall {
    pub name: String,
}

// ---------- usage dans le temps ----------

/// Paramètres de `harness_usage_summary` : `[since_ms, until_ms)`, bornes multiples de 15 minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummaryCall {
    pub since_ms: i64,
    pub until_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostSplit {
    Exact,
    Proportional,
    /// Total local sans détail. Jamais reçu du daemon ni envoyé sur le RPC.
    #[serde(skip)]
    Unclassified(u64),
}

/// Ce qu'un fournisseur et un modèle ont consommé dans une tranche de 15 minutes UTC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucket {
    pub slot_start_ms: i64,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cache_write_long: u64,
    pub output: u64,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cost_estimated: bool,
    pub cost_split: CostSplit,
    pub reports: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTasks {
    #[serde(default)]
    pub provider: Option<String>,
    pub tasks: u64,
}

fn price_date<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// Réponse de `harness_usage_summary`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub since_ms: i64,
    pub until_ms: i64,
    pub read_at_ms: i64,
    #[serde(default, deserialize_with = "price_date")]
    pub prices_as_of: String,
    pub buckets: Vec<UsageBucket>,
    pub providers: Vec<ProviderTasks>,
}

// ---------- activité du journal ----------

/// Paramètres de `harness_activity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityCall {
    pub since_ms: i64,
    pub utc_offset_minutes: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayActivity {
    /// Jour local, compté depuis le 1970-01-01.
    pub day: i64,
    pub turns: u64,
    pub tokens: u64,
}

/// Le travail d'un fournisseur du registre.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderActivity {
    pub provider: String,
    pub tasks: u64,
    pub days: Vec<DayActivity>,
    /// Tours commencés à chaque heure locale, de 0 à 23.
    pub hours: Vec<u64>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    pub cost_complete: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cost_estimated: bool,
}

// ---------- OpenCode ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenCodeCustomModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub context: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeSettingsView {
    pub enabled: bool,
    pub label: String,
    pub binary_path: String,
    pub server_url: String,
    pub password_set: bool,
    pub environment: Vec<String>,
    pub custom_models: Vec<OpenCodeCustomModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenCodeVariableUpdate {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeSettingsUpdate {
    pub enabled: bool,
    pub label: String,
    pub binary_path: String,
    pub server_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_password: Option<String>,
    pub environment: Vec<OpenCodeVariableUpdate>,
    pub custom_models: Vec<OpenCodeCustomModel>,
}

/// Paramètres de `harness_opencode_settings_save`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenCodeSettingsSave {
    pub update: OpenCodeSettingsUpdate,
}

#[cfg(test)]
mod goal_tests {
    use serde_json::json;

    use super::*;

    // T147 : la définition n'envoie que les champs publiés, jamais de mode ; une limite absente
    // reste absente (l'hôte applique la sienne).
    #[test]
    fn definition_ne_porte_que_les_champs_publies() {
        let call = GoalSet {
            task_id: "desk-1".into(),
            objective: "Rends la CI verte".into(),
            checks: vec!["cargo test".into()],
            limits: GoalLimits { continuations: Some(2), seconds: None, tokens: Some(50_000) },
            ..Default::default()
        };
        // Sans clé ni présence : un hôte de `goalProtocol: 1` refuse un champ inconnu.
        let sent = serde_json::to_value(&call).unwrap();
        assert_eq!(sent, json!({"taskId":"desk-1","objective":"Rends la CI verte","checks":["cargo test"],"limits":{"continuations":2,"tokens":50000}}));
        assert_eq!(serde_json::from_value::<GoalSet>(sent).unwrap(), call);
        let bare: GoalSet = serde_json::from_value(json!({"taskId":"desk-1","objective":"x"})).unwrap();
        assert_eq!((bare.checks.len(), bare.limits), (0, GoalLimits::default()));
    }

    // T147 : un ancien hôte (sans `checks`, `claim`, ni `tokens`) se lit toujours ; un profil sans
    // objectif n'annonce aucun protocole ; un état inconnu est refusé plutôt que deviné.
    #[test]
    fn anciennes_lectures_et_profil_sans_objectif() {
        let old: GoalState = serde_json::from_value(json!({
            "id":"g","objective":"x","status":"paused","createdMs":0,
            "limits":{"continuations":10,"seconds":100},"continuations":1,"tokensUsed":0
        }))
        .unwrap();
        assert_eq!((old.checks.len(), old.limits.tokens, old.claim, old.cost_usd), (0, None, None, None));
        let status: HarnessStatus = serde_json::from_value(json!({"available": true, "version": "orcharness 0.6.1"})).unwrap();
        assert_eq!(status.goal_protocol, None);
        let on: HarnessStatus = serde_json::from_value(json!({"available": true, "version": "x", "goalProtocol": 1})).unwrap();
        assert_eq!(on.goal_protocol, Some(1));
        assert!(serde_json::from_value::<GoalStatus>(json!("verified")).is_err());
        assert_eq!(serde_json::from_value::<GoalStatus>(json!("budget_limited")).unwrap(), GoalStatus::BudgetLimited);
    }
}

#[cfg(test)]
mod host_identity_tests {
    use serde_json::json;
    use super::*;

    #[test]
    fn protection_hote_lue_uniquement_sur_reponse_booleenne_et_hote_pret() {
        for version in ["orcharness-kerneld", "orcharness-bash"] {
            let read = |rpc: u32, available: bool, value: Value| {
                let status = serde_json::from_value(json!({
                    "available": available, "version": version, "rpcProtocol": rpc,
                    "hostIdentityMasked": value
                })).unwrap();
                serde_json::to_value(SessionProtocols::from_status(&status)).unwrap()["hostIdentityMasked"].clone()
            };
            for v in [true, false] {
                assert_eq!(read(4, true, json!(v)), json!(v));
                assert_eq!(read(4, false, json!(v)), Value::Null);
                assert_eq!(read(3, true, json!(v)), Value::Null);
            }
            for bad in [json!("true"), json!(1), json!([]), json!({"value":true}), Value::Null] {
                assert_eq!(read(4, true, bad), Value::Null);
            }
        }
    }
}

#[cfg(test)]
mod idempotency_tests {
    use serde_json::json;

    use super::*;

    // US51 : l'admission par clé n'est lue que d'un Kernel RPC 4 qui l'annonce par un entier ; un
    // hôte qui ne l'annonce pas, une valeur d'un autre type ou Bash ne l'ouvrent pas.
    #[test]
    fn l_annonce_d_idempotence_ne_vient_que_d_un_kernel_qui_la_publie() {
        let read = |status: serde_json::Value| SessionProtocols::from_status(&serde_json::from_value(status).unwrap()).idempotency_protocol;
        let kernel = |extra: serde_json::Value| {
            let mut status = json!({"available": true, "version": "orcharness 0.6.1", "rpcProtocol": 4, "engineSwitchProtocol": 1});
            status.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            status
        };
        assert_eq!(read(kernel(json!({"idempotencyProtocol": 1}))), Some(1));
        assert_eq!(read(kernel(json!({}))), None);
        for odd in [json!("1"), json!(true), json!(1.0), json!(-1), json!(null), json!({"v": 1})] {
            assert_eq!(read(kernel(json!({"idempotencyProtocol": odd.clone()}))), None, "{odd}");
        }
        let bash = json!({"available": true, "version": "orcharness-bash 0.5.1", "rpcProtocol": 4, "idempotencyProtocol": 1});
        assert_eq!(read(bash), None);
        let old = json!({"available": true, "version": "termorcharness 0.2.21", "rpcProtocol": 2, "idempotencyProtocol": 1});
        assert_eq!(read(old), None);
    }

    // US44 : un message lié au tour lu est annoncé par les deux hôtes, chacun pour son compte.
    #[test]
    fn l_annonce_d_un_message_lie_au_tour_vient_de_kernel_comme_de_bash() {
        for version in ["orcharness 0.1.5", "orcharness-bash 0.1.5"] {
            let read = |extra: serde_json::Value| {
                let mut status = json!({"available": true, "version": version, "rpcProtocol": 4});
                status.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
                SessionProtocols::from_status(&serde_json::from_value(status).unwrap()).send_admission_protocol
            };
            assert_eq!(read(json!({"sendAdmissionProtocol": 1})), Some(1), "{version}");
            assert_eq!(read(json!({"idempotencyProtocol": 1})), None, "{version}");
        }
    }
}
