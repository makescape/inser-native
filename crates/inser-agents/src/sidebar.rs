//! La barre latérale des agents (logique de `AgentsSidebar.tsx` et `DeleteSessionsDialog.tsx`,
//! lot 2, AC-2.1 et AC-2.4) : le filtre par projet (son menu, son libellé) et le dialogue qui
//! supprime plusieurs sessions (une sélection, ou toutes celles d'un projet). Sans vue.
//!
//! La recherche de la barre est `set_session_query` du store (Échap l'efface, ↓ va à la liste,
//! [`crate::session_list::SESSION_LIST_ID`]).

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use crate::search::ProjectGroup;

/// Ce que fait une entrée du menu du filtre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterAction {
    /// `toggle_project_filter(None)` : tous les projets.
    All,
    /// `toggle_project_filter(Some(key))`.
    Toggle(String),
    /// `new_session(path)` dans le seul projet choisi.
    NewSession(Option<String>),
    /// Copier le chemin du dossier (notification « Dossier copié : … »).
    CopyPath(String),
    /// Ouvrir le dialogue [`DeleteSessionsForm`] sur ces sessions et ce projet.
    Delete { ids: Vec<String>, project: ProjectTarget },
}

/// Une entrée du menu du filtre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterEntry {
    Separator,
    Item {
        label: String,
        title: Option<String>,
        /// Coché (`Check`), sinon l'icône `Folder` (ou `SquareDashed` pour « Sans projet »).
        checked: bool,
        /// `false` : « Sans projet » (icône `SquareDashed`).
        folder: bool,
        danger: bool,
        action: FilterAction,
    },
}

/// Le libellé du bouton du filtre.
pub fn filter_label(groups: &[ProjectGroup], filter: &[String]) -> String {
    let names: Vec<&str> = groups.iter().filter(|g| filter.contains(&g.key)).map(|g| g.name.as_str()).collect();
    if names.is_empty() { tr("Filter by project", "Filtrer par projet").into() } else { tr_format!("Filter by project: {}", "Filtrer par projet : {}", names.join(", ")) }
}

/// Le menu du filtre : tous les projets, chacun (coche), puis, un seul choisi, ses actions.
pub fn filter_menu(groups: &[ProjectGroup], filter: &[String]) -> Vec<FilterEntry> {
    let mut items = vec![FilterEntry::Item {
        label: tr("All projects", "Tous les projets").into(),
        title: None,
        checked: filter.is_empty(),
        folder: true,
        danger: false,
        action: FilterAction::All,
    }];
    for g in groups {
        items.push(FilterEntry::Item {
            label: g.name.clone(),
            title: Some(g.path.clone().unwrap_or_else(|| tr("Sessions without a project", "Sessions sans projet").into())),
            checked: filter.contains(&g.key),
            folder: g.path.is_some(),
            danger: false,
            action: FilterAction::Toggle(g.key.clone()),
        });
    }
    let only = if filter.len() == 1 { groups.iter().find(|g| g.key == filter[0]) } else { None };
    if let Some(only) = only {
        items.push(FilterEntry::Separator);
        items.push(FilterEntry::Item {
            label: tr("New session", "Nouvelle session").into(),
            title: None,
            checked: false,
            folder: true,
            danger: false,
            action: FilterAction::NewSession(only.path.clone()),
        });
        if let Some(path) = &only.path {
            items.push(FilterEntry::Item {
                label: tr("Copy folder path", "Copier le chemin du dossier").into(),
                title: Some(path.clone()),
                checked: false,
                folder: true,
                danger: false,
                action: FilterAction::CopyPath(path.clone()),
            });
        }
        // Ses sessions une à une, archivées comprises ; le dossier du projet n'est jamais touché.
        items.push(FilterEntry::Item {
            label: match (&only.path, only.all.len()) {
                (Some(_), _) => tr("Delete project…", "Supprimer le projet…"),
                (None, 1) => tr("Delete this session…", "Supprimer cette session…"),
                (None, _) => tr("Delete these sessions…", "Supprimer ces sessions…"),
            }.into(),
            title: only.path.as_ref().map(|p| match only.all.len() {
                0 => tr_format!(
                    "Remove this project from the list. The folder {p} will be kept.",
                    "Retirer ce projet de la liste. Le dossier {p} sera conservé."
                ),
                1 => tr_format!(
                    "1 session will be permanently deleted. The folder {p} will be kept.",
                    "1 session sera supprimée définitivement. Le dossier {p} sera conservé."
                ),
                n => tr_format!(
                    "{n} sessions will be permanently deleted. The folder {p} will be kept.",
                    "{n} sessions seront supprimées définitivement. Le dossier {p} sera conservé."
                ),
            }),
            checked: false,
            folder: true,
            danger: true,
            action: FilterAction::Delete {
                ids: only.all.clone(),
                project: ProjectTarget { name: only.name.clone(), path: only.path.clone() },
            },
        });
    }
    items
}

