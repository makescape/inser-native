//! Palette du mode Agents. L’accueil réunit les sessions à reprendre et les commandes.
//! Le sélecteur complet, les réglages et la recherche de fichiers partagent le même champ.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{TaskState, TaskView};
use crate::search::{PaletteItem, PaletteKind, project_name};
use crate::session_list::Grouping;
use crate::settings::pages::{nav_groups, nav_pages, NamedPage, NavIcon};

/// Afficher / masquer le panneau de contexte, écrit comme sous Windows (⌥⌘B sous macOS,
/// `inser_ui::keys`) : lié par `inser_agents_shell::init`, montré ici et dans la barre de titre.
pub const TOGGLE_CONTEXT_SHORTCUT: &str = "Ctrl+Alt+B";

pub const SWITCH_SHORTCUT: &str = "Ctrl+.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PalettePage {
    #[default]
    Home,
    Sessions,
    Settings,
    Recent,
    Files,
}

impl PalettePage {
    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Home => tr("Search sessions, commands, files…", "Rechercher une session, une commande, un fichier…"),
            Self::Sessions => tr("Switch to…", "Changer de session…"),
            Self::Settings => tr("Search settings…", "Rechercher dans les réglages…"),
            Self::Recent => tr("Search recently viewed sessions…", "Rechercher dans les sessions consultées…"),
            Self::Files => tr("Search session files…", "Rechercher un fichier de la session…"),
        }
    }

    /// Les préfixes ne doivent pas empêcher de chercher un vrai nom de fichier ou un réglage.
    pub fn parse(self, query: &str) -> (Scope, &str) {
        let q = query.trim();
        if self == Self::Home && let Some(text) = q.strip_prefix('>') {
            return (Scope::Commands, text.trim_start());
        }
        if matches!(self, Self::Home | Self::Sessions) && let Some(text) = q.strip_prefix('#') {
            return (Scope::AllSessions, text.trim_start());
        }
        (Scope::Default, q)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Default,
    Commands,
    AllSessions,
}

/// Les demandes passent avant les résultats à relire, le travail en cours et les autres fils.
/// La session courante reste au début des récentes dans le sélecteur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Waiting,
    Failed,
    Unread,
    Running,
    Current,
    Recent,
    Archived,
}

impl SessionStatus {
    fn order(self) -> u8 {
        match self {
            Self::Waiting => 0,
            Self::Failed | Self::Unread => 1,
            Self::Running => 2,
            Self::Current => 3,
            Self::Recent => 4,
            Self::Archived => 5,
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Self::Waiting => tr("Needs input", "En attente de réponse"),
            Self::Failed | Self::Unread => tr("To review", "À relire"),
            Self::Running => tr("Running", "En cours"),
            Self::Current | Self::Recent => tr("Recent", "Récentes"),
            Self::Archived => tr("Archived", "Archivées"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => tr("Waiting for your decision", "Attend ta décision"),
            Self::Failed => tr("Failed", "Échec"),
            Self::Unread => tr("Unread", "Non lue"),
            Self::Current => tr("Current", "Actuelle"),
            _ => self.group(),
        }
    }
}

/// Ce que fait une ligne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    OpenSession(String),
    Navigate(PalettePage),
    ShowChanges,
    FindInThread,
    OpenFile { task: String, path: String },
    NewSession,
    AddProject,
    ShowBoard,
    ToggleNav,
    /// Ranger les sessions en une seule liste, ou par projet (Studio).
    GroupSessions(Grouping),
    ToggleContext,
    /// Passer en mode Editor (Ctrl+Maj+A).
    EditorMode,
    /// Recherche dans les dossiers de l'éditeur si le moteur ne fournit pas de fichiers.
    EditorFiles,
    OpenSettings(NamedPage),
}

/// L'icône d'une ligne (la vue la dessine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteIcon {
    /// Le logo du moteur de la session.
    Engine(String),
    /// Une icône Lucide, par son nom (`SquarePen`, `FolderPlus`, `Kanban`, `PanelLeft`, `PanelRight`, `SquareCode`).
    Lucide(&'static str),
    /// L'icône d'une page des réglages.
    Page(NavIcon),
}

/// Une ligne : son groupe, son icône, ce qu'elle dit à droite, ce qu'elle fait.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteRow {
    pub kind: PaletteKind,
    pub key: String,
    pub group: &'static str,
    pub label: String,
    pub texts: Vec<String>,
    pub session: Option<String>,
    pub icon: PaletteIcon,
    pub hint: Option<String>,
    pub status: Option<SessionStatus>,
    pub action: PaletteAction,
}

