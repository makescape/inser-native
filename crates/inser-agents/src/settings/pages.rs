//! Port de `settings/pages.ts` — pages des réglages du mode Agents et textes tirés des données du
//! harness (pur). Rien d'inventé : seulement `EngineDescriptor` et `ModelInfo`.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use crate::harness::{EngineDescriptor, Isolation, ModelInfo, PermissionMode};

/// Une page nommée (toutes sauf celle d'un moteur).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedPage {
    Defaults,
    Budgets,
    /// Titrée « Forfait et usage ».
    Usage,
    Schedules,
    Archived,
    Approvals,
    Activity,
    /// « Suivi des sessions ».
    Slots,
    Journal,
    /// La liste des moteurs (« Agents »).
    Engines,
    Providers,
    Fallbacks,
    Mcp,
    /// Paquets installés par l'utilisateur.
    Extensions,
    Trust,
    /// Les notes gardées d'une session à l'autre.
    Memory,
    Secrets,
    /// Titrée « Application ».
    Harness,
    /// Titrée « Développement ».
    Flags,
    Appearance,
    Models,
    Opencode,
    /// CPU et mémoire d'inser et de ses processus, en temps réel.
    Performance,
    /// La dictée : modèle d'écoute, micro, langue, dictionnaire.
    Voice,
    /// Les règles de l'organisation sur cette machine, et son journal d'audit.
    Policy,
}

impl NamedPage {
    pub const ALL: [NamedPage; 25] = [
        Self::Defaults,
        Self::Budgets,
        Self::Usage,
        Self::Schedules,
        Self::Archived,
        Self::Approvals,
        Self::Activity,
        Self::Slots,
        Self::Journal,
        Self::Engines,
        Self::Providers,
        Self::Fallbacks,
        Self::Mcp,
        Self::Extensions,
        Self::Trust,
        Self::Memory,
        Self::Secrets,
        Self::Harness,
        Self::Flags,
        Self::Appearance,
        Self::Models,
        Self::Opencode,
        Self::Performance,
        Self::Voice,
        Self::Policy,
    ];

    /// Le nom de la page dans l'original (`"defaults"`, `"usage"`…).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Defaults => "defaults",
            Self::Budgets => "budgets",
            Self::Usage => "usage",
            Self::Schedules => "schedules",
            Self::Archived => "archived",
            Self::Approvals => "approvals",
            Self::Activity => "activity",
            Self::Slots => "slots",
            Self::Journal => "journal",
            Self::Engines => "engines",
            Self::Providers => "providers",
            Self::Fallbacks => "fallbacks",
            Self::Mcp => "mcp",
            Self::Extensions => "extensions",
            Self::Trust => "trust",
            Self::Memory => "memory",
            Self::Secrets => "secrets",
            Self::Harness => "harness",
            Self::Flags => "flags",
            Self::Appearance => "appearance",
            Self::Models => "models",
            Self::Opencode => "opencode",
            Self::Performance => "performance",
            Self::Voice => "voice",
            Self::Policy => "policy",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// Page affichée : une page nommée, ou celle d'un moteur (`{ engine }`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    Named(NamedPage),
    Engine(String),
}

impl Default for SettingsPage {
    fn default() -> Self {
        Self::Named(NamedPage::Defaults)
    }
}

impl From<NamedPage> for SettingsPage {
    fn from(page: NamedPage) -> Self {
        Self::Named(page)
    }
}

impl SettingsPage {
    pub fn engine(id: impl Into<String>) -> Self {
        Self::Engine(id.into())
    }

    /// Clé stable d'une page : `defaults`, `engine:claude`.
    pub fn key(&self) -> String {
        settings_page_key(self)
    }

    /// La page d'une clé ([`settings_page_key`]) ; inconnue : `None`.
    pub fn from_key(key: &str) -> Option<Self> {
        match key.strip_prefix("engine:") {
            Some(engine) => Some(Self::Engine(engine.to_string())),
            None => NamedPage::parse(key).map(Self::Named),
        }
    }
}

/// Groupes de la navigation, dans l'ordre (Codescape, `route.rs` `Group`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavGroupId {
    Account,
    Sessions,
    Application,
}

pub struct NavGroup {
    pub id: NavGroupId,
    pub title: &'static str,
}

