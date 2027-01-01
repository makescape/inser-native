//! DEV-INS-92 · Le commit, la branche et le push d'une session, faits par l'app avec `git`, dans le
//! dossier de la session : celui du projet ou une copie. Rien ici ne dépend du harness.
//!
//! - [`outline`] lit ce qui partirait, sans réseau ni écriture ; [`glance`] en donne le résumé que
//!   la fiche relit souvent.
//! - [`deliver`] exécute un accord ([`Order`]) : il relit d'abord le dossier et la branche
//!   distante. Si le dossier, son adresse de push, la branche, le dernier commit ou un fichier
//!   choisi a changé, il ne fait rien.
//! - Le commit ne prend que les fichiers choisis (`--only`) : ce que l'utilisateur avait indexé
//!   par ailleurs reste indexé. Hooks et signature gardent leurs réglages. Une phrase secrète
//!   demandée au terminal échoue tout de suite au lieu d'attendre.
//! - Le push désigne le commit et la branche (`<commit>:refs/heads/<branche>`), jamais
//!   `--force`, jamais la branche par défaut du dépôt distant.
//! - Une réponse perdue se relit : la tête locale après un commit, la branche distante après un
//!   push. Rejouer un accord ne refait donc jamais ce qui est déjà fait.

use std::collections::HashSet;
use std::time::SystemTime;

use super::porcelain::EntryKind;
use super::*;
use crate::backend::local::save::{FileId, identity};

/// Fichiers proposés au plus ; les autres sont comptés.
const MAX_CHANGES: usize = 2_000;
/// Commits nommés au plus.
const MAX_COMMITS: usize = 20;
/// Lecture de la branche distante, réseau compris.
const REMOTE: Duration = Duration::from_secs(45);
/// Ce qu'un message garde de la sortie de git ou d'un hook.
const DETAIL_LINES: usize = 12;
const DETAIL_CHARS: usize = 1_200;
/// Début d'un fichier où chercher une clé.
const PEEK: u64 = 64 * 1024;
/// Fichiers ouverts au plus pour y chercher une clé.
const PEEKED: usize = 400;
/// Noms usuels de la branche par défaut, tant que le dépôt distant ne l'a pas dite.
const USUAL_DEFAULTS: [&str; 2] = ["main", "master"];

// ---------- refus ----------

/// Pourquoi rien n'est parti, ou pourquoi la suite s'arrête.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    GitMissing,
    NoRepository,
    NoCommit,
    /// Fusion, rebase, cherry-pick ou revert en cours.
    InProgress,
    Conflict,
    /// Destination que git ne donne pas à coup sûr (miroir, plusieurs adresses, fork…).
    Destination,
    DefaultBranch,
    BranchName,
    BranchTaken,
    /// Le dossier a changé depuis la relecture.
    Changed,
    Nothing,
    Identity,
    Signature,
    Hook,
    Locked,
    SignedOut,
    Offline,
    NotFound,
    /// La branche distante a des commits absents d'ici.
    Diverged,
    /// Le dépôt distant a refusé le push.
    Rejected,
    /// Réponse perdue et relecture impossible.
    Uncertain,
    Other,
}

/// Un refus : ce qu'il faut faire, et la fin de ce que git ou le hook a dit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub cause: Cause,
    pub text: String,
    pub detail: Option<String>,
}

type Outcome<T> = std::result::Result<T, Refusal>;

impl Refusal {
    fn new(cause: Cause, text: impl Into<String>) -> Self {
        Self { cause, text: text.into(), detail: None }
    }

    fn with(mut self, output: &ExecOutput) -> Self {
        self.detail = tail(output);
        self
    }
}

fn from_backend(error: BackendError) -> Refusal {
    match error {
        BackendError::ProgramNotFound(_) => Refusal::new(
            Cause::GitMissing,
            tr("Git was not found. Install Git, then try again.", "Git est introuvable. Installe Git, puis réessaie."),
        ),
        other => Refusal::new(Cause::Other, redact(&other.to_string())),
    }
}

/// Retire l'identifiant d'une adresse (`https://nom:jeton@hôte`).
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after.find(|c: char| c == '/' || c.is_whitespace() || c == '\'' || c == '"').unwrap_or(after.len());
        rest = match after[..end].rfind('@') {
            Some(user) => &after[user + 1..],
            None => after,
        };
    }
    out.push_str(rest);
    out
}

/// La fin de la sortie, sans séquence de contrôle ni identifiant, bornée.
fn tail(output: &ExecOutput) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for text in [output.stdout_text(), output.stderr_text()] {
        // Une progression réécrit sa ligne : seule la dernière version compte.
        lines.extend(text.lines().map(|l| plain(l.rsplit('\r').find(|p| !p.is_empty()).unwrap_or_default())).filter(|l| !l.trim().is_empty()));
    }
    let from = lines.len().saturating_sub(DETAIL_LINES);
    let text = redact(&lines[from..].join("\n"));
    let count = text.chars().count();
    let text: String = text.chars().skip(count.saturating_sub(DETAIL_CHARS)).collect();
    (!text.trim().is_empty()).then_some(text)
}

/// Une ligne sans séquence ANSI ni caractère de commande.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c);
        }
    }
    out.trim_end().to_string()
}

// ---------- commandes ----------

async fn exec(backend: &dyn Backend, request: ExecRequest) -> Outcome<ExecOutput> {
    backend.exec(&request, CancelToken::default()).await.map_err(from_backend)
}

/// Une lecture locale, ses messages en anglais.
async fn read(backend: &dyn Backend, repo: &Path, args: &[&str]) -> Outcome<ExecOutput> {
    answered(backend, english(request(repo, args))).await
}

async fn answered(backend: &dyn Backend, request: ExecRequest) -> Outcome<ExecOutput> {
    let output = exec(backend, request).await?;
    if output.timed_out {
        return Err(Refusal::new(Cause::Other, tr("Git did not answer in time.", "Git n’a pas répondu à temps.")));
    }
    Ok(output)
}

async fn read_ok(backend: &dyn Backend, repo: &Path, args: &[&str]) -> Outcome<String> {
    let output = read(backend, repo, args).await?;
    if output.success() { Ok(output.stdout_text()) } else { Err(unexpected(&output)) }
}

/// La première ligne, si la commande réussit.
async fn line(backend: &dyn Backend, repo: &Path, args: &[&str]) -> Outcome<Option<String>> {
    let output = read(backend, repo, args).await?;
    Ok(output.success().then(|| output.stdout_text().lines().next().unwrap_or_default().trim().to_string()).filter(|l| !l.is_empty()))
}

fn unexpected(output: &ExecOutput) -> Refusal {
    Refusal::new(Cause::Other, tr("Git refused.", "Git a refusé.")).with(output)
}

