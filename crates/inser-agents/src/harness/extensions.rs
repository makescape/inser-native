//! Les extensions (`extensionsProtocol`, DEV-INS-310) : skills, commandes et serveurs MCP écrits par
//! d'autres, lus dans un dépôt Git ou un dossier. Le Kernel les lit, les garde et les charge pour les
//! deux harness ; inser montre la fiche et transmet l'accord, qui porte sur une empreinte.
//!
//! Les mots inconnus d'un harness plus récent se lisent `Other` : la fiche les montre avec la phrase
//! anglaise du Kernel, jamais comme une absence.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::client::{HarnessClient, HarnessFuture};

pub const EXTENSIONS_METHOD: &str = "harness_extensions";
/// Le drapeau du Kernel qui charge les extensions.
pub const EXTENSIONS_FLAG: &str = "extensions";

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExtensionSource {
    Git {
        url: String,
        #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
        reference: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subdir: Option<String>,
    },
    Folder { path: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionReviewCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ExtensionSource>,
    /// Une extension installée, dont la source est relue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ExtensionScope {
    All,
    Projects { projects: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionInstall {
    pub review_id: String,
    /// L'empreinte de la fiche lue.
    pub digest: String,
    /// Absente pour une nouvelle version : elle garde la portée de l'ancienne.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ExtensionScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSet {
    pub id: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ExtensionScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRemove {
    pub id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRemoved {
    pub removed: bool,
}

/// Ce que l'utilisateur dit d'un hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionHookDecision {
    Allow,
    Refuse,
    #[serde(other)]
    Other,
}

/// Une décision, pour une seule commande : celle que l'empreinte `digest` désigne.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionHookDecide {
    pub id: String,
    pub revision: u64,
    pub digest: String,
    pub decision: ExtensionHookDecision,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionList {
    pub extensions: Vec<ExtensionEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionState {
    Active,
    Off,
    /// Changée sur le disque : pas chargée avant d'être réinstallée.
    Suspended,
    /// Son retrait a commencé sans finir : redemandé, il reprend.
    Removing,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionSuspended {
    /// Un fichier de sa copie.
    Copy,
    /// La liste des extensions : toutes sont suspendues.
    Index,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEntry {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub digest: String,
    pub source: ExtensionSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub scope: ExtensionScope,
    pub state: ExtensionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<ExtensionSuspended>,
    pub revision: u64,
    pub installed_ms: i64,
    pub updated_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents: Option<ExtensionContents>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionReview {
    pub review_id: String,
    pub id: String,
    pub digest: String,
    pub source: ExtensionSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub files: u32,
    pub bytes: u64,
    pub contents: ExtensionContents,
    /// Pourquoi l'installation serait refusée : une autre extension a ce nom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<ExtensionInstalled>,
    pub until_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionInstalled {
    pub revision: u64,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Absent quand la copie installée a été altérée : elle ne se compare pas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<ExtensionChanges>,
}

/// Dans chaque liste, les serveurs viennent d'abord.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionChanges {
    pub added: Vec<ExtensionComponent>,
    pub removed: Vec<ExtensionComponent>,
    pub changed: Vec<ExtensionComponent>,
    pub files: Vec<ExtensionFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionFileChange {
    Added,
    Removed,
    Changed,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionFile {
    pub path: String,
    pub change: ExtensionFileChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionFormat {
    AgentPlugins,
    ClaudeCode,
    Folders,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionContents {
    pub format: ExtensionFormat,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Ce que dit le manifeste : personne ne l'a vérifié.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub components: Vec<ExtensionComponent>,
    /// Les commandes qui partiraient seules, chacune après un accord. Vide : elle n'en a pas, ou
    /// Orcharness est trop ancien pour en lancer (sans `extensionHooksProtocol`), et `ignored` le dit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<ExtensionHook>,
    pub ignored: Vec<ExtensionIgnored>,
    pub warnings: Vec<ExtensionWarning>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionKind {
    Server,
    Skill,
    Command,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionComponent {
    pub kind: ExtensionKind,
    pub name: String,
    pub description: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub user_only: bool,
    /// Pourquoi aucune session Bash ne l'a, en anglais.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_with_bash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<ExtensionServer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionHookState {
    /// Rien n'a été décidé d'elle telle qu'elle est : elle ne part pas.
    Undecided,
    Allowed,
    Refused,
    #[serde(other)]
    Other,
}

/// Une commande qu'une extension veut lancer à un moment donné, avec les droits de l'utilisateur et
/// hors du bac à sable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionHook {
    /// L'empreinte de la commande, de son moment et de tous les fichiers de l'extension.
    pub digest: String,
    /// `SessionStart`, `UserPromptSubmit`, `PreToolUse` ou `PostToolUse`.
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    /// Entière, sur une ligne ; un jeton y est masqué.
    pub command: String,
    pub timeout_ms: u64,
    pub state: ExtensionHookState,
    /// Pour une commande à décider : ce qui avait été dit d'elle dans une version aux fichiers différents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<ExtensionHookDecision>,
    /// Une règle de l'organisation la retient, accord ou pas ; en anglais.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    pub unpinned: Vec<ExtensionUnpinned>,
    /// Pourquoi aucune session Bash ne la lance, en anglais ; `None` : les deux harness la lancent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_with_bash: Option<String>,
}

/// Pourquoi l'empreinte ne couvre pas tout ce qu'un serveur exécute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionUnpinned {
    Fetched,
    Container,
    Remote,
    Data,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionServer {
    pub transport: String,
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Les variables de cette machine qu'il reçoit, par leur nom seul.
    pub variables: Vec<String>,
    pub environment: Vec<ExtensionVariable>,
    pub headers: Vec<String>,
    pub unpinned: Vec<ExtensionUnpinned>,
    /// Une connexion est gardée sur cette machine pour ce service ; absent : le harness ne le dit pas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionVariable {
    pub name: String,
    /// Tel que l'auteur l'a écrit : `${TOKEN}`, jamais la valeur.
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionWhy {
    Agents,
    Hooks,
    /// Le filtre d'un hook ne nomme rien d'ici.
    Matcher,
    Programs,
    Unsupported,
    Moved,
    Name,
    Taken,
    Header,
    Arguments,
    Subfolder,
    UserConfig,
    ClientValue,
    Outside,
    Declaration,
    Layout,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionIgnored {
    pub kind: String,
    pub path: String,
    pub why: ExtensionWhy,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionNotice {
    UnknownField,
    OtherManifest,
    Dependencies,
    Packages,
    SkillName,
    ClientValue,
    DataFolder,
    Unrun,
    /// Des hooks autorisés partent seuls.
    Hooks,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionWarning {
    pub notice: ExtensionNotice,
    pub path: String,
    pub text: String,
}

/// `harness_catalog` : ce qu'une session ouverte dans `folder` peut appeler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCall {
    pub folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct FolderCatalog {
    #[serde(default)]
    pub skills: Vec<CatalogSkill>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CatalogSkill {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `user`, `project`, `system` ou `extension`.
    #[serde(default)]
    pub source: String,
    /// Seul l'utilisateur l'appelle : le modèle ne la connaît pas.
    #[serde(default, rename = "userOnly")]
    pub user_only: bool,
}

impl HarnessClient {
    pub fn extensions(&self) -> HarnessFuture<ExtensionList> {
        self.typed("harness_extensions", Value::Null)
    }
    /// Lit une source sans rien lancer d'elle ; peut durer deux minutes pour un gros dépôt.
    pub fn review_extension(&self, call: ExtensionReviewCall) -> HarnessFuture<ExtensionReview> {
        self.typed("harness_extension_review", encode(&call))
    }
    pub fn install_extension(&self, call: ExtensionInstall) -> HarnessFuture<ExtensionEntry> {
        self.typed("harness_extension_install", encode(&call))
    }
    pub fn set_extension(&self, call: ExtensionSet) -> HarnessFuture<ExtensionEntry> {
        self.typed("harness_extension_set", encode(&call))
    }
    pub fn remove_extension(&self, call: ExtensionRemove) -> HarnessFuture<ExtensionRemoved> {
        self.typed("harness_extension_remove", encode(&call))
    }
    /// Autorise ou refuse une commande, une seule. Renvoyée, la même décision ne change rien.
    pub fn decide_extension_hook(&self, call: ExtensionHookDecide) -> HarnessFuture<ExtensionEntry> {
        self.typed("harness_extension_hook", encode(&call))
    }
    /// Servi par le harness des sessions, Bash compris.
    pub fn catalog(&self, call: CatalogCall) -> HarnessFuture<FolderCatalog> {
        self.typed("harness_catalog", encode(&call))
    }
}

fn encode<T: Serialize>(call: &T) -> Value {
    serde_json::to_value(call).unwrap_or_default()
}
