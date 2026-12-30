//! US15 · AC-15.3 · SC-015 · Créer seulement le brouillon d'une branche déjà poussée.
//!
//! Le harness a commité et poussé, puis la création de la PR a échoué. Republier
//! (`harness_publish_changes`) créerait un second commit et un second push : cette voie ne le
//! rappelle jamais. Elle n'exécute aucune commande Git d'écriture, ne touche ni aux fichiers ni aux
//! branches locales, et n'envoie qu'une requête GitHub, `POST /repos/{owner}/{repo}/pulls`, avec
//! `head`, `base`, `title`, `body` relus et `draft`, vrai sauf choix contraire de l'utilisateur
//! ([`DraftRequest::ready`]). Elle ne passe jamais en prête une PR existante ([`super::ready`]).
//!
//! Le cas sûr, et lui seul :
//!
//! - un seul dépôt github.com parmi les remotes du dossier, celui du reçu, ni fork ni archivé ;
//! - le compte lu est celui qui a prouvé l'absence de PR, et il peut pousser sur ce dépôt ;
//! - la branche distante est exactement sur le commit complet du reçu ;
//! - la destination est la branche par défaut et contient la base de la session (base de fusion) ;
//! - aucune PR pour ce couple de branches, fermée comprise.
//!
//! [`plan_draft`] relit tout cela sans rien écrire (garde [`read_only`] d'US11) : c'est l'aperçu.
//! [`create_draft`] le relit au clic et n'envoie que si rien n'a changé (compte, visibilité,
//! tête, destination, titre, corps, outils). Avant l'envoi, une intention durable est écrite au
//! journal du profil sous un verrou ; après une réponse ambiguë ou une coupure, la reprise cherche
//! d'abord la PR du couple et ne renvoie jamais sans nouvel accord. Le succès n'est annoncé
//! qu'après relecture de l'unique PR, de sa tête et de son état de brouillon.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::GH_DEADLINE;
use super::super::forge::ForgeKind;
use super::super::pr_link::{FORGE_HOST, ForgeRunner, ForgeTools, PrRef, PrSnapshot};
use super::{Failure, PublishReceipt, Reader, is_sha, reread, same_source, valid_branch};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

/// Version du journal de création ; une version plus récente n'est jamais réécrite.
pub const DRAFT_JOURNAL_VERSION: u32 = 1;
/// Longueur maximale du titre envoyé.
pub const TITLE_MAX: usize = 256;
/// Longueur maximale du corps envoyé.
pub const BODY_MAX: usize = 4000;
/// Tentatives d'envoi au plus pour un même couple de branches, chacune avec son accord.
pub const MAX_ATTEMPTS: u32 = 3;

// ---------- aperçu ----------

/// Ce que l'aperçu demande de relire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftRequest {
    /// Le dossier exact de la session : ses remotes désignent le dépôt.
    pub folder: Option<PathBuf>,
    pub receipt: PublishReceipt,
    /// Le compte qui a prouvé l'absence de PR ([`super::Reconciled::Absent`]).
    pub account: String,
    pub title: String,
    pub body: String,
    /// Ouvrir la PR prête pour la revue, et non en brouillon.
    pub ready: bool,
}

/// L'aperçu relu : exactement ce qui sera envoyé, et ce qui le justifie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftPlan {
    /// `github.com`, ou l'instance GitLab.
    pub host: String,
    pub task_id: String,
    pub receipt_seq: i64,
    pub owner: String,
    pub repo: String,
    /// Branche source, poussée par le harness.
    pub head: String,
    /// Branche de destination (branche par défaut du dépôt).
    pub base: String,
    /// Commit complet de la branche distante, celui du reçu.
    pub commit: String,
    /// Base de fusion lue entre la destination et le commit.
    pub merge_base: String,
    /// Commits de la source absents de la destination.
    pub ahead_by: u64,
    pub files: usize,
    pub title: String,
    pub body: String,
    pub ready: bool,
    pub account: String,
    /// `public`, `private` ou `internal`.
    pub visibility: String,
    /// Les programmes de la lecture : aucun basculement entre aperçu et clic.
    pub tools: ForgeTools,
}

impl DraftPlan {
    /// L'identité du couple de branches : `github.com/propriétaire/dépôt:branche`.
    pub fn identity(&self) -> String {
        couple_identity(&self.host, &self.owner, &self.repo, &self.head)
    }

    /// La clé du journal pour ce couple (empreinte de l'identité, qui est gardée et revérifiée).
    pub fn key(&self) -> String {
        journal_key(&self.identity())
    }

