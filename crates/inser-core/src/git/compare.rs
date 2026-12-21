//! Comparaison de deux révisions, en lecture seule (US09, FR-009).
//!
//! Les bornes demandées (nom de branche, `HEAD`, identifiant abrégé) sont d'abord résolues en
//! identifiants complets : la comparaison porte ensuite sur des objets immuables, même si la
//! branche avance pendant la lecture. Rien ici n'écrit dans le dépôt : `diff`, `rev-parse`,
//! `merge-base`, `ls-files` et `status` (sans verrou optionnel) seulement.
//!
//! Les noms de fichiers viennent de `--raw -z` (aucun échappement, retours à la ligne compris) ;
//! les lignes viennent du patch de la même portée, associé fichier par fichier dans l'ordre de
//! git. Si les deux ne concordent pas, les lignes sont déclarées non attribuables plutôt que
//! rattachées au mauvais fichier.
//!
//! [`Generations`] écarte une réponse portant une ancienne sélection : l'appelant ouvre une
//! génération par demande et n'applique que la réponse de la dernière.

use std::collections::HashMap;
use std::hash::Hash;
use std::path::Path;

use serde::Serialize;

use super::porcelain::EntryKind;
use super::{fingerprint, request, run, run_ok};
use crate::backend::{BackendError, Result};
use crate::backend::Backend;
use crate::tr_format;

/// Fichiers listés au plus par partie ; au-delà, ils sont comptés dans `files_omitted`.
pub const MAX_FILES: usize = 2_000;
/// Lignes gardées au plus par fichier.
pub const MAX_FILE_LINES: usize = 5_000;
/// Lignes gardées au plus pour toute la comparaison.
pub const MAX_TOTAL_LINES: usize = 60_000;

/// Ce qu'on compare, tel que demandé (avant résolution).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Scope {
    /// `base` → `head` : deux points de tour, ou un commit explicite et la tête choisie.
    Commits { base: String, head: String },
    /// Depuis l'ancêtre commun de `reference` et `head`, jusqu'à `head`.
    Branch { reference: String, head: String },
    /// HEAD → index (indexé), index → copie de travail (modifié), fichiers non suivis.
    Local,
}

/// Une borne retenue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bound {
    /// Ce qui a été demandé (`main`, `HEAD`, un identifiant) ou la nature de la borne.
    pub label: String,
    /// L'identifiant complet résolu ; `None` : index, copie de travail ou dépôt sans commit.
    pub oid: Option<String>,
    /// Pour l'ancêtre commun d'une branche : l'identifiant résolu de la branche de référence.
    pub ancestor_of: Option<String>,
}

/// La partie d'où vient un fichier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Part {
    Commits,
    /// HEAD → index.
    Staged,
    /// Index → copie de travail.
    Unstaged,
    Untracked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", content = "similarity", rename_all = "camelCase")]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    /// Similarité en pour cent.
    Renamed(u8),
    Copied(u8),
    TypeChanged,
    Unmerged,
    Untracked,
}

/// Une ligne : numéro avant, après, les deux (contexte) ou un seul (retirée, ajoutée).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ComparedLine {
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// Pourquoi des lignes manquent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Omitted {
    /// Le fichier dépasse [`MAX_FILE_LINES`].
    FileLimit,
    /// La comparaison dépasse [`MAX_TOTAL_LINES`].
    TotalLimit,
    /// Le patch ne correspond pas à la liste des fichiers.
    Unattributed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparedFile {
    pub part: Part,
    pub status: ChangeStatus,
    /// Chemin après, relatif au dépôt, séparé par `/`.
    pub path: String,
    /// Chemin avant un renommage ou une copie.
    pub old_path: Option<String>,
    pub binary: bool,
    pub lines: Vec<ComparedLine>,
    pub omitted: Option<Omitted>,
}

/// Les modifications locales présentes au moment de la lecture, hors des bornes comparées.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSummary {
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub conflicted: usize,
}

impl LocalSummary {
    pub fn is_empty(&self) -> bool {
        self.staged + self.unstaged + self.untracked + self.conflicted == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub repo: String,
    pub scope: Scope,
    /// La génération de la demande, rendue telle quelle.
    pub generation: u64,
    pub base: Bound,
    pub head: Bound,
    pub files: Vec<ComparedFile>,
    /// Fichiers non listés (au-delà de [`MAX_FILES`]).
    pub files_omitted: usize,
    pub local: LocalSummary,
    /// Empreinte de l'état local lu (portée locale seulement).
    pub worktree_stamp: Option<u64>,
}

/// Une génération par clé (session, dépôt) : seule la dernière demande est appliquée.
#[derive(Debug)]
pub struct Generations<K> {
    next: u64,
    current: HashMap<K, u64>,
}

impl<K> Default for Generations<K> {
    fn default() -> Self {
        Self { next: 0, current: HashMap::new() }
    }
}

impl<K: Eq + Hash> Generations<K> {
    /// Ouvre une demande ; les générations ne reviennent jamais, même après `forget`.
    pub fn begin(&mut self, key: K) -> u64 {
        self.next += 1;
        self.current.insert(key, self.next);
        self.next
    }

