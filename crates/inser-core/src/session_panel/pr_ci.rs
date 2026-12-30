//! US12 · La CI de la révision courante d'une PR liée (T062, T063).
//!
//! Contrat `003-github/contracts/github.md#us12` :
//! - la cible est une PR qualifiée (hôte, dépôt de base, numéro), le compte qui la lit et la
//!   révision complète montrée par la fiche ([`CiTarget`]) ; aucun nom de branche n'est déduit ;
//! - une lecture ([`read`]) relit le compte, puis la PR (tête, fusion provisoire, base), les
//!   contrôles (`check-runs`, tous les essais) et les statuts de commit paginés de la tête, ceux
//!   de la fusion provisoire, les règles connues de la base, puis relit la PR : si la tête a
//!   changé pendant la lecture, ses résultats restent ceux de l'ancienne révision ;
//! - chaque résultat doit porter la révision demandée, sinon il n'est pas agrégé ;
//! - l'historique ([`CiHistory`]) range les résultats par révision, ignore une réponse plus
//!   ancienne que l'état connu et ne crée qu'une alerte par contrôle, essai et transition ;
//! - une absence de résultat, une liste tronquée ou des règles illisibles ne sont jamais vertes.
//!
//! Seules des lectures partent : `gh api --method GET --hostname github.com --include <chemin>`
//! (contrôle [`read_only`]), avec un délai par appel, un nombre de pages borné et une taille de
//! réponse bornée. Les en-têtes servent au quota (`X-RateLimit-*`, `Retry-After`) et à la
//! pagination (`Link`). L'extrait d'un contrôle en échec est son titre et son résumé, nettoyés et
//! bornés. GitHub Actions n'en donne pas : [`read_with_logs`] y joint la fin du journal du job.
//! Sinon un lien GitHub le remplace. Aucune sortie brute
//! de `gh` n'est rapportée.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::forge::ForgeKind;
use super::pr_link::{FORGE_HOST, ForgeRunner, ForgeTools, PrRef, read_only};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

/// Délai de chaque appel, réseau compris.
const DEADLINE: Duration = super::GH_DEADLINE;
/// Résultats par page (maximum de GitHub).
pub const PER_PAGE: usize = 100;
/// Pages de `check-runs` lues au plus pour une révision.
pub const MAX_RUN_PAGES: u32 = 5;
/// Pages de statuts lues au plus pour une révision.
pub const MAX_STATUS_PAGES: u32 = 3;
/// Une réponse plus grande est refusée.
pub const MAX_BODY: usize = 8 * 1024 * 1024;
/// Longueur d'un extrait, en caractères.
pub const EXCERPT_CHARS: usize = 600;
const EXCERPT_LINES: usize = 12;
/// Longueur d'un nom de contrôle, en caractères.
pub const NAME_CHARS: usize = 120;
/// Révisions gardées par suivi (la courante comprise).
pub const MAX_REVISIONS: usize = 6;
/// Alertes gardées par suivi.
pub const MAX_ALERTS: usize = 32;
/// Relecture tant qu'un contrôle bloquant est en cours.
pub const POLL_MS: u64 = 60_000;
/// Relecture entière quand tout est terminé.
pub const SETTLED_MS: u64 = 300_000;
/// Entre deux relectures entières, la tête seule est relue ([`read_head`], une requête) : un
/// nouveau commit se voit en une minute au plus.
pub const HEAD_MS: u64 = 60_000;
/// Attente maximale entre deux essais après une forge indisponible.
pub const BACKOFF_MAX_MS: u64 = 900_000;
/// Attente après un quota atteint sans date de remise à zéro.
pub const LIMIT_WAIT_MS: u64 = 300_000;

// ---------- identité ----------

/// Une révision complète (SHA-1 ou SHA-256 en hexadécimal).
pub fn full_sha(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 100
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Ce que suit une fiche : la PR qualifiée, le compte qui l'a lue et la révision de tête
/// montrée au départ du suivi.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CiTarget {
    pub pr: PrRef,
    pub account: String,
    pub head_sha: String,
}

impl CiTarget {
    /// Une cible lisible, avec un compte et une révision complète ; sinon le motif.
    pub fn new(pr: &PrRef, account: &str, head_sha: &str) -> Result<Self, String> {
        let kind = pr.kind();
        if !pr.is_valid() {
            return Err(tr(
                "Only github.com pull requests can be followed",
                "Seules les pull requests de github.com peuvent être suivies",
            )
            .into());
        }
        let known = if kind == ForgeKind::GitHub { valid_login(account) } else { kind.valid_login(account) };
        if !known {
            return Err(kind.words(tr(
                "The GitHub account is unknown",
                "Le compte GitHub est inconnu",
            )));
        }
        if !full_sha(head_sha) {
            return Err(kind.words(tr(
                "The pull request revision is incomplete. Read the pull request again",
                "La révision de la pull request est incomplète. Relis la pull request",
            )));
        }
        Ok(Self {
            pr: pr.clone(),
            account: account.into(),
            head_sha: head_sha.to_ascii_lowercase(),
        })
    }

    /// Un suivi est partagé par PR et compte, quelle que soit la révision.
    pub fn key(&self) -> String {
        format!("{}@{}", self.pr.key(), self.account.to_ascii_lowercase())
    }

    /// La page des contrôles de la PR : le lien quand aucun autre n'est sûr.
    pub fn checks_url(&self) -> String {
        let page = if self.pr.kind() == ForgeKind::GitHub { "checks" } else { "pipelines" };
        format!("{}/{page}", self.pr.url())
    }
}

// ---------- observations ----------

/// D'où vient un résultat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CheckSource {
    /// `check-runs` (GitHub Actions, applications GitHub).
    Run,
    /// Statut de commit (`statuses`).
    Status,
}

/// La révision évaluée : la tête de la PR ou son commit de fusion provisoire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tested {
    Head,
    Merge,
}

/// Ce qu'un résultat permet d'agréger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    Pending,
    Passed,
    Failed,
    Unknown,
}

/// Un contrôle (ou un essai d'un contrôle) sur une révision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiCheck {
    pub source: CheckSource,
    pub name: String,
    /// Application qui le publie (`github-actions`…), si connue.
    pub app: Option<String>,
    pub app_id: Option<i64>,
    /// Identifiant GitHub du check run ou du statut : un nouvel essai en a un nouveau.
    pub id: u64,
    /// Rang de cet essai parmi ceux du même contrôle (1 = le premier).
    pub attempt: u32,
    pub attempts: u32,
    /// État brut borné (`queued`, `in_progress`, `completed`, `pending`…).
    pub status: String,
    pub conclusion: Option<String>,
    pub outcome: CheckOutcome,
    /// Requis par les règles de la base ; `None` : règles illisibles.
    pub required: Option<bool>,
    /// La révision réellement évaluée (complète).
    pub sha: String,
    pub tested: Tested,
    /// Le lien du run sur github.com, ou la page des contrôles de la PR.
    pub url: String,
    /// Titre et résumé du contrôle en échec, ou la fin de son journal ([`read_with_logs`]),
    /// nettoyés et bornés.
    pub excerpt: Option<String>,
    pub completed_at: Option<String>,
}

impl CiCheck {
    /// Le contrôle, tous essais confondus.
    pub fn identity(&self) -> String {
        let source = match self.source {
            CheckSource::Run => "run",
            CheckSource::Status => "status",
        };
        format!("{source}:{}:{}", self.app_id.unwrap_or(0), self.name)
    }

    /// Cet essai du contrôle.
    pub fn attempt_key(&self) -> String {
        format!("{}#{}", self.identity(), self.id)
    }

    /// Le dernier essai connu de ce contrôle.
    pub fn latest(&self) -> bool {
        self.attempt == self.attempts
    }
}

/// Un contrôle exigé par la base (protection de branche ou règle de dépôt).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequiredCheck {
    pub context: String,
    /// Application imposée ; `None` ou `-1` : toute application.
    pub app_id: Option<i64>,
}