    /// Le corps exact de la requête : ces cinq champs, rien d'autre.
    pub fn payload(&self) -> Value {
        json!({
            "title": self.title,
            "head": self.head,
            "base": self.base,
            "body": self.body,
            "draft": !self.ready,
        })
    }
}

fn couple_identity(host: &str, owner: &str, repo: &str, head: &str) -> String {
    format!(
        "{host}/{}/{}:{head}",
        owner.to_ascii_lowercase(),
        repo.to_ascii_lowercase()
    )
}

/// FNV-1a 64 bits, en hexadécimal : une clé de fichier stable sans recopier la branche.
pub fn journal_key(identity: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in identity.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Pourquoi l'aperçu n'ouvre aucun accord. Rien n'a été écrit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftRefusal {
    /// Des PR existent pour ce couple de branches (fermées comprises) : les retrouver, pas créer.
    Exists(usize),
    /// Le compte lu n'est pas celui qui a prouvé l'absence.
    AccountChanged { expected: String, actual: String },
    /// Hors du cas sûr : la raison dit lequel.
    Unsafe(String),
    Forbidden(String),
    /// Lecture incomplète : rien n'est décidé.
    Unknown(String),
}

impl DraftRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Exists(n) => tr_format!(
                "{n} pull request(s) already use this branch on GitHub, closed ones included. Nothing will be created: find it instead.",
                "{n} pull request(s) utilisent déjà cette branche sur GitHub, fermées comprises. Rien ne sera créé : retrouve-la plutôt."
            ),
            Self::AccountChanged { expected, actual } => tr_format!(
                "GitHub account changed ({expected} → {actual}). Nothing will be created.",
                "Compte GitHub changé ({expected} → {actual}). Rien ne sera créé."
            ),
            Self::Unsafe(e) => e.clone(),
            Self::Forbidden(e) => tr_format!("GitHub access denied: {e}", "Accès à GitHub refusé : {e}"),
            Self::Unknown(e) => tr_format!(
                "Not verified ({e}). Nothing will be created until GitHub answers.",
                "Non vérifié ({e}). Rien ne sera créé tant que GitHub n’a pas répondu."
            ),
        }
    }
}

fn unsafe_(en: &'static str, fr: &'static str) -> DraftRefusal {
    DraftRefusal::Unsafe(tr(en, fr).into())
}

impl From<Failure> for DraftRefusal {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Forbidden(e) => Self::Forbidden(e),
            Failure::Unavailable(e) => Self::Unknown(e),
            Failure::NotFound => Self::Unknown(
                tr("GitHub did not find the repository", "GitHub ne trouve pas le dépôt").into(),
            ),
        }
    }
}

/// Un SHA complet (SHA-1 ou SHA-256), seul accepté pour viser la tête exacte.
fn full_sha(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && is_sha(text)
}

/// Même commit : préfixe commun d'au moins 7 caractères, sans casse.
pub(super) fn same_sha(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    let n = a.len().min(b.len());
    n >= 7 && is_sha(&a) && is_sha(&b) && a[..n] == b[..n]
}

fn clean_title(title: &str) -> Option<String> {
    let title = title.trim();
    (!title.is_empty() && title.chars().count() <= TITLE_MAX && !title.chars().any(char::is_control))
        .then(|| title.to_string())
}

fn clean_body(body: &str) -> Option<String> {
    (body.chars().count() <= BODY_MAX && !body.chars().any(|c| c.is_control() && c != '\n'))
        .then(|| body.to_string())
}

