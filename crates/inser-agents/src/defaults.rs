//! Réglages du mode Agents : valeurs initiales d'une nouvelle session (port de `defaults.ts`),
//! gardées dans le stockage (`inser.agents.taskDefaults`). Toute valeur lue est revalidée : un
//! champ absent ou invalide reprend sa valeur par défaut. Le moteur et le modèle retenus peuvent
//! ne plus exister : `initial_choice` retombe alors sur le premier moteur et son modèle par défaut.
//!
//! Store : [`TaskDefaultsStore`] (`useTaskDefaults`), entité globale créée à la première
//! demande ([`TaskDefaultsStore::global`]) ; il émet [`TaskDefaultsEvent::Changed`].

use std::collections::BTreeMap;

use inser_core::i18n::tr;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model_visibility::same_engine;
use crate::harness::{EngineDescriptor, InstanceAvailability, InstanceView, ListedAccount, PermissionMode, Placement};
use crate::persist::{Storage, storage};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDefaults {
    /// Moteur proposé ; `None` : le premier moteur reçu du harness.
    pub engine: Option<String>,
    /// Modèle du moteur ; `None` : le modèle par défaut de son catalogue.
    pub model: Option<String>,
    /// Effort du modèle ; `None` : son effort par défaut.
    pub effort: Option<String>,
    pub mode: PermissionMode,
    pub placement: Placement,
    /// Travailleurs (lot C, AC-3.1) : les sessions démarrées ou reprises en worktree reçoivent
    /// `workers: true`. Éteint par défaut : chaque travailleur consomme du quota.
    pub workers: bool,
    /// Compte proposé aux nouvelles sessions, par moteur à plusieurs comptes ; absent : celui par
    /// défaut du harness. Un compte retiré depuis est ignoré ([`account_for`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accounts: BTreeMap<String, String>,
}

impl Default for TaskDefaults {
    fn default() -> Self {
        Self { engine: None, model: None, effort: None, mode: PermissionMode::Auto, placement: Placement::Worktree, workers: false, accounts: BTreeMap::new() }
    }
}

/// Agent, modèle et effort retenus.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub engine: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Les trois modes proposés, dans l'ordre des menus.
pub const PERMISSION_MODES: [PermissionMode; 3] = [PermissionMode::Auto, PermissionMode::Plan, PermissionMode::Full];
pub const PLACEMENTS: [Placement; 2] = [Placement::Worktree, Placement::Folder];

pub const TASK_DEFAULTS_KEY: &str = "inser.agents.taskDefaults";

/// Un modèle peut encore restreindre les modes proposés.
pub fn mode_offered(mode: PermissionMode, model_modes: Option<&[PermissionMode]>) -> bool {
    PERMISSION_MODES.contains(&mode) && model_modes.is_none_or(|modes| modes.is_empty() || modes.contains(&mode))
}

/// Le mode proposé pour le message à venir. Aucun mode : l'utilisateur doit choisir avant l'envoi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeResolution {
    pub mode: Option<PermissionMode>,
    pub notice: Option<&'static str>,
}

/// Une préférence absente vaut Auto. Une préférence explicite devenue
/// indisponible ne peut être remplacée automatiquement que par la lecture seule.
pub fn resolve_mode(
    requested: Option<PermissionMode>,
    model_modes: Option<&[PermissionMode]>,
) -> ModeResolution {
    use PermissionMode::*;
    let mode = requested.unwrap_or(Auto);
    if mode_offered(mode, model_modes) {
        return ModeResolution { mode: Some(mode), notice: None };
    }
    let plan = mode_offered(Plan, model_modes);
    let notice = match (mode, plan) {
        (Ask, true) => tr(
            "Ask mode no longer exists. The next message will use read-only Plan mode.",
            "Le mode Ask n’existe plus. Le prochain message utilisera Plan en lecture seule.",
        ),
        (Ask, false) => tr(
            "Ask mode no longer exists. Choose a different mode or model to send a message.",
            "Le mode Ask n’existe plus. Choisis un autre mode ou change de modèle pour envoyer.",
        ),
        (_, true) => tr(
            "This model does not support the selected mode. The next message will use read-only Plan mode.",
            "Ce modèle ne propose pas le mode choisi. Le prochain message utilisera Plan en lecture seule.",
        ),
        (_, false) => tr(
            "This model does not support the selected mode. Choose a different mode or model to send a message.",
            "Ce modèle ne propose pas le mode choisi. Choisis un autre mode ou change de modèle pour envoyer.",
        ),
    };
    ModeResolution { mode: plan.then_some(Plan), notice: Some(notice) }
}

/// Une chaîne non vide, sinon `None`.
fn id(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string)
}

/// Valide un objet lu : champs absents ou invalides remis à leur défaut.
pub fn parse_task_defaults(input: &Value) -> TaskDefaults {
    let d = TaskDefaults::default();
    let Some(raw) = input.as_object() else { return d };
    let engine = id(raw.get("engine"));
    // Un modèle n'a de sens qu'avec son moteur, un effort qu'avec son modèle.
    let model = engine.as_ref().and_then(|_| id(raw.get("model")));
    let effort = model.as_ref().and_then(|_| id(raw.get("effort")));
    TaskDefaults {
        engine,
        model,
        effort,
        mode: raw.get("mode").and_then(Value::as_str).and_then(PermissionMode::parse).unwrap_or(d.mode),
        placement: match raw.get("placement").and_then(Value::as_str) {
            Some("worktree") => Placement::Worktree,
            Some("folder") => Placement::Folder,
            _ => d.placement,
        },
        workers: raw.get("workers").and_then(Value::as_bool).unwrap_or(d.workers),
        accounts: raw
            .get("accounts")
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(engine, account)| Some((engine.clone(), id(Some(account))?))).collect())
            .unwrap_or_default(),
    }
}

/// Revalide des valeurs (un modèle sans moteur, un effort sans modèle sont oubliés).
pub fn task_defaults_of(d: &TaskDefaults) -> TaskDefaults {
    parse_task_defaults(&serde_json::to_value(d).unwrap_or(Value::Null))
}

/// Moteurs proposés à la création (pas ceux à l'essai).
pub fn offered_engines(engines: &[EngineDescriptor]) -> Vec<&EngineDescriptor> {
    // Bash n'installe pas de programme. Son catalogue contient aussi les CLI absents,
    // qui restent identifiables dans les anciens fils, sans pouvoir être présélectionnés.
    engines.iter().filter(|e| !e.trial && !(e.isolation == crate::harness::Isolation::Bash && e.enabled == Some(false))).collect()
}

