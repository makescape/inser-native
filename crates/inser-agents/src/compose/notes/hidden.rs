//! Charger le bloc omis d'une sélection refusée (US10, AC-10.2).
//!
//! Une sélection à cheval sur des lignes que le diff de session ne montre pas est refusée par
//! [`super::plan`] (`SelectionRefusal::Gap`), avec ses parties pour la scinder. Ici, on peut aussi
//! lire ces lignes dans le dépôt local, à la borne du côté visé (base pour le côté avant, dernier
//! point pour le côté après), avec [`inser_core::git::read_lines`] : lecture bornée, en lecture
//! seule, sans réseau. Une session sur place n'a pas ses points dans ce dépôt : les lignes masquées,
//! identiques des deux côtés, viennent alors du fichier du dossier, tant que les lignes visibles du
//! diff y sont aux mêmes numéros. Les lignes lues sont insérées dans une copie des lignes du fichier, puis la
//! sélection est replanifiée : elle devient une note d'un seul tenant, vérifiée comme les autres.
//!
//! Refus explicites : pas de bloc omis, bornes de session inconnues, dépôt non local, trop de
//! lignes, lecture refusée par Git, bornes ou fichier changés pendant la lecture, lignes lues qui
//! ne correspondent pas aux extrémités visibles du diff. Rien n'est écrit, ni dans le dépôt ni
//! dans le brouillon : c'est l'ajout de la note qui écrit, ensuite, comme pour une autre note.
//!
//! Le contrôle d'une telle note avant l'envoi est [`super::check`] : mêmes bornes (le contenu d'un
//! commit est immuable), extrémités et lignes visibles intactes.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::{App, Global};
use inser_core::git::read_lines::{LineBlock, MAX_LINES, ReadLinesError, read_folder_lines, read_lines, read_lines_to_end};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{NoteSide, NoteTarget, SelectionRefusal, plan};
use crate::compose::excerpts::valid_relative_path;
use crate::harness::{Changes, DiffKind, DiffLine, FileChange};
use crate::review::files::compare::is_commit_id;
use crate::store::AgentsStore;

/// Lignes masquées chargées au plus pour une sélection (tous blocs confondus).
pub const MAX_HIDDEN_LINES: u32 = MAX_LINES;

/// Un bloc omis entre deux parties consécutives d'une sélection, sur le même côté : les lignes
/// `first + 1 ..= last - 1` manquent ; `first` et `last` sont visibles dans le diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HiddenBlock {
    pub side: NoteSide,
    /// Ligne du diff après laquelle le bloc s'insère (la dernière de la partie précédente).
    pub after_row: usize,
    pub first: u32,
    pub last: u32,
}

impl HiddenBlock {
    /// Nombre de lignes masquées.
    pub fn hidden(&self) -> u32 {
        self.last - self.first - 1
    }
}

/// Les blocs omis d'un refus « bloc omis » ; vide pour tout autre refus.
pub fn blocks(refusal: &SelectionRefusal) -> Vec<HiddenBlock> {
    let SelectionRefusal::Gap { parts } = refusal else { return Vec::new() };
    parts
        .windows(2)
        .filter(|w| w[0].side == w[1].side && w[1].first > w[0].last.saturating_add(1))
        .map(|w| HiddenBlock { side: w[0].side, after_row: w[0].rows.1, first: w[0].last, last: w[1].first })
        .collect()
}

/// Le même bloc dans le fichier du dossier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderBlock {
    /// Son premier numéro « après ».
    pub first: u32,
    /// Les lignes « après » que le diff montre : le fichier doit encore les avoir.
    pub visible: Arc<[(u32, String)]>,
}

/// Une lecture à faire : les lignes `first..=last` (extrémités visibles comprises) de `path` au
/// commit `rev` du dépôt local `repo` ; `None`, ou un commit que ce dépôt n'a pas : dans `folder`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRequest {
    pub(crate) checkout: Option<Arc<crate::review::folder::SessionCheckout>>,
    pub repo: String,
    pub rev: Option<String>,
    pub folder: Option<FolderBlock>,
    pub path: String,
    pub first: u32,
    pub last: u32,
    /// La plage s'arrête à la fin du fichier, si elle vient avant `last`.
    pub to_end: bool,
}

