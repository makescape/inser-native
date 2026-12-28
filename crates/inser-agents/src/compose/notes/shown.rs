//! Remarques sur n'importe quelle ligne affichée : toutes les portées du panneau Changements, les
//! lignes dépliées, et un diff de session sans point (Orcharness Bash).
//!
//! Une telle note est ancrée à ce qui est comparé ([`Compared`]) et au texte de ses lignes, pas aux
//! bornes du diff de session (format 2 avec commentaire, 3 pour citer le code seul). Une
//! fiche de format 1 se relit et se vérifie toujours comme avant ([`super::check`]).
//!
//! Avant l'envoi, [`read_again`] refait la comparaison et relit les lignes, au commit ou dans le
//! dossier. Le même texte aux mêmes numéros : la note part, avec ses bornes du moment. Sinon elle est
//! détachée et le dit. « Rattacher » la remet sur son texte s'il est à un seul autre endroit, sinon sur ce
//! que le diff montre maintenant aux mêmes numéros, avec ce nouvel extrait ; ni l'un ni l'autre, elle reste
//! avec son commentaire et dit que ses lignes n'y sont plus. Un tour passé compare deux points qui ne
//! changent plus : rien à relire.

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::{App, AsyncApp, Task};
use inser_core::git::compare::Part;
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use super::hidden::{BlockSource, block_source};
use super::{NoteSide, ReviewNote, SESSION_FORMAT, SelectionRefusal, digest, plan, prepare, range_digest, session_changes, side_text};
use crate::compose::excerpts::{ExcerptRefusal, MASK};
use crate::harness::{Changes, DiffLine};
use crate::review::code_lines::{ChangeKind, DiffFile, DiffRow, LineKind};
use crate::review::diff_list::{Expanded, GapSource, ShownRows};
use crate::review::files::compare::{DiffCompare, DiffScope, ScopeView, TaskDiff, is_commit_id};
use crate::store::AgentsStore;

/// Version des fiches ancrées à une portée.
pub const SHOWN_FORMAT: u32 = 2;

/// Ce que comparait le diff affiché.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Compared {
    Session,
    Turn { turn: i64 },
    /// HEAD → index.
    Staged,
    /// Index → copie de travail.
    Unstaged,
    BranchFolder { name: String },
    Branch { name: String },
    SingleCommit { id: String },
    Commit { id: String },
}

fn short(id: &str) -> &str {
    let end = id.char_indices().nth(10).map_or(id.len(), |(i, _)| i);
    &id[..end]
}

impl Compared {
    /// La portée du panneau qui le montre.
    pub fn scope(&self) -> DiffScope {
        match self {
            Self::Session => DiffScope::Session,
            Self::Turn { turn } => DiffScope::Turn(*turn),
            Self::Staged | Self::Unstaged => DiffScope::Local,
            Self::BranchFolder { name } => DiffScope::BranchFolder(name.clone()),
            Self::Branch { name } => DiffScope::Branch(name.clone()),
            Self::SingleCommit { id } => DiffScope::SingleCommit(id.clone()),
            Self::Commit { id } => DiffScope::Commit(id.clone()),
        }
    }

    /// La partie d'une portée locale.
    pub fn part(&self) -> Option<Part> {
        match self {
            Self::Staged => Some(Part::Staged),
            Self::Unstaged => Some(Part::Unstaged),
            _ => None,
        }
    }

    /// Un fichier de la partie `part` est-il de cette comparaison ?
    pub fn covers(&self, part: Option<Part>) -> bool {
        let part = part.filter(|p| *p != Part::Commits);
        part == self.part() || (matches!(self, Self::Unstaged | Self::BranchFolder { .. }) && part == Some(Part::Untracked))
    }