impl PaletteItem for PaletteRow {
    fn kind(&self) -> PaletteKind {
        self.kind
    }
    fn label(&self) -> &str {
        &self.label
    }
    fn texts(&self) -> &[String] {
        &self.texts
    }
    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }
}

/// Une session telle que la palette la lit.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteSession {
    pub task: TaskView,
    /// `title_of` du store.
    pub title: String,
    /// `session_texts(...)` sans le titre (projet, dossier, identifiant, fil).
    pub texts: Vec<String>,
    pub archived: bool,
    /// Une carte ouverte (`waiting` du store).
    pub waiting: bool,
    pub current: bool,
    pub unread: bool,
}

/// Ce que la palette lit du store.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteInput {
    /// Les sessions sans les chats latéraux, la plus récemment active d'abord (`by_activity`).
    pub sessions: Vec<PaletteSession>,
    pub nav_open: bool,
    pub context_open: bool,
    /// Les pages de réglages que le harness connecté ne sert pas (`hidden_settings_pages`).
    pub hidden_pages: Vec<NamedPage>,
    /// Le rangement de la liste, quand le template le laisse choisir (Studio).
    pub grouping: Option<Grouping>,
}

/// Les lignes de la palette maintenant, dans l'ordre sans recherche.
pub fn palette_rows(input: &PaletteInput) -> Vec<PaletteRow> {
    let mut rows = Vec::new();
    for s in &input.sessions {
        let id = &s.task.task_id;
        let status = match s.task.state {
            _ if s.archived => SessionStatus::Archived,
            _ if s.waiting => SessionStatus::Waiting,
            _ if s.current => SessionStatus::Current,
            TaskState::Failed => SessionStatus::Failed,
            TaskState::Starting | TaskState::Running => SessionStatus::Running,
            _ if s.unread => SessionStatus::Unread,
            _ => SessionStatus::Recent,
        };
        let mut texts = s.texts.clone();
        texts.push(s.task.engine.clone());
        texts.push(status.label().to_string());
        if status.group() != status.label() {
            texts.push(status.group().into());
        }
        rows.push(PaletteRow {
            kind: PaletteKind::Session,
            key: format!("session:{id}"),
            group: "Sessions",
            label: s.title.clone(),
            texts,
            session: Some(id.clone()),
            icon: PaletteIcon::Engine(s.task.engine.clone()),
            hint: Some(project_name(id, &s.task.repo)),
            status: Some(status),
            action: PaletteAction::OpenSession(id.clone()),
        });
    }
    rows.sort_by_key(|r| r.status.map(SessionStatus::order));
    let action = |label: &str, icon: &'static str, action: PaletteAction, hint: Option<&str>| PaletteRow {
        kind: PaletteKind::Action,
        key: format!("action:{label}"),
        group: "Actions",
        label: label.to_string(),
        texts: vec![],
        session: None,
        icon: PaletteIcon::Lucide(icon),
        hint: hint.map(str::to_string),
        status: None,
        action,
    };
    let shortcut = inser_ui::keys::label;
    let mut switch = action(tr("All sessions", "Toutes les sessions"), "Layers", PaletteAction::Navigate(PalettePage::Sessions), Some(&shortcut(SWITCH_SHORTCUT)));
    switch.texts.push("workspaces switch changer espaces".into());
    rows.push(switch);
    rows.push(action(tr("New session", "Nouvelle session"), "SquarePen", PaletteAction::NewSession, Some(&shortcut("Ctrl+N"))));
    let mut files = action(tr("Search files", "Rechercher des fichiers"), "FileSearch", PaletteAction::Navigate(PalettePage::Files), Some(&shortcut("Ctrl+P")));
    files.texts.push("quick open file fichier ouvrir".into());
    rows.push(files);
    rows.push(action(tr("View changes", "Voir les changements"), "FileDiff", PaletteAction::ShowChanges, None));
    rows.push(action(tr("Find in thread", "Rechercher dans le fil"), "Search", PaletteAction::FindInThread, Some(&shortcut("Ctrl+F"))));
    rows.push(action(tr("Add project", "Ajouter un projet"), "FolderPlus", PaletteAction::AddProject, None));
    let mut board = action("Board", "Kanban", PaletteAction::ShowBoard, None);
    board.texts.push("Tableau".into());
    rows.push(board);
    rows.push(action(
        if input.nav_open { tr("Hide sidebar", "Masquer la barre latérale") } else { tr("Show sidebar", "Afficher la barre latérale") },
        "PanelLeft",
        PaletteAction::ToggleNav,
        None,
    ));
    if let Some(grouping) = input.grouping {
        let (label, icon, to) = match grouping {
            Grouping::Inbox => (tr("Group sessions by project", "Grouper les sessions par projet"), "Folder", Grouping::Project),
            Grouping::Project => (tr("Show sessions in one list", "Montrer les sessions en une seule liste"), "Layers", Grouping::Inbox),
        };
        let mut row = action(label, icon, PaletteAction::GroupSessions(to), None);
        row.texts.push("sidebar barre latérale tree arbre".into());
        rows.push(row);
    }
    rows.push(action(
        if input.context_open { tr("Hide context panel", "Masquer le panneau de contexte") } else { tr("Show context panel", "Afficher le panneau de contexte") },
        "PanelRight",
        PaletteAction::ToggleContext,
        Some(&inser_ui::keys::label(TOGGLE_CONTEXT_SHORTCUT)),
    ));
    rows.push(action(tr("Switch to IDE", "Passer à l’IDE"), "SquareCode", PaletteAction::EditorMode, Some(&inser_ui::keys::label("Ctrl+Maj+A"))));
    let mut recent = action(tr("Recently viewed", "Consultées récemment"), "History", PaletteAction::Navigate(PalettePage::Recent), None);
    recent.texts.push("history historique".into());
    rows.push(recent);
    rows.push(action(tr("Settings", "Réglages"), "Settings", PaletteAction::Navigate(PalettePage::Settings), None));
    // Les pages des réglages, dans l'ordre de leur navigation, groupe par groupe.
    let pages = nav_pages();
    for g in nav_groups().iter() {
        for p in pages.iter().filter(|p| p.group == g.id && !input.hidden_pages.contains(&p.page)) {
            rows.push(PaletteRow {
                kind: PaletteKind::Page,
                key: format!("page:{}", p.title),
                group: tr("Settings", "Réglages"),
                label: p.title.to_string(),
                texts: vec![tr("Settings", "Réglages").into(), g.title.to_string(), p.search_aliases().into()],
                session: None,
                icon: PaletteIcon::Page(p.icon),
                hint: Some(g.title.to_string()),
                status: None,
                action: PaletteAction::OpenSettings(p.page),
            });
        }
    }
    rows
}