/// Pourquoi le bloc omis n'est pas chargé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HiddenRefusal {
    /// La sélection ne traverse aucun bloc omis.
    NotGap,
    /// Pas de dépôt Git local pour lire les lignes.
    NotLocal,
    TooMany { limit: u32 },
    /// Le diff de session (bornes, dossier, fichier) a changé pendant la lecture.
    Changed,
    /// Les lignes lues ne correspondent pas aux extrémités visibles du diff.
    Mismatch,
    /// Refus de la lecture (Git, chemin, révision absente…), motif déjà traduit.
    Read(String),
}

impl BlockRequest {
    /// `block` vient-il de là où la demande l'envoyait ?
    pub fn answered_by(&self, block: &LineBlock) -> bool {
        let origin = match (&block.commit, &self.rev) {
            (Some(commit), Some(rev)) => commit.starts_with(&rev.to_ascii_lowercase()),
            (None, _) => self.folder.is_some(),
            (Some(_), None) => false,
        };
        origin && block.path == self.path && block.first == self.first
    }
}

impl HiddenRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::NotGap => tr("This selection does not cross hidden lines.", "Cette sélection ne traverse aucune ligne masquée.").into(),
            Self::NotLocal => tr(
                "Hidden lines can only be loaded from a local Git repository. Keep one part instead.",
                "Les lignes masquées ne se chargent que depuis un dépôt Git local. Garde plutôt une partie.",
            )
            .into(),
            Self::TooMany { limit } => tr_format!(
                "Too many hidden lines to load (at most {}). Keep one part instead.",
                "Trop de lignes masquées à charger ({} au plus). Garde plutôt une partie.",
                limit
            ),
            Self::Changed => tr(
                "The session diff changed while loading the hidden lines. Nothing was added; select the lines again.",
                "Le diff de la session a changé pendant le chargement des lignes masquées. Rien n’a été ajouté ; sélectionne de nouveau les lignes.",
            )
            .into(),
            Self::Mismatch => tr(
                "The lines read from the repository do not match this diff. Nothing was added.",
                "Les lignes lues dans le dépôt ne correspondent pas à ce diff. Rien n’a été ajouté.",
            )
            .into(),
            Self::Read(reason) => tr_format!("Hidden lines not loaded: {}", "Lignes masquées non chargées : {}", reason),
        }
    }
}

/// Un chargement préparé : ce qu'il faut lire, et contre quoi le vérifier au retour.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub file: FileChange,
    /// Les lignes montrées, sur lesquelles porte la sélection : celles du fichier, ou celles de la
    /// liste (espaces ignorés, blocs déjà chargés).
    lines: Vec<DiffLine>,
    pub rows: (usize, usize),
    pub blocks: Vec<HiddenBlock>,
    pub requests: Vec<BlockRequest>,
    repo: String,
    base: String,
    head: String,
}

/// Les bornes du diff de session, vides si elles ne sont pas des commits : sans point (Bash), il finit
/// à la copie de travail.
fn ends(changes: &Changes) -> (String, String) {
    let commit = |id: Option<&str>| id.filter(|id| is_commit_id(id)).unwrap_or_default().to_string();
    (commit(Some(&changes.base)), commit(changes.checkpoint.as_deref()))
}

/// Prépare la lecture des blocs omis de la sélection `rows` du fichier `file` du diff de session
/// `changes`, refusée par `refusal`.
pub fn prepare(changes: &Changes, file: &FileChange, rows: (usize, usize), refusal: &SelectionRefusal) -> Result<Pending, HiddenRefusal> {
    prepare_shown(changes, file, file.lines.clone(), rows, refusal)
}