    /// Est-ce ce que `diff` montre ? « Dernier tour » montre un tour précis.
    pub fn shown_in(&self, diff: &TaskDiff) -> bool {
        if let Self::SingleCommit { id } = self {
            // Une saisie abrégée ne suffit pas à identifier le commit de la note.
            return matches!(diff.scope, DiffScope::SingleCommit(_)) && diff.state.view()
                .is_some_and(|view| view.scope == diff.scope && view.head.oid.as_ref() == Some(id));
        }
        let last = || matches!(self, Self::Turn { turn } if diff.scope == DiffScope::LastTurn && diff.state.view().and_then(|v| v.turn) == Some(*turn));
        diff.scope == self.scope() || last()
    }

    pub fn label(&self) -> String {
        match self {
            Self::Staged => tr("Staged", "Indexé").into(),
            Self::Unstaged => tr("Uncommitted", "Non commité").into(),
            _ => self.scope().label(),
        }
    }

    /// Ce que l'agent lit, stable quelle que soit la langue : la comparaison, puis ses deux bouts.
    fn wire(&self, base: &str, head: &str) -> String {
        let what = match self {
            Self::Session => "the session diff".to_string(),
            Self::Turn { turn } => format!("the diff of turn {turn}"),
            Self::Staged => "the staged changes".into(),
            Self::Unstaged => "the unstaged changes".into(),
            Self::BranchFolder { name } => format!("the working tree against {name}"),
            Self::Branch { name } => format!("the changes since {name}"),
            Self::SingleCommit { id } => format!("the diff of commit {}", short(id)),
            Self::Commit { id } => format!("the changes since commit {}", short(id)),
        };
        let (from, to) = match self {
            Self::Turn { .. } if base.is_empty() && head.is_empty() => ("start", "end"),
            Self::Staged => ("no commit", "index"),
            Self::Unstaged => ("index", "working tree"),
            Self::SingleCommit { .. } => ("empty tree", "no commit"),
            _ => ("no commit", "working tree"),
        };
        let end = |id: &str, other: &str| if id.is_empty() { other.to_string() } else { short(id).to_string() };
        format!("{what} {}..{}", end(base, from), end(head, to))
    }

    /// Relit ce que [`Self::wire`] écrit : la comparaison, et ses deux bouts (vide : pas un commit). À
    /// confirmer en le récrivant.
    pub(super) fn read_wire(text: &str) -> Option<(Self, [String; 2])> {
        let turn = |rest: &str| rest.split_once(' ').and_then(|(n, ends)| Some((Self::Turn { turn: n.parse().ok()? }, ends.to_string())));
        let named = |rest: &str| rest.split_once(' ').map(|(name, ends)| (name.to_string(), ends.to_string()));
        // Une branche peut s'appeler « commit » : son nom n'est alors suivi que des deux bouts.
        let commit = |rest: &str| named(rest).map(|(id, ends)| (Self::Commit { id }, ends));
        let read = |start: &str| text.strip_prefix(start);
        let (compared, ends) = None
            .or_else(|| read("the session diff ").map(|ends| (Self::Session, ends.to_string())))
            .or_else(|| read("the diff of turn ").and_then(turn))
            .or_else(|| read("the staged changes ").map(|ends| (Self::Staged, ends.to_string())))
            .or_else(|| read("the unstaged changes ").map(|ends| (Self::Unstaged, ends.to_string())))
            .or_else(|| read("the working tree against ").and_then(named).map(|(name, ends)| (Self::BranchFolder { name }, ends)))
            .or_else(|| read("the diff of commit ").and_then(named).map(|(id, ends)| (Self::SingleCommit { id }, ends)))
            .or_else(|| read("the changes since commit ").and_then(commit))
            .or_else(|| read("the changes since ").and_then(named).map(|(name, ends)| (Self::Branch { name }, ends)))?;
        if ends == "start..end" && matches!(compared, Self::Turn { turn } if turn > 0) {
            return Some((compared, [String::new(), String::new()]));
        }
        let (from, to) = ends.split_once("..")?;
        match &compared {
            Self::BranchFolder { .. } if to != "working tree" || !is_commit_id(from) => return None,
            Self::SingleCommit { id } if id != to || !is_commit_id(to) || (from != "empty tree" && !is_commit_id(from)) => return None,
            _ => {}
        }
        let end = |id: &str, others: &[&str]| match id {
            other if others.contains(&other) => Some(String::new()),
            id => ((4..=10).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_string()),
        };
        Some((compared, [end(from, &["no commit", "index", "empty tree"])?, end(to, &["working tree", "index"])?]))
    }
}