pub fn nav_groups() -> [NavGroup; 3] {
    [
        NavGroup { id: NavGroupId::Account, title: tr("Account", "Compte") },
        NavGroup { id: NavGroupId::Sessions, title: "Sessions" },
        NavGroup { id: NavGroupId::Application, title: "Application" },
    ]
}

/// Icône d'une page (la vue la dessine) : un nom, pour rester pur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavIcon {
    Engines,
    Providers,
    Usage,
    Budgets,
    Fallbacks,
    Defaults,
    Approvals,
    Activity,
    Slots,
    Schedules,
    Archived,
    Journal,
    Application,
    Mcp,
    Extensions,
    Trust,
    Memory,
    Secrets,
    Dev,
    Appearance,
    Models,
    Opencode,
    Performance,
    Voice,
    Policy,
}

/// Une ligne de la navigation : sa page, son titre, ce qu'elle contient (lu par la recherche),
/// son icône, son groupe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavPage {
    pub page: NamedPage,
    pub title: &'static str,
    pub description: &'static str,
    pub icon: NavIcon,
    pub group: NavGroupId,
}

impl NavPage {
    /// La langue doit rester identifiable quand les menus sont dans l'autre langue.
    pub(crate) fn search_aliases(&self) -> &'static str {
        match self.page {
            NamedPage::Appearance => "language langue English anglais French français template disposition layout Classic classique Studio",
            _ => "",
        }
    }
}

const fn nav(page: NamedPage, title: &'static str, description: &'static str, icon: NavIcon, group: NavGroupId) -> NavPage {
    NavPage { page, title, description, icon, group }
}

