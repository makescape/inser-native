//! Faire relire une PR par un agent (US101, DEV-INS-308) : la conduite d'une relecture.
//!
//! ```text
//! preparing ─► reviewing ─► checking ─► ready
//!     └── à toute étape ──► stopped │ interrupted │ failed
//! ```
//!
//! Deux sessions hors ligne au plus : un relecteur, puis un vérificateur qui tente de réfuter. Elles
//! lisent des copies figées et n'écrivent rien. Chaque étape est gardée sur le disque **avant** son
//! appel, avec l'identifiant et la clé de sa session : une réponse perdue se redemande sous la même
//! clé, et un double clic trouve la relecture en cours. Inser fermé, rien ne repart seul.
//!
//! Le contenu de la PR et la réponse de l'agent sont des données : voir
//! [`inser_core::session_panel::pr_agent_review`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use inser_core::git::compare::{self, ComparedFile, Scope};
use inser_core::git::trial::{self, review as frozen};
use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_agent_review::{
    self as report, CHECK_CONTRACT, CONTRACT, Checked, Fold, Opinion, Places, Shown, Side, Standing, Verdict,
};
use inser_core::session_panel::pr_link::{PrRef, PrSnapshot};
use inser_core::session_panel::pr_review::NoteAnchor;
use inser_core::forge_format as tr_format;
use serde::{Deserialize, Serialize};

pub mod auto;
pub(crate) mod demo;
mod host;
mod shelf;

pub use host::{AgentReviews, AgentReviewsEvent, Forge, Offer};

/// Durée au plus d'une session.
pub const SESSION_LIMIT: Duration = Duration::from_secs(20 * 60);
/// Ce que Kernel accepte d'un dossier.
const KERNEL_FILES: usize = 20_000;
const KERNEL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Preparing,
    Reviewing,
    Checking,
    Ready,
    Stopped,
    /// Inser ou le harness s'est arrêté pendant la relecture.
    Interrupted,
    Failed,
}

impl Stage {
    pub fn active(self) -> bool {
        matches!(self, Self::Preparing | Self::Reviewing | Self::Checking)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => tr("Preparing the PR", "Préparation de la PR"),
            Self::Reviewing => tr("Reviewing", "Relecture en cours"),
            Self::Checking => tr("Checking the findings", "Vérification des remarques"),
            Self::Ready => tr("Review finished", "Relecture terminée"),
            Self::Stopped => tr("Stopped", "Arrêtée"),
            Self::Interrupted => tr("Interrupted", "Interrompue"),
            Self::Failed => tr("Review failed", "Relecture en échec"),
        }
    }
}

/// Un moteur choisi pour une session, avec le nom montré.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reader {
    pub engine: String,
    pub name: String,
    /// Le modèle montré avant de lancer, et nommé au départ. `None` : catalogue pas encore lu, le harness choisit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ReaderModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderModel {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    Dismissed,
    /// Posée dans la correction privée.
    Corrected,
    /// Posée dans le brouillon de revue publique.
    Drafted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remark {
    #[serde(flatten)]
    pub checked: Checked,
    pub opinion: Option<Opinion>,
    pub choice: Option<Choice>,
    /// Ce qui l'écarte, parmi les remarques gardées ([`Checked::dismissal`]) : la rétablir lève cela, et rien d'autre.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_by: Vec<String>,
}

/// La fiche d'une relecture. Aucun jeton, aucun journal brut, aucune réponse de GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub id: String,
    /// La session dont la PR est relue : les deux sessions de relecture lui sont rattachées.
    pub main: String,
    pub pr: PrRef,
    pub repo: String,
    pub target_ref: String,
    pub head: String,
    pub base: Option<String>,
    pub reviewer: Reader,
    pub checker: Reader,
    pub stage: Stage,
    pub error: Option<String>,
    /// Le second avis manque, avec sa raison : les remarques restent « non vérifiées ».
    pub unchecked: Option<String>,
    /// Sessions, par étape. Écrites avant leur départ.
    pub sessions: BTreeMap<String, String>,
    pub remarks: Vec<Remark>,
    pub left_out: usize,
    /// Fichiers que l'agent n'a pas pu lire.
    pub unread: Vec<String>,
    pub rules: bool,
    /// Copies restées sur le disque, avec la raison.
    pub kept: Vec<(String, String)>,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
    /// Tokens des deux sessions, tels que l'hôte les a comptés.
    #[serde(default)]
    pub tokens: Option<u64>,
    /// Lancée par la règle du projet.
    #[serde(default)]
    pub automatic: bool,
    /// La PR telle qu'elle était au départ, pour rouvrir la fenêtre depuis un avis.
    #[serde(default)]
    pub pull: Option<PrSnapshot>,
}