/// Le diff affiché qu'une remarque vise. Une borne vide n'est pas un commit : index, copie de
/// travail, ou dépôt sans commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub compared: Compared,
    pub repo: String,
    pub checkout: Option<String>,
    pub base: String,
    pub head: String,
}

impl Anchor {
    pub fn of_session(changes: &Changes) -> Option<Self> {
        (!changes.repo.is_empty()).then(|| Self {
            compared: Compared::Session,
            repo: changes.repo.clone(),
            checkout: None,
            base: changes.base.clone(),
            head: changes.checkpoint.clone().unwrap_or_default(),
        })
    }

    /// Pour un fichier de la partie `part` de `view`. `None` : un tour inconnu.
    pub fn of_scope(view: &ScopeView, part: Option<Part>) -> Option<Self> {
        let compared = match &view.scope {
            DiffScope::Session => return None,
            DiffScope::LastTurn | DiffScope::Turn(_) => Compared::Turn { turn: view.turn? },
            DiffScope::Local if part == Some(Part::Staged) => Compared::Staged,
            // Un fichier non suivi n'est pas dans l'index : la copie de travail l'ajoute en entier.
            DiffScope::Local if matches!(part, Some(Part::Unstaged | Part::Untracked)) => Compared::Unstaged,
            DiffScope::Local => return None,
            DiffScope::BranchFolder(name) => Compared::BranchFolder { name: name.clone() },
            DiffScope::Branch(name) => Compared::Branch { name: name.clone() },
            DiffScope::SingleCommit(_) => Compared::SingleCommit { id: view.head.oid.clone()? },
            DiffScope::Commit(id) => Compared::Commit { id: id.clone() },
        };
        // L'index, d'où partent les modifications non indexées, n'est pas un commit.
        let base = if compared == Compared::Unstaged { None } else { view.base.oid.clone() };
        Some(Self {
            compared, repo: view.repo.clone(), checkout: view.checkout_id(),
            base: base.unwrap_or_default(), head: view.head.oid.clone().unwrap_or_default(),
        })
    }
}

/// L'origine envoyée d'une note, entre parenthèses dans son en-tête.
pub(super) fn wire_origin(note: &ReviewNote) -> String {
    let compared = note.compared.as_ref().unwrap_or(&Compared::Session);
    let kept = if note.unchanged { "unchanged lines, " } else { "" };
    // La flèche est aussi un nom Git licite. Garder la forme historique hors ambiguïté.
    let origin = if note.old_path_unknown {
        "previous path unknown, ".to_string()
    } else if note.path.contains(" → ") || note.old_path.as_ref().is_some_and(|s| s.contains(" → ")) {
        format!("{}-byte previous path, ", note.old_path.as_ref().map_or(0, String::len))
    } else {
        String::new()
    };
    format!("{origin}{kept}{} side of {}", note.side.wire(), compared.wire(&note.base, &note.head))
}

