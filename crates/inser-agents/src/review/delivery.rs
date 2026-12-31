//! DEV-INS-92 · Commit, push et PR d'une session, faits par l'app avec `git` et `gh`, dans le
//! dossier de la session. Le même parcours sert sous Kernel et sous Bash : le harness n'est
//! interrogé que pour connaître ce dossier.
//!
//! Une fenêtre ouvre une publication ([`AgentsStore::open_delivery`]) : le dossier est lu, puis
//! GitHub. L'utilisateur choisit les fichiers, relit la branche, la cible, le titre et la
//! description ([`Deliveries::plan`] dit ce que fera le clic). [`Deliveries::confirm`] lance le
//! commit, le push et la PR. Le travail continue si la fenêtre se ferme ; son issue est alors
//! annoncée. Après chaque issue le dossier est relu : un réessai ne reprend que ce qui manque.
//!
//! Un dossier supplémentaire d'une session a sa propre publication ([`Source`]) : même fenêtre, même
//! accord. Seuls les fichiers que l'agent y a écrits, d'après l'hôte, sont cochés d'avance. Sa PR ne
//! rejoint pas la fiche, qui suit celle du projet : elle reste à la ligne du dossier, même après une
//! relance ([`Deliveries::folder_pr`]).
//!
//! [`Deliveries::push`] envoie sans autre question les commits d'une branche déjà publiée.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt as _;
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use inser_core::backend::Backend;
use inser_core::backend::local::LocalBackend;
use inser_core::git::deliver::{self, Change, Delivered, Glance, Order, Outline, Step, Stopped, valid_branch_name};
use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_link::{ForgeRunner, ForgeTools, LinkOrigin, LocalForge, PrRef, PrSnapshot};
use inser_core::session_panel::publication::app::{Forge, Repository, Wanted, clean_message, open_pull, read_forge};
use inser_core::session_panel::publication::draft::{BODY_MAX, DraftOutcome, TITLE_MAX};
use inser_core::session_panel::publication::ready::{self, ReadyOutcome};
use inser_core::forge_format as tr_format;

use super::actions::correction::{PrCorrections, Stage};
use super::copy::short;
use super::publication::draft::draft_outcome;
use super::publication::journal::ProfileJournal;
use super::terminals::folder_of;
use crate::compose::drafts::correction::QuoteKind;
use crate::compose::excerpts::mask;
use crate::derive::shown_title;
use crate::harness::{TaskState, current_harness_client};
use crate::persist::{Storage, storage};
use crate::store::AgentsStore;
use crate::toasts::{ToastAction, ToastOptions, Tone, toast};

/// Le dossier de travail des branches proposées (`inser/repare-la-ci`).
const BRANCH_PREFIX: &str = "inser/";
/// Mots du titre repris dans le nom de la branche.
const BRANCH_WORDS: usize = 6;

/// Les programmes d'une publication ; les tests y mettent un faux `gh`.
#[derive(Clone)]
pub struct Tools {
    pub backend: Arc<dyn Backend>,
    pub runner: Arc<dyn ForgeRunner>,
    pub forge: ForgeTools,
}

/// Tests : remplace les programmes de la machine.
pub struct ToolsOverride(pub Tools);
impl Global for ToolsOverride {}

/// `git` et `gh` de cette machine ; `None` avec un harness simulé, dont les dossiers n'existent pas.
pub fn tools(cx: &App) -> Option<Tools> {
    if !cx.has_global::<inser_ui::core::CoreHandle>() {
        return None;
    }
    if let Some(t) = cx.try_global::<ToolsOverride>() {
        return Some(t.0.clone());
    }
    if current_harness_client(cx).is_some_and(|client| client.mock().is_some()) {
        return None;
    }
    Some(Tools { backend: Arc::new(LocalBackend), runner: Arc::new(LocalForge), forge: ForgeTools::default() })
}

/// Un travail du cœur, qui parle de la forge de la fenêtre.
fn background<T: Send + 'static>(cx: &App, work: impl Future<Output = T> + Send + 'static) -> futures::future::LocalBoxFuture<'static, T> {
    let work = inser_core::session_panel::forge::keep(work);
    Box::pin(inser_ui::core::run(cx, move |_| work))
}

/// Le dossier d'où part une publication : celui de la session, ou un de ses dossiers supplémentaires.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    pub task_id: String,
    /// L'identité du dossier supplémentaire, donnée par l'hôte ; `None` : le dossier de la session.
    pub root: Option<String>,
}

impl Source {
    pub fn folder(task_id: &str, root_id: &str) -> Self {
        Self { task_id: task_id.into(), root: Some(root_id.into()) }
    }

    /// Le nom du dossier supplémentaire, tel que l'onglet Changements le montre.
    pub fn name(&self, cx: &App) -> Option<String> {
        AgentsStore::try_global(cx)?.read(cx).extra_folder_name(&self.task_id, self.root.as_deref()?)
    }
}

impl From<&str> for Source {
    fn from(task_id: &str) -> Self {
        Self { task_id: task_id.into(), root: None }
    }
}

impl From<&Source> for Source {
    fn from(source: &Source) -> Self {
        source.clone()
    }
}

/// Les fichiers que l'agent a écrits dans un dossier supplémentaire, en chemins absolus.
type Written = BTreeSet<PathBuf>;

/// Le dossier à publier. Un dossier supplémentaire est relu chez l'hôte : disparu, remplacé ou en
/// cours d'annulation, il ne se publie pas.
fn folder_to_publish(source: &Source, cx: &mut App) -> Task<Result<(PathBuf, Option<Written>), String>> {
    let Some(root) = source.root.clone() else {
        let folder = folder_of(&source.task_id, cx);
        return cx.spawn(async move |_| folder.await.map(|f| (PathBuf::from(f), None)));
    };
    let store = AgentsStore::global(cx);
    let task_id = source.task_id.clone();
    let reread = store.update(cx, |s, cx| s.load_changes(&task_id, cx));
    cx.spawn(async move |cx| {
        reread.await;
        store.read_with(cx, |s, _| {
            let lane = s.folder_to_publish(&task_id, &root)?;
            let folder = PathBuf::from(&lane.root.path);
            let written = lane.files.iter().filter(|f| !lane.drifted.contains(&f.path)).map(|f| folder.join(&f.path)).collect();
            Ok((folder, Some(written)))
        })
    })
}