/// Relit tout ce qui rend la création sûre, sans rien écrire. `Ok` : l'aperçu à confirmer.
pub async fn plan_draft(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    request: &DraftRequest,
) -> Result<DraftPlan, DraftRefusal> {
    let receipt = &request.receipt;
    // Rien n'est lu tant que la demande elle-même n'est pas dans le cas sûr.
    let (Some(title), Some(body)) = (clean_title(&request.title), clean_body(&request.body)) else {
        return Err(unsafe_(
            "The title or the description can’t be sent as is. Nothing was sent.",
            "Le titre ou la description ne peut pas être envoyé tel quel. Rien n’est parti.",
        ));
    };
    if !valid_branch(&receipt.branch) || !full_sha(&receipt.commit) || !is_sha(&receipt.base) {
        return Err(unsafe_(
            "The publication receipt doesn’t give a full commit and a usable branch.",
            "Le reçu de publication ne donne ni commit complet ni branche utilisable.",
        ));
    }
    if request.folder.is_none() || request.account.trim().is_empty() {
        return Err(unsafe_(
            "Find the pull request on GitHub first: the session folder and the account must be known.",
            "Retrouve d’abord la pull request sur GitHub : le dossier de la session et le compte doivent être connus.",
        ));
    }
    let mut reader = Reader { runner, tools, folder: request.folder.clone(), lab: None };

    // Un seul dépôt github.com parmi les remotes, et c'est celui du reçu.
    let remotes = reader.remotes(&receipt.remote).await.map_err(DraftRefusal::from)?;
    let mut repos: Vec<(String, String)> = Vec::new();
    for (_, owner, repo) in &remotes {
        if !repos.iter().any(|(o, r)| o.eq_ignore_ascii_case(owner) && r.eq_ignore_ascii_case(repo)) {
            repos.push((owner.clone(), repo.clone()));
        }
    }
    let head_repo = reader.repo_of(&receipt.remote).or_else(|| {
        remotes
            .iter()
            .find(|(name, _, _)| *name == receipt.remote.trim())
            .map(|(_, o, r)| (o.clone(), r.clone()))
    });
    let (owner, repo) = match (head_repo, repos.as_slice()) {
        (Some((o, r)), [(only_o, only_r)]) if o.eq_ignore_ascii_case(only_o) && r.eq_ignore_ascii_case(only_r) => (o, r),
        _ => {
            return Err(unsafe_(
                "Creating only the pull request needs exactly one github.com repository, the one the branch was pushed to.",
                "Créer seulement la pull request exige un seul dépôt github.com, celui où la branche a été poussée.",
            ));
        }
    };

    if let Some(host) = &reader.lab {
        return super::gitlab::plan(runner, tools, request, host, (owner, repo), title, body).await;
    }

    // Le compte de la preuve d'absence.
    let account = reader.account().await.map_err(DraftRefusal::from)?;
    if !account.eq_ignore_ascii_case(request.account.trim()) {
        return Err(DraftRefusal::AccountChanged { expected: request.account.trim().into(), actual: account });
    }

    // Le dépôt : identité exacte, ni fork ni archivé, droit d'écriture prouvé, visibilité connue.
    let info = reader.get(&format!("repos/{owner}/{repo}")).await.map_err(DraftRefusal::from)?;
    let same_name = info["full_name"]
        .as_str()
        .is_some_and(|n| n.eq_ignore_ascii_case(&format!("{owner}/{repo}")));
    let visibility = match (info["visibility"].as_str(), info["private"].as_bool()) {
        (Some(v @ ("public" | "private" | "internal")), _) => v.to_string(),
        (None, Some(true)) => "private".into(),
        (None, Some(false)) => "public".into(),
        _ => String::new(),
    };
    if !same_name
        || info["fork"].as_bool() != Some(false)
        || info["archived"].as_bool() != Some(false)
        || info["permissions"]["push"].as_bool() != Some(true)
        || visibility.is_empty()
    {
        return Err(unsafe_(
            "This repository isn’t the safe case: it must be the pushed repository itself (not a fork, not archived), with write access proven for this account.",
            "Ce dépôt n’est pas le cas sûr : il doit être le dépôt poussé lui-même (ni fork ni archivé), avec un droit d’écriture prouvé pour ce compte.",
        ));
    }
    let base = info["default_branch"].as_str().unwrap_or_default().to_string();
    if !valid_branch(&base) || base == receipt.branch {
        return Err(unsafe_(
            "The destination branch isn’t known.",
            "La branche de destination n’est pas connue.",
        ));
    }

    // La publication ordinaire cible la branche par défaut, qui peut elle-même
    // être la source d’une couche. Une telle création exige l’aperçu enfant.
    // `:` encodé : `gh` remplacerait `:branch`, `:owner` ou `:repo` (US75).
    let parents = reader.get(&format!(
        "repos/{owner}/{repo}/pulls?head={}&state=open&per_page=1",
        super::encode(&format!("{owner}:{base}")),
    )).await.map_err(DraftRefusal::from)?;
    match parents.as_array() {
        Some(list) if list.is_empty() => {}
        Some(_) => return Err(unsafe_(
            "The target is part of a stack. Preview the child pull request from its parent.",
            "La cible fait partie d’une pile. Prépare la PR enfant depuis sa parente.",
        )),
        None => return Err(unsafe_(
            "GitHub could not confirm whether the target belongs to a stack.",
            "GitHub ne permet pas de vérifier si la cible appartient à une pile.",
        )),
    }

    // La branche distante est exactement sur le commit du reçu.
    let branch = match reader.get(&format!("repos/{owner}/{repo}/branches/{}", receipt.branch)).await {
        Ok(v) => v,
        Err(Failure::NotFound) => {
            return Err(unsafe_(
                "The published branch isn’t on GitHub anymore.",
                "La branche publiée n’est plus sur GitHub.",
            ));
        }
        Err(f) => return Err(f.into()),
    };
    let remote_head = branch["commit"]["sha"].as_str().unwrap_or_default();
    if branch["name"].as_str() != Some(receipt.branch.as_str()) || !remote_head.eq_ignore_ascii_case(&receipt.commit) {
        return Err(unsafe_(
            "The branch on GitHub isn’t at the published commit anymore. Nothing will be created or overwritten.",
            "La branche sur GitHub n’est plus au commit publié. Rien ne sera créé ni écrasé.",
        ));
    }

    // La destination contient la base de la session, et la source lui apporte des commits.
    let compare = match reader
        .get(&format!("repos/{owner}/{repo}/compare/{}...{}", super::encode(&base).replace("%2F", "/"), receipt.commit))
        .await
    {
        Ok(v) => v,
        Err(Failure::NotFound) => {
            return Err(unsafe_("The destination branch isn’t known.", "La branche de destination n’est pas connue."));
        }
        Err(f) => return Err(f.into()),
    };
    let merge_base = compare["merge_base_commit"]["sha"].as_str().unwrap_or_default().to_string();
    let ahead_by = compare["ahead_by"].as_u64().unwrap_or(0);
    if !same_sha(&merge_base, &receipt.base)
        || !matches!(compare["status"].as_str(), Some("ahead" | "diverged"))
        || ahead_by == 0
    {
        return Err(unsafe_(
            "The default branch doesn’t contain the session base: the destination isn’t known. Nothing will be created.",
            "La branche par défaut ne contient pas la base de la session : la destination n’est pas connue. Rien ne sera créé.",
        ));
    }

    // Aucune PR pour ce couple, fermées comprises.
    let couple = (owner.clone(), repo.clone());
    let found = match reader.search(&couple, &couple, &receipt.branch).await {
        Ok(list) => list,
        Err(Failure::NotFound) => {
            return Err(DraftRefusal::Unknown(tr("GitHub did not find the repository", "GitHub ne trouve pas le dépôt").into()));
        }
        Err(f) => return Err(f.into()),
    };
    if !found.is_empty() {
        return Err(DraftRefusal::Exists(found.len()));
    }

    Ok(DraftPlan {
        host: FORGE_HOST.into(),
        task_id: receipt.task_id.clone(),
        receipt_seq: receipt.seq,
        owner,
        repo,
        head: receipt.branch.clone(),
        base,
        commit: remote_head.to_ascii_lowercase(),
        merge_base,
        ahead_by,
        files: receipt.files,
        title,
        body,
        ready: request.ready,
        account,
        visibility,
        tools: tools.clone(),
    })
}