/// Une note sur les lignes `rows` de `lines`, les lignes affichées de `path` : un seul côté, sans trou,
/// un extrait sous le plafond après masquage. L'absence de commentaire désigne une citation.
#[allow(clippy::too_many_arguments)]
pub fn capture_shown<'a>(
    anchor: &Anchor, path: &str, old_path: Option<&str>, lines: &[DiffLine], rows: (usize, usize), comment: impl Into<Option<&'a str>>, id: String,
) -> Result<ReviewNote, ExcerptRefusal> {
    let (note_format, comment) = match comment.into().map(str::trim) {
        None => (super::QUOTE_FORMAT, ""),
        Some("") => return Err(ExcerptRefusal::Empty),
        Some(text) => (SHOWN_FORMAT, text),
    };
    if anchor.repo.is_empty() || !super::review_path(path) || old_path.is_some_and(|old| old == path || !super::review_path(old)) {
        return Err(ExcerptRefusal::Missing);
    }
    let target = plan(lines, rows.0, rows.1).map_err(ExcerptRefusal::Selection)?;
    let prepared = prepare(&side_text(lines, &target), None);
    if prepared.is_empty() {
        return Err(ExcerptRefusal::Selection(SelectionRefusal::NoLines));
    }
    if prepared.over() {
        return Err(ExcerptRefusal::TooLarge { bytes: prepared.bytes, limit: prepared.limit });
    }
    Ok(ReviewNote {
        id,
        note_format,
        repo: anchor.repo.clone(),
        checkout: anchor.checkout.clone(),
        path: path.to_string(),
        old_path: old_path.map(str::to_string),
        old_path_unknown: false,
        side: target.side,
        first_line: target.first,
        last_line: target.last,
        base: anchor.base.clone(),
        head: anchor.head.clone(),
        digest: digest(&prepared.text),
        excerpt: prepared.text,
        masked: prepared.masked,
        comment: comment.to_string(),
        detached: false,
        compared: Some(anchor.compared.clone()),
        unchanged: super::unchanged(lines, target.side, target.first, target.last),
    })
}

/// Où sont maintenant les lignes d'une note, et les bornes que sa portée a maintenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Le même texte, aux mêmes numéros.
    Same { base: String, head: String },
    /// La note une fois rattachée : sur le même texte, à son seul autre endroit, sinon sur ce que le diff
    /// montre maintenant aux mêmes numéros.
    Elsewhere(Box<ReviewNote>),
    /// Ni ce texte, ni ces numéros.
    Lost,
}

/// `Err` : la relecture n'a pas abouti, avec son motif.
pub type Reading = Result<Found, String>;

/// Une portée relue.
enum Now {
    Session(Changes),
    Scope(ScopeView),
}

impl Now {
    /// Le fichier de `note`, ce qui est comparé, et où lire ses lignes masquées.
    fn of(&self, note: &ReviewNote, compared: &Compared, point: Option<&str>) -> Option<(Anchor, DiffFile, Option<GapSource>)> {
        // Un fichier sorti du diff n'a plus que des lignes non modifiées.
        let gone = || DiffFile {
            path: note.path.clone(), old_path: None, change: ChangeKind::Modified, binary: false, rows: Vec::new(), omitted: None, whole: None, repository: None, part: compared.part(),
        };
        match self {
            Self::Session(changes) => {
                let file = changes.files.iter().find(|f| f.path == note.path).map_or_else(gone, DiffFile::from_harness);
                let source = GapSource::of_session(changes, &file);
                Some((Anchor::of_session(changes)?, file, source))
            }
            Self::Scope(view) => {
                let file = view.files.iter().find(|f| f.path == note.path && compared.covers(f.part));
                if file.is_none() && view.files_omitted > 0 {
                    // L'absence de ce chemin dans un relevé partiel ne prouve
                    // pas que son texte est resté inchangé.
                    return None;
                }
                let file = file.cloned().unwrap_or_else(gone);
                let source = GapSource::of_scope(view, &file, point);
                Some((Anchor::of_scope(view, compared.part())?, file, source))
            }
        }
    }
}

/// Les lignes de `side` d'un fichier du diff : `(numéro, texte)`.
fn side_rows(file: &DiffFile, side: NoteSide) -> Vec<(u32, &str)> {
    file.rows
        .iter()
        .filter(|r| r.kind != if side == NoteSide::Before { LineKind::Add } else { LineKind::Del })
        .filter_map(|r| if side == NoteSide::Before { r.old } else { r.new }.map(|n| (n, r.text.as_str())))
        .collect()
}

