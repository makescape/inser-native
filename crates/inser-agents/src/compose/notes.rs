//! Notes de revue (US10, lot 02 « Du code au brouillon de revue ») : une remarque sur une plage
//! d'un seul côté du diff de session, ancrée à ses deux bornes (base, dernier point) et au contenu
//! de ses lignes, jamais au numéro de ligne affiché. Une note est une pièce du brouillon comme un
//! extrait ([`super::excerpts::Piece::Note`]) : même ordre, même version, même envoi privé à
//! l'agent. Aucune opération GitHub.
//!
//! Logique pure : plan d'une sélection, contrôle d'ancrage, recherche du nouvel emplacement, bloc
//! envoyé. L'état (versionné, persisté) est dans [`super::drafts`].
//!
//! Fiche gardée, dans les pièces de `<clé>#extraits` :
//! `{"type":"reviewNote","noteFormat":1,"id":"n3","repo":…,"path":…,"side":"after","firstLine":8,
//! "lastLine":12,"base":…,"head":…,"excerpt":…,"digest":…,"comment":…,"detached":false,"preview":…}`.
//! Une fiche d'un `noteFormat` plus récent reste une pièce inconnue : gardée, jamais envoyée. Les
//! remarques des autres portées, des lignes dépliées et d'un diff sans point sont de format 2.
//! Les citations sans commentaire sont de format 3, avec la même relecture de portée.

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use super::excerpts::{EXCERPT_MAX_BYTES, ExcerptRefusal, digest, prepare, valid_relative_path};
use crate::harness::{Changes, ChangesState, DiffKind, DiffLine, FileChange};
use crate::review::code_lines::{display_path, review_path};
use crate::review::files::compare::session_bounds;
use crate::store::{AgentsStore, ChangesSlot, HarnessLink};

pub mod hidden;
pub mod sent;
pub mod shown;

/// Une citation est une note de portée sans commentaire, identifiée explicitement. Les versions
/// antérieures la gardent comme pièce inconnue et ne la transmettent pas.
const QUOTE_FORMAT: u32 = 3;
const QUOTE_HEADER: &str = "Code quote from ";
const COMMENT_SUFFIX: &str = "-byte comment";
pub const NOTE_FORMAT: u32 = QUOTE_FORMAT;
/// Version des fiches ancrées aux deux bornes du diff de session.
const SESSION_FORMAT: u32 = 1;
/// Type d'une note dans les pièces gardées. Distinct de tout type écrit avant (`note`).
pub const NOTE_TYPE: &str = "reviewNote";

/// Le côté du diff : avant (lignes retirées) ou après (lignes ajoutées, version comparée).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteSide {
    Before,
    After,
}

impl NoteSide {
    pub fn label(self) -> &'static str {
        match self {
            Self::Before => tr("before", "avant"),
            Self::After => tr("after", "après"),
        }
    }

    /// Le libellé envoyé, stable quelle que soit la langue de l'interface.
    fn wire(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }

    /// Le numéro de `line` de ce côté, s'il est valide.
    pub fn number(self, line: &DiffLine) -> Option<u32> {
        let n = match (self, line.kind) {
            (Self::Before, DiffKind::Add) | (Self::After, DiffKind::Del) => None,
            (Self::Before, _) => line.a,
            (Self::After, _) => line.b,
        }?;
        u32::try_from(n).ok().filter(|n| *n > 0)
    }
}

/// Une plage normalisée : un côté, bornes incluses, et les lignes du diff qui la portent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteTarget {
    pub side: NoteSide,
    pub first: u32,
    pub last: u32,
    /// Indices dans les lignes du fichier, du premier au dernier inclus.
    pub rows: (usize, usize),
}

/// « lignes 8 à 12 (après) ».
pub fn range_label(first: u32, last: u32, side: NoteSide) -> String {
    let side = side.label();
    if first == last {
        tr_format!("line {first} ({side})", "ligne {first} ({side})")
    } else {
        tr_format!("lines {first}–{last} ({side})", "lignes {first} à {last} ({side})")
    }
}

impl NoteTarget {
    pub fn label(&self) -> String {
        range_label(self.first, self.last, self.side)
    }

    /// La commande qui garde cette partie d'une sélection refusée : « Garder les lignes 22 à 23 (avant) ».
    pub fn keep_label(&self) -> String {
        let (first, last, side) = (self.first, self.last, self.side.label());
        if first == last {
            tr_format!("Keep line {first} ({side})", "Garder la ligne {first} ({side})")
        } else {
            tr_format!("Keep lines {first}–{last} ({side})", "Garder les lignes {first} à {last} ({side})")
        }
    }
}