/// Une commande que personne ne surveille au terminal : une phrase secrète, un mot de passe ou
/// une clé d'hôte inconnue la fait échouer au lieu d'attendre. L'agent SSH, le trousseau et la
/// fenêtre de saisie de GPG restent utilisables. La langue des hooks n'est pas changée.
fn unattended(mut request: ExecRequest) -> ExecRequest {
    let env = [("LANGUAGE", "en"), ("SSH_ASKPASS_REQUIRE", "force"), ("GCM_INTERACTIVE", "never"), ("GPG_TTY", "")];
    request.env.extend(env.map(|(k, v)| (k.to_string(), v.to_string())));
    if std::env::var_os("SSH_ASKPASS").is_none_or(|v| v.is_empty()) {
        request.env.push(("SSH_ASKPASS".into(), "false".into()));
    }
    request
}

/// Une connexion qui ne transmet plus rien pendant deux minutes s'arrête.
fn networked(repo: &Path, args: &[&str], timeout: Duration) -> ExecRequest {
    let mut full = vec!["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=120"];
    full.extend(args);
    let mut request = unattended(action(repo, &full));
    request.timeout = Some(timeout);
    request
}

// ---------- lecture locale ----------

/// Comment un fichier a changé depuis le dernier commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
}

/// Pourquoi un fichier n'est jamais coché d'avance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Private {
    /// Son nom (`.env`, clé, identifiants).
    Name,
    /// Son contenu ressemble à une clé ou à un jeton.
    Content,
}

/// Ce que l'utilisateur a vu d'un fichier : taille et date, `None` s'il est supprimé.
type Stamp = Option<(u64, Option<SystemTime>)>;

/// Un fichier modifié, à proposer au commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Relatif à la racine du dépôt.
    pub path: String,
    /// L'ancien chemin d'un renommage.
    pub from: Option<String>,
    pub kind: ChangeKind,
    pub private: Option<Private>,
    /// Sous le dossier de la session.
    pub inside: bool,
    untracked: bool,
    stamp: Stamp,
}

/// Un commit qui n'est pas encore sur le dépôt distant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitLine {
    pub id: String,
    pub subject: String,
}

/// Ce que l'écran ne montre pas, et qui doit être resté le même au clic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// La racine, son `.git` et le dossier de la session dans le dépôt. Un autre dossier au même chemin, même copié à l'identique, n'est
    /// plus celui qui a été relu : ni son contenu ni ses dates ne le disent. `None` : ce volume ne donne
    /// pas d'identité (certains disques réseau) ; les autres contrôles restent.
    place: Option<[FileId; 3]>,
    /// Où part la branche : le nom du distant reste quand son adresse change.
    address: Option<Address>,
}

/// Ce qui partirait du dossier, lu sans réseau.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outline {
    pub root: PathBuf,
    /// `None` : sans branche (copie détachée).
    pub branch: Option<String>,
    /// Le dernier commit, complet.
    pub head: String,
    pub changes: Vec<Change>,
    /// Fichiers qui ne se commitent pas d'ici (dépôt imbriqué, nom illisible), ou au-delà de la borne.
    pub skipped: usize,
    /// Le distant qui recevra la branche ; `None` : aucun distant.
    pub remote: Option<String>,
    /// La branche par défaut du distant, si la copie locale la connaît.
    pub default: Option<String>,
    /// La branche existe sur le distant, d'après la dernière lecture.
    pub published: bool,
    /// Commits absents du distant, le plus récent d'abord, et leur nombre.
    pub commits: Vec<CommitLine>,
    pub ahead: usize,
    pub seen: Seen,
}

impl Outline {
    /// La branche courante ne peut pas partir : sans nom, ou branche par défaut.
    pub fn needs_branch(&self) -> bool {
        self.branch.as_deref().is_none_or(|b| is_default(b, self.default.as_deref()))
    }
}

/// `branch` est la branche par défaut, ou en a le nom usuel tant que rien ne la dit.
pub fn is_default(branch: &str, default: Option<&str>) -> bool {
    default.map_or_else(|| USUAL_DEFAULTS.contains(&branch), |d| d == branch)
}

/// Le résumé du dossier que la fiche relit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glance {
    pub branch: Option<String>,
    pub remote: Option<String>,
    pub on_default: bool,
    pub published: bool,
    /// Fichiers modifiés, conflits compris.
    pub changed: usize,
    pub ahead: usize,
}

impl Glance {
    /// Des commits attendent sur une branche déjà publiée : un push suffit.
    pub fn pushable(&self) -> bool {
        self.ahead > 0 && self.published && !self.on_default && self.branch.is_some() && self.remote.is_some()
    }
}

struct Place {
    /// Le dossier demandé, tel quel.
    folder: PathBuf,
    root: PathBuf,
    git_dir: PathBuf,
    /// Le dossier de la session dans le dépôt (`web/`, ou vide).
    prefix: String,
}

impl Place {
    fn identity(&self) -> Option<[FileId; 3]> {
        // Par son chemin réel : un lien vers un dossier remplacé resterait le même lien.
        Some([identity(&self.root)?, identity(&self.git_dir)?, identity(&self.folder.canonicalize().ok()?)?])
    }

    /// Le dossier relu est encore à ce chemin.
    fn still(&self, order: &Order) -> Outcome<()> {
        if self.identity() == order.seen.place { Ok(()) } else { Err(replaced()) }
    }
}

fn replaced() -> Refusal {
    Refusal::new(
        Cause::Changed,
        tr(
            "Another folder is at this path. Nothing was sent: read it again before you confirm.",
            "Un autre dossier occupe ce chemin. Rien n’est parti : relis-le avant de confirmer.",
        ),
    )
}

/// `None` : pas de dépôt ici.
async fn place(backend: &dyn Backend, folder: &Path) -> Outcome<Option<Place>> {
    let output = read(backend, folder, &["rev-parse", "--show-toplevel", "--absolute-git-dir", "--show-prefix"]).await?;
    if !output.success() {
        let said = output.stderr_text();
        if said.contains("not a git repository") || said.contains("must be run in a work tree") {
            return Ok(None);
        }
        return Err(unexpected(&output));
    }
    let text = output.stdout_text();
    let mut lines = text.lines();
    let (Some(root), Some(git_dir)) = (lines.next(), lines.next()) else { return Err(unexpected(&output)) };
    Ok(Some(Place { folder: folder.into(), root: root.into(), git_dir: git_dir.into(), prefix: lines.next().unwrap_or_default().to_string() }))
}

fn no_repository() -> Refusal {
    Refusal::new(
        Cause::NoRepository,
        tr("This folder is not a Git repository.", "Ce dossier n’est pas un dépôt Git."),
    )
}

