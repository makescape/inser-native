//! « Ajouter un projet » (logique de `AddProjectDialog.tsx`, lot 2, AC-2.5) : parcourir un
//! dossier, cloner une URL Git (ou `proprietaire/depot` de GitHub), créer un nouveau projet
//! (dossier puis `git init`). Ici le modèle du dialogue, sans vue : noms, chemins, étapes,
//! validation de l'envoi et touche Échap ; les opérations passent par `inser_core::projects`
//! ([`clone_project`], [`cancel_clone`], [`create_project`]). Le sélecteur de dossiers est celui de
//! GPUI (`cx.prompt_for_paths`), côté vue.
//!
//! Une fois le projet là (`AddProjectForm::submit` → [`Submit::Done`], ou un dossier choisi), la
//! vue appelle le store : `add_project(path)`, ferme le dialogue (`set_adding_project(false)`),
//! `new_session(Some(path))`, puis `toast("Projet ajouté : <nom>", Success)`.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::App;

use crate::derive::{by_activity, is_loose, repo_name};
use crate::harness::{Entry, TaskView};

/// Le nom de dossier qu'un clone prend par défaut, comme git : la dernière partie, sans `.git`.
pub fn repo_folder_name(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches(['\\', '/']);
    let last = trimmed.rsplit(['/', ':', '\\']).next().unwrap_or("");
    let name = if last.len() >= 4 && last[last.len() - 4..].eq_ignore_ascii_case(".git") { &last[..last.len() - 4] } else { last };
    if name.is_empty() || name == "." || name == ".." { "depot".into() } else { name.to_string() }
}

/// Pourquoi un nom ne peut pas être celui d'un nouveau dossier ; `None` s'il convient.
pub fn folder_name_error(input: &str) -> Option<String> {
    let name = input.trim();
    if name.is_empty() {
        return Some(tr("Enter a project name.", "donne un nom au projet.").into());
    }
    if name == "."
        || name == ".."
        || name.contains(['\\', '/', '<', '>', ':', '"', '|', '?', '*'])
        || name.starts_with('-')
        || name.ends_with(['.', ' '])
    {
        return Some(tr_format!("“{name}” is not a valid folder name.", "« {name} » ne peut pas être un nom de dossier."));
    }
    None
}

/// Séparateur d'un chemin, déduit de lui (Windows local : `\`).
pub fn separator_of(root: &str) -> char {
    if root.contains('\\') { '\\' } else { '/' }
}

/// Chemin absolu d'un chemin relatif `a/b`, écrit comme le backend l'écrirait.
pub fn join_path(root: &str, relative: &str) -> String {
    let sep = separator_of(root);
    let base = root.strip_suffix(sep).unwrap_or(root);
    format!("{base}{sep}{}", relative.split('/').collect::<Vec<_>>().join(&sep.to_string()))
}

/// Dossier parent ; la racine POSIX `/` est son propre parent.
pub fn parent_path(path: &str) -> String {
    match path.rfind(['\\', '/']) {
        None => path.to_string(),
        Some(0) => path[..1].to_string(),
        Some(cut) => path[..cut].to_string(),
    }
}

/// Le dossier parent proposé : à côté du projet le plus récent, sinon du premier projet ajouté.
pub fn default_parent<'a>(tasks: &[TaskView], entries_of: impl Fn(&str) -> Option<&'a [Entry]>, projects: &[String]) -> String {
    let recent = by_activity(tasks, entries_of).into_iter().find(|t| !is_loose(&t.task_id, &t.repo));
    match recent {
        Some(t) => parent_path(&t.repo),
        None => projects.first().map(|p| parent_path(p)).unwrap_or_default(),
    }
}

/// L'étape du dialogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    Start,
    Clone,
    Create,
}

/// Les trois choix du début, dans l'ordre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Choice {
    Browse,
    Clone,
    Create,
}