    /// La réponse de `generation` porte-t-elle encore la dernière demande de `key` ?
    pub fn is_current(&self, key: &K, generation: u64) -> bool {
        self.current.get(key) == Some(&generation)
    }

    /// Toute réponse en vol pour `key` sera écartée.
    pub fn forget(&mut self, key: &K) {
        self.current.remove(key);
    }

    pub fn clear(&mut self) {
        self.current.clear();
    }
}

fn invalid_revision(rev: &str) -> BackendError {
    BackendError::Other(tr_format!("Invalid revision: {}", "Révision invalide : {}", rev.escape_debug()))
}

/// Une révision n'est jamais une option ni un texte multiligne.
fn checked(rev: &str) -> Result<&str> {
    let rev = rev.trim();
    if rev.is_empty() || rev.starts_with('-') || rev.len() > 256 || rev.chars().any(|c| c.is_control()) {
        return Err(invalid_revision(rev));
    }
    Ok(rev)
}

#[derive(Clone, Copy)]
struct Site<'a> {
    root: &'a Path,
    history: Option<&'a Path>,
}

impl Site<'_> {
    fn command(self, args: &[&str]) -> crate::backend::ExecRequest {
        let mut cmd = request(self.root, &[]);
        if let Some(history) = self.history {
            cmd.args.push(format!("--git-dir={}", history.display()));
            cmd.args.push(format!("--work-tree={}", self.root.display()));
        }
        cmd.args.extend(args.iter().map(|s| s.to_string()));
        cmd
    }
}

pub async fn resolve(backend: &dyn Backend, repo: &Path, rev: &str) -> Result<String> {
    resolve_at(backend, Site { root: repo, history: None }, rev).await
}

pub async fn compare(backend: &dyn Backend, repo: &Path, scope: &Scope, generation: u64) -> Result<Comparison> {
    compare_at(backend, Site { root: repo, history: None }, scope, generation).await
}

/// Un dossier simple n'a pas de .git. Seul le répertoire d'historique annoncé par le
/// journal de la tâche est admissible, sous le profil local qui a fourni ce journal.
pub async fn compare_folder(
    repo: &Path, profile: &Path, history: &Path, scope: &Scope, generation: u64,
) -> Result<Comparison> {
    let bad = || BackendError::Other(crate::i18n::tr(
        "The session history is outside this profile or unavailable.",
        "L’historique de la session est hors du profil actif ou indisponible.",
    ).into());
    let roots = profile.join("repos");
    let tag = history.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("folder-")).ok_or_else(bad)?;
    if !profile.is_absolute() || !repo.is_absolute() || history.parent() != Some(roots.as_path()) ||
        tag.len() != 16 || !tag.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad());
    }
    for p in [roots.as_path(), history] {
        let meta = tokio::fs::symlink_metadata(p).await.map_err(|_| bad())?;
        if !meta.file_type().is_dir() {
            return Err(bad());
        }
    }
    let location = Site { root: repo, history: Some(history) };
    compare_at(&crate::backend::local::LocalBackend, location, scope, generation).await
}

/// Identifiant complet du commit désigné par `rev`.
async fn resolve_at(backend: &dyn Backend, repo: Site<'_>, rev: &str) -> Result<String> {
    let rev = checked(rev)?;
    let spec = format!("{rev}^{{commit}}");
    let output = run(backend, repo.command(&["rev-parse", "--verify", "--quiet", &spec])).await?;
    let oid = output.stdout_text().trim().to_string();
    if !output.success() || (!matches!(oid.len(), 40 | 64) || !super::is_oid(&oid)) {
        return Err(BackendError::Other(tr_format!("Revision not found: {}", "Révision introuvable : {}", rev.escape_debug())));
    }
    Ok(oid)
}

async fn merge_base(backend: &dyn Backend, repo: Site<'_>, a: &str, b: &str) -> Result<String> {
    let output = run(backend, repo.command(&["merge-base", a, b])).await?;
    let oid = output.stdout_text().trim().to_string();
    if !output.success() || (!matches!(oid.len(), 40 | 64) || !super::is_oid(&oid)) {
        return Err(BackendError::Other(tr_format!(
            "No common ancestor between {} and {}",
            "Aucun ancêtre commun entre {} et {}",
            short(a),
            short(b)
        )));
    }
    Ok(oid)
}

fn short(oid: &str) -> &str {
    &oid[..oid.len().min(12)]
}