/// Pourquoi une sélection ne devient pas une note. `parts` : de quoi la scinder, chaque partie
/// étant elle-même une note valide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionRefusal {
    NoLines,
    TwoSides { parts: Vec<NoteTarget> },
    Gap { parts: Vec<NoteTarget> },
}

impl SelectionRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::NoLines => tr("No line of this diff can take a note here.", "Aucune ligne de ce diff ne peut recevoir de note ici.").into(),
            Self::TwoSides { .. } => tr(
                "This selection spans removed and added lines. Keep one side to add a note.",
                "Cette sélection mêle des lignes retirées et ajoutées. Garde un seul côté pour ajouter une note.",
            )
            .into(),
            Self::Gap { .. } => tr(
                "This selection includes lines hidden from the diff. Keep one part, or open the file to read the missing lines.",
                "Cette sélection contient des lignes absentes du diff. Garde une partie, ou ouvre le fichier pour lire les lignes manquantes.",
            )
            .into(),
        }
    }

    pub fn parts(&self) -> &[NoteTarget] {
        match self {
            Self::NoLines => &[],
            Self::TwoSides { parts } | Self::Gap { parts } => parts,
        }
    }
}

/// Les suites de numéros consécutifs de `side` entre les lignes `lo..=hi`. Une ligne de l'autre
/// côté seulement ne coupe pas une suite ; un saut de numéro (bloc omis) en commence une autre.
fn runs(lines: &[DiffLine], lo: usize, hi: usize, side: NoteSide) -> Vec<NoteTarget> {
    let mut out: Vec<NoteTarget> = Vec::new();
    for (i, line) in lines.iter().enumerate().take(hi + 1).skip(lo) {
        let Some(n) = side.number(line) else { continue };
        match out.last_mut() {
            Some(run) if run.last.checked_add(1) == Some(n) => {
                run.last = n;
                run.rows.1 = i;
            }
            _ => out.push(NoteTarget { side, first: n, last: n, rows: (i, i) }),
        }
    }
    out
}

/// La note que donne la sélection des lignes `a` à `b` du diff (dans un sens ou dans l'autre).
pub fn plan(lines: &[DiffLine], a: usize, b: usize) -> Result<NoteTarget, SelectionRefusal> {
    let (lo, hi) = (a.min(b), a.max(b));
    if hi >= lines.len() {
        return Err(SelectionRefusal::NoLines);
    }
    let slice = &lines[lo..=hi];
    let only = |side: NoteSide, other: NoteSide| slice.iter().any(|l| side.number(l).is_some() && other.number(l).is_none());
    let before_only = only(NoteSide::Before, NoteSide::After);
    let after_only = only(NoteSide::After, NoteSide::Before);
    if before_only && after_only {
        let mut parts = runs(lines, lo, hi, NoteSide::Before);
        parts.extend(runs(lines, lo, hi, NoteSide::After));
        return Err(SelectionRefusal::TwoSides { parts });
    }
    let side = if before_only || slice.iter().all(|l| NoteSide::After.number(l).is_none()) { NoteSide::Before } else { NoteSide::After };
    let mut found = runs(lines, lo, hi, side);
    match found.len() {
        0 => Err(SelectionRefusal::NoLines),
        1 => Ok(found.remove(0)),
        _ => Err(SelectionRefusal::Gap { parts: found }),
    }
}