/// Un choix : son libellé, son explication (icônes Lucide : `FolderOpen`, `GitBranch`, `FolderPlus`).
pub fn choices() -> [(Choice, &'static str, &'static str); 3] {
    [
        (
            Choice::Browse,
            tr("Browse for a folder", "Parcourir un dossier"),
            tr("A local project or Git repository on this computer", "Projet local ou dépôt Git déjà sur cette machine"),
        ),
        (
            Choice::Clone,
            tr("Clone from URL", "Cloner depuis une URL"),
            tr("A remote Git repository (URL or GitHub owner/repo)", "Un dépôt Git distant (URL ou proprietaire/depot de GitHub)"),
        ),
        (
            Choice::Create,
            tr("Create a project", "Créer un nouveau projet"),
            tr("A new folder with an empty Git repository", "Un dossier neuf avec un dépôt Git vide"),
        ),
    ]
}

/// L'opération en cours : son texte, et l'id du clone (annulable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    pub what: String,
    pub clone: Option<u32>,
}

/// Ce que l'envoi du formulaire demande.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submit {
    /// Rien (déjà occupé).
    Nothing,
    /// Refusé : le message est déjà dans `error`.
    Refused,
    /// Lancer `clone_project(id, url, dest)` ; `busy` est posé.
    Clone { id: u32, url: String, dest: String },
    /// Lancer `create_project(path)` ; `busy` est posé.
    Create { path: String },
    /// Le projet est là (chemin tapé au début).
    Done { path: String },
}

/// Ce que fait Échap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Escape {
    /// Un clone en cours s'arrête : appeler `cancel_clone(id)`.
    CancelClone(u32),
    /// Une opération non annulable : rien.
    Ignore,
    /// Une étape revient au début.
    Back,
    /// Le début ferme le dialogue.
    Close,
}

static NEXT_CLONE: AtomicU32 = AtomicU32::new(1);

/// L'état du dialogue « Ajouter un projet ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddProjectForm {
    pub step: Step,
    /// Le choix en surbrillance au début (flèches haut et bas).
    pub selected: usize,
    pub parent: String,
    pub url: String,
    pub name: String,
    /// Le chemin tapé au début (sans sélecteur de dossiers).
    pub typed: String,
    pub busy: Option<Busy>,
    pub error: Option<String>,
}

impl AddProjectForm {
    pub fn new(parent: String) -> Self {
        Self { step: Step::Start, selected: 0, parent, url: String::new(), name: String::new(), typed: String::new(), busy: None, error: None }
    }