/// Les libellés du menu (tests, lecteurs d'écran).
pub fn filter_labels(items: &[FilterEntry]) -> Vec<String> {
    items
        .iter()
        .map(|e| match e {
            FilterEntry::Separator => "—".into(),
            FilterEntry::Item { label, .. } => label.clone(),
        })
        .collect()
}

// ---------- menu d'un projet (template Studio) ----------

/// Ce que fait une entrée du menu d'un projet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectAction {
    NewSession,
    /// Garder en tête de l'arbre, ou non.
    Pin(bool),
    OpenInEditor(String),
    CopyPath(String),
    /// Archiver ces sessions, toutes au repos.
    Archive(Vec<String>),
    /// Retirer de la barre : ces sessions sont archivées, rien n'est effacé.
    Remove { path: String, ids: Vec<String> },
    /// Ouvrir le dialogue [`DeleteSessionsForm`] sur ces sessions et ce projet.
    Delete { ids: Vec<String>, project: ProjectTarget },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectEntry {
    Separator,
    Item { label: String, title: Option<String>, disabled: bool, danger: bool, action: ProjectAction },
}

/// Ce que lit le menu d'un projet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMenuInput {
    pub project: ProjectGroup,
    pub pinned: bool,
    /// Ses sessions au repos ([`crate::session_list::quiet_sessions`]).
    pub quiet: Vec<String>,
    /// Le harness sait supprimer une session.
    pub can_delete: bool,
}