/// Les contrôles requis de la base, ou pourquoi ils sont inconnus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Required {
    Known(Vec<RequiredCheck>),
    Unknown(String),
}

impl Required {
    fn flag(&self, check: &CiCheck) -> Option<bool> {
        match self {
            Self::Unknown(_) => None,
            Self::Known(set) => {
                let mut flag = Some(false);
                for q in set.iter().filter(|q| q.context == check.name) {
                    match (q.app_id, check.source) {
                        (None | Some(-1), _) => return Some(true),
                        // Un statut du même nom n'identifie pas l'application émettrice.
                        // Il peut empêcher le vert mais ne prouve pas l'exigence.
                        (Some(_), CheckSource::Status) => flag = None,
                        (Some(id), CheckSource::Run) if check.app_id == Some(id) => {
                            return Some(true);
                        }
                        _ => {}
                    }
                }
                flag
            }
        }
    }
}

/// Les résultats lus pour une révision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionChecks {
    pub sha: String,
    pub tested: Tested,
    pub checks: Vec<CiCheck>,
    /// Toutes les pages lues et chaque résultat rattaché à cette révision.
    pub complete: bool,
}

/// Ce qu'une lecture a observé.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    /// La tête de la PR relue en fin de lecture.
    pub head: String,
    pub base_ref: String,
    /// `open`, `closed`, `merged`.
    pub state: String,
    pub revisions: Vec<RevisionChecks>,
    pub required: Required,
}

/// Ce qu'une lecture a donné.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CiOutcome {
    Observed(Observation),
    /// Quota de lecture atteint.
    Limited(String),
    Unavailable(String),
    Forbidden(String),
    /// `gh` lit maintenant avec un autre compte : rien n'est lu pour lui.
    AccountChanged(String),
}

/// Une lecture numérotée : un numéro plus petit que l'état connu est une réponse ancienne.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiReading {
    pub target: CiTarget,
    pub seq: u64,
    pub read_at_ms: i64,
    pub outcome: CiOutcome,
    /// Aucune lecture avant cette date (quota, `Retry-After`).
    pub not_before_ms: Option<i64>,
}

// ---------- historique ----------

/// Les derniers résultats d'une révision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionRecord {
    pub sha: String,
    pub tested: Tested,
    pub checks: Vec<CiCheck>,
    pub complete: bool,
    pub seq: u64,
    pub read_at_ms: i64,
}

/// L'état de la dernière lecture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CiStatus {
    /// Rien encore lu.
    #[default]
    Pending,
    Fresh,
    Limited(String),
    Unavailable(String),
    Forbidden(String),
    AccountChanged(String),
}

/// Une alerte interne : un contrôle bloquant vient d'échouer sur la tête courante.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiAlert {
    /// Révision, contrôle, essai et transition.
    pub key: String,
    pub sha: String,
    pub name: String,
    pub attempt: u32,
    pub url: String,
    pub required: Option<bool>,
    pub at_ms: i64,
}

/// L'agrégat de la tête courante.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Au moins un échec (bloquant ou non).
    Failing,
    /// Un contrôle bloquant en cours ou un contrôle requis attendu.
    Pending,
    /// Rien ne permet de conclure : aucun résultat, liste incomplète, règles illisibles.
    Unknown,
    /// Tous les contrôles requis connus ont réussi, rien n'a échoué.
    Passing,
}

/// Ce que la fiche montre de la tête courante.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiSummary {
    pub head: Option<String>,
    pub verdict: Verdict,
    /// Derniers essais en échec, requis ou au caractère requis inconnu.
    pub blocking: Vec<CiCheck>,
    pub failing_optional: Vec<CiCheck>,
    /// Derniers essais en cours ou à l'issue inconnue.
    pub pending: Vec<CiCheck>,
    pub passed: Vec<CiCheck>,
    /// Contrôles requis sans aucun résultat sur la tête.
    pub missing_required: Vec<String>,
    /// Derniers essais sur le commit de fusion provisoire (informatif).
    pub merge: Vec<CiCheck>,
    pub required_known: bool,
    pub complete: bool,
    /// Lecture fraîche, complète, règles connues, contrôles requis présents et réussis.
    pub merge_ready: bool,
}

/// Les observations d'un suivi : une PR et un compte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiHistory {
    pub target: CiTarget,
    /// La tête courante ; `None` avant la première lecture.
    pub head: Option<String>,
    head_seq: u64,
    pub revisions: Vec<RevisionRecord>,
    pub required: Option<Required>,
    required_seq: u64,
    pub status: CiStatus,
    status_seq: u64,
    /// Date de la lecture qui a donné `status`.
    pub status_at_ms: Option<i64>,
    /// Date de la dernière lecture réussie.
    pub last_read_ms: Option<i64>,
    pub not_before_ms: Option<i64>,
    /// Lectures en échec d'affilée.
    pub failures: u32,
    pub alerts: Vec<CiAlert>,
    alerted: BTreeSet<String>,
}

impl CiHistory {
    pub fn new(target: CiTarget) -> Self {
        Self {
            target,
            head: None,
            head_seq: 0,
            revisions: Vec::new(),
            required: None,
            required_seq: 0,
            status: CiStatus::Pending,
            status_seq: 0,
            status_at_ms: None,
            last_read_ms: None,
            not_before_ms: None,
            failures: 0,
            alerts: Vec::new(),
            alerted: BTreeSet::new(),
        }
    }

