//! Les règles d'une organisation sur cette machine (DEV-INS-312) : un fichier de l'administrateur,
//! hors de tout réglage et de toute variable. Les moteurs l'appliquent à chaque tour ; Inser lit le
//! même fichier, avec les mêmes cas (`policy/cases.json`, copié d'Orcharness), pour ce qu'il est
//! seul à faire : ses mises à jour et l'accès à distance, et pour refuser un moteur qui ignorerait
//! ces règles.
//!
//! Relu à chaque question : une règle retirée rend son choix à l'utilisateur sans relancer Inser.
//! Un fichier illisible ferme ces actions, comme il arrête les tours : rien n'est deviné.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::i18n::tr;
use crate::tr_format;

/// La seule version du fichier que cette construction lit.
const SCHEMA: u64 = 1;
const MAX_BYTES: u64 = 64 * 1024;
/// Où l'administrateur le pose.
pub const PATH: &str = if cfg!(target_os = "macos") { "/Library/Application Support/Inser/policy.json" } else { "/etc/inser/policy.json" };
const KEYS: [&str; 10] = ["schema", "organization", "engines", "maxMode", "network", "hostCommands", "mcp", "remote", "updates", "audit"];
/// Durée du journal d'audit, en jours : par défaut, au moins, au plus.
const RETENTION: (u32, u32, u32) = (365, 30, 1095);

/// Où en sont les règles d'un moteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyState {
    None,
    Applied,
    /// Le fichier est là et ne se lit pas : aucun tour ne part.
    Invalid,
    /// Le fichier n'est plus celui lu au démarrage du moteur : aucun tour avant son redémarrage.
    Changed,
    /// Un état d'un moteur plus récent : traité comme une règle illisible.
    #[serde(other)]
    Other,
}

/// Du plus étroit au plus large.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyMode {
    Plan,
    Auto,
    Full,
}

impl PolicyMode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Auto => "auto",
            Self::Full => "full",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Self::Plan, Self::Auto, Self::Full].into_iter().find(|mode| mode.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyNetwork {
    Cards,
    Registries,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyOff {
    Off,
}

/// Un serveur MCP permis, tel que la règle le décrit. Jamais la valeur d'une variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyServer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub environment: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyAudit {
    pub retention_days: u32,
}

/// Les règles. Une clé absente laisse son choix à l'utilisateur.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRules {
    /// `claude`, `codex`, `grok`, `opencode`, `claude:api`, `claude:openrouter`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engines: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mode: Option<PolicyMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<PolicyNetwork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_commands: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<BTreeMap<String, PolicyServer>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<PolicyOff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updates: Option<PolicyOff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<PolicyAudit>,
}

const ENGINES: [&str; 6] = ["claude", "codex", "grok", "opencode", "claude:api", "claude:openrouter"];

impl PolicyRules {
    /// Le moteur `name`, écrit comme dans `engines` (`claude`, `claude:api`…), est permis.
    pub fn allows_engine(&self, name: &str) -> bool {
        self.engines.as_ref().is_none_or(|engines| engines.iter().any(|allowed| allowed == name))
    }

    /// Une connexion au moins de ce moteur est permise.
    pub fn may_run(&self, engine: &str) -> bool {
        self.engines.as_ref().is_none_or(|engines| engines.iter().any(|allowed| allowed.split(':').next() == Some(engine)))
    }

    pub fn allows_mode(&self, mode: PolicyMode) -> bool {
        self.max_mode.is_none_or(|most| mode <= most)
    }

    /// Un mode sous Yolo promet le bac à sable : rien ne part sans lui.
    pub fn needs_sandbox(&self) -> bool {
        self.max_mode.is_some_and(|most| most < PolicyMode::Full)
    }

    /// La clé de la règle qui refuserait ce départ.
    #[cfg(test)]
    fn refused(&self, engine: &str, mode: PolicyMode, unconfined: bool) -> Option<&'static str> {
        if !self.allows_engine(engine) {
            return Some("engines");
        }
        (!self.allows_mode(mode) || (unconfined && self.needs_sandbox())).then_some("maxMode")
    }
}