fn operation(git_dir: &Path) -> Option<&'static str> {
    [
        ("MERGE_HEAD", tr("A merge", "Une fusion")),
        ("rebase-merge", tr("A rebase", "Un rebase")),
        ("rebase-apply", tr("A rebase", "Un rebase")),
        ("CHERRY_PICK_HEAD", tr("A cherry-pick", "Un cherry-pick")),
        ("REVERT_HEAD", tr("A revert", "Un revert")),
    ]
    .into_iter()
    .find(|(name, _)| git_dir.join(name).exists())
    .map(|(_, label)| label)
}

struct State {
    branch: Option<String>,
    head: String,
    changes: Vec<Change>,
    skipped: usize,
    conflicts: Vec<String>,
}

async fn state(backend: &dyn Backend, place: &Place, peek: bool) -> Outcome<State> {
    let args = ["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--ignore-submodules=dirty"];
    let request = seal::sealed(backend, english(request(&place.root, &args))).await.map_err(from_backend)?;
    let output = answered(backend, request).await?;
    if !output.success() {
        return Err(unexpected(&output));
    }
    let parsed = porcelain::parse(&output.stdout).map_err(|e| Refusal::new(Cause::Other, e.0))?;
    let head = parsed.branch.oid.filter(|o| matches!(o.len(), 40 | 64) && is_oid(o)).ok_or_else(|| {
        Refusal::new(
            Cause::NoCommit,
            tr(
                "This repository has no commit yet. Make the first commit and push it, then try again.",
                "Ce dépôt n’a pas encore de commit. Fais le premier commit et pousse-le, puis réessaie.",
            ),
        )
    })?;
    let (mut changes, mut skipped, mut conflicts) = (Vec::new(), 0, Vec::new());
    let mut seen = HashSet::new();
    for e in parsed.entries {
        let kind = match e.kind {
            EntryKind::Ignored => continue,
            EntryKind::Unmerged => {
                conflicts.push(e.path);
                continue;
            }
            EntryKind::Untracked | EntryKind::Copied => ChangeKind::Added,
            EntryKind::Renamed => ChangeKind::Renamed,
            // Ajouté à l'index puis supprimé : rien à committer.
            EntryKind::Changed if e.index == 'A' && e.worktree == 'D' => continue,
            EntryKind::Changed if e.worktree == 'D' || (e.index == 'D' && e.worktree == '.') => ChangeKind::Deleted,
            EntryKind::Changed if e.index == 'A' => ChangeKind::Added,
            EntryKind::Changed => ChangeKind::Modified,
        };
        // `nom/` : un dépôt imbriqué. Un octet illisible ne désigne plus le fichier à coup sûr.
        let odd = |p: &str| p.ends_with('/') || p.contains(char::REPLACEMENT_CHARACTER);
        if odd(&e.path) || e.orig_path.as_deref().is_some_and(odd) || !seen.insert(e.path.clone()) || changes.len() >= MAX_CHANGES {
            skipped += 1;
            continue;
        }
        let file = place.root.join(&e.path);
        let stamp = stamp(&file);
        let mut private = private_name(&e.path).then_some(Private::Name);
        if peek && private.is_none() && stamp.is_some() && changes.len() < PEEKED && holds_key(&file) {
            private = Some(Private::Content);
        }
        changes.push(Change {
            inside: e.path.starts_with(&place.prefix),
            from: e.orig_path.filter(|_| kind == ChangeKind::Renamed),
            untracked: e.kind == EntryKind::Untracked,
            path: e.path,
            kind,
            private,
            stamp,
        });
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(State { branch: parsed.branch.head, head, changes, skipped, conflicts })
}

fn stamp(file: &Path) -> Stamp {
    std::fs::symlink_metadata(file).ok().map(|m| (m.len(), m.modified().ok()))
}

/// Un nom qui désigne d'habitude un secret ; les modèles (`.env.example`) n'en sont pas.
pub fn private_name(path: &str) -> bool {
    let lower = path.to_lowercase();
    let mut parts = lower.rsplit('/');
    let name = parts.next().unwrap_or_default();
    if parts.any(|dir| matches!(dir, ".ssh" | ".gnupg" | ".aws")) {
        return true;
    }
    if name == ".envrc" || name == ".env" || name.starts_with(".env.") || name.ends_with(".env") {
        return !["example", "sample", "template", "dist", "defaults"].iter().any(|m| name.contains(m));
    }
    const NAMES: [&str; 16] = [
        "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", ".netrc", "_netrc", ".npmrc", ".pypirc", ".htpasswd", ".git-credentials",
        "credentials", "credentials.json", "secrets.json", "secrets.yml", "secrets.yaml", "secrets.toml",
    ];
    const ENDS: [&str; 11] =
        [".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".ppk", ".tfstate", ".tfvars"];
    NAMES.contains(&name) || ENDS.iter().any(|end| name.ends_with(end)) || (name.starts_with("service-account") && name.ends_with(".json"))
}

/// Le début du fichier contient une clé privée ou un jeton de forme connue.
fn holds_key(file: &Path) -> bool {
    use std::io::Read as _;
    if !std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut bytes = Vec::new();
    let Ok(open) = std::fs::File::open(file) else { return false };
    if open.take(PEEK).read_to_end(&mut bytes).is_err() || bytes.contains(&0) {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);
    let pem = text.match_indices("-----BEGIN ").any(|(at, m)| {
        text[at + m.len()..].lines().next().is_some_and(|l| l.contains("PRIVATE KEY-----"))
    });
    // Le préfixe, puis le nombre de caractères qui le suivent au moins.
    const TOKENS: [(&str, usize); 11] = [
        ("ghp_", 30), ("gho_", 30), ("ghu_", 30), ("ghs_", 30), ("github_pat_", 30), ("glpat-", 20), ("xoxb-", 20), ("sk-ant-", 20),
        ("sk_live_", 20), ("AKIA", 16), ("AIza", 30),
    ];
    pem || TOKENS.iter().any(|(prefix, min)| {
        text.match_indices(prefix).any(|(at, m)| {
            text[at + m.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).count() >= *min
        })
    })
}

async fn remotes(backend: &dyn Backend, root: &Path) -> Outcome<Vec<String>> {
    let text = read_ok(backend, root, &["remote"]).await?;
    // Un nom lu comme une option de git est écarté.
    Ok(text.lines().map(str::trim).filter(|r| !r.is_empty() && !r.starts_with('-')).map(String::from).collect())
}

/// Le distant de la branche : son réglage de push, celui qu'elle suit, sinon `origin`, sinon le
/// premier. `Err` : la branche suit une adresse sans nom, comme la PR d'un fork.
async fn remote_of(backend: &dyn Backend, root: &Path, branch: Option<&str>) -> Outcome<Option<String>> {
    let known = remotes(backend, root).await?;
    let mut keys = Vec::new();
    if let Some(b) = branch {
        keys.push(format!("branch.{b}.pushRemote"));
    }
    keys.push("remote.pushDefault".into());
    if let Some(b) = branch {
        keys.push(format!("branch.{b}.remote"));
    }
    for key in keys {
        let Some(value) = config_values(backend, root, &key).await.map_err(from_backend)?.pop() else { continue };
        if known.contains(&value) {
            return Ok(Some(value));
        }
        // `.` : la branche suit une branche locale.
        if value != "." && !value.is_empty() {
            return Err(Refusal::new(
                Cause::Destination,
                tr(
                    "This branch follows another repository, for example a fork. Push it from a terminal.",
                    "Cette branche suit un autre dépôt, par exemple un fork. Pousse-la depuis un terminal.",
                ),
            ));
        }
    }
    Ok(known.iter().find(|r| *r == "origin").or_else(|| known.first()).cloned())
}

/// Commits de la branche absents du distant.
fn missing_range(remote: &str, branch: Option<&str>, published: bool) -> Vec<String> {
    match branch.filter(|_| published) {
        Some(b) => vec![format!("refs/remotes/{remote}/{b}..HEAD")],
        None => vec!["HEAD".into(), "--not".into(), format!("--remotes={remote}")],
    }
}

struct Sent {
    default: Option<String>,
    published: bool,
    ahead: usize,
}

async fn sent(backend: &dyn Backend, root: &Path, remote: Option<&str>, branch: Option<&str>) -> Outcome<Sent> {
    let Some(remote) = remote else { return Ok(Sent { default: None, published: false, ahead: 0 }) };
    let head = format!("refs/remotes/{remote}/HEAD");
    let default = line(backend, root, &["symbolic-ref", "-q", &head]).await?;
    let default = default.and_then(|d| d.strip_prefix(&format!("refs/remotes/{remote}/")).map(String::from));
    let published = match branch {
        Some(b) => read(backend, root, &["show-ref", "--verify", "--quiet", &format!("refs/remotes/{remote}/{b}")]).await?.success(),
        None => false,
    };
    let range = missing_range(remote, branch, published);
    let mut args = vec!["rev-list", "--count"];
    args.extend(range.iter().map(String::as_str));
    let ahead = read_ok(backend, root, &args).await?.trim().parse().unwrap_or(0);
    Ok(Sent { default, published, ahead })
}

/// Le résumé du dossier ; `None` : pas de dépôt, ou pas encore de commit.
pub async fn glance(backend: &dyn Backend, folder: &Path) -> Outcome<Option<Glance>> {
    let Some(place) = place(backend, folder).await? else { return Ok(None) };
    let state = match state(backend, &place, false).await {
        Err(r) if r.cause == Cause::NoCommit => return Ok(None),
        other => other?,
    };
    let branch = state.branch.as_deref();
    // Un fork se dit à l'ouverture de la publication, pas ici.
    let remote = remote_of(backend, &place.root, branch).await.unwrap_or_default();
    let sent = sent(backend, &place.root, remote.as_deref(), branch).await?;
    Ok(Some(Glance {
        on_default: branch.is_some_and(|b| is_default(b, sent.default.as_deref())),
        published: sent.published,
        changed: state.changes.len() + state.conflicts.len() + state.skipped,
        ahead: sent.ahead,
        branch: state.branch,
        remote,
    }))
}

fn check_ready(place: &Place, state: &State) -> Outcome<()> {
    if !state.conflicts.is_empty() {
        let mut names: Vec<&str> = state.conflicts.iter().take(5).map(String::as_str).collect();
        if state.conflicts.len() > names.len() {
            names.push("…");
        }
        return Err(Refusal::new(
            Cause::Conflict,
            tr_format!(
                "Resolve the conflicts first: {}. Nothing was committed.",
                "Résous d’abord les conflits : {}. Rien n’a été commité.",
                names.join(", ")
            ),
        ));
    }
    if let Some(what) = operation(&place.git_dir) {
        return Err(Refusal::new(
            Cause::InProgress,
            tr_format!(
                "{what} is in progress in this folder. Finish or abort it first. Nothing was committed.",
                "{what} est en cours dans ce dossier. Termine l’opération ou abandonne-la d’abord. Rien n’a été commité."
            ),
        ));
    }
    Ok(())
}

/// Lit ce qui partirait de `folder`. Rien n'est écrit, rien ne passe par le réseau.
pub async fn outline(backend: &dyn Backend, folder: &Path) -> Outcome<Outline> {
    let place = place(backend, folder).await?.ok_or_else(no_repository)?;
    let here = place.identity();
    let state = state(backend, &place, true).await?;
    check_ready(&place, &state)?;
    let branch = state.branch.as_deref();
    let remote = remote_of(backend, &place.root, branch).await?;
    let sent = sent(backend, &place.root, remote.as_deref(), branch).await?;
    let mut commits = Vec::new();
    if let Some(remote) = remote.as_deref().filter(|_| sent.ahead > 0) {
        let max = format!("--max-count={MAX_COMMITS}");
        let range = missing_range(remote, branch, sent.published);
        let mut args = vec!["log", "--no-show-signature", "--format=%h%x00%s", max.as_str()];
        args.extend(range.iter().map(String::as_str));
        commits = read_ok(backend, &place.root, &args)
            .await?
            .lines()
            .filter_map(|l| l.split_once('\0'))
            .map(|(id, subject)| CommitLine { id: id.into(), subject: plain(subject) })
            .collect();
    }
    // Une adresse que rien ne donne à coup sûr se dit au clic, avec son motif.
    let address = match remote.as_deref() {
        Some(remote) => address(backend, &place.root, remote).await.ok(),
        None => None,
    };
    // Ce qui vient d'être lu appartient à un seul dossier.
    if place.identity() != here {
        return Err(replaced());
    }
    Ok(Outline {
        seen: Seen { place: here, address },
        root: place.root,
        head: state.head,
        changes: state.changes,
        skipped: state.skipped,
        remote,
        default: sent.default,
        published: sent.published,
        commits,
        ahead: sent.ahead,
        branch: state.branch,
    })
}

/// Un nom que git et GitHub acceptent, sans caractère à échapper.
pub fn valid_branch_name(name: &str) -> bool {
    crate::session_panel::publication::valid_branch(name) && !name.contains("//") && !name.contains("/.") && !name.contains("@{")
        && !name.split('/').any(|part| part.ends_with(".lock")) && name != "HEAD"
}

/// `wanted`, ou le premier `wanted-2`, `wanted-3`… libre ici et sur le distant connu.
pub async fn free_branch(backend: &dyn Backend, root: &Path, wanted: &str) -> Outcome<String> {
    let refs = read_ok(backend, root, &["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes"]).await?;
    let taken: HashSet<&str> = refs
        .lines()
        .filter_map(|r| r.strip_prefix("refs/heads/").or_else(|| r.strip_prefix("refs/remotes/").and_then(|r| r.split_once('/')).map(|(_, b)| b)))
        .collect();
    let mut name = wanted.to_string();
    for n in 2..100 {
        // `a` et `a/b` ne peuvent pas exister ensemble.
        let clash = taken.iter().any(|t| *t == name || t.starts_with(&format!("{name}/")) || name.starts_with(&format!("{t}/")));
        if !clash {
            break;
        }
        name = format!("{wanted}-{n}");
    }
    Ok(name)
}

// ---------- exécution ----------

/// L'accord : ce que l'utilisateur a relu et choisi.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    /// Le dossier de la session.
    pub folder: PathBuf,
    /// La branche et le dernier commit montrés.
    pub branch: Option<String>,
    pub head: String,
    /// La branche à créer ; `None` : la branche montrée.
    pub new_branch: Option<String>,
    /// Les fichiers cochés, tels qu'ils ont été montrés ; vide : aucun commit.
    pub changes: Vec<Change>,
    pub message: String,
    /// Le distant montré ; `None` : le commit reste local.
    pub remote: Option<String>,
    /// Relevé avec tout le reste ([`Outline::seen`]).
    pub seen: Seen,
}

/// L'étape en cours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Checking,
    Branch,
    Commit,
    Push,
}

