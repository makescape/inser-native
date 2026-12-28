//! Onglets de la colonne de droite (port de `review/tabs.ts`, lot 4, AC-4.1), d'après Codescape
//! (`review/tabs.rs`) : un jeu par session. Seule sa disposition survit à la relance. Fichiers, Changements,
//! Chat latéral, Agents, Mission et la page « Nouvel onglet » s'ouvrent une fois au plus ; les
//! terminaux autant que l'utilisateur en ouvre, chacun avec son numéro. Une tuile de « Nouvel
//! onglet » ouvre son outil à la place de la page ; fermer le dernier onglet laisse la page
//! « Nouvel onglet » (et la colonne se ferme : [`all_closed`], `ContextPanel::change`). Sans session, le jeu (clé
//! [`NO_SESSION`]) commence sur la page « Nouvel onglet ». L'onglet Appareils (US26) n'est
//! proposé qu'avec un service d'appareils installé ([`devices_offered`]).
//!
//! Store : [`ReviewTabs`] (`useReviewTabs`), global ; événement [`ReviewTabsEvent`].
//! Le document déclaratif d'une version (US47) : [`document`].

pub mod document;
mod layout;
pub use layout::{Scope as LayoutScope, TabKind};

use std::collections::HashMap;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global};

use crate::store::AgentsStore;

/// Un onglet de la colonne.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReviewTab {
    /// La page « Nouvel onglet ».
    Home,
    Files,
    Changes,
    Terminal { id: u64 },
    /// Le chat latéral de la session (V3) : un par session, gardé quand son onglet se ferme.
    Side,
    /// Les sous-agents de la session (lot B, AC-2.2) : la liste, ou la fiche de `agent`.
    Agents { agent: Option<String>, turn: Option<u32> },
    /// L'inspecteur des missions (lot C, AC-3.3) : l'appel `call` du tour `turn` ; sans appel, le dernier.
    Mission { call: Option<String>, turn: Option<i64> },
    /// US23 : un aperçu de page locale, ouvert depuis la fiche sur un lien vérifié. Plusieurs par
    /// session ; son état (moteur, profil, navigation) est tenu par `review::preview::PreviewTabs`
    /// sous `id`, et libéré quand l'onglet se ferme.
    Preview { id: u64 },
    /// La place d'un outil après une relance. Ni identifiant de processus, ni droit de l'ouvrir.
    Inactive { tool: TabKind, slot: usize },
    /// US26 : vérifier sur simulateur iOS ou émulateur Android. Un par session, proposé seulement
    /// quand l'application a installé un service d'appareils ([`set_devices_offered`]). La
    /// réservation reste au journal d'`inser-core` : fermer l'onglet ne libère rien.
    Devices,
}

/// US26 : un service d'appareils virtuels est installé (posé par
/// `inser_agents_ui::device_review::set_device_bench`).
struct DevicesOffered(bool);
impl Global for DevicesOffered {}

/// Propose (ou non) l'onglet Appareils : vrai seulement quand un service d'appareils est installé.
pub fn set_devices_offered(offered: bool, cx: &mut App) {
    cx.set_global(DevicesOffered(offered));
}

/// L'onglet Appareils est-il proposé ? Faux tant qu'aucun service n'est installé.
pub fn devices_offered(cx: &App) -> bool {
    cx.try_global::<DevicesOffered>().is_some_and(|g| g.0)
}

impl ReviewTab {
    /// Le relais Bash ne donne pas au PTY local accès au dossier de la tâche.
    /// Les autres onglets dépendent des méthodes annoncées par le daemon.
    pub fn offered(&self, cx: &App) -> bool {
        // Ces deux onglets peuvent être ouverts depuis une mise à jour du store lui-même ; l'aperçu
        // local ne dépend d'aucune méthode du harness.
        if matches!(self, Self::Home | Self::Changes | Self::Preview { .. } | Self::Inactive { .. }) {
            return true;
        }
        // Les appareils sont locaux (inser-core) : seul le service installé compte.
        if *self == Self::Devices {
            return devices_offered(cx);
        }
        let Some(store) = AgentsStore::try_global(cx) else { return true };
        let s = store.read(cx);
        if !s.is_bash() {
            return true;
        }
        match self {
            Self::Home | Self::Changes | Self::Preview { .. } | Self::Devices | Self::Inactive { .. } => true,
            Self::Files => s.harness_offers("harness_list_dir") && s.harness_offers("harness_read_file"),
            Self::Side => s.harness_offers("harness_start") && s.harness_offers("harness_send") && s.harness_offers("harness_session_folder"),
            Self::Agents { .. } => s.bash_subagents,
            Self::Mission { .. } => s.workers_offered() || s.plan_state_offered(),
            Self::Terminal { .. } => super::terminals::LocalTerminal::offered(s, cx),
        }
    }

    /// `home`, `files`, `changes`, `terminal`, `side`, `agents`, `mission`, `preview`, `devices`.
    pub fn kind(&self) -> &'static str {
        match self.tool() {
            TabKind::Home => "home",
            TabKind::Files => "files",
            TabKind::Changes => "changes",
            TabKind::Terminal => "terminal",
            TabKind::Side => "side",
            TabKind::Agents => "agents",
            TabKind::Mission => "mission",
            TabKind::Preview => "preview",
            TabKind::Devices => "devices",
        }
    }
}