/// Ce qui ne va pas dans le fichier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyProblem {
    /// La clé fautive, ou `file` pour le fichier lui-même.
    pub key: String,
    /// Une phrase en anglais, sans la valeur d'une variable.
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuditState {
    Open,
    NearlyFull,
    /// Il ne s'écrit plus : aucun tour ne part.
    Closed,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditStatus {
    pub state: AuditState,
    pub bytes: u64,
    pub limit_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `harness_policy` : les règles qu'applique un moteur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyView {
    pub state: PolicyState,
    pub organization: Option<String>,
    pub digest: Option<String>,
    pub rules: Option<PolicyRules>,
    pub problem: Option<PolicyProblem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<AuditStatus>,
}

/// Où se lisent les règles, et à qui elles doivent être : `root`, depuis la racine du disque. Un
/// essai donne ici son propre dossier, par une valeur, jamais par l'environnement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    path: PathBuf,
    owner: u32,
    /// Le plus haut dossier contrôlé.
    top: PathBuf,
}

impl Source {
    fn system() -> Option<Self> {
        cfg!(any(target_os = "macos", target_os = "linux")).then(|| Self { path: PATH.into(), owner: 0, top: "/".into() })
    }

    /// Le fichier de l'administrateur. Sous `automation` seulement, `INSER_POLICY_FILE` désigne celui
    /// d'un scénario : une construction publiée ne regarde pas cette variable.
    fn current() -> Option<Self> {
        #[cfg(all(feature = "automation", any(target_os = "macos", target_os = "linux")))]
        if let Some(path) = std::env::var_os("INSER_POLICY_FILE").map(PathBuf::from).filter(|path| path.is_absolute()) {
            use std::os::unix::fs::MetadataExt;
            let top = path.parent()?.to_path_buf();
            let owner = std::fs::metadata(&top).map(|info| info.uid()).unwrap_or(0);
            return Some(Self { path, owner, top });
        }
        Self::system()
    }
}

#[cfg(test)]
thread_local! {
    static FORCED: std::cell::RefCell<Option<PolicyView>> = const { std::cell::RefCell::new(None) };
}

/// `run` comme si le fichier de l'administrateur contenait `text`, sur ce fil seulement.
#[cfg(test)]
pub(crate) fn with_rules<R>(text: &str, run: impl FnOnce() -> R) -> R {
    let (organization, rules) = parse(text.as_bytes()).unwrap();
    let view = PolicyView { state: PolicyState::Applied, organization: Some(organization), rules: Some(rules), ..none() };
    let before = FORCED.replace(Some(view));
    let out = run();
    FORCED.set(before);
    out
}

/// Les règles de cette machine, relues maintenant. `state` : `none`, `applied` ou `invalid`.
pub fn read() -> PolicyView {
    #[cfg(test)]
    if let Some(forced) = FORCED.with_borrow(Clone::clone) {
        return forced;
    }
    Source::current().map_or_else(none, |source| read_at(&source))
}

fn none() -> PolicyView {
    PolicyView { state: PolicyState::None, organization: None, digest: None, rules: None, problem: None, audit: None }
}

pub fn read_at(source: &Source) -> PolicyView {
    let invalid = |digest, problem| PolicyView { state: PolicyState::Invalid, problem: Some(problem), digest, ..none() };
    match bytes(source) {
        Ok(None) => none(),
        Err(reason) => invalid(None, problem("file", reason)),
        Ok(Some(bytes)) => {
            let digest = Some(crate::catalog::sha256_of_bytes(&bytes));
            match parse(&bytes) {
                Ok((organization, rules)) => {
                    PolicyView { state: PolicyState::Applied, organization: Some(organization), digest, rules: Some(rules), ..none() }
                }
                Err(problem) => invalid(digest, problem),
            }
        }
    }
}

/// « Règles illisibles ({clé}) » : la même phrase pour un tour, une mise à jour ou un accès.
pub fn unreadable(key: &str) -> String {
    tr_format!(
        "Organization rules cannot be read ({key}). No turn can start. Contact your administrator.",
        "Règles de l’organisation illisibles ({key}). Aucun tour ne part. Contacte ton administrateur."
    )
}

/// « {organisation} n'autorise pas {valeur}. »
pub fn not_allowed(organization: &str, value: &str) -> String {
    tr_format!("{organization} does not allow {value}.", "{organization} n’autorise pas {value}.")
}