    /// Le titre de l'en-tête.
    pub fn title(&self) -> &'static str {
        match self.step {
            Step::Clone => tr("Clone from URL", "Cloner depuis une URL"),
            Step::Create => tr("Create a project", "Créer un nouveau projet"),
            Step::Start => tr("Add project", "Ajouter un projet"),
        }
    }

    pub fn go(&mut self, to: Step) {
        self.error = None;
        self.step = to;
    }

    /// Flèches du début : le choix suivant ou précédent, en boucle.
    pub fn move_selection(&mut self, down: bool) {
        let n = choices().len();
        self.selected = (self.selected + if down { 1 } else { n - 1 }) % n;
    }

    /// Le dossier que l'opération créera (« → … ») ; vide sans parent.
    pub fn target(&self) -> String {
        let parent = self.parent.trim();
        match self.step {
            Step::Clone if !parent.is_empty() => {
                let folder = if !self.name.trim().is_empty() {
                    self.name.trim().to_string()
                } else if !self.url.trim().is_empty() {
                    repo_folder_name(&self.url)
                } else {
                    "…".into()
                };
                join_path(parent, &folder)
            }
            Step::Create if !parent.is_empty() && !self.name.trim().is_empty() => join_path(parent, self.name.trim()),
            _ => String::new(),
        }
    }

    /// L'envoi du formulaire : vérifie, pose `busy` et dit quoi lancer.
    pub fn submit(&mut self) -> Submit {
        if self.busy.is_some() {
            return Submit::Nothing;
        }
        self.error = None;
        let refuse = |this: &mut Self, e: String| {
            this.error = Some(e);
            Submit::Refused
        };
        if self.parent.trim().is_empty() {
            return refuse(self, tr("Choose a parent folder.", "choisis le dossier parent.").into());
        }
        match self.step {
            Step::Clone => {
                if self.url.trim().is_empty() {
                    return refuse(
                        self,
                        tr(
                            "Paste the repository URL, such as https://github.com/owner/repo.git.",
                            "colle l'adresse du dépôt, par exemple https://github.com/proprietaire/depot.git.",
                        )
                        .into(),
                    );
                }
                let folder = if self.name.trim().is_empty() { repo_folder_name(&self.url) } else { self.name.trim().to_string() };
                if let Some(e) = folder_name_error(&folder) {
                    return refuse(self, e);
                }
                let dest = join_path(self.parent.trim(), &folder);
                let id = NEXT_CLONE.fetch_add(1, Ordering::SeqCst);
                self.busy = Some(Busy { what: tr_format!("Cloning into {dest}…", "Clonage dans {dest}…"), clone: Some(id) });
                Submit::Clone { id, url: self.url.trim().to_string(), dest }
            }
            Step::Create => {
                if let Some(e) = folder_name_error(&self.name) {
                    return refuse(self, e);
                }
                let path = join_path(self.parent.trim(), self.name.trim());
                self.busy = Some(Busy { what: tr_format!("Creating {path}…", "Création de {path}…"), clone: None });
                Submit::Create { path }
            }
            Step::Start if !self.typed.trim().is_empty() => Submit::Done { path: self.typed.trim().to_string() },
            Step::Start => Submit::Nothing,
        }
    }

    /// La réponse d'une opération lancée par [`Self::submit`] ; rend le chemin du projet s'il est
    /// là. Une réponse d'un clone annulé entre-temps est ignorée.
    pub fn finished(&mut self, clone: Option<u32>, result: Result<String, String>) -> Option<String> {
        if self.busy.as_ref().map(|b| b.clone) != Some(clone) {
            return None;
        }
        self.busy = None;
        match result {
            Ok(path) => Some(path),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    /// « Annuler » un clone : rend son id, à passer à [`cancel_clone`].
    pub fn cancel_clone(&mut self) -> Option<u32> {
        let id = self.busy.as_ref()?.clone?;
        self.busy = None;
        self.error = Some(tr("Clone canceled.", "clonage annulé.").into());
        Some(id)
    }

    /// Échap : un clone en cours s'arrête d'abord ; une étape revient au début ; le début ferme.
    pub fn escape(&mut self) -> Escape {
        if let Some(id) = self.busy.as_ref().and_then(|b| b.clone) {
            self.cancel_clone();
            return Escape::CancelClone(id);
        }
        if self.busy.is_some() {
            return Escape::Ignore;
        }
        if self.step != Step::Start {
            self.go(Step::Start);
            return Escape::Back;
        }
        Escape::Close
    }

    /// Le libellé du choix « sélecteur indisponible ».
    pub fn picker_error(&mut self, e: &str) {
        self.error = Some(tr_format!("Folder picker unavailable: {e}", "sélecteur de dossiers indisponible : {e}"));
    }
}

/// Le texte de la notification une fois le projet ajouté.
pub fn added_toast(path: &str) -> String {
    tr_format!("Project added: {}", "Projet ajouté : {}", repo_name(path))
}

/// `git clone -- url dest` (URL ou `proprietaire/depot`), destination absente ou vide ; `id` sert à l'annuler.
pub fn clone_project(cx: &App, id: u32, url: String, dest: String) -> impl Future<Output = Result<(), String>> + 'static {
    inser_ui::core::run(cx, move |_| async move {
        inser_core::projects::project_clone(id, url, dest.into()).await.map_err(|e| e.to_string())
    })
}

/// Arrête le clone `id` ; ce qu'il avait créé est retiré.
pub fn cancel_clone(id: u32) {
    inser_core::projects::project_clone_cancel(id);
}