/// Toutes les pages, dans l'ordre de chaque groupe. « Agents » (`engines`) se déplie sur les
/// moteurs proposés. Pas de remise à zéro du harness. OpenCode n'a pas de
/// ligne : sa configuration est sur la page de son moteur (« Agents › OpenCode »).
pub fn nav_pages() -> [NavPage; 24] {
    use NamedPage as P;
    use NavGroupId::*;
    [
        nav(
            P::Engines,
            "Agents",
            tr("Engines, accounts, programs, and models", "Moteurs, comptes, programmes et modèles"),
            NavIcon::Engines,
            Account,
        ),
        nav(
            P::Providers,
            tr("Providers", "Fournisseurs"),
            tr("Subscriptions, API keys, and endpoints", "Abonnements, clés d'API et points d'accès"),
            NavIcon::Providers,
            Account,
        ),
        nav(
            P::Usage,
            tr("Plan & usage", "Forfait et usage"),
            tr("Plans, quota windows, activity, tokens, and costs", "Forfaits, fenêtres de quota, activité, tokens et coût"),
            NavIcon::Usage,
            Account,
        ),
        nav(
            P::Models,
            tr("Visible models", "Modèles visibles"),
            tr("Models shown in the picker for each engine", "Les modèles proposés par le sélecteur, moteur par moteur"),
            NavIcon::Models,
            Account,
        ),
        nav(
            P::Budgets,
            "Budgets",
            tr("Shared spending and token limits for a coordinator session", "Plafonds partagés d'une session coordinatrice"),
            NavIcon::Budgets,
            Account,
        ),
        nav(
            P::Fallbacks,
            tr("Quota fallback", "Repli de quota"),
            tr("Instances that take over when a quota runs out", "Quand un quota est épuisé : les instances qui prennent le relais"),
            NavIcon::Fallbacks,
            Account,
        ),
        nav(
            P::Defaults,
            tr("New sessions", "Nouvelles sessions"),
            tr("Default engine, model, permission mode, and workspace", "Moteur, modèle, mode de permission et placement de départ"),
            NavIcon::Defaults,
            Sessions,
        ),
        nav(
            P::Approvals,
            tr("Approvals", "Approbations"),
            tr("Pending requests and decision history", "Demandes qui attendent une décision, et l'historique des décisions"),
            NavIcon::Approvals,
            Sessions,
        ),
        nav(
            P::Activity,
            tr("Activity", "Activité"),
            tr(
                "Requests, completed turns, and failures since this window opened",
                "Demandes, fins de tour et échecs depuis l'ouverture de la fenêtre",
            ),
            NavIcon::Activity,
            Sessions,
        ),
        nav(
            P::Slots,
            tr("Session monitor", "Suivi des sessions"),
            tr("Waiting, queued, active, and completed sessions", "Sessions en attente, en file, en cours et terminées"),
            NavIcon::Slots,
            Sessions,
        ),
        nav(
            P::Schedules,
            tr("Schedules", "Planifications"),
            tr("Sessions that run at set times or intervals", "Sessions lancées à heure fixe ou à intervalle"),
            NavIcon::Schedules,
            Sessions,
        ),
        nav(
            P::Archived,
            tr("Archived", "Archivées"),
            tr("Archived sessions you can reopen or restore", "Sessions rangées, à rouvrir ou restaurer"),
            NavIcon::Archived,
            Sessions,
        ),
        nav(
            P::Journal,
            tr("Log", "Journal"),
            tr("Harness events by session", "Événements du harness, par session"),
            NavIcon::Journal,
            Sessions,
        ),
        nav(
            P::Memory,
            tr("Memory", "Mémoire"),
            tr("Notes and facts given to your next sessions", "Notes et faits donnés à tes prochaines sessions"),
            NavIcon::Memory,
            Sessions,
        ),
        nav(
            P::Harness,
            "Application",
            tr("Installed harness package, version, and restart", "Paquet du harness installé, version et redémarrage du harness"),
            NavIcon::Application,
            Application,
        ),
        nav(
            P::Performance,
            "Performance",
            tr(
                "Live CPU and memory usage for Inser, the harness, agents, and terminals",
                "CPU et mémoire d'Inser, du harness, des agents et des terminaux, en temps réel",
            ),
            NavIcon::Performance,
            Application,
        ),
        nav(
            P::Appearance,
            tr("Appearance", "Apparence"),
            tr("Language, theme, accent color, text size, and density", "Langue, thème, couleur d'accent, taille du texte et densité"),
            NavIcon::Appearance,
            Application,
        ),
        nav(
            P::Voice,
            tr("Voice", "Voix"),
            tr("Dictation, microphone, dictionary, and reading replies aloud", "Dictée, micro, dictionnaire et lecture à voix haute"),
            NavIcon::Voice,
            Application,
        ),
        nav(
            P::Mcp,
            tr("MCP servers", "Serveurs MCP"),
            tr("Servers on this machine and in projects", "Serveurs de la machine et des projets"),
            NavIcon::Mcp,
            Application,
        ),
        nav(
            P::Extensions,
            "Extensions",
            tr("Skills, commands, and MCP servers written by others", "Skills, commandes et serveurs MCP écrits par d’autres"),
            NavIcon::Extensions,
            Application,
        ),
        nav(
            P::Trust,
            tr("Trusted projects", "Projets de confiance"),
            tr(
                "Allow or remove servers, skills, and agents declared in a repository",
                "Serveurs, skills et agents déclarés par un dépôt, acceptés ou retirés",
            ),
            NavIcon::Trust,
            Application,
        ),
        nav(
            P::Secrets,
            "Secrets",
            tr("Credentials an agent can use without reading their values", "Identités qu'un agent appelle sans lire leur valeur"),
            NavIcon::Secrets,
            Application,
        ),
        nav(
            P::Policy,
            tr("Organization rules", "Règles de l’organisation"),
            tr("What your administrator sets on this computer, and the audit log", "Ce que ton administrateur règle sur cet ordinateur, et le journal d’audit"),
            NavIcon::Policy,
            Application,
        ),
        nav(
            P::Flags,
            tr("Development", "Développement"),
            tr(
                "Harness status, isolation, active Python kernels, and flags",
                "État du harness, isolation, noyaux Python actifs et drapeaux",
            ),
            NavIcon::Dev,
            Application,
        ),
    ]
}

/// La ligne d'une page nommée.
pub fn nav_page(page: NamedPage) -> NavPage {
    let pages = nav_pages();
    pages.into_iter().find(|p| p.page == page).unwrap_or(pages[0])
}

/// Une page d'un groupe de la navigation filtrée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundPage {
    pub nav: NavPage,
    pub found: bool,
}

/// Un groupe de la navigation filtrée : ses pages, et pour « Agents » les moteurs à montrer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavSection {
    pub group: NavGroupId,
    pub title: &'static str,
    pub pages: Vec<FoundPage>,
    /// Moteurs trouvés par la recherche (montrés dépliés) ; `None` : sans recherche, le dépliage décide.
    pub engines: Option<Vec<String>>,
}

/// Chaque mot de `query` se trouve dans l'un des textes (recherche du mode Agents).
fn found(query: &str, texts: &[&str]) -> bool {
    crate::search::matches(query, texts)
}