/// Le compte d'une nouvelle session : `picked` (choisi sur l'écran), sinon le compte principal
/// retenu pour le moteur, s'il est encore parmi `accounts`. `None` : celui par défaut du harness.
pub fn account_for(picked: Option<&str>, kept: Option<&String>, accounts: &[&ListedAccount]) -> Option<String> {
    let listed = |id: &str| accounts.iter().any(|a| a.account.id == id);
    picked.filter(|id| listed(id)).or_else(|| kept.map(String::as_str).filter(|id| listed(id))).map(str::to_string)
}

/// Les instances d'un moteur (`InstanceView.driver`), dans l'ordre de `harness_provider_instances`.
pub fn instances_of<'a>(engine: &str, instances: Option<&'a [InstanceView]>) -> Vec<&'a InstanceView> {
    instances.unwrap_or_default().iter().filter(|v| v.driver == engine).collect()
}

/// Celles sur lesquelles une session peut démarrer (`availability: ready`).
pub fn ready_instances_of<'a>(engine: &str, instances: Option<&'a [InstanceView]>) -> Vec<&'a InstanceView> {
    instances_of(engine, instances).into_iter().filter(|v| v.availability == InstanceAvailability::Ready).collect()
}

/// Le moteur n'a ni catalogue ni session sans une instance choisie : un pilote d'API sans
/// instance par défaut. `None` : la liste des instances n'est pas encore lue.
pub fn needs_instance(engine: Option<&EngineDescriptor>, instances: Option<&[InstanceView]>) -> Option<bool> {
    let Some(engine) = engine.filter(|e| e.is_api()) else { return Some(false) };
    let instances = instances?;
    Some(!instances_of(&engine.id, Some(instances)).iter().any(|v| v.default))
}

/// Moteur, modèle et effort de départ du formulaire : ceux retenus si le moteur est encore
/// proposé, sinon le premier moteur avec son modèle par défaut (`engine` vide sans moteur).
pub fn initial_choice(d: &Choice, engines: &[EngineDescriptor]) -> (String, Option<String>, Option<String>) {
    let offered = offered_engines(engines);
    // Choisi sous un harness, retrouvé sous l'autre : Claude Code n'y porte pas le même nom.
    let same = |o: &&EngineDescriptor| d.engine.as_deref().is_some_and(|e| same_engine(e) == same_engine(&o.id));
    if let Some(engine) = offered.iter().copied().find(same) {
        return (engine.id.clone(), d.model.clone(), d.effort.clone());
    }
    (offered.first().map(|e| e.id.clone()).unwrap_or_default(), None, None)
}

/// Ce que les réglages lus démontrent d'un moteur pour démarrer une session. `Unknown` tant que
/// rien n'est lu ou que la lecture a échoué : jamais un motif d'écarter le moteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Unknown,
    /// La vérification initiale est en cours. Un moteur plus bas dans la liste doit attendre.
    Pending,
    Disabled,
    Usable,
    /// Programme absent, en cours d'installation ou dans une version que le harness n'utilise pas.
    Program,
    /// Le compte sur lequel la session démarrerait doit être connecté.
    SignIn,
}

/// [`Readiness`] d'un moteur d'après son programme et ses comptes (`EngineSetup`). Un pilote d'API
/// se juge à ses instances (voir [`needs_instance`]) : `Unknown` ici.
///
/// `usage` : les lectures de compte partagées avec les compteurs (`AgentsStore::usage`). Un
/// compteur relu après une connexion ou une déconnexion faite dans le CLI ne met à jour que
/// celles-ci ; leur dernière réponse prime donc sur la vue gardée par les réglages du moteur.
///
/// `listed` : les comptes entre lesquels le sélecteur choisit (`AgentsStore::session_accounts`),
/// quand la liste des compteurs est lue. Le compte de la session se résout sur cette liste et ces
/// lectures, comme le sélecteur, et non sur l'instantané des réglages : un compte par défaut
/// déconnecté que le login du CLI sert ne demande pas de connexion. `None` : la liste des
/// réglages sert.
pub fn engine_readiness(
    engine: &EngineDescriptor,
    setup: Option<&crate::store::EngineSetup>,
    account: Option<&str>,
    usage: &std::collections::HashMap<String, crate::usage::UsageSlot>,
    listed: Option<&[&ListedAccount]>,
) -> Readiness {
    use crate::harness::ProgramSource;
    use crate::settings::setup::shown_accounts;
    use crate::usage::{account_target, cli_serves, usage_key};
    if engine.enabled == Some(false) {
        return Readiness::Disabled;
    }
    let Some(setup) = setup.filter(|s| s.program_read()) else { return Readiness::Unknown };
    if engine.is_api() {
        return Readiness::Unknown;
    }
    if setup.op == Some(crate::store::EngineOp::Install) {
        return Readiness::Program;
    }
    // La dernière lecture du programme a échoué : le programme gardé d'avant ne prouve plus rien.
    if setup.program_error.is_some() {
        return Readiness::Unknown;
    }
    // `no_program` vient de la dernière lecture (un moteur sans programme) : il prime sur un
    // programme lu plus tôt.
    if !setup.no_program {
        match &setup.program {
            Some(program) if program.source == ProgramSource::Missing => return Readiness::Program,
            None => return Readiness::Unknown,
            _ => {}
        }
    }
    let readiness = |id: &str| {
        // Un moteur à comptes lit ses comptes par la lecture des compteurs : sa dernière réponse
        // (vue ou refus) est au moins aussi récente que la vue des réglages.
        if engine.accounts
            && let Some(slot) = usage.get(&usage_key(&account_target(engine, Some(id)))).filter(|u| u.at.is_some())
        {
            match (&slot.error, &slot.view) {
                (Some(_), _) => return Readiness::Unknown,
                (None, Some(view)) => return if view.connected { Readiness::Usable } else { Readiness::SignIn },
                (None, None) => {}
            }
        }
        if setup.view_errors.contains_key(id) {
            return Readiness::Unknown;
        }
        match setup.views.get(id) {
            None => Readiness::Unknown,
            // Une erreur de lecture du quota n'empêche pas un compte connecté de servir.
            Some(view) if view.connected => Readiness::Usable,
            Some(_) => Readiness::SignIn,
        }
    };
    if !engine.accounts {
        return readiness(crate::store::ONLY_ACCOUNT);
    }
    if setup.accounts_error.is_some() {
        return Readiness::Unknown;
    }
    let accounts = match listed {
        Some(listed) => {
            // Le compte par défaut s'efface devant le login du CLI qui le sert, d'après la dernière
            // vue de chacun : celle du compteur (comme le sélecteur), sinon celle des réglages.
            let view = |id: &str| {
                usage.get(&usage_key(&account_target(engine, Some(id)))).and_then(|u| u.view.as_ref()).or_else(|| setup.views.get(id))
            };
            let hidden = listed.iter().any(|a| a.account.id == "cli") && cli_serves(view("default"), view("cli"));
            listed.iter().copied().filter(|a| !(hidden && a.account.id == "default")).collect()
        }
        None if setup.accounts.is_some() => shown_accounts(setup),
        None => return Readiness::Unknown,
    };
    // Un autre compte connecté ne sert pas la session sans choix explicite.
    crate::usage::effective_account(&accounts, account).map_or(Readiness::SignIn, |a| readiness(&a.account.id))
}