/// La recherche classe chaque groupe par son meilleur résultat, sans mélanger ses lignes.
/// L’accueil montre trois autres sessions, ou cinq correspondances. La ligne « Toutes les
/// sessions » donne accès au reste, y compris quand une recherche a plus de cinq résultats.
pub fn results<'a>(
    page: PalettePage,
    rows: &[PaletteRow],
    query: &str,
    thread: impl Fn(&str) -> Option<&'a str>,
) -> Vec<usize> {
    let (scope, text) = page.parse(query);
    let ranked = crate::search::ranked_indices(rows, text, thread, |row| match page {
        PalettePage::Sessions => row.status.is_some_and(|s| s != SessionStatus::Archived || scope == Scope::AllSessions),
        PalettePage::Recent => row.session.is_some(),
        PalettePage::Settings => row.kind == PaletteKind::Page,
        PalettePage::Files => matches!(row.action, PaletteAction::OpenFile { .. }),
        PalettePage::Home => scope != Scope::Commands || row.session.is_none(),
    });
    if page != PalettePage::Home {
        return ranked;
    }
    let switch = rows.iter().position(|row| row.action == PaletteAction::Navigate(PalettePage::Sessions));
    let show_sessions = scope != Scope::Commands && (text.is_empty() || ranked.iter().any(|&i| rows[i].session.is_some()));
    let limit = if text.is_empty() && scope == Scope::Default { 3 } else { 5 };
    let mut sections: Vec<(PaletteKind, Vec<usize>)> = Vec::new();
    let mut matches = 0;
    for i in ranked {
        let row = &rows[i];
        if let Some(status) = row.status {
            if matches == limit || (text.is_empty() && (status == SessionStatus::Current
                || (status == SessionStatus::Archived && scope != Scope::AllSessions))) {
                continue;
            }
            matches += 1;
        } else if scope == Scope::AllSessions || (row.kind == PaletteKind::Page && text.is_empty()) || (show_sessions && Some(i) == switch) {
            continue;
        }
        if let Some((_, indices)) = sections.iter_mut().find(|(kind, _)| *kind == row.kind) {
            indices.push(i);
        } else {
            sections.push((row.kind, vec![i]));
        }
    }
    if show_sessions && let Some(index) = switch {
        if let Some((_, sessions)) = sections.iter_mut().find(|(kind, _)| *kind == PaletteKind::Session) {
            sessions.push(index);
        } else {
            sections.insert(0, (PaletteKind::Session, vec![index]));
        }
    }
    sections.into_iter().flat_map(|(_, indices)| indices).collect()
}