/// Une recherche précise vise le champ d'aperçu. « Agents » et « moteur » seuls
/// continuent de conduire en haut de la liste des agents.
pub fn preview_engine_search(query: &str) -> bool {
    let names = ["apercu", "d'apercu", "preview", "headless", "chrome-headless-shell", "--preview-engine"];
    crate::search::words(query).iter().any(|w| w.len() >= 3 && names.iter().any(|name| name.starts_with(w.as_str())))
        && found(query, &["Agents", "Moteur d’aperçu", "Preview engine", "chrome-headless-shell", "--preview-engine"])
}

/// La navigation pour une recherche (sans accents ni casse, chaque mot dans le titre ou la
/// description ; un moteur par son nom ou son fournisseur). Un groupe sans page trouvée est omis ;
/// « Agents » reste en parent (`found: false`) d'un moteur trouvé.
pub fn filter_nav(query: &str, engines: &[EngineDescriptor]) -> Vec<NavSection> {
    filter_nav_offered(query, engines, |_| true)
}

/// La méthode du harness sans laquelle une page n'a rien à montrer : un harness qui ne l'offre
/// pas (termorcharness, protocole 2, n'a plus le pilote OpenCode natif ni les expériences
/// d'orchestration) ne propose pas la page. `None` : la page vaut pour tout harness.
pub fn required_method(page: NamedPage) -> Option<&'static str> {
    match page {
        NamedPage::Opencode => Some("harness_opencode_settings"),
        NamedPage::Budgets => Some("harness_budget_pool"),
        NamedPage::Fallbacks => Some("harness_quota_fallbacks"),
        // Les règles du service local et leur simulation ne dépendent pas du RPC historique.
        NamedPage::Schedules => None,
        NamedPage::Engines => None, // Le moteur d’aperçu appartient au profil local.
        NamedPage::Providers => Some("harness_provider_instances"),
        NamedPage::Usage => Some("harness_usage_summary"),
        NamedPage::Mcp => Some("harness_mcp_servers"),
        NamedPage::Extensions => Some(crate::harness::EXTENSIONS_METHOD),
        NamedPage::Trust => Some("harness_trusted_projects"),
        NamedPage::Memory => Some(crate::harness::MEMORY_METHOD),
        NamedPage::Secrets => Some("harness_secret_identities"),
        NamedPage::Flags => Some("harness_flags"),
        NamedPage::Slots => Some("harness_engine_places"),
        NamedPage::Models => Some("harness_models"),
        NamedPage::Journal | NamedPage::Approvals => Some("harness_journal"),
        _ => None,
    }
}

/// Les raccourcis et les pages restées ouvertes à la reconnexion suivent les mêmes
/// capacités que la navigation. Seul le détail d'un agent exige la maintenance.
pub fn page_method(page: &SettingsPage) -> Option<&'static str> {
    match page {
        SettingsPage::Named(page) => required_method(*page),
        SettingsPage::Engine(_) => Some("harness_engine_maintenance"),
    }
}

/// [`filter_nav`] sans les pages dont le harness n'offre pas la méthode ([`required_method`]) :
/// `offered` dit si le harness qui tourne a une méthode.
pub fn filter_nav_offered(query: &str, engines: &[EngineDescriptor], offered: impl Fn(&str) -> bool) -> Vec<NavSection> {
    let searching = !crate::search::words(query).is_empty();
    let found_engines: Option<Vec<String>> = searching.then(|| {
        engines.iter().filter(|e| found(query, &[&e.name, &e.provider_name])).map(|e| e.id.clone()).collect()
    });
    let some_engine = found_engines.as_ref().is_some_and(|e| !e.is_empty());
    let preview = preview_engine_search(query);
    let all_pages = nav_pages();
    nav_groups()
        .iter()
        .filter_map(|g| {
            let pages: Vec<FoundPage> = all_pages
                .iter()
                .filter(|p| p.group == g.id && required_method(p.page).is_none_or(&offered))
                .map(|nav| FoundPage {
                    nav: *nav,
                    found: (preview && nav.page == NamedPage::Engines)
                        || found(query, &[nav.title, nav.description, nav.search_aliases()]),
                })
                .filter(|p| p.found || (p.nav.page == NamedPage::Engines && some_engine))
                .collect();
            if pages.is_empty() {
                return None;
            }
            let has_engines = pages.iter().any(|p| p.nav.page == NamedPage::Engines);
            Some(NavSection { group: g.id, title: g.title, engines: if has_engines { found_engines.clone() } else { None }, pages })
        })
        .collect()
}

