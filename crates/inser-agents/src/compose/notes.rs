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
//! Une fiche d'un `noteFormat` plus récent reste une pièce inconnue : gardée, jamais envoyée.

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use super::excerpts::{EXCERPT_MAX_BYTES, ExcerptRefusal, digest, prepare, valid_relative_path};
use crate::harness::{Changes, ChangesState, DiffKind, DiffLine, FileChange};
use crate::review::files::compare::session_bounds;
use crate::store::{AgentsStore, ChangesSlot, HarnessLink};

pub mod hidden;

/// Version des fiches de note.
pub const NOTE_FORMAT: u32 = 1;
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

/// Une note du brouillon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewNote {
    /// Identifiant unique dans le brouillon, partagé avec les extraits.
    pub id: String,
    pub note_format: u32,
    /// Racine du dépôt du diff de session.
    pub repo: String,
    /// Chemin relatif, après le changement.
    pub path: String,
    /// Chemin avant un renommage, s'il est connu.
    #[serde(default)]
    pub old_path: Option<String>,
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
}

impl ReviewNote {
    pub fn range_label(&self) -> String {
        range_label(self.first_line, self.last_line, self.side)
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
            && !self.comment.trim().is_empty()
            && valid_relative_path(&self.path)
            && self.old_path.as_deref().is_none_or(valid_relative_path)
            && !self.repo.is_empty()
            && !self.base.is_empty()
            && !self.head.is_empty()
    }
}

/// Le bloc envoyé pour une note : en-tête stable en anglais (fichier, plage, côté, bornes), les
/// lignes visées dans une clôture plus longue que toute suite d'accents graves, puis le commentaire.
pub fn note_block(n: &ReviewNote) -> String {
    let lines = if n.first_line == n.last_line { format!("line {}", n.first_line) } else { format!("lines {}-{}", n.first_line, n.last_line) };
    let short = |s: &str| s.chars().take(10).collect::<String>();
    let path = match &n.old_path {
        Some(old) if *old != n.path => format!("{old} → {}", n.path),
        _ => n.path.clone(),
    };
    let longest = n.excerpt.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!(
        "Review note on {path}, {lines} ({} side of the session diff {}..{}):\n{fence}\n{}\n{fence}\n{}",
        n.side.wire(),
        short(&n.base),
        short(&n.head),
        n.excerpt,
        n.comment.trim()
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
}

impl Divergence {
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
    if note.repo != changes.repo {
        return Err(Divergence::OtherRepo);
    }
    if bounds(changes).is_none_or(|(base, head)| base != note.base || head != note.head) {
        return Err(Divergence::OtherVersion);
    }
    let file = changes.files.iter().find(|f| f.path == note.path && !f.binary).ok_or(Divergence::NoFile)?;
    let lines = side_lines(file, note.side);
    match range_digest(&lines, note.first_line, note.last_line) {
        Some(d) if d == note.digest => Ok(()),
        _ if loaded_digest(&lines, note).is_some_and(|d| d == note.digest) => Ok(()),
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
    if !valid_relative_path(path) || changes.repo.is_empty() {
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
        note_format: NOTE_FORMAT,
        repo: changes.repo.clone(),
        path: path.to_string(),
        old_path: None,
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
        data.files.push(FileChange { path: "src/a.rs".into(), status: FileStatus::M, add: 3, del: 0, binary: false, lines });
        data
    }

    fn added(from: i64, texts: &[&str]) -> Vec<DiffLine> {
        texts.iter().enumerate().map(|(k, t)| DiffLine { kind: DiffKind::Add, a: None, b: Some(from + k as i64), text: (*t).into() }).collect()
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
