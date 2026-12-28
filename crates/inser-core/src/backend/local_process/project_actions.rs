//! US20 · Actions de projet : la définition `.inser/actions.json` version 1, sa validation, son
//! empreinte, puis la supervision des seuls processus lancés pour une copie.
//!
//! Le fichier du dépôt ne fait que décrire. Aucun accord n'y est lu : toute clé inconnue est
//! refusée (sauf les annotations `x-…`, sans effet), et le départ exige l'empreinte approuvée côté
//! Inser, recalculée sur le fichier relu juste avant le lancement. Pas de shell : programme et
//! arguments passent tels quels ; un script `.cmd`/`.bat`, que Windows lancerait par `cmd.exe`,
//! est refusé. Le dossier et un programme relatif sont résolus dans la racine canonique de la
//! copie, liens compris. L'environnement se limite à une liste fixe ([`ENV_ALLOWLIST`]) : aucun
//! jeton ni agent SSH ne passe. La sortie conservée est bornée et expurgée ; la durée est bornée ;
//! l'arrêt (poli puis forcé après une grâce) vise l'enfant détenu et son groupe de processus,
//! jamais un PID seul. Après une fermeture d'Inser, un processus connu ne se retrouve que par son
//! PID, sa date de départ et son groupe ([`probe`]).
//!
//! L'état durable (accords, journal des exécutions) vit hors du dépôt, côté `inser-agents`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::process::{Child, Command};
use tokio::sync::Notify;

use crate::i18n::tr;
use crate::tr_format;

use super::{pump, which_in, DRAIN_GRACE};

pub mod manual;

/// Dossier et nom de la définition, relatifs à la racine de la copie.
pub const ACTIONS_DIR: &str = ".inser";
pub const ACTIONS_FILE: &str = "actions.json";
pub const FORMAT_VERSION: u64 = 1;
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_ACTIONS: usize = 32;
pub const MAX_ARGS: usize = 64;
pub const MAX_ARG_BYTES: usize = 4096;
pub const MAX_LABEL_CHARS: usize = 120;
pub const DEFAULT_TIMEOUT_SECS: u64 = 600;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
/// Octets de sortie conservés par exécution (les derniers).
pub const OUTPUT_LIMIT: usize = 64 * 1024;
/// Entre l'arrêt poli et l'arrêt forcé.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// Les seules variables transmises à une action, si elles existent chez Inser.
pub const ENV_ALLOWLIST: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR",
    // Windows.
    "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "TEMP", "TMP", "USERPROFILE", "PATHEXT", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA",
];

/// Clés reconnues ; toute autre clé, hors `x-…`, est refusée.
const FILE_KEYS: &[&str] = &["version", "actions"];
const ACTION_KEYS: &[&str] = &["id", "label", "kind", "program", "args", "cwd", "timeoutSecs", "dependsOn", "trigger"];

// --- Définition -------------------------------------------------------------------------------

/// Rôle d'une action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionKind {
    Setup,
    Run,
    Test,
    Cleanup,
}

impl ActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Run => "run",
            Self::Test => "test",
            Self::Cleanup => "cleanup",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Self::Setup, Self::Run, Self::Test, Self::Cleanup].into_iter().find(|k| k.as_str() == s)
    }
}

/// Déclencheur d'une action. Toute action peut aussi partir à la main.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    Manual,
    /// À la création d'une copie.
    Create,
    /// À la fermeture d'une copie (nettoyage seulement).
    Close,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Create => "create",
            Self::Close => "close",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Self::Manual, Self::Create, Self::Close].into_iter().find(|k| k.as_str() == s)
    }
}

/// Une action validée, valeurs par défaut appliquées. L'ordre des champs fixe l'empreinte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionDef {
    pub id: String,
    pub label: String,
    pub kind: ActionKind,
    /// Nom cherché dans le PATH transmis, ou chemin relatif à la racine de la copie.
    pub program: String,
    pub args: Vec<String>,
    /// Dossier relatif à la racine de la copie (`.` : la racine).
    pub cwd: String,
    pub timeout_secs: u64,
    pub depends_on: Vec<String>,
    pub trigger: Trigger,
}

impl ActionDef {
    /// SHA-256 hexadécimal du contenu normalisé : commande, dossier, rôle, déclencheur, délai,
    /// dépendances et libellé. Un accord n'en vaut que pour cette valeur exacte.
    pub fn fingerprint(&self) -> String {
        let text = serde_json::to_string(self).unwrap_or_default();
        let digest = ring::digest::digest(&ring::digest::SHA256, format!("inser.actions.v{FORMAT_VERSION}\n{text}").as_bytes());
        hex(digest.as_ref())
    }