/// Le résumé Git d'un dossier de session, relu par la fiche. `None` : pas de dépôt, ou illisible.
pub fn glance(folder: &str, cx: &App) -> Task<Option<Glance>> {
    let Some(tools) = tools(cx) else { return Task::ready(None) };
    let folder = PathBuf::from(folder);
    let read = inser_ui::core::run(cx, move |_| async move { deliver::glance(&*tools.backend, &folder).await });
    cx.foreground_executor().spawn(async move { read.await.ok().flatten() })
}

/// Ce que l'utilisateur écrit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    /// Le nom de la nouvelle branche, quand il en faut une.
    pub branch: String,
    pub title: String,
    pub body: String,
    /// Ouvrir la PR prête pour la revue ; sinon en brouillon.
    pub ready: bool,
}

/// L'étape en cours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Git(Step),
    PullRequest,
}

impl Work {
    pub fn label(self) -> &'static str {
        match self {
            Self::Git(Step::Checking) => tr("Checking the folder and the remote…", "Vérification du dossier et du dépôt distant…"),
            Self::Git(Step::Branch) => tr("Creating the branch…", "Création de la branche…"),
            Self::Git(Step::Commit) => tr("Committing (hooks and signature included)…", "Commit en cours (hooks et signature compris)…"),
            Self::Git(Step::Push) => tr("Pushing…", "Push en cours…"),
            Self::PullRequest => tr("Opening the pull request…", "Ouverture de la pull request…"),
        }
    }
}

/// Ce qui a arrêté la publication, et la fin de ce que git ou un hook a dit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub text: String,
    pub detail: Option<String>,
}

impl Problem {
    fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), detail: None }
    }
}

/// Ce qui est fait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub branch: String,
    pub commit: String,
    pub files: usize,
    /// Le distant ; `None` : commit local seulement.
    pub remote: Option<String>,
    /// La PR de la branche, relue sur GitHub.
    pub pr: Option<PrSnapshot>,
    /// Elle vient d'être ouverte.
    pub opened: bool,
}

impl Receipt {
    pub fn text(&self) -> String {
        let sha = short(&self.commit);
        let sent = match &self.remote {
            Some(remote) => tr_format!("{sha} pushed to {remote}/{}", "{sha} poussé sur {remote}/{}", self.branch),
            None => tr_format!("{sha} committed on {}", "{sha} commité sur {}", self.branch),
        };
        match &self.pr {
            Some(pr) if self.opened && pr.is_draft => tr_format!("{sent} · {} opened as a draft", "{sent} · {} ouverte en brouillon", pr.pr.label()),
            Some(pr) if self.opened => tr_format!("{sent} · {} opened, ready for review", "{sent} · {} ouverte, prête pour la revue", pr.pr.label()),
            Some(pr) => tr_format!("{sent} · {} updated", "{sent} · {} mise à jour", pr.pr.label()),
            None => sent,
        }
    }
}

/// Ce que devient la PR au clic.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Pull {
    /// Une PR s'ouvre dans ce dépôt, en brouillon ou prête selon [`Plan::ready`].
    Open(Repository),
    /// La PR ouverte de la branche reçoit les commits.
    Update(PrSnapshot),
    /// Aucune, avec la raison s'il y en a une.
    None(Option<String>),
}

/// Ce que fera le clic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub branch: String,
    pub new_branch: bool,
    /// Fichiers à committer.
    pub files: usize,
    /// Commits déjà faits qui partent aussi.
    pub commits: usize,
    /// Le distant qui reçoit la branche.
    pub push: Option<String>,
    pub pull: Pull,
    /// La PR à ouvrir est prête pour la revue.
    pub ready: bool,
}

impl Plan {
    /// Le bouton : exactement ce qui va se passer.
    pub fn label(&self) -> &'static str {
        match (self.files > 0, &self.push, &self.pull) {
            (true, Some(_), Pull::Open(_)) if self.ready => tr("Commit, push and open the PR", "Committer, pousser et ouvrir la PR"),
            (true, Some(_), Pull::Open(_)) => tr("Commit, push and open the draft", "Committer, pousser et ouvrir le brouillon"),
            (true, Some(_), _) => tr("Commit and push", "Committer et pousser"),
            (true, None, _) => tr("Commit", "Committer"),
            (false, Some(_), Pull::Open(_)) if self.ready => tr("Push and open the PR", "Pousser et ouvrir la PR"),
            (false, Some(_), Pull::Open(_)) => tr("Push and open the draft", "Pousser et ouvrir le brouillon"),
            (false, _, _) => tr("Push", "Pousser"),
        }
    }
}

/// La publication d'une session.
#[derive(Default)]
pub struct Delivery {
    folder: Option<PathBuf>,
    /// Dossier supplémentaire : ce que l'agent y a écrit.
    written: Option<Written>,
    /// Une réponse d'une lecture plus ancienne est ignorée.
    serial: u64,
    /// Lecture du dossier, puis de GitHub.
    pub reading: bool,
    pub reading_forge: bool,
    pub outline: Option<Outline>,
    pub forge: Option<Forge>,
    chosen: BTreeSet<String>,
    /// Chemins déjà proposés : une relecture garde ce que l'utilisateur a coché ou non.
    offered: BTreeSet<String>,
    pub form: Form,
    /// Le titre proposé : il suit les lectures tant que l'utilisateur n'écrit pas le sien.
    suggested: String,
    pub work: Option<Work>,
    pub problem: Option<Problem>,
    pub receipt: Option<Receipt>,
    /// Le reçu d'avant : ouvrir la fenêtre puis l'annuler ne le fait pas oublier.
    past: Option<Receipt>,
}