/// Les onglets ouverts, dans leur ordre, et celui affiché. Jamais vide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSet {
    pub open: Vec<ReviewTab>,
    pub active: usize,
}

impl TabSet {
    /// Reconnexion à un autre harness. L'actif conserve sa place parmi les outils disponibles.
    pub fn available(&self, cx: &App) -> Option<Self> {
        if self.open.iter().all(|tab| tab.offered(cx)) {
            return None;
        }
        let open: Vec<_> = self.open.iter().filter(|tab| tab.offered(cx)).cloned().collect();
        if open.is_empty() {
            return Some(home_tabs());
        }
        let active = open.iter().position(|tab| tab == active_tab(self)).unwrap_or(0);
        Some(Self { open, active })
    }
}

/// Identifiant stable d'un onglet (`files`, `changes`, `terminal-3`, `preview-2`).
pub fn tab_key(tab: &ReviewTab) -> String {
    match tab {
        ReviewTab::Terminal { id } => format!("terminal-{id}"),
        ReviewTab::Preview { id } => format!("preview-{id}"),
        ReviewTab::Inactive { slot, .. } => format!("inactive-{}-{slot}", tab.kind()),
        other => other.kind().to_string(),
    }
}

/// La clé du jeu d'onglets quand aucune session n'est affichée.
pub const NO_SESSION: &str = "";

/// Une session qu'on regarde pour la première fois : ses changements.
pub fn default_tabs() -> TabSet {
    TabSet { open: vec![ReviewTab::Changes], active: 0 }
}

/// Sans session : la page « Nouvel onglet » (rien à montrer d'une session absente).
pub fn home_tabs() -> TabSet {
    TabSet { open: vec![ReviewTab::Home], active: 0 }
}

/// L'onglet affiché.
pub fn active_tab(set: &TabSet) -> &ReviewTab {
    &set.open[set.active.min(set.open.len().saturating_sub(1))]
}

/// Ce qu'un onglet ouvert montre change : l'onglet Agents passe de la liste à une fiche, l'onglet
/// Mission d'un appel à un autre.
fn differs(open: &ReviewTab, tab: &ReviewTab) -> bool {
    match (open, tab) {
        (ReviewTab::Agents { agent: a, turn: ta }, ReviewTab::Agents { agent: b, turn: tb }) => a != b || ta != tb,
        (ReviewTab::Mission { call: a, turn: ta }, ReviewTab::Mission { call: Some(b), turn: tb }) => a.as_ref() != Some(b) || ta != tb,
        _ => false,
    }
}

/// Affiche `tab` : celui déjà ouvert (sur ce que `tab` montre), sinon un nouveau juste après
/// l'onglet affiché. Depuis la page « Nouvel onglet », il prend sa place.
pub fn show_tab(set: &TabSet, tab: ReviewTab) -> TabSet {
    let key = tab_key(&tab);
    let from_home = *active_tab(set) == ReviewTab::Home && tab != ReviewTab::Home;
    let mut set = set.clone();
    let existing = set.open.iter().position(|t| tab_key(t) == key);
    if let Some(at) = existing.or_else(|| layout::replacement(&set, &tab)) {
        if existing.is_none() || differs(&set.open[at], &tab) {
            set.open[at] = tab;
        }
        if from_home {
            set.open.remove(set.active);
            let active = set.open.iter().position(|t| tab_key(t) == key).unwrap_or(0);
            return TabSet { open: set.open, active };
        }
        set.active = at;
        return set;
    }
    if from_home {
        set.open[set.active] = tab;
        return set;
    }
    set.open.insert(set.active + 1, tab);
    set.active += 1;
    set
}

/// « + » : la page « Nouvel onglet », celle déjà ouverte s'il y en a une, sinon une nouvelle à la fin.
pub fn new_tab(set: &TabSet) -> TabSet {
    if let Some(at) = set.open.iter().position(|t| *t == ReviewTab::Home) {
        return TabSet { open: set.open.clone(), active: at };
    }
    let mut open = set.open.clone();
    open.push(ReviewTab::Home);
    TabSet { active: open.len() - 1, open }
}

/// Ferme l'onglet `key` : le suivant s'affiche (le précédent pour le dernier) ; plus aucun : la
/// page « Nouvel onglet ». Un onglet inconnu ne change rien.
pub fn close_tab(set: &TabSet, key: &str) -> TabSet {
    let Some(at) = set.open.iter().position(|t| tab_key(t) == key) else { return set.clone() };
    let mut open = set.open.clone();
    open.remove(at);
    if open.is_empty() {
        return home_tabs();
    }
    let active = if at < set.active || set.active >= open.len() { set.active.saturating_sub(1) } else { set.active };
    TabSet { open, active }
}

/// « Fermer les autres onglets » : il ne reste que `key`, affiché. Un onglet inconnu ne change rien.
pub fn close_others(set: &TabSet, key: &str) -> TabSet {
    let Some(at) = set.open.iter().position(|t| tab_key(t) == key) else { return set.clone() };
    TabSet { open: vec![set.open[at].clone()], active: 0 }
}