/// Le texte des lignes de `target`, de son côté seulement.
pub fn side_text(lines: &[DiffLine], target: &NoteTarget) -> String {
    lines[target.rows.0..=target.rows.1]
        .iter()
        .filter(|l| target.side.number(l).is_some_and(|n| (target.first..=target.last).contains(&n)))
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Les modifications de l'autre colonne ne concernent pas la plage annotée.
pub(super) fn unchanged(lines: &[DiffLine], side: NoteSide, first: u32, last: u32) -> bool {
    !lines.iter().any(|line| line.kind != DiffKind::Context && side.number(line).is_some_and(|n| (first..=last).contains(&n)))
}

/// Une note du brouillon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewNote {
    /// Identifiant unique dans le brouillon, partagé avec les extraits.
    pub id: String,
    pub note_format: u32,
    /// Racine du dépôt du diff de session.
    pub repo: String,
    /// Empreinte de la création de la copie liée. Usage local uniquement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<String>,
    /// Chemin relatif, après le changement.
    pub path: String,
    /// Chemin avant un renommage, s'il est connu.
    #[serde(default)]
    pub old_path: Option<String>,
    /// L'hôte a annoncé un renommage sans fournir son origine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old_path_unknown: bool,
    pub side: NoteSide,
    /// Plage incluse, sur `side`.
    pub first_line: u32,
    pub last_line: u32,
    /// Bornes du diff de session vues à l'ancrage : base et dernier point.
    pub base: String,
    pub head: String,
    /// Les lignes visées, masquées.
    pub excerpt: String,
    #[serde(default)]
    pub masked: usize,
    /// SHA-256 de `excerpt`.
    pub digest: String,
    pub comment: String,
    /// Le diff a divergé depuis l'ancrage : rien ne part avant un rattachement explicite.
    #[serde(default)]
    pub detached: bool,
    /// Ce que comparait le diff affiché (format 2) ; `None` : le diff de session, à ses deux bornes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compared: Option<shown::Compared>,
    /// La plage ne contient que des lignes de contexte.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchanged: bool,
}

impl ReviewNote {
    pub fn display_path(&self) -> String {
        display_path(&self.path, self.old_path.as_deref(), self.old_path_unknown)
    }

    pub fn is_quote(&self) -> bool {
        self.note_format == QUOTE_FORMAT
    }

    pub fn range_label(&self) -> String {
        range_label(self.first_line, self.last_line, self.side)
    }

    /// La plage, et la portée où elle a été prise si ce n'est pas la session.
    pub fn place_label(&self) -> String {
        match &self.compared {
            Some(compared) if *compared != shown::Compared::Session => format!("{} · {}", self.range_label(), compared.label()),
            _ => self.range_label(),
        }
    }

    /// Relue : cohérente et non retouchée hors d'Inser.
    pub(crate) fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.first_line > 0
            && self.last_line >= self.first_line
            && self.excerpt.len() <= EXCERPT_MAX_BYTES
            && !self.excerpt.trim().is_empty()
            && digest(&self.excerpt) == self.digest
            && prepare(&self.excerpt, None).text == self.excerpt
            && match self.note_format {
                QUOTE_FORMAT => self.comment.is_empty(),
                SESSION_FORMAT | shown::SHOWN_FORMAT => !self.comment.trim().is_empty(),
                _ => false,
            }
            && valid_relative_path(&self.path)
            && self.old_path.as_deref().is_none_or(|old| !self.old_path_unknown && old != self.path && valid_relative_path(old))
            && !self.repo.is_empty()
            && self.checkout.as_ref().is_none_or(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
                && matches!(self.compared, Some(shown::Compared::Staged | shown::Compared::Unstaged
                    | shown::Compared::Branch { .. } | shown::Compared::Commit { .. }
                    | shown::Compared::BranchFolder { .. } | shown::Compared::SingleCommit { .. })))
            && match &self.compared {
                Some(shown::Compared::BranchFolder { name }) => self.head.is_empty() && !self.base.is_empty()
                    && !name.is_empty() && name.len() <= 256 && !name.chars().any(|c| c.is_control() || c == ' '),
                Some(shown::Compared::SingleCommit { id }) => id == &self.head
                    && matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()),
                _ => true,
            }
            // Une borne vide n'est pas un commit : seule une portée peut en avoir.
            && (self.compared.is_some() || (!self.base.is_empty() && !self.head.is_empty()))
            && self.compared.is_some() == (self.note_format > SESSION_FORMAT)
    }
}

/// Le bloc envoyé pour une note : en-tête stable en anglais (fichier, plage, côté, bornes), les
/// lignes visées dans une clôture plus longue que toute suite d'accents graves, puis le commentaire éventuel.
pub fn note_block(n: &ReviewNote) -> String {
    let lines = if n.first_line == n.last_line { format!("line {}", n.first_line) } else { format!("lines {}-{}", n.first_line, n.last_line) };
    let path = match &n.old_path {
        Some(old) if *old != n.path => format!("{old} → {}", n.path),
        _ => n.path.clone(),
    };
    let longest = n.excerpt.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    if n.is_quote() {
        return format!("{QUOTE_HEADER}{path}, {lines} ({}):\n{fence}\n{}\n{fence}", shown::wire_origin(n), n.excerpt);
    }
    // Deux sauts de ligne séparent aussi les pièces du message. Ne qualifier que les commentaires
    // ambigus, en comptant les octets UTF-8 réellement transmis, sans toucher à leur Markdown.
    let comment = n.comment.trim();
    let size = if comment.contains("\n\n") { format!(", {}{COMMENT_SUFFIX}", comment.len()) } else { String::new() };
    format!(
        "Review note on {path}, {lines} ({}){size}:\n{fence}\n{}\n{fence}\n{comment}",
        shown::wire_origin(n),
        n.excerpt,
    )
}