impl Review {
    pub fn key(&self) -> String {
        self.pr.key()
    }

    /// Ce qui se montre d'abord : ni écarté, ni replié.
    pub fn shown(&self) -> impl Iterator<Item = (usize, &Remark)> {
        self.remarks.iter().enumerate().filter(|(_, r)| r.choice != Some(Choice::Dismissed) && !r.checked.folded())
    }

    /// Repliées par un contrôle ou réfutées, avec leur raison.
    pub fn folded(&self) -> impl Iterator<Item = (usize, &Remark, Fold)> {
        self.remarks.iter().enumerate().filter_map(|(i, r)| match r.checked.standing {
            Standing::Folded(fold) => Some((i, r, fold)),
            _ => None,
        })
    }

    fn session(&self, step: &str) -> String {
        self.sessions.get(step).cloned().unwrap_or_default()
    }
}

/// Un départ de session, tel que le harness doit l'admettre une seule fois.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Departure {
    pub task: String,
    /// Son nom dans les sessions archivées, où elle reste lisible.
    pub title: String,
    pub key: String,
    pub repo: String,
    pub engine: String,
    pub model: Option<String>,
    pub extra: Vec<String>,
    pub text: String,
}

/// Le harness, vu de la conduite.
pub trait Desk {
    /// L'utilisateur a demandé l'arrêt : plus aucun tour ne part.
    fn stopped(&self) -> bool;
    /// Refuse un hôte qui ne répète pas `offline` : la session est alors arrêtée.
    fn start(&self, start: Departure) -> LocalBoxFuture<'static, Result<(), String>>;
    /// Attend la fin du tour en cours, puis rend le dernier texte de l'agent.
    fn answer(&self, task: &str) -> LocalBoxFuture<'static, Result<String, String>>;
    fn again(&self, task: &str, key: String, text: String) -> LocalBoxFuture<'static, Result<(), String>>;
    /// Tokens comptés par l'hôte ; `None` : inconnus.
    fn spent(&self, task: &str) -> LocalBoxFuture<'static, Option<u64>>;
    fn close(&self, task: &str) -> LocalBoxFuture<'static, ()>;
}

/// Une PR posée sur le disque, prête à être lue.
#[derive(Debug, Clone, PartialEq)]
pub struct Ground {
    pub head: String,
    pub base: String,
    pub base_dir: String,
    pub head_dir: String,
    pub diff_dir: String,
    pub files: Vec<ComparedFile>,
    pub unread: Vec<String>,
    /// `REVIEW.md` de la branche cible.
    pub rules: Option<String>,
}

pub trait Terrain {
    fn lay(&self, review: &Review) -> LocalBoxFuture<'static, Result<Ground, String>>;
    /// Les copies n'ont pas bougé pendant la lecture.
    fn intact(&self, review: &Review, ground: &Ground) -> LocalBoxFuture<'static, Result<(), String>>;
    /// Retire copies, diff et références ; rend ce qui reste.
    fn clear(&self, review: &Review) -> LocalBoxFuture<'static, Vec<(String, String)>>;
}

pub(crate) const REVIEW_STEP: &str = "review";
pub(crate) const CHECK_STEP: &str = "check";