/// [`prepare`] pour une sélection faite sur les lignes montrées `lines` du fichier.
pub fn prepare_shown(
    changes: &Changes, file: &FileChange, lines: Vec<DiffLine>, rows: (usize, usize), refusal: &SelectionRefusal,
) -> Result<Pending, HiddenRefusal> {
    let blocks = blocks(refusal);
    if blocks.is_empty() {
        return Err(HiddenRefusal::NotGap);
    }
    let (base, head) = ends(changes);
    if changes.repo.is_empty() || !Path::new(&changes.repo).is_absolute() || file.binary {
        return Err(HiddenRefusal::NotLocal);
    }
    if !valid_relative_path(&file.path) {
        return Err(HiddenRefusal::Read(inser_core::git::read_lines::ReadLinesError::Path.message()));
    }
    let total = blocks.iter().map(|b| u64::from(b.hidden())).sum::<u64>();
    if total > u64::from(MAX_HIDDEN_LINES) {
        return Err(HiddenRefusal::TooMany { limit: MAX_HIDDEN_LINES });
    }
    let visible: Arc<[(u32, String)]> = file.lines.iter().filter_map(|l| NoteSide::After.number(l).map(|n| (n, l.text.clone()))).collect();
    let requests = blocks
        .iter()
        .map(|b| BlockRequest {
            checkout: None,
            repo: changes.repo.clone(),
            rev: Some(match b.side {
                NoteSide::Before => base.clone(),
                NoteSide::After => head.clone(),
            })
            .filter(|rev| !rev.is_empty()),
            folder: match b.side {
                NoteSide::After => Some(b.first),
                NoteSide::Before => after_number(&lines, b),
            }
            .map(|first| FolderBlock { first, visible: visible.clone() }),
            path: file.path.clone(),
            first: b.first,
            last: b.last,
            to_end: false,
        })
        .collect();
    Ok(Pending { file: file.clone(), lines, rows: (rows.0.min(rows.1), rows.0.max(rows.1)), blocks, requests, repo: changes.repo.clone(), base, head })
}

/// Le numéro « après » de la première ligne de `block`, compté « avant » : un bloc masqué décale les
/// deux côtés d'autant, et la partie du diff qui le suit commence aux deux numéros qui le terminent.
fn after_number(lines: &[DiffLine], block: &HiddenBlock) -> Option<u32> {
    let (mut old, mut last) = (None, None);
    for line in lines.get(block.after_row + 1..)? {
        if let Some(n) = NoteSide::Before.number(line) {
            if last.is_some_and(|l: u32| n != l + 1) {
                return None;
            }
            old.get_or_insert(n);
            last = Some(n);
        }
        if let Some(new) = NoteSide::After.number(line) {
            // Des retraits seuls en tête ne décalent pas encore l'autre côté.
            return (new + block.first).checked_sub(old.unwrap_or(block.last)).filter(|n| *n > 0);
        }
    }
    None
}

/// Les lignes du fichier avec les blocs chargés, et la sélection replanifiée sur elles.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub lines: Vec<DiffLine>,
    pub rows: (usize, usize),
    pub target: NoteTarget,
    /// Lignes masquées insérées.
    pub hidden: u32,
    /// Le commit lu ; `None` : le fichier du dossier.
    pub revision: Option<String>,
}

impl Loaded {
    /// Le diff de session `changes` dont le fichier `path` porte les lignes chargées : à joindre
    /// avec la sélection `self.rows` (mêmes bornes, mêmes autres fichiers).
    pub fn changes(&self, changes: &Changes, path: &str) -> Changes {
        let mut out = changes.clone();
        for file in out.files.iter_mut().filter(|f| f.path == path) {
            file.lines = self.lines.clone();
        }
        out
    }
}

/// Le texte de la ligne `number` de `side` dans `lines`.
fn text_at(lines: &[DiffLine], side: NoteSide, number: u32) -> Option<&str> {
    lines.iter().find(|l| side.number(l) == Some(number)).map(|l| l.text.as_str())
}