/// La première page trouvée (Entrée dans la recherche) : une page, ou un moteur sous « Agents ».
pub fn first_found(sections: &[NavSection]) -> Option<SettingsPage> {
    for s in sections {
        for p in &s.pages {
            if p.found {
                return Some(SettingsPage::Named(p.nav.page));
            }
            if p.nav.page == NamedPage::Engines
                && let Some(first) = s.engines.as_ref().and_then(|e| e.first())
            {
                return Some(SettingsPage::Engine(first.clone()));
            }
        }
    }
    None
}

/// Page d'un moteur ?
pub fn is_engine_page(page: &SettingsPage) -> bool {
    matches!(page, SettingsPage::Engine(_))
}

/// Clé stable d'une page (comparaisons, clés de vue).
pub fn settings_page_key(page: &SettingsPage) -> String {
    match page {
        SettingsPage::Named(p) => p.as_str().to_string(),
        SettingsPage::Engine(e) => format!("engine:{e}"),
    }
}

/// Deux pages identiques ?
pub fn same_page(a: &SettingsPage, b: &SettingsPage) -> bool {
    settings_page_key(a) == settings_page_key(b)
}

/// La page d'un moteur qui n'est plus proposé (à l'essai, ou pas encore reçu) devient la liste.
pub fn resolve_settings_page(page: &SettingsPage, engines: &[EngineDescriptor]) -> SettingsPage {
    let offered = |id: &str| engines.iter().any(|e| !e.trial && e.id == id);
    match page {
        SettingsPage::Engine(id) if !offered(id) => SettingsPage::Named(NamedPage::Engines),
        // L'ancienne page OpenCode (palette, page gardée) : la configuration est sur son moteur.
        SettingsPage::Named(NamedPage::Opencode) if offered(OPENCODE) => SettingsPage::Engine(OPENCODE.into()),
        SettingsPage::Named(NamedPage::Opencode) => SettingsPage::Named(NamedPage::Engines),
        _ => page.clone(),
    }
}

/// L'identifiant du moteur OpenCode, dont la page porte aussi sa configuration.
pub const OPENCODE: &str = "opencode";

/// Libellé long d'une isolation.
pub fn isolation_label(isolation: Isolation) -> &'static str {
    match isolation {
        Isolation::Kernel => tr("Python kernel", "Noyau Python"),
        // Bubblewrap sous Linux, Seatbelt sous macOS : le nom du bac à sable ne dit rien de plus.
        Isolation::Bash => tr("Bash sandbox", "Bac à sable Bash"),
        Isolation::Native => tr("Native engine tools", "Outils natifs du moteur"),
    }
}

fn isolation_short(isolation: Isolation) -> &'static str {
    match isolation {
        Isolation::Kernel => tr("isolated kernel", "noyau isolé"),
        // Bubblewrap sous Linux, Seatbelt sous macOS : le nom du bac à sable ne dit rien de plus.
        Isolation::Bash => tr("Bash sandbox", "Bac à sable Bash"),
        Isolation::Native => tr("native tools", "outils natifs"),
    }
}

/// Comptes d'un moteur, en une phrase.
pub fn accounts_label(e: &EngineDescriptor) -> &'static str {
    if e.accounts {
        tr("Multiple accounts, selected per session", "Plusieurs comptes, choisis par session")
    } else if e.is_api() {
        tr("None · one key per instance (Providers)", "Aucun : une clé par instance (Fournisseurs)")
    } else {
        tr("Single account", "Un seul compte")
    }
}

/// « 1 modèle », « 3 modèles ».
pub fn model_count(n: usize) -> String {
    tr_format!("{n} model{}", "{n} modèle{}", if n > 1 || (n == 0 && !is_fr()) { "s" } else { "" })
}

/// Résumé d'une ligne d'un moteur : fournisseur, isolation, comptes, et le nombre de modèles si
/// le catalogue est déjà chargé (`None` sinon : on ne le charge pas pour ça).
pub fn engine_summary(e: &EngineDescriptor, models: Option<&[ModelInfo]>) -> Vec<String> {
    let accounts = if e.accounts {
        tr("multiple accounts", "plusieurs comptes")
    } else if e.is_api() {
        tr("per instance", "par instance")
    } else {
        tr("single account", "un seul compte")
    };
    let mut parts = vec![e.provider_name.clone(), isolation_short(e.isolation).to_string(), accounts.to_string()];
    if let Some(models) = models {
        parts.push(model_count(models.len()));
    }
    parts
}