    /// Prend en compte une lecture ; rend les nouvelles alertes. Une lecture d'une autre
    /// cible est ignorée ; une réponse plus ancienne ne remplace ni la tête, ni l'état, ni les
    /// résultats déjà connus d'une révision.
    pub fn apply(&mut self, reading: &CiReading) -> Vec<CiAlert> {
        if reading.target.key() != self.target.key() {
            return Vec::new();
        }
        let newer_status = reading.seq > self.status_seq;
        if !newer_status
            && matches!(
                self.status,
                CiStatus::AccountChanged(_) | CiStatus::Forbidden(_)
            )
        {
            return Vec::new();
        }
        if newer_status {
            self.status_seq = reading.seq;
            self.status_at_ms = Some(reading.read_at_ms);
            self.not_before_ms = reading.not_before_ms;
        }
        let observation = match &reading.outcome {
            CiOutcome::Observed(o) => o,
            other => {
                if newer_status {
                    self.status = match other {
                        CiOutcome::Limited(e) => CiStatus::Limited(e.clone()),
                        CiOutcome::Unavailable(e) => CiStatus::Unavailable(e.clone()),
                        CiOutcome::Forbidden(e) => CiStatus::Forbidden(e.clone()),
                        CiOutcome::AccountChanged(a) => CiStatus::AccountChanged(a.clone()),
                        CiOutcome::Observed(_) => unreachable!(),
                    };
                    if matches!(
                        other,
                        CiOutcome::Forbidden(_) | CiOutcome::AccountChanged(_)
                    ) {
                        self.alerts.clear();
                        self.alerted.clear();
                        self.revisions.clear();
                        self.head = None;
                        self.required = None;
                        self.last_read_ms = None;
                        self.head_seq = reading.seq;
                        self.required_seq = reading.seq;
                    }
                    if matches!(other, CiOutcome::Limited(_)) {
                        if self.not_before_ms.is_none() {
                            self.not_before_ms = Some(reading.read_at_ms + LIMIT_WAIT_MS as i64);
                        }
                    } else {
                        self.failures = self.failures.saturating_add(1);
                    }
                }
                return Vec::new();
            }
        };
        if newer_status {
            self.status = CiStatus::Fresh;
            self.failures = 0;
            self.last_read_ms = Some(reading.read_at_ms);
        }
        if reading.seq > self.head_seq {
            self.head = Some(observation.head.to_ascii_lowercase());
            self.head_seq = reading.seq;
        }
        if reading.seq > self.required_seq {
            self.required = Some(observation.required.clone());
            self.required_seq = reading.seq;
        }
        let mut updated: Vec<(String, Tested)> = Vec::new();
        for rev in &observation.revisions {
            let found = self
                .revisions
                .iter_mut()
                .find(|r| r.sha == rev.sha && r.tested == rev.tested);
            let record = RevisionRecord {
                sha: rev.sha.clone(),
                tested: rev.tested,
                checks: rev.checks.clone(),
                complete: rev.complete,
                seq: reading.seq,
                read_at_ms: reading.read_at_ms,
            };
            match found {
                Some(r) if r.seq >= reading.seq => continue,
                Some(r) => *r = record,
                None => self.revisions.push(record),
            }
            updated.push((rev.sha.clone(), rev.tested));
        }
        self.trim();
        // Alerte : seulement pour la tête courante, mise à jour par cette lecture.
        let Some(head) = self.head.clone() else {
            return Vec::new();
        };
        if !newer_status
            || !updated
                .iter()
                .any(|(sha, tested)| *sha == head && *tested == Tested::Head)
        {
            return Vec::new();
        }
        let failed: Vec<CiCheck> = self
            .current()
            .map(|r| {
                r.checks
                    .iter()
                    .filter(|c| {
                        c.latest() && c.outcome == CheckOutcome::Failed && c.required != Some(false)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let mut fresh = Vec::new();
        for check in failed {
            let key = format!("{head}|{}|failed", check.attempt_key());
            if !self.alerted.insert(key.clone()) {
                continue;
            }
            fresh.push(CiAlert {
                key,
                sha: head.clone(),
                name: check.name.clone(),
                attempt: check.attempt,
                url: check.url.clone(),
                required: check.required,
                at_ms: reading.read_at_ms,
            });
        }
        self.alerts.extend(fresh.iter().cloned());
        if self.alerts.len() > MAX_ALERTS {
            let cut = self.alerts.len() - MAX_ALERTS;
            self.alerts.drain(..cut);
        }
        fresh
    }

    /// La tête courante et sa fusion provisoire d'abord, puis les révisions les plus récentes.
    fn trim(&mut self) {
        let head = self.head.clone();
        self.revisions.sort_by(|a, b| {
            let current = |r: &RevisionRecord| head.as_deref() == Some(r.sha.as_str());
            current(b).cmp(&current(a)).then(b.seq.cmp(&a.seq))
        });
        self.revisions.truncate(MAX_REVISIONS);
        self.alerted
            .retain(|key| self.revisions.iter().any(|r| key.starts_with(&r.sha)));
    }

    /// Têtes de la dernière lecture aboutie uniquement, avant et après
    /// les contrôles. Les anciennes lectures et la fusion en sont exclues.
    pub fn read_heads(&self) -> impl Iterator<Item = &str> {
        self.revisions.iter()
            .filter(|r| r.tested == Tested::Head && r.seq == self.status_seq)
            .map(|r| r.sha.as_str())
            .chain(self.head.as_deref())
            .filter(|_| self.status == CiStatus::Fresh)
    }

    /// Les résultats de la tête courante, s'ils ont été lus.
    pub fn current(&self) -> Option<&RevisionRecord> {
        let head = self.head.as_deref()?;
        self.revisions
            .iter()
            .find(|r| r.sha == head && r.tested == Tested::Head && r.seq == self.head_seq)
    }

    /// Les révisions remplacées : historiques, jamais agrégées.
    pub fn earlier(&self) -> impl Iterator<Item = &RevisionRecord> {
        let head = self.head.clone();
        self.revisions
            .iter()
            .filter(move |r| r.tested == Tested::Head && head.as_deref() != Some(r.sha.as_str()))
    }

    /// Le commit de fusion provisoire lu avec la tête courante.
    fn merge_record(&self) -> Option<&RevisionRecord> {
        let current = self.current()?;
        self.revisions
            .iter()
            .find(|r| r.tested == Tested::Merge && r.seq == current.seq)
    }

    /// L'agrégat conservateur de la tête courante.
    pub fn summary(&self) -> CiSummary {
        let mut out = CiSummary {
            head: self.head.clone(),
            verdict: Verdict::Unknown,
            blocking: Vec::new(),
            failing_optional: Vec::new(),
            pending: Vec::new(),
            passed: Vec::new(),
            missing_required: Vec::new(),
            merge: self
                .merge_record()
                .map(|r| r.checks.iter().filter(|c| c.latest()).cloned().collect())
                .unwrap_or_default(),
            required_known: matches!(self.required, Some(Required::Known(_))),
            complete: false,
            merge_ready: false,
        };
        let current = self.current();
        let latest: Vec<&CiCheck> = current
            .map(|r| r.checks.iter().filter(|c| c.latest()).collect())
            .unwrap_or_default();
        for check in &latest {
            let bucket = match (check.outcome, check.required) {
                (CheckOutcome::Failed, Some(false)) => &mut out.failing_optional,
                (CheckOutcome::Failed, _) => &mut out.blocking,
                (CheckOutcome::Passed, _) => &mut out.passed,
                (CheckOutcome::Pending | CheckOutcome::Unknown, _) => &mut out.pending,
            };
            bucket.push((*check).clone());
        }
        if let Some(Required::Known(set)) = &self.required {
            for q in set {
                let seen = latest
                    .iter()
                    .any(|c| Required::Known(vec![q.clone()]).flag(c) == Some(true));
                if !seen && !out.missing_required.contains(&q.context) {
                    out.missing_required.push(q.context.clone());
                }
            }
        }
        out.complete = current.is_some_and(|r| r.complete);
        let pending_blocking = out.pending.iter().any(|c| c.required != Some(false));
        out.merge_ready = self.status == CiStatus::Fresh
            && out.complete
            && out.required_known
            && !latest.is_empty()
            && out.blocking.is_empty()
            && !pending_blocking
            && out.missing_required.is_empty();
        out.verdict = if !out.blocking.is_empty() {
            Verdict::Failing
        } else if pending_blocking || !out.missing_required.is_empty() {
            Verdict::Pending
        } else if !out.failing_optional.is_empty() {
            Verdict::Failing
        } else if out.merge_ready && out.pending.is_empty() {
            Verdict::Passing
        } else {
            Verdict::Unknown
        };
        out
    }

    /// Une lecture est permise à `now_ms` : la forge n'a demandé aucune attente.
    pub fn can_read(&self, now_ms: i64) -> bool {
        self.not_before_ms.is_none_or(|at| now_ms >= at)
            && !matches!(self.status, CiStatus::AccountChanged(_))
    }

    /// Délai avant la prochaine lecture ; `None` : plus aucune (autre compte).
    pub fn next_delay_ms(&self, now_ms: i64) -> Option<u64> {
        let base = match &self.status {
            CiStatus::AccountChanged(_) => return None,
            CiStatus::Pending => 0,
            CiStatus::Fresh => match self.summary().verdict {
                Verdict::Pending => POLL_MS,
                _ if self.current().is_none() => POLL_MS,
                _ => SETTLED_MS,
            },
            CiStatus::Limited(_) if self.not_before_ms.is_some() => 1_000,
            CiStatus::Limited(_) => LIMIT_WAIT_MS,
            CiStatus::Unavailable(_) | CiStatus::Forbidden(_) => POLL_MS
                .saturating_mul(1 << self.failures.clamp(1, 5))
                .min(BACKOFF_MAX_MS),
        };
        let forge = self
            .not_before_ms
            .map_or(0, |at| (at - now_ms).max(0) as u64);
        Some(base.max(forge))
    }
}

// ---------- texte venu de la forge ----------

/// Contrôles, retours à la ligne exotiques et marques bidirectionnelles retirés.
fn clean_char(c: char) -> bool {
    !(c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'))
}

fn clean_line(text: &str, max: usize) -> Option<String> {
    let line: String = text.chars().filter(|c| clean_char(*c)).collect();
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    Some(out)
}

/// Titre et résumé, nettoyés, `EXCERPT_LINES` lignes et `EXCERPT_CHARS` caractères au plus.
fn excerpt(parts: &[Option<&str>]) -> Option<String> {
    let lines: Vec<String> = parts
        .iter()
        .flatten()
        .flat_map(|p| p.lines())
        .map(|l| plain(l).trim_end().to_string())
        .filter(|l| !l.trim().is_empty())
        .take(EXCERPT_LINES)
        .collect();
    let text = lines.join("\n");
    if text.is_empty() {
        return None;
    }
    let mut out: String = text.chars().take(EXCERPT_CHARS).collect();
    if text.chars().count() > EXCERPT_CHARS {
        out.push('…');
    }
    Some(out)
}

/// Un lien sur github.com dans le dépôt de la PR ; jamais une adresse externe.
// Un nom sert aussi d'identité. Le tronquer ou le nettoyer pourrait le confondre
// avec un autre contrôle, notamment un contrôle requis.
fn context_name(value: &Value) -> Option<String> {
    let name = value.as_str()?;
    clean_line(name, NAME_CHARS).filter(|clean| clean == name)
}

fn github_link(value: &Value, target: &CiTarget) -> Option<String> {
    let url = value.as_str()?;
    let prefix = format!(
        "https://{FORGE_HOST}/{}/{}/",
        target.pr.owner, target.pr.repo
    )
    .to_ascii_lowercase();
    (url.len() <= 2048
        && url.to_ascii_lowercase().starts_with(&prefix)
        && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && url[prefix.len()..]
            .split(['?', '#'])
            .next()
            .is_some_and(|path| {
                path.split('/').all(|segment| {
                    let decoded = segment.to_ascii_lowercase().replace("%2e", ".");
                    !matches!(decoded.as_str(), "" | "." | "..")
                        && !decoded.contains("%2f")
                        && !decoded.contains("%5c")
                })
            }))
    .then(|| url.to_string())
}

/// Un mot d'état borné (`in_progress`).
fn word(value: &Value) -> Option<String> {
    let w = value.as_str()?;
    (!w.is_empty() && w.len() <= 32 && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| w.to_ascii_lowercase())
}

/// Encode une référence de branche pour un chemin d'API ; `None` si elle pourrait en sortir.
pub fn encode_ref(reference: &str) -> Option<String> {
    if reference.is_empty()
        || reference.len() > 255
        || reference.starts_with('/')
        || reference.ends_with('/')
        || reference
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        || reference.chars().any(|c| c.is_control())
    {
        return None;
    }
    Some(
        reference
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect(),
    )
}

fn run_outcome(status: &str, conclusion: Option<&str>) -> CheckOutcome {
    match (status, conclusion) {
        ("completed", Some("success" | "neutral" | "skipped")) => CheckOutcome::Passed,
        (
            "completed",
            Some("failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure"),
        ) => CheckOutcome::Failed,
        ("completed", _) => CheckOutcome::Unknown,
        ("queued" | "in_progress" | "waiting" | "requested" | "pending", _) => {
            CheckOutcome::Pending
        }
        _ => CheckOutcome::Unknown,
    }
}

fn status_outcome(state: &str) -> CheckOutcome {
    match state {
        "success" => CheckOutcome::Passed,
        "failure" | "error" => CheckOutcome::Failed,
        "pending" => CheckOutcome::Pending,
        _ => CheckOutcome::Unknown,
    }
}

fn parse_run(v: &Value, sha: &str, tested: Tested, target: &CiTarget) -> Option<CiCheck> {
    if !v["head_sha"].as_str()?.eq_ignore_ascii_case(sha) {
        return None;
    }
    let status = word(&v["status"]).unwrap_or_default();
    let conclusion = word(&v["conclusion"]);
    let outcome = run_outcome(&status, conclusion.as_deref());
    Some(CiCheck {
        source: CheckSource::Run,
        name: context_name(&v["name"])?,
        app: v["app"]["slug"]
            .as_str()
            .and_then(|s| clean_line(s, NAME_CHARS)),
        app_id: v["app"]["id"].as_i64(),
        id: v["id"].as_u64().filter(|id| *id != 0)?,
        attempt: 1,
        attempts: 1,
        status,
        conclusion,
        outcome,
        required: None,
        sha: sha.to_ascii_lowercase(),
        tested,
        url: github_link(&v["html_url"], target).unwrap_or_else(|| target.checks_url()),
        excerpt: (outcome == CheckOutcome::Failed)
            .then(|| {
                excerpt(&[
                    v["output"]["title"].as_str(),
                    v["output"]["summary"].as_str(),
                ])
            })
            .flatten(),
        completed_at: v["completed_at"].as_str().and_then(|s| clean_line(s, 40)),
    })
}

fn parse_status(v: &Value, sha: &str, tested: Tested, target: &CiTarget) -> Option<CiCheck> {
    let state = word(&v["state"]).unwrap_or_default();
    let outcome = status_outcome(&state);
    Some(CiCheck {
        source: CheckSource::Status,
        name: context_name(&v["context"])?,
        app: None,
        app_id: None,
        id: v["id"].as_u64().filter(|id| *id != 0)?,
        attempt: 1,
        attempts: 1,
        status: state,
        conclusion: None,
        outcome,
        required: None,
        sha: sha.to_ascii_lowercase(),
        tested,
        url: github_link(&v["target_url"], target).unwrap_or_else(|| target.checks_url()),
        excerpt: (outcome == CheckOutcome::Failed)
            .then(|| excerpt(&[v["description"].as_str()]))
            .flatten(),
        completed_at: v["updated_at"].as_str().and_then(|s| clean_line(s, 40)),
    })
}

/// Numérote les essais de chaque contrôle (par application et nom, dans l'ordre des identifiants).
fn number_attempts(checks: &mut [CiCheck]) {
    checks.sort_by(|a, b| a.identity().cmp(&b.identity()).then(a.id.cmp(&b.id)));
    let mut i = 0;
    while i < checks.len() {
        let identity = checks[i].identity();
        let end = checks[i..]
            .iter()
            .position(|c| c.identity() != identity)
            .map_or(checks.len(), |n| i + n);
        let total = (end - i) as u32;
        for (rank, check) in checks[i..end].iter_mut().enumerate() {
            check.attempt = rank as u32 + 1;
            check.attempts = total;
        }
        i = end;
    }
}

// ---------- accès à la forge (lecture seule) ----------

/// Un double de forge pour les tests des autres couches : chaque commande reçoit la réponse
/// de la fonction, aucun programme n'est lancé.
#[derive(Clone)]
pub struct ForgeDouble(pub Arc<dyn Fn(&ExecRequest) -> ExecOutput + Send + Sync>);

#[async_trait]
impl ForgeRunner for ForgeDouble {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        Ok((self.0)(request))
    }
}

/// Pourquoi un appel n'a rien donné.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    Limited(String, Option<i64>),
    NotFound,
    Forbidden(String),
    Unavailable(String),
}

/// Une réponse de `gh api --include` : statut, en-têtes (noms en minuscules) et corps.
pub(super) struct Reply {
    pub(super) status: Option<u16>,
    headers: Vec<(String, String)>,
    pub(super) body: Vec<u8>,
}

impl Reply {
    pub(super) fn parse(stdout: &[u8]) -> Self {
        if !stdout.starts_with(b"HTTP/") {
            return Self {
                status: None,
                headers: Vec::new(),
                body: stdout.to_vec(),
            };
        }
        let end = |pat: &[u8]| {
            stdout
                .windows(pat.len())
                .position(|w| w == pat)
                .map(|i| (i, i + pat.len()))
        };
        let (head_end, body_start) = match (end(b"\r\n\r\n"), end(b"\n\n")) {
            (Some(a), Some(b)) => {
                if a.0 <= b.0 {
                    a
                } else {
                    b
                }
            }
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => (stdout.len(), stdout.len()),
        };
        let head = String::from_utf8_lossy(&stdout[..head_end]);
        let mut lines = head.lines();
        let status = lines
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok());
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        Self {
            status,
            headers,
            body: stdout[body_start..].to_vec(),
        }
    }

    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn has_next(&self) -> bool {
        self.header("link")
            .is_some_and(|l| l.contains("rel=\"next\""))
    }

    /// Quand la forge permet de relire : `Retry-After`, ou la remise à zéro d'un quota épuisé.
    pub(super) fn wait_until(&self, now_ms: i64) -> Option<i64> {
        let retry = self
            .header("retry-after")
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|s| (0..=86_400).contains(s))
            .map(|s| now_ms + s * 1000);
        let reset = (self.header("x-ratelimit-remaining") == Some("0"))
            .then(|| {
                self.header("x-ratelimit-reset")
                    .and_then(|s| s.parse::<i64>().ok())
            })
            .flatten()
            .map(|s| s.saturating_mul(1000))
            .filter(|at| *at > now_ms);
        retry.into_iter().chain(reset).max()
    }
}

fn limit_reason() -> String {
    tr(
        "GitHub read limit reached",
        "Limite de lecture GitHub atteinte",
    )
    .into()
}

fn unexpected() -> Failure {
    Failure::Unavailable(
        tr(
            "gh: unexpected checks response",
            "gh : réponse inattendue pour les contrôles",
        )
        .into(),
    )
}

fn classify(out: &ExecOutput, reply: &Reply, now_ms: i64) -> Failure {
    if out.timed_out {
        return Failure::Unavailable(tr_format!(
            "GitHub did not respond within {} s",
            "GitHub n’a pas répondu en {} s",
            DEADLINE.as_secs()
        ));
    }
    let stderr = out.stderr_text().to_ascii_lowercase();
    let body =
        String::from_utf8_lossy(&reply.body[..reply.body.len().min(4096)]).to_ascii_lowercase();
    let status = reply.status.or_else(|| {
        let at = stderr.find("(http ")? + 6;
        stderr.get(at..at + 3)?.parse().ok()
    });
    let until = reply.wait_until(now_ms);
    let limited = status == Some(429)
        || (status == Some(403) && until.is_some())
        || stderr.contains("rate limit")
        || body.contains("rate limit");
    if limited {
        return Failure::Limited(limit_reason(), until);
    }
    match status {
        Some(404 | 410) => return Failure::NotFound,
        Some(401 | 403) => {
            return Failure::Forbidden(
                tr(
                    "GitHub refused to show these checks",
                    "GitHub refuse de montrer ces contrôles",
                )
                .into(),
            );
        }
        _ => {}
    }
    if stderr.contains("gh auth login") || stderr.contains("bad credentials") {
        return Failure::Forbidden(
            tr(
                "check your account with gh auth login",
                "vérifie ton compte avec gh auth login",
            )
            .into(),
        );
    }
    if stderr.contains("not found") {
        return Failure::NotFound;
    }
    if stderr.contains("error connecting") {
        return Failure::Unavailable(
            tr(
                "connection to api.github.com failed",
                "connexion à api.github.com impossible",
            )
            .into(),
        );
    }
    Failure::Unavailable(match (status, out.code) {
        (Some(code), _) => tr_format!("gh: HTTP {code}", "gh : HTTP {code}"),
        (None, Some(code)) => tr_format!("gh: exit code {code}", "gh : code {code}"),
        (None, None) => tr("gh: no response", "gh : aucune réponse").into(),
    })
}

struct Reader<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
    target: &'a CiTarget,
    now_ms: i64,
    /// La plus lointaine attente demandée par la forge pendant cette lecture.
    not_before: Option<i64>,
}