/// Conduit une relecture jusqu'au bout. `save` garde chaque étape et rend `false` si la relecture a
/// été arrêtée, `Err` si l'étape n'a pas pu être gardée : plus rien ne part alors.
pub async fn conduct(
    mut review: Review, desk: &dyn Desk, terrain: &dyn Terrain, dismissed: &BTreeSet<String>, new_session: &dyn Fn() -> String,
    save: &mut dyn FnMut(&Review) -> Result<bool, String>,
) -> Review {
    let outcome = steps(&mut review, desk, terrain, dismissed, new_session, save).await;
    for task in review.sessions.values() {
        if let Some(spent) = desk.spent(task).await {
            review.tokens = Some(review.tokens.unwrap_or(0).saturating_add(spent));
        }
        desk.close(task).await;
    }
    review.kept = terrain.clear(&review).await;
    match outcome {
        Ok(true) => review.stage = Stage::Ready,
        Ok(false) => review.stage = Stage::Stopped,
        // Un tour arrêté rend une réponse coupée : ce n'est pas un échec.
        Err(_) if desk.stopped() => review.stage = Stage::Stopped,
        Err(why) => {
            review.stage = Stage::Failed;
            review.error = Some(why);
        }
    }
    review
}

/// `Ok(false)` : arrêtée par l'utilisateur.
async fn steps(
    review: &mut Review, desk: &dyn Desk, terrain: &dyn Terrain, dismissed: &BTreeSet<String>, new_session: &dyn Fn() -> String,
    save: &mut dyn FnMut(&Review) -> Result<bool, String>,
) -> Result<bool, String> {
    if !save(review)? {
        return Ok(false);
    }
    let mut ground = terrain.lay(review).await?;
    review.base = Some(ground.base.clone());
    review.unread = ground.unread.clone();
    review.rules = ground.rules.is_some();
    let places = Places { head_dir: &ground.head_dir, diff_dir: &ground.diff_dir, base: &ground.base, head: &ground.head };

    review.stage = Stage::Reviewing;
    review.sessions.insert(REVIEW_STEP.into(), new_session());
    if !save(review)? {
        return Ok(false);
    }
    let prompt = report::review_prompt(&places, ground.rules.as_deref());
    let head = ground.head.clone();
    let found = ask(review, desk, &ground, REVIEW_STEP, prompt, CONTRACT, &|text| report::parse_report(text, &head)).await?;
    terrain.intact(review, &ground).await?;
    review.left_out = found.left_out;
    let (files, dismissed) = (std::mem::take(&mut ground.files), dismissed.clone());
    let copies = Copies::new(&ground.base_dir, &ground.head_dir);
    // Des centaines de lectures de gros fichiers : jamais sur le fil qui dessine.
    review.remarks = smol::unblock(move || {
        let shown = Shown::new(&files);
        found.findings.into_iter().map(|finding| {
            let checked = report::check(finding, &shown, &copies);
            let hidden_by: Vec<String> = report::dismissed(&checked, &shown, &copies, dismissed.iter().map(String::as_str)).into_iter().map(str::to_string).collect();
            let choice = (!hidden_by.is_empty()).then_some(Choice::Dismissed);
            Remark { checked: kept(checked), opinion: None, choice, hidden_by }
        }).collect()
    }).await;

    let asked: Vec<usize> = review.shown().map(|(i, _)| i).collect();
    if asked.is_empty() {
        return Ok(true);
    }
    // Arrêtée ici, la relecture garde ce qu'elle a déjà trouvé.
    let cut = || tr("stopped before it", "arrêtée avant").to_string();
    review.stage = Stage::Checking;
    review.sessions.insert(CHECK_STEP.into(), new_session());
    let saved = save(review);
    if !matches!(saved, Ok(true)) {
        review.sessions.remove(CHECK_STEP);
        review.unchecked = Some(saved.err().unwrap_or_else(cut));
        return Ok(true);
    }
    let findings: Vec<_> = asked.iter().map(|i| &review.remarks[*i].checked.finding).collect();
    let prompt = report::check_prompt(&places, &findings);
    let opinions = ask(review, desk, &ground, CHECK_STEP, prompt, CHECK_CONTRACT, &|text| report::parse_opinions(text, &head, asked.len())).await;
    // Un second avis manqué ne perd pas la relecture : il se dit.
    match opinions {
        Ok(opinions) => {
            terrain.intact(review, &ground).await?;
            for (id, mut opinion) in opinions {
                let remark = &mut review.remarks[asked[id - 1]];
                opinion.reason = inser_core::secrets::mask(&opinion.reason).0;
                if opinion.verdict == Verdict::Refuted {
                    remark.checked.standing = Standing::Folded(Fold::Refuted);
                    remark.checked.publishable = false;
                }
                remark.opinion = Some(opinion);
            }
        }
        Err(why) => review.unchecked = Some(if desk.stopped() { cut() } else { why }),
    }
    Ok(true)
}