/// Les endroits de `lines` qui portent le texte de la note, deux au plus.
fn places(lines: &[(u32, &str)], note: &ReviewNote) -> Vec<u32> {
    let span = note.last_line - note.first_line;
    let start = note.excerpt.split('\n').next().unwrap_or_default();
    // Chercher la première ligne telle quelle évite de masquer tout un fichier, sauf si l'extrait l'est.
    let literal = note.masked == 0 && !note.excerpt.contains(MASK);
    let may = |text: &str| !literal || text == start || text.contains(|c: char| c.is_control() && c != '\t');
    lines
        .iter()
        .filter(|(_, text)| may(text))
        .map(|(first, _)| *first)
        .filter(|first| first.checked_add(span).is_some_and(|last| range_digest(lines, *first, last).as_deref() == Some(note.digest.as_str())))
        .take(2)
        .collect()
}

fn unchanged(file: &DiffFile, side: NoteSide, first: u32, last: u32) -> bool {
    let number = |r: &DiffRow| if side == NoteSide::Before { r.old } else { r.new };
    !file.rows.iter().any(|r| r.kind != LineKind::Context && number(r).is_some_and(|n| (first..=last).contains(&n)))
}

/// La note remise sur la ligne `first` de `file` ; `text` : les lignes qui remplacent son extrait.
/// `None` : elles sont vides, ou trop longues.
fn placed(note: &ReviewNote, anchor: &Anchor, file: &DiffFile, first: u32, text: Option<&str>) -> Option<ReviewNote> {
    let prepared = text.map(|text| prepare(text, None));
    if prepared.as_ref().is_some_and(|p| p.refusal().is_some()) {
        return None;
    }
    let (excerpt, masked) = prepared.map_or_else(|| (note.excerpt.clone(), note.masked), |p| (p.text, p.masked));
    let last = first + (note.last_line - note.first_line);
    // Une fiche de format 1 se vérifie aux bornes du diff : sans elles, ou hors de lui, elle devient une
    // fiche de portée.
    let bounded = note.compared.is_none() && is_commit_id(&anchor.base) && is_commit_id(&anchor.head) && both_ends(&side_rows(file, note.side), first, last);
    Some(ReviewNote {
        note_format: if bounded { SESSION_FORMAT } else if note.is_quote() { super::QUOTE_FORMAT } else { SHOWN_FORMAT },
        old_path: file.old_path.clone(),
        old_path_unknown: file.unknown_origin(),
        first_line: first,
        last_line: last,
        base: anchor.base.clone(),
        head: anchor.head.clone(),
        digest: digest(&excerpt),
        excerpt,
        masked,
        detached: false,
        compared: (!bounded).then(|| anchor.compared.clone()),
        unchanged: unchanged(file, note.side, first, last),
        ..note.clone()
    })
}

/// Les deux bouts de la plage sont-ils des lignes du diff ?
fn both_ends(rows: &[(u32, &str)], first: u32, last: u32) -> bool {
    [first, last].iter().all(|end| rows.iter().any(|(n, _)| n == end))
}

/// Pages lues au plus pour chercher un texte dans tout un fichier.
const PAGES: usize = 10;

/// Toutes les lignes de `side` de `file`. `None` : illisible ou trop long, seul le diff est connu.
async fn whole(file: &DiffFile, side: NoteSide, source: &GapSource, reader: &dyn BlockSource, cx: &mut AsyncApp) -> Option<Vec<(u32, String)>> {
    let mut all: Vec<String> = Vec::new();
    for _ in 0..PAGES {
        let page = source.page(u32::try_from(all.len()).ok()? + 1);
        let read = cx.update(|cx| reader.read(page.clone(), cx)).await.ok().filter(|block| page.answered_by(block))?;
        all.extend(read.lines);
        if all.len() >= read.total as usize {
            return Some(source.side_lines(file, side, &all));
        }
    }
    None
}