/// Refuse une action qu'Inser fait seul, avant sa première requête.
fn closed(view: &PolicyView, key: impl Fn(&PolicyRules) -> Option<PolicyOff>, what: &str) -> Result<(), String> {
    match view.state {
        PolicyState::None => Ok(()),
        PolicyState::Applied if view.rules.as_ref().is_some_and(|rules| key(rules).is_none()) => Ok(()),
        PolicyState::Applied => Err(not_allowed(view.organization.as_deref().unwrap_or_default(), what)),
        _ => Err(unreadable(view.problem.as_ref().map_or("file", |p| p.key.as_str()))),
    }
}

/// Les mises à jour d'Inser et des moteurs. `Err` : la raison, dans la langue de l'interface.
pub fn updates() -> Result<(), String> {
    updates_in(&read())
}

pub fn updates_in(view: &PolicyView) -> Result<(), String> {
    closed(view, |rules| rules.updates, tr("updates from Inser", "les mises à jour depuis Inser"))
}

/// Les appareils associés, les liens et le contrôle par MCP.
pub fn remote() -> Result<(), String> {
    remote_in(&read())
}

pub fn remote_in(view: &PolicyView) -> Result<(), String> {
    closed(view, |rules| rules.remote, tr("remote access to this computer", "l’accès à distance à cet ordinateur"))
}

// ---------- lecture ----------

/// Contrôle `path` sans suivre de lien : un fichier de `source.owner`, que personne d'autre ne peut
/// écrire, ni aucun dossier depuis `source.top`. `Ok(None)` : il n'y en a pas.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn trusted(source: &Source) -> Result<Option<std::fs::Metadata>, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let shown = |at: &Path| at.display().to_string();
    let mut folders: Vec<&Path> = source.path.ancestors().skip(1).take_while(|folder| folder.starts_with(&source.top)).collect();
    folders.reverse();
    if folders.is_empty() {
        return Err(format!("{} is out of place", shown(&source.path)));
    }
    let look = |at: &Path, folder: bool| {
        let info = match std::fs::symlink_metadata(at) {
            Ok(info) => info,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{} cannot be read ({})", shown(at), error.kind())),
        };
        let why = if info.file_type().is_symlink() {
            "is a link"
        } else if folder && !info.is_dir() {
            "is not a folder"
        } else if !folder && !info.is_file() {
            "is not a regular file"
        } else if info.uid() != source.owner {
            "does not belong to the administrator"
        } else if info.permissions().mode() & 0o022 != 0 {
            "can be changed by another account"
        } else {
            return Ok(Some(info));
        };
        Err(format!("{} {why}", shown(at)))
    };
    for folder in folders {
        if look(folder, true)?.is_none() {
            return Ok(None);
        }
    }
    look(&source.path, false)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn bytes(source: &Source) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read as _;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let Some(seen) = trusted(source)? else { return Ok(None) };
    let at = source.path.display();
    let failed = |error: std::io::Error| format!("{at} cannot be read ({})", error.kind());
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&source.path)
        .map_err(failed)?;
    let open = file.metadata().map_err(failed)?;
    if (open.dev(), open.ino()) != (seen.dev(), seen.ino()) {
        return Err(format!("{at} is being replaced"));
    }
    let mut read = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut read).map_err(failed)?;
    if read.len() as u64 > MAX_BYTES {
        return Err(format!("{at} is over 64 KiB"));
    }
    Ok(Some(read))
}

/// Aucune règle n'est encore lue sous Windows (DEV-INS-316).
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn bytes(_: &Source) -> Result<Option<Vec<u8>>, String> {
    Ok(None)
}

fn problem(key: impl Into<String>, reason: impl Into<String>) -> PolicyProblem {
    PolicyProblem { key: key.into(), reason: reason.into() }
}

fn field<T>(file: &Map<String, Value>, key: &str, expected: &str, take: impl FnOnce(&Value) -> Option<T>) -> Result<Option<T>, PolicyProblem> {
    match file.get(key) {
        None => Ok(None),
        Some(value) => take(value).map(Some).ok_or_else(|| problem(key, format!("expected {expected}"))),
    }
}