impl Delivery {
    /// La dernière publication réussie de ce dossier.
    pub fn last_receipt(&self) -> Option<&Receipt> {
        self.receipt.as_ref().or(self.past.as_ref())
    }

    /// La fenêtre repart de zéro ; ce qui est parti reste su.
    fn start_over(&mut self) {
        self.problem = None;
        if let Some(receipt) = self.receipt.take() {
            self.past = Some(receipt);
        }
    }

    /// Rien n'est lu parce que la lecture a été refusée : son motif suffit.
    pub fn refused(&self) -> Option<&Problem> {
        self.problem.as_ref().filter(|_| self.outline.is_none() && !self.reading)
    }

    pub fn is_chosen(&self, path: &str) -> bool {
        self.chosen.contains(path)
    }

    /// Dossier supplémentaire : ce fichier n'est pas, ou plus, celui que l'agent a écrit.
    pub fn is_foreign(&self, change: &Change) -> bool {
        let Some(written) = &self.written else { return false };
        self.outline.as_ref().is_none_or(|o| !written.contains(&o.root.join(&change.path)))
    }

    pub fn chosen(&self) -> usize {
        self.chosen.len()
    }

    pub fn pr(&self) -> Option<&PrSnapshot> {
        match self.forge.as_ref()? {
            Forge::Ready { pr, .. } => pr.as_ref(),
            Forge::Unavailable(_) => None,
        }
    }

    /// La PR ouverte de la branche recevra les commits : le titre n'est que celui du commit.
    pub fn updates(&self) -> bool {
        self.pr().is_some_and(|pr| pr.state == "OPEN")
    }

    fn suggest(&mut self, title: &str) {
        let title: String = clean_message(title, "").0.chars().take(TITLE_MAX).collect();
        if self.form.title.trim().is_empty() || self.form.title == self.suggested {
            self.form.title.clone_from(&title);
        }
        self.suggested = title;
    }

    /// La branche par défaut lue sur GitHub, sinon celle que connaît la copie locale.
    pub fn target(&self) -> Option<&str> {
        match &self.forge {
            Some(Forge::Ready { repository, .. }) => Some(&repository.default),
            _ => self.outline.as_ref()?.default.as_deref(),
        }
    }

    /// Il faut une nouvelle branche : aucune, la branche par défaut, ou une PR déjà terminée.
    /// Sans distant, le commit reste sur la branche courante.
    pub fn needs_branch(&self) -> bool {
        let Some(o) = &self.outline else { return false };
        if o.branch.is_none() {
            return true;
        }
        o.remote.is_some()
            && (o.needs_branch()
                || o.branch.as_deref().is_some_and(|b| self.target() == Some(b))
                || self.pr().is_some_and(|pr| pr.state != "OPEN"))
    }

    /// Un titre et une description serviront : un commit à écrire, ou une PR à ouvrir.
    pub fn writes_text(&self) -> bool {
        !self.chosen.is_empty()
            || matches!(&self.forge, Some(Forge::Ready { pr, .. }) if pr.as_ref().is_none_or(|pr| pr.state != "OPEN"))
    }

    /// Ce que devient la PR, d'après la dernière lecture ; ce qui reste à écrire n'y change rien.
    pub fn pull(&self) -> Option<Pull> {
        let o = self.outline.as_ref()?;
        Some(match (&o.remote, &self.forge) {
            (None, _) => Pull::None(Some(
                tr(
                    "No remote repository: the commit stays in this folder. Add one with git remote add origin <address>.",
                    "Aucun dépôt distant : le commit reste dans ce dossier. Ajoute-en un avec git remote add origin <adresse>.",
                )
                .into(),
            )),
            (_, Some(Forge::Ready { pr: Some(pr), .. })) if pr.state == "OPEN" => Pull::Update(pr.clone()),
            (_, Some(Forge::Ready { repository, .. })) => Pull::Open(repository.clone()),
            (_, Some(Forge::Unavailable(why))) => Pull::None(Some(why.clone())),
            (_, None) => Pull::None(None),
        })
    }

    /// Ce que fera le clic, ou ce qui manque.
    pub fn plan(&self) -> Result<Plan, String> {
        if let Some(problem) = self.refused() {
            return Err(problem.text.clone());
        }
        let Some(o) = &self.outline else { return Err(tr("Reading the folder…", "Lecture du dossier…").into()) };
        if self.reading {
            return Err(tr("Reading the folder…", "Lecture du dossier…").into());
        }
        if self.reading_forge {
            return Err(tr("Reading GitHub…", "Lecture de GitHub…").into());
        }
        let new_branch = self.needs_branch();
        let branch = if new_branch { self.form.branch.trim().to_string() } else { o.branch.clone().unwrap_or_default() };
        let pull = self.pull().unwrap_or(Pull::None(None));
        let plan = Plan { branch, new_branch, files: self.chosen.len(), commits: o.ahead, push: o.remote.clone(), pull, ready: self.form.ready };
        // Une branche déjà poussée sans PR n'a plus qu'à en ouvrir une.
        let opens = matches!(plan.pull, Pull::Open(_)) && o.published && !new_branch;
        if plan.files == 0 && (plan.push.is_none() || plan.commits == 0) && !opens {
            return Err(match (&plan.pull, o.changes.is_empty()) {
                (_, false) => tr("Choose at least one file.", "Choisis au moins un fichier.").into(),
                (Pull::Update(pr), true) => tr_format!("{} is up to date.", "{} est à jour.", pr.pr.label()),
                _ => tr("Nothing to publish in this folder.", "Rien à publier dans ce dossier.").into(),
            });
        }
        if new_branch && !valid_branch_name(&plan.branch) {
            return Err(tr(
                "Name the branch with letters, digits, “-”, “_”, “.” and “/”.",
                "Nomme la branche avec des lettres, des chiffres, « - », « _ », « . » et « / ».",
            )
            .into());
        }
        if new_branch && self.target() == Some(plan.branch.as_str()) {
            return Err(tr_format!("{} is the default branch. Choose another name.", "{} est la branche par défaut. Choisis un autre nom.", plan.branch));
        }
        let (title, body) = clean_message(&self.form.title, &self.form.body);
        if plan.files > 0 || matches!(plan.pull, Pull::Open(_)) {
            if title.is_empty() {
                return Err(tr("Enter a title.", "Saisis un titre.").into());
            }
            if title.chars().count() > TITLE_MAX {
                return Err(tr_format!("The title is over {TITLE_MAX} characters.", "Le titre dépasse {TITLE_MAX} caractères."));
            }
            if body.chars().count() > BODY_MAX {
                return Err(tr_format!("The description is over {BODY_MAX} characters.", "La description dépasse {BODY_MAX} caractères."));
            }
        }
        Ok(plan)
    }