/// Le menu d'un projet, du plus courant au définitif.
pub fn project_menu(input: &ProjectMenuInput) -> Vec<ProjectEntry> {
    let ProjectMenuInput { project, pinned, quiet, can_delete } = input;
    let item = |label: String, title: Option<String>, action| ProjectEntry::Item { label, title, disabled: false, danger: false, action };
    let mut items = vec![item(tr("New session", "Nouvelle session").into(), None, ProjectAction::NewSession)];
    if let Some(path) = &project.path {
        let pin = if *pinned { tr("Unpin project", "Désépingler le projet") } else { tr("Pin project to top", "Épingler le projet en tête") };
        items.extend([
            ProjectEntry::Separator,
            item(pin.into(), None, ProjectAction::Pin(!pinned)),
            item(tr("Open in Editor mode", "Ouvrir en mode Editor").into(), Some(path.clone()), ProjectAction::OpenInEditor(path.clone())),
            item(tr("Copy folder path", "Copier le chemin du dossier").into(), Some(path.clone()), ProjectAction::CopyPath(path.clone())),
        ]);
    }
    items.push(ProjectEntry::Separator);
    items.push(ProjectEntry::Item {
        label: match quiet.len() {
            1 => tr("Archive 1 inactive session", "Archiver 1 session au repos").into(),
            n if n > 1 => tr_format!("Archive {n} inactive sessions", "Archiver {n} sessions au repos"),
            _ => tr("Archive inactive sessions", "Archiver les sessions au repos").into(),
        },
        title: Some(tr("They move to Settings → Archived", "Elles passent dans Réglages → Archivées").into()),
        disabled: quiet.is_empty(),
        danger: false,
        action: ProjectAction::Archive(quiet.clone()),
    });
    if let Some(path) = &project.path {
        let busy = project.listed.len() > quiet.len();
        items.push(ProjectEntry::Item {
            label: tr("Remove from sidebar", "Retirer de la barre latérale").into(),
            title: Some(if busy {
                tr("A session is working or needs you", "Une session travaille ou t'attend").into()
            } else {
                tr("Its sessions are archived. Nothing is deleted.", "Ses sessions sont archivées, rien n'est supprimé.").into()
            }),
            disabled: busy,
            danger: false,
            action: ProjectAction::Remove { path: path.clone(), ids: project.listed.clone() },
        });
    }
    // Sans projet et sans session, il n'y a rien à supprimer.
    if *can_delete && !project.all.is_empty() {
        items.push(ProjectEntry::Separator);
        items.push(ProjectEntry::Item {
            label: if project.path.is_some() { tr("Delete project…", "Supprimer le projet…") } else { tr("Delete these sessions…", "Supprimer ces sessions…") }.into(),
            title: project.path.as_ref().map(|p| tr_format!("Its sessions are deleted. The folder {p} is kept.", "Ses sessions sont supprimées. Le dossier {p} est conservé.")),
            disabled: false,
            danger: true,
            action: ProjectAction::Delete { ids: project.all.clone(), project: ProjectTarget { name: project.name.clone(), path: project.path.clone() } },
        });
    }
    items
}

// ---------- supprimer plusieurs sessions ----------

/// Un projet à supprimer : son nom, son dossier (`None` : les sessions sans projet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectTarget {
    pub name: String,
    pub path: Option<String>,
}

/// Nom retapé : exact, blancs aux bords mis à part.
pub fn name_matches(typed: &str, name: &str) -> bool {
    typed.trim() == name.trim()
}

/// Ce que le dialogue lit à l'ouverture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteContext {
    /// Les titres (`title_of`), lus à l'ouverture.
    pub titles: Vec<(String, String)>,
    /// Celles qui attendent une décision.
    pub asking: Vec<String>,
    /// Celles qui sont archivées.
    pub archived: Vec<String>,
    /// Messages en file, brouillons et chats latéraux qui partent avec elles.
    pub queued: usize,
    pub drafts: usize,
    pub sides: usize,
    /// Le harness a déjà répondu à `harness_usage_summary`.
    pub usage_kept: bool,
    /// Sessions Bash : ni checkpoints ni travailleurs, et leurs chiffres partent avec elles.
    pub bash: bool,
    /// Un worktree qui contient du travail inachevé reste.
    pub keeps_work: bool,
}

/// Ce que le dialogue demande après une confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteStep {
    /// Rien (pas prêt, ou occupé).
    Nothing,
    /// Lancer `delete_sessions(ids)` du store, puis [`DeleteSessionsForm::finished`].
    Delete(Vec<String>),
}

/// La fin du dialogue : ce qu'il faut faire, puis le fermer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteEnd {
    /// `forget_project(path)` du store (une suppression de projet terminée).
    pub forget_project: Option<Option<String>>,
    /// La notification, et son ton (`true` : succès, `false` : avertissement).
    pub toast: Option<(String, bool)>,
    /// Tout est parti (le projet compris).
    pub done: bool,
}

/// Le dialogue « Supprimer … » de plusieurs sessions : un projet avec un dossier exige de retaper
/// son nom ; les sessions partent une à une ; le premier refus arrête la suite et s'affiche tel
/// quel, « Réessayer » relance le reste. Le dossier du projet n'est jamais touché.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteSessionsForm {
    /// Les sessions, dans l'ordre où elles partent (figées à l'ouverture).
    pub all: Vec<String>,
    pub project: Option<ProjectTarget>,
    pub context: DeleteContext,
    pub deleted: Vec<String>,
    pub error: Option<String>,
    pub busy: bool,
    pub typed: String,
    pub started: bool,
}