// ---------- journal ----------

/// Un verrou exclusif tenu jusqu'à sa destruction.
pub struct JournalLock(#[allow(dead_code)] Box<dyn Send>);

impl JournalLock {
    pub fn new(guard: impl Send + 'static) -> Self {
        Self(Box::new(guard))
    }
}

/// Pourquoi le verrou n'est pas pris.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockError {
    /// Une autre fenêtre ou un autre processus crée déjà pour ce couple.
    Busy,
    /// Le journal n'est pas durable ou pas accessible : rien ne sera envoyé.
    Unavailable(String),
}

/// Le journal durable des créations, propre au profil. `save` ne rend la main qu'une fois le
/// texte sur disque ; `lock` est exclusif entre fenêtres et processus, et non bloquant.
pub trait DraftJournal: Send + Sync {
    fn lock(&self, key: &str) -> Result<JournalLock, LockError>;
    fn load(&self, key: &str) -> Result<Option<String>, String>;
    fn save(&self, key: &str, text: &str) -> Result<(), String>;
}

/// Où en est la création d'un couple de branches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DraftState {
    /// Intention écrite, envoi possiblement parti : l'issue reste à relire.
    Sending,
    /// Créée par Inser et relue.
    Created,
    /// Une PR du couple existe (trouvée, ou créée mais différente de l'aperçu) : plus aucun envoi.
    Exists,
    /// GitHub a refusé et la recherche complète prouve l'absence.
    NotCreated,
    /// Après une coupure, la recherche complète n'a rien trouvé : un nouvel accord peut renvoyer.
    Cleared,
}

/// Une ligne du journal, liée à l'identité du couple.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftRecord {
    pub version: u32,
    pub identity: String,
    pub task_id: String,
    pub receipt_seq: i64,
    pub commit: String,
    pub state: DraftState,
    #[serde(default)]
    pub number: Option<u64>,
    pub attempts: u32,
    pub updated_ms: i64,
}