/// La PR relue : tête, fusion provisoire, base, état.
struct PullHead {
    head: String,
    base_sha: String,
    merge: Option<String>,
    base_ref: String,
    state: String,
}

impl Reader<'_> {
    /// `gh api --method GET --hostname github.com --include <chemin>` : le corps JSON et la
    /// présence d'une page suivante.
    async fn get(&mut self, endpoint: &str) -> Result<(Value, bool), Failure> {
        let reply = self.fetch(endpoint, MAX_BODY, false).await?;
        let value = serde_json::from_slice(&reply.body).map_err(|_| {
            Failure::Unavailable(
                tr("gh: could not read the response", "gh : réponse illisible").into(),
            )
        })?;
        Ok((value, reply.has_next()))
    }

    /// Lance une lecture. `escapes` : la réponse peut contenir des séquences de terminal.
    async fn exec(&self, endpoint: &str, escapes: bool) -> Result<ExecOutput, Failure> {
        let mut args = vec!["api", "--method", "GET", "--hostname", FORGE_HOST, "--include"];
        if escapes {
            args.push(ESCAPES);
        }
        args.push(endpoint);
        let mut request = ExecRequest::new(self.tools.gh.clone(), std::env::temp_dir()).args(args);
        request.env = vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
        ];
        request.timeout = Some(DEADLINE);
        // Le contrôle reste actif quel que soit le lanceur.
        read_only(self.tools, &request).map_err(Failure::Forbidden)?;
        match self.runner.exec(&request).await {
            Ok(out) => Ok(out),
            Err(BackendError::ProgramNotFound(_)) => Err(Failure::Unavailable(
                tr(
                    "gh not found. Install GitHub CLI (gh) to follow checks",
                    "gh introuvable : installe GitHub CLI (gh) pour suivre les contrôles",
                )
                .into(),
            )),
            Err(_) => Err(Failure::Unavailable(
                tr("gh could not start", "gh n’a pas pu démarrer").into(),
            )),
        }
    }

    /// La réponse brute d'une lecture réussie, `max` octets au plus. `escapes` : un `gh` récent
    /// refuse d'écrire une réponse qui contient des séquences de terminal sans [`ESCAPES`] ; un
    /// plus ancien ignore cette option, échoue avant tout réseau, et la lecture repart sans elle.
    async fn fetch(&mut self, endpoint: &str, max: usize, escapes: bool) -> Result<Reply, Failure> {
        if self.not_before.is_some_and(|at| at > self.now_ms) {
            return Err(Failure::Limited(limit_reason(), self.not_before));
        }
        let mut out = self.exec(endpoint, escapes).await?;
        if escapes && !out.success() && out.stderr_text().contains(&format!("unknown flag: {ESCAPES}")) {
            out = self.exec(endpoint, false).await?;
        }
        if out.stdout.len() > max {
            return Err(Failure::Unavailable(
                tr("GitHub response too large", "Réponse de GitHub trop grande").into(),
            ));
        }
        let reply = Reply::parse(&out.stdout);
        if let Some(at) = reply.wait_until(self.now_ms) {
            self.not_before = self.not_before.max(Some(at));
        }
        if reply.header("x-ratelimit-remaining") == Some("0") && self.not_before.is_none() {
            self.not_before = Some(self.now_ms.saturating_add(LIMIT_WAIT_MS as i64));
        }
        let ok =
            !out.timed_out && out.success() && reply.status.is_none_or(|s| (200..300).contains(&s));
        if !ok {
            return Err(classify(&out, &reply, self.now_ms));
        }
        Ok(reply)
    }

    fn repo(&self) -> String {
        format!("repos/{}/{}", self.target.pr.owner, self.target.pr.repo)
    }

    async fn pull(&mut self, on_head: &(dyn Fn(&str) + Sync)) -> Result<PullHead, Failure> {
        let endpoint = format!("{}/pulls/{}", self.repo(), self.target.pr.number);
        let (v, _) = self.get(&endpoint).await?;
        let pr = &self.target.pr;
        let base = &v["base"];
        let same = v["number"].as_u64() == Some(pr.number)
            && base["repo"]["owner"]["login"]
                .as_str()
                .is_some_and(|o| o.eq_ignore_ascii_case(&pr.owner))
            && base["repo"]["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(&pr.repo));
        let head = v["head"]["sha"]
            .as_str()
            .filter(|s| full_sha(s))
            .map(str::to_ascii_lowercase);
        if let Some(head) = head.as_ref().filter(|_| same) {
            on_head(head);
        }
        let base_ref = base["ref"]
            .as_str()
            .filter(|r| !r.trim().is_empty())
            .map(str::to_string);
        let (Some(head), Some(base_ref), true) = (head, base_ref, same) else {
            return Err(Failure::Unavailable(
                tr(
                    "gh: unexpected pull request response",
                    "gh : réponse inattendue pour la pull request",
                )
                .into(),
            ));
        };
        let merged = v["merged_at"].is_string() || v["merged"].as_bool() == Some(true);
        let state = match (v["state"].as_str(), merged) {
            (_, true) => "merged",
            (Some("open"), _) => "open",
            _ => "closed",
        };
        Ok(PullHead {
            base_sha: base["sha"]
                .as_str()
                .filter(|s| full_sha(s))
                .ok_or_else(unexpected)?
                .to_ascii_lowercase(),
            merge: v["merge_commit_sha"]
                .as_str()
                .filter(|s| full_sha(s))
                .map(str::to_ascii_lowercase),
            head,
            base_ref,
            state: state.into(),
        })
    }

    /// Les pages d'une liste ; `key` : le tableau dans la réponse (`None` : la réponse même).
    async fn pages(
        &mut self,
        path: &str,
        key: &str,
        max_pages: u32,
        sha: &str,
        parse: impl Fn(&Value) -> Option<CiCheck>,
    ) -> Result<(Vec<CiCheck>, bool), Failure> {
        let mut checks = Vec::new();
        let mut complete = true;
        let mut seen = 0u64;
        let mut ids = BTreeSet::new();
        let mut announced = None;
        for page in 1..=max_pages {
            let (v, next) = self
                .get(&format!("{path}per_page={PER_PAGE}&page={page}"))
                .await?;
            // Les statuts combinés disent leur révision : elle doit être celle demandée.
            if (key == "statuses" || v.get("sha").is_some())
                && !v["sha"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(sha))
            {
                return Ok((Vec::new(), false));
            }
            let list = v[key].as_array().ok_or_else(unexpected)?;
            seen += list.len() as u64;
            for item in list {
                match parse(item) {
                    Some(check) if ids.insert(check.id) => checks.push(check),
                    _ => complete = false,
                }
            }
            let total = v["total_count"].as_u64();
            if total.is_none_or(|t| t < seen || (next && t == seen))
                || (page > 1 && announced != total)
                || list.len() > PER_PAGE
            {
                complete = false;
            }
            announced = total;
            let more = next || total.is_some_and(|t| seen < t);
            if !more {
                break;
            }
            if list.len() < PER_PAGE || page == max_pages {
                complete = false;
                break;
            }
        }
        Ok((checks, complete))
    }

    /// Contrôles et statuts d'une révision.
    async fn revision(
        &mut self,
        sha: &str,
        tested: Tested,
        max_pages: u32,
    ) -> Result<RevisionChecks, Failure> {
        let target = self.target;
        let runs_path = format!("{}/commits/{sha}/check-runs?filter=all&", self.repo());
        let (mut checks, runs_complete) = self
            .pages(&runs_path, "check_runs", max_pages, sha, |v| {
                parse_run(v, sha, tested, target)
            })
            .await?;
        let status_path = format!("{}/commits/{sha}/status?", self.repo());
        let (statuses, statuses_complete) = self
            .pages(
                &status_path,
                "statuses",
                max_pages.min(MAX_STATUS_PAGES),
                sha,
                |v| parse_status(v, sha, tested, target),
            )
            .await?;
        checks.extend(statuses);
        number_attempts(&mut checks);
        Ok(RevisionChecks {
            sha: sha.into(),
            tested,
            checks,
            complete: runs_complete && statuses_complete,
        })
    }

    /// Les contrôles requis de la base : protection de branche et règles de dépôt. Connus
    /// seulement si les deux ont répondu.
    async fn required(&mut self, base_ref: &str) -> Result<Required, Failure> {
        let unknown = || {
            Required::Unknown(
                tr(
                    "Branch rules could not be read",
                    "Règles de la branche illisibles",
                )
                .into(),
            )
        };
        let Some(branch) = encode_ref(base_ref) else {
            return Ok(unknown());
        };
        let protection = match self
            .get(&format!("{}/branches/{branch}", self.repo()))
            .await
        {
            Ok((v, _)) => v,
            Err(f @ Failure::Limited(..)) => return Err(f),
            Err(_) => return Ok(unknown()),
        };
        if protection["name"].as_str() != Some(base_ref) {
            return Ok(unknown());
        }
        let rules = match self
            .get(&format!(
                "{}/rules/branches/{branch}?per_page=100",
                self.repo()
            ))
            .await
        {
            Ok((v, next)) => match v.as_array() {
                Some(list) if !next && list.len() < 100 => list.clone(),
                _ => return Ok(unknown()),
            },
            Err(f @ Failure::Limited(..)) => return Err(f),
            Err(_) => return Ok(unknown()),
        };
        Ok(required_set(&protection, &rules).map_or_else(unknown, Required::Known))
    }
}