impl DeleteSessionsForm {
    pub fn new(ids: Vec<String>, project: Option<ProjectTarget>, context: DeleteContext) -> Self {
        Self { all: ids, project, context, deleted: vec![], error: None, busy: false, typed: String::new(), started: false }
    }

    fn n(&self) -> usize {
        self.all.len()
    }

    /// Le titre d'une session (lu à l'ouverture), son id sinon.
    pub fn title(&self, id: &str) -> String {
        self.context.titles.iter().find(|(i, _)| i == id).map_or(id.to_string(), |(_, t)| t.clone())
    }

    /// Le nom à retaper (projet avec un dossier), sinon `None`.
    pub fn word(&self) -> Option<&str> {
        self.project.as_ref().filter(|p| p.path.is_some()).map(|p| p.name.as_str())
    }

    /// Le bouton de confirmation est actif.
    pub fn ready(&self) -> bool {
        !self.busy && self.word().is_none_or(|w| name_matches(&self.typed, w))
    }

    pub fn heading(&self) -> String {
        match &self.project {
            Some(p) if p.path.is_some() => tr_format!("Delete project “{}”?", "Supprimer le projet « {} » ?", p.name),
            Some(_) if self.n() == 1 => tr("Delete this session without a project?", "Supprimer cette session sans projet ?").into(),
            Some(_) => tr("Delete sessions without a project?", "Supprimer les sessions sans projet ?").into(),
            None if self.n() == 1 => tr("Delete this session?", "Supprimer cette session ?").into(),
            None => tr_format!("Delete {} sessions?", "Supprimer {} sessions ?", self.n()),
        }
    }

    /// La phrase sous le titre (rien à effacer : « Il disparaît de la liste… »).
    pub fn intro(&self) -> String {
        let n = self.n();
        if n == 0 {
            return tr("This project will leave the list. There are no sessions to delete.", "Il disparaît de la liste, sans session à effacer.").into();
        }
        if n == 1 {
            return tr_format!(
                "Inser will stop this {}session if needed and permanently delete the following:",
                "Inser arrête cette session{} si besoin et supprime définitivement les éléments suivants :",
                if self.context.archived.is_empty() { "" } else { tr("archived ", " archivée") }
            );
        }
        tr_format!(
            "Inser will stop these {n} sessions if needed{} and permanently delete the following for each one:",
            "Inser arrête ces {n} sessions si besoin{} puis les efface définitivement, une à une :",
            if self.context.archived.is_empty() { "" } else { tr(", including archived sessions,", ", archivées comprises,") }
        )
    }

    /// Ce qui part en plus des sessions.
    pub fn goes(&self) -> Vec<String> {
        if self.n() == 0 {
            return vec![];
        }
        let c = &self.context;
        let mut out = vec![
            if c.bash {
                tr("conversations, logs, and their totals in Usage", "leur conversation, leur journal et leurs chiffres dans Usage").to_string()
            } else {
                tr("conversations, logs, and checkpoints", "leur conversation, leur journal et leurs checkpoints").to_string()
            },
            if c.keeps_work {
                tr(
                    "session folders, and worktrees whose work is all on a branch; /wt lists the others",
                    "leurs dossiers de session, et leurs worktrees dont tout le travail est dans une branche ; /wt retrouve les autres",
                )
            } else {
                tr(
                    "worktrees and session folders, including changes you haven’t applied to the project",
                    "leurs worktrees et dossiers de session, avec les changements qui n'ont pas été appliqués au projet",
                )
            }
            .into(),
            tr(
                "session details saved by Inser (custom titles, pins, and archive status)",
                "ce qu'Inser en retient (titres choisis, épingles, archives)",
            )
            .into(),
        ];
        if c.queued > 0 {
            out.push(if c.queued > 1 {
                tr_format!("{} queued messages", "{} messages pas encore envoyés (files d'attente)", c.queued)
            } else {
                tr("1 queued message", "1 message pas encore envoyé (file d'attente)").into()
            });
        }
        if c.drafts > 0 {
            out.push(if c.drafts > 1 { tr_format!("{} drafts", "{} brouillons", c.drafts) } else { tr("1 draft", "1 brouillon").into() });
        }
        if c.sides > 0 {
            out.push(if c.sides > 1 { tr_format!("{} side chats", "{} chats latéraux", c.sides) } else { tr("1 side chat", "1 chat latéral").into() });
        }
        out
    }