/// Ce qui est fait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivered {
    pub branch: String,
    /// Le commit poussé, complet.
    pub commit: String,
    /// Un commit a été créé ici.
    pub committed: bool,
    /// Le distant et sa branche par défaut ; `None` : rien n'est poussé.
    pub pushed: Option<Pushed>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pushed {
    pub remote: String,
    pub default: Option<String>,
    /// La branche distante était déjà à ce commit.
    pub already: bool,
}

/// L'arrêt et ce qui était déjà fait : rien n'est défait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    pub refusal: Refusal,
    /// La branche créée avant l'arrêt.
    pub branch: Option<String>,
    /// Le commit créé avant l'arrêt.
    pub commit: Option<String>,
}

impl From<Refusal> for Stopped {
    fn from(refusal: Refusal) -> Self {
        Self { refusal, branch: None, commit: None }
    }
}

fn changed(what: &str) -> Refusal {
    Refusal::new(
        Cause::Changed,
        tr_format!("{what} changed since you opened this. Nothing was sent: review it again.", "{what} a changé depuis l’ouverture. Rien n’est parti : relis avant de confirmer."),
    )
}

/// La branche, le dernier commit et les fichiers choisis sont ceux que l'utilisateur a relus.
fn check_unchanged(order: &Order, now: &State) -> Outcome<()> {
    if now.head != order.head || now.branch != order.branch {
        return Err(changed(tr("The branch or its last commit", "La branche ou son dernier commit")));
    }
    let same = |c: &Change| now.changes.iter().any(|n| n.path == c.path && n.kind == c.kind && n.from == c.from && n.stamp == c.stamp);
    order.changes.iter().find(|c| !same(c)).map_or(Ok(()), |c| Err(changed(&c.path)))
}