/// Les règles de branche et les ensembles de règles sont cumulatifs.
/// L'absence de preuve d'une exigence ne suffit pas à la déclarer facultative.
fn required_set(branch: &Value, rules: &[Value]) -> Option<Vec<RequiredCheck>> {
    fn check(c: &Value, app_key: &str) -> Option<RequiredCheck> {
        let context = context_name(&c["context"])?;
        let app_id = match c.get(app_key) {
            None | Some(Value::Null) => None,
            Some(id) => Some(id.as_i64().filter(|n| *n == -1 || *n > 0)?),
        };
        Some(RequiredCheck { context, app_id })
    }
    let mut set = Vec::new();
    if branch["protected"].as_bool()? {
        let protection = branch["protection"].as_object()?;
        match protection.get("required_status_checks")? {
            Value::Null => {}
            required if required.is_object() => {
                if !matches!(
                    required["enforcement_level"].as_str(),
                    None | Some("off" | "non_admins" | "everyone")
                ) {
                    return None;
                }
                if required["enforcement_level"].as_str() != Some("off") {
                    let mut contexts = BTreeSet::new();
                    if let Some(items) = required.get("contexts") {
                        for value in items.as_array()? {
                            contexts.insert(context_name(value)?);
                        }
                    }
                    if let Some(items) = required.get("checks") {
                        for item in items.as_array()? {
                            set.push(check(item, "app_id")?);
                        }
                        if required.get("contexts").is_some()
                            && contexts != set.iter().map(|q| q.context.clone()).collect()
                        {
                            return None;
                        }
                    } else {
                        required.get("contexts")?;
                        set.extend(contexts.into_iter().map(|context| RequiredCheck {
                            context,
                            app_id: None,
                        }));
                    }
                }
            }
            _ => return None,
        }
    }
    for rule in rules {
        if rule["type"].as_str()? != "required_status_checks" {
            continue;
        }
        for item in rule["parameters"]["required_status_checks"].as_array()? {
            let q = check(item, "integration_id")?;
            if !set.contains(&q) {
                set.push(q);
            }
        }
    }
    Some(set)
}