fn same_text(a: &str, b: &str) -> bool {
    a.strip_suffix('\r').unwrap_or(a) == b.strip_suffix('\r').unwrap_or(b)
}

/// Le diff de session `now` a-t-il toujours le dossier, les bornes et le fichier de `pending` ?
/// À revérifier au moment de joindre la note prise sur les lignes chargées.
pub fn current(pending: &Pending, now: &Changes) -> bool {
    now.repo == pending.repo
        && ends(now) == (pending.base.clone(), pending.head.clone())
        && now.files.contains(&pending.file)
}

/// Au retour des lectures `read` (dans l'ordre des demandes) : vérifie que le diff de session
/// `now` a toujours les mêmes bornes, dossier et fichier, que chaque lecture porte la bonne
/// révision et retrouve les extrémités visibles, insère les lignes masquées puis rappelle `plan`.
pub fn finish(pending: &Pending, now: Option<&Changes>, read: &[LineBlock]) -> Result<Loaded, HiddenRefusal> {
    if !now.is_some_and(|now| current(pending, now)) || read.len() != pending.requests.len() {
        return Err(HiddenRefusal::Changed);
    }
    let lines = &pending.lines;
    let mut inserted: Vec<(usize, Vec<DiffLine>)> = Vec::new();
    for ((block, request), got) in pending.blocks.iter().zip(&pending.requests).zip(read) {
        let expected = usize::try_from(request.last - request.first).ok().map(|n| n + 1);
        if !request.answered_by(got) || Some(got.lines.len()) != expected {
            return Err(HiddenRefusal::Changed);
        }
        let ends = [(block.first, got.lines.first()), (block.last, got.lines.last())];
        if !ends.iter().all(|(n, read)| read.zip(text_at(lines, block.side, *n)).is_some_and(|(a, b)| same_text(a, b))) {
            return Err(HiddenRefusal::Mismatch);
        }
        let hidden = got.lines[1..got.lines.len() - 1].iter().zip(block.first + 1..block.last).map(|(text, n)| {
            let n = Some(i64::from(n));
            let (a, b) = match block.side {
                NoteSide::Before => (n, None),
                NoteSide::After => (None, n),
            };
            DiffLine { kind: DiffKind::Context, a, b, text: text.clone() }
        });
        inserted.push((block.after_row, hidden.collect()));
    }
    inserted.sort_by_key(|(row, _)| *row);
    let mut expanded = Vec::with_capacity(lines.len() + inserted.iter().map(|(_, l)| l.len()).sum::<usize>());
    let (mut lo, mut hi) = pending.rows;
    let mut next = inserted.into_iter().peekable();
    for (i, line) in lines.iter().enumerate() {
        expanded.push(line.clone());
        while let Some((_, block)) = next.next_if(|(row, _)| *row == i) {
            if i < pending.rows.0 {
                lo += block.len();
            }
            if i < pending.rows.1 {
                hi += block.len();
            }
            expanded.extend(block);
        }
    }
    let hidden = pending.blocks.iter().map(HiddenBlock::hidden).sum();
    let target = plan(&expanded, lo, hi).map_err(|_| HiddenRefusal::Mismatch)?;
    let revision = read.first().and_then(|b| b.commit.clone());
    Ok(Loaded { lines: expanded, rows: (lo, hi), target, hidden, revision })
}

/// Lit les lignes d'une demande dans un dépôt local.
pub trait BlockSource: 'static {
    fn read(&self, request: BlockRequest, cx: &App) -> LocalBoxFuture<'static, Result<LineBlock, String>>;
}

/// La machine locale d'inser-core : la lecture tourne sur le runtime de `Core`, jamais sur le fil
/// graphique.
pub struct CoreBlockSource;