/// « Fermer les onglets à droite » de `key` : l'onglet affiché, s'il en était, laisse la place à
/// `key`. Un onglet inconnu ne change rien.
pub fn close_right(set: &TabSet, key: &str) -> TabSet {
    let Some(at) = set.open.iter().position(|t| tab_key(t) == key) else { return set.clone() };
    let open = set.open[..=at].to_vec();
    TabSet { open, active: set.active.min(at) }
}

/// « Fermer tous les onglets » : il reste la page « Nouvel onglet », comme après la dernière croix.
pub fn close_all(_set: &TabSet) -> TabSet {
    home_tabs()
}

/// Le jeu que rend une opération quand l'utilisateur a tout fermé (le dernier onglet, ou « Fermer
/// tous les onglets ») : vide. [`ReviewTabs::apply`] le remplace par la page « Nouvel onglet » et
/// le signale ([`Applied::emptied`]) : la colonne se ferme alors.
pub fn all_closed() -> TabSet {
    TabSet { open: Vec::new(), active: 0 }
}

/// Fermer `key` à la main (croix, Suppr, Ctrl+W, clic du milieu, menu) : [`close_tab`], sauf le
/// dernier onglet, qui rend [`all_closed`] (même la page « Nouvel onglet » seule : la colonne se
/// ferme). Un onglet inconnu ne change rien.
pub fn close_by_hand(set: &TabSet, key: &str) -> TabSet {
    if closes_last(set, key) { all_closed() } else { close_tab(set, key) }
}

/// Déplace l'onglet `key` au rang `to` (borné au dernier) ; l'onglet affiché reste affiché. Un
/// onglet inconnu ne change rien.
pub fn move_tab(set: &TabSet, key: &str, to: usize) -> TabSet {
    let Some(from) = set.open.iter().position(|t| tab_key(t) == key) else { return set.clone() };
    let to = to.min(set.open.len() - 1);
    if from == to {
        return set.clone();
    }
    let shown = tab_key(active_tab(set));
    let mut open = set.open.clone();
    let tab = open.remove(from);
    open.insert(to, tab);
    let active = open.iter().position(|t| tab_key(t) == shown).unwrap_or(0);
    TabSet { open, active }
}

/// Déplace l'onglet `key` d'un cran (`step` : -1 à gauche, +1 à droite) ; au bord, rien (pas de
/// boucle : l'onglet ne saute pas d'un bout à l'autre).
pub fn step_tab(set: &TabSet, key: &str, step: isize) -> TabSet {
    let Some(from) = set.open.iter().position(|t| tab_key(t) == key) else { return set.clone() };
    let to = from as isize + step;
    if to < 0 || to as usize >= set.open.len() {
        return set.clone();
    }
    move_tab(set, key, to as usize)
}

/// L'onglet voisin de l'affiché (`step` : +1 suivant, -1 précédent), en boucle.
pub fn cycle_tab(set: &TabSet, step: isize) -> TabSet {
    let n = set.open.len() as isize;
    let active = (set.active.min(set.open.len().saturating_sub(1)) as isize + step).rem_euclid(n.max(1)) as usize;
    TabSet { open: set.open.clone(), active }
}

/// Les onglets de `before` absents de `after` : ceux qu'une opération a fermés.
pub fn closed_tabs(before: &TabSet, after: &TabSet) -> Vec<ReviewTab> {
    before.open.iter().filter(|t| !after.open.iter().any(|a| tab_key(a) == tab_key(t))).cloned().collect()
}

/// Affiche l'onglet de rang `index` (Ctrl+1…) ; `None` : aucun onglet à ce rang.
pub fn select_tab(set: &TabSet, index: i64) -> Option<TabSet> {
    if index < 0 || index as usize >= set.open.len() {
        return None;
    }
    Some(TabSet { open: set.open.clone(), active: index as usize })
}

/// Fermer `key` ferme-t-il le dernier onglet du jeu ? (La colonne se ferme alors.)
pub fn closes_last(set: &TabSet, key: &str) -> bool {
    set.open.len() == 1 && tab_key(&set.open[0]) == key
}

/// Les onglets de `task_id` ; une session jamais regardée : le défaut ([`home_tabs`] sans session).
pub fn tabs_of(sets: &HashMap<String, TabSet>, task_id: &str) -> TabSet {
    sets.get(task_id).cloned().unwrap_or_else(|| if task_id == NO_SESSION { home_tabs() } else { default_tabs() })
}

/// Ce qu'a fait [`ReviewTabs::apply`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// Les onglets fermés.
    pub closed: Vec<ReviewTab>,
    /// L'opération a tout fermé ([`all_closed`]) : il reste la page « Nouvel onglet ».
    pub emptied: bool,
}

/// Les onglets d'une session ont changé (`task_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewTabsEvent {
    Changed(String),
}

/// Le store des onglets de la colonne de droite.
#[derive(Debug)]
pub struct ReviewTabs {
    /// Le jeu d'onglets de chaque session regardée ([`NO_SESSION`] : aucune session).
    pub sets: HashMap<String, TabSet>,
    /// Numéro du prochain terminal (unique dans la fenêtre).
    pub next_terminal: u64,
    layouts: HashMap<String, layout::Scope>,
}

impl Default for ReviewTabs {
    fn default() -> Self {
        Self { sets: HashMap::new(), next_terminal: 1, layouts: HashMap::new() }
    }
}