/// Sur un profil sans choix de moteur, le moteur à proposer à la place de `initial` : seulement
/// si `initial` est démontré inutilisable et qu'un autre moteur proposé est démontré utilisable
/// (le premier dans l'ordre du harness). `None` : garder `initial`.
pub fn usable_engine(initial: &str, offered: &[&EngineDescriptor], readiness: impl Fn(&EngineDescriptor) -> Readiness) -> Option<String> {
    let current = offered.iter().find(|e| e.id == initial)?;
    if !matches!(readiness(current), Readiness::Program | Readiness::SignIn | Readiness::Disabled) {
        return None;
    }
    for engine in offered.iter().filter(|e| e.id != initial && e.enabled != Some(false)) {
        match readiness(engine) {
            Readiness::Pending => return None,
            Readiness::Usable => return Some(engine.id.clone()),
            _ => {}
        }
    }
    None
}

/// Le refus de `harness_engines` tel qu'on peut l'afficher : première ligne, sans jeton, clé,
/// en-tête d'autorisation ni dossier personnel, 160 caractères au plus.
pub fn engines_error_detail(raw: &str) -> String {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let secret_name = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["key", "token", "secret", "password", "passwd", "auth", "cookie"].iter().any(|k| name.contains(k))
    };
    let looks_secret = |word: &str| {
        let w = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let prefixed = ["sk-", "sk_", "ghp_", "gho_", "ghs_", "xox", "AKIA", "eyJ"].iter().any(|p| w.starts_with(p)) && w.len() >= 12;
        let long = w.len() >= 32
            && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_+/=.".contains(c))
            && w.chars().any(|c| c.is_ascii_digit())
            && w.chars().any(|c| c.is_ascii_alphabetic());
        prefixed || long
    };
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    for word in line.split_whitespace() {
        // Le schéma d'autorisation reste lisible ; la valeur qui le suit, jamais.
        if word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic") {
            hide_next = true;
            out.push(word.into());
            continue;
        }
        if hide_next {
            out.push("…".into());
            hide_next = false;
            continue;
        }
        if let Some((name, value)) = word.split_once(['=', ':'])
            && !value.is_empty()
            && secret_name(name)
        {
            let sep = if word.as_bytes().get(name.len()) == Some(&b'=') { "=" } else { ":" };
            out.push(format!("{name}{sep}…"));
            continue;
        }
        if secret_name(word.trim_end_matches(':')) && word.ends_with(':') {
            hide_next = true;
            out.push(word.into());
            continue;
        }
        if looks_secret(word) {
            out.push("…".into());
            continue;
        }
        out.push(home_hidden(word));
    }
    let text = out.join(" ");
    const MAX: usize = 160;
    if text.chars().count() > MAX {
        let cut: String = text.chars().take(MAX - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        text
    }
}

/// `/Users/nom/…`, `/home/nom/…`, `C:\Users\nom\…` deviennent `~/…` : le nom du compte de la
/// machine n'est pas montré.
fn home_hidden(word: &str) -> String {
    for prefix in ["/Users/", "/home/", "\\Users\\", "/users/"] {
        if let Some(at) = word.find(prefix) {
            let rest = &word[at + prefix.len()..];
            let sep = if prefix.contains('\\') { '\\' } else { '/' };
            let tail = rest.find(sep).map(|i| &rest[i..]).unwrap_or("");
            let head = &word[..at];
            // Une lettre de lecteur (`C:`) part avec le dossier personnel.
            let head = head.strip_suffix(|c: char| c == ':').map(|h| h.trim_end_matches(|c: char| c.is_ascii_alphabetic())).unwrap_or(head);
            return format!("{head}~{tail}");
        }
    }
    word.to_string()
}

/// `workers` à envoyer au démarrage ou à la reprise (AC-3.1) : réglage allumé, session en
/// worktree, et pas un travailleur. `None` : le champ n'est pas envoyé.
pub fn workers_for(on: bool, placement: Option<Placement>, worker: bool) -> Option<bool> {
    (on && placement == Some(Placement::Worktree) && !worker).then_some(true)
}

/// Le choix d'agent et de modèle diffère du défaut.
pub fn choice_modified(d: &Choice) -> bool {
    d.engine.is_some() || d.model.is_some() || d.effort.is_some()
}

// ---------- store ----------

/// Événement du store des réglages : une valeur a changé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskDefaultsEvent {
    Changed,
}

/// `useTaskDefaults` : les réglages des nouvelles sessions, gardés à chaque changement.
pub struct TaskDefaultsStore {
    pub defaults: TaskDefaults,
    /// Les anciennes installations ont pu enregistrer Ask. Le conserver même s'il n'est plus
    /// proposé, y compris quand on modifie un autre réglage.
    explicit_mode: bool,
    storage: Storage,
}

impl EventEmitter<TaskDefaultsEvent> for TaskDefaultsStore {}

struct TaskDefaultsGlobal(Entity<TaskDefaultsStore>);
impl Global for TaskDefaultsGlobal {}

impl TaskDefaultsStore {
    /// Lit le stockage, en revalidant chaque champ.
    pub fn new(storage: Storage) -> Self {
        let raw = storage.get_json(TASK_DEFAULTS_KEY);
        Self { defaults: parse_task_defaults(&raw), explicit_mode: raw.get("mode").is_some(), storage }
    }

    pub fn mode_preference(&self) -> Option<PermissionMode> {
        self.explicit_mode.then_some(self.defaults.mode)
    }