pub fn found(rows: &[PaletteRow], query: &str) -> Vec<PaletteRow> {
    results(PalettePage::Home, rows, query, |_| None).into_iter().map(|i| rows[i].clone()).collect()
}

/// ↓ (`down`) ou ↑ : la ligne suivante ou précédente, en boucle.
pub fn move_selection(selected: usize, len: usize, down: bool) -> usize {
    if len == 0 {
        return selected;
    }
    let last = len - 1;
    if down {
        if selected >= last { 0 } else { selected + 1 }
    } else if selected == 0 {
        last
    } else {
        selected - 1
    }
}

/// Ce que la liste dit quand rien ne correspond.
pub fn no_result(query: &str) -> String {
    tr_format!("No results for “{}”.", "Aucun résultat pour « {} ».", query.trim())
}

/// Les groupes de lignes dans l'ordre de leur première ligne (en-têtes de la liste).
pub fn groups(rows: &[PaletteRow]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for r in rows {
        let group = if r.action == PaletteAction::Navigate(PalettePage::Sessions) && out.last() == Some(&"Sessions") { "Sessions" } else { r.group };
        if !out.contains(&group) {
            out.push(group);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::TaskState;
    use crate::search::session_texts;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const C: &str = "desk-1795942000000-cccccc";

    fn session(id: &str, title: &str, archived: bool, waiting: bool) -> PaletteSession {
        let task = TaskView {
            task_id: id.into(),
            repo: "C:/Projets/inser".into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        };
        let texts = session_texts(&task, title, None)[1..].to_vec();
        PaletteSession { task, title: title.into(), texts, archived, waiting, current: false, unread: false }
    }

    /// Comme dans l'original : A « Réglage du filtre », B « Panier » (attend), C « Vieille piste » (archivée).
    fn rows() -> Vec<PaletteRow> {
        palette_rows(&PaletteInput {
            sessions: vec![session(C, "Vieille piste", true, false), session(B, "Panier", false, true), session(A, "Réglage du filtre", false, false)],
            nav_open: true,
            context_open: true,
            hidden_pages: Vec::new(),
            grouping: None,
        })
    }

    fn labels(rows: &[PaletteRow]) -> Vec<&str> {
        rows.iter().map(|r| r.label.as_str()).collect()
    }

    // Les pages détaillées et les archives ne repoussent plus les commandes sous la ligne de flottaison.
    #[test]
    fn order_without_query() {
        let rows = found(&rows(), "");
        assert_eq!(groups(&rows), ["Sessions", "Actions"]);
        let l = labels(&rows);
        assert!(l.contains(&"New session"));
        assert!(l.contains(&"Settings"));
        assert!(!l.contains(&"MCP servers"));
        assert!(!l.contains(&"Vieille piste"));
        assert_eq!(&l[..3], ["Panier", "Réglage du filtre", "All sessions"]);
        assert_eq!(l.iter().filter(|&&name| name == "Panier").count(), 1);
        // Le panneau de contexte montre son raccourci.
        let context = rows.iter().find(|r| r.action == PaletteAction::ToggleContext).unwrap();
        assert_eq!(context.label, "Hide context panel");
        assert_eq!(context.hint.as_deref(), Some(inser_ui::keys::label("Ctrl+Alt+B").as_str()));
    }

    #[test]
    fn portee_des_prefixes_et_des_pages() {
        let rows = rows();
        let search = |page, text| results(page, &rows, text, |_| None).into_iter().map(|i| rows[i].label.as_str()).collect::<Vec<_>>();
        assert_eq!(search(PalettePage::Sessions, ""), ["Panier", "Réglage du filtre"]);
        assert_eq!(search(PalettePage::Sessions, "#"), ["Panier", "Réglage du filtre", "Vieille piste"]);
        assert_eq!(search(PalettePage::Home, "  # piste "), ["Vieille piste", "All sessions"]);
        assert!(search(PalettePage::Home, "#board").is_empty());
        assert_eq!(search(PalettePage::Home, ">switch"), ["Switch to IDE", "All sessions"]);
        assert_eq!(search(PalettePage::Settings, "mcp"), ["MCP servers"]);
        assert!(search(PalettePage::Settings, "panier").is_empty());
        let commands = results(PalettePage::Home, &rows, "> mcp", |_| panic!("lecture de fil pour une commande"));
        assert_eq!(commands.len(), 1);
        assert_eq!(rows[commands[0]].action, PaletteAction::OpenSettings(NamedPage::Mcp));
        assert_eq!(PalettePage::Files.parse(" #note.md"), (Scope::Default, "#note.md"));
        assert_eq!(PalettePage::Files.parse(">notes"), (Scope::Default, ">notes"));
    }

    #[test]
    fn accueil_limite_et_selecteur_par_etat() {
        let mut sessions: Vec<_> = (0..8).map(|i| session(&format!("t{i}"), &format!("Document {i}"), false, i == 6)).collect();
        sessions[6].current = true;
        let pending = palette_rows(&PaletteInput { sessions: vec![sessions[6].clone()], nav_open: true, context_open: false, hidden_pages: vec![], grouping: None });
        assert_eq!(found(&pending, "")[0].status, Some(SessionStatus::Waiting));
        sessions[6].current = false;
        sessions[1].task.state = TaskState::Running;
        sessions[2].current = true;
        sessions[3].unread = true;
        sessions[5].task.state = TaskState::Failed;
        let rows = palette_rows(&PaletteInput { sessions, nav_open: false, context_open: false, hidden_pages: vec![], grouping: None });
        let hits = |page, text| results(page, &rows, text, |_| None).into_iter().filter_map(|i| rows[i].session.as_deref()).collect::<Vec<_>>();
        assert_eq!(hits(PalettePage::Home, ""), ["t6", "t3", "t5"]);
        assert_eq!(hits(PalettePage::Home, "doc"), ["t6", "t3", "t5", "t1", "t2"]);
        assert_eq!(hits(PalettePage::Sessions, ""), ["t6", "t3", "t5", "t1", "t2", "t0", "t4", "t7"]);
        assert_eq!(hits(PalettePage::Sessions, "Document 7"), ["t7"]);
        let matches = results(PalettePage::Home, &rows, "board", |_| Some("board"));
        assert_eq!(rows[matches[0]].action, PaletteAction::ShowBoard);
        assert_eq!(rows[*matches.last().unwrap()].action, PaletteAction::Navigate(PalettePage::Sessions));
    }

    // « recherche sans accents ni casse : les sessions trouvées d'abord ; Entrée ouvre »
    #[test]
    fn search_finds_sessions_first() {
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let f = found(&rows(), "REGLAGE");
            assert_eq!(f[0].label, "Réglage du filtre");
            assert!(labels(&f).contains(&"Serveurs MCP"));
            assert!(!labels(&f).contains(&"Panier"));
            assert_eq!(labels(&found(&rows(), "attend")), ["Panier", "Toutes les sessions"]);
        });
        let rows = rows();
        assert_eq!(labels(&found(&rows, "waiting")), ["Panier", "All sessions"]);
        assert!(labels(&found(&rows, "settings")).contains(&"MCP servers"));
        assert_eq!(labels(&found(&rows, "piste")), ["Vieille piste", "All sessions"]);
        assert_eq!(found(&rows, "filtre")[0].action, PaletteAction::OpenSession(A.into()));
    }

    #[test]
    fn language_search_works_from_either_locale() {
        use inser_core::i18n::{Language, with_language};

        for language in [Language::English, Language::French] {
            with_language(language, || {
                let rows = rows();
                for term in ["Language", "langue", "Français", "francais", "English"] {
                    assert_eq!(found(&rows, term)[0].action, PaletteAction::OpenSettings(NamedPage::Appearance));
                }
            });
        }
    }

    // « Échap ferme… ; une recherche vide le dit » (partie modèle)
    #[test]
    fn empty_search_says_so() {
        assert!(found(&rows(), "zzz").is_empty());
        assert_eq!(no_result("zzz"), "No results for “zzz”.");
    }

    // « ↓ et ↑ parcourent en boucle ; une page des réglages s'ouvre »
    #[test]
    fn arrows_loop_and_page_opens() {
        let f = found(&rows(), "mcp");
        assert_eq!(labels(&f), ["MCP servers"]);
        assert_eq!(move_selection(0, f.len(), true), 0);
        assert_eq!(f[0].action, PaletteAction::OpenSettings(NamedPage::Mcp));
        assert_eq!(move_selection(2, 3, true), 0);
        assert_eq!(move_selection(0, 3, false), 2);
    }
}