    /// La commande telle qu'elle part : programme puis arguments, sans interprétation.
    pub fn command_line(&self) -> Vec<String> {
        std::iter::once(self.program.clone()).chain(self.args.iter().cloned()).collect()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Les actions d'une copie, dans l'ordre du fichier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definitions {
    pub actions: Vec<ActionDef>,
    /// SHA-256 des octets du fichier.
    pub digest: String,
}

impl Definitions {
    pub fn get(&self, id: &str) -> Option<&ActionDef> {
        self.actions.iter().find(|a| a.id == id)
    }
}

/// Pourquoi une définition est refusée. Une définition refusée n'autorise que sa lecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefinitionError {
    TooLarge { limit: u64 },
    NotUtf8,
    Syntax(String),
    Version(String),
    UnknownKey { at: String, key: String },
    Missing { at: String, key: String },
    WrongType { at: String, key: String },
    Invalid { action: String, reason: String },
    Duplicate(String),
    UnknownDependency { action: String, dependency: String },
    /// Le cycle, premier identifiant répété à la fin.
    Cycle(Vec<String>),
    TooMany { limit: usize },
    /// Le dossier `.inser` ou le fichier est un lien : il pourrait viser hors de la copie.
    Linked(String),
    Unreadable(String),
}

impl std::fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::TooLarge { limit } => tr_format!("The action file exceeds {limit} bytes.", "Le fichier des actions dépasse {limit} octets."),
            Self::NotUtf8 => tr("The action file is not UTF-8 text.", "Le fichier des actions n’est pas du texte UTF-8.").into(),
            Self::Syntax(e) => tr_format!("The action file is not valid JSON: {e}", "Le fichier des actions n’est pas un JSON valide : {e}"),
            Self::Version(v) => tr_format!(
                "Unsupported action file version {v}. Inser reads version 1.",
                "Version {v} du fichier des actions non prise en charge. Inser lit la version 1."
            ),
            Self::UnknownKey { at, key } => tr_format!(
                "Unknown key “{key}” in {at}. Only “x-” annotations are ignored.",
                "Clé inconnue « {key} » dans {at}. Seules les annotations « x- » sont ignorées."
            ),
            Self::Missing { at, key } => tr_format!("Missing key “{key}” in {at}.", "Clé « {key} » manquante dans {at}."),
            Self::WrongType { at, key } => tr_format!("Wrong type for “{key}” in {at}.", "Type incorrect pour « {key} » dans {at}."),
            Self::Invalid { action, reason } => tr_format!("Action “{action}”: {reason}", "Action « {action} » : {reason}"),
            Self::Duplicate(id) => tr_format!("Action “{id}” is defined twice.", "L’action « {id} » est définie deux fois."),
            Self::UnknownDependency { action, dependency } => tr_format!(
                "Action “{action}” depends on unknown action “{dependency}”.",
                "L’action « {action} » dépend de l’action inconnue « {dependency} »."
            ),
            Self::Cycle(path) => {
                let path = path.join(" → ");
                tr_format!("Actions depend on each other in a cycle: {path}.", "Les actions dépendent les unes des autres en boucle : {path}.")
            }
            Self::TooMany { limit } => tr_format!("More than {limit} actions are defined.", "Plus de {limit} actions sont définies."),
            Self::Linked(what) => tr_format!(
                "{what} is a link. Inser only reads the action file stored in the copy itself.",
                "{what} est un lien. Inser ne lit que le fichier des actions rangé dans la copie elle-même."
            ),
            Self::Unreadable(e) => tr_format!("The action file cannot be read: {e}", "Le fichier des actions est illisible : {e}"),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for DefinitionError {}

fn action_at(index: usize) -> String {
    tr_format!("action {}", "action {}", index + 1)
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str], at: &str) -> std::result::Result<(), DefinitionError> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) && !key.starts_with("x-") {
            return Err(DefinitionError::UnknownKey { at: at.into(), key: key.clone() });
        }
    }
    Ok(())
}

fn text<'a>(object: &'a Map<String, Value>, key: &str, at: &str) -> std::result::Result<Option<&'a str>, DefinitionError> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(DefinitionError::WrongType { at: at.into(), key: key.into() }),
    }
}

fn texts(object: &Map<String, Value>, key: &str, at: &str) -> std::result::Result<Vec<String>, DefinitionError> {
    match object.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(|| DefinitionError::WrongType { at: at.into(), key: key.into() }))
            .collect(),
        Some(_) => Err(DefinitionError::WrongType { at: at.into(), key: key.into() }),
    }
}