    /// Une nouvelle lecture : les choix de l'utilisateur restent, les fichiers nouveaux sont
    /// cochés, sauf ceux qui semblent privés ou sont hors du dossier de la session. Dans un dossier
    /// supplémentaire, seuls ceux que l'agent a écrits le sont.
    fn take(&mut self, outline: Outline, branch: String) {
        self.chosen.retain(|p| outline.changes.iter().any(|c| c.path == *p));
        for c in &outline.changes {
            let expected = self.written.as_ref().map_or(c.inside, |written| written.contains(&outline.root.join(&c.path)));
            if self.offered.insert(c.path.clone()) && c.private.is_none() && expected {
                self.chosen.insert(c.path.clone());
            }
        }
        if self.form.branch.trim().is_empty() {
            self.form.branch = branch;
        }
        self.outline = Some(outline);
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.problem = Some(Problem::new(text));
    }
}

/// Le nom proposé pour la branche, d'après le titre.
pub fn suggested_branch(title: &str) -> String {
    let words: Vec<&str> = title.split_whitespace().take(BRANCH_WORDS).collect();
    let words = crate::compose::mentions::normalize(&words.join(" "));
    let slug = inser_core::git::worktrees::slug(&words).unwrap_or_else(|| "session".into());
    format!("{BRANCH_PREFIX}{slug}")
}

/// « Fix Unit tests » : le commit qui suit une correction de CI pas encore poussée sur `pr`.
pub(crate) fn fix_title(task_id: &str, pr: &PrSnapshot, cx: &mut App) -> Option<String> {
    let profile = AgentsStore::global(cx).read(cx).draft_profile();
    let corrections = PrCorrections::global(cx);
    let record = corrections.read(cx).ledger.latest_for(task_id, &pr.pr, &profile)?;
    let waiting = matches!(record.stage, Stage::Admitted { .. }) && record.proposal.key.head_sha.eq_ignore_ascii_case(&pr.head_sha);
    let checks: Vec<&str> = record.proposal.items.iter().filter(|i| i.kind == QuoteKind::Check).map(|i| i.title.as_str()).collect();
    fix_of(&checks).filter(|_| waiting)
}

fn fix_of(checks: &[&str]) -> Option<String> {
    Some(match checks {
        [] => return None,
        [one] => tr_format!("Fix {one}", "Corrige {one}"),
        [one, two] => tr_format!("Fix {one} and {two}", "Corrige {one} et {two}"),
        [one, rest @ ..] => tr_format!("Fix {one} and {} other checks", "Corrige {one} et {} autres contrôles", rest.len()),
    })
}