/// Le diff de session de `task` tel qu'il est maintenant, s'il est lisible : lien prêt, lecture
/// aboutie, dossier présent.
pub fn session_changes<'a>(store: &'a AgentsStore, task: &str) -> Option<&'a Changes> {
    if store.link != HarnessLink::Ready {
        return None;
    }
    match store.changes.get(task) {
        Some(ChangesSlot::Ready { data }) if data.state == ChangesState::Ready => Some(data),
        _ => None,
    }
}

/// Les deux bornes établies du diff de session (base, dernier point) ; `None` : une note ne peut
/// pas y être ancrée.
pub fn bounds(changes: &Changes) -> Option<(String, String)> {
    let (base, head) = session_bounds(changes).ok()?;
    Some((base.oid?, head.oid?))
}

/// Les lignes de `side` du fichier, dans l'ordre : `(numéro, texte)`.
fn side_lines(file: &FileChange, side: NoteSide) -> Vec<(u32, &str)> {
    file.lines.iter().filter_map(|l| side.number(l).map(|n| (n, l.text.as_str()))).collect()
}

/// L'empreinte des lignes `first..=last` de `side`, si elles se suivent toutes dans le diff.
fn range_digest(lines: &[(u32, &str)], first: u32, last: u32) -> Option<String> {
    let start = lines.iter().position(|(n, _)| *n == first)?;
    let len = usize::try_from(last - first).ok()? + 1;
    let picked = lines.get(start..start + len)?;
    if picked.iter().enumerate().any(|(k, (n, _))| u64::from(*n) != u64::from(first) + k as u64) {
        return None;
    }
    let text = picked.iter().map(|(_, t)| *t).collect::<Vec<_>>().join("\n");
    Some(digest(&prepare(&text, None).text))
}

/// Pourquoi une note ne correspond plus au diff de session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Divergence {
    /// Un autre dépôt.
    OtherRepo,
    /// D'autres bornes : le diff a bougé.
    OtherVersion,
    /// Le fichier n'est plus dans le diff, ou n'a plus de texte.
    NoFile,
    /// Les lignes ne sont plus les mêmes.
    Content,
    /// Ni leur texte ni leurs numéros ne sont encore dans le diff : rien à quoi rattacher la note.
    Gone,
}

impl Divergence {
    /// Reste-t-il des lignes auxquelles rattacher la note ?
    pub fn reattachable(self) -> bool {
        !matches!(self, Self::OtherRepo | Self::Gone)
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::OtherRepo => tr("This note belongs to another folder.", "Cette note concerne un autre dossier."),
            Self::OtherVersion => tr(
                "The session diff changed since this note. Reattach it to the new diff or remove it.",
                "Le diff de la session a changé depuis cette note. Rattache-la au nouveau diff ou retire-la.",
            ),
            Self::NoFile => tr(
                "This file is no longer in the session diff. Remove the note or annotate again.",
                "Ce fichier n’est plus dans le diff de la session. Retire la note ou annote de nouveau.",
            ),
            Self::Content => tr(
                "These lines changed since this note. Reattach it or remove it.",
                "Ces lignes ont changé depuis cette note. Rattache-la ou retire-la.",
            ),
            Self::Gone => tr(
                "These lines are no longer in the diff. Your comment is kept: add it to other lines, or remove it.",
                "Ces lignes ne sont plus dans le diff. Ton commentaire est gardé : refais-le sur d’autres lignes, ou retire-le.",
            ),
        }
    }
}