/// La branche part là où l'écran l'a dit.
fn check_address(order: &Order, target: &Target) -> Outcome<()> {
    match &order.seen.address {
        Some(address) if *address == target.address => Ok(()),
        Some(_) => Err(changed(tr("The push address", "L’adresse de push"))),
        None => Err(Refusal::new(
            Cause::Changed,
            tr(
                "The push address could not be read when this folder was opened. Nothing was sent: read it again before you confirm.",
                "L’adresse de push n’a pas pu être lue à l’ouverture. Rien n’est parti : relis le dossier avant de confirmer.",
            ),
        )),
    }
}

/// Exécute l'accord. `step` suit l'avancement.
pub async fn deliver(backend: &dyn Backend, order: &Order, step: &(dyn Fn(Step) + Send + Sync)) -> std::result::Result<Delivered, Stopped> {
    step(Step::Checking);
    let place = place(backend, &order.folder).await?.ok_or_else(no_repository)?;
    place.still(order)?;
    let now = state(backend, &place, false).await?;
    check_ready(&place, &now)?;
    check_unchanged(order, &now)?;
    let message = order.message.trim();
    if !order.changes.is_empty() && (message.is_empty() || message.contains('\0')) {
        return Err(Refusal::new(Cause::Other, tr("Enter a title.", "Saisis un titre.")).into());
    }
    let branch = match (&order.new_branch, &order.branch) {
        (Some(new), _) if !valid_branch_name(new) => {
            return Err(Refusal::new(
                Cause::BranchName,
                tr("Use letters, digits, “-”, “_”, “.” and “/” in the branch name.", "Utilise des lettres, des chiffres, « - », « _ », « . » et « / » dans le nom de la branche."),
            )
            .into());
        }
        (Some(new), _) => new.clone(),
        (None, Some(current)) => current.clone(),
        (None, None) => {
            return Err(Refusal::new(Cause::BranchName, tr("This folder is on no branch. Name a new branch.", "Ce dossier n’est sur aucune branche. Nomme une nouvelle branche.")).into());
        }
    };
    let root = place.root.as_path();
    // Tout ce qui empêcherait le push se dit avant d'écrire quoi que ce soit.
    let target = match &order.remote {
        Some(remote) => Some(target(backend, root, remote, &branch).await?),
        None => None,
    };
    if let Some(t) = &target {
        check_address(order, t)?;
        let read = remote_state(backend, root, t).await?;
        check_target(&branch, &read)?;
        if let Some(tip) = &read.tip {
            if order.new_branch.is_some() {
                return Err(taken(&branch).into());
            }
            if !contains(backend, root, &now.head, tip).await? {
                return Err(diverged(&branch).into());
            }
        }
        // Cette lecture a pu durer 45 s : un éditeur a pu enregistrer un fichier choisi entre-temps.
        let now = state(backend, &place, false).await?;
        check_ready(&place, &now)?;
        check_unchanged(order, &now)?;
        check_address(order, &self::target(backend, root, &t.remote, &branch).await?)?;
    }
    // Rien n'est encore écrit.
    place.still(order)?;
    let mut created = None;
    if let Some(new) = &order.new_branch {
        step(Step::Branch);
        start_branch(backend, root, new, &now.head).await?;
        created = Some(new.clone());
    }
    let (mut head, mut committed) = (now.head.clone(), false);
    if !order.changes.is_empty() {
        step(Step::Commit);
        head = commit_only(backend, root, &now.head, &order.changes, message)
            .await
            .map_err(|refusal| Stopped { refusal, branch: created.clone(), commit: None })?;
        committed = true;
    }
    let pushed = match target {
        None => None,
        Some(t) => {
            step(Step::Push);
            let done = push_commit(backend, root, &t, &branch, &head).await;
            Some(done.map_err(|refusal| Stopped { refusal, branch: created.clone(), commit: committed.then(|| head.clone()) })?)
        }
    };
    if !committed && pushed.is_none() {
        return Err(Refusal::new(Cause::Nothing, tr("Nothing to commit or push.", "Rien à committer ni à pousser.")).into());
    }
    Ok(Delivered { branch, commit: head, committed, pushed })
}