/// Le journal d'un couple, s'il en a un ; `Err` : illisible ou trop récent (jamais réécrit).
pub fn read_record(journal: &dyn DraftJournal, plan: &DraftPlan) -> Result<Option<DraftRecord>, String> {
    let unreadable = || -> String {
        tr(
            "The pull request creation journal can’t be read. It was kept unchanged and nothing was sent.",
            "Le journal de création de pull request est illisible. Il reste inchangé et rien n’est parti.",
        )
        .into()
    };
    let Some(text) = journal.load(&plan.key()).map_err(|_| unreadable())? else { return Ok(None) };
    let value: Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
    if value["version"].as_u64().is_some_and(|v| v > u64::from(DRAFT_JOURNAL_VERSION)) {
        return Err(tr(
            "This creation was recorded by a newer version of Inser. Nothing was sent.",
            "Cette création a été enregistrée par une version plus récente d’Inser. Rien n’est parti.",
        )
        .into());
    }
    let record: DraftRecord = serde_json::from_value(value).map_err(|_| unreadable())?;
    if record.identity != plan.identity() {
        return Err(unreadable());
    }
    Ok(Some(record))
}

fn save(journal: &dyn DraftJournal, plan: &DraftPlan, record: &DraftRecord) -> Result<(), String> {
    let text = serde_json::to_string(record).map_err(|e| e.to_string())?;
    journal.save(&plan.key(), &text)
}

// ---------- garde d'écriture ----------

/// La seule écriture admise : `gh api --method POST --hostname github.com repos/{o}/{r}/pulls
/// --input -`, avec sur l'entrée standard exactement [`DraftPlan::payload`]. Indépendante de
/// [`read_only`], qui continue de tout refuser hors lecture.
pub fn draft_write_only(tools: &ForgeTools, request: &ExecRequest, plan: &DraftPlan) -> Result<(), String> {
    let endpoint = format!("repos/{}/{}/pulls", plan.owner, plan.repo);
    let expected = ["api", "--method", "POST", "--hostname", FORGE_HOST, endpoint.as_str(), "--input", "-"];
    let body = request.stdin.as_deref().and_then(|b| serde_json::from_slice::<Value>(b).ok());
    let allowed = request.program == tools.gh
        && *tools == plan.tools
        && request.args.iter().map(String::as_str).eq(expected)
        && body.as_ref() == Some(&plan.payload());
    if allowed {
        Ok(())
    } else {
        Err(tr(
            "Refused: only the reviewed draft pull request can be sent",
            "Refusé : seule la pull request brouillon relue peut être envoyée",
        )
        .into())
    }
}

/// Une création en cours dans ce processus, libérée à sa destruction.
static ACTIVE: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(crate) struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            active.retain(|k| *k != self.0);
        }
    }
}

/// Réserve `key` pour ce processus ; `None` si une création de ce couple est déjà en cours.
pub(crate) fn claim(key: &str) -> Option<Claim> {
    let mut active = ACTIVE.lock().ok()?;
    if active.iter().any(|k| k == key) {
        return None;
    }
    active.push(key.into());
    Some(Claim(key.into()))
}

// ---------- création ----------

/// L'issue d'un clic sur « Créer le brouillon ».
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftOutcome {
    /// Envoyée puis relue : l'unique PR du couple, dans l'état demandé, tête au commit, destination
    /// prévue.
    Created(PrSnapshot),
    /// Une PR du couple existe déjà (trouvée par la recherche, ou différente de l'aperçu) ; rien
    /// n'a été renvoyé. Son état réel est celui de la relecture.
    Found(PrSnapshot),
    /// Plusieurs PR pour ce couple : rien n'est choisi.
    Several(Vec<PrSnapshot>),
    /// GitHub a refusé et la recherche prouve l'absence : aucune PR. Un nouvel aperçu peut réessayer.
    NotCreated(String),
    /// La requête a pu atteindre GitHub : rien n'est renvoyé, la recherche reprendra.
    Uncertain(String),
    /// Quelque chose a changé depuis l'aperçu : rien n'est parti.
    Changed(String),
    /// Conditions non réunies (statut, profil, preuve, journal) : rien n'est parti.
    Refused(String),
    /// Une autre création de ce couple est en cours.
    Busy,
}

impl DraftOutcome {
    /// Les phrases de l'issue, avec les mots de la forge.
    pub(super) fn spoken(self, kind: ForgeKind) -> Self {
        match self {
            Self::NotCreated(e) => Self::NotCreated(kind.words(e)),
            Self::Uncertain(e) => Self::Uncertain(kind.words(e)),
            Self::Changed(e) => Self::Changed(kind.words(e)),
            Self::Refused(e) => Self::Refused(kind.words(e)),
            other => other,
        }
    }
}