    /// Ce qui reste.
    pub fn stays(&self) -> Vec<String> {
        let mut out = vec![
            match self.project.as_ref().and_then(|p| p.path.as_ref()) {
                Some(path) => tr_format!(
                    "the folder {path}, its contents, branches, and changes already applied",
                    "le dossier {path}, jamais touché : son contenu, ses branches et les changements déjà appliqués"
                ),
                None => tr(
                    "the projects, their branches, and changes already applied",
                    "les projets, leurs branches et les changements déjà appliqués",
                )
                .into(),
            },
        ];
        if self.context.bash {
            return out;
        }
        out.push(tr("worker sessions they started. They will stop and remain available", "les sessions de travail qu'elles ont lancées : arrêtées, pas supprimées").into());
        if self.context.usage_kept {
            out.push(
                tr(
                    "token and cost totals in Usage, without session content",
                    "les tokens et le coût consommés, toujours comptés dans Usage (des chiffres seuls, sans contenu)",
                )
                .into(),
            );
        }
        out
    }

    /// La ligne d'une session qui attend une décision.
    pub fn asking_text(&self) -> Option<String> {
        match self.context.asking.len() {
            0 => None,
            1 => Some(
                tr(
                    "One session needs a decision. Deleting it will deny the pending request.",
                    "Une session attend une décision : la supprimer refuse sa demande.",
                )
                .into(),
            ),
            n => Some(tr_format!(
                "{n} sessions need a decision. Deleting them will deny the pending requests.",
                "{n} attendent une décision : les supprimer refuse leurs demandes."
            )),
        }
    }

    /// « 1 sur 2 supprimée. », une fois la suppression commencée.
    pub fn progress(&self) -> Option<String> {
        let n = self.n();
        (self.started && n > 0).then(|| {
            let d = self.deleted.len();
            if is_fr() {
                format!("{d} sur {n} supprimée{}.", if d > 1 { "s" } else { "" })
            } else {
                format!("Deleted {d} of {n}.")
            }
        })
    }

    /// Le refus affiché : « Suppression impossible : … ».
    pub fn error_text(&self) -> Option<String> {
        self.error.as_ref().map(|e| tr_format!("Could not delete: {e}", "Suppression impossible : {e}"))
    }