/// Effet de chaque mode de permission d'inser, en une phrase.
pub fn mode_effect(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Plan => tr(
            "Read-only. The agent explores and makes suggestions without editing.",
            "Lecture seule : l'agent explore et propose, sans rien modifier.",
        ),
        PermissionMode::Ask => tr("Ask for approval before every code execution.", "Une carte de confirmation avant chaque exécution de code."),
        PermissionMode::Auto => tr("Skip approval for routine code.", "Pas de carte pour le code courant."),
        PermissionMode::Full => tr("No approval prompts or sandbox.", "Ni carte ni sandbox."),
    }
}

/// Nom propre au moteur d'un mode, s'il diffère du libellé d'inser.
pub fn engine_mode_name(e: &EngineDescriptor, mode: PermissionMode, label: &str) -> Option<String> {
    let name = e.mode_name(mode)?.trim();
    (!name.is_empty() && name.to_lowercase() != label.to_lowercase()).then(|| name.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn un_harness_sans_la_methode_d_une_page_ne_la_propose_pas() {
        // termorcharness (protocole 2) : ni pilote OpenCode natif, ni budgets, repli, planifications.
        let removed = ["harness_opencode_settings", "harness_budget_pool", "harness_quota_fallbacks", "harness_schedules"];
        let pages = |offered: &dyn Fn(&str) -> bool| -> Vec<NamedPage> {
            filter_nav_offered("", &[], offered).iter().flat_map(|s| s.pages.iter().map(|p| p.nav.page)).collect()
        };
        let all = pages(&|_| true);
        assert_eq!(all.len(), nav_pages().len());
        let kept = pages(&|method| !removed.contains(&method));
        assert!(kept.contains(&NamedPage::Schedules), "US40 : accès au brouillon et à la simulation locale");
        assert_eq!(kept.len(), nav_pages().len() - 2);
        for hidden in [NamedPage::Budgets, NamedPage::Fallbacks] {
            assert!(!kept.contains(&hidden), "{hidden:?}");
            assert!(removed.contains(&required_method(hidden).unwrap()));
        }
        // La recherche ne les retrouve pas non plus.
        assert!(filter_nav_offered("budgets", &[], |method| !removed.contains(&method)).is_empty());
        // Les pages sans méthode propre valent pour tout harness.
        assert_eq!(required_method(NamedPage::Harness), None);
    }

    use std::collections::{BTreeMap, HashSet};

    pub(crate) fn engine(id: &str) -> EngineDescriptor {
        EngineDescriptor {
            id: id.into(),
            name: id.into(),
            logo: id.into(),
            provider: id.into(),
            provider_name: format!("Fournisseur {id}"),
            accounts: false,
            mode_names: BTreeMap::new(),
            native: None,
            trial: false,
            isolation: Isolation::Kernel,
            api_endpoints: vec![],
            api: None,
            enabled: None,
            login_methods: vec![],
        }
    }

    fn model(id: &str) -> ModelInfo {
        ModelInfo { id: id.into(), resolved_id: None, name: id.into(), description: String::new(), context_window: None, efforts: vec![], default_effort: None, fast: None, modes: vec![] }
    }

    fn named(s: &str) -> SettingsPage {
        SettingsPage::from_key(s).unwrap()
    }

    /// « pages : clé stable et comparaison »
    #[test]
    fn cle_stable_et_comparaison() {
        assert_eq!(settings_page_key(&named("defaults")), "defaults");
        assert_eq!(settings_page_key(&SettingsPage::engine("claude")), "engine:claude");
        assert!(same_page(&SettingsPage::engine("claude"), &SettingsPage::engine("claude")));
        assert!(!same_page(&SettingsPage::engine("claude"), &named("engines")));
        assert_eq!(settings_page_key(&named("providers")), "providers");
        assert!(same_page(&named("mcp"), &named("mcp")));
        assert_eq!(resolve_settings_page(&named("providers"), &[]), named("providers"));
        for page in ["budgets", "usage", "trust", "flags", "fallbacks", "secrets", "schedules", "archived", "approvals", "activity", "slots", "journal"] {
            assert_eq!(settings_page_key(&named(page)), page);
            assert_eq!(resolve_settings_page(&named(page), &[]), named(page));
        }
    }

    /// « pages : un moteur absent, à l'essai ou pas encore reçu renvoie à la liste »
    #[test]
    fn moteur_absent_renvoie_a_la_liste() {
        let mut acp = engine("acp");
        acp.trial = true;
        let engines = [engine("claude"), acp];
        assert_eq!(resolve_settings_page(&SettingsPage::engine("claude"), &engines), SettingsPage::engine("claude"));
        assert_eq!(resolve_settings_page(&SettingsPage::engine("codex"), &engines), named("engines"));
        assert_eq!(resolve_settings_page(&SettingsPage::engine("acp"), &engines), named("engines"));
        assert_eq!(resolve_settings_page(&SettingsPage::engine("claude"), &[]), named("engines"));
        assert_eq!(resolve_settings_page(&named("defaults"), &[]), named("defaults"));
    }

    /// « résumé d'un moteur : données reçues, nombre de modèles seulement s'il est chargé »
    #[test]
    fn resume_d_un_moteur() {
        let mut e = engine("claude");
        e.accounts = true;
        assert_eq!(engine_summary(&e, None), ["Fournisseur claude", "isolated kernel", "multiple accounts"]);
        let mut o = engine("opencode");
        o.isolation = Isolation::Native;
        assert_eq!(engine_summary(&o, Some(&[model("a")])), ["Fournisseur opencode", "native tools", "single account", "1 model"]);
        assert_eq!(model_count(0), "0 models");
        assert_eq!(model_count(3), "3 models");
    }

    /// « navigation : chaque page une fois, en trois groupes, sans remise à zéro »
    #[test]
    fn navigation_trois_groupes() {
        let pages: Vec<NamedPage> = nav_pages().iter().map(|p| p.page).collect();
        assert_eq!(pages.iter().collect::<HashSet<_>>().len(), pages.len());
        for page in ["defaults", "budgets", "usage", "schedules", "archived", "engines", "providers", "fallbacks", "mcp", "extensions", "trust", "secrets", "harness", "flags"] {
            assert!(pages.contains(&NamedPage::parse(page).unwrap()));
        }
        assert_eq!(filter_nav("", &[]).iter().map(|s| s.title).collect::<Vec<_>>(), ["Account", "Sessions", "Application"]);
        let re = regex::Regex::new(r"(?i)remise à zéro|réinitialis").unwrap();
        assert!(!nav_pages().iter().any(|p| re.is_match(&format!("{} {}", p.title, p.description))));
        assert!(nav_pages().iter().all(|p| !p.title.is_empty() && !p.description.is_empty()));
    }

    /// « recherche d'un réglage : sans accents ni casse, groupes vides masqués, Entrée sur la première page »
    #[test]
    fn recherche_d_un_reglage() {
        let mut claude = engine("claude");
        claude.name = "Claude Code".into();
        let mut codex = engine("codex");
        codex.name = "Codex".into();
        codex.provider_name = "ChatGPT".into();
        let engines = [claude, codex];
        let titles = |q: &str| -> Vec<(&str, Vec<&str>)> {
            filter_nav(q, &engines).into_iter().map(|s| (s.title, s.pages.iter().map(|p| p.nav.title).collect())).collect()
        };
        // Le journal des sessions, puis la page qui porte le journal d'audit.
        assert_eq!(titles("LOG"), [("Sessions", vec!["Log"]), ("Application", vec!["Organization rules"])]);
        assert_eq!(titles("development"), [("Application", vec!["Development"])]);
        assert_eq!(titles("kernels"), [("Application", vec!["Development"])]);
        assert!(filter_nav("zzz", &engines).is_empty());
        assert_eq!(first_found(&filter_nav("zzz", &engines)), None);
        assert_eq!(first_found(&filter_nav("approv", &engines)), Some(named("approvals")));
        assert_eq!(filter_nav("", &engines)[0].engines, None);
        let chatgpt = filter_nav("chatgpt", &engines);
        assert_eq!(chatgpt.len(), 1);
        assert_eq!(chatgpt[0].pages, [FoundPage { nav: nav_pages()[0], found: false }]);
        assert_eq!(chatgpt[0].engines, Some(vec!["codex".to_string()]));
        assert_eq!(first_found(&chatgpt), Some(SettingsPage::engine("codex")));
        assert_eq!(titles("sessions queued"), [("Sessions", vec!["Session monitor"])]);
    }

    #[test]
    fn dev_ins_288_le_moteur_d_apercu_est_un_reglage_local_dans_les_deux_langues() {
        use inser_core::i18n::{Language, with_language};
        for language in Language::ALL {
            with_language(language, || {
                for query in ["aperçu", "APERCU", "Moteur d’aperçu", "moteur d'apercu", "preview", "Preview Engine", "chrome-headless-shell"] {
                    let results = filter_nav_offered(query, &[], |_| false);
                    assert_eq!(first_found(&results), Some(named("engines")), "{query}");
                }
                assert!(filter_nav("preview absent", &[]).is_empty());
                for ordinary in ["", "Agents", "engine", "moteur", "programmes", "OpenCode"] {
                    assert!(!preview_engine_search(ordinary), "{ordinary}");
                }
                assert_eq!(first_found(&filter_nav("codex", &[engine("codex")])), Some(SettingsPage::engine("codex")));
            });
        }
    }

    /// « Apparence (AC-5.4) : une page du groupe Application, trouvée par thème, accent ou texte »
    #[test]
    fn recherche_de_la_langue_dans_les_deux_langues() {
        let check = || {
            for q in ["language", "langue", "English", "anglais", "FRENCH", "français", "francais"] {
                assert_eq!(first_found(&filter_nav(q, &[])), Some(named("appearance")), "{q}");
            }
        };
        check();
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(nav_page(NamedPage::Appearance).title, "Apparence");
            check();
        });
    }

    #[test]
    fn apparence_trouvee() {
        let engines = [engine("claude")];
        let p = nav_page(NamedPage::Appearance);
        assert_eq!((p.title, p.group, p.icon), ("Appearance", NavGroupId::Application, NavIcon::Appearance));
        assert_eq!(settings_page_key(&named("appearance")), "appearance");
        assert_eq!(resolve_settings_page(&named("appearance"), &[]), named("appearance"));
        for q in ["appearance", "THEME", "accent", "text size", "density"] {
            assert_eq!(first_found(&filter_nav(q, &engines)), Some(named("appearance")), "{q}");
        }
    }

    /// « Forfait et usage, Modèles visibles, OpenCode (AC-5.1, AC-5.3) : pages du groupe Compte »
    #[test]
    fn forfait_modeles_opencode() {
        let engines = [engine("claude")];
        assert_eq!((nav_page(NamedPage::Usage).title, nav_page(NamedPage::Usage).group), ("Plan & usage", NavGroupId::Account));
        let m = nav_page(NamedPage::Models);
        assert_eq!((m.title, m.group, m.icon), ("Visible models", NavGroupId::Account, NavIcon::Models));
        // OpenCode n'a plus de ligne : sa page mène à son moteur, ou à la liste sans lui.
        assert!(!nav_pages().iter().any(|p| p.page == NamedPage::Opencode));
        assert_eq!(settings_page_key(&named("models")), "models");
        assert_eq!(resolve_settings_page(&named("models"), &[]), named("models"));
        assert_eq!(resolve_settings_page(&named("opencode"), &[engine("opencode")]), SettingsPage::Engine("opencode".into()));
        assert_eq!(resolve_settings_page(&named("opencode"), &[]), named("engines"));
        assert_eq!(first_found(&filter_nav("plan", &engines)), Some(named("usage")));
        assert_eq!(first_found(&filter_nav("quota", &engines)), Some(named("usage")));
        assert_eq!(first_found(&filter_nav("visible models", &engines)), Some(named("models")));
    }

    /// « nom propre au moteur d'un mode : seulement s'il diffère du libellé d'inser »
    #[test]
    fn nom_propre_d_un_mode() {
        let mut e = engine("claude");
        e.mode_names = [("full", "Bypass permissions"), ("ask", "ask"), ("plan", " ")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(engine_mode_name(&e, PermissionMode::Full, "Yolo").as_deref(), Some("Bypass permissions"));
        assert_eq!(engine_mode_name(&e, PermissionMode::Ask, "Ask"), None);
        assert_eq!(engine_mode_name(&e, PermissionMode::Plan, "Plan"), None);
        assert_eq!(engine_mode_name(&e, PermissionMode::Auto, "Auto"), None);
    }
}