/// Une session : son départ, sa réponse, et une seule relance si elle est illisible.
async fn ask<T>(
    review: &Review, desk: &dyn Desk, ground: &Ground, step: &str, text: String, contract: &str, read: &dyn Fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    let task = review.session(step);
    let reader = if step == REVIEW_STEP { &review.reviewer } else { &review.checker };
    let key = format!("review:{}:{step}", review.id);
    let title = if step == REVIEW_STEP {
        tr_format!("Agent review of {}", "Relecture de {} par un agent", review.pr.label())
    } else {
        tr_format!("Second opinion on {}", "Second avis sur {}", review.pr.label())
    };
    desk.start(Departure {
        task: task.clone(), title, key: key.clone(), repo: ground.base_dir.clone(), engine: reader.engine.clone(),
        model: reader.model.as_ref().map(|m| m.id.clone()),
        extra: vec![ground.head_dir.clone(), ground.diff_dir.clone()], text,
    }).await?;
    match read(&desk.answer(&task).await?) {
        Ok(read) => Ok(read),
        Err(why) if desk.stopped() => Err(why),
        Err(_) => {
            desk.again(&task, format!("{key}:2"), report::retry_prompt(contract)).await?;
            read(&desk.answer(&task).await?)
        }
    }
}

/// Caractères gardés d'une ligne montrée : bien plus que la fenêtre n'en affiche, et 30 remarques de 60
/// lignes tiennent dans une fiche.
const MAX_LINE: usize = 400;

/// La remarque telle que la fiche la garde. Une clé écrite dans le code relu ne s'y recopie pas, et une
/// ligne sans fin y est coupée ; l'empreinte, déjà calculée, porte sur la ligne entière.
fn kept(mut checked: Checked) -> Checked {
    let mask = |text: &mut String| *text = inser_core::secrets::mask(text).0;
    mask(&mut checked.finding.title);
    mask(&mut checked.finding.scenario);
    checked.finding.evidence.iter_mut().for_each(|e| mask(&mut e.quote));
    for line in &mut checked.lines {
        mask(line);
        if let Some((at, _)) = line.char_indices().nth(MAX_LINE) {
            line.truncate(at);
            line.push('…');
        }
    }
    checked
}

/// Les lignes des copies figées. Un lien posé par la PR peut viser un fichier de l'utilisateur :
/// aucun n'est suivi. Un fichier cité plusieurs fois n'est lu qu'une fois.
struct Copies {
    base: PathBuf,
    head: PathBuf,
    texts: RefCell<HashMap<(Side, String), Option<String>>>,
}

const MAX_READ: u64 = 8 * 1024 * 1024;
/// Octets de fichiers gardés en mémoire au plus, le temps du contrôle.
const MAX_HELD: usize = 64 * 1024 * 1024;

impl report::Lines for Copies {
    fn read(&self, side: Side, path: &str, first: u32, last: u32) -> Option<Vec<String>> {
        let mut texts = self.texts.borrow_mut();
        let key = (side, path.to_string());
        if !texts.contains_key(&key) {
            let text = self.text(side, path);
            let size = |text: &Option<String>| text.as_ref().map_or(0, String::len);
            if texts.values().map(size).sum::<usize>() + size(&text) > MAX_HELD {
                texts.clear();
            }
            texts.insert(key.clone(), text);
        }
        let text = texts.get(&key)?.as_ref()?;
        let (skip, count) = (first.max(1) as usize - 1, (last.saturating_sub(first) + 1) as usize);
        let lines: Vec<String> = text.lines().skip(skip).take(count).map(str::to_string).collect();
        (!lines.is_empty()).then_some(lines)
    }
}

impl Copies {
    fn new(base: impl Into<PathBuf>, head: impl Into<PathBuf>) -> Self {
        Self { base: base.into(), head: head.into(), texts: RefCell::default() }
    }