fn taken(branch: &str) -> Refusal {
    Refusal::new(
        Cause::BranchTaken,
        tr_format!("The branch {branch} already exists. Choose another name.", "La branche {branch} existe déjà. Choisis un autre nom."),
    )
}

fn moved(branch: &str) -> Refusal {
    Refusal::new(
        Cause::Changed,
        tr_format!(
            "The push address changed since you opened this. {branch} was not pushed: read the folder again.",
            "L’adresse de push a changé depuis l’ouverture. {branch} n’a pas été poussée : relis le dossier."
        ),
    )
}

fn diverged(branch: &str) -> Refusal {
    Refusal::new(
        Cause::Diverged,
        tr_format!(
            "{branch} has commits on the remote that are not in this folder. Bring them in first. Nothing was pushed or overwritten.",
            "{branch} a sur le dépôt distant des commits absents de ce dossier. Récupère-les d’abord. Rien n’a été poussé ni écrasé."
        ),
    )
}

/// Crée la branche au commit courant : aucun fichier ne change.
async fn start_branch(backend: &dyn Backend, root: &Path, name: &str, head: &str) -> Outcome<()> {
    let full = format!("refs/heads/{name}");
    if read(backend, root, &["show-ref", "--verify", "--quiet", &full]).await?.success() {
        return Err(taken(name));
    }
    let mut switch = unattended(action(root, &["checkout", "--quiet", "--no-track", "-b", name]));
    switch.timeout = Some(LONG);
    let output = exec(backend, switch).await?;
    // Un hook post-checkout en échec ne défait pas la branche : la position fait foi.
    let on = line(backend, root, &["symbolic-ref", "-q", "HEAD"]).await?;
    let at = line(backend, root, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]).await?;
    if on.as_deref() == Some(full.as_str()) && at.as_deref() == Some(head) {
        return Ok(());
    }
    Err(Refusal::new(
        Cause::Other,
        tr_format!("Git could not create the branch {name}. Nothing was committed.", "Git n’a pas pu créer la branche {name}. Rien n’a été commité."),
    )
    .with(&output))
}

/// Les chemins sur l'entrée standard, séparés par NUL : aucune limite de ligne de commande.
fn with_paths(root: &Path, args: &[&str], paths: &[&str]) -> ExecRequest {
    let mut full = args.to_vec();
    full.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    let mut request = unattended(action(root, &full));
    request.stdin = Some(paths.iter().flat_map(|p| p.bytes().chain([0])).collect());
    request
}

/// Commite les fichiers choisis, et eux seuls. L'index de l'utilisateur garde le reste.
async fn commit_only(backend: &dyn Backend, root: &Path, before: &str, changes: &[Change], message: &str) -> Outcome<String> {
    let new: Vec<&str> = changes.iter().filter(|c| c.untracked).map(|c| c.path.as_str()).collect();
    if !new.is_empty() {
        // `--only` ne prend que des chemins connus de git : l'intention suffit, sans contenu indexé.
        let output = exec(backend, with_paths(root, &["add", "--intent-to-add"], &new)).await?;
        if !output.success() {
            forget_intent(backend, root, &new).await;
            return Err(commit_refusal(backend, root, &output).await);
        }
    }
    let paths: Vec<&str> = changes.iter().flat_map(|c| [Some(c.path.as_str()), c.from.as_deref()]).flatten().collect();
    let mut commit = with_paths(root, &["commit", "--quiet", "--cleanup=whitespace", "-m", message, "--only"], &paths);
    // Les hooks peuvent être longs.
    commit.timeout = Some(LONG);
    let output = exec(backend, commit).await;
    // La tête fait foi : une réponse perdue ou un hook post-commit n'efface pas un commit fait.
    let at = line(backend, root, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]).await;
    if let Some(at) = at.as_ref().ok().and_then(|a| a.as_deref()).filter(|a| *a != before) {
        if line(backend, root, &["rev-parse", "--verify", "-q", "HEAD^1"]).await?.as_deref() == Some(before) {
            return Ok(at.to_string());
        }
    }
    forget_intent(backend, root, &new).await;
    let output = output?;
    if at.is_err() {
        return Err(Refusal::new(
            Cause::Uncertain,
            tr("Git did not confirm the commit. Check the log before trying again.", "Git n’a pas confirmé le commit. Vérifie le journal avant de réessayer."),
        )
        .with(&output));
    }
    Err(commit_refusal(backend, root, &output).await)
}

/// Les fichiers nouveaux redeviennent non suivis ; leur contenu n'est pas touché.
async fn forget_intent(backend: &dyn Backend, root: &Path, new: &[&str]) {
    if !new.is_empty() {
        let _ = exec(backend, with_paths(root, &["reset", "--quiet"], new)).await;
    }
}

/// Un hook du dépôt peut refuser un commit.
async fn has_commit_hook(backend: &dyn Backend, root: &Path) -> bool {
    let Ok(Some(dir)) = line(backend, root, &["rev-parse", "--git-path", "hooks"]).await else { return false };
    let dir = root.join(dir);
    ["pre-commit", "prepare-commit-msg", "commit-msg"].iter().any(|name| dir.join(name).is_file())
}

const KEPT: (&str, &str) = ("Nothing was committed, your files are unchanged.", "Rien n’a été commité, tes fichiers sont intacts.");