/// Compare `scope` dans `repo`. `generation` est rendue telle quelle.
async fn compare_at(backend: &dyn Backend, repo: Site<'_>, scope: &Scope, generation: u64) -> Result<Comparison> {
    // Un dossier de session sans .git peut vivre sous un dépôt indépendant. Git remonte
    // normalement les parents. Ne jamais présenter le diff du parent comme celui de la session.
    let prefix = run_ok(backend, repo.command(&["rev-parse", "--show-prefix"])).await?;
    if !matches!(prefix.stdout.as_slice(), b"\n" | b"\r\n" | b"") {
        return Err(BackendError::Other(crate::i18n::tr(
            "The session folder is not the Git root.", "Le dossier de session n’est pas la racine Git.",
        ).into()));
    }
    let mut budget = Budget::new(MAX_TOTAL_LINES);
    let (base, head, files, files_omitted, worktree_stamp) = match scope {
        Scope::Commits { base, head } => {
            let from = resolve_at(backend, repo, base).await?;
            let to = resolve_at(backend, repo, head).await?;
            let (files, omitted, _) = diff_part(backend, repo, &[&from, &to], Part::Commits, &mut budget).await?;
            (bound(base, Some(from)), bound(head, Some(to)), files, omitted, None)
        }
        Scope::Branch { reference, head } => {
            let reference_oid = resolve_at(backend, repo, reference).await?;
            let to = resolve_at(backend, repo, head).await?;
            let from = merge_base(backend, repo, &reference_oid, &to).await?;
            let (files, omitted, _) = diff_part(backend, repo, &[&from, &to], Part::Commits, &mut budget).await?;
            let base = Bound { label: reference.trim().to_string(), oid: Some(from), ancestor_of: Some(reference_oid) };
            (base, bound(head, Some(to)), files, omitted, None)
        }
        Scope::Local => {
            let head_oid = match resolve_at(backend, repo, "HEAD").await {
                Ok(oid) => Some(oid),
                // Avant le premier commit, l'index se compare à l'arbre vide.
                Err(_) if !run(backend, repo.command(&["rev-parse", "--verify", "-q", "HEAD"])).await?.success() => None,
                Err(e) => return Err(e),
            };
            let mut staged_range = vec!["--cached"];
            if let Some(head) = head_oid.as_deref() {
                staged_range.push(head);
            }
            let (mut files, mut omitted, staged) = diff_part(backend, repo, &staged_range, Part::Staged, &mut budget).await?;
            let (unstaged_files, unstaged_omitted, unstaged) = diff_part(backend, repo, &[], Part::Unstaged, &mut budget).await?;
            files.extend(unstaged_files);
            omitted += unstaged_omitted;
            let listing = run_ok(backend, repo.command(&["ls-files", "--others", "--exclude-standard", "-z"])).await?;
            let mut untracked: Vec<&[u8]> = listing.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()).collect();
            untracked.sort();
            omitted += untracked.len().saturating_sub(MAX_FILES);
            files.extend(untracked.iter().take(MAX_FILES).map(|path| ComparedFile {
                part: Part::Untracked,
                status: ChangeStatus::Untracked,
                path: String::from_utf8_lossy(path).into_owned(),
                old_path: None,
                binary: false,
                lines: Vec::new(),
                omitted: None,
            }));
            if files.len() > MAX_FILES {
                omitted += files.len() - MAX_FILES;
                files.truncate(MAX_FILES);
            }
            let mut seen = staged;
            seen.extend_from_slice(&unstaged);
            seen.extend_from_slice(&listing.stdout);
            let base = Bound { label: "HEAD".into(), oid: head_oid, ancestor_of: None };
            let head = Bound { label: crate::i18n::tr("working tree", "copie de travail").to_string(), oid: None, ancestor_of: None };
            (base, head, files, omitted, Some(fingerprint(&seen)))
        }
    };
    let local = local_summary(backend, repo).await?;
    Ok(Comparison {
        repo: repo.root.to_string_lossy().into_owned(),
        scope: scope.clone(),
        generation,
        base,
        head,
        files,
        files_omitted,
        local,
        worktree_stamp,
    })
}

fn bound(label: &str, oid: Option<String>) -> Bound {
    Bound { label: label.trim().to_string(), oid, ancestor_of: None }
}

async fn local_summary(backend: &dyn Backend, repo: Site<'_>) -> Result<LocalSummary> {
    let command = repo.command(&["status", "--porcelain=v2", "-z", "--untracked-files=all"]);
    let output = run_ok(backend, command).await?;
    let current = super::porcelain::parse(&output.stdout).map_err(|e| BackendError::Other(e.0))?;
    let mut summary = LocalSummary::default();
    for entry in &current.entries {
        match entry.kind {
            EntryKind::Untracked => summary.untracked += 1,
            EntryKind::Unmerged => summary.conflicted += 1,
            EntryKind::Ignored => {}
            EntryKind::Changed | EntryKind::Renamed | EntryKind::Copied => {
                summary.staged += usize::from(entry.index != '.');
                summary.unstaged += usize::from(entry.worktree != '.');
            }
        }
    }
    Ok(summary)
}