/// Envoie la seule création du brouillon confirmé, si l'état relu est toujours celui de l'aperçu.
pub async fn create_draft(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    journal: &dyn DraftJournal,
    request: &DraftRequest,
    confirmed: &DraftPlan,
    now_ms: i64,
) -> DraftOutcome {
    create(runner, tools, journal, request, confirmed, now_ms).await.spoken(ForgeKind::of_host(&confirmed.host))
}

async fn create(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    journal: &dyn DraftJournal,
    request: &DraftRequest,
    confirmed: &DraftPlan,
    now_ms: i64,
) -> DraftOutcome {
    // Aucun basculement d'outils (doubles ↔ réels) ni de reçu entre l'aperçu et le clic.
    if *tools != confirmed.tools {
        return DraftOutcome::Refused(
            tr(
                "The GitHub tools changed since the preview. Nothing was sent.",
                "Les outils GitHub ont changé depuis l’aperçu. Rien n’est parti.",
            )
            .into(),
        );
    }
    if request.receipt.task_id != confirmed.task_id || request.receipt.seq != confirmed.receipt_seq {
        return changed();
    }
    let key = confirmed.key();
    let Some(_claim) = claim(&key) else { return DraftOutcome::Busy };
    let _lock = match journal.lock(&key) {
        Ok(lock) => lock,
        Err(LockError::Busy) => return DraftOutcome::Busy,
        Err(LockError::Unavailable(e)) => return DraftOutcome::Refused(e),
    };
    let record = match read_record(journal, confirmed) {
        Ok(record) => record,
        Err(e) => return DraftOutcome::Refused(e),
    };
    let ctx = Settle { runner, tools, journal, plan: confirmed, folder: request.folder.clone(), now_ms };
    let attempts = match record {
        // L'issue d'un envoi précédent est inconnue : chercher d'abord, ne jamais renvoyer.
        Some(record) if record.state == DraftState::Sending => return ctx.settle(record, Sent::Incident).await,
        // Une PR du couple est connue : la relire, ne jamais en créer une autre.
        Some(record) if matches!(record.state, DraftState::Created | DraftState::Exists) => {
            return ctx.settle(record, Sent::Known).await;
        }
        Some(record) if record.attempts >= MAX_ATTEMPTS => {
            return DraftOutcome::Refused(
                tr(
                    "Too many attempts for this branch. Nothing was sent: create the pull request on GitHub.",
                    "Trop de tentatives pour cette branche. Rien n’est parti : crée la pull request sur GitHub.",
                )
                .into(),
            );
        }
        Some(record) => record.attempts,
        None => 0,
    };

    // Tout est relu au clic : l'envoi n'a lieu que pour l'état exact de l'aperçu.
    match plan_draft(runner, tools, request).await {
        Ok(fresh) if fresh == *confirmed => {}
        Ok(_) => return changed(),
        Err(DraftRefusal::Unknown(e) | DraftRefusal::Forbidden(e)) => {
            return DraftOutcome::Refused(DraftRefusal::Unknown(e).text());
        }
        Err(refusal) => {
            return DraftOutcome::Changed(tr_format!(
                "{} Review the preview again.",
                "{} Relis l’aperçu.",
                refusal.text()
            ));
        }
    }

    // L'instance se vérifie avant l'intention : un hôte détourné n'en laisse aucune.
    let gitlab = ForgeKind::of_host(&confirmed.host) == ForgeKind::GitLab;
    let mut lab = match if gitlab { super::gitlab::Lab::open(runner, tools, &confirmed.host).await.map(Some) } else { Ok(None) } {
        Ok(lab) => lab,
        Err(f) => return DraftOutcome::Refused(DraftRefusal::from(f).text()),
    };
    let exec = draft_request(confirmed);
    if let (None, Err(e)) = (&lab, draft_write_only(tools, &exec, confirmed)) {
        return DraftOutcome::Refused(e);
    }
    // L'intention atteint le disque avant l'envoi ; sinon rien ne part.
    let record = DraftRecord {
        version: DRAFT_JOURNAL_VERSION,
        identity: confirmed.identity(),
        task_id: confirmed.task_id.clone(),
        receipt_seq: confirmed.receipt_seq,
        commit: confirmed.commit.clone(),
        state: DraftState::Sending,
        number: None,
        attempts: attempts + 1,
        updated_ms: now_ms,
    };
    if save(journal, confirmed, &record).is_err() {
        return DraftOutcome::Refused(
            tr(
                "The creation couldn’t be recorded in the profile. Nothing was sent.",
                "La création n’a pas pu être enregistrée dans le profil. Rien n’est parti.",
            )
            .into(),
        );
    }
    let sent = match &mut lab {
        Some(lab) => super::gitlab::create(lab, confirmed).await,
        None => send(runner, &exec).await,
    };
    ctx.settle(record, sent).await
}