    fn text(&self, side: Side, path: &str) -> Option<String> {
        let mut at = if side == Side::Before { self.base.clone() } else { self.head.clone() };
        for part in Path::new(path).components() {
            let std::path::Component::Normal(part) = part else { return None };
            at.push(part);
            if std::fs::symlink_metadata(&at).ok()?.file_type().is_symlink() {
                return None;
            }
        }
        let meta = std::fs::metadata(&at).ok().filter(|m| m.is_file() && m.len() <= MAX_READ)?;
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(&at).ok()?, MAX_READ), &mut bytes).ok()?;
        String::from_utf8(bytes).ok()
    }
}

/// Le terrain réel : copies Git figées dans les données locales d'Inser.
pub(crate) struct Local {
    pub core: std::sync::Arc<inser_core::Core>,
    pub dir: PathBuf,
    /// Kernel a un plafond de fichiers et de taille, Bash non.
    pub kernel: bool,
}

impl Local {
    fn run<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> LocalBoxFuture<'static, Result<T, String>> {
        let core = self.core.clone();
        async move { core.runtime().spawn(work).await.map_err(|e| e.to_string()) }.boxed_local()
    }

    fn place(&self, review: &Review) -> PathBuf {
        self.dir.join(&review.id)
    }
}

impl Local {
    /// La PR a bougé : où sont, à sa tête `now`, les lignes de cette remarque. `None` : elles ont changé.
    fn follow(&self, review: &Review, checked: &Checked, now: &str) -> LocalBoxFuture<'static, Result<Option<NoteAnchor>, String>> {
        let (review, checked, now) = (review.clone(), checked.clone(), now.to_ascii_lowercase());
        self.run(async move { follow(&review, checked, &now).await }).map(|r| r?).boxed_local()
    }
}

async fn follow(review: &Review, checked: Checked, now: &str) -> Result<Option<NoteAnchor>, String> {
    let remotes = frozen::remotes(&review.repo).await?;
    let url = frozen::source_url(remotes.iter().map(String::as_str), &review.pr);
    // Des références à part : celles de la relecture sont déjà parties, et deux suivis se remplacent.
    let id = format!("{}-now", review.id);
    let asked = frozen::Asked { repo: &review.repo, id: &id, url: &url, pull: &review.pr.git_ref(), target: &review.target_ref, head: now };
    let point = frozen::freeze_pr(asked).await.map_err(|e| e.to_string())?;
    let revision = if checked.finding.side == Side::Before { &point.base } else { &point.head };
    let text = frozen::text_at(&review.repo, revision, &checked.finding.path).await;
    let left = frozen::retire_pr(&review.repo, &id, &[]).await;
    let text = text?;
    left?;
    Ok(text.and_then(|text| report::find_again(&checked, &text)).map(|(start, end)| {
        let mut moved = checked;
        (moved.finding.start, moved.finding.end) = (start, end);
        moved.anchor()
    }))
}

impl Terrain for Local {
    fn lay(&self, review: &Review) -> LocalBoxFuture<'static, Result<Ground, String>> {
        let (review, dir, kernel) = (review.clone(), self.place(review), self.kernel);
        self.run(async move { lay(&review, &dir, kernel).await }).map(|r| r?).boxed_local()
    }

    fn intact(&self, review: &Review, ground: &Ground) -> LocalBoxFuture<'static, Result<(), String>> {
        let (repo, ground) = (review.repo.clone(), ground.clone());
        self.run(async move {
            trial::verify_copy(&repo, &ground.base_dir, &ground.base).await?;
            trial::verify_copy(&repo, &ground.head_dir, &ground.head).await
        }).map(|r| r?.map_err(|e| tr_format!("The frozen copy changed during the review: {e}", "La copie figée a changé pendant la relecture : {e}"))).boxed_local()
    }

    fn clear(&self, review: &Review) -> LocalBoxFuture<'static, Vec<(String, String)>> {
        let (repo, id, dir) = (review.repo.clone(), review.id.clone(), self.place(review));
        self.run(async move { clear(&repo, &id, &dir).await }).map(|r| r.unwrap_or_else(|why| vec![(String::new(), why)])).boxed_local()
    }
}