async fn account_change(reader: &mut Reader<'_>) -> Result<Option<CiOutcome>, Failure> {
    let (user, _) = reader.get("user").await?;
    let login = user["login"]
        .as_str()
        .filter(|l| valid_login(l))
        .ok_or_else(|| {
            Failure::Unavailable(
                tr("gh: could not read the account", "gh : compte illisible").into(),
            )
        })?;
    Ok((!login.eq_ignore_ascii_case(&reader.target.account))
        .then(|| CiOutcome::AccountChanged(login.into())))
}

async fn observe(reader: &mut Reader<'_>, on_head: &(dyn Fn(&str) + Sync)) -> Result<CiOutcome, Failure> {
    if let Some(change) = account_change(reader).await? {
        return Ok(change);
    }
    let pull = reader.pull(on_head).await?;
    let mut revisions = vec![
        reader
            .revision(&pull.head, Tested::Head, MAX_RUN_PAGES)
            .await?,
    ];
    let required = reader.required(&pull.base_ref).await?;
    if let Some(merge) = pull.merge.as_deref().filter(|m| *m != pull.head) {
        match reader.revision(merge, Tested::Merge, 1).await {
            Ok(rev) => revisions.push(rev),
            Err(f @ Failure::Limited(..)) => return Err(f),
            // Le commit de fusion provisoire est informatif : son absence n'empêche rien.
            Err(_) => {}
        }
    }
    // La tête relue après les contrôles : si elle a changé, ils restent ceux de l'ancienne.
    let again = reader.pull(on_head).await?;
    if let Some(change) = account_change(reader).await? {
        return Ok(change);
    }
    if pull.base_ref != again.base_ref || pull.base_sha != again.base_sha {
        return Err(Failure::Unavailable(
            tr(
                "Base branch changed during the check",
                "La base a changé pendant la lecture",
            )
            .into(),
        ));
    }
    if again.state != "open" || pull.state != "open" {
        return Err(Failure::Unavailable(
            tr("Pull request closed", "Pull request fermée").into(),
        ));
    }
    for rev in &mut revisions {
        for check in &mut rev.checks {
            check.required = required.flag(check);
        }
    }
    Ok(CiOutcome::Observed(Observation {
        head: again.head,
        base_ref: again.base_ref,
        state: again.state,
        revisions,
        required,
    }))
}