impl EventEmitter<ReviewTabsEvent> for ReviewTabs {}

struct ReviewTabsGlobal(Entity<ReviewTabs>);
impl Global for ReviewTabsGlobal {}

impl ReviewTabs {
    /// Crée le store global (une fois).
    pub fn init(cx: &mut App) {
        if cx.try_global::<ReviewTabsGlobal>().is_none() {
            let tabs = cx.new(|_| ReviewTabs::default());
            layout::watch(&tabs, layout::Scope::current, cx);
            cx.set_global(ReviewTabsGlobal(tabs));
        }
    }

    /// Le store global (créé au besoin).
    pub fn global(cx: &mut App) -> Entity<ReviewTabs> {
        Self::init(cx);
        cx.global::<ReviewTabsGlobal>().0.clone()
    }

    /// Les onglets de `task_id` (le défaut si jamais regardée).
    pub fn tabs(&self, task_id: &str) -> TabSet {
        tabs_of(&self.sets, task_id)
    }

    fn put(&mut self, task_id: &str, next: TabSet, cx: &mut Context<Self>) {
        if self.sets.get(task_id) == Some(&next) {
            return;
        }
        self.sets.insert(task_id.to_string(), next);
        cx.emit(ReviewTabsEvent::Changed(task_id.to_string()));
        cx.notify();
    }

    /// Affiche (ou ouvre) `tab` dans les onglets de `task_id`.
    pub fn show(&mut self, task_id: &str, tab: ReviewTab, cx: &mut Context<Self>) {
        if !tab.offered(cx) {
            return;
        }
        let next = show_tab(&self.tabs(task_id), tab);
        self.put(task_id, next, cx);
    }

    /// Ouvre un nouvel onglet Terminal ; rend son numéro.
    pub fn open_terminal(&mut self, task_id: &str, cx: &mut Context<Self>) -> u64 {
        let id = self.next_terminal;
        self.next_terminal += 1;
        self.show(task_id, ReviewTab::Terminal { id }, cx);
        id
    }

    /// « + » : la page « Nouvel onglet ».
    pub fn new_tab(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let next = new_tab(&self.tabs(task_id));
        self.put(task_id, next, cx);
    }

    /// Ferme un onglet ; le dernier fermé laisse la page « Nouvel onglet ».
    pub fn close(&mut self, task_id: &str, key: &str, cx: &mut Context<Self>) {
        let current = self.tabs(task_id);
        let next = close_tab(&current, key);
        if next != current {
            self.put(task_id, next, cx);
        }
    }

    /// Applique `op` aux onglets de `task_id` (fermer les autres, à droite, tous ; déplacer) sur le
    /// jeu tel qu'il est maintenant ; rend les onglets fermés, dont l'appelant libère les
    /// ressources (les shells des terminaux), et si `op` a tout fermé ([`all_closed`]).
    pub fn apply(&mut self, task_id: &str, op: impl FnOnce(&TabSet) -> TabSet, cx: &mut Context<Self>) -> Applied {
        let current = self.tabs(task_id);
        let mut next = op(&current);
        // Le jeu n'est jamais vide et son actif existe, quoi que fasse `op`.
        let emptied = next.open.is_empty();
        if emptied {
            next = close_all(&current);
        }
        next.active = next.active.min(next.open.len() - 1);
        if next == current {
            // La page « Nouvel onglet » seule, fermée : rien ne change, mais tout a été fermé.
            return Applied { closed: Vec::new(), emptied };
        }
        let closed = closed_tabs(&current, &next);
        self.put(task_id, next, cx);
        Applied { closed, emptied }
    }

    /// Ctrl+1… : `false` si aucun onglet à ce rang.
    pub fn select(&mut self, task_id: &str, index: i64, cx: &mut Context<Self>) -> bool {
        match select_tab(&self.tabs(task_id), index) {
            Some(next) => {
                self.put(task_id, next, cx);
                true
            }
            None => false,
        }
    }