fn invalid(action: &str, reason: String) -> DefinitionError {
    DefinitionError::Invalid { action: action.into(), reason }
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Un chemin relatif qui reste sous la racine : ni absolu, ni lecteur, ni `..`, ni `\`, ni `~`.
fn relative_problem(path: &str) -> Option<String> {
    if path.is_empty() {
        return Some(tr("the path is empty", "le chemin est vide").into());
    }
    if has_control(path) {
        return Some(tr("the path contains a control character", "le chemin contient un caractère de contrôle").into());
    }
    let drive = path.len() >= 2 && path.as_bytes()[1] == b':';
    if path.starts_with('/') || path.starts_with('~') || path.contains('\\') || drive || Path::new(path).is_absolute() {
        return Some(tr_format!(
            "“{path}” must be relative to the copy, with “/” separators",
            "« {path} » doit être relatif à la copie, avec des séparateurs « / »"
        ));
    }
    if Path::new(path).components().any(|c| matches!(c, Component::ParentDir)) {
        return Some(tr_format!("“{path}” leaves the copy", "« {path} » sort de la copie"));
    }
    None
}

fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// Un script que Windows lancerait par l'interpréteur de commandes (shell implicite).
fn implicit_shell(program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    lower.ends_with(".cmd") || lower.ends_with(".bat")
}

fn parse_action(index: usize, value: &Value) -> std::result::Result<ActionDef, DefinitionError> {
    let at = action_at(index);
    let Value::Object(object) = value else {
        return Err(DefinitionError::WrongType { at: tr("actions", "actions").into(), key: (index + 1).to_string() });
    };
    check_keys(object, ACTION_KEYS, &at)?;
    fn required<'a>(object: &'a Map<String, Value>, key: &str, at: &str) -> std::result::Result<&'a str, DefinitionError> {
        text(object, key, at)?.ok_or_else(|| DefinitionError::Missing { at: at.into(), key: key.into() })
    }
    let id = required(object, "id", &at)?.to_string();
    if !valid_id(&id) {
        return Err(invalid(&id, tr(
            "the identifier uses lowercase letters, digits, “.”, “_” or “-” (64 at most)",
            "l’identifiant n’utilise que minuscules, chiffres, « . », « _ » ou « - » (64 au plus)",
        ).into()));
    }
    let label = text(object, "label", &at)?.unwrap_or(&id).trim().to_string();
    if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS || has_control(&label) {
        return Err(invalid(&id, tr_format!(
            "the label must be 1 to {MAX_LABEL_CHARS} characters without control characters",
            "le libellé doit compter de 1 à {MAX_LABEL_CHARS} caractères, sans caractère de contrôle"
        )));
    }
    let kind_text = required(object, "kind", &at)?;
    let kind = ActionKind::parse(kind_text).ok_or_else(|| invalid(&id, tr_format!(
        "unknown role “{kind_text}” (setup, run, test or cleanup)",
        "rôle « {kind_text} » inconnu (setup, run, test ou cleanup)"
    )))?;
    let trigger_text = text(object, "trigger", &at)?.unwrap_or("manual");
    let trigger = Trigger::parse(trigger_text).ok_or_else(|| invalid(&id, tr_format!(
        "unknown trigger “{trigger_text}” (manual, create or close)",
        "déclencheur « {trigger_text} » inconnu (manual, create ou close)"
    )))?;
    if (trigger == Trigger::Close) != (kind == ActionKind::Cleanup) && trigger != Trigger::Manual {
        return Err(invalid(&id, tr(
            "only a cleanup runs when a copy closes, and a cleanup never runs when a copy is created",
            "seul un nettoyage part à la fermeture d’une copie, et un nettoyage ne part jamais à sa création",
        ).into()));
    }
    let program = required(object, "program", &at)?.to_string();
    if program.is_empty() || program.len() > 1024 || program.chars().any(char::is_whitespace) {
        return Err(invalid(&id, tr(
            "the program is one name or relative path, without spaces. Put options in “args”.",
            "le programme est un nom ou un chemin relatif, sans espace. Les options vont dans « args ».",
        ).into()));
    }
    if program.contains('/') || program.contains('\\') || Path::new(&program).is_absolute() || program.as_bytes().get(1) == Some(&b':') {
        if let Some(reason) = relative_problem(&program) {
            return Err(invalid(&id, reason));
        }
    } else if has_control(&program) {
        return Err(invalid(&id, tr("the program contains a control character", "le programme contient un caractère de contrôle").into()));
    }
    if implicit_shell(&program) {
        return Err(invalid(&id, tr(
            "“.cmd” and “.bat” scripts run through the command shell. Inser starts programs without a shell.",
            "les scripts « .cmd » et « .bat » passent par l’interpréteur de commandes. Inser lance les programmes sans shell.",
        ).into()));
    }
    let args = texts(object, "args", &at)?;
    if args.len() > MAX_ARGS || args.iter().any(|a| a.len() > MAX_ARG_BYTES || a.contains('\0')) {
        return Err(invalid(&id, tr_format!(
            "at most {MAX_ARGS} arguments of {MAX_ARG_BYTES} bytes, without NUL characters",
            "au plus {MAX_ARGS} arguments de {MAX_ARG_BYTES} octets, sans caractère NUL"
        )));
    }
    let cwd = text(object, "cwd", &at)?.unwrap_or(".").to_string();
    if let Some(reason) = relative_problem(&cwd) {
        return Err(invalid(&id, reason));
    }
    let timeout_secs = match object.get("timeoutSecs") {
        None => DEFAULT_TIMEOUT_SECS,
        Some(v) => v.as_u64().ok_or_else(|| DefinitionError::WrongType { at: at.clone(), key: "timeoutSecs".into() })?,
    };
    if !(1..=MAX_TIMEOUT_SECS).contains(&timeout_secs) {
        return Err(invalid(&id, tr_format!(
            "the time limit is between 1 and {MAX_TIMEOUT_SECS} seconds",
            "la durée maximale est comprise entre 1 et {MAX_TIMEOUT_SECS} secondes"
        )));
    }
    let depends_on = texts(object, "dependsOn", &at)?;
    let unique: HashSet<&String> = depends_on.iter().collect();
    if unique.len() != depends_on.len() {
        return Err(invalid(&id, tr("a dependency is listed twice", "une dépendance figure deux fois").into()));
    }
    Ok(ActionDef { id, label, kind, program, args, cwd, timeout_secs, depends_on, trigger })
}

/// Un cycle de dépendances, s'il y en a un (premier identifiant répété à la fin).
fn find_cycle(actions: &[ActionDef]) -> Option<Vec<String>> {
    let deps: HashMap<&str, &[String]> = actions.iter().map(|a| (a.id.as_str(), a.depends_on.as_slice())).collect();
    // 0 : non vu, 1 : en cours, 2 : fini.
    let mut state: HashMap<&str, u8> = HashMap::new();
    fn visit<'a>(id: &'a str, deps: &HashMap<&'a str, &'a [String]>, state: &mut HashMap<&'a str, u8>, path: &mut Vec<&'a str>) -> Option<Vec<String>> {
        match state.get(id) {
            Some(2) => return None,
            Some(1) => {
                let start = path.iter().position(|p| *p == id).unwrap_or(0);
                let mut cycle: Vec<String> = path[start..].iter().map(|s| s.to_string()).collect();
                cycle.push(id.to_string());
                return Some(cycle);
            }
            _ => {}
        }
        state.insert(id, 1);
        path.push(id);
        for dep in deps.get(id).copied().unwrap_or_default() {
            if let Some(cycle) = visit(dep.as_str(), deps, state, path) {
                return Some(cycle);
            }
        }
        path.pop();
        state.insert(id, 2);
        None
    }
    for action in actions {
        if let Some(cycle) = visit(&action.id, &deps, &mut state, &mut Vec::new()) {
            return Some(cycle);
        }
    }
    None
}

/// Lit et valide une définition version 1. Pur.
pub fn parse_definitions(bytes: &[u8]) -> std::result::Result<Definitions, DefinitionError> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(DefinitionError::TooLarge { limit: MAX_FILE_BYTES });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| DefinitionError::NotUtf8)?;
    let value: Value = serde_json::from_str(text).map_err(|e| DefinitionError::Syntax(e.to_string()))?;
    let root_at = tr("the file", "le fichier").to_string();
    let Value::Object(root) = &value else {
        return Err(DefinitionError::WrongType { at: root_at, key: "$".into() });
    };
    check_keys(root, FILE_KEYS, &root_at)?;
    match root.get("version") {
        None => return Err(DefinitionError::Missing { at: root_at, key: "version".into() }),
        Some(v) if v.as_u64() == Some(FORMAT_VERSION) => {}
        Some(v) => return Err(DefinitionError::Version(v.to_string())),
    }
    let items = match root.get("actions") {
        None => return Err(DefinitionError::Missing { at: root_at, key: "actions".into() }),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(DefinitionError::WrongType { at: root_at, key: "actions".into() }),
    };
    if items.len() > MAX_ACTIONS {
        return Err(DefinitionError::TooMany { limit: MAX_ACTIONS });
    }
    let actions = items.iter().enumerate().map(|(i, v)| parse_action(i, v)).collect::<std::result::Result<Vec<_>, _>>()?;
    let mut seen = HashSet::new();
    for action in &actions {
        if !seen.insert(action.id.as_str()) {
            return Err(DefinitionError::Duplicate(action.id.clone()));
        }
    }
    for action in &actions {
        if let Some(dep) = action.depends_on.iter().find(|d| !seen.contains(d.as_str())) {
            return Err(DefinitionError::UnknownDependency { action: action.id.clone(), dependency: dep.clone() });
        }
    }
    if let Some(cycle) = find_cycle(&actions) {
        return Err(DefinitionError::Cycle(cycle));
    }
    let digest = hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    Ok(Definitions { actions, digest })
}

// --- Lecture et vérification sur le disque ----------------------------------------------------

/// Pourquoi une action ne peut pas partir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    /// Racine de la copie introuvable ou incertaine.
    Root(String),
    Definition(DefinitionError),
    /// Aucune définition dans la copie.
    Missing,
    UnknownAction(String),
    /// La définition a changé depuis l'accord : relecture requise.
    Changed { action: String },
    /// Le dossier de l'action est introuvable.
    Folder(String),
    OutsideRoot(String),
    Program(String),
    Spawn(String),
    /// La plateforme ne permet pas de vérifier l'identité du processus.
    Unsupported,
    /// Le processus n'est plus celui qui a été lancé.
    NotOwned,
}

impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Root(e) => tr_format!("The copy folder is unavailable: {e}", "Le dossier de la copie est indisponible : {e}"),
            Self::Definition(e) => e.to_string(),
            Self::Missing => tr("This copy has no .inser/actions.json file.", "Cette copie n’a pas de fichier .inser/actions.json.").into(),
            Self::UnknownAction(id) => tr_format!("Action “{id}” is no longer defined.", "L’action « {id} » n’est plus définie."),
            Self::Changed { action } => tr_format!(
                "Action “{action}” changed since it was approved. Review it before running it.",
                "L’action « {action} » a changé depuis son approbation. Relis-la avant de la lancer."
            ),
            Self::Folder(p) => tr_format!("Action folder not found: {p}", "Dossier de l’action introuvable : {p}"),
            Self::OutsideRoot(p) => tr_format!("{p} is outside the copy.", "{p} est hors de la copie."),
            Self::Program(p) => tr_format!("Program not found or not executable: {p}", "Programme introuvable ou non exécutable : {p}"),
            Self::Spawn(e) => tr_format!("The action could not start: {e}", "L’action n’a pas pu démarrer : {e}"),
            Self::Unsupported => tr(
                "This system cannot confirm the process identity. Check it yourself.",
                "Ce système ne permet pas de confirmer l’identité du processus. Vérifie-la toi-même.",
            )
            .into(),
            Self::NotOwned => tr(
                "This process is no longer the one Inser started. Nothing was stopped.",
                "Ce processus n’est plus celui lancé par Inser. Rien n’a été arrêté.",
            )
            .into(),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for ActionError {}

/// Chemin canonique d'un dossier existant (identité locale d'une copie ou d'un projet).
pub fn canonical_root(path: &Path) -> std::result::Result<PathBuf, ActionError> {
    let root = std::fs::canonicalize(path).map_err(|e| ActionError::Root(format!("{}: {e}", path.display())))?;
    if !root.is_dir() {
        return Err(ActionError::Root(tr_format!("{} is not a folder", "{} n’est pas un dossier", root.display())));
    }
    Ok(root)
}

/// La définition de la copie `root`, lue telle qu'elle est sur le disque ; `None` sans fichier.
pub fn read_definitions(root: &Path) -> std::result::Result<Option<Definitions>, ActionError> {
    let root = canonical_root(root)?;
    let dir = root.join(ACTIONS_DIR);
    match std::fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ActionError::Definition(DefinitionError::Unreadable(e.to_string()))),
        Ok(m) if m.file_type().is_symlink() => return Err(ActionError::Definition(DefinitionError::Linked(ACTIONS_DIR.into()))),
        Ok(m) if !m.is_dir() => return Ok(None),
        Ok(_) => {}
    }
    let path = dir.join(ACTIONS_FILE);
    let shown = format!("{ACTIONS_DIR}/{ACTIONS_FILE}");
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ActionError::Definition(DefinitionError::Unreadable(e.to_string()))),
        Ok(m) if m.file_type().is_symlink() => return Err(ActionError::Definition(DefinitionError::Linked(shown))),
        Ok(m) if !m.is_file() => return Err(ActionError::Definition(DefinitionError::Unreadable(shown))),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| ActionError::Definition(DefinitionError::Unreadable(e.to_string())))?;
    parse_definitions(&bytes).map(Some).map_err(ActionError::Definition)
}

/// Garde les seules variables de [`ENV_ALLOWLIST`] (sans tenir compte de la casse sous Windows),
/// en texte valide, triées par nom.
pub fn limited_env<I>(vars: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    let mut out: Vec<(String, String)> = vars
        .into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, _)| {
            if cfg!(windows) {
                ENV_ALLOWLIST.iter().any(|a| a.eq_ignore_ascii_case(k))
            } else {
                ENV_ALLOWLIST.contains(&k.as_str())
            }
        })
        .collect();
    out.sort();
    out
}

/// Tout ce qu'il faut pour lancer une action, vérifié sur le disque juste avant le départ.
#[derive(Debug, Clone)]
pub struct VerifiedLaunch {
    pub root: PathBuf,
    pub action: ActionDef,
    pub fingerprint: String,
    /// Chemin absolu du programme résolu.
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
    pub stop_grace: Duration,
    pub output_limit: usize,
}

fn is_executable(path: &Path) -> bool {
    super::is_executable(path)
}

/// Relit la définition de la copie, exige l'empreinte approuvée, puis résout dossier et
/// programme dans la racine canonique. Aucun effet : rien n'est lancé.
pub fn verify_launch(root: &Path, action_id: &str, approved: &str) -> std::result::Result<VerifiedLaunch, ActionError> {
    let root = canonical_root(root)?;
    let defs = read_definitions(&root)?.ok_or(ActionError::Missing)?;
    let action = defs.get(action_id).cloned().ok_or_else(|| ActionError::UnknownAction(action_id.into()))?;
    let fingerprint = action.fingerprint();
    if fingerprint != approved {
        return Err(ActionError::Changed { action: action.id.clone() });
    }
    let wanted = root.join(&action.cwd);
    let cwd = std::fs::canonicalize(&wanted).map_err(|_| ActionError::Folder(action.cwd.clone()))?;
    if !cwd.starts_with(&root) {
        return Err(ActionError::OutsideRoot(action.cwd.clone()));
    }
    if !cwd.is_dir() {
        return Err(ActionError::Folder(action.cwd.clone()));
    }
    let env = limited_env(std::env::vars_os());
    let program = if action.program.contains('/') {
        let path = std::fs::canonicalize(root.join(&action.program)).map_err(|_| ActionError::Program(action.program.clone()))?;
        if !path.starts_with(&root) {
            return Err(ActionError::OutsideRoot(action.program.clone()));
        }
        path
    } else {
        let path_var = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| OsString::from(v));
        which_in(&action.program, path_var.as_deref()).ok_or_else(|| ActionError::Program(action.program.clone()))?
    };
    if !is_executable(&program) || implicit_shell(&program.to_string_lossy()) {
        return Err(ActionError::Program(action.program.clone()));
    }
    Ok(VerifiedLaunch {
        timeout: Duration::from_secs(action.timeout_secs),
        root,
        action,
        fingerprint,
        program,
        cwd,
        env,
        stop_grace: STOP_GRACE,
        output_limit: OUTPUT_LIMIT,
    })
}

// --- Expurgation ------------------------------------------------------------------------------

const SECRET_PREFIXES: &[&str] = &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "sk-", "AKIA", "npm_"];
const SECRET_KEYS: &[&str] = &["password", "passwd", "secret", "token", "apikey", "api_key", "api-key", "private_key", "credential"];
const REDACTED: &str = "[redacted]";

fn secret_key(key: &str) -> bool {
    let key = key.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
    !key.is_empty() && SECRET_KEYS.iter().any(|s| key.contains(s))
}

fn secret_word(word: &str) -> bool {
    let core = word.trim_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
    SECRET_PREFIXES.iter().any(|p| {
        core.strip_prefix(p).is_some_and(|rest| rest.len() >= 16 && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    })
}

/// Masque les valeurs qui ressemblent à des secrets : `clé=valeur` ou `clé: valeur` pour une clé
/// sensible, `Bearer …`, préfixes connus de jetons. Les fins de ligne et espaces sont gardés.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let mut previous: Option<String> = None;
        let mut rest = line;
        while !rest.is_empty() {
            let space = rest.find(|c: char| !c.is_whitespace()).unwrap_or(rest.len());
            out.push_str(&rest[..space]);
            rest = &rest[space..];
            if rest.is_empty() {
                break;
            }
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let word = &rest[..end];
            rest = &rest[end..];
            let after_secret_key = previous.as_deref().is_some_and(|p| (p.ends_with(':') && secret_key(p)) || p.eq_ignore_ascii_case("bearer"));
            if after_secret_key || secret_word(word) {
                out.push_str(REDACTED);
            } else if let Some(at) = word.find('=').filter(|&i| secret_key(&word[..i]) && i + 1 < word.len()) {
                out.push_str(&word[..=at]);
                out.push_str(REDACTED);
            } else if let Some(at) = word.find(':').filter(|&i| i + 1 < word.len() && secret_key(&word[..i]) && !word[i + 1..].starts_with('/')) {
                out.push_str(&word[..=at]);
                out.push_str(REDACTED);
            } else {
                out.push_str(word);
            }
            previous = Some(word.to_string());
        }
    }
    out
}

// --- Supervision ------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Comment une exécution s'est terminée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ending {
    /// Fin du programme, avec son code.
    Exited,
    /// Arrêtée au délai maximal.
    TimedOut,
    /// Arrêtée à la demande d'Inser (bouton, fermeture).
    Stopped,
    /// Terminée par un signal venu d'ailleurs.
    Signaled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutcome {
    pub ending: Ending,
    pub code: Option<i32>,
    /// Le signal qui a mis fin au processus (Unix), qu'il vienne d'Inser ou d'ailleurs.
    pub signal: Option<i32>,
    /// L'attente de la fin a échoué (enfant récolté ailleurs) : la fin est `Signaled` sans signal
    /// connu, et plus rien n'a été envoyé à ce PID.
    pub wait_error: Option<String>,
    pub duration_ms: u64,
    /// Derniers octets de sortie (stdout et stderr mêlés), expurgés.
    pub output: String,
    pub truncated: bool,
    pub total_bytes: u64,
}

impl ActionOutcome {
    pub fn success(&self) -> bool {
        self.ending == Ending::Exited && self.code == Some(0)
    }
}

/// Reçoit le déroulé d'une exécution, depuis une tâche quelconque.
pub trait ActionSink: Send + Sync {
    /// Le processus est parti : PID et date de départ (identité pour une reprise).
    fn started(&self, pid: Option<u32>, marker: Option<i64>);
    /// Sortie au fil de l'eau (non expurgée : la vue la borne et ne la conserve pas).
    fn output(&self, stream: Stream, data: &[u8]);
    /// Appelé une seule fois.
    fn finished(&self, outcome: ActionOutcome);
}

/// Les derniers octets d'une sortie.
struct Tail {
    bytes: Vec<u8>,
    limit: usize,
    total: u64,
    truncated: bool,
}

impl Tail {
    fn push(&mut self, data: &[u8]) {
        self.total += data.len() as u64;
        self.bytes.extend_from_slice(data);
        if self.bytes.len() > self.limit.saturating_mul(2).max(1) {
            let cut = self.bytes.len() - self.limit;
            self.bytes.drain(..cut);
            self.truncated = true;
        }
    }

    fn finish(&mut self) -> (String, bool) {
        if self.bytes.len() > self.limit {
            let cut = self.bytes.len() - self.limit;
            self.bytes.drain(..cut);
            self.truncated = true;
        }
        (redact(&String::from_utf8_lossy(&self.bytes)), self.truncated)
    }
}

/// Une exécution en cours, détenue par Inser. La lâcher l'arrête.
pub struct RunningAction {
    pid: Option<u32>,
    marker: Option<i64>,
    stop: Arc<Notify>,
    done: Arc<AtomicBool>,
}

impl RunningAction {
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn marker(&self) -> Option<i64> {
        self.marker
    }

    /// Arrêt poli, puis forcé après la grâce. Ne vise que cet enfant et son groupe.
    pub fn stop(&self) {
        self.stop.notify_one();
    }

    pub fn finished(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
}

impl Drop for RunningAction {
    fn drop(&mut self) {
        self.stop.notify_one();
    }
}

#[derive(Clone, Copy)]
enum Signal {
    Term,
    Kill,
}

/// Signale le groupe de l'enfant tant qu'il n'est pas récolté : son PID ne peut pas avoir été
/// réattribué. Ailleurs que sur macOS, seul l'arrêt forcé de l'enfant direct est disponible.
fn signal_group(child: &Child, signal: Signal) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(pid) = child.id() {
        let sig = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        return unsafe { libc::killpg(pid as libc::pid_t, sig) } == 0;
    }
    let _ = (child, signal);
    false
}

/// Le numéro du signal qui a terminé le processus : sans lui, une fin « signalée » ne dit pas
/// d'où elle vient.
fn end_signal(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

/// L'enfant détenu, tel que la supervision le voit : la poignée tokio, ou un double en test.
trait Owned: Send + 'static {
    /// Le PID, pour l'arrêt de l'arbre sous Windows.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn id(&self) -> Option<u32>;
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>>;
    fn wait(&mut self) -> impl std::future::Future<Output = std::io::Result<ExitStatus>> + Send + '_;
    /// Signale le groupe de l'enfant ; vrai si le signal est parti.
    fn signal(&mut self, signal: Signal) -> bool;
    fn start_kill(&mut self) -> std::io::Result<()>;
    /// Lâche la poignée sans aucun signal.
    fn abandon(self);
}

impl Owned for Child {
    fn id(&self) -> Option<u32> {
        Child::id(self)
    }

    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        Child::try_wait(self)
    }

    fn wait(&mut self) -> impl std::future::Future<Output = std::io::Result<ExitStatus>> + Send + '_ {
        Child::wait(self)
    }

    fn signal(&mut self, signal: Signal) -> bool {
        signal_group(self, signal)
    }

    fn start_kill(&mut self) -> std::io::Result<()> {
        Child::start_kill(self)
    }

    fn abandon(self) {
        // Détruite, la poignée enverrait SIGKILL (`kill_on_drop`) : tokio ne la tient pour finie
        // qu'après une attente réussie. Elle est oubliée, sans signal ni attente ; seule une petite
        // allocation reste.
        std::mem::forget(self);
    }
}

/// Arrêt poli, puis forcé. Une attente en échec arrête tout : l'enfant a été récolté ailleurs et
/// son PID peut déjà nommer un autre processus.
async fn terminate<C: Owned>(child: &mut C, grace: Duration) -> std::io::Result<ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    if child.signal(Signal::Term) {
        if let Ok(status) = tokio::time::timeout(grace, child.wait()).await {
            return status;
        }
    }
    #[cfg(windows)]
    super::kill_tree(child.id()).await;
    child.signal(Signal::Kill);
    let _ = child.start_kill();
    child.wait().await
}

/// Attend la fin de l'enfant, ou l'arrête au délai ou à la demande. Après une attente en échec, la
/// poignée est lâchée sans aucun signal.
async fn supervise<C: Owned>(mut child: C, timeout: Duration, grace: Duration, stop: Arc<Notify>) -> (Ending, std::io::Result<ExitStatus>) {
    let (ending, status) = tokio::select! {
        status = child.wait() => (Ending::Exited, status),
        _ = tokio::time::sleep(timeout) => (Ending::TimedOut, terminate(&mut child, grace).await),
        _ = stop.notified() => (Ending::Stopped, terminate(&mut child, grace).await),
    };
    if status.is_err() {
        child.abandon();
    }
    (ending, status)
}

/// Lance l'action vérifiée : sans shell, environnement vidé puis réduit, entrée fermée, groupe de
/// processus propre. À appeler dans le runtime tokio.
pub fn start(launch: VerifiedLaunch, sink: Arc<dyn ActionSink>) -> std::result::Result<RunningAction, ActionError> {
    let mut command = Command::new(&launch.program);
    command
        .args(&launch.action.args)
        .current_dir(&launch.cwd)
        .env_clear()
        .envs(launch.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(super::CREATE_NO_WINDOW);
    let mut child = command.spawn().map_err(|e| ActionError::Spawn(e.to_string()))?;
    let started = Instant::now();
    let pid = child.id();
    let marker = pid.and_then(process_start_marker);
    sink.started(pid, marker);

    let tail = Arc::new(StdMutex::new(Tail { bytes: Vec::new(), limit: launch.output_limit, total: 0, truncated: false }));
    let deliver = |stream: Stream| {
        let (sink, tail) = (sink.clone(), tail.clone());
        move |data: &[u8]| {
            if let Ok(mut t) = tail.lock() {
                t.push(data);
            }
            sink.output(stream, data);
        }
    };
    let out = pump(child.stdout.take(), deliver(Stream::Stdout));
    let err = pump(child.stderr.take(), deliver(Stream::Stderr));

    let stop = Arc::new(Notify::new());
    let done = Arc::new(AtomicBool::new(false));
    let (task_stop, task_done) = (stop.clone(), done.clone());
    let (timeout, grace) = (launch.timeout, launch.stop_grace);
    tokio::spawn(async move {
        let (ending, status) = supervise(child, timeout, grace, task_stop).await;
        let wait_error = status.as_ref().err().map(|e| {
            tr_format!(
                "Inser could not read how the process ended ({e}). No signal was sent to it afterwards.",
                "Inser n’a pas pu lire la fin du processus ({e}). Aucun signal ne lui a été envoyé ensuite."
            )
        });
        let status = status.ok();
        let _ = tokio::time::timeout(DRAIN_GRACE, out).await;
        let _ = tokio::time::timeout(DRAIN_GRACE, err).await;
        let code = status.and_then(|s| s.code());
        let signal = status.and_then(end_signal);
        let ending = if ending == Ending::Exited && code.is_none() { Ending::Signaled } else { ending };
        let (output, truncated, total_bytes) = match tail.lock() {
            Ok(mut t) => {
                let (output, truncated) = t.finish();
                (output, truncated, t.total)
            }
            Err(_) => (String::new(), true, 0),
        };
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        task_done.store(true, Ordering::SeqCst);
        sink.finished(ActionOutcome { ending, code, signal, wait_error, duration_ms, output, truncated, total_bytes });
    });
    Ok(RunningAction { pid, marker, stop, done })
}

// --- Identité d'un processus après réouverture ------------------------------------------------

/// Ce qu'on sait d'un processus connu par son PID et sa date de départ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Probe {
    /// Toujours là : même PID, même date de départ, chef de son groupe.
    Alive,
    /// Fini, ou PID repris par un autre processus.
    Gone,
    /// Impossible à vérifier sur ce système.
    Unknown,
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: u32) -> std::result::Result<libc::proc_bsdinfo, std::io::Error> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    if read == size { Ok(info) } else { Err(std::io::Error::last_os_error()) }
}

/// Date de départ du processus, en microsecondes depuis l'époque (macOS).
pub fn process_start_marker(pid: u32) -> Option<i64> {
    #[cfg(target_os = "macos")]
    {
        let info = bsd_info(pid).ok()?;
        Some((info.pbi_start_tvsec as i64).saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec as i64))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

/// Retrouve un processus lancé par Inser avant une fermeture. Rien n'est signalé.
pub fn probe(pid: u32, marker: i64) -> Probe {
    #[cfg(target_os = "macos")]
    {
        match bsd_info(pid) {
            Ok(info) => {
                let start = (info.pbi_start_tvsec as i64).saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec as i64);
                if start == marker && info.pbi_pgid == pid { Probe::Alive } else { Probe::Gone }
            }
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Probe::Gone,
            Err(_) => Probe::Unknown,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, marker);
        Probe::Unknown
    }
}

/// Arrêt poli d'un processus retrouvé, après revérification de son identité et de son groupe.
pub fn stop_found(pid: u32, marker: i64) -> std::result::Result<(), ActionError> {
    match probe(pid, marker) {
        Probe::Alive => {
            #[cfg(target_os = "macos")]
            {
                if unsafe { libc::killpg(pid as libc::pid_t, libc::SIGTERM) } == 0 {
                    return Ok(());
                }
                Err(ActionError::Spawn(std::io::Error::last_os_error().to_string()))
            }
            #[cfg(not(target_os = "macos"))]
            Err(ActionError::Unsupported)
        }
        Probe::Gone => Err(ActionError::NotOwned),
        Probe::Unknown => Err(ActionError::Unsupported),
    }
}

#[cfg(test)]
mod tests;