fn changed() -> DraftOutcome {
    DraftOutcome::Changed(
        tr(
            "The publication, the branch or the repository changed since the preview. Nothing was sent: review it again.",
            "La publication, la branche ou le dépôt a changé depuis l’aperçu. Rien n’est parti : relis-le.",
        )
        .into(),
    )
}

/// La seule requête d'écriture : les champs relus sur l'entrée standard, aucun argument libre.
fn draft_request(plan: &DraftPlan) -> ExecRequest {
    let endpoint = format!("repos/{}/{}/pulls", plan.owner, plan.repo);
    let mut request = ExecRequest::new(plan.tools.gh.clone(), std::env::temp_dir())
        .args(["api", "--method", "POST", "--hostname", FORGE_HOST, endpoint.as_str(), "--input", "-"]);
    request.env = vec![
        ("GH_PROMPT_DISABLED".into(), "1".into()),
        ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
        ("NO_COLOR".into(), "1".into()),
    ];
    request.stdin = Some(plan.payload().to_string().into_bytes());
    request.timeout = Some(GH_DEADLINE);
    request
}

/// Ce que la réponse à l'envoi permet de dire, avant toute relecture.
pub(super) enum Sent {
    /// GitHub a répondu sans erreur (numéro lu, s'il l'est). Rien n'est cru avant relecture.
    Answered(Option<u64>),
    /// Refus net (HTTP 4xx, programme absent) : la requête n'a rien créé.
    Refused(String),
    /// Délai, coupure, erreur serveur : la requête a pu aboutir.
    Ambiguous(String),
    /// Reprise d'une intention dont l'issue est inconnue : rien n'est envoyé.
    Incident,
    /// Une PR du couple est déjà connue du journal : rien n'est envoyé.
    Known,
}

async fn send(runner: &dyn ForgeRunner, request: &ExecRequest) -> Sent {
    let out = match runner.exec(request).await {
        Ok(out) => out,
        Err(BackendError::ProgramNotFound(_)) => {
            return Sent::Refused(tr("gh was not found", "gh est introuvable").into());
        }
        Err(_) => return Sent::Ambiguous(tr("GitHub could not be reached", "GitHub n’a pas pu être joint").into()),
    };
    if out.timed_out || out.cancelled {
        return Sent::Ambiguous(tr_format!(
            "GitHub did not respond within {} s",
            "GitHub n’a pas répondu en {} s",
            GH_DEADLINE.as_secs()
        ));
    }
    if out.success() {
        let number = serde_json::from_slice::<Value>(&out.stdout).ok().and_then(|v| v["number"].as_u64());
        return Sent::Answered(number);
    }
    refusal_of(&out)
}

/// La sortie d'erreur n'est jamais recopiée : seul le code HTTP est interprété.
fn refusal_of(out: &ExecOutput) -> Sent {
    let all = out.stderr_text().to_ascii_lowercase();
    let code = all
        .match_indices("http 4")
        .find_map(|(i, _)| all.get(i + 5..i + 8).filter(|c| c.bytes().all(|b| b.is_ascii_digit())).map(str::to_string));
    match code.as_deref() {
        Some("401" | "403") => Sent::Refused(tr("GitHub denied access", "GitHub a refusé l’accès").into()),
        Some("404") => Sent::Refused(tr("GitHub did not find the repository", "GitHub ne trouve pas le dépôt").into()),
        // Un dépôt privé sans offre payante : l'autre choix marche.
        Some("422") if all.contains("draft pull requests are not supported") => Sent::Refused(
            tr(
                "this repository does not support draft pull requests, choose “Ready for review”",
                "ce dépôt n’accepte pas les pull requests brouillon, choisis « Prête pour la revue »",
            )
            .into(),
        ),
        Some("422") => Sent::Refused(tr("GitHub rejected the request", "GitHub a rejeté la requête").into()),
        Some(c) => Sent::Refused(tr_format!("GitHub refused (HTTP {c})", "GitHub a refusé (HTTP {c})")),
        None => Sent::Ambiguous(match out.code {
            Some(code) => tr_format!("gh: exit code {code}", "gh : code {code}"),
            None => tr("gh: no response", "gh : aucune réponse").into(),
        }),
    }
}