const DIFF_OPTIONS: [&str; 6] = ["--no-color", "--no-ext-diff", "--no-textconv", "--find-renames", "--ignore-submodules=none", "--diff-algorithm=myers"];

/// Les fichiers d'une partie : liste `--raw -z`, puis lignes du patch. Rend aussi les octets
/// lus (empreinte de l'état local).
async fn diff_part(backend: &dyn Backend, repo: Site<'_>, range: &[&str], part: Part, budget: &mut Budget) -> Result<(Vec<ComparedFile>, usize, Vec<u8>)> {
    // La liste et le contenu doivent provenir de la même commande. Sur l’index ou le
    // dossier, deux lectures successives pourraient attribuer des lignes à un autre chemin.
    let mut args = vec!["diff"];
    args.extend(DIFF_OPTIONS);
    args.extend(["--no-abbrev", "--patch-with-raw", "-z", "-U3"]);
    args.extend(range);
    args.push("--");
    let bytes = run_ok(backend, repo.command(&args)).await?.stdout;
    if bytes.is_empty() {
        return Ok((Vec::new(), 0, bytes));
    }
    let split = bytes.windows(2).position(|w| w == [0, 0]).ok_or_else(malformed)?;
    let mut entries = parse_raw(&bytes[..=split], part)?;
    let omitted = entries.len().saturating_sub(MAX_FILES);
    attach_patches(&mut entries, &bytes[split + 2..], budget);
    entries.truncate(MAX_FILES);
    Ok((entries, omitted, bytes))
}

fn malformed() -> BackendError {
    BackendError::Other(tr_format!("Unexpected git diff output", "Sortie de git diff inattendue"))
}

/// `:<mode> <mode> <oid> <oid> <status>\0<path>\0[<path>\0]`, dans l'ordre de git.
fn parse_raw(stdout: &[u8], part: Part) -> Result<Vec<ComparedFile>> {
    let mut fields = stdout.split(|b| *b == 0).peekable();
    let mut files = Vec::new();
    while let Some(meta) = fields.next() {
        if meta.is_empty() && fields.peek().is_none() {
            break;
        }
        let meta = std::str::from_utf8(meta).map_err(|_| malformed())?;
        let code = meta.strip_prefix(':').and_then(|m| m.split(' ').nth(4)).ok_or_else(malformed)?;
        let score = || code.get(1..).and_then(|s| s.parse::<u8>().ok()).unwrap_or(0);
        let status = match code.chars().next() {
            Some('A') => ChangeStatus::Added,
            Some('M') => ChangeStatus::Modified,
            Some('D') => ChangeStatus::Deleted,
            Some('R') => ChangeStatus::Renamed(score()),
            Some('C') => ChangeStatus::Copied(score()),
            Some('T') => ChangeStatus::TypeChanged,
            Some('U') => ChangeStatus::Unmerged,
            _ => return Err(malformed()),
        };
        let mut path = || fields.next().map(|p| String::from_utf8_lossy(p).into_owned()).ok_or_else(malformed);
        let first = path()?;
        let (old_path, path) = match status {
            ChangeStatus::Renamed(_) | ChangeStatus::Copied(_) => (Some(first), path()?),
            _ => (None, first),
        };
        files.push(ComparedFile { part, status, path, old_path, binary: false, lines: Vec::new(), omitted: None });
    }
    Ok(files)
}

/// Lignes encore permises.
#[derive(Debug, Clone, Copy)]
struct Budget {
    left: usize,
}

impl Budget {
    fn new(total: usize) -> Self {
        Self { left: total }
    }
}

/// Un patch par `diff --git` ; un conflit n'en a pas.
fn attach_patches(files: &mut [ComparedFile], patch: &[u8], budget: &mut Budget) {
    let patches = split_patches(patch);
    let expected: Vec<usize> = (0..files.len()).filter(|&i| files[i].status != ChangeStatus::Unmerged).collect();
    if patches.len() != expected.len() {
        for &i in &expected {
            files[i].omitted = Some(Omitted::Unattributed);
        }
        return;
    }
    for (&i, body) in expected.iter().zip(patches).take_while(|(i, _)| **i < MAX_FILES) {
        let parsed = parse_patch(&body, budget.left.min(MAX_FILE_LINES));
        budget.left -= parsed.lines.len();
        let file = &mut files[i];
        file.binary = parsed.binary;
        file.lines = parsed.lines;
        if parsed.cut {
            file.omitted = Some(if budget.left == 0 { Omitted::TotalLimit } else { Omitted::FileLimit });
        }
    }
}