/// Un objet qui nomme deux fois une clé est refusé : deux lecteurs en garderaient chacun une autre.
fn strict_json(bytes: &[u8]) -> Result<Value, String> {
    use serde::de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor};
    #[derive(Clone, Copy)]
    struct Strict;
    impl<'de> DeserializeSeed<'de> for Strict {
        type Value = Value;
        fn deserialize<D: serde::Deserializer<'de>>(self, reader: D) -> Result<Value, D::Error> {
            reader.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Strict {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON value")
        }
        fn visit_unit<E>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
            Ok(value.into())
        }
        fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
            Ok(value.into())
        }
        fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
            Ok(value.into())
        }
        fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
            Ok(value.into())
        }
        fn visit_str<E>(self, value: &str) -> Result<Value, E> {
            Ok(value.into())
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
            let mut all = Vec::new();
            while let Some(item) = items.next_element_seed(self)? {
                all.push(item);
            }
            Ok(Value::Array(all))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
            let mut all = Map::new();
            while let Some(key) = entries.next_key::<String>()? {
                if all.contains_key(&key) {
                    return Err(A::Error::custom(format!("the key {key:?} is there twice")));
                }
                let value = entries.next_value_seed(self)?;
                all.insert(key, value);
            }
            Ok(Value::Object(all))
        }
    }
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    let value = Strict.deserialize(&mut reader);
    value.and_then(|value| reader.end().map(|()| value)).map_err(|error| error.to_string())
}

/// La première clé inconnue, dans l'ordre : une règle que cette version laisserait sans effet.
fn unknown<'a>(object: &'a Map<String, Value>, known: &[&str]) -> Option<&'a String> {
    object.keys().filter(|key| !known.contains(&key.as_str())).min()
}

fn parse(bytes: &[u8]) -> Result<(String, PolicyRules), PolicyProblem> {
    let read = strict_json(bytes).map_err(|error| problem("file", format!("not JSON: {error}")))?;
    let file = read.as_object().ok_or_else(|| problem("file", "expected a JSON object"))?;
    if file.get("schema").and_then(Value::as_u64) != Some(SCHEMA) {
        return Err(problem("schema", "expected 1, the version this engine reads"));
    }
    if let Some(key) = unknown(file, &KEYS) {
        return Err(problem(key.chars().take(64).collect::<String>(), "this engine does not know this key"));
    }
    let organization = field(file, "organization", "a name of 1 to 100 characters", |value| {
        let name = value.as_str()?;
        (!name.trim().is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control)).then(|| name.to_owned())
    })?
    .ok_or_else(|| problem("organization", "expected a name of 1 to 100 characters"))?;
    let off = |key| field(file, key, "off", |value| (value.as_str() == Some("off")).then_some(PolicyOff::Off));
    let rules = PolicyRules {
        engines: field(file, "engines", &format!("a list among {}", ENGINES.join(", ")), |value| {
            value.as_array()?.iter().map(|name| ENGINES.iter().find(|e| name.as_str() == Some(**e)).map(|e| e.to_string())).collect()
        })?,
        max_mode: field(file, "maxMode", "plan, auto or full", |value| PolicyMode::parse(value.as_str()?))?,
        network: field(file, "network", "cards, registries or none", |value| match value.as_str()? {
            "cards" => Some(PolicyNetwork::Cards),
            "registries" => Some(PolicyNetwork::Registries),
            "none" => Some(PolicyNetwork::None),
            _ => None,
        })?,
        host_commands: field(file, "hostCommands", "true or false", Value::as_bool)?,
        mcp: servers(file)?,
        remote: off("remote")?,
        updates: off("updates")?,
        audit: audit(file)?.map(|retention_days| PolicyAudit { retention_days }),
    };
    contradictions(&rules)?;
    Ok((organization, rules))
}

/// Des règles qui promettent ensemble ce qu'aucun moteur ne tiendrait.
fn contradictions(rules: &PolicyRules) -> Result<(), PolicyProblem> {
    let restricted = rules.network.is_some_and(|network| network != PolicyNetwork::Cards);
    let host = rules.host_commands != Some(false);
    if !rules.needs_sandbox() && (restricted || !host) {
        return Err(problem("maxMode", "must be plan or auto when hostCommands is false or network is registries or none"));
    }
    if !restricted {
        return Ok(());
    }
    if host {
        return Err(problem("hostCommands", "must be false when network is registries or none: such a command has its own network"));
    }
    if rules.mcp.is_none() {
        return Err(problem("mcp", "must list the servers, even as {}, when network is registries or none: each has its own network"));
    }
    match &rules.engines {
        Some(engines) if !engines.iter().any(|engine| engine == "grok" || engine == "opencode") => Ok(()),
        _ => Err(problem("engines", "must list engines without grok nor opencode when network is registries or none: they have their own network")),
    }
}