/// L'empreinte d'une note prise sur un bloc omis chargé ([`hidden`]) : ses deux extrémités sont
/// dans le diff, les lignes de la plage absentes du diff reprennent celles de l'extrait (une par
/// numéro), les autres le texte du diff. `None` si l'extrait n'a pas une ligne par numéro.
fn loaded_digest(lines: &[(u32, &str)], note: &ReviewNote) -> Option<String> {
    let (first, last) = (note.first_line, note.last_line);
    let excerpt: Vec<&str> = note.excerpt.split('\n').collect();
    if u64::try_from(excerpt.len()).ok()? != u64::from(last - first) + 1 {
        return None;
    }
    let shown: std::collections::HashMap<u32, &str> = lines.iter().filter(|(n, _)| (first..=last).contains(n)).copied().collect();
    if !shown.contains_key(&first) || !shown.contains_key(&last) {
        return None;
    }
    let text = (first..=last).zip(&excerpt).map(|(n, kept)| shown.get(&n).copied().unwrap_or(kept)).collect::<Vec<_>>().join("\n");
    Some(digest(&prepare(&text, None).text))
}

/// La note correspond-elle encore au diff de session ? Mêmes dépôt, bornes, fichier et lignes.
/// Une note sur un bloc omis chargé : aux mêmes bornes, le contenu des commits est immuable ; ses
/// extrémités et ses lignes visibles doivent être intactes.
pub fn check(note: &ReviewNote, changes: &Changes) -> Result<(), Divergence> {
    checked_file(note, changes).map(|_| ())
}

pub(super) fn checked_file<'a>(note: &ReviewNote, changes: &'a Changes) -> Result<&'a FileChange, Divergence> {
    if note.repo != changes.repo {
        return Err(Divergence::OtherRepo);
    }
    if bounds(changes).is_none_or(|(base, head)| base != note.base || head != note.head) {
        return Err(Divergence::OtherVersion);
    }
    let file = changes.files.iter().find(|f| f.path == note.path && !f.binary).ok_or(Divergence::NoFile)?;
    if !review_path(&file.path) || file.old_path.as_deref() != file.previous_path()
        || note.old_path.as_deref() != file.previous_path() || note.old_path_unknown != file.unknown_origin()
    {
        return Err(Divergence::OtherVersion);
    }
    let lines = side_lines(file, note.side);
    match range_digest(&lines, note.first_line, note.last_line) {
        Some(d) if d == note.digest => Ok(file),
        _ if loaded_digest(&lines, note).is_some_and(|d| d == note.digest) => Ok(file),
        _ => Err(Divergence::Content),
    }
}

/// Le nouvel emplacement des lignes de `note` dans `changes`, même côté : la même plage si elle
/// est intacte, sinon l'unique plage de même contenu. Plusieurs : ambigu ; aucune : absente.
pub fn relocate(note: &ReviewNote, changes: &Changes) -> Result<(u32, u32), ExcerptRefusal> {
    if note.repo != changes.repo {
        return Err(ExcerptRefusal::Missing);
    }
    let file = changes.files.iter().find(|f| f.path == note.path && !f.binary).ok_or(ExcerptRefusal::Missing)?;
    if !review_path(&file.path) || file.old_path.as_deref() != file.previous_path() {
        return Err(ExcerptRefusal::Missing);
    }
    let lines = side_lines(file, note.side);
    let span = note.last_line - note.first_line;
    if range_digest(&lines, note.first_line, note.last_line).as_deref() == Some(note.digest.as_str()) {
        return Ok((note.first_line, note.last_line));
    }
    let found: Vec<u32> = lines
        .iter()
        .map(|(n, _)| *n)
        .filter(|first| first.checked_add(span).is_some_and(|last| range_digest(&lines, *first, last).as_deref() == Some(note.digest.as_str())))
        .collect();
    match found.as_slice() {
        [first] => Ok((*first, first + span)),
        [] => Err(ExcerptRefusal::Missing),
        _ => Err(ExcerptRefusal::Ambiguous),
    }
}