/// Les patchs successifs : chaque ligne `diff --git ` en ouvre un. Une autre ligne `diff `
/// hors d'un hunk (diff combiné) n'appartient à aucun.
fn split_patches(patch: &[u8]) -> Vec<Vec<&[u8]>> {
    let mut patches: Vec<Vec<&[u8]>> = Vec::new();
    let mut lines = patch.split(|b| *b == b'\n').peekable();
    let mut hunk = Hunk::default();
    let mut open = false;
    while let Some(line) = lines.next() {
        if line.is_empty() && lines.peek().is_none() {
            break;
        }
        if hunk.active() && matches!(line.first(), None | Some(b' ' | b'-' | b'+' | b'\\')) {
            hunk.consume(line);
            if open {
                patches.last_mut().expect("patch ouvert").push(line);
            }
            continue;
        }
        hunk = Hunk::default();
        if line.starts_with(b"diff --git ") {
            patches.push(Vec::new());
            open = true;
            continue;
        }
        if line.starts_with(b"diff ") {
            open = false;
            continue;
        }
        if let Some(h) = Hunk::parse(line) {
            hunk = h;
        }
        if open {
            patches.last_mut().expect("patch ouvert").push(line);
        }
    }
    patches
}

/// Ce qu'il reste d'un hunk : lignes avant et après encore attendues.
#[derive(Debug, Default, Clone, Copy)]
struct Hunk {
    old: u32,
    new: u32,
    old_left: u32,
    new_left: u32,
}

impl Hunk {
    /// `@@ -a[,b] +c[,d] @@…`
    fn parse(line: &[u8]) -> Option<Hunk> {
        let text = std::str::from_utf8(line.strip_prefix(b"@@ -")?).ok()?;
        let (ranges, _) = text.split_once(" @@")?;
        let (old, new) = ranges.split_once(" +")?;
        let range = |r: &str| -> Option<(u32, u32)> {
            match r.split_once(',') {
                Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
                None => Some((r.parse().ok()?, 1)),
            }
        };
        let ((old, old_left), (new, new_left)) = (range(old)?, range(new)?);
        // Un côté vide commence « après » la ligne 0 : la première ligne est la 1.
        Some(Hunk { old: if old_left == 0 { old + 1 } else { old }, new: if new_left == 0 { new + 1 } else { new }, old_left, new_left })
    }

    fn active(&self) -> bool {
        self.old_left > 0 || self.new_left > 0
    }

    /// Avance d'une ligne ; rend la ligne numérotée, sauf repère `\ No newline`.
    fn consume(&mut self, line: &[u8]) -> Option<ComparedLine> {
        let (marker, rest) = line.split_first().map_or((b' ', &[][..]), |(m, r)| (*m, r));
        let text = || String::from_utf8_lossy(rest).into_owned();
        let row = match marker {
            b'-' if self.old_left > 0 => {
                self.old_left -= 1;
                self.old += 1;
                ComparedLine { old: Some(self.old - 1), new: None, text: text() }
            }
            b'+' if self.new_left > 0 => {
                self.new_left -= 1;
                self.new += 1;
                ComparedLine { old: None, new: Some(self.new - 1), text: text() }
            }
            b' ' if self.old_left > 0 && self.new_left > 0 => {
                self.old_left -= 1;
                self.new_left -= 1;
                self.old += 1;
                self.new += 1;
                ComparedLine { old: Some(self.old - 1), new: Some(self.new - 1), text: text() }
            }
            b'\\' => return None,
            // Patch incohérent : le hunk se ferme plutôt que de décaler les numéros.
            _ => {
                *self = Hunk::default();
                return None;
            }
        };
        Some(row)
    }
}

struct Parsed {
    binary: bool,
    lines: Vec<ComparedLine>,
    cut: bool,
}