async fn commit_refusal(backend: &dyn Backend, root: &Path, output: &ExecOutput) -> Refusal {
    let said = output.stderr_text().to_lowercase();
    let kept = tr(KEPT.0, KEPT.1);
    let any = |marks: &[&str]| marks.iter().any(|m| said.contains(m));
    let refusal = if output.timed_out {
        Refusal::new(
            Cause::Hook,
            tr_format!(
                "The commit did not finish within {} minutes and was stopped. {kept}",
                "Le commit n’a pas fini en {} minutes et a été arrêté. {kept}",
                LONG.as_secs() / 60
            ),
        )
    } else if any(&["failed to sign", "signing failed", "no secret key", "incorrect passphrase", "couldn't load public key", "couldn't find key"]) {
        Refusal::new(
            Cause::Signature,
            tr_format!(
                "Git could not sign the commit. If the key has a passphrase, unlock it in a terminal (ssh-add, or gpg), then try again. {kept}",
                "Git n’a pas pu signer le commit. Si la clé a une phrase secrète, déverrouille-la dans un terminal (ssh-add, ou gpg), puis réessaie. {kept}"
            ),
        )
    } else if any(&["please tell me who you are", "identity unknown", "empty ident name", "no email was given", "no name was given"]) {
        Refusal::new(
            Cause::Identity,
            tr_format!(
                "Git does not know who you are. Set user.name and user.email with git config, then try again. {kept}",
                "Git ne sait pas qui tu es. Règle user.name et user.email avec git config, puis réessaie. {kept}"
            ),
        )
    } else if any(&["index.lock"]) {
        Refusal::new(
            Cause::Locked,
            tr_format!("Another Git command is using this folder. Try again in a moment. {kept}", "Une autre commande Git utilise ce dossier. Réessaie dans un instant. {kept}"),
        )
    } else if any(&["nothing to commit", "no changes added", "nothing added to commit"])
        || output.stdout_text().contains("nothing to commit")
    {
        Refusal::new(Cause::Nothing, tr("The selected files have nothing to commit.", "Les fichiers choisis n’ont rien à committer."))
    } else if has_commit_hook(backend, root).await {
        Refusal::new(
            Cause::Hook,
            tr_format!("A commit hook refused the commit. {kept}", "Un hook de commit a refusé le commit. {kept}"),
        )
    } else {
        Refusal::new(Cause::Other, tr_format!("Git refused the commit. {kept}", "Git a refusé le commit. {kept}"))
    };
    refusal.with(output)
}

// ---------- push ----------

/// Une adresse de push : elle peut porter un jeton, elle ne se montre pas.
#[derive(Clone, PartialEq, Eq)]
struct Address(String);

impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Address")
    }
}

/// Où part la branche.
struct Target {
    remote: String,
    address: Address,
    /// `refs/heads/<branche>`.
    reference: String,
}

/// L'unique adresse de push du distant. Miroir, plusieurs adresses ou règles de push : refusé.
async fn target(backend: &dyn Backend, root: &Path, remote: &str, branch: &str) -> Outcome<Target> {
    let blocked = |text: String| Refusal::new(Cause::Destination, text);
    if mirrors(backend, root, remote).await.map_err(from_backend)? {
        return Err(blocked(mirror_text(remote)));
    }
    if !push_refspecs(backend, root, remote).await.map_err(from_backend)?.is_empty() {
        return Err(blocked(refspecs_text(remote)));
    }
    Ok(Target { remote: remote.into(), address: address(backend, root, remote).await?, reference: format!("refs/heads/{branch}") })
}

async fn address(backend: &dyn Backend, root: &Path, remote: &str) -> Outcome<Address> {
    let blocked = |text: String| Refusal::new(Cause::Destination, text);
    let output = read(backend, root, &["remote", "get-url", "--push", "--all", remote]).await?;
    let text = output.stdout_text();
    let mut lines = text.lines().filter(|l| !l.is_empty());
    match (output.success(), lines.next(), lines.next()) {
        (true, Some(url), None) if !url.starts_with('-') => Ok(Address(url.into())),
        (true, Some(_), Some(_)) => Err(blocked(many_urls_text(remote))),
        _ => Err(blocked(tr_format!("The remote {remote} has no address.", "Le distant {remote} n’a pas d’adresse."))),
    }
}

/// Ce que le dépôt distant répond.
struct RemoteState {
    default: Option<String>,
    /// Le commit de la branche visée.
    tip: Option<String>,
    empty: bool,
}

async fn remote_state(backend: &dyn Backend, root: &Path, target: &Target) -> Outcome<RemoteState> {
    let args = ["ls-remote", "--symref", target.address.0.as_str(), "HEAD", target.reference.as_str()];
    let output = exec(backend, networked(root, &args, REMOTE)).await?;
    if !output.success() {
        return Err(remote_refusal(&output));
    }
    let text = output.stdout_text();
    let (mut default, mut tip) = (None, None);
    for l in text.lines() {
        match l.split_once('\t') {
            Some((head, "HEAD")) => {
                if let Some(name) = head.strip_prefix("ref: refs/heads/") {
                    default = Some(name.to_string());
                }
            }
            Some((oid, name)) if name == target.reference && is_oid(oid) => tip = Some(oid.to_string()),
            _ => {}
        }
    }
    Ok(RemoteState { empty: text.trim().is_empty(), default, tip })
}

fn check_target(branch: &str, read: &RemoteState) -> Outcome<()> {
    if read.empty {
        return Err(Refusal::new(
            Cause::DefaultBranch,
            tr(
                "The remote repository is empty: a first push would create its default branch. Push that branch from a terminal first.",
                "Le dépôt distant est vide : un premier push créerait sa branche par défaut. Pousse d’abord cette branche depuis un terminal.",
            ),
        ));
    }
    if is_default(branch, read.default.as_deref()) {
        return Err(Refusal::new(
            Cause::DefaultBranch,
            tr_format!(
                "{branch} is the default branch. Inser never pushes to it: choose a new branch.",
                "{branch} est la branche par défaut. Inser ne la pousse jamais : choisis une nouvelle branche."
            ),
        ));
    }
    Ok(())
}

/// `commit` contient `ancestor`. Un commit inconnu ici n'est pas contenu.
async fn contains(backend: &dyn Backend, root: &Path, commit: &str, ancestor: &str) -> Outcome<bool> {
    if commit == ancestor {
        return Ok(true);
    }
    Ok(read(backend, root, &["merge-base", "--is-ancestor", ancestor, commit]).await?.success())
}