    /// L'entité globale, créée à la première demande sur le stockage en service.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<TaskDefaultsGlobal>() {
            return g.0.clone();
        }
        let store = storage(cx);
        let entity = cx.new(|_| Self::new(store));
        cx.set_global(TaskDefaultsGlobal(entity.clone()));
        entity
    }

    fn apply(&mut self, next: TaskDefaults, explicit_mode: bool, cx: &mut Context<Self>) {
        let next = task_defaults_of(&next);
        if next == self.defaults && self.explicit_mode == explicit_mode {
            return;
        }
        self.defaults = next;
        self.explicit_mode = explicit_mode;
        // Stockage indisponible : le réglage vaut pour la session.
        if let Ok(Value::Object(mut saved)) = serde_json::to_value(&self.defaults) {
            if !explicit_mode {
                saved.remove("mode");
            }
            let _ = self.storage.set_json(TASK_DEFAULTS_KEY, &saved);
        }
        cx.emit(TaskDefaultsEvent::Changed);
        cx.notify();
    }

    /// Retient l'agent, le modèle et l'effort (`None` : ceux par défaut).
    pub fn set_choice(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let next = TaskDefaults { engine: choice.engine, model: choice.model, effort: choice.effort, ..self.defaults.clone() };
        self.apply(next, self.explicit_mode, cx);
    }

    pub fn set_mode(&mut self, mode: PermissionMode, cx: &mut Context<Self>) {
        self.apply(TaskDefaults { mode, ..self.defaults.clone() }, true, cx);
    }

    pub fn reset_mode(&mut self, cx: &mut Context<Self>) {
        self.apply(TaskDefaults { mode: TaskDefaults::default().mode, ..self.defaults.clone() }, false, cx);
    }

    pub fn set_placement(&mut self, placement: Placement, cx: &mut Context<Self>) {
        self.apply(TaskDefaults { placement, ..self.defaults.clone() }, self.explicit_mode, cx);
    }

    pub fn set_workers(&mut self, workers: bool, cx: &mut Context<Self>) {
        self.apply(TaskDefaults { workers, ..self.defaults.clone() }, self.explicit_mode, cx);
    }

    /// Le compte principal de `engine` pour les nouvelles sessions (`None` : celui du harness).
    pub fn set_account(&mut self, engine: &str, account: Option<&str>, cx: &mut Context<Self>) {
        let engine = same_engine(engine);
        let mut accounts = self.defaults.accounts.clone();
        match account {
            Some(account) => accounts.insert(engine.to_string(), account.to_string()),
            None => accounts.remove(engine),
        };
        self.apply(TaskDefaults { accounts, ..self.defaults.clone() }, self.explicit_mode, cx);
    }

    pub fn reset_choice(&mut self, cx: &mut Context<Self>) {
        self.set_choice(Choice::default(), cx);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.apply(TaskDefaults::default(), false, cx);
    }
}