async fn find(note: &ReviewNote, now: Option<(Anchor, DiffFile, Option<GapSource>)>, cx: &mut AsyncApp) -> Reading {
    let Some((anchor, file, source)) = now.filter(|(anchor, ..)| anchor.repo == note.repo && anchor.checkout == note.checkout)
        else { return Ok(Found::Lost) };
    if !super::review_path(&file.path) || file.old_path.as_deref().is_some_and(|old| !super::review_path(old)) {
        return Ok(Found::Lost);
    }
    let rows = side_rows(&file, note.side);
    let (first, last) = (note.first_line, note.last_line);
    let inside = both_ends(&rows, first, last);
    let reader = cx.update(|cx| block_source(cx));
    let elsewhere = |first: u32, text: Option<&str>| placed(note, &anchor, &file, first, text).map_or(Found::Lost, |note| Found::Elsewhere(Box::new(note)));
    // Les numéros que le diff ne montre pas : dans ses blocs non modifiés, lus à leur place.
    let mut text: Vec<Option<String>> = (first..=last).map(|n| rows.iter().find(|(m, _)| *m == n).map(|(_, t)| (*t).to_string())).collect();
    if text.iter().any(Option::is_none) {
        let shown = ShownRows::new(&file, false, &Expanded::default());
        let requests = source.as_ref().map(|s| s.missing(&shown, note.side, first, last)).unwrap_or_default();
        for (from, request) in requests {
            // Sans lecture possible, ces lignes restent inconnues : seul le diff peut encore les porter.
            let Some(reader) = &reader else { break };
            let asked = request.clone();
            let block = cx.update(|cx| reader.read(request, cx)).await?;
            if !asked.answered_by(&block) {
                return Err(super::hidden::HiddenRefusal::Changed.message());
            }
            for (k, line) in block.lines.into_iter().enumerate() {
                if let Some(slot) = text.get_mut((from - first) as usize + k).filter(|slot| slot.is_none()) {
                    *slot = Some(line);
                }
            }
        }
    }
    let read = text.into_iter().collect::<Option<Vec<String>>>().map(|lines| lines.join("\n"));
    if read.as_ref().is_some_and(|read| digest(&prepare(read, None).text) == note.digest) {
        // Hors du diff, une fiche de format 1 ne se vérifierait plus.
        let same_paths = note.old_path == file.old_path && note.old_path_unknown == file.unknown_origin();
        let same_kind = note.unchanged == unchanged(&file, note.side, first, last);
        return Ok(if same_paths && same_kind && (note.compared.is_some() || inside) {
            Found::Same { base: anchor.base, head: anchor.head }
        } else {
            elsewhere(first, None)
        });
    }
    // Le même texte ailleurs : dans le diff pour des lignes qu'il change, dans tout le fichier pour les autres.
    let mut found = places(&rows, note);
    if (note.unchanged || found.is_empty())
        && let (Some(source), Some(reader)) = (&source, &reader)
        && let Some(all) = whole(&file, note.side, source, reader.as_ref(), cx).await
    {
        found = places(&all.iter().map(|(n, text)| (*n, text.as_str())).collect::<Vec<_>>(), note);
    }
    if let [first] = found[..] {
        return Ok(elsewhere(first, None));
    }
    // Introuvable ou à plusieurs endroits : ce qui est maintenant aux mêmes numéros, si le diff les montre.
    Ok(match read.filter(|_| inside || (note.unchanged && !file.rows.is_empty())) {
        Some(read) => elsewhere(first, Some(&read)),
        None => Found::Lost,
    })
}