async fn push_commit(backend: &dyn Backend, root: &Path, target: &Target, branch: &str, commit: &str) -> Outcome<Pushed> {
    let read = remote_state(backend, root, target).await?;
    check_target(branch, &read)?;
    let done = |already| Pushed { remote: target.remote.clone(), default: read.default.clone(), already };
    match &read.tip {
        // Un push précédent est arrivé malgré une réponse perdue.
        Some(tip) if tip == commit => {
            track(backend, root, target, branch, commit).await;
            return Ok(done(true));
        }
        Some(tip) if !contains(backend, root, commit, tip).await? => return Err(diverged(branch)),
        _ => {}
    }
    let submodules = submodules_option(backend, root).await.map_err(from_backend)?.map_err(|text| Refusal::new(Cause::Destination, text))?;
    let refspec = format!("{commit}:{}", target.reference);
    // Un hook de commit, ou quelqu'un d'autre, a pu changer la configuration : les règles et l'adresse se
    // relisent juste avant que Git les lise à son tour. Le distant garde son nom, que reçoivent les hooks de push.
    if self::target(backend, root, &target.remote, branch).await?.address != target.address {
        return Err(moved(branch));
    }
    let args = ["push", "--porcelain", "--no-follow-tags", submodules, target.remote.as_str(), refspec.as_str()];
    let output = exec(backend, networked(root, &args, LONG)).await;
    if output.as_ref().is_ok_and(ExecOutput::success) {
        // Une adresse changée à cet instant précis : seul le dépôt annoncé dit si le commit y est.
        let still = address(backend, root, &target.remote).await.is_ok_and(|now| now == target.address);
        if !still && !remote_state(backend, root, target).await.is_ok_and(|now| now.tip.as_deref() == Some(commit)) {
            return Err(Refusal::new(
                Cause::Destination,
                tr_format!(
                    "The push address of {} changed during the push. {branch} may have gone to another repository: check git remote -v.",
                    "L’adresse de push de {} a changé pendant le push. {branch} est peut-être partie vers un autre dépôt : vérifie git remote -v.",
                    target.remote
                ),
            ));
        }
        track(backend, root, target, branch, commit).await;
        return Ok(done(false));
    }
    // Refus ou réponse perdue : la branche distante dit si le commit est arrivé.
    match remote_state(backend, root, target).await {
        Ok(now) if now.tip.as_deref() == Some(commit) => {
            track(backend, root, target, branch, commit).await;
            Ok(done(false))
        }
        Ok(_) => Err(push_refusal(branch, &output?)),
        Err(again) => match output {
            Ok(o) if !o.timed_out && remote_refusal(&o).cause != Cause::Offline => Err(push_refusal(branch, &o)),
            _ => Err(Refusal {
                cause: Cause::Uncertain,
                text: tr_format!(
                    "The connection was lost during the push of {branch}. It may have arrived. Try again: Inser reads the remote branch first and sends nothing twice.",
                    "La connexion a été perdue pendant le push de {branch}. Il est peut-être arrivé. Réessaie : Inser lit d’abord la branche distante et n’envoie rien deux fois."
                ),
                detail: again.detail,
            }),
        },
    }
}

/// Après un push : la branche suit sa destination si elle ne suivait rien, et la dernière
/// position connue du distant est à jour même si le clone ne rapatrie qu'une branche.
async fn track(backend: &dyn Backend, root: &Path, target: &Target, branch: &str, commit: &str) {
    let known = format!("refs/remotes/{}/{branch}", target.remote);
    if line(backend, root, &["rev-parse", "--verify", "-q", &known]).await.ok().flatten().as_deref() != Some(commit) {
        let _ = read(backend, root, &["update-ref", &known, commit]).await;
    }
    let (merge, remote) = (format!("branch.{branch}.merge"), format!("branch.{branch}.remote"));
    let unset = |values: Result<Vec<String>>| values.is_ok_and(|v| v.is_empty());
    if unset(config_values(backend, root, &merge).await) && unset(config_values(backend, root, &remote).await) {
        // `.merge` seul est ignoré par git : une coupure entre les deux ne change pas sa destination.
        for (key, value) in [(&merge, &target.reference), (&remote, &target.remote)] {
            let _ = read(backend, root, &["config", key, value]).await;
        }
    }
}

/// Pourquoi le dépôt distant n'a pas répondu.
fn remote_refusal(output: &ExecOutput) -> Refusal {
    let said = output.stderr_text().to_lowercase();
    let any = |marks: &[&str]| marks.iter().any(|m| said.contains(m));
    let refusal = if output.timed_out
        || any(&["could not resolve host", "failed to connect", "couldn't connect", "connection refused", "connection timed out",
            "operation timed out", "network is unreachable", "timeout was reached", "low speed", "connection reset", "remote end hung up"])
    {
        Refusal::new(
            Cause::Offline,
            tr("The remote repository cannot be reached. Check the network, then try again.", "Le dépôt distant est injoignable. Vérifie le réseau, puis réessaie."),
        )
    } else if any(&["repository not found", "does not appear to be a git repository", "no such device or address"]) {
        Refusal::new(
            Cause::NotFound,
            tr(
                "The remote repository was not found, or this account cannot see it. Check the remote address and your account.",
                "Le dépôt distant est introuvable, ou ce compte ne le voit pas. Vérifie l’adresse du distant et ton compte.",
            ),
        )
    } else if any(&["terminal prompts disabled", "could not read username", "could not read password", "authentication failed", "permission denied",
        "host key verification failed", "invalid username or", "returned error: 403", "returned error: 401"])
    {
        Refusal::new(
            Cause::SignedOut,
            tr(
                "Git is not signed in to the remote repository. For HTTPS, run gh auth login then gh auth setup-git. For SSH, unlock your key with ssh-add. Then try again.",
                "Git n’est pas connecté au dépôt distant. En HTTPS, lance gh auth login puis gh auth setup-git. En SSH, déverrouille ta clé avec ssh-add. Puis réessaie.",
            ),
        )
    } else {
        Refusal::new(Cause::Other, tr("The remote repository refused to answer.", "Le dépôt distant a refusé de répondre."))
    };
    refusal.with(output)
}

fn push_refusal(branch: &str, output: &ExecOutput) -> Refusal {
    let said = format!("{}\n{}", output.stdout_text(), output.stderr_text()).to_lowercase();
    if said.contains("non-fast-forward") || said.contains("fetch first") {
        return diverged(branch).with(output);
    }
    if said.contains("[remote rejected]") || said.contains("push declined") || said.contains("protected branch") {
        return Refusal::new(
            Cause::Rejected,
            tr_format!(
                "The remote repository refused {branch}. The commit stays in this folder.",
                "Le dépôt distant a refusé {branch}. Le commit reste dans ce dossier."
            ),
        )
        .with(output);
    }
    let known = remote_refusal(output);
    if known.cause != Cause::Other {
        return known;
    }
    Refusal::new(
        Cause::Hook,
        tr_format!(
            "The push of {branch} was refused before it left, for example by a pre-push hook. The commit stays in this folder.",
            "Le push de {branch} a été refusé avant de partir, par exemple par un hook pre-push. Le commit reste dans ce dossier."
        ),
    )
    .with(output)
}

#[cfg(test)]
pub(crate) mod tests;