    /// Le libellé du bouton de confirmation.
    pub fn confirm_label(&self) -> &'static str {
        if self.busy {
            tr("Deleting…", "Suppression…")
        } else if self.error.is_some() {
            tr("Retry", "Réessayer")
        } else if self.n() > 0 {
            tr("Delete permanently", "Supprimer définitivement")
        } else {
            tr("Remove project", "Retirer le projet")
        }
    }

    /// Confirmer : les sessions qui restent à supprimer.
    pub fn confirm(&mut self) -> DeleteStep {
        if !self.ready() {
            return DeleteStep::Nothing;
        }
        self.started = true;
        self.busy = true;
        self.error = None;
        DeleteStep::Delete(self.all.iter().filter(|id| !self.deleted.contains(id)).cloned().collect())
    }

    /// La réponse de `delete_sessions` : celles parties, et le premier refus.
    pub fn finished(&mut self, deleted: Vec<String>, failed: Option<(String, String)>) -> Option<DeleteEnd> {
        self.deleted.extend(deleted);
        self.busy = false;
        if let Some((id, error)) = failed {
            self.error = Some(tr_format!("“{}”: {error}", "« {} » : {error}", self.title(&id)));
            return None;
        }
        let toast = match &self.project {
            Some(p) if p.path.is_some() => tr_format!("Deleted project {}", "Projet {} supprimé", p.name),
            _ if self.n() == 1 => tr("1 session deleted", "1 session supprimée").into(),
            Some(_) => tr("Sessions deleted", "Sessions supprimées").into(),
            None => tr_format!("{} sessions deleted", "{} sessions supprimées", self.n()),
        };
        Some(DeleteEnd {
            forget_project: self.project.as_ref().map(|p| p.path.clone()),
            toast: Some((toast, true)),
            done: true,
        })
    }

    /// Annuler (ou Échap) ; rien pendant une suppression. Une partie déjà partie est dite.
    pub fn cancel(&self) -> Option<DeleteEnd> {
        if self.busy {
            return None;
        }
        let d = self.deleted.len();
        let toast = (d > 0).then(|| {
            let text = if is_fr() {
                format!("{d} sur {} supprimée{} ; la suite n'a pas été supprimée.", self.n(), if d > 1 { "s" } else { "" })
            } else {
                format!("Deleted {d} of {}. Remaining sessions were kept.", self.n())
            };
            (text, false)
        });
        Some(DeleteEnd { forget_project: None, toast, done: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Le menu d'un projet : archiver et retirer ne touchent que du repos, supprimer vient en dernier.
    #[test]
    fn menu_d_un_projet() {
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let input = |path: Option<&str>, listed: &[&str], quiet: &[&str]| ProjectMenuInput {
            project: ProjectGroup { key: "k".into(), name: "naru".into(), path: path.map(Into::into), listed: ids(listed), all: ids(&[listed, &["vieille"]].concat()) },
            pinned: false,
            quiet: ids(quiet),
            can_delete: true,
        };
        let labels = |input: &ProjectMenuInput| {
            project_menu(input)
                .into_iter()
                .map(|e| match e {
                    ProjectEntry::Separator => "—".into(),
                    ProjectEntry::Item { label, disabled, .. } => if disabled { format!("({label})") } else { label },
                })
                .collect::<Vec<String>>()
        };
        assert_eq!(
            labels(&input(Some("/naru"), &["a", "b"], &["a", "b"])),
            [
                "New session", "—", "Pin project to top", "Open in Editor mode", "Copy folder path", "—", "Archive 2 inactive sessions",
                "Remove from sidebar", "—", "Delete project…"
            ]
        );
        // Une session travaille : le projet ne peut pas disparaître sous elle.
        let busy = labels(&input(Some("/naru"), &["a", "b"], &["a"]));
        assert!(busy.contains(&"Archive 1 inactive session".into()) && busy.contains(&"(Remove from sidebar)".into()));
        // Sans projet : ni épingle, ni dossier, ni retrait.
        assert_eq!(labels(&input(None, &["a"], &["a"])), ["New session", "—", "Archive 1 inactive session", "—", "Delete these sessions…"]);
        // Projet vide, harness sans suppression.
        let mut empty = input(Some("/naru"), &[], &[]);
        empty.pinned = true;
        empty.can_delete = false;
        assert_eq!(
            labels(&empty),
            ["New session", "—", "Unpin project", "Open in Editor mode", "Copy folder path", "—", "(Archive inactive sessions)", "Remove from sidebar"]
        );
    }
    use crate::catalog::{Catalog, CatalogEntry};
    use crate::harness::{TaskState, TaskView};
    use crate::search::project_groups;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const C: &str = "desk-1795942000000-cccccc";
    const PROJECT: &str = "C:/Projets/inser";

    fn view(id: &str, repo: &str) -> TaskView {
        TaskView {
            task_id: id.into(),
            repo: repo.into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    /// Comme dans l'original : A et B (archivée « Rangée ») dans inser, C sans projet, « D:/Neuf » ajouté.
    fn groups() -> Vec<ProjectGroup> {
        let tasks = [view(C, &format!("C:/data/sessions/{C}")), view(B, PROJECT), view(A, PROJECT)];
        let mut catalog = Catalog::new();
        catalog.insert(B.into(), CatalogEntry { title: Some("Rangée".into()), archived: Some(5), ..Default::default() });
        project_groups(&tasks, &catalog, &["D:/Neuf".into()])
    }

    // « AC-2.1 : le filtre propose les projets des sessions et ceux ajoutés ; plusieurs se cochent »
    #[test]
    fn filter_offers_projects() {
        let g = groups();
        assert_eq!(filter_labels(&filter_menu(&g, &[])), ["All projects", "No project", "inser", "Neuf"]);
        let one = vec!["c:/projets/inser".to_string()];
        assert_eq!(filter_label(&g, &one), "Filter by project: inser");
        assert_eq!(filter_label(&g, &[]), "Filter by project");
        let menu = filter_menu(&g, &one);
        assert_eq!(
            filter_labels(&menu)[4..],
            ["—", "New session", "Copy folder path", "Delete project…"]
        );
    }

    #[test]
    fn suppression_du_projet_selon_le_nombre_de_sessions() {
        let title = |count: usize| {
            let mut g = groups();
            g.iter_mut().find(|p| p.path.as_deref() == Some(PROJECT)).unwrap().all.truncate(count);
            let mut items = filter_menu(&g, &["c:/projets/inser".to_owned()]);
            let Some(FilterEntry::Item { action: FilterAction::Delete { ids, .. }, danger, title, .. }) = items.pop() else { panic!() };
            assert!(danger);
            assert_eq!(ids.len(), count);
            title.unwrap()
        };
        assert_eq!(title(0), format!("Remove this project from the list. The folder {PROJECT} will be kept."));
        assert_eq!(title(1), format!("1 session will be permanently deleted. The folder {PROJECT} will be kept."));
        assert_eq!(title(2), format!("2 sessions will be permanently deleted. The folder {PROJECT} will be kept."));
        let form = DeleteSessionsForm::new(vec![A.to_owned()], None, DeleteContext::default());
        assert_eq!(form.heading(), "Delete this session?");
        assert!(form.intro().contains("permanently delete"));
        assert_eq!(form.confirm_label(), "Delete permanently");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(title(0), format!("Retirer ce projet de la liste. Le dossier {PROJECT} sera conservé."));
            assert_eq!(title(1), format!("1 session sera supprimée définitivement. Le dossier {PROJECT} sera conservé."));
            assert_eq!(title(2), format!("2 sessions seront supprimées définitivement. Le dossier {PROJECT} sera conservé."));
            assert_eq!(form.heading(), "Supprimer cette session ?");
            assert!(form.intro().contains("supprime définitivement"));
            assert_eq!(form.confirm_label(), "Supprimer définitivement");
        });
    }

    // « AC-2.4 : supprimer un projet depuis le filtre : nom à retaper, une session à la fois, arrêt
    //   au premier refus, « Réessayer » finit ; le dossier reste »
    #[test]
    fn delete_project_flow() {
        let g = groups();
        let menu = filter_menu(&g, &["c:/projets/inser".to_string()]);
        let Some(FilterEntry::Item { action: FilterAction::Delete { ids, project }, .. }) = menu.last() else { panic!() };
        // Archivée comprise, la plus récemment active d'abord.
        assert_eq!(ids, &vec![B.to_string(), A.to_string()]);
        let mut form = DeleteSessionsForm::new(
            ids.clone(),
            Some(project.clone()),
            DeleteContext { titles: vec![(B.into(), "Rangée".into())], archived: vec![B.into()], ..Default::default() },
        );
        assert_eq!(form.heading(), "Delete project “inser”?");
        assert!(form.stays()[0].contains(&format!("the folder {PROJECT}, its contents")));
        assert!(!form.ready());
        form.typed = "inse".into();
        assert!(!form.ready());
        form.typed = " inser ".into();
        assert!(form.ready());
        assert_eq!(form.confirm(), DeleteStep::Delete(vec![B.into(), A.into()]));
        assert_eq!(form.finished(vec![B.into()], Some((A.into(), "tâche tenue par une autre opération".into()))), None);
        assert_eq!(form.error_text(), Some(format!("Could not delete: “{A}”: tâche tenue par une autre opération")));
        assert_eq!(form.progress().as_deref(), Some("Deleted 1 of 2."));
        assert_eq!(form.confirm_label(), "Retry");
        // Seul le reste est relancé.
        assert_eq!(form.confirm(), DeleteStep::Delete(vec![A.into()]));
        let end = form.finished(vec![A.into()], None).unwrap();
        assert_eq!(end.forget_project, Some(Some(PROJECT.into())));
        assert_eq!(end.toast, Some(("Deleted project inser".into(), true)));
    }

    // « AC-2.4 : un projet ajouté sans session se retire, sans session à effacer »
    #[test]
    fn added_project_removed() {
        let g = groups();
        let menu = filter_menu(&g, &["d:/neuf".to_string()]);
        let Some(FilterEntry::Item { action: FilterAction::Delete { ids, project }, .. }) = menu.last() else { panic!() };
        let mut form = DeleteSessionsForm::new(ids.clone(), Some(project.clone()), DeleteContext::default());
        assert_eq!(form.intro(), "This project will leave the list. There are no sessions to delete.");
        form.typed = "Neuf".into();
        assert_eq!(form.confirm_label(), "Remove project");
        assert_eq!(form.confirm(), DeleteStep::Delete(vec![]));
        let end = form.finished(vec![], None).unwrap();
        assert_eq!(end.forget_project, Some(Some("D:/Neuf".into())));
    }

    // « AC-2.2 / AC-2.4 : supprimer une sélection liste les sessions, dit celle qui attend ;
    //   arrêt au premier refus, « Réessayer » relance le reste »
    #[test]
    fn delete_selection_flow() {
        let mut form = DeleteSessionsForm::new(
            vec![C.into(), B.into(), A.into()],
            None,
            DeleteContext { asking: vec![A.into()], ..Default::default() },
        );
        assert_eq!(form.heading(), "Delete 3 sessions?");
        assert_eq!(form.asking_text().as_deref(), Some("One session needs a decision. Deleting it will deny the pending request."));
        assert!(form.ready());
        form.confirm();
        form.finished(vec![C.into()], Some((B.into(), "la session finit son tour".into())));
        assert_eq!(form.error_text(), Some(format!("Could not delete: “{B}”: la session finit son tour")));
        assert_eq!(form.progress().as_deref(), Some("Deleted 1 of 3."));
        assert_eq!(form.confirm(), DeleteStep::Delete(vec![B.into(), A.into()]));
        let end = form.finished(vec![B.into(), A.into()], None).unwrap();
        assert_eq!(end.toast, Some(("3 sessions deleted".into(), true)));
        assert_eq!(end.forget_project, None);
    }

    #[test]
    fn cancel_after_partial() {
        let mut form = DeleteSessionsForm::new(vec![A.into(), B.into()], None, DeleteContext::default());
        assert_eq!(form.cancel().unwrap().toast, None);
        form.confirm();
        assert_eq!(form.cancel(), None);
        form.finished(vec![A.into()], Some((B.into(), "non".into())));
        assert_eq!(form.cancel().unwrap().toast, Some(("Deleted 1 of 2. Remaining sessions were kept.".into(), false)));
    }
}