/// Une lecture complète des contrôles de `target`, numérotée `seq`.
pub async fn read(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    target: &CiTarget,
    seq: u64,
    now_ms: i64,
) -> CiReading {
    read_with_heads(runner, tools, target, seq, now_ms, &|_| {}).await
}

/// Signale chaque tête vérifiée avant les autres appels, y compris si un
/// contrôle échoue ensuite. La révision de fusion ne passe jamais ici.
pub async fn read_with_heads(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    target: &CiTarget,
    seq: u64,
    now_ms: i64,
    on_head: &(dyn Fn(&str) + Sync),
) -> CiReading {
    if target.pr.kind() == ForgeKind::GitLab {
        return gitlab::read(runner, tools, target, seq, now_ms, false, on_head).await;
    }
    let mut reader = Reader {
        runner,
        tools,
        target,
        now_ms,
        not_before: None,
    };
    let outcome = match observe(&mut reader, on_head).await {
        Ok(outcome) => outcome,
        Err(Failure::Limited(reason, until)) => {
            reader.not_before = reader.not_before.max(until);
            if reader.not_before.is_none() {
                reader.not_before = Some(now_ms + LIMIT_WAIT_MS as i64);
            }
            CiOutcome::Limited(reason)
        }
        Err(Failure::NotFound) => CiOutcome::Unavailable(
            tr(
                "GitHub did not find this pull request or its checks",
                "GitHub ne trouve pas cette pull request ou ses contrôles",
            )
            .into(),
        ),
        Err(Failure::Forbidden(e)) => CiOutcome::Forbidden(e),
        Err(Failure::Unavailable(e)) => CiOutcome::Unavailable(e),
    };
    CiReading {
        target: target.clone(),
        seq,
        read_at_ms: now_ms,
        outcome,
        not_before_ms: reader.not_before,
    }
}

// ---------- tête seule ----------

/// Ce que dit une relecture de la tête seule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadProbe {
    /// La révision de tête, en minuscules ; `None` : pas de réponse lisible.
    pub head: Option<String>,
    /// La PR est toujours ouverte.
    pub open: bool,
    /// L'attente que GitHub a demandée.
    pub not_before_ms: Option<i64>,
}

/// Relit la tête de la PR suivie, en une requête et sans rien d'autre. Un échec ne dit rien : la
/// prochaine relecture entière en donnera le motif.
pub async fn read_head(runner: &dyn ForgeRunner, tools: &ForgeTools, target: &CiTarget, now_ms: i64) -> HeadProbe {
    if target.pr.kind() == ForgeKind::GitLab {
        return gitlab::read_head(runner, tools, target, now_ms).await;
    }
    let mut reader = Reader { runner, tools, target, now_ms, not_before: None };
    let pull = reader.pull(&|_| {}).await.ok();
    HeadProbe {
        open: pull.as_ref().is_some_and(|p| p.state == "open"),
        head: pull.map(|p| p.head),
        not_before_ms: reader.not_before,
    }
}

/// Ce qu'une relecture aura à lire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrSize {
    pub files: u64,
    pub added: u64,
    pub removed: u64,
    /// La branche cible a un `REVIEW.md`.
    pub rules: bool,
}

/// La taille de la PR et la présence de règles de relecture, en deux requêtes. `None` : illisible.
pub async fn read_size(runner: &dyn ForgeRunner, tools: &ForgeTools, target: &CiTarget, now_ms: i64) -> Option<PrSize> {
    if target.pr.kind() == ForgeKind::GitLab {
        return gitlab::read_size(runner, tools, target, now_ms).await;
    }
    let mut reader = Reader { runner, tools, target, now_ms, not_before: None };
    let (pull, _) = reader.get(&format!("{}/pulls/{}", reader.repo(), target.pr.number)).await.ok()?;
    let count = |name: &str| pull[name].as_u64();
    let branch = pull["base"]["sha"].as_str().filter(|sha| full_sha(sha))?.to_string();
    let rules = reader.get(&format!("{}/contents/REVIEW.md?ref={branch}", reader.repo())).await;
    Some(PrSize { files: count("changed_files")?, added: count("additions")?, removed: count("deletions")?, rules: rules.is_ok_and(|(v, _)| v["type"] == "file") })
}

// ---------- journaux ----------

/// Lignes gardées de l'étape en échec, repères compris.
pub const LOG_LINES: usize = 30;
/// Caractères gardés de l'étape en échec.
pub const LOG_CHARS: usize = 3_000;
const LOG_LINE_CHARS: usize = 300;
/// L'option de `gh api` qui laisse passer les séquences de terminal d'une réponse.
const ESCAPES: &str = "--allow-escape-sequences";
/// Fin du téléchargement où chercher l'erreur : un journal peut faire des dizaines de mégaoctets.
const LOG_WINDOW: usize = 512 * 1024;
/// Journaux lus au plus pour une lecture.
const LOG_JOBS: usize = 5;
/// Journaux gardés en mémoire : celui d'un job terminé ne change plus.
const LOGS_KEPT: usize = 32;

/// Extraits de journal déjà lus : `(compte, dépôt et job, texte)`, la plus récente en dernier.
static LOGS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// La date que GitHub Actions met devant chaque ligne (`2026-12-25T10:00:00.1234567Z `).
fn after_date(line: &str) -> &str {
    let line = line.trim_start_matches('\u{FEFF}');
    match line.split_once(' ') {
        Some((date, rest))
            if date.len() >= 20 && date.ends_with('Z') && date.as_bytes()[10] == b'T' && date.as_bytes()[..4].iter().all(u8::is_ascii_digit) =>
        {
            rest
        }
        _ => line,
    }
}