/// L'état des diffs de la session `task` : le même, rien n'y a été relu autrement depuis.
pub fn diffs_seen(task: &str, cx: &App) -> (u64, u64) {
    let session = AgentsStore::try_global(cx).map_or(0, |s| s.read(cx).changes_revision(task));
    (session, DiffCompare::try_global(cx).map_or(0, |d| d.read(cx).revision(task)))
}

/// Relit maintenant les lignes de `notes` de la session `task` : chaque portée n'est
/// comparée qu'une fois. Rend, dans l'ordre, l'identifiant de chaque note et ce qui a été trouvé.
pub fn read_again(task: &str, notes: Vec<ReviewNote>, cx: &mut App) -> Task<Vec<(String, Reading)>> {
    let task = task.to_string();
    cx.spawn(async move |cx| {
        let mut read: Vec<(DiffScope, Result<Now, String>)> = Vec::new();
        let mut out = Vec::with_capacity(notes.len());
        for note in notes {
            let compared = note.compared.clone().unwrap_or(Compared::Session);
            // Deux commits passés ne changent plus. Un relevé Bash peut avoir
            // disparu après une annulation, une éviction ou une déconnexion.
            if matches!(compared, Compared::Turn { .. }) && is_commit_id(&note.base) && is_commit_id(&note.head) {
                out.push((note.id, Ok(Found::Same { base: note.base, head: note.head })));
                continue;
            }
            let scope = compared.scope();
            if !read.iter().any(|(known, _)| *known == scope) {
                let now = cx.update(|cx| compare_again(&task, &scope, cx)).await;
                read.push((scope.clone(), now));
            }
            let now = read.iter().find(|(known, _)| *known == scope).map(|(_, now)| now).expect("portée relue");
            let reading = match now {
                Err(reason) => Err(reason.clone()),
                Ok(now) => {
                    let point = cx.update(|cx| {
                        let store = AgentsStore::global(cx);
                        store.read(cx).changes.get(&task).and_then(|c| c.data()).and_then(|d| d.checkpoint.clone())
                    });
                    find(&note, now.of(&note, &compared, point.as_deref()), cx).await
                }
            };
            out.push((note.id, reading));
        }
        out
    })
}

fn compare_again(task: &str, scope: &DiffScope, cx: &mut App) -> LocalBoxFuture<'static, Result<Now, String>> {
    if *scope != DiffScope::Session {
        let compare = DiffCompare::global(cx);
        let read = compare.read(cx).read_again(task, scope, cx);
        let (task, later) = (task.to_string(), cx.to_async());
        return async move {
            let view = read.await?;
            // Le panneau ne garde pas l'ancien texte sous une remarque que sa fiche dit changée.
            later.update(|cx| compare.update(cx, |d, cx| d.seen(&task, &view, cx)));
            Ok(Now::Scope(view))
        }
        .boxed_local();
    }
    let store = AgentsStore::global(cx);
    let read = store.update(cx, |s, cx| s.load_changes(task, cx));
    let (task, later) = (task.to_string(), cx.to_async());
    async move {
        read.await;
        let changes = later.update(|cx| session_changes(store.read(cx), &task).cloned());
        changes.map(Now::Session).ok_or_else(|| ExcerptRefusal::DiffUnavailable.message())
    }
    .boxed_local()
}

#[test]
fn measured_turn_preserves_the_observed_interval_without_a_git_reference() {
    let turn = Compared::Turn { turn: 8 };
    let wire = turn.wire("", "");
    assert_eq!(wire, "the diff of turn 8 start..end");
    assert_eq!(Compared::read_wire(&wire), Some((turn, [String::new(), String::new()])));
    assert!(Compared::read_wire("the staged changes start..end").is_none());
}

/// La phrase d'une relecture sans réponse.
pub fn unread_text(reason: &str) -> String {
    tr_format!("Comments not checked, nothing was sent: {reason}", "Commentaires non vérifiés, rien n’est parti : {reason}")
}

#[cfg(test)]
mod tests;