/// Relit l'issue : la recherche du couple, puis chaque PR trouvée, avant toute affirmation.
struct Settle<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
    journal: &'a dyn DraftJournal,
    plan: &'a DraftPlan,
    folder: Option<PathBuf>,
    now_ms: i64,
}

impl Settle<'_> {
    fn uncertain(&self, why: &str) -> DraftOutcome {
        DraftOutcome::Uncertain(tr_format!(
            "GitHub didn’t confirm the creation ({why}). Nothing will be sent again: find the pull request on GitHub.",
            "GitHub n’a pas confirmé la création ({why}). Rien ne sera renvoyé : retrouve la pull request sur GitHub."
        ))
    }

    fn record(&self, mut record: DraftRecord, state: DraftState, number: Option<u64>) {
        record.state = state;
        record.number = number.or(record.number);
        record.updated_ms = self.now_ms;
        // Un échec ici laisse l'intention en place : la prochaine reprise cherchera d'abord.
        let _ = save(self.journal, self.plan, &record);
    }

    async fn settle(&self, record: DraftRecord, sent: Sent) -> DraftOutcome {
        let plan = self.plan;
        let couple = (plan.owner.clone(), plan.repo.clone());
        let kind = ForgeKind::of_host(&plan.host);
        let lab = (kind == ForgeKind::GitLab).then(|| plan.host.clone());
        let reader = Reader { runner: self.runner, tools: self.tools, folder: self.folder.clone(), lab };
        let mut refs = match reader.search(&couple, &couple, &plan.head).await {
            Ok(list) => list,
            Err(Failure::Forbidden(e) | Failure::Unavailable(e)) => return self.uncertain(&e),
            Err(Failure::NotFound) => {
                return self.uncertain(tr("repository not found", "dépôt introuvable"));
            }
        };
        let answered = match &sent {
            Sent::Answered(n) => *n,
            _ => None,
        };
        for number in [answered, record.number].into_iter().flatten() {
            let pr = match kind {
                ForgeKind::GitHub => PrRef::github(&plan.owner, &plan.repo, number),
                ForgeKind::GitLab => PrRef::gitlab(&plan.host, &format!("{}/{}", plan.owner, plan.repo), number),
            };
            if let Some(pr) = pr {
                if !refs.iter().any(|p| p.same(&pr)) {
                    refs.push(pr);
                }
            }
        }
        let mut found: Vec<PrSnapshot> = Vec::new();
        for pr in &refs {
            match reread(self.runner, self.tools, pr, &plan.account, self.now_ms).await {
                Ok(Some(s)) if same_source(&s, &couple, &plan.head) => found.push(s),
                Ok(_) => {}
                Err(Failure::Forbidden(e) | Failure::Unavailable(e)) => return self.uncertain(&e),
                Err(Failure::NotFound) => {}
            }
        }
        match (found.len(), sent) {
            (0, Sent::Refused(e)) => {
                self.record(record, DraftState::NotCreated, None);
                DraftOutcome::NotCreated(tr_format!(
                    "Not created: {e}. GitHub has no pull request for this branch.",
                    "Non créée : {e}. GitHub n’a aucune pull request pour cette branche."
                ))
            }
            (0, Sent::Incident) => {
                self.record(record, DraftState::Cleared, None);
                DraftOutcome::NotCreated(
                    tr(
                        "No pull request was found after the interruption. Nothing was sent again: review the preview and confirm again to create it.",
                        "Aucune pull request trouvée après l’interruption. Rien n’a été renvoyé : relis l’aperçu et confirme de nouveau pour la créer.",
                    )
                    .into(),
                )
            }
            (0, Sent::Ambiguous(e)) => self.uncertain(&e),
            (0, _) => self.uncertain(tr("not visible on GitHub yet", "pas encore visible sur GitHub")),
            (1, sent) => {
                let s = found.remove(0);
                let ours = matches!(sent, Sent::Answered(Some(n)) if n == s.pr.number);
                let exact = s.is_draft != plan.ready
                    && s.state == "OPEN"
                    && s.base_ref == plan.base
                    && s.head_sha.eq_ignore_ascii_case(&plan.commit);
                if ours && exact {
                    self.record(record, DraftState::Created, Some(s.pr.number));
                    DraftOutcome::Created(s)
                } else {
                    let state = if record.state == DraftState::Created { DraftState::Created } else { DraftState::Exists };
                    self.record(record, state, Some(s.pr.number));
                    DraftOutcome::Found(s)
                }
            }
            (_, _) => {
                self.record(record, DraftState::Exists, None);
                DraftOutcome::Several(found)
            }
        }
    }
}

#[cfg(test)]
mod tests;