/// Une ligne sans séquence de terminal (couleur, curseur, titre, lien), ni caractère de commande
/// ou de sens d'écriture. Le texte qu'elles entourent reste.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        // `ESC [` et ses pareils, ou leur forme en un seul caractère.
        let kind = match c {
            '\u{1b}' => chars.next(),
            '\u{9b}' => Some('['),
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => Some(']'),
            '\t' => {
                out.push_str("    ");
                continue;
            }
            c => {
                if clean_char(c) {
                    out.push(c);
                }
                continue;
            }
        };
        match kind {
            // Paramètres puis un caractère final.
            Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
            // Une chaîne (titre, adresse d'un lien) jusqu'à la cloche ou `ESC \`. Sans fin sur la
            // ligne, seul son début part : le reste peut être l'erreur cherchée.
            Some(']' | 'P' | 'X' | '^' | '_') => {
                let mut rest = chars.clone();
                while let Some(c) = rest.next() {
                    if matches!(c, '\u{7}' | '\u{9c}') || (c == '\u{1b}' && rest.next_if_eq(&'\\').is_some()) {
                        chars = rest;
                        break;
                    }
                }
            }
            // Un jeu de caractères (`ESC ( B`) : des intermédiaires, puis un caractère final.
            Some(' '..='/') => while chars.next().is_some_and(|c| (' '..='/').contains(&c)) {},
            _ => {}
        }
    }
    out
}

/// Une ligne sans date ni séquence de terminal ; `None` : un repère de GitHub Actions.
fn log_line(line: &str) -> Option<String> {
    let out = plain(after_date(line));
    let mut text = out.trim_end();
    if text.starts_with("##[endgroup]") || text.starts_with("##[debug]") {
        return None;
    }
    for (mark, shown) in [("##[error]", "Error: "), ("##[warning]", "Warning: "), ("##[group]", "")] {
        if let Some(rest) = text.strip_prefix(mark) {
            return Some(format!("{shown}{}", rest.trim()));
        }
    }
    if let Some((cut, _)) = text.char_indices().nth(LOG_LINE_CHARS) {
        text = &text[..cut];
    }
    (!text.trim().is_empty()).then(|| text.to_string())
}

/// L'étape en échec d'un journal : sa commande, puis les dernières lignes avant l'erreur. Ce qui
/// précède l'étape (préparation de la machine, étapes réussies) et le ménage qui la suit partent ;
/// les lignes de l'étape qui manquent sont comptées.
fn log_tail(log: &[u8]) -> Option<String> {
    let log = String::from_utf8_lossy(&log[log.len().saturating_sub(LOG_WINDOW)..]);
    let lines: Vec<&str> = log.lines().collect();
    let raw = |line: &str| plain(after_date(line));
    let end = lines.iter().rposition(|l| raw(l).starts_with("##[error]")).map_or(lines.len(), |at| at + 1);
    // GitHub Actions ouvre chaque étape par son nom ; le groupe ne contient que ses réglages.
    let step = lines[..end].iter().rposition(|l| raw(l).starts_with("##[group]Run "));
    let title = step.and_then(|at| log_line(lines[at]));
    let mut body = step.map_or(0, |at| at + 1);
    if let Some(close) = step.and_then(|_| lines[body..end].iter().position(|l| raw(l).starts_with("##[endgroup]"))) {
        body += close + 1;
    }
    let said: Vec<String> = lines[body..end].iter().filter_map(|l| log_line(l)).collect();
    let room = LOG_LINES - usize::from(title.is_some()) - 1;
    let mut from = said.len();
    let mut chars = title.as_ref().map_or(0, |t| t.chars().count() + 1);
    while from > 0 && said.len() - from < room {
        chars += said[from - 1].chars().count() + 1;
        if chars > LOG_CHARS && from < said.len() {
            break;
        }
        from -= 1;
    }
    let cut = (from > 0).then(|| match (from, title.is_some()) {
        (1, true) => tr("[1 earlier line of this step not shown]", "[1 ligne précédente de cette étape non montrée]").to_string(),
        (n, true) => tr_format!("[{n} earlier lines of this step not shown]", "[{n} lignes précédentes de cette étape non montrées]"),
        (n, false) => tr_format!("[{n} earlier lines not shown]", "[{n} lignes précédentes non montrées]"),
    });
    let kept: Vec<String> = title.into_iter().chain(cut).chain(said.into_iter().skip(from)).collect();
    (!kept.is_empty()).then(|| kept.join("\n"))
}

/// Le job d'un contrôle de GitHub Actions, d'après son lien (`…/actions/runs/1/job/2`).
fn job_of(check: &CiCheck) -> Option<u64> {
    (check.source == CheckSource::Run && check.app.as_deref() == Some("github-actions"))
        .then(|| check.url.split(['?', '#']).next()?.rsplit_once("/job/")?.1.parse().ok())
        .flatten()
}

/// L'étape en échec du journal d'un job, sinon les annotations en échec du contrôle ; `None` : rien de lisible.
async fn read_log(runner: &dyn ForgeRunner, tools: &ForgeTools, target: &CiTarget, check: &CiCheck, now_ms: i64) -> Option<String> {
    let job = job_of(check)?;
    let key = format!("{}|{}|{}/{}|{job}", target.pr.host, target.account, target.pr.owner, target.pr.repo).to_ascii_lowercase();
    if let Some((_, text)) = LOGS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key) {
        return Some(text.clone());
    }
    let mut reader = Reader { runner, tools, target, now_ms, not_before: None };
    let log = reader.fetch(&format!("{}/actions/jobs/{job}/logs", reader.repo()), usize::MAX, true).await;
    if let Some(text) = log.ok().and_then(|reply| log_tail(&reply.body)) {
        let mut logs = LOGS.lock().unwrap_or_else(|e| e.into_inner());
        if logs.len() == LOGS_KEPT {
            logs.remove(0);
        }
        logs.push((key, text.clone()));
        return Some(text);
    }
    // Journal expiré, pas encore archivé ou réservé : les annotations disent souvent l'erreur.
    let (list, _) = reader.get(&format!("{}/check-runs/{}/annotations?per_page=20", reader.repo(), check.id)).await.ok()?;
    let lines: Vec<String> = list
        .as_array()?
        .iter()
        .filter(|a| a["annotation_level"].as_str() == Some("failure"))
        .filter_map(|a| {
            let message = a["message"].as_str()?;
            Some(match (a["path"].as_str(), a["start_line"].as_u64()) {
                (Some(path), Some(line)) if path != ".github" => format!("{path}:{line}: {message}"),
                _ => message.to_string(),
            })
        })
        .collect();
    let lines: Vec<Option<&str>> = lines.iter().map(|l| Some(l.as_str())).collect();
    excerpt(&lines)
}

/// [`read_with_heads`], puis l'étape en échec du journal de chaque contrôle rouge de la tête. GitHub Actions
/// ne donne ni titre ni résumé à ses contrôles : sans son journal, l'échec n'a aucun texte. Un
/// journal illisible laisse le contrôle avec ce qu'il avait ; il n'invalide jamais la lecture.
pub async fn read_with_logs(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    target: &CiTarget,
    seq: u64,
    now_ms: i64,
    on_head: &(dyn Fn(&str) + Sync),
) -> CiReading {
    if target.pr.kind() == ForgeKind::GitLab {
        return gitlab::read(runner, tools, target, seq, now_ms, true, on_head).await;
    }
    let mut reading = read_with_heads(runner, tools, target, seq, now_ms, on_head).await;
    // Quota épuisé : ce qui est lu suffit.
    if reading.not_before_ms.is_some() {
        return reading;
    }
    let CiOutcome::Observed(o) = &mut reading.outcome else { return reading };
    let failed: Vec<&mut CiCheck> = o
        .revisions
        .iter_mut()
        .filter(|r| r.tested == Tested::Head)
        .flat_map(|r| &mut r.checks)
        .filter(|c| c.outcome == CheckOutcome::Failed && c.latest() && job_of(c).is_some())
        .take(LOG_JOBS)
        .collect();
    futures::future::join_all(failed.into_iter().map(|check| async move {
        if let Some(text) = read_log(runner, tools, target, check, now_ms).await {
            check.excerpt = Some(text);
        }
    }))
    .await;
    reading
}

mod gitlab;

/// US17 : fusion en squash sur une tête et une base vérifiées (transport injecté).
pub mod squash;

#[cfg(test)]
mod tests;