impl CoreBlockSource {
    /// La lecture sur le backend local, à lancer sur le runtime de `core`.
    pub async fn on_core(core: Arc<inser_core::Core>, request: BlockRequest) -> Result<LineBlock, String> {
        if let Some(copy) = &request.checkout {
            let matches = match (&request.rev, &request.folder) {
                (Some(_), None) => request.repo == copy.proof.origin,
                (None, Some(_)) => request.repo == copy.folder(),
                _ => false,
            };
            if !matches {
                return Err(HiddenRefusal::Changed.message());
            }
        }
        let (repo, path) = (Path::new(&request.repo), request.path.as_str());
        if let Some(rev) = request.rev.as_deref() {
            let backend = core.app.backend_for(inser_core::commands::LOCAL).map_err(|e| e.to_string())?;
            let read = if request.to_end {
                read_lines_to_end(backend.as_ref(), repo, rev, path, request.first, request.last).await
            } else {
                read_lines(backend.as_ref(), repo, rev, path, request.first, request.last).await
            };
            match read {
                Err(ReadLinesError::UnknownRevision | ReadLinesError::NotRepository) if request.folder.is_some() => {}
                read => return read.map_err(|e| e.message()),
            }
        }
        let folder = request.folder.ok_or_else(|| HiddenRefusal::NotLocal.message())?;
        let last = folder.first + (request.last - request.first);
        let block = read_folder_lines(repo, path, folder.first, last, request.to_end, &folder.visible).await.map_err(|e| e.message())?;
        // Numéroté comme demandé : une ligne non modifiée a un numéro de chaque côté.
        Ok(LineBlock { first: request.first, ..block })
    }
}

impl BlockSource for CoreBlockSource {
    fn read(&self, request: BlockRequest, cx: &App) -> LocalBoxFuture<'static, Result<LineBlock, String>> {
        if !cx.has_global::<inser_ui::core::CoreHandle>() {
            return futures::future::ready(Err(HiddenRefusal::NotLocal.message())).boxed_local();
        }
        let Some(copy) = request.checkout.clone() else {
            return inser_ui::core::run(cx, move |core| Self::on_core(core, request)).boxed_local();
        };
        let later = cx.to_async();
        async move {
            copy.verify(&later).await?;
            let result = later.update(|cx| inser_ui::core::run(cx, move |core| Self::on_core(core, request))).await;
            copy.verify(&later).await?;
            result
        }.boxed_local()
    }
}

struct BlockSourceGlobal(Option<Rc<dyn BlockSource>>);

impl Global for BlockSourceGlobal {}

/// Déclare (ou retire, `None`) la source des lignes masquées, à la place du défaut.
pub fn set_block_source(cx: &mut App, source: Option<Rc<dyn BlockSource>>) {
    cx.set_global(BlockSourceGlobal(source));
}

/// La source déclarée ; sinon, dans l'application avec le harness local, la machine locale.
/// Jamais avec le harness simulé, dont les dossiers sont fictifs, ni pour ceux d'un hôte distant.
pub fn block_source(cx: &App) -> Option<Rc<dyn BlockSource>> {
    if let Some(declared) = cx.try_global::<BlockSourceGlobal>() {
        return declared.0.clone();
    }
    let remote = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).bash_paths_remote());
    let local = !remote && cx.has_global::<inser_ui::core::CoreHandle>() && crate::harness::current_harness_client(cx).is_some_and(|c| c.mock().is_none());
    local.then(|| Rc::new(CoreBlockSource) as Rc<dyn BlockSource>)
}

/// Lit toutes les demandes de `pending` ; les lectures sont rendues dans l'ordre des demandes, le
/// premier refus l'emporte.
pub fn read_all(source: Rc<dyn BlockSource>, pending: &Pending, cx: &App) -> LocalBoxFuture<'static, Result<Vec<LineBlock>, HiddenRefusal>> {
    let reads: Vec<_> = pending.requests.iter().map(|r| source.read(r.clone(), cx)).collect();
    async move {
        let mut out = Vec::with_capacity(reads.len());
        for read in reads {
            out.push(read.await.map_err(HiddenRefusal::Read)?);
        }
        Ok(out)
    }
    .boxed_local()
}

#[cfg(test)]
mod tests;