/// Pose le store global (sur le stockage en service).
pub fn init(cx: &mut App) {
    TaskDefaultsStore::global(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{AuthMethod, Isolation};
    use gpui_kit::TestAppContext;
    use serde_json::json;

    fn engine(id: &str, trial: bool) -> EngineDescriptor {
        EngineDescriptor {
            id: id.into(),
            name: id.into(),
            logo: id.into(),
            provider: id.into(),
            provider_name: id.into(),
            accounts: false,
            mode_names: Default::default(),
            native: None,
            trial,
            isolation: Isolation::Kernel,
            api_endpoints: vec![],
            api: None,
            enabled: None,
            login_methods: vec![],
        }
    }

    fn engines() -> Vec<EngineDescriptor> {
        vec![engine("acp", true), engine("codex", false), engine("claude", false)]
    }

    fn choice(engine: Option<&str>, model: Option<&str>, effort: Option<&str>) -> Choice {
        Choice { engine: engine.map(Into::into), model: model.map(Into::into), effort: effort.map(Into::into) }
    }

    fn tuple(e: &str, m: Option<&str>, f: Option<&str>) -> (String, Option<String>, Option<String>) {
        (e.into(), m.map(Into::into), f.map(Into::into))
    }

    // « valeurs par défaut quand rien n'est lu »
    #[test]
    fn defaults_when_nothing_read() {
        for input in [Value::Null, json!("texte"), json!([1]), json!({})] {
            assert_eq!(parse_task_defaults(&input), TaskDefaults::default());
        }
    }

    #[test]
    fn modes_selon_le_modele() {
        use PermissionMode::*;
        assert_eq!(PERMISSION_MODES.map(PermissionMode::label), ["Auto", "Plan", "Yolo"]);
        assert_eq!(resolve_mode(None, None), ModeResolution { mode: Some(Auto), notice: None });
        assert_eq!(resolve_mode(None, Some(&[])).mode, Some(Auto));
        assert_eq!(resolve_mode(None, Some(&[Plan])).mode, Some(Plan));
        assert_eq!(resolve_mode(Some(Full), Some(&[Auto, Full])).mode, Some(Full));
        let ask = resolve_mode(Some(Ask), Some(&PermissionMode::ALL));
        assert_eq!(ask.mode, Some(Plan));
        assert!(ask.notice.is_some_and(|n| n.contains("Ask") && n.contains("read-only")));
        for requested in [Some(Ask), Some(Plan), Some(Full)] {
            let result = resolve_mode(requested, Some(&[Auto]));
            assert_eq!(result.mode, None);
            assert!(result.notice.is_some());
        }
        assert_eq!(resolve_mode(None, Some(&[Full])).mode, None);
    }

    #[gpui_kit::test]
    fn preference_explicite_preservee_au_redemarrage(cx: &mut TestAppContext) {
        use PermissionMode::*;
        let storage = Storage::memory();
        let store = store_with(cx, storage.clone());
        let saved = || TaskDefaultsStore::new(storage.clone()).mode_preference();
        assert_eq!(saved(), None);
        store.update(cx, |s, cx| s.set_workers(true, cx));
        assert_eq!(saved(), None);
        store.update(cx, |s, cx| s.set_mode(Ask, cx));
        store.update(cx, |s, cx| s.set_choice(choice(Some("codex"), None, None), cx));
        assert_eq!(saved(), Some(Ask));
        assert_eq!(resolve_mode(saved(), None).mode, Some(Plan));
        store.update(cx, |s, cx| s.reset_mode(cx));
        assert_eq!(saved(), None);
        assert_eq!(resolve_mode(saved(), None).mode, Some(Auto));
        assert_eq!(storage.get_json(TASK_DEFAULTS_KEY)["engine"], "codex");
        assert_eq!(storage.get_json(TASK_DEFAULTS_KEY)["workers"], true);
    }

    // « champs invalides remis à leur défaut, champs inconnus ignorés »
    #[test]
    fn invalid_fields_reset() {
        assert_eq!(
            parse_task_defaults(&json!({"engine":"codex","model":"gpt-5","effort":"high","mode":"auto","placement":"folder","extra":1})),
            TaskDefaults {
                engine: Some("codex".into()),
                model: Some("gpt-5".into()),
                effort: Some("high".into()),
                mode: PermissionMode::Auto,
                placement: Placement::Folder,
                workers: false,
                accounts: BTreeMap::new(),
            }
        );
        assert_eq!(parse_task_defaults(&json!({"engine":3,"mode":"yolo","placement":"cloud"})), TaskDefaults::default());
        assert_eq!(parse_task_defaults(&json!({"engine":"  "})).engine, None);
    }

    #[test]
    fn main_account_kept_while_listed() {
        let d = parse_task_defaults(&json!({"accounts":{"claude":"travail-1","codex":"  ","opencode":3}}));
        assert_eq!(d.accounts, BTreeMap::from([("claude".to_string(), "travail-1".to_string())]));
        assert_eq!(parse_task_defaults(&json!({"accounts":["claude"]})).accounts, BTreeMap::new());

        let listed = |id: &str| ListedAccount {
            account: crate::harness::EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: false },
            duplicate_of: None,
        };
        let (cli, work) = (listed("cli"), listed("travail-1"));
        let all = [&cli, &work];
        let kept = "travail-1".to_string();
        assert_eq!(account_for(None, None, &all), None, "sans choix, le harness décide");
        assert_eq!(account_for(None, Some(&kept), &all).as_deref(), Some("travail-1"));
        assert_eq!(account_for(Some("cli"), Some(&kept), &all).as_deref(), Some("cli"));
        // Retiré depuis : ni le choix de l'écran ni le compte retenu ne partent.
        assert_eq!(account_for(Some("ancien"), Some(&kept), &[&cli]), None);
    }

    // « un modèle sans moteur, un effort sans modèle sont oubliés »
    #[test]
    fn orphans_forgotten() {
        let d = parse_task_defaults(&json!({"model":"gpt-5","effort":"high"}));
        assert_eq!((d.engine, d.model, d.effort), (None, None, None));
        let d = parse_task_defaults(&json!({"engine":"codex","effort":"high"}));
        assert_eq!((d.engine.as_deref(), d.model, d.effort), (Some("codex"), None, None));
    }

    // « choix initial : le moteur retenu s'il est encore proposé »
    #[test]
    fn bash_les_moteurs_indisponibles_ne_deviennent_pas_le_defaut() {
        let mut absent = engine("claude-bash", false);
        absent.isolation = Isolation::Bash;
        absent.enabled = Some(false);
        let mut ready = engine("codex", false);
        ready.isolation = Isolation::Bash;
        ready.enabled = Some(true);
        let old = Choice { engine: Some("claude-bash".into()), model: Some("opus".into()), effort: None };
        assert_eq!(initial_choice(&old, std::slice::from_ref(&absent)), (String::new(), None, None));
        assert_eq!(initial_choice(&old, &[absent, ready]), ("codex".into(), None, None));
    }

    #[test]
    fn initial_choice_kept() {
        assert_eq!(initial_choice(&choice(Some("claude"), Some("m"), Some("low")), &engines()), tuple("claude", Some("m"), Some("low")));
    }

    // « choix initial : moteur disparu, à l'essai ou absent → premier moteur proposé, modèle par défaut »
    #[test]
    fn initial_choice_falls_back() {
        let first = tuple("codex", None, None);
        assert_eq!(initial_choice(&choice(Some("gemini"), Some("m"), Some("low")), &engines()), first);
        assert_eq!(initial_choice(&choice(Some("acp"), Some("m"), None), &engines()), first);
        assert_eq!(initial_choice(&choice(None, None, None), &engines()), first);
        assert_eq!(initial_choice(&choice(Some("claude"), None, None), &[]), tuple("", None, None));
    }

    // « choix initial : un défaut sur le moteur compatible OpenAI, drapeau éteint, retombe sur le premier moteur »
    #[test]
    fn initial_choice_openai_compatible() {
        let mut compatible = engine("openai-compatible", false);
        compatible.api = Some(true);
        let saved = choice(Some("openai-compatible"), Some("llama-3.3-70b"), None);
        let mut with = engines();
        with.push(compatible);
        assert_eq!(initial_choice(&saved, &with), tuple("openai-compatible", Some("llama-3.3-70b"), None));
        assert_eq!(initial_choice(&saved, &engines()), tuple("codex", None, None));
    }

    // « instance exigée : un pilote d'API sans instance par défaut ; inconnu tant que la liste n'est pas lue »
    #[test]
    fn needs_instance_rules() {
        let mut compatible = engine("openai-compatible", false);
        compatible.api = Some(true);
        let mut router = engine("openrouter", false);
        router.api = Some(true);
        let view = |id: &str, driver: &str, ready: bool, default: bool| InstanceView {
            id: id.into(),
            driver: driver.into(),
            label: Some(id.into()),
            auth: AuthMethod::ApiKey,
            borrowed: false,
            default,
            availability: if ready { InstanceAvailability::Ready } else { InstanceAvailability::Disabled },
            created_at_ms: None,
            legacy_account: None,
            duplicate_of: None,
            endpoint: None,
            base_url: None,
        };
        let instances = vec![
            view("openrouter", "openrouter", true, true),
            view("openai-compatible-groq", "openai-compatible", true, false),
            view("openai-compatible-off", "openai-compatible", false, false),
        ];
        assert_eq!(needs_instance(Some(&engine("claude", false)), None), Some(false));
        assert_eq!(needs_instance(Some(&compatible), None), None);
        assert_eq!(needs_instance(Some(&compatible), Some(&instances)), Some(true));
        assert_eq!(needs_instance(Some(&router), Some(&instances)), Some(false));
        assert_eq!(needs_instance(Some(&compatible), Some(&[])), Some(true));
        let ids = |v: Vec<&InstanceView>| v.into_iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(instances_of("openai-compatible", Some(&instances))), ["openai-compatible-groq", "openai-compatible-off"]);
        assert_eq!(ids(ready_instances_of("openai-compatible", Some(&instances))), ["openai-compatible-groq"]);
    }

    fn program(source: &str) -> crate::harness::EngineMaintenance {
        serde_json::from_value(json!({
            "engine": "codex", "source": source, "path": null, "version": null,
            "compatibility": { "status": "supported" }, "machine": null,
            "managed": { "available": true, "installed": false, "version": null, "path": null },
            "manifest": { "version": 1, "origin": "embedded" }, "update": null
        }))
        .expect("programme")
    }

    fn listed(id: &str) -> ListedAccount {
        ListedAccount {
            account: crate::harness::EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: false },
            duplicate_of: None,
        }
    }

    fn view(connected: bool) -> crate::harness::AccountView {
        serde_json::from_value(json!({ "provider": "chatgpt", "connected": connected, "runtime": { "state": "ready" } })).expect("compte")
    }

    fn setup(source: &str) -> crate::store::EngineSetup {
        crate::store::EngineSetup { program: Some(program(source)), ..Default::default() }
    }

    /// [`engine_readiness`] sans lecture de compteur.
    fn ready(engine: &EngineDescriptor, setup: Option<&crate::store::EngineSetup>, account: Option<&str>) -> Readiness {
        engine_readiness(engine, setup, account, &Default::default(), None)
    }

    // Un moteur n'est écarté que sur preuve : programme absent ou compte destinataire déconnecté.
    #[test]
    fn readiness_from_setup() {
        let mut codex = engine("codex", false);
        codex.accounts = true;
        assert_eq!(ready(&codex, None, None), Readiness::Unknown);
        assert_eq!(ready(&codex, Some(&Default::default()), None), Readiness::Unknown, "rien de lu");
        assert_eq!(ready(&codex, Some(&setup("missing")), None), Readiness::Program);
        let mut s = setup("machine");
        assert_eq!(ready(&codex, Some(&s), None), Readiness::Unknown, "comptes pas encore lus");
        s.accounts = Some(vec![]);
        assert_eq!(ready(&codex, Some(&s), None), Readiness::SignIn, "aucun compte");
        s.accounts = Some(vec![listed("default"), listed("travail")]);
        s.views.insert("default".into(), view(false));
        assert_eq!(ready(&codex, Some(&s), None), Readiness::SignIn, "compte par défaut déconnecté");
        assert_eq!(ready(&codex, Some(&s), Some("travail")), Readiness::Unknown, "compte choisi pas encore lu");
        s.views.insert("travail".into(), view(false));
        assert_eq!(ready(&codex, Some(&s), None), Readiness::SignIn);
        s.views.insert("travail".into(), view(true));
        assert_eq!(ready(&codex, Some(&s), None), Readiness::SignIn, "le second compte ne sera pas utilisé");
        assert_eq!(ready(&codex, Some(&s), Some("travail")), Readiness::Usable);
        s.views.get_mut("travail").unwrap().error = Some("compteur illisible".into());
        assert_eq!(ready(&codex, Some(&s), Some("travail")), Readiness::Usable);
        s.view_errors.insert("travail".into(), "lecture refusée".into());
        assert_eq!(ready(&codex, Some(&s), Some("travail")), Readiness::Unknown);
        s.accounts = Some(vec![listed("cli"), listed("default")]);
        s.views.insert("cli".into(), view(true));
        assert_eq!(ready(&codex, Some(&s), None), Readiness::Usable, "CLI servant le compte par défaut");
        s.accounts_error = Some("refus".into());
        assert_eq!(ready(&codex, Some(&s), None), Readiness::Unknown);
        let mut erreur = crate::store::EngineSetup { program_error: Some("illisible".into()), ..Default::default() };
        assert_eq!(ready(&codex, Some(&erreur), None), Readiness::Unknown, "un refus ne prouve rien");
        erreur.op = Some(crate::store::EngineOp::Install);
        assert_eq!(ready(&codex, Some(&erreur), None), Readiness::Program);
        // Un seul compte.
        let solo = engine("opencode", false);
        let mut s = setup("termorcharness");
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Unknown);
        s.views.insert(crate::store::ONLY_ACCOUNT.into(), view(false));
        assert_eq!(ready(&solo, Some(&s), None), Readiness::SignIn);
        s.views.insert(crate::store::ONLY_ACCOUNT.into(), view(true));
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Usable);
        let disabled = EngineDescriptor { enabled: Some(false), ..solo };
        assert_eq!(ready(&disabled, Some(&s), None), Readiness::Disabled);
        // Un pilote d'API se juge à ses instances.
        let mut api = engine("openai-compatible", false);
        api.api = Some(true);
        assert_eq!(ready(&api, Some(&setup("missing")), None), Readiness::Unknown);
    }

    // Une relecture du programme en échec rend l'état inconnu, même si un programme a été lu avant :
    // ni « absent » ni « utilisable » d'après une donnée périmée.
    #[test]
    fn failed_program_refresh_is_unknown() {
        let solo = engine("opencode", false);
        let mut s = setup("missing");
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Program, "lecture réussie : absent");
        s.program_error = Some("harness injoignable".into());
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Unknown, "absent d'après l'ancienne lecture seulement");
        let mut s = setup("machine");
        s.views.insert(crate::store::ONLY_ACCOUNT.into(), view(true));
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Usable);
        s.program_error = Some("harness injoignable".into());
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Unknown, "utilisable d'après l'ancienne lecture seulement");
        // Relecture réussie : la preuve revient.
        s.program_error = None;
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Usable);
        // La dernière lecture dit « sans programme » (Grok) : l'ancien programme absent ne compte plus.
        let mut s = setup("missing");
        s.no_program = true;
        s.views.insert(crate::store::ONLY_ACCOUNT.into(), view(true));
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Usable);
        let s = crate::store::EngineSetup { no_program: true, ..Default::default() };
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Unknown, "compte pas encore lu");
        // Une installation en cours reste une preuve, quoi qu'ait dit la lecture.
        let s = crate::store::EngineSetup { program: Some(program("machine")), program_error: Some("refus".into()), op: Some(crate::store::EngineOp::Install), ..Default::default() };
        assert_eq!(ready(&solo, Some(&s), None), Readiness::Program);
        // Un échec ne fait jamais changer de moteur.
        let list = engines();
        let offered = offered_engines(&list);
        let mut stale = setup("missing");
        stale.program_error = Some("refus".into());
        assert_eq!(usable_engine("codex", &offered, |e| if e.id == "codex" { ready(&solo, Some(&stale), None) } else { Readiness::Usable }), None);
    }

    // La dernière lecture d'un compteur (connexion ou déconnexion faite dans le CLI) prime sur la
    // vue gardée par les réglages du moteur ; un refus la rend inconnue ; sans réponse, la vue sert.
    #[test]
    fn readiness_follows_the_latest_account_read() {
        use crate::usage::{UsageSlot, account_target, usage_key};
        use std::collections::HashMap;
        let mut codex = engine("codex", false);
        codex.accounts = true;
        codex.provider = "chatgpt".into();
        let mut s = setup("machine");
        s.accounts = Some(vec![listed("default"), listed("travail")]);
        s.views.insert("default".into(), view(true));
        s.views.insert("travail".into(), view(false));
        let key = |id: &str| usage_key(&account_target(&codex, Some(id)));
        let answered = |connected: Option<bool>, error: Option<&str>| UsageSlot {
            view: connected.map(view),
            error: error.map(Into::into),
            loading: false,
            at: Some(1),
        };
        let none = HashMap::new();
        assert_eq!(engine_readiness(&codex, Some(&s), None, &none, None), Readiness::Usable);
        // Déconnecté depuis le CLI : le compteur l'a relu, les réglages non.
        let signed_out = HashMap::from([(key("default"), answered(Some(false), None))]);
        assert_eq!(engine_readiness(&codex, Some(&s), None, &signed_out, None), Readiness::SignIn);
        // Connecté depuis le CLI : le compte choisi devient utilisable.
        assert_eq!(engine_readiness(&codex, Some(&s), Some("travail"), &none, None), Readiness::SignIn);
        let signed_in = HashMap::from([(key("travail"), answered(Some(true), None))]);
        assert_eq!(engine_readiness(&codex, Some(&s), Some("travail"), &signed_in, None), Readiness::Usable);
        // Un refus récent ne prouve rien, même à côté d'une ancienne vue.
        let refused = HashMap::from([(key("default"), answered(Some(true), Some("quota illisible")))]);
        assert_eq!(engine_readiness(&codex, Some(&s), None, &refused, None), Readiness::Unknown);
        // Une lecture partie sans réponse encore : la vue des réglages sert.
        let pending = HashMap::from([(key("default"), UsageSlot { loading: true, ..Default::default() })]);
        assert_eq!(engine_readiness(&codex, Some(&s), None, &pending, None), Readiness::Usable);
        // Le compteur d'un autre compte ne compte pas pour celui de la session.
        let other = HashMap::from([(key("travail"), answered(Some(true), None))]);
        assert_eq!(engine_readiness(&codex, Some(&s), None, &other, None), Readiness::Usable);
        s.views.insert("default".into(), view(false));
        assert_eq!(engine_readiness(&codex, Some(&s), None, &other, None), Readiness::SignIn);
        // Le compteur ne remplace pas un programme absent ni une lecture du programme en échec.
        let mut missing = s.clone();
        missing.program = Some(program("missing"));
        let fresh = HashMap::from([(key("default"), answered(Some(true), None))]);
        assert_eq!(engine_readiness(&codex, Some(&missing), None, &fresh, None), Readiness::Program);
        missing.program_error = Some("refus".into());
        assert_eq!(engine_readiness(&codex, Some(&missing), None, &fresh, None), Readiness::Unknown);
    }

    // Le compte de la session se résout sur la liste et les lectures du sélecteur : le compte par
    // défaut, déconnecté depuis le CLI, s'efface devant le login du CLI encore connecté. Les
    // réglages, lus avant, le disent encore connecté et le montreraient seul.
    #[test]
    fn readiness_resolves_the_account_like_the_picker() {
        use crate::usage::{UsageSlot, account_target, usage_key};
        use std::collections::HashMap;
        let mut codex = engine("codex", false);
        codex.accounts = true;
        codex.provider = "chatgpt".into();
        let mut s = setup("machine");
        s.accounts = Some(vec![listed("cli"), listed("default"), listed("travail")]);
        s.views.insert("cli".into(), view(true));
        s.views.insert("default".into(), view(true));
        s.views.insert("travail".into(), view(false));
        let key = |id: &str| usage_key(&account_target(&codex, Some(id)));
        let answered = |connected: bool| UsageSlot { view: Some(view(connected)), error: None, loading: false, at: Some(1) };
        let usage = HashMap::from([(key("default"), answered(false)), (key("cli"), answered(true))]);
        // Le sélecteur (`AgentsStore::accounts_of`) a retiré le compte par défaut.
        let (cli, default, travail) = (listed("cli"), listed("default"), listed("travail"));
        let picker = [&cli, &travail];
        assert_eq!(engine_readiness(&codex, Some(&s), None, &usage, None), Readiness::SignIn, "instantané des réglages : le bogue");
        assert_eq!(engine_readiness(&codex, Some(&s), None, &usage, Some(&picker)), Readiness::Usable);
        // La liste brute des compteurs, avant que le sélecteur n'en retire le compte par défaut.
        let raw = [&cli, &default, &travail];
        assert_eq!(engine_readiness(&codex, Some(&s), None, &usage, Some(&raw)), Readiness::Usable);
        // Un choix explicite reste celui de la session, même déconnecté.
        assert_eq!(engine_readiness(&codex, Some(&s), Some("travail"), &usage, Some(&picker)), Readiness::SignIn);
        // Le CLI se déconnecte aussi : plus rien ne sert le compte par défaut.
        let both_out = HashMap::from([(key("default"), answered(false)), (key("cli"), answered(false))]);
        assert_eq!(engine_readiness(&codex, Some(&s), None, &both_out, Some(&raw)), Readiness::SignIn);
        // Le login du CLI apparu depuis la lecture des réglages : la liste du sélecteur prime.
        let mut before = s.clone();
        before.accounts = Some(vec![listed("default"), listed("travail")]);
        before.views.remove("cli");
        assert_eq!(engine_readiness(&codex, Some(&before), None, &usage, None), Readiness::SignIn);
        assert_eq!(engine_readiness(&codex, Some(&before), None, &usage, Some(&[&cli, &default])), Readiness::Usable);
        // Liste des compteurs lue vide : aucun compte ne peut servir, même si les réglages en gardent.
        assert_eq!(engine_readiness(&codex, Some(&s), None, &usage, Some(&[])), Readiness::SignIn);
        // Les réglages pas encore relus : la liste des compteurs suffit ; un refus ne prouve rien.
        let mut unread = s.clone();
        unread.accounts = None;
        assert_eq!(engine_readiness(&codex, Some(&unread), None, &usage, Some(&picker)), Readiness::Usable);
        assert_eq!(engine_readiness(&codex, Some(&unread), None, &usage, None), Readiness::Unknown);
        unread.accounts_error = Some("refus".into());
        assert_eq!(engine_readiness(&codex, Some(&unread), None, &usage, Some(&picker)), Readiness::Unknown);
    }

    #[test]
    fn pending_candidates_keep_the_harness_order_even_when_the_last_replies_first() {
        let mut list = engines();
        list.push(engine("third", false));
        let candidate = |list: &[EngineDescriptor], second| {
            usable_engine("codex", &offered_engines(list), |e| match e.id.as_str() {
                "codex" => Readiness::Program,
                "claude" => second,
                _ => Readiness::Usable,
            })
        };
        assert_eq!(candidate(&list, Readiness::Pending), None);
        assert_eq!(candidate(&list, Readiness::Usable).as_deref(), Some("claude"));
        assert_eq!(candidate(&list, Readiness::Unknown).as_deref(), Some("third"));
        list[2].enabled = Some(false);
        assert_eq!(candidate(&list, Readiness::Usable).as_deref(), Some("third"));
    }

    #[test]
    fn usable_engine_only_on_proof() {
        let list = engines();
        let offered = offered_engines(&list);
        let with = |pairs: &'static [(&'static str, Readiness)]| {
            move |e: &EngineDescriptor| pairs.iter().find(|(id, _)| *id == e.id).map_or(Readiness::Unknown, |(_, r)| *r)
        };
        assert_eq!(usable_engine("codex", &offered, with(&[])), None, "rien de lu : on garde");
        assert_eq!(usable_engine("codex", &offered, with(&[("codex", Readiness::Program)])), None, "aucune alternative prouvée");
        assert_eq!(
            usable_engine("codex", &offered, with(&[("codex", Readiness::Program), ("claude", Readiness::Usable)])).as_deref(),
            Some("claude")
        );
        assert_eq!(
            usable_engine("codex", &offered, with(&[("codex", Readiness::SignIn), ("claude", Readiness::Usable)])).as_deref(),
            Some("claude")
        );
        assert_eq!(usable_engine("codex", &offered, with(&[("codex", Readiness::Unknown), ("claude", Readiness::Usable)])), None);
        assert_eq!(usable_engine("codex", &offered, with(&[("codex", Readiness::Usable), ("claude", Readiness::Usable)])), None);
        // Le moteur à l'essai n'est jamais proposé.
        assert_eq!(usable_engine("codex", &offered, with(&[("codex", Readiness::Program), ("acp", Readiness::Usable)])), None);
        assert_eq!(usable_engine("inconnu", &offered, with(&[("claude", Readiness::Usable)])), None);
    }

    #[test]
    fn engines_error_hides_secrets() {
        assert_eq!(engines_error_detail("  \nregistre illisible\nstack: secret"), "registre illisible");
        let raw = "401 Authorization: Bearer abcdefghijklmnop token=sk-live-123456789012 api_key:xyz sk-ant-api03-ABCDEFGHIJ1234";
        let shown = engines_error_detail(raw);
        for leaked in ["abcdefghijklmnop", "sk-live", "xyz", "ABCDEFGHIJ1234"] {
            assert!(!shown.contains(leaked), "{leaked} visible dans {shown}");
        }
        assert!(shown.starts_with("401 Authorization: Bearer …"), "{shown}");
        assert!(shown.contains("token=…") && shown.contains("api_key:…"), "{shown}");
        assert_eq!(engines_error_detail("introuvable : /Users/kevin/.orcharness/engines.json"), "introuvable : ~/.orcharness/engines.json");
        assert_eq!(engines_error_detail("absent C:\\Users\\dev\\codex.cmd"), "absent ~\\codex.cmd");
        assert_eq!(engines_error_detail("id 0123456789abcdef0123456789abcdef01 refusé"), "id … refusé");
        let long = "x ".repeat(200);
        let cut = engines_error_detail(&long);
        assert!(cut.chars().count() <= 160 && cut.ends_with('…'));
        assert_eq!(engines_error_detail(""), "");
    }

    // « choix modifié dès qu'un champ n'est plus nul »
    #[test]
    fn choice_modified_rule() {
        assert!(!choice_modified(&choice(None, None, None)));
        assert!(choice_modified(&choice(Some("codex"), None, None)));
    }

    fn store_with(cx: &mut TestAppContext, storage: Storage) -> Entity<TaskDefaultsStore> {
        cx.update(|cx| {
            crate::persist::set_storage(cx, storage);
            TaskDefaultsStore::global(cx)
        })
    }

    // « le store lit le stockage en revalidant chaque champ »
    #[gpui_kit::test]
    fn store_reads_storage(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        storage
            .set_json(TASK_DEFAULTS_KEY, &json!({"engine":"claude","model":"claude-sonnet-5","effort":"low","mode":"yolo","placement":"folder"}))
            .unwrap();
        let store = store_with(cx, storage);
        let d = store.read_with(cx, |s, _| s.defaults.clone());
        assert_eq!(
            d,
            TaskDefaults {
                engine: Some("claude".into()),
                model: Some("claude-sonnet-5".into()),
                effort: Some("low".into()),
                mode: PermissionMode::Auto,
                placement: Placement::Folder,
                workers: false,
                accounts: BTreeMap::new(),
            }
        );
    }

    // « chaque changement est enregistré ; rétablir revient aux défauts »
    #[gpui_kit::test]
    fn store_saves_each_change(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        let store = store_with(cx, storage.clone());
        store.update(cx, |s, cx| {
            s.set_mode(PermissionMode::Full, cx);
            s.set_placement(Placement::Folder, cx);
            s.set_choice(choice(Some("codex"), Some("gpt-5"), Some("high")), cx);
        });
        assert_eq!(
            storage.get_json(TASK_DEFAULTS_KEY),
            json!({"engine":"codex","model":"gpt-5","effort":"high","mode":"full","placement":"folder","workers":false})
        );
        store.update(cx, |s, cx| s.reset_choice(cx));
        let d = store.read_with(cx, |s, _| s.defaults.clone());
        assert_eq!((d.engine, d.model, d.effort, d.mode), (None, None, None, PermissionMode::Full));
        store.update(cx, |s, cx| s.reset(cx));
        let raw = storage.get_json(TASK_DEFAULTS_KEY);
        assert_eq!(parse_task_defaults(&raw), TaskDefaults::default());
        assert!(raw.get("mode").is_none());
    }

    // « une valeur invalide passée au store est ramenée au défaut »
    #[gpui_kit::test]
    fn store_revalidates(cx: &mut TestAppContext) {
        let store = store_with(cx, Storage::memory());
        store.update(cx, |s, cx| s.set_choice(choice(None, Some("orphelin"), Some("high")), cx));
        let d = store.read_with(cx, |s, _| s.defaults.clone());
        assert_eq!((d.engine, d.model, d.effort), (None, None, None));
    }

    // « AC-3.1 : Travailleurs éteint par défaut, gardé, et envoyé seulement pour une session en worktree qui n'est pas un travailleur »
    #[gpui_kit::test]
    fn workers_setting(cx: &mut TestAppContext) {
        assert!(!TaskDefaults::default().workers);
        assert!(!parse_task_defaults(&json!({"workers":"oui"})).workers);
        let storage = Storage::memory();
        let store = store_with(cx, storage.clone());
        store.update(cx, |s, cx| s.set_workers(true, cx));
        assert_eq!(storage.get_json(TASK_DEFAULTS_KEY)["workers"], true);
        assert!(parse_task_defaults(&storage.get_json(TASK_DEFAULTS_KEY)).workers);
        store.update(cx, |s, cx| s.reset(cx));
        assert!(!store.read_with(cx, |s, _| s.defaults.workers));
        assert_eq!(workers_for(true, Some(Placement::Worktree), false), Some(true));
        assert_eq!(workers_for(true, Some(Placement::Folder), false), None);
        assert_eq!(workers_for(true, None, false), None);
        assert_eq!(workers_for(true, Some(Placement::Worktree), true), None);
        assert_eq!(workers_for(false, Some(Placement::Worktree), false), None);
    }
}