/// Les lignes changées d'un fichier, celles que la comparaison n'a pas gardées comprises.
fn changed(file: &ComparedFile) -> usize {
    file.whole.map_or_else(|| file.lines.iter().filter(|l| l.old.is_none() || l.new.is_none()).count(), |whole| whole.added + whole.removed)
}

/// Pourquoi cette PR ne se relit pas d'un coup, avant tout départ. `more` : fichiers au-delà de la liste.
fn oversize(files: &[ComparedFile], more: usize) -> Option<String> {
    if files.iter().any(|f| f.omitted.is_some() && f.whole.is_none()) {
        return Some(tr(
            "Git did not say which lines each file of this PR changes: its size is unknown. No agent was started.",
            "Git n'a pas dit quelles lignes change chaque fichier de cette PR : sa taille est inconnue. Aucun agent n'est parti.",
        ).into());
    }
    let (count, lines) = (files.len() + more, files.iter().map(changed).sum::<usize>());
    let (limit, max) = (report::MAX_FILES, report::MAX_LINES);
    (count > limit || lines > max).then(|| tr_format!(
        "This PR is too large to be reviewed at once: {count} files, {lines} changed lines ({limit} files and {max} lines at most).",
        "Cette PR est trop grande pour être relue d'un coup : {count} fichiers, {lines} lignes changées ({limit} fichiers et {max} lignes au plus)."
    ))
}

async fn lay(review: &Review, dir: &Path, kernel: bool) -> Result<Ground, String> {
    let remotes = frozen::remotes(&review.repo).await?;
    let url = frozen::source_url(remotes.iter().map(String::as_str), &review.pr);
    let asked = frozen::Asked {
        repo: &review.repo, id: &review.id, url: &url, pull: &review.pr.git_ref(), target: &review.target_ref, head: &review.head,
    };
    let point = frozen::freeze_pr(asked).await.map_err(|e| e.to_string())?;
    if kernel && (point.files > KERNEL_FILES || point.bytes > KERNEL_BYTES) {
        return Err(tr(
            "Repository too large for Kernel (20,000 files or 2 GB).",
            "Dépôt trop grand pour Kernel (20 000 fichiers ou 2 Go).",
        ).into());
    }
    let scope = Scope::Commits { base: point.base.clone(), head: point.head.clone() };
    let compared = compare::compare(&inser_core::backend::local::LocalBackend, Path::new(&review.repo), &scope, 0).await.map_err(|e| e.to_string())?;
    if let Some(why) = oversize(&compared.files, compared.files_omitted) {
        return Err(why);
    }
    let parent = trial::copies_dir(dir, &review.repo).await?;
    let base_dir = trial::prepare_copy(&parent, &review.repo, "base", &point.base).await?;
    let head_dir = trial::prepare_copy(&parent, &review.repo, "head", &point.head).await?;
    let given = report::diff_files(&compared.files);
    let diff_dir = parent.join("diff");
    std::fs::create_dir(&diff_dir).map_err(|e| e.to_string())?;
    for (name, text) in &given.files {
        std::fs::write(diff_dir.join(name), text).map_err(|e| e.to_string())?;
    }
    Ok(Ground {
        rules: frozen::rules(&review.repo, &point.target).await?,
        head: point.head, base: point.base, base_dir, head_dir,
        diff_dir: diff_dir.to_str().ok_or("diff")?.to_string(),
        files: compared.files, unread: given.unread,
    })
}

async fn clear(repo: &str, id: &str, dir: &Path) -> Vec<(String, String)> {
    let copies: Vec<String> = ["base", "head"].iter().filter_map(|name| dir.join(name).to_str().map(str::to_string)).collect();
    let mut kept = match frozen::retire_pr(repo, id, &copies).await {
        Ok(kept) => kept,
        Err(why) => vec![(dir.display().to_string(), why)],
    };
    if kept.is_empty() {
        // Rien d'autre qu'Inser n'écrit ici : le diff, puis le dossier s'il est vide.
        let _ = std::fs::remove_dir_all(dir.join("diff"));
        if let Err(e) = std::fs::remove_dir(dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            kept.push((dir.display().to_string(), e.to_string()));
        }
    }
    kept
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod corpus;