/// Une note prête à joindre, vérifiée contre le diff de session `changes` au moment de l'ajout :
/// bornes établies, fichier texte présent tel quel, sélection sur un seul côté sans trou,
/// commentaire non vide, lignes sous le plafond après masquage.
pub fn capture(changes: &Changes, path: &str, rows: (usize, usize), comment: &str, id: String) -> Result<ReviewNote, ExcerptRefusal> {
    let comment = comment.trim();
    if comment.is_empty() {
        return Err(ExcerptRefusal::Empty);
    }
    let (base, head) = bounds(changes).ok_or(ExcerptRefusal::NoSessionBounds)?;
    let file = changes.files.iter().find(|f| f.path == path).ok_or(ExcerptRefusal::Missing)?;
    if file.binary {
        return Err(ExcerptRefusal::NotText);
    }
    if !review_path(path) || file.old_path.as_deref() != file.previous_path() || changes.repo.is_empty() {
        return Err(ExcerptRefusal::Missing);
    }
    let target = plan(&file.lines, rows.0, rows.1).map_err(ExcerptRefusal::Selection)?;
    let prepared = prepare(&side_text(&file.lines, &target), None);
    if prepared.is_empty() {
        return Err(ExcerptRefusal::Selection(SelectionRefusal::NoLines));
    }
    if prepared.over() {
        return Err(ExcerptRefusal::TooLarge { bytes: prepared.bytes, limit: prepared.limit });
    }
    Ok(ReviewNote {
        id,
        note_format: SESSION_FORMAT,
        repo: changes.repo.clone(),
        checkout: None,
        path: path.to_string(),
        old_path: file.old_path.clone(),
        old_path_unknown: file.unknown_origin(),
        side: target.side,
        first_line: target.first,
        last_line: target.last,
        base,
        head,
        digest: digest(&prepared.text),
        excerpt: prepared.text,
        masked: prepared.masked,
        comment: comment.to_string(),
        detached: false,
        compared: None,
        unchanged: unchanged(&file.lines, target.side, target.first, target.last),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::FileStatus;
    use inser_core::i18n::{Language, with_language};

    pub(crate) const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    pub(crate) const HEAD: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn changes(lines: Vec<DiffLine>, head: &str) -> Changes {
        let mut data: Changes =
            serde_json::from_value(serde_json::json!({"state": "ready", "repo": "/r", "base": BASE, "checkpoint": head})).unwrap();
        data.files.push(FileChange { old_path: None, path: "src/a.rs".into(), status: FileStatus::M, add: 3, del: 0, binary: false, lines });
        data
    }

    fn added(from: i64, texts: &[&str]) -> Vec<DiffLine> {
        texts.iter().enumerate().map(|(k, t)| DiffLine { kind: DiffKind::Add, a: None, b: Some(from + k as i64), text: (*t).into() }).collect()
    }

    #[test]
    fn dev_ins_88_contexte_aux_bornes_de_session_et_plage_mixte() {
        let line = |kind, a, b, text: &str| DiffLine { kind, a, b, text: text.into() };
        let mut data = changes(vec![
            line(DiffKind::Del, Some(3), None, "ancien"),
            line(DiffKind::Add, None, Some(3), "nouveau"),
            line(DiffKind::Context, Some(4), Some(4), "quatre"),
            line(DiffKind::Context, Some(5), Some(5), "cinq"),
        ], HEAD);
        data.files[0].status = FileStatus::R;
        data.files[0].old_path = Some("calculs.py".into());
        let read = |rows| capture(&data, "src/a.rs", rows, "Vérifier", "n".into()).unwrap();
        let context = read((3, 3));
        assert!(context.unchanged && context.valid() && context.compared.is_none());
        let block = note_block(&context);
        assert!(block.starts_with("Review note on calculs.py → src/a.rs, line 5 (unchanged lines, after side of the session diff "));
        assert!(sent::split_notes(&block).1[0].unchanged);
        // Un ancien message reste décodable à l'identique, sans tenter de
        // déduire d'un diff actuel ce que son auteur avait sous les yeux.
        let earlier = block.replace("unchanged lines, ", "");
        let (body, old) = sent::split_notes(&earlier);
        assert!(body.is_empty() && old.len() == 1 && !old[0].unchanged);
        assert_eq!(old[0].full_path(), context.display_path());
        assert!(read((3, 2)).unchanged);
        for rows in [(0, 0), (1, 1), (3, 1)] {
            assert!(!read(rows).unchanged);
        }
        data.files[0].lines[3].b = None;
        let left = capture(&data, "src/a.rs", (3, 3), "Vérifier", "n".into()).unwrap();
        assert_eq!((left.side, left.unchanged), (NoteSide::Before, true));
    }

    #[test]
    fn dev_ins_88_les_deux_chemins_participent_a_l_ancrage() {
        let diff = |old: Option<&str>| serde_json::from_value::<Changes>(serde_json::json!({
            "state":"ready", "repo":"/r", "base":BASE, "checkpoint":HEAD,
            "files":[{"path":"tarifs printemps.py", "status":"R", "oldPath":old, "add":1, "del":1, "binary":false,
                "lines":[{"kind":"-", "a":3, "text":"taux = 0.8"}, {"kind":"+", "b":3, "text":"taux = 0.65"}]}]
        })).unwrap();
        let original = diff(Some("calculs.py"));
        for (row, side) in [(0, NoteSide::Before), (1, NoteSide::After)] {
            let note = capture(&original, "tarifs printemps.py", (row, row), "Vérifier", "n".into()).unwrap();
            assert_eq!(note.side, side);
            assert_eq!(note.old_path.as_deref(), Some("calculs.py"));
            assert!(note_block(&note).contains("calculs.py → tarifs printemps.py"));
            assert_eq!(check(&note, &original), Ok(()));
            assert!(check(&note, &diff(Some("prix.py"))).is_err());
            assert!(check(&note, &diff(None)).is_err());
            let sent = sent::split_notes(&note_block(&note)).1;
            assert_eq!(sent[0].full_path(), "calculs.py → tarifs printemps.py");
            let expected = if side == NoteSide::Before { "calculs.py L3" } else { "tarifs printemps.py L3" };
            assert!(sent[0].label().starts_with(expected));
            let mut legacy = serde_json::to_value(&note).unwrap();
            legacy.as_object_mut().unwrap().remove("oldPath");
            legacy.as_object_mut().unwrap().remove("oldPathUnknown");
            let legacy: ReviewNote = serde_json::from_value(legacy).unwrap();
            assert!(legacy.valid());
            assert_eq!(check(&legacy, &original), Err(Divergence::OtherVersion));
            let unknown = capture(&diff(None), &legacy.path, (row, row), "Vérifier", "n".into()).unwrap();
            assert!(unknown.old_path_unknown && unknown.old_path.is_none());
            assert!(check(&unknown, &diff(None)).is_ok());
            assert_eq!(check(&unknown, &original), Err(Divergence::OtherVersion));
            let sent = sent::split_notes(&note_block(&unknown)).1;
            assert!(sent[0].old_path_unknown && sent[0].old_path.is_none());
            assert_eq!(sent[0].full_path(), unknown.display_path());
        }
        for invalid in [".env", ".git/config", "../privé", "tarifs printemps.py", ".orcharness-attachments/lot/image.png", "/local/fichier"] {
            assert!(capture(&diff(Some(invalid)), "tarifs printemps.py", (0, 0), "Vérifier", "n".into()).is_err());
        }
    }

    #[test]
    fn ancrage_aux_bornes_et_au_contenu() {
        let v1 = changes(added(8, &["un", "deux", "trois"]), HEAD);
        let note = capture(&v1, "src/a.rs", (2, 0), "  Vérifie  ", "n1".into()).unwrap();
        assert_eq!((note.side, note.first_line, note.last_line), (NoteSide::After, 8, 10));
        assert_eq!((note.excerpt.as_str(), note.comment.as_str()), ("un\ndeux\ntrois", "Vérifie"));
        assert!(note.valid());
        assert_eq!(check(&note, &v1), Ok(()));
        // Même contenu, autre point : divergence de version, le rattachement retrouve la plage.
        let moved = "2222222ccccccccccccccccccccccccccccccccc";
        let mut v2 = changes(added(8, &["un", "deux", "trois"]), moved);
        assert_eq!(check(&note, &v2), Err(Divergence::OtherVersion));
        assert_eq!(relocate(&note, &v2), Ok((8, 10)));
        // Déplacées de deux lignes : retrouvées par leur contenu.
        v2.files[0].lines = added(10, &["avant", "deux", "un", "deux", "trois"]);
        assert_eq!(relocate(&note, &v2), Ok((12, 14)));
        v2.files[0].lines = added(1, &["un", "deux", "trois", "un", "deux", "trois"]);
        assert_eq!(relocate(&note, &v2), Err(ExcerptRefusal::Ambiguous));
        v2.files[0].lines = added(1, &["autre"]);
        assert_eq!(relocate(&note, &v2), Err(ExcerptRefusal::Missing));
        let mut gone = v1.clone();
        gone.files.clear();
        assert_eq!(check(&note, &gone), Err(Divergence::NoFile));
        assert_eq!(relocate(&note, &gone), Err(ExcerptRefusal::Missing));
        let mut other = v1.clone();
        other.repo = "/ailleurs".into();
        assert_eq!(check(&note, &other), Err(Divergence::OtherRepo));
        let mut content = v1.clone();
        content.files[0].lines[1].text = "DEUX".into();
        assert_eq!(check(&note, &content), Err(Divergence::Content));
    }

    #[test]
    fn capture_refusee_sans_bornes_binaire_ou_vide() {
        let mut no_point = changes(added(1, &["x"]), HEAD);
        no_point.checkpoint = None;
        assert_eq!(capture(&no_point, "src/a.rs", (0, 0), "c", "n".into()), Err(ExcerptRefusal::NoSessionBounds));
        let mut binary = changes(added(1, &["x"]), HEAD);
        binary.files[0].binary = true;
        assert_eq!(capture(&binary, "src/a.rs", (0, 0), "c", "n".into()), Err(ExcerptRefusal::NotText));
        let ok = changes(added(1, &["x"]), HEAD);
        assert_eq!(capture(&ok, "src/a.rs", (0, 0), " \n", "n".into()), Err(ExcerptRefusal::Empty));
        assert_eq!(capture(&ok, "src/b.rs", (0, 0), "c", "n".into()), Err(ExcerptRefusal::Missing));
        let secret = changes(added(1, &["TOKEN=abcdefgh123"]), HEAD);
        let note = capture(&secret, "src/a.rs", (0, 0), "c", "n".into()).unwrap();
        assert_eq!((note.excerpt.as_str(), note.masked), ("TOKEN=***", 1), "masqué avant toute écriture");
        assert_eq!(check(&note, &secret), Ok(()), "le contrôle compare le texte masqué");
    }

    #[test]
    fn citation_masquee_et_reconnue_uniquement_sous_sa_forme_exacte() {
        let data = changes(added(8, &["TOKEN=abcdefgh123", "ligne 9"]), HEAD);
        let mut anchor = shown::Anchor::of_session(&data).unwrap();
        for compared in [shown::Compared::Turn { turn: 8 }, shown::Compared::Session] {
            if compared == shown::Compared::Session {
                anchor.head.clear();
            }
            anchor.compared = compared;
            let capture = |path, text| shown::capture_shown(&anchor, path, None, &data.files[0].lines, (0, 1), text, "n1".into());
            assert_eq!(capture("../f.rs", None), Err(ExcerptRefusal::Missing));
            let quote = capture("src/f.rs", None).unwrap();
            let comment = capture("src/f.rs", Some("Question")).unwrap();
            assert!(quote.valid() && quote.masked > 0);
            assert!(!ReviewNote { comment: "non vide".into(), ..quote.clone() }.valid());
            assert!(!ReviewNote { comment: String::new(), ..comment.clone() }.valid());
            let block = note_block(&quote);
            assert!(!block.contains("abcdefgh123"));
            let message = format!("Compare\n\n{block}\n\n{}", note_block(&comment));
            let (text, pieces) = sent::split_notes(&message);
            assert_eq!(text, "Compare");
            assert_eq!(pieces.len(), 2);
            assert_eq!(pieces[0].compared, anchor.compared);
            assert_eq!(pieces[0].excerpt, quote.excerpt);
            assert_eq!((pieces[0].comment.as_str(), pieces[1].comment.as_str()), ("", "Question"));
            for bad in [format!("{block}\ntexte ajouté"), block.replace(QUOTE_HEADER, "Review note on ")] {
                assert_eq!(sent::split_notes(&bad), (bad, vec![]));
            }
        }
    }

    #[test]
    fn bloc_envoye_stable_et_libelles_fr_en() {
        let note = capture(&changes(added(8, &["a ``` b"]), HEAD), "src/a.rs", (0, 0), "Corrige", "n1".into()).unwrap();
        let block = "Review note on src/a.rs, line 8 (after side of the session diff 0000000aaa..1111111bbb):\n````\na ``` b\n````\nCorrige";
        assert_eq!(note_block(&note), block);
        with_language(Language::French, || {
            assert_eq!(note_block(&note), block, "le bloc envoyé ne dépend pas de la langue");
            assert_eq!(note.range_label(), "ligne 8 (après)");
            assert_eq!(Divergence::OtherVersion.message(), "Le diff de la session a changé depuis cette note. Rattache-la au nouveau diff ou retire-la.");
        });
        assert_eq!(range_label(20, 22, NoteSide::Before), "lines 20–22 (before)");
        assert_eq!(Divergence::Content.message(), "These lines changed since this note. Reattach it or remove it.");
    }
}