/// Les lignes d'un patch (en-tête ignoré : les chemins viennent de `--raw -z`).
fn parse_patch(body: &[&[u8]], limit: usize) -> Parsed {
    let mut parsed = Parsed { binary: false, lines: Vec::new(), cut: false };
    let mut hunk = Hunk::default();
    for line in body {
        if hunk.active() {
            if let Some(row) = hunk.consume(line) {
                if parsed.lines.len() < limit {
                    parsed.lines.push(row);
                } else {
                    parsed.cut = true;
                }
            }
            continue;
        }
        if let Some(h) = Hunk::parse(line) {
            hunk = h;
        } else if line.starts_with(b"Binary files ") || line.starts_with(b"GIT binary patch") {
            parsed.binary = true;
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::local::LocalBackend;
    use std::fs;

    fn lines(file: &ComparedFile) -> Vec<(Option<u32>, Option<u32>, &str)> {
        file.lines.iter().map(|l| (l.old, l.new, l.text.as_str())).collect()
    }

    #[test]
    fn hunks_et_numeros() {
        let patch = b"diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@ fn\n un\n--- deux\n+++ DEUX\n trois\n\\ No newline at end of file\n@@ -10 +10,0 @@\n-dix\ndiff --git a/y b/y\nBinary files a/y and b/y differ\n";
        let mut files = vec![
            ComparedFile { part: Part::Commits, status: ChangeStatus::Modified, path: "x".into(), old_path: None, binary: false, lines: vec![], omitted: None },
            ComparedFile { part: Part::Commits, status: ChangeStatus::Modified, path: "y".into(), old_path: None, binary: false, lines: vec![], omitted: None },
        ];
        attach_patches(&mut files, patch, &mut Budget::new(100));
        // Une ligne « --- deux » d'un hunk est une ligne retirée, pas un en-tête.
        assert_eq!(lines(&files[0]), [
            (Some(1), Some(1), "un"),
            (Some(2), None, "-- deux"),
            (None, Some(2), "++ DEUX"),
            (Some(3), Some(3), "trois"),
            (Some(10), None, "dix"),
        ]);
        assert!(files[1].binary && files[1].lines.is_empty() && files[1].omitted.is_none());
    }

    #[test]
    fn patch_non_attribuable_et_limites() {
        let one = b"diff --git a/x b/x\n@@ -0,0 +1,3 @@\n+a\n+b\n+c\n";
        let file = |p: &str| ComparedFile { part: Part::Commits, status: ChangeStatus::Added, path: p.into(), old_path: None, binary: false, lines: vec![], omitted: None };
        // Deux fichiers listés, un seul patch : aucune ligne n'est attribuée au hasard.
        let mut files = vec![file("x"), file("y")];
        attach_patches(&mut files, one, &mut Budget::new(100));
        assert!(files.iter().all(|f| f.lines.is_empty() && f.omitted == Some(Omitted::Unattributed)));
        // Limite totale : les lignes lues restent, la coupe est nommée.
        let mut files = vec![file("x")];
        attach_patches(&mut files, one, &mut Budget::new(2));
        assert_eq!(lines(&files[0]), [(None, Some(1), "a"), (None, Some(2), "b")]);
        assert_eq!(files[0].omitted, Some(Omitted::TotalLimit));
    }

    #[test]
    fn liste_raw_avec_noms_inhabituels() {
        let z = "0".repeat(40);
        let raw = format!(":100644 100644 {z} {z} R087\0ancien nom.txt\0nouveau\nnom.txt\0:100644 000000 {z} {z} D\0parti.txt\0:000000 100644 {z} {z} A\0-tiret.txt\0");
        let files = parse_raw(raw.as_bytes(), Part::Commits).unwrap();
        let summary: Vec<(ChangeStatus, Option<&str>, &str)> = files.iter().map(|f| (f.status, f.old_path.as_deref(), f.path.as_str())).collect();
        assert_eq!(summary, [
            (ChangeStatus::Renamed(87), Some("ancien nom.txt"), "nouveau\nnom.txt"),
            (ChangeStatus::Deleted, None, "parti.txt"),
            (ChangeStatus::Added, None, "-tiret.txt"),
        ]);
        assert!(parse_raw(b"n'importe quoi\0", Part::Commits).is_err());
    }

    #[test]
    fn revision_refusee_avant_git() {
        for rev in ["", "--output=/tmp/x", "a\nb", "  "] {
            assert!(checked(rev).is_err(), "{rev:?}");
        }
        assert_eq!(checked(" main ").unwrap(), "main");
    }

    #[test]
    fn seule_la_derniere_generation_compte() {
        let mut g = Generations::default();
        let first = g.begin(("tâche", "/r"));
        let second = g.begin(("tâche", "/r"));
        let other = g.begin(("autre", "/r"));
        // La première réponse arrive en dernier : écartée, même chemin, même dépôt.
        assert!(!g.is_current(&("tâche", "/r"), first));
        assert!(g.is_current(&("tâche", "/r"), second));
        assert!(g.is_current(&("autre", "/r"), other));
        g.forget(&("tâche", "/r"));
        assert!(!g.is_current(&("tâche", "/r"), second));
        // Une nouvelle demande après oubli ne réutilise jamais une ancienne génération.
        assert!(g.begin(("tâche", "/r")) > other);
    }

    async fn git_available() -> bool {
        let dir = tempfile::tempdir().unwrap();
        LocalBackend.exec(&crate::backend::ExecRequest::new("git", dir.path()).args(["--version"]), Default::default()).await.is_ok()
    }

    async fn git(repo: &Path, args: &[&str]) -> String {
        let mut full = vec!["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"];
        full.extend_from_slice(args);
        run_ok(&LocalBackend, request(repo, &full)).await.unwrap().stdout_text().trim().to_string()
    }

    fn find<'a>(c: &'a Comparison, part: Part, path: &str) -> &'a ComparedFile {
        c.files.iter().find(|f| f.part == part && f.path == path).unwrap_or_else(|| panic!("{path} absent de {:?}", c.files))
    }

    #[tokio::test]
    async fn historique_de_dossier_simple_borne_au_profil() {
        let profile = tempfile::tempdir().unwrap();
        let working = profile.path().join("session");
        let private = profile.path().join("repos/folder-0123456789abcdef");
        fs::create_dir(&working).unwrap();
        fs::create_dir_all(&private).unwrap();
        git(&private, &["init", "--bare", "-q"]).await;
        fs::write(working.join("ligne.txt"), "sélection").unwrap();
        let got = compare_folder(&working, profile.path(), &private, &Scope::Local, 9).await.unwrap();
        assert_eq!(got.files[0].path, "ligne.txt");
        assert!(!working.join(".git").exists());
        assert!(compare_folder(&working, &working, &private, &Scope::Local, 10).await.is_err());
        #[cfg(unix)]
        {
            let other = profile.path().join("repos/folder-1111111111111111");
            std::os::unix::fs::symlink(&private, &other).unwrap();
            assert!(compare_folder(&working, profile.path(), &other, &Scope::Local, 11).await.is_err());
        }
    }

    #[tokio::test]
    async fn refus_du_depot_parent_comme_dossier_de_session() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q"]).await;
        let child = root.path().join("session");
        fs::create_dir(&child).unwrap();
        fs::write(root.path().join("en-dehors.txt"), "hors session").unwrap();
        assert!(compare(&LocalBackend, &child, &Scope::Local, 23).await.is_err());
        let local = compare(&LocalBackend, root.path(), &Scope::Local, 24).await.unwrap();
        assert!(local.base.oid.is_none());
        assert_eq!(local.files[0].path, "en-dehors.txt");
    }

    /// Recette US09 : une base, deux commits divergents, un renommage, une suppression,
    /// un binaire et des modifications locales ; chaque portée garde ses lignes et ses bornes.
    #[tokio::test]
    async fn portees_sur_un_vrai_depot() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("dépôt");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]).await;
        fs::write(repo.join("garde.txt"), "a\nb\nc\nd\n").unwrap();
        fs::write(repo.join("ancien nom.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n").unwrap();
        fs::write(repo.join("parti.txt"), "x\ny\n").unwrap();
        fs::write(repo.join("logo.bin"), b"\x00\x01png").unwrap();
        git(&repo, &["add", "-A"]).await;
        git(&repo, &["commit", "-qm", "base"]).await;
        let base = git(&repo, &["rev-parse", "HEAD"]).await;
        // Branche divergente.
        git(&repo, &["checkout", "-qb", "autre"]).await;
        fs::write(repo.join("garde.txt"), "a\nb\nc\nd\ne\n").unwrap();
        git(&repo, &["commit", "-qam", "autre"]).await;
        let autre = git(&repo, &["rev-parse", "HEAD"]).await;
        git(&repo, &["checkout", "-q", "main"]).await;
        // Second commit de main : renommage avec un nom inhabituel, suppression, binaire.
        let unusual = if cfg!(windows) { "nouveau nom [1].txt" } else { "nouveau\nnom [1].txt" };
        git(&repo, &["mv", "ancien nom.txt", unusual]).await;
        fs::write(repo.join(unusual), "1\n2\n3\n4\n5\n6\n7\nhuit\n").unwrap();
        git(&repo, &["rm", "-q", "parti.txt"]).await;
        fs::write(repo.join("logo.bin"), b"\x00\x02png").unwrap();
        fs::write(repo.join("garde.txt"), "a\nB\nc\nd\n").unwrap();
        git(&repo, &["add", "-A"]).await;
        git(&repo, &["commit", "-qm", "deux"]).await;
        let head = git(&repo, &["rev-parse", "HEAD"]).await;
        // Modifications locales : une indexée, une non indexée, un fichier non suivi.
        fs::write(repo.join("garde.txt"), "a\nB\nc\nD\n").unwrap();
        git(&repo, &["add", "garde.txt"]).await;
        fs::write(repo.join("garde.txt"), "a\nB\nC\nD\n").unwrap();
        fs::write(repo.join("brouillon.txt"), "neuf\n").unwrap();

        // Commit explicite → tête choisie.
        let scope = Scope::Commits { base: base[..10].to_string(), head: "HEAD".into() };
        let c = compare(&LocalBackend, &repo, &scope, 7).await.unwrap();
        assert_eq!(c.generation, 7);
        assert_eq!((c.base.oid.as_deref(), c.head.oid.as_deref()), (Some(base.as_str()), Some(head.as_str())));
        assert_eq!((c.base.label.as_str(), c.head.label.as_str()), (&base[..10], "HEAD"));
        let moved = find(&c, Part::Commits, unusual);
        assert!(matches!(moved.status, ChangeStatus::Renamed(_)));
        assert_eq!(moved.old_path.as_deref(), Some("ancien nom.txt"));
        assert_eq!(lines(moved), [(Some(5), Some(5), "5"), (Some(6), Some(6), "6"), (Some(7), Some(7), "7"), (Some(8), None, "8"), (None, Some(8), "huit")]);
        let gone = find(&c, Part::Commits, "parti.txt");
        assert_eq!((gone.status, lines(gone)), (ChangeStatus::Deleted, vec![(Some(1), None, "x"), (Some(2), None, "y")]));
        let logo = find(&c, Part::Commits, "logo.bin");
        assert!(logo.binary && logo.lines.is_empty() && logo.omitted.is_none());
        assert_eq!(lines(find(&c, Part::Commits, "garde.txt")), [(Some(1), Some(1), "a"), (Some(2), None, "b"), (None, Some(2), "B"), (Some(3), Some(3), "c"), (Some(4), Some(4), "d")]);
        // Les modifications locales restent hors des bornes, mais comptées.
        assert_eq!(c.local, LocalSummary { staged: 1, unstaged: 1, untracked: 1, conflicted: 0 });
        assert!(c.files.iter().all(|f| f.part == Part::Commits));

        // Branche de référence : depuis l'ancêtre commun, jamais les changements de l'autre branche.
        let c = compare(&LocalBackend, &repo, &Scope::Branch { reference: "autre".into(), head: "HEAD".into() }, 8).await.unwrap();
        assert_eq!((c.base.oid.as_deref(), c.base.ancestor_of.as_deref()), (Some(base.as_str()), Some(autre.as_str())));
        assert_eq!(c.base.label, "autre");
        assert!(lines(find(&c, Part::Commits, "garde.txt")).iter().all(|(_, _, t)| *t != "e"));

        // Inverse : la branche vue depuis main.
        let c = compare(&LocalBackend, &repo, &Scope::Branch { reference: "main".into(), head: "autre".into() }, 9).await.unwrap();
        assert_eq!(c.files.len(), 1);
        assert_eq!(lines(&c.files[0]).last(), Some(&(None, Some(5), "e")));

        // Local : indexé, modifié et non suivi, séparés ; base HEAD, empreinte de l'état lu.
        let c = compare(&LocalBackend, &repo, &Scope::Local, 10).await.unwrap();
        assert_eq!(c.base.oid.as_deref(), Some(head.as_str()));
        assert!(c.head.oid.is_none() && c.worktree_stamp.is_some());
        assert_eq!(lines(find(&c, Part::Staged, "garde.txt")), [(Some(1), Some(1), "a"), (Some(2), Some(2), "B"), (Some(3), Some(3), "c"), (Some(4), None, "d"), (None, Some(4), "D")]);
        assert_eq!(lines(find(&c, Part::Unstaged, "garde.txt")), [(Some(1), Some(1), "a"), (Some(2), Some(2), "B"), (Some(3), None, "c"), (None, Some(3), "C"), (Some(4), Some(4), "D")]);
        assert_eq!(find(&c, Part::Untracked, "brouillon.txt").status, ChangeStatus::Untracked);
        let stamp = c.worktree_stamp;
        fs::write(repo.join("garde.txt"), "a\nB\nC\nD\nE\n").unwrap();
        assert_ne!(compare(&LocalBackend, &repo, &Scope::Local, 11).await.unwrap().worktree_stamp, stamp);

        // Révision absente : refus explicite, aucune comparaison partielle silencieuse.
        let err = compare(&LocalBackend, &repo, &Scope::Commits { base: "0123456789abcdef".into(), head: "HEAD".into() }, 12).await.unwrap_err();
        assert!(err.to_string().contains("0123456789abcdef"), "{err}");
        // Lecture seule : l'index et la branche n'ont pas bougé.
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).await, head);
        assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]).await, "garde.txt");
    }

    /// Branches sans ancêtre commun : l'état est explicite.
    #[tokio::test]
    async fn sans_ancetre_commun() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().to_path_buf();
        git(&repo, &["init", "-q"]).await;
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(&repo, &["add", "-A"]).await;
        git(&repo, &["commit", "-qm", "a"]).await;
        git(&repo, &["checkout", "-q", "--orphan", "seule"]).await;
        git(&repo, &["commit", "-qm", "b"]).await;
        let err = compare(&LocalBackend, &repo, &Scope::Branch { reference: "main".into(), head: "HEAD".into() }, 1).await.unwrap_err();
        assert!(err.to_string().contains("common ancestor") || err.to_string().contains("ancêtre commun"), "{err}");
    }
}