    /// Oublie les onglets d'une session (supprimée).
    pub fn forget(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.layouts.remove(task_id);
        if self.sets.remove(task_id).is_some() {
            cx.emit(ReviewTabsEvent::Changed(task_id.to_string()));
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    fn keys(set: &TabSet) -> (Vec<String>, usize) {
        (set.open.iter().map(tab_key).collect(), set.active)
    }
    fn k(open: &[&str], active: usize) -> (Vec<String>, usize) {
        (open.iter().map(|s| s.to_string()).collect(), active)
    }
    fn term(id: u64) -> ReviewTab {
        ReviewTab::Terminal { id }
    }

    /// « une session commence sur Changements ; sans session, sur la page « Nouvel onglet » »
    #[test]
    fn commence_sur_changements() {
        assert_eq!(keys(&default_tabs()), k(&["changes"], 0));
        assert_eq!(tab_key(active_tab(&default_tabs())), "changes");
        let sets = HashMap::new();
        assert_eq!(keys(&tabs_of(&sets, "desk-a")), k(&["changes"], 0));
        assert_eq!(keys(&tabs_of(&sets, NO_SESSION)), k(&["home"], 0));
    }

    /// « afficher : l'onglet déjà ouvert, sinon un nouveau après celui affiché »
    #[test]
    fn afficher() {
        let mut set = show_tab(&default_tabs(), ReviewTab::Files);
        assert_eq!(keys(&set), k(&["changes", "files"], 1));
        set = show_tab(&set, ReviewTab::Changes);
        assert_eq!(keys(&set), k(&["changes", "files"], 0));
        set = show_tab(&set, term(3));
        assert_eq!(keys(&set), k(&["changes", "terminal-3", "files"], 1));
        set = show_tab(&set, term(4));
        assert_eq!(keys(&set), k(&["changes", "terminal-3", "terminal-4", "files"], 2));
        assert_eq!(show_tab(&set, term(4)), set);
    }

    /// « fermer : le suivant s'affiche, le précédent pour le dernier ; plus rien : la page « Nouvel onglet » »
    #[test]
    fn fermer() {
        let set = TabSet { open: vec![ReviewTab::Changes, ReviewTab::Files, term(1)], active: 1 };
        assert_eq!(keys(&close_tab(&set, "files")), k(&["changes", "terminal-1"], 1));
        let at2 = TabSet { active: 2, ..set.clone() };
        assert_eq!(keys(&close_tab(&at2, "terminal-1")), k(&["changes", "files"], 1));
        assert_eq!(keys(&close_tab(&at2, "changes")), k(&["files", "terminal-1"], 1));
        assert_eq!(close_tab(&set, "inconnu"), set);
        assert_eq!(keys(&close_tab(&default_tabs(), "changes")), k(&["home"], 0));
        // La page seule, fermée : elle reste (la colonne, elle, se ferme).
        assert_eq!(close_tab(&home_tabs(), "home"), home_tabs());
    }

    /// « fermer le dernier onglet ferme la colonne ; un autre, non »
    #[test]
    fn fermer_le_dernier() {
        assert!(closes_last(&default_tabs(), "changes"));
        assert!(closes_last(&home_tabs(), "home"));
        assert!(!closes_last(&default_tabs(), "files"));
        let two = TabSet { open: vec![ReviewTab::Changes, ReviewTab::Files], active: 0 };
        assert!(!closes_last(&two, "changes"));
        // Fermé à la main : le dernier vide le jeu (la colonne se ferme), un autre non.
        assert_eq!(close_by_hand(&default_tabs(), "changes"), all_closed());
        assert_eq!(close_by_hand(&home_tabs(), "home"), all_closed());
        assert_eq!(keys(&close_by_hand(&two, "changes")), k(&["files"], 0));
        assert_eq!(close_by_hand(&two, "inconnu"), two);
    }

    fn quatre(active: usize) -> TabSet {
        TabSet { open: vec![ReviewTab::Changes, ReviewTab::Files, term(1), term(2)], active }
    }

    /// « fermer les autres : il ne reste que l'onglet choisi, affiché »
    #[test]
    fn fermer_les_autres() {
        assert_eq!(keys(&close_others(&quatre(0), "terminal-1")), k(&["terminal-1"], 0));
        assert_eq!(keys(&close_others(&quatre(2), "terminal-1")), k(&["terminal-1"], 0));
        assert_eq!(close_others(&quatre(1), "inconnu"), quatre(1));
        // Un seul onglet : rien à fermer.
        assert_eq!(close_others(&default_tabs(), "changes"), default_tabs());
    }

    /// « fermer à droite : l'affiché à droite laisse la place à l'onglet choisi »
    #[test]
    fn fermer_a_droite() {
        assert_eq!(keys(&close_right(&quatre(0), "files")), k(&["changes", "files"], 0));
        assert_eq!(keys(&close_right(&quatre(3), "files")), k(&["changes", "files"], 1));
        assert_eq!(keys(&close_right(&quatre(1), "changes")), k(&["changes"], 0));
        // Le dernier : rien à sa droite.
        assert_eq!(close_right(&quatre(1), "terminal-2"), quatre(1));
        assert_eq!(close_right(&quatre(1), "inconnu"), quatre(1));
    }

    /// « fermer tous : il reste la page « Nouvel onglet » »
    #[test]
    fn fermer_tous() {
        assert_eq!(keys(&close_all(&quatre(2))), k(&["home"], 0));
        let home = TabSet { open: vec![ReviewTab::Home], active: 0 };
        assert_eq!(close_all(&home), home);
    }

    /// « déplacer : l'onglet affiché le reste ; au bord, rien ; un onglet inconnu ne change rien »
    #[test]
    fn deplacer() {
        assert_eq!(keys(&move_tab(&quatre(0), "changes", 2)), k(&["files", "terminal-1", "changes", "terminal-2"], 2));
        assert_eq!(keys(&move_tab(&quatre(3), "terminal-2", 0)), k(&["terminal-2", "changes", "files", "terminal-1"], 0));
        // L'affiché n'est pas celui qu'on déplace : il garde sa place dans le nouvel ordre.
        assert_eq!(keys(&move_tab(&quatre(1), "changes", 3)), k(&["files", "terminal-1", "terminal-2", "changes"], 0));
        // Rang hors de la bande : le dernier.
        assert_eq!(keys(&move_tab(&quatre(0), "files", 99)), k(&["changes", "terminal-1", "terminal-2", "files"], 0));
        assert_eq!(move_tab(&quatre(1), "files", 1), quatre(1));
        assert_eq!(move_tab(&quatre(1), "inconnu", 0), quatre(1));
        assert_eq!(keys(&step_tab(&quatre(1), "files", -1)), k(&["files", "changes", "terminal-1", "terminal-2"], 0));
        assert_eq!(keys(&step_tab(&quatre(1), "files", 1)), k(&["changes", "terminal-1", "files", "terminal-2"], 2));
        assert_eq!(step_tab(&quatre(0), "changes", -1), quatre(0));
        assert_eq!(step_tab(&quatre(0), "terminal-2", 1), quatre(0));
        assert_eq!(step_tab(&quatre(0), "inconnu", 1), quatre(0));
        assert_eq!(step_tab(&default_tabs(), "changes", 1), default_tabs());
    }

    /// « onglet suivant / précédent : en boucle »
    #[test]
    fn suivant_precedent() {
        assert_eq!(cycle_tab(&quatre(3), 1).active, 0);
        assert_eq!(cycle_tab(&quatre(0), -1).active, 3);
        assert_eq!(cycle_tab(&quatre(1), 1).active, 2);
        assert_eq!(cycle_tab(&default_tabs(), 1), default_tabs());
    }

    /// « les onglets fermés par une opération »
    #[test]
    fn onglets_fermes() {
        let closed = closed_tabs(&quatre(0), &close_others(&quatre(0), "files"));
        assert_eq!(closed, vec![ReviewTab::Changes, term(1), term(2)]);
        assert!(closed_tabs(&quatre(0), &move_tab(&quatre(0), "files", 3)).is_empty());
    }

    /// « Ctrl+1… : le rang existant seulement »
    #[test]
    fn ctrl_rang() {
        let set = TabSet { open: vec![ReviewTab::Changes, ReviewTab::Files], active: 0 };
        assert_eq!(keys(&select_tab(&set, 1).unwrap()), k(&["changes", "files"], 1));
        assert_eq!(select_tab(&set, 0), Some(set.clone()));
        assert_eq!(select_tab(&set, 2), None);
        assert_eq!(select_tab(&set, -1), None);
    }

    /// « store : un jeu d'onglets par session, gardé ; le dernier fermé laisse « Nouvel onglet » »
    #[gpui_kit::test]
    fn store_un_jeu_par_session(cx: &mut TestAppContext) {
        let tabs = cx.update(ReviewTabs::global);
        tabs.update(cx, |t, cx| t.show("desk-a", ReviewTab::Files, cx));
        assert_eq!(tabs.update(cx, |t, cx| t.open_terminal("desk-a", cx)), 1);
        assert_eq!(tabs.update(cx, |t, cx| t.open_terminal("desk-b", cx)), 2);
        tabs.read_with(cx, |t, _| {
            assert_eq!(keys(&t.tabs("desk-a")), k(&["changes", "files", "terminal-1"], 2));
            assert_eq!(keys(&t.tabs("desk-b")), k(&["changes", "terminal-2"], 1));
            assert_eq!(keys(&t.tabs("desk-c")), k(&["changes"], 0));
            assert!(!t.sets.contains_key("desk-c"));
        });
        assert!(tabs.update(cx, |t, cx| t.select("desk-a", 0, cx)));
        assert!(!tabs.update(cx, |t, cx| t.select("desk-a", 5, cx)));
        tabs.read_with(cx, |t, _| assert_eq!(t.tabs("desk-a").active, 0));
        tabs.update(cx, |t, cx| {
            t.close("desk-b", "terminal-2", cx);
            t.close("desk-b", "changes", cx);
        });
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs("desk-b")), k(&["home"], 0)));
        tabs.update(cx, |t, cx| t.forget("desk-a", cx));
        tabs.read_with(cx, |t, _| assert!(!t.sets.contains_key("desk-a")));
        // Sans session : la page « Nouvel onglet » ; une tuile l'y remplace, « + » la rouvre.
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs(NO_SESSION)), k(&["home"], 0)));
        tabs.update(cx, |t, cx| t.show(NO_SESSION, ReviewTab::Changes, cx));
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs(NO_SESSION)), k(&["changes"], 0)));
        tabs.update(cx, |t, cx| t.new_tab(NO_SESSION, cx));
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs(NO_SESSION)), k(&["changes", "home"], 1)));
    }

    /// « store : une opération en lot rend les onglets fermés ; sans effet, rien ne change »
    #[gpui_kit::test]
    fn store_operations_en_lot(cx: &mut TestAppContext) {
        let tabs = cx.update(ReviewTabs::global);
        tabs.update(cx, |t, cx| {
            t.show("desk-a", ReviewTab::Files, cx);
            t.open_terminal("desk-a", cx);
            t.open_terminal("desk-b", cx);
        });
        let done = tabs.update(cx, |t, cx| t.apply("desk-a", |s| close_others(s, "files"), cx));
        assert_eq!(done, Applied { closed: vec![ReviewTab::Changes, term(1)], emptied: false });
        tabs.read_with(cx, |t, _| {
            assert_eq!(keys(&t.tabs("desk-a")), k(&["files"], 0));
            // L'autre session ne bouge pas.
            assert_eq!(keys(&t.tabs("desk-b")), k(&["changes", "terminal-2"], 1));
        });
        assert_eq!(tabs.update(cx, |t, cx| t.apply("desk-a", |s| close_others(s, "files"), cx)), Applied::default());
        assert_eq!(tabs.update(cx, |t, cx| t.apply("desk-b", |s| step_tab(s, "changes", 1), cx)), Applied::default());
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs("desk-b")), k(&["terminal-2", "changes"], 0)));
        // Une opération qui vide le jeu laisse la page « Nouvel onglet » et le dit.
        let done = tabs.update(cx, |t, cx| t.apply("desk-b", |s| TabSet { open: Vec::new(), active: s.active }, cx));
        assert_eq!(done, Applied { closed: vec![term(2), ReviewTab::Changes], emptied: true });
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs("desk-b")), k(&["home"], 0)));
        // La page seule, fermée à la main : rien ne change dans le jeu, mais tout est fermé.
        let done = tabs.update(cx, |t, cx| t.apply("desk-b", |s| close_by_hand(s, "home"), cx));
        assert_eq!(done, Applied { closed: Vec::new(), emptied: true });
        // Sans session, le même chemin.
        let done = tabs.update(cx, |t, cx| t.apply(NO_SESSION, |s| close_by_hand(s, "home"), cx));
        assert_eq!(done, Applied { closed: Vec::new(), emptied: true });
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs(NO_SESSION)), k(&["home"], 0)));
    }

    /// « « Nouvel onglet » : une tuile ouvre son outil à la place de la page ; une seule page à la fois »
    #[test]
    fn nouvel_onglet() {
        let mut set = new_tab(&default_tabs());
        assert_eq!(keys(&set), k(&["changes", "home"], 1));
        assert_eq!(keys(&new_tab(&TabSet { active: 0, ..set.clone() })), k(&["changes", "home"], 1));
        set = show_tab(&set, ReviewTab::Side);
        assert_eq!(keys(&set), k(&["changes", "side"], 1));
        set = show_tab(&new_tab(&set), ReviewTab::Changes);
        assert_eq!(keys(&set), k(&["changes", "side"], 0));
        assert_eq!(keys(&show_tab(&set, ReviewTab::Files)), k(&["changes", "files", "side"], 1));
    }

    /// « Agents : un onglet par session, qui passe de la liste à la fiche d'un sous-agent et retour »
    #[test]
    fn agents() {
        let mut set = show_tab(&default_tabs(), ReviewTab::Agents { agent: None, turn: None });
        assert_eq!(keys(&set), k(&["changes", "agents"], 1));
        set = show_tab(&TabSet { active: 0, ..set }, ReviewTab::Agents { agent: Some("toolu_1-2".into()), turn: None });
        assert_eq!(set.open, [ReviewTab::Changes, ReviewTab::Agents { agent: Some("toolu_1-2".into()), turn: None }]);
        assert_eq!(set.active, 1);
        assert_eq!(show_tab(&set, ReviewTab::Agents { agent: Some("toolu_1-2".into()), turn: None }), set);
        assert_eq!(*active_tab(&show_tab(&set, ReviewTab::Agents { agent: None, turn: None })), ReviewTab::Agents { agent: None, turn: None });
    }

    /// « US23 (T113) : un onglet d'aperçu par ouverture, propre à sa session ; le fermer ne touche
    /// ni l'autre session ni ses autres onglets ; il reste proposé avec n'importe quel harness »
    #[gpui_kit::test]
    fn us23_apercu_un_onglet_par_ouverture_et_par_session(cx: &mut TestAppContext) {
        let p = |id| ReviewTab::Preview { id };
        assert_eq!(tab_key(&p(7)), "preview-7");
        assert_eq!(p(7).kind(), "preview");
        // Deux aperçus dans la même session coexistent ; rouvrir le même ne le duplique pas.
        let mut set = show_tab(&default_tabs(), p(1));
        set = show_tab(&set, p(3));
        assert_eq!(keys(&set), k(&["changes", "preview-1", "preview-3"], 2));
        assert_eq!(show_tab(&set, p(3)), set);
        // Fermer l'un rend l'onglet voisin, et le signale comme fermé (sa poignée sera libérée).
        let closed = close_tab(&set, "preview-3");
        assert_eq!(keys(&closed), k(&["changes", "preview-1"], 1));
        assert_eq!(closed_tabs(&set, &closed), vec![p(3)]);

        let tabs = cx.update(ReviewTabs::global);
        tabs.update(cx, |t, cx| {
            t.show("desk-a", p(1), cx);
            t.show("desk-b", p(2), cx);
        });
        let done = tabs.update(cx, |t, cx| t.apply("desk-a", |s| close_by_hand(s, "preview-1"), cx));
        assert_eq!(done, Applied { closed: vec![p(1)], emptied: false });
        tabs.read_with(cx, |t, _| {
            assert_eq!(keys(&t.tabs("desk-a")), k(&["changes"], 0));
            assert_eq!(keys(&t.tabs("desk-b")), k(&["changes", "preview-2"], 1));
        });
        // Bash ou non, l'aperçu local ne dépend d'aucune méthode du harness.
        cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.bash = true;
                s
            });
            AgentsStore::set_global(cx, store);
            assert!(p(2).offered(cx));
            assert_eq!(TabSet { open: vec![ReviewTab::Changes, p(2)], active: 1 }.available(cx), None);
        });
    }

    /// « US26 (T128) : un onglet Appareils par session, proposé seulement quand un service
    /// d'appareils est installé (Bash ou non, il ne dépend d'aucune méthode du harness) ; il se
    /// referme comme les autres et disparaît à la relecture si le service est retiré »
    #[gpui_kit::test]
    fn us26_onglet_appareils_un_par_session_selon_le_service(cx: &mut TestAppContext) {
        let d = ReviewTab::Devices;
        assert_eq!((tab_key(&d), d.kind()), ("devices".to_string(), "devices"));
        let set = show_tab(&default_tabs(), d.clone());
        assert_eq!(keys(&set), k(&["changes", "devices"], 1));
        assert_eq!(show_tab(&set, d.clone()), set, "un seul onglet Appareils par session");
        assert_eq!(keys(&close_by_hand(&set, "devices")), k(&["changes"], 0));
        // Depuis « Nouvel onglet », il prend la place de la page.
        assert_eq!(keys(&show_tab(&new_tab(&default_tabs()), d.clone())), k(&["changes", "devices"], 1));

        let tabs = cx.update(ReviewTabs::global);
        // Sans service : ni proposé ni ouvert.
        cx.update(|cx| assert!(!devices_offered(cx) && !d.offered(cx)));
        tabs.update(cx, |t, cx| t.show("desk-a", d.clone(), cx));
        tabs.read_with(cx, |t, _| assert!(!t.sets.contains_key("desk-a")));
        // Service installé : un onglet par session, gardé avec le jeu de la session.
        cx.update(|cx| set_devices_offered(true, cx));
        tabs.update(cx, |t, cx| {
            t.show("desk-a", d.clone(), cx);
            t.show("desk-b", d.clone(), cx);
            t.show("desk-a", d.clone(), cx);
        });
        tabs.read_with(cx, |t, _| {
            assert_eq!(keys(&t.tabs("desk-a")), k(&["changes", "devices"], 1));
            assert_eq!(keys(&t.tabs("desk-b")), k(&["changes", "devices"], 1));
        });
        tabs.update(cx, |t, cx| assert!(t.select("desk-a", 0, cx)));
        tabs.update(cx, |t, cx| t.show("desk-a", d.clone(), cx));
        tabs.read_with(cx, |t, _| assert_eq!(keys(&t.tabs("desk-a")), k(&["changes", "devices"], 1)));
        cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.bash = true;
                s
            });
            AgentsStore::set_global(cx, store);
            assert!(d.offered(cx), "Bash : aucune méthode du harness n'est requise");
            let set = TabSet { open: vec![ReviewTab::Changes, d.clone()], active: 1 };
            assert_eq!(set.available(cx), None);
            // Service retiré : l'onglet n'est plus proposé et quitte le jeu relu.
            set_devices_offered(false, cx);
            assert!(!devices_offered(cx));
            assert_eq!(set.available(cx), Some(TabSet { open: vec![ReviewTab::Changes], active: 0 }));
        });
        // Refermable : seule la croix le retire, l'autre session garde le sien.
        let done = tabs.update(cx, |t, cx| t.apply("desk-a", |s| close_by_hand(s, "devices"), cx));
        assert_eq!(done, Applied { closed: vec![d.clone()], emptied: false });
        tabs.read_with(cx, |t, _| {
            assert_eq!(keys(&t.tabs("desk-a")), k(&["changes"], 0));
            assert_eq!(keys(&t.tabs("desk-b")), k(&["changes", "devices"], 1));
        });
    }

    /// Une ligne de sous-agent d'une session Bash ouvre sa fiche dès que le moteur annonce les siens ;
    /// un Bash plus ancien n'en a pas, et l'onglet Mission reste au Kernel.
    #[gpui_kit::test]
    fn bash_offre_l_onglet_agents_quand_il_les_annonce(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.bash = true;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let agents = ReviewTab::Agents { agent: Some("agents-1-1-1".into()), turn: Some(1) };
            assert!(!agents.offered(cx));
            store.update(cx, |s, _| s.bash_subagents = true);
            assert!(agents.offered(cx));
            assert!(!ReviewTab::Mission { call: None, turn: None }.offered(cx));
        });
    }

    /// « Mission (lot C) : un onglet par session, sur l'appel cliqué ; « Nouvel onglet » le rouvre sur celui qu'il montrait »
    #[test]
    fn mission() {
        let m = |call: &str, turn| ReviewTab::Mission { call: Some(call.into()), turn: Some(turn) };
        let mut set = show_tab(&default_tabs(), m("toolu_p", 2));
        assert_eq!(keys(&set), k(&["changes", "mission"], 1));
        set = show_tab(&TabSet { active: 0, ..set }, m("toolu_w", 3));
        assert_eq!(set.open[1], m("toolu_w", 3));
        assert_eq!(set.active, 1);
        assert_eq!(show_tab(&set, m("toolu_w", 3)), set);
        let bare = ReviewTab::Mission { call: None, turn: None };
        assert_eq!(*active_tab(&show_tab(&TabSet { active: 0, ..set }, bare)), m("toolu_w", 3));
    }
}