/// Nouveau dossier `path` (son parent doit exister), puis `git init`.
pub fn create_project(cx: &App, path: String) -> impl Future<Output = Result<(), String>> + 'static {
    inser_ui::core::run(cx, move |_| async move {
        inser_core::projects::project_create(path.into()).await.map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::TaskState;

    // « noms : celui d'un clone comme git, un nom de dossier refusé s'il n'en est pas un »
    #[test]
    fn names() {
        assert_eq!(repo_folder_name("https://github.com/a/mon-app.git"), "mon-app");
        assert_eq!(repo_folder_name("git@hote:equipe/outil"), "outil");
        assert_eq!(repo_folder_name("proprietaire/depot/"), "depot");
        assert_eq!(repo_folder_name("https://hote/.git"), "depot");
        assert_eq!(folder_name_error("app"), None);
        for bad in ["", " ", ".", "..", "a/b", "a\\b", "-x", "con:", "fin."] {
            assert!(folder_name_error(bad).is_some(), "{bad}");
        }
    }

    fn form() -> AddProjectForm {
        let task = TaskView {
            task_id: "desk-1795940000000-aaaaaa".into(),
            repo: "C:\\Projets\\inser".into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        };
        AddProjectForm::new(default_parent(&[task], |_| None, &[]))
    }

    // « cloner : URL après le parent proposé ; l'erreur de git s'affiche telle quelle ; puis réussi »
    #[test]
    fn clone_flow() {
        let mut f = form();
        assert_eq!(f.parent, "C:\\Projets");
        f.go(Step::Clone);
        f.url = "a/b".into();
        assert_eq!(f.target(), "C:\\Projets\\b");
        let Submit::Clone { id, url, dest } = f.submit() else { panic!("clone attendu") };
        assert_eq!((url.as_str(), dest.as_str()), ("a/b", "C:\\Projets\\b"));
        let error = "fatal: repository 'https://github.com/a/b.git/' not found";
        assert_eq!(f.finished(Some(id), Err(error.into())), None);
        assert_eq!(f.error.as_deref(), Some(error));
        f.name = "autre".into();
        let Submit::Clone { id, dest, .. } = f.submit() else { panic!("clone attendu") };
        assert_eq!(dest, "C:\\Projets\\autre");
        assert_eq!(f.finished(Some(id), Ok(dest)), Some("C:\\Projets\\autre".into()));
    }

    // « cloner : Annuler arrête le clone (sa commande d'annulation) et rien n'est ajouté ; Échap revient au début »
    #[test]
    fn clone_cancel_and_escape() {
        let mut f = form();
        f.go(Step::Clone);
        f.url = "https://hote/x.git".into();
        let Submit::Clone { id, .. } = f.submit() else { panic!("clone attendu") };
        assert_eq!(f.busy.as_ref().map(|b| b.what.as_str()), Some("Cloning into C:\\Projets\\x…"));
        assert_eq!(f.cancel_clone(), Some(id));
        assert_eq!(f.error.as_deref(), Some("Clone canceled."));
        // La réponse du clone annulé n'ajoute rien.
        assert_eq!(f.finished(Some(id), Ok("C:\\Projets\\x".into())), None);
        assert_eq!(f.escape(), Escape::Back);
        assert_eq!(f.step, Step::Start);
        assert_eq!(f.escape(), Escape::Close);
        // Échap pendant un clone l'arrête d'abord.
        f.go(Step::Clone);
        f.url = "u/v".into();
        let Submit::Clone { id, .. } = f.submit() else { panic!("clone attendu") };
        assert_eq!(f.escape(), Escape::CancelClone(id));
    }

    // « créer : nom vérifié avant l'appel, puis dossier et git init par la commande »
    #[test]
    fn create_flow() {
        let mut f = form();
        f.go(Step::Create);
        assert_eq!(f.submit(), Submit::Refused);
        assert_eq!(f.error.as_deref(), Some("Enter a project name."));
        f.name = "neuf".into();
        assert_eq!(f.submit(), Submit::Create { path: "C:\\Projets\\neuf".into() });
        assert_eq!(f.finished(None, Ok("C:\\Projets\\neuf".into())), Some("C:\\Projets\\neuf".into()));
        assert_eq!(added_toast("C:\\Projets\\neuf"), "Project added: neuf");
    }

    #[test]
    fn paths() {
        assert_eq!(join_path("C:\\Projets\\", "a/b"), "C:\\Projets\\a\\b");
        assert_eq!(join_path("/home/me", "x"), "/home/me/x");
        assert_eq!(parent_path("/x"), "/");
        assert_eq!(parent_path("x"), "x");
        let mut f = AddProjectForm::new(String::new());
        f.go(Step::Clone);
        f.url = "a/b".into();
        assert_eq!(f.submit(), Submit::Refused);
        assert_eq!(f.error.as_deref(), Some("Choose a parent folder."));
        f.move_selection(false);
        assert_eq!(f.selected, 2);
    }
}