fn servers(file: &Map<String, Value>) -> Result<Option<BTreeMap<String, PolicyServer>>, PolicyProblem> {
    let Some(listed) = file.get("mcp") else { return Ok(None) };
    let listed = listed.as_object().ok_or_else(|| problem("mcp", "expected the servers by name"))?;
    let named = |name: &str| (1..=64).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let mut servers = BTreeMap::new();
    for (name, server) in listed {
        if !named(name) {
            return Err(problem("mcp", "a server's name has 1 to 64 letters, digits, - or _"));
        }
        servers.insert(name.clone(), described(&format!("mcp.{name}"), server)?);
    }
    Ok(Some(servers))
}

fn described(at: &str, server: &Value) -> Result<PolicyServer, PolicyProblem> {
    let server = server.as_object().ok_or_else(|| problem(at, "expected command or url"))?;
    if let Some(key) = unknown(server, &["command", "url", "environment"]) {
        let shown: String = key.chars().take(64).collect();
        return Err(problem(format!("{at}.{shown}"), "this engine does not know this key"));
    }
    let plain = |text: &str| !text.contains('\0');
    let (command, url) = match (server.get("command"), server.get("url")) {
        (Some(command), None) => {
            // Un nom seul serait ce que dit le PATH de l'utilisateur.
            let whole = |program: &String| {
                let path = Path::new(program);
                program.starts_with('/') && path.file_name().is_some() && !path.components().any(|part| part.as_os_str() == "..")
            };
            let words = command.as_array().and_then(|words| {
                words.iter().map(|word| word.as_str().filter(|word| plain(word)).map(str::to_owned)).collect::<Option<Vec<_>>>()
            });
            let words = words.filter(|words| words.first().is_some_and(whole));
            (Some(words.ok_or_else(|| problem(format!("{at}.command"), "expected a list that starts with the program's absolute path"))?), None)
        }
        (None, Some(url)) => {
            let address = url.as_str().filter(|url| {
                let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
                host.is_some_and(|host| !host.is_empty() && !host.starts_with('/')) && !url.chars().any(|c| c.is_control() || c == ' ')
            });
            (None, Some(address.ok_or_else(|| problem(format!("{at}.url"), "expected an http:// or https:// address"))?.to_owned()))
        }
        _ => return Err(problem(at, "expected either command or url")),
    };
    let key = format!("{at}.environment");
    let mut environment = Vec::new();
    if let Some(given) = server.get("environment") {
        let named = |name: &str| {
            !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        for (variable, value) in given.as_object().ok_or_else(|| problem(&*key, "expected variables by name"))? {
            if !named(variable) || !value.as_str().is_some_and(plain) {
                return Err(problem(key, "expected names of variables, each with a text"));
            }
            environment.push(variable.clone());
        }
    }
    if url.is_some() && !environment.is_empty() {
        return Err(problem(key, "a remote server gets no variable"));
    }
    environment.sort();
    Ok(PolicyServer { command, url, environment })
}

fn audit(file: &Map<String, Value>) -> Result<Option<u32>, PolicyProblem> {
    let Some(audit) = file.get("audit") else { return Ok(None) };
    let audit = audit.as_object().ok_or_else(|| problem("audit", "expected retentionDays"))?;
    if audit.keys().any(|key| key != "retentionDays") {
        return Err(problem("audit", "expected retentionDays alone"));
    }
    let (usual, least, most) = RETENTION;
    match audit.get("retentionDays") {
        None => Ok(Some(usual)),
        Some(days) => days
            .as_u64()
            .and_then(|days| u32::try_from(days).ok())
            .filter(|days| (least..=most).contains(days))
            .map(Some)
            .ok_or_else(|| problem("audit.retentionDays", format!("expected {least} to {most} days"))),
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[path = "policy/tests.rs"]
mod tests;