/// Ce que l'arrêt a laissé : la branche et le commit déjà faits restent.
fn stopped_text(stopped: &Stopped) -> String {
    let mut text = stopped.refusal.text.clone();
    if let Some(commit) = &stopped.commit {
        text.push(' ');
        text.push_str(&tr_format!("Commit {} is kept.", "Le commit {} est gardé.", short(commit)));
    } else if let Some(branch) = &stopped.branch {
        text.push(' ');
        text.push_str(&tr_format!("The branch {branch} was created.", "La branche {branch} a été créée."));
    }
    text
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryEvent {
    /// Une publication de cette session vient de finir, réussie ou non.
    Settled(String),
    /// Cette PR n'est plus un brouillon.
    Ready(PrRef),
}

/// Les publications, par dossier de session.
#[derive(Default)]
pub struct Deliveries {
    slots: HashMap<Source, Delivery>,
    /// Les brouillons à passer en prête, par PR : `None` en cours, sinon pourquoi rien n'a changé.
    readying: HashMap<String, Option<String>>,
    /// Les branches poussées par l'app, par session : leurs contrôles se suivent d'office.
    watched: HashMap<String, String>,
    /// Les PR des dossiers supplémentaires, par clé : lues une fois, la ligne se redessine sans cesse.
    folder_prs: RefCell<HashMap<String, FolderPrs>>,
}

/// La dernière PR de chaque dossier supplémentaire d'une session.
type FolderPrs = BTreeMap<String, PrSnapshot>;

fn folder_prs_key(profile: &str, task_id: &str) -> String {
    format!("inser.agents.folderPrs.{profile}.{task_id}")
}

/// `None` : illisible, à laisser tel quel. Une adresse qui n'est pas celle de sa PR ne s'ouvre pas.
fn read_folder_prs(storage: &Storage, key: &str) -> Option<FolderPrs> {
    let Some(text) = storage.try_get(key).ok()? else { return Some(FolderPrs::default()) };
    let mut prs: FolderPrs = serde_json::from_str(&text).ok()?;
    prs.retain(|_, pr| pr.pr.is_valid() && pr.url == pr.pr.url());
    Some(prs)
}

/// La session est supprimée : ce que ses dossiers en gardaient aussi, en mémoire comme sur le disque.
pub(crate) fn forget_folder_prs(profile: &str, task_id: &str, cx: &App) {
    let key = folder_prs_key(profile, task_id);
    let _ = storage(cx).remove(&key);
    if let Some(deliveries) = cx.try_global::<DeliveriesGlobal>() {
        deliveries.0.read(cx).folder_prs.borrow_mut().remove(&key);
    }
}

/// Le profil d'où part une lecture ou une publication : sa réponse n'écrit que chez lui.
fn profile(cx: &App) -> String {
    AgentsStore::try_global(cx).map(|store| store.read(cx).draft_profile()).unwrap_or_default()
}

impl EventEmitter<DeliveryEvent> for Deliveries {}

struct DeliveriesGlobal(Entity<Deliveries>);
impl Global for DeliveriesGlobal {}

/// Ce que l'exécution rend : le reçu, et ce qui a manqué ensuite.
struct Finished {
    receipt: Option<Receipt>,
    problem: Option<Problem>,
}

impl Deliveries {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<DeliveriesGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| Self::default());
        cx.set_global(DeliveriesGlobal(entity.clone()));
        entity
    }

    pub fn get(&self, source: impl Into<Source>) -> Option<&Delivery> {
        self.slots.get(&source.into())
    }

    /// La PR connue d'un dossier supplémentaire : lue sur GitHub, sinon la dernière gardée.
    pub fn folder_pr(&self, source: &Source, cx: &App) -> Option<PrSnapshot> {
        let root = source.root.as_deref()?;
        if let Some(pr) = self.get(source).and_then(Delivery::pr) {
            return Some(pr.clone());
        }
        let key = folder_prs_key(&AgentsStore::try_global(cx)?.read(cx).draft_profile(), &source.task_id);
        let mut known = self.folder_prs.borrow_mut();
        known.entry(key).or_insert_with_key(|key| read_folder_prs(&storage(cx), key).unwrap_or_default()).get(root).cloned()
    }

    /// La PR à montrer sur la ligne d'un dossier. À côté d'un reçu, celle de sa branche ou aucune : le
    /// dossier a pu en publier une autre avant.
    pub fn shown_pr(&self, source: &Source, cx: &App) -> Option<PrSnapshot> {
        let slot = self.get(source);
        match slot.and_then(Delivery::last_receipt) {
            Some(receipt) => receipt.pr.clone().or_else(|| slot?.pr().filter(|pr| pr.head_ref == receipt.branch).cloned()),
            None => self.folder_pr(source, cx),
        }
    }

    /// Un échec d'écriture ne coûte que ce rappel : la PR se retrouve en ouvrant la fenêtre. `profile` :
    /// celui d'où la demande est partie. GitHub a pu répondre après la suppression de la session, ou une fois
    /// le profil changé : rien n'est alors écrit.
    fn keep_folder_pr(&mut self, source: &Source, profile: &str, pr: &PrSnapshot, cx: &App) {
        let (Some(root), Some(store)) = (&source.root, AgentsStore::try_global(cx)) else { return };
        if store.read(cx).draft_profile() != profile || !store.read(cx).tasks.contains_key(&source.task_id) {
            return;
        }
        let key = folder_prs_key(profile, &source.task_id);
        let Some(mut prs) = read_folder_prs(&storage(cx), &key) else { return };
        if prs.insert(root.clone(), pr.clone()).as_ref() != Some(pr) {
            let _ = storage(cx).set_json(&key, &prs);
        }
        self.folder_prs.borrow_mut().insert(key, prs);
    }

    /// La fenêtre s'ouvre : tout est relu, sauf une publication en cours, qui se montre telle quelle.
    pub fn open(&mut self, source: impl Into<Source>, cx: &mut Context<Self>) {
        let source = source.into();
        let slot = self.slots.entry(source.clone()).or_default();
        if slot.work.is_some() {
            return;
        }
        slot.start_over();
        self.read(source, cx);
    }

    /// Relit le dossier, puis GitHub. Le texte et les choix restent.
    pub fn read(&mut self, source: impl Into<Source>, cx: &mut Context<Self>) {
        let source = source.into();
        let title = {
            let store = AgentsStore::global(cx);
            let title = store.read(cx).title_of(&source.task_id);
            if title == source.task_id { String::new() } else { shown_title(&title) }
        };
        let slot = self.slots.entry(source.clone()).or_default();
        if slot.work.is_some() {
            return;
        }
        slot.serial += 1;
        let serial = slot.serial;
        let Some(tools) = tools(cx) else {
            slot.fail(tr("Git is unavailable from this window.", "Git est indisponible depuis cette fenêtre."));
            cx.notify();
            return;
        };
        slot.reading = true;
        slot.reading_forge = false;
        slot.forge = None;
        let written = Some(&slot.form.title).filter(|t| !t.trim().is_empty() && **t != slot.suggested);
        let wanted = suggested_branch(written.unwrap_or(&title));
        let folder = folder_to_publish(&source, cx);
        let profile = profile(cx);
        cx.spawn(async move |this, cx| {
            let (folder, written) = match folder.await {
                Ok(found) => found,
                Err(why) => {
                    let _ = this.update(cx, |d, cx| {
                        if let Some(slot) = d.current(&source, serial) {
                            slot.reading = false;
                            // Ce qui a été lu avant ne vaut plus : un clic publierait un dossier qui n'est plus le bon.
                            (slot.outline, slot.folder) = (None, None);
                            // Le motif d'un arrêt précédent dit aussi ce qui était déjà parti.
                            slot.problem.get_or_insert_with(|| Problem::new(why));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let read = {
                let (tools, folder) = (tools.clone(), folder.clone());
                cx.update(|cx| {
                    inser_ui::core::run(cx, move |_| async move {
                        let outline = deliver::outline(&*tools.backend, &folder).await?;
                        let branch = deliver::free_branch(&*tools.backend, &outline.root, &wanted).await?;
                        Ok::<_, deliver::Refusal>((outline, branch))
                    })
                })
            };
            let outline = read.await;
            let forge = this.update(cx, |d, cx| {
                let slot = d.current(&source, serial)?;
                slot.reading = false;
                slot.folder = Some(folder.clone());
                slot.written = written;
                let (outline, branch) = match outline {
                    Ok(read) => read,
                    Err(refusal) => {
                        slot.outline = None;
                        // Le motif d'un arrêt précédent reste le plus utile.
                        slot.problem.get_or_insert(Problem { text: refusal.text, detail: refusal.detail.map(|d| mask(&d).0) });
                        cx.notify();
                        return None;
                    }
                };
                let (remote, current) = (outline.remote.clone(), outline.branch.clone());
                slot.take(outline, branch);
                slot.reading_forge = remote.is_some();
                if remote.is_none() {
                    slot.suggest(&title);
                }
                cx.notify();
                let remote = remote?;
                Some(background(cx, async move {
                    read_forge(&*tools.runner, &tools.forge, folder, &remote, current.as_deref(), crate::now_ms()).await
                }))
            });
            let Ok(Some(forge)) = forge else { return };
            let forge = forge.await;
            let _ = this.update(cx, |d, cx| {
                let Some(slot) = d.current(&source, serial) else { return };
                slot.reading_forge = false;
                slot.forge = Some(forge);
                if let Some(pr) = slot.pr().cloned() {
                    d.keep_folder_pr(&source, &profile, &pr, cx);
                }
                let Some(slot) = d.current(&source, serial) else { return };
                // Sur une PR ouverte, le titre de la session est déjà celui d'un commit précédent.
                let title = match slot.pr().filter(|_| slot.updates()).cloned() {
                    Some(pr) => fix_title(&source.task_id, &pr, cx).unwrap_or_default(),
                    None => title,
                };
                if let Some(slot) = d.current(&source, serial) {
                    slot.suggest(&title);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// La branche que l'app vient de pousser pour cette session, tant que l'utilisateur n'a pas
    /// arrêté le suivi de ses contrôles.
    pub fn watched_branch(&self, task_id: &str) -> Option<&str> {
        self.watched.get(task_id).map(String::as_str)
    }

    pub fn unwatch(&mut self, task_id: &str) {
        self.watched.remove(task_id);
    }

    /// Où en est le passage en prête de `pr` : `Some(None)` en cours, `Some(Some(raison))` refusé.
    pub fn readying(&self, pr: &PrRef) -> Option<Option<&str>> {
        self.readying.get(&pr.key()).map(|state| state.as_deref())
    }

    /// Passe en prête pour la revue le brouillon que la fiche montre. Rien n'est fusionné.
    pub fn mark_ready(&mut self, shown: PrSnapshot, cx: &mut Context<Self>) {
        let key = shown.pr.key();
        if self.readying(&shown.pr) == Some(None) {
            return;
        }
        let Some(tools) = tools(cx) else { return };
        self.readying.insert(key.clone(), None);
        let pr = shown.pr.clone();
        let run = background(cx, async move { ready::mark_ready(&*tools.runner, &tools.forge, &shown, crate::now_ms()).await });
        cx.spawn(async move |this, cx| {
            let outcome = run.await;
            let _ = this.update(cx, |d, cx| {
                match outcome {
                    ReadyOutcome::Ready(_) => {
                        d.readying.remove(&key);
                        cx.emit(DeliveryEvent::Ready(pr));
                    }
                    ReadyOutcome::Refused(why) | ReadyOutcome::Uncertain(why) => {
                        d.readying.insert(key, Some(why));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn current(&mut self, source: &Source, serial: u64) -> Option<&mut Delivery> {
        self.slots.get_mut(source).filter(|s| s.serial == serial)
    }

    fn idle(&mut self, source: &Source) -> Option<&mut Delivery> {
        self.slots.get_mut(source).filter(|s| s.work.is_none())
    }

    pub fn toggle(&mut self, source: impl Into<Source>, path: &str, cx: &mut Context<Self>) {
        let Some(slot) = self.idle(&source.into()) else { return };
        if !slot.chosen.remove(path) && slot.outline.as_ref().is_some_and(|o| o.changes.iter().any(|c| c.path == path)) {
            slot.chosen.insert(path.into());
        }
        cx.notify();
    }

    /// Coche tout sauf les fichiers privés, qui se cochent un par un ; ou décoche tout.
    pub fn choose_all(&mut self, source: impl Into<Source>, on: bool, cx: &mut Context<Self>) {
        let Some(slot) = self.idle(&source.into()) else { return };
        slot.chosen.clear();
        if on && let Some(o) = &slot.outline {
            slot.chosen = o.changes.iter().filter(|c| c.private.is_none()).map(|c| c.path.clone()).collect();
        }
        cx.notify();
    }

    pub fn edit(&mut self, source: impl Into<Source>, edit: impl FnOnce(&mut Form), cx: &mut Context<Self>) {
        if let Some(slot) = self.idle(&source.into()) {
            edit(&mut slot.form);
            cx.notify();
        }
    }

    /// Pourquoi rien ne part maintenant de ce dossier, quel que soit le choix.
    pub fn held(&self, source: impl Into<Source>, cx: &App) -> Option<String> {
        let source = source.into();
        let store = AgentsStore::try_global(cx)?.read(cx);
        let working = store.tasks.get(&source.task_id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running));
        if working {
            return Some(tr("The agent is working. Wait until it finishes.", "L’agent travaille. Attends qu’il ait fini.").into());
        }
        // L'hôte remet les fichiers de ce dossier en place : ce qui partirait change sous nos yeux.
        if source.root.as_ref().is_some_and(|root| store.restoring_folder(&source.task_id, root)) {
            return Some(tr("The changes in this folder are being undone. Wait until it finishes.", "Les changements de ce dossier sont en cours d’annulation. Attends la fin.").into());
        }
        let folder = self.slots.get(&source)?.folder.as_ref()?;
        let shared = self.slots.iter().any(|(other, s)| *other != source && s.work.is_some() && s.folder.as_ref() == Some(folder));
        shared.then(|| tr("Another session is publishing from this folder.", "Une autre session publie depuis ce dossier.").into())
    }

    /// Le clic : lance ce que [`Delivery::plan`] a annoncé.
    pub fn confirm(&mut self, source: impl Into<Source>, cx: &mut Context<Self>) {
        let source = source.into();
        let held = self.held(&source, cx);
        let Some(slot) = self.idle(&source) else { return };
        let plan = match held.map_or_else(|| slot.plan(), Err) {
            Ok(plan) => plan,
            Err(why) => {
                slot.fail(why);
                cx.notify();
                return;
            }
        };
        let (Some(o), Some(folder)) = (&slot.outline, &slot.folder) else { return };
        let (title, body) = clean_message(&slot.form.title, &slot.form.body);
        let changes: Vec<Change> = o.changes.iter().filter(|c| slot.chosen.contains(&c.path)).cloned().collect();
        let order = Order {
            folder: folder.clone(),
            branch: o.branch.clone(),
            head: o.head.clone(),
            new_branch: plan.new_branch.then(|| plan.branch.clone()),
            changes,
            message: if body.is_empty() { title.clone() } else { format!("{title}\n\n{body}") },
            remote: plan.push.clone(),
            seen: o.seen.clone(),
        };
        self.start(&source, order, plan.pull, Text { title, body, ready: plan.ready }, cx);
    }

    /// « Pousser » de la fiche : les commits d'une branche déjà publiée, rien d'autre.
    pub fn push(&mut self, task_id: &str, folder: &str, cx: &mut Context<Self>) {
        let source = Source::from(task_id);
        let held = self.held(&source, cx);
        let slot = self.slots.entry(source.clone()).or_default();
        if slot.work.is_some() {
            return;
        }
        slot.start_over();
        let Some(tools) = tools(cx) else { return };
        if let Some(why) = held {
            slot.fail(why);
            cx.notify();
            return;
        }
        let folder = PathBuf::from(folder);
        slot.folder = Some(folder.clone());
        slot.serial += 1;
        let serial = slot.serial;
        slot.work = Some(Work::Git(Step::Checking));
        let read = {
            let folder = folder.clone();
            inser_ui::core::run(cx, move |_| async move { deliver::outline(&*tools.backend, &folder).await })
        };
        cx.spawn(async move |this, cx| {
            let outline = read.await;
            let _ = this.update(cx, |d, cx| {
                let Some(slot) = d.current(&source, serial) else { return };
                slot.work = None;
                match outline {
                    Ok(o) if o.published && !o.needs_branch() => {
                        let order = Order {
                            folder,
                            branch: o.branch,
                            head: o.head,
                            new_branch: None,
                            changes: Vec::new(),
                            message: String::new(),
                            remote: o.remote,
                            seen: o.seen,
                        };
                        d.start(&source, order, Pull::None(None), Text::default(), cx);
                    }
                    Ok(_) => {
                        slot.fail(tr("Publish this branch first.", "Publie d’abord cette branche."));
                        cx.notify();
                    }
                    Err(refusal) => {
                        slot.problem = Some(Problem { text: refusal.text, detail: refusal.detail.map(|d| mask(&d).0) });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn start(&mut self, source: &Source, order: Order, pull: Pull, text: Text, cx: &mut Context<Self>) {
        let Some(tools) = tools(cx) else { return };
        // Le couple de branches identifie la création, pas le profil : le même journal sous Kernel
        // et sous Bash empêche un doublon entre les deux.
        let journal = ProfileJournal::new(crate::persist::storage(cx), Some("app".into()));
        let Some(slot) = self.idle(source) else { return };
        slot.serial += 1;
        let serial = slot.serial;
        slot.work = Some(Work::Git(Step::Checking));
        slot.start_over();
        let (progress, mut steps) = futures::channel::mpsc::unbounded::<Work>();
        let id = source.task_id.clone();
        let run = background(cx, async move {
            execute(&tools, journal, &id, order, pull, text, &|work| {
                let _ = progress.unbounded_send(work);
            })
            .await
        });
        let (source, profile) = (source.clone(), profile(cx));
        let shown = source.clone();
        cx.spawn(async move |this, cx| {
            while let Some(work) = steps.next().await {
                let updated = this.update(cx, |d, cx| {
                    if let Some(slot) = d.current(&shown, serial).filter(|s| s.work.is_some()) {
                        slot.work = Some(work);
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let done = run.await;
            let _ = this.update(cx, |d, cx| d.settle(&source, serial, &profile, done, cx));
        })
        .detach();
        cx.notify();
    }

    /// L'issue : la fiche et la fenêtre se relisent, la PR est liée à la session. Celle d'un dossier supplémentaire reste à sa ligne dans Changements.
    fn settle(&mut self, source: &Source, serial: u64, profile: &str, done: Finished, cx: &mut Context<Self>) {
        let task_id = source.task_id.as_str();
        let project = source.root.is_none();
        let Some(slot) = self.current(source, serial) else { return };
        slot.work = None;
        let clean = done.problem.is_none();
        if clean {
            // La prochaine publication repart d'un titre et de choix neufs.
            slot.form = Form::default();
            slot.suggested.clear();
            slot.offered.clear();
            slot.chosen.clear();
            slot.outline = None;
        }
        slot.receipt = done.receipt.clone();
        if slot.receipt.is_some() {
            slot.past = None;
        }
        if let Some(pushed) = done.receipt.as_ref().filter(|r| project && r.remote.is_some()) {
            self.watched.insert(task_id.into(), pushed.branch.clone());
        }
        if let Some(pr) = done.receipt.as_ref().and_then(|r| r.pr.as_ref()) {
            self.keep_folder_pr(source, profile, pr, cx);
        }
        let Some(slot) = self.slots.get_mut(source) else { return };
        slot.problem = done.problem.clone();
        let store = AgentsStore::global(cx);
        let watched = store.read(cx).delivery.as_ref() == Some(source);
        let linked = done.receipt.as_ref().filter(|_| project).and_then(|r| r.pr.clone());
        store.update(cx, |s, cx| {
            // Une PR déjà liée le reste telle quelle : la lier de nouveau annulerait une correction
            // en cours de vérification.
            let known = |pr: &PrSnapshot, cx: &mut App| s.pr_links(task_id, cx).is_ok_and(|l| l.links.iter().any(|k| k.pr.same(&pr.pr)));
            if let Some(pr) = linked.as_ref().filter(|pr| !known(pr, cx)) {
                // Un choix non enregistré n'annule rien : la fiche retrouve la PR par sa branche.
                let _ = s.choose_pr(task_id, pr, LinkOrigin::Published, cx);
            }
            if s.tasks.contains_key(task_id) {
                s.load_changes(task_id, cx).detach();
            }
        });
        if !watched {
            announce(source, &done, cx);
        }
        if !clean {
            self.read(source, cx);
        }
        if project {
            cx.emit(DeliveryEvent::Settled(task_id.into()));
        }
        cx.notify();
    }
}

/// La fenêtre est fermée : l'issue passe par une notification.
fn announce(source: &Source, done: &Finished, cx: &mut App) {
    // Deux publications d'une même session se distinguent par leur dossier.
    let named = |text: String, cx: &App| match source.name(cx) {
        Some(name) => format!("{name} · {text}"),
        None => text,
    };
    if let Some(problem) = &done.problem {
        let source = source.clone();
        let review = ToastAction::new(tr("Review", "Relire"), move |cx: &mut App| {
            AgentsStore::global(cx).update(cx, |s, cx| s.open_publication(source.clone(), cx));
        });
        toast(cx, named(problem.text.clone(), cx), Tone::Error, ToastOptions::action(review));
    } else if let Some(receipt) = &done.receipt {
        let options = receipt.pr.as_ref().map_or_else(ToastOptions::default, |pr| {
            let url = pr.url.clone();
            ToastOptions::action(ToastAction::new(tr("Open on GitHub", "Ouvrir sur GitHub"), move |cx: &mut App| cx.open_url(&url)))
        });
        toast(cx, named(receipt.text(), cx), Tone::Success, options);
    }
}

/// La PR à ouvrir.
#[derive(Default)]
struct Text {
    title: String,
    body: String,
    ready: bool,
}

async fn execute(
    tools: &Tools,
    journal: Option<ProfileJournal>,
    task_id: &str,
    order: Order,
    pull: Pull,
    text: Text,
    progress: &(dyn Fn(Work) + Send + Sync),
) -> Finished {
    let files = order.changes.len();
    let done: Delivered = match deliver::deliver(&*tools.backend, &order, &|step| progress(Work::Git(step))).await {
        Ok(done) => done,
        Err(stopped) => {
            let problem = Problem { text: stopped_text(&stopped), detail: stopped.refusal.detail.as_ref().map(|d| mask(d).0) };
            return Finished { receipt: None, problem: Some(problem) };
        }
    };
    let remote = done.pushed.as_ref().map(|p| p.remote.clone());
    let mut receipt = Receipt { branch: done.branch, commit: done.commit, files, remote, pr: None, opened: false };
    let repository = match (pull, &receipt.remote) {
        (Pull::Open(repository), Some(_)) => repository,
        (Pull::Update(mut pr), Some(_)) => {
            pr.head_sha.clone_from(&receipt.commit);
            receipt.pr = Some(pr);
            return Finished { receipt: Some(receipt), problem: None };
        }
        _ => return Finished { receipt: Some(receipt), problem: None },
    };
    let Some(journal) = journal else { return Finished { receipt: Some(receipt), problem: None } };
    progress(Work::PullRequest);
    let wanted = Wanted {
        task_id: task_id.into(),
        folder: order.folder.clone(),
        remote: receipt.remote.clone().unwrap_or_default(),
        branch: receipt.branch.clone(),
        commit: receipt.commit.clone(),
        files,
        repository,
        title: text.title,
        body: text.body,
        ready: text.ready,
    };
    let outcome = open_pull(&*tools.runner, &tools.forge, &journal, &wanted, crate::now_ms()).await;
    match outcome {
        DraftOutcome::Created(pr) => {
            receipt.pr = Some(pr);
            receipt.opened = true;
        }
        DraftOutcome::Found(pr) => receipt.pr = Some(pr),
        other => {
            let text = tr_format!(
                "{} is pushed, the pull request is not open. {}",
                "{} est poussée, la pull request n’est pas ouverte. {}",
                receipt.branch,
                draft_outcome(&other).0
            );
            return Finished { receipt: Some(receipt), problem: Some(Problem::new(text)) };
        }
    }
    Finished { receipt: Some(receipt), problem: None }
}

impl AgentsStore {
    /// `git` et `gh` travaillent sur cette machine : pas pour les dossiers d'un hôte distant.
    pub fn delivery_offered(&self, task_id: &str) -> bool {
        self.session_connected(task_id) && !self.bash_paths_remote()
    }

    /// Ouvre « Publier » pour cette session, d'où que vienne la demande (fiche, menu du panneau
    /// Changements, palette). Le dossier est lu à l'ouverture ; rien ne part sans confirmation.
    pub fn open_delivery(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.open_publication(task_id.into(), cx);
    }

    /// Ouvre « Publier » pour un seul dossier supplémentaire de cette session.
    pub fn open_folder_delivery(&mut self, task_id: &str, root_id: &str, cx: &mut Context<Self>) {
        self.open_publication(Source::folder(task_id, root_id), cx);
    }

    fn open_publication(&mut self, source: Source, cx: &mut Context<Self>) {
        let refused = source.root.as_deref().is_some_and(|root| self.folder_to_publish(&source.task_id, root).is_err());
        if refused || !self.delivery_offered(&source.task_id) {
            return;
        }
        let detached = self.is_detached(&source.task_id);
        self.delivery = Some(source);
        self.changed(cx);
        if detached {
            cx.emit(crate::store::AgentsEvent::FocusMain);
        }
    }

    /// Ferme la fenêtre ; une publication en cours continue.
    pub fn close_delivery(&mut self, cx: &mut Context<Self>) {
        if self.delivery.take().is_some() {
            self.changed(cx);
        }
    }
}

#[cfg(test)]
mod tests;
