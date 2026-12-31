//! US11 · La pull request propre à une session, jamais celle du dossier principal.
//!
//! Ordre de résolution (contrat `003-github/contracts/github.md#us11`) :
//! 1. le choix explicite sauvegardé pour la tâche ([`TaskPrLinks`]) ;
//! 2. la PR du reçu `task.changes_published` de cette tâche, vérifiée sur la forge (même
//!    référence source et, s'il est connu, même dépôt source) ;
//! 3. une suggestion lue dans le worktree exact : branche et upstream de ce dossier, PR
//!    cherchées par `propriétaire:référence` dans les dépôts GitHub de ses remotes.
//!
//! En tête détachée (worktree du Kernel), rien n'est suggéré : sur demande seulement, la fiche
//! cherche les PR de la branche d'origine de la session ([`search_branch`]) et l'utilisateur
//! choisit, même s'il n'y en a qu'une (US75).
//!
//! Une URL de comparaison n'est jamais une PR. Une réponse vide, une forge indisponible, des
//! droits manquants et plusieurs candidates sont quatre états distincts. Seules des lectures
//! partent (`read_only`) : `gh api --method GET --hostname github.com …`, `git rev-parse`,
//! `git remote -v`. Aucun jeton n'est lu ni gardé, aucune URL de remote n'est conservée.
//!
//! L'identité qualifiée ([`PrSnapshot`]) sert aussi aux lectures de CI et de discussions
//! (US12, US13) : dépôt de base et propriétaire, source et propriétaire, numéro, branches,
//! révisions, date et compte de la lecture.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backend::local::LocalBackend;
use crate::backend::{Backend, BackendError, CancelToken, ExecOutput, ExecRequest};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;
use super::forge::ForgeKind;
use super::forge::glab::{GlabTools, Trouble};

/// La seule forge interrogée. Un hôte saisi par l'utilisateur n'est jamais contacté.
pub const FORGE_HOST: &str = "github.com";
/// Dernière version lue du format gardé par tâche. Un lien GitLab demande la 2 ; sans lui, la 1 s'écrit
/// encore, qu'un Inser plus ancien sait modifier.
pub const LINKS_VERSION: u32 = 2;
/// Délai de chaque lecture, réseau compris.
const DEADLINE: Duration = super::GH_DEADLINE;
/// Dépôts GitHub d'un worktree consultés au plus (remotes).
pub const MAX_REPOS: usize = 3;
/// Résultats lus au plus par recherche de PR (`per_page`).
pub const PAGE_SIZE: usize = 20;
/// Derniers états gardés par tâche.
const MAX_CACHED: usize = 8;

// ---------- identité ----------

/// Une PR désignée sans ambiguïté : hôte, dépôt de base et numéro.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrRef {
    pub host: String,
    /// Propriétaire du dépôt de base ; chez GitLab, tout le chemin du groupe (`groupe/sous-groupe`).
    pub owner: String,
    /// Nom du dépôt de base.
    pub repo: String,
    pub number: u64,
}

/// Un compte GitHub affichable (`kev`, `renovate[bot]`).
pub(super) fn valid_login(login: &str) -> bool {
    let bare = login.strip_suffix("[bot]").unwrap_or(login);
    !bare.is_empty()
        && bare.len() <= 64
        && bare
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// Un nom GitHub de propriétaire ou de dépôt : lettres, chiffres, `-`, `_`, `.`.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl PrRef {
    /// Une PR de github.com ; `None` si un nom n'est pas valide ou si le numéro est nul.
    pub fn github(owner: &str, repo: &str, number: u64) -> Option<Self> {
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        (valid_name(owner) && valid_name(repo) && number > 0).then(|| Self {
            host: FORGE_HOST.into(),
            owner: owner.into(),
            repo: repo.into(),
            number,
        })
    }

    /// Le dépôt de base, sans casse : une seule fiche active par dépôt.
    pub fn repo_key(&self) -> String {
        format!("{}/{}/{}", self.host, self.owner, self.repo).to_lowercase()
    }

    pub fn key(&self) -> String {
        format!("{}#{}", self.repo_key(), self.number)
    }

    pub fn same(&self, other: &PrRef) -> bool {
        self.key() == other.key()
    }

    /// `propriétaire/dépôt#12`, ou `groupe/projet!12`.
    pub fn label(&self) -> String {
        format!("{}/{}{}{}", self.owner, self.repo, self.kind().mark(), self.number)
    }

    /// La référence Git où la forge publie la tête, forks compris.
    pub fn git_ref(&self) -> String {
        match self.kind() {
            ForgeKind::GitHub => format!("refs/pull/{}/head", self.number),
            ForgeKind::GitLab => format!("refs/merge-requests/{}/head", self.number),
        }
    }

    pub fn url(&self) -> String {
        let place = match self.kind() {
            ForgeKind::GitHub => "pull",
            ForgeKind::GitLab => "-/merge_requests",
        };
        format!("https://{}/{}/{}/{place}/{}", self.host, self.owner, self.repo, self.number)
    }
}

/// Ce que la saisie de liaison désigne.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrInput {
    /// URL ou `propriétaire/dépôt#12` : une seule PR possible.
    Qualified(PrRef),
    /// `12` ou `#12` : dépôt et source restent à choisir.
    Number(u64),
}

/// Pourquoi une saisie ne désigne aucune PR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputRefusal {
    Empty,
    /// Une URL `/compare/` : aucune PR n'existe encore.
    Compare,
    /// Un autre hôte que github.com, jamais contacté.
    ForeignHost(String),
    /// Une merge request d'une instance que l'utilisateur n'a pas déclarée.
    /// Un hébergeur qui n'a pas été lu, et pourquoi.
    Unread(String),
    Unreadable,
    /// Un numéro seul sans dépôt GitHub connu dans le dossier de la session.
    NoRepository,
}

impl InputRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Empty => tr("Enter a pull request URL or number", "Saisis l’URL ou le numéro d’une pull request").into(),
            Self::Compare => tr(
                "This is a comparison link, not a pull request",
                "C’est un lien de comparaison, pas une pull request",
            )
            .into(),
            Self::ForeignHost(host) => tr_format!(
                "Only github.com pull requests can be linked, not {host}",
                "Seules les pull requests de github.com peuvent être liées, pas celles de {host}"
            ),
            Self::Unread(why) => why.clone(),
            Self::Unreadable => tr(
                "Use a pull request URL, owner/repo#12 or a number",
                "Utilise l’URL d’une pull request, propriétaire/dépôt#12 ou un numéro",
            )
            .into(),
            Self::NoRepository => tr(
                "No GitHub repository is known for this session. Use owner/repo#12 or the URL",
                "Aucun dépôt GitHub connu pour cette session. Utilise propriétaire/dépôt#12 ou l’URL",
            )
            .into(),
        }
    }
}

/// Les segments du chemin d'une URL de github.com, sans requête ni ancre.
fn github_segments(url: &str) -> Result<Vec<&str>, InputRefusal> {
    let rest = url.trim();
    let rest = rest
        .strip_prefix("https://")
        .or_else(|| rest.strip_prefix("http://"))
        .unwrap_or(rest);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return Err(InputRefusal::Unreadable);
    }
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    if host != FORGE_HOST {
        return Err(if host.is_empty() {
            InputRefusal::Unreadable
        } else {
            InputRefusal::ForeignHost(host)
        });
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    Ok(path.split('/').filter(|s| !s.is_empty()).collect())
}

/// Une URL `https://github.com/o/r/pull/12` (suffixe `/files`, requête et ancre admis).
pub fn pr_from_url(url: &str) -> Option<PrRef> {
    match github_segments(url).ok()?.as_slice() {
        [owner, repo, "pull", number, ..] => PrRef::github(owner, repo, number.parse().ok()?),
        _ => None,
    }
}

/// Lit une saisie : URL de PR, `propriétaire/dépôt#12`, `12` ou `#12`.
pub fn parse_pr_input(text: &str) -> Result<PrInput, InputRefusal> {
    let text = text.trim();
    if text.is_empty() {
        return Err(InputRefusal::Empty);
    }
    if let Some(read) = gitlab::input(text, &GlabTools::of(String::new()).hosts) {
        return read;
    }
    let bare = text.strip_prefix('#').unwrap_or(text);
    if !bare.is_empty() && bare.chars().all(|c| c.is_ascii_digit()) {
        return match bare.parse::<u64>() {
            Ok(n) if n > 0 => Ok(PrInput::Number(n)),
            _ => Err(InputRefusal::Unreadable),
        };
    }
    let lower = text.to_ascii_lowercase();
    if text.contains("://")
        || lower.starts_with("github.com/")
        || lower.starts_with("www.github.com/")
    {
        let segments = github_segments(text)?;
        return match segments.as_slice() {
            [owner, repo, "pull", number, ..] => number
                .parse()
                .ok()
                .and_then(|n| PrRef::github(owner, repo, n))
                .map(PrInput::Qualified)
                .ok_or(InputRefusal::Unreadable),
            [_, _, "compare", ..] => Err(InputRefusal::Compare),
            _ => Err(InputRefusal::Unreadable),
        };
    }
    if let Some((repo, number)) = text.rsplit_once('#') {
        if let (Some((owner, repo)), Ok(number)) = (repo.split_once('/'), number.parse::<u64>()) {
            if let Some(pr) = PrRef::github(owner, repo, number) {
                return Ok(PrInput::Qualified(pr));
            }
        }
    }
    Err(InputRefusal::Unreadable)
}

/// Le dépôt GitHub d'une adresse de remote (`https://github.com/o/r.git`, `git@github.com:o/r`,
/// `ssh://git@github.com/o/r`). Les identifiants éventuels de l'adresse ne sont jamais gardés.
pub fn github_repo_of_remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let path = if let Some(rest) = url.strip_prefix("git@github.com:") {
        rest
    } else {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .or_else(|| url.strip_prefix("ssh://"))
            .or_else(|| url.strip_prefix("git://"))?;
        let (host, path) = rest.split_once('/')?;
        let host = host
            .rsplit('@')
            .next()?
            .split(':')
            .next()?
            .to_ascii_lowercase();
        if host != FORGE_HOST && host != "www.github.com" {
            return None;
        }
        path
    };
    let mut parts = path.trim_end_matches('/').split('/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    (valid_name(owner) && valid_name(repo)).then(|| (owner.to_string(), repo.to_string()))
}

/// Une PR telle que la forge l'a décrite, datée et rattachée au compte qui l'a lue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSnapshot {
    /// Dépôt de base, propriétaire et numéro.
    pub pr: PrRef,
    pub title: String,
    pub url: String,
    /// `OPEN`, `MERGED`, `CLOSED`.
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
    /// Branche cible.
    pub base_ref: String,
    /// Le `base.sha` de la PR : le commit de base que GitHub a enregistré pour elle, figé
    /// quand la branche cible avance. Ce n'est pas la pointe actuelle de [`Self::base_ref`].
    #[serde(default)]
    pub base_sha: Option<String>,
    /// Propriétaire du dépôt source ; `None` si le fork a été supprimé.
    #[serde(default)]
    pub head_owner: Option<String>,
    #[serde(default)]
    pub head_repo: Option<String>,
    /// Branche source.
    pub head_ref: String,
    /// Révision de tête observée.
    pub head_sha: String,
    pub observed_at_ms: i64,
    /// Le compte de la lecture : un autre compte invalide cet état.
    pub account: String,
}

impl PrSnapshot {
    /// `propriétaire:branche` de la source.
    pub fn source_label(&self) -> String {
        match &self.head_owner {
            Some(owner) => format!("{owner}:{}", self.head_ref),
            None => self.head_ref.clone(),
        }
    }

    /// La révision de tête abrégée.
    pub fn short_sha(&self) -> &str {
        self.head_sha.get(..7).unwrap_or(&self.head_sha)
    }

    pub(crate) fn from_rest(v: &Value, account: &str, at_ms: i64) -> Option<Self> {
        let text = |v: &Value| v.as_str().map(str::to_string);
        let base = &v["base"];
        let pr = PrRef::github(
            base["repo"]["owner"]["login"].as_str()?,
            base["repo"]["name"].as_str()?,
            v["number"].as_u64()?,
        )?;
        let head = &v["head"];
        let merged = v["merged_at"].is_string() || v["merged"].as_bool() == Some(true);
        let state = match (v["state"].as_str()?, merged) {
            ("closed", true) => "MERGED",
            ("open", false) => "OPEN",
            ("closed", false) => "CLOSED",
            _ => return None,
        };
        let head_sha = text(&head["sha"])?;
        if !pr_from_url(v["html_url"].as_str()?)?.same(&pr)
            || !(7..=64).contains(&head_sha.len())
            || !head_sha.bytes().all(|b| b.is_ascii_hexdigit())
            || !valid_name(account)
            || head["ref"].as_str()?.trim().is_empty()
            || base["ref"].as_str()?.trim().is_empty()
        {
            return None;
        }
        let url = pr.url();
        Some(Self {
            title: text(&v["title"]).unwrap_or_default(),
            url,
            state: state.into(),
            is_draft: v["draft"].as_bool().unwrap_or(false),
            base_ref: text(&base["ref"])?,
            base_sha: text(&base["sha"]),
            head_owner: text(&head["repo"]["owner"]["login"]),
            head_repo: text(&head["repo"]["name"]),
            head_ref: text(&head["ref"])?,
            head_sha,
            observed_at_ms: at_ms,
            account: account.into(),
            pr,
        })
    }
}

/// Comment la liaison a été proposée ou retenue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkOrigin {
    /// Saisie d'une URL, d'un numéro qualifié ou choix parmi des candidates.
    Manual,
    /// Le reçu `task.changes_published` de la tâche.
    Published,
    /// La branche du worktree exact.
    Suggested,
}

/// Un rattachement retenu explicitement pour la tâche.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrLink {
    pub pr: PrRef,
    pub origin: LinkOrigin,
    #[serde(default)]
    pub head_owner: Option<String>,
    pub head_ref: String,
    pub linked_at_ms: i64,
    pub account: String,
}

// ---------- reçu de publication ----------

/// Ce que le reçu de publication dit de la PR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishedLink {
    Pull(PrRef),
    /// Seule une URL de comparaison a été donnée : aucune PR.
    Compare,
    Missing,
    /// La création de la PR a échoué (`pullRequestError`).
    Failed(String),
}

/// Interprète `pullRequest` (`kind`, `url`) et `pullRequestError` d'un reçu.
pub fn published_link(compare: bool, url: Option<&str>, error: Option<&str>) -> PublishedLink {
    let compare_url =
        url.is_some_and(|u| matches!(github_segments(u).as_deref(), Ok([_, _, "compare", ..])));
    if compare || compare_url {
        return PublishedLink::Compare;
    }
    if let Some(pr) = url.and_then(|url| pr_from_url(url).or_else(|| gitlab::mr_from_url(url))) {
        return PublishedLink::Pull(pr);
    }
    match error.map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) => PublishedLink::Failed(e.into()),
        None => PublishedLink::Missing,
    }
}

/// Le dernier reçu `task.changes_published` de la tâche.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedPr {
    /// Rang de l'événement dans le journal du harness.
    pub seq: i64,
    pub ts_ms: i64,
    /// Branche poussée.
    pub branch: String,
    pub commit: String,
    /// Remote du reçu : nom (`origin`) ou adresse.
    pub remote: String,
    pub link: PublishedLink,
}

// ---------- lectures ----------

/// Ce qu'une recherche sur la forge a donné.
#[derive(Clone, Debug, PartialEq, Eq)]
// API publique filtrée par motif dans inser-agents et inser-agents-shell : mettre `Found` en boîte la changerait pour un gain nul sur une valeur de passage.
#[allow(clippy::large_enum_variant)]
pub enum Lookup {
    Found(PrSnapshot),
    /// Plusieurs PR qualifiées, ou un numéro seul : l'utilisateur choisit.
    Candidates(Vec<PrSnapshot>),
    /// La forge a répondu : aucune PR.
    Empty,
    Unavailable(String),
    Forbidden(String),
}

/// Le compte de la forge, ou pourquoi il est inconnu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeState {
    Ready(String),
    Unavailable(String),
    Forbidden(String),
}

impl ForgeState {
    pub fn account(&self) -> Option<&str> {
        match self {
            Self::Ready(account) => Some(account),
            _ => None,
        }
    }
}

/// Un remote GitHub du worktree (son adresse n'est pas gardée).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub owner: String,
    pub repo: String,
}

/// Ce que la fiche demande de lire.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkRequest {
    /// Le dossier exact de la session (worktree, ou projet si elle y travaille sur place).
    pub folder: Option<String>,
    /// Les choix explicites à relire.
    pub links: Vec<PrRef>,
    /// Le reçu, s'il n'est ni masqué ni remplacé par un choix explicite.
    pub published: Option<PublishedPr>,
    /// Faux après un retrait ou quand un choix explicite existe.
    pub suggest: bool,
}

/// Les réponses de la forge pour une ouverture de fiche.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkReport {
    /// L'instance GitLab lue ; `None` : GitHub.
    pub host: Option<String>,
    /// L'hôte des remotes, quand il n'a pas été lu, et pourquoi.
    pub unread: Option<(String, Trouble)>,
    pub read_at_ms: i64,
    pub forge: ForgeState,
    pub remotes: Vec<Remote>,
    pub links: Vec<(PrRef, Lookup)>,
    pub published: Option<Lookup>,
    pub suggestion: Option<Lookup>,
}

// ---------- ce que la tâche garde ----------

/// Ce que le profil garde pour une tâche : choix explicites (un par dépôt de base), retrait
/// local, et derniers états lus (datés, par compte).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPrLinks {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub links: Vec<PrLink>,
    /// Retrait local : reçu antérieur et suggestion restent masqués jusqu'au prochain choix.
    #[serde(default)]
    pub unlinked_at_ms: Option<i64>,
    #[serde(default)]
    pub last: Vec<PrSnapshot>,
}

impl TaskPrLinks {
    fn stamp(&mut self) {
        let gitlab = self.links.iter().map(|l| &l.pr).chain(self.last.iter().map(|s| &s.pr)).any(|pr| pr.kind() == ForgeKind::GitLab);
        self.version = if gitlab { LINKS_VERSION } else { 1 };
    }

    /// Retient `snapshot` : remplace le lien du même dépôt de base et lève le masque.
    pub fn choose(&mut self, snapshot: &PrSnapshot, origin: LinkOrigin, at_ms: i64) {
        let repo = snapshot.pr.repo_key();
        self.links.retain(|l| l.pr.repo_key() != repo);
        self.links.push(PrLink {
            pr: snapshot.pr.clone(),
            origin,
            head_owner: snapshot.head_owner.clone(),
            head_ref: snapshot.head_ref.clone(),
            linked_at_ms: at_ms,
            account: snapshot.account.clone(),
        });
        self.unlinked_at_ms = None;
        self.remember(snapshot.clone());
        self.stamp();
    }

    /// Retrait local de `pr` ; GitHub n'est pas contacté.
    pub fn unlink(&mut self, pr: &PrRef, at_ms: i64) {
        self.links.retain(|l| !l.pr.same(pr));
        self.last.retain(|s| !s.pr.same(pr));
        self.unlinked_at_ms = Some(at_ms);
        self.stamp();
    }

    fn remember(&mut self, snapshot: PrSnapshot) {
        self.last.retain(|s| !s.pr.same(&snapshot.pr));
        self.last.push(snapshot);
        if self.last.len() > MAX_CACHED {
            let cut = self.last.len() - MAX_CACHED;
            self.last.drain(..cut);
        }
    }

    /// Prend en compte une lecture : un autre compte invalide les états gardés, chaque PR liée
    /// ou proposée lue avec succès devient le dernier état. Une lecture en échec ne retire rien.
    /// Rend vrai si quelque chose a changé.
    pub fn observe(&mut self, report: &LinkReport) -> bool {
        let before = self.clone();
        if matches!(report.forge, ForgeState::Forbidden(_)) {
            self.last.clear();
        } else if let Some(account) = report.forge.account() {
            self.last.retain(|s| {
                s.account == account
                    && !report.links.iter().any(|(pr, result)| {
                        pr.same(&s.pr) && matches!(result, Lookup::Forbidden(_) | Lookup::Empty)
                    })
            });
        }
        let found = report
            .links
            .iter()
            .map(|(_, l)| l)
            .chain(report.published.iter())
            .chain(report.suggestion.iter())
            .filter_map(|l| match l {
                Lookup::Found(s) if report.forge.account() == Some(s.account.as_str()) => {
                    Some(s.clone())
                }
                _ => None,
            });
        for snapshot in found.collect::<Vec<_>>() {
            self.remember(snapshot);
        }
        if *self != before {
            self.stamp();
        }
        *self != before
    }

    pub fn cached(&self, pr: &PrRef) -> Option<&PrSnapshot> {
        self.last.iter().find(|s| s.pr.same(pr))
    }

    /// La PR à montrer sans rien relire : le dernier choix explicite, sinon la dernière vue pour
    /// cette session, qu'un retrait masque. Son état est celui de `observed_at_ms`, pas du moment.
    pub fn known(&self) -> Option<(&PrRef, Option<&PrSnapshot>)> {
        if let Some(link) = self.links.last() {
            return Some((&link.pr, self.cached(&link.pr)));
        }
        if self.unlinked_at_ms.is_some() {
            return None;
        }
        self.last.iter().max_by_key(|s| s.observed_at_ms).map(|s| (&s.pr, Some(s)))
    }

    /// Le reçu est masqué s'il précède le dernier retrait.
    pub fn masks(&self, published: &PublishedPr) -> bool {
        self.unlinked_at_ms.is_some_and(|at| published.ts_ms <= at)
    }

    /// Ce que la fiche doit lire pour cette tâche.
    pub fn request(&self, folder: Option<String>, published: Option<PublishedPr>) -> LinkRequest {
        let explicit = !self.links.is_empty();
        LinkRequest {
            folder,
            links: self.links.iter().map(|l| l.pr.clone()).collect(),
            published: published.filter(|p| !explicit && !self.masks(p)),
            suggest: !explicit && self.unlinked_at_ms.is_none(),
        }
    }
}

// ---------- résolution ----------

/// Une PR montrée par la fiche.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveLink {
    pub pr: PrRef,
    pub origin: LinkOrigin,
    /// Retenue explicitement (gardée dans le profil).
    pub saved: bool,
    /// Le dernier état : lu maintenant, ou gardé (daté) pour le compte courant.
    pub snapshot: Option<PrSnapshot>,
    /// `snapshot` vient de la lecture en cours ; sinon il est ancien et non modifiable.
    pub fresh: bool,
}

/// Ce que la dernière lecture permet d'affirmer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ForgeStatus {
    /// Aucune lecture encore.
    #[default]
    Pending,
    Fresh,
    /// Réponse vide autorisée.
    Empty,
    Unavailable(String),
    Forbidden(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolution {
    pub active: Vec<ActiveLink>,
    pub candidates: Vec<PrSnapshot>,
    pub status: ForgeStatus,
    /// Ce qui a été écarté, en clair (URL de comparaison, reçu non concordant…).
    pub notes: Vec<String>,
    pub account: Option<String>,
}

fn status_of(lookup: &Lookup) -> ForgeStatus {
    match lookup {
        Lookup::Found(_) | Lookup::Candidates(_) => ForgeStatus::Fresh,
        Lookup::Empty => ForgeStatus::Empty,
        Lookup::Unavailable(e) => ForgeStatus::Unavailable(e.clone()),
        Lookup::Forbidden(e) => ForgeStatus::Forbidden(e.clone()),
    }
}

fn forge_status(report: Option<&LinkReport>) -> ForgeStatus {
    match report.map(|r| &r.forge) {
        None => ForgeStatus::Pending,
        Some(ForgeState::Ready(_)) => ForgeStatus::Fresh,
        Some(ForgeState::Unavailable(e)) => ForgeStatus::Unavailable(e.clone()),
        Some(ForgeState::Forbidden(e)) => ForgeStatus::Forbidden(e.clone()),
    }
}

/// Le dépôt source attendu par le reçu : adresse GitHub, ou nom d'un remote du worktree.
fn published_repo(published: &PublishedPr, remotes: &[Remote]) -> Option<(String, String)> {
    let gitlab = || gitlab::remote(&published.remote).and_then(|(_, path)| path.rsplit_once('/').map(|(o, r)| (o.to_string(), r.to_string())));
    github_repo_of_remote(&published.remote).or_else(gitlab).or_else(|| {
        remotes
            .iter()
            .find(|r| r.name == published.remote)
            .map(|r| (r.owner.clone(), r.repo.clone()))
    })
}

/// Une branche homonyme de fork ne prouve rien si le dépôt source du reçu est inconnu.
fn matches_published(published: &PublishedPr, snapshot: &PrSnapshot, remotes: &[Remote]) -> bool {
    if snapshot.head_ref != published.branch {
        return false;
    }
    match published_repo(published, remotes) {
        Some((owner, repo)) => {
            snapshot
                .head_owner
                .as_deref()
                .is_some_and(|o| o.eq_ignore_ascii_case(&owner))
                && snapshot
                    .head_repo
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(&repo))
        }
        None => false,
    }
}

/// Choisit ce que la fiche montre. Sans lecture (`report` absent), les derniers états gardés
/// sont montrés comme anciens.
pub fn resolve(
    saved: &TaskPrLinks,
    published: Option<&PublishedPr>,
    report: Option<&LinkReport>,
) -> Resolution {
    let account = report.and_then(|r| r.forge.account()).map(str::to_string);
    // Un changement de compte invalide les lectures en cache.
    let cached = |pr: &PrRef| {
        if report.is_some_and(|r| {
            matches!(r.forge, ForgeState::Forbidden(_))
                || r.links
                    .iter()
                    .any(|(p, l)| p.same(pr) && matches!(l, Lookup::Forbidden(_) | Lookup::Empty))
        }) {
            return None;
        }
        saved
            .cached(pr)
            .filter(|s| account.as_deref().is_none_or(|a| s.account == a))
            .cloned()
    };
    let mut out = Resolution {
        account: account.clone(),
        status: forge_status(report),
        ..Resolution::default()
    };
    let stale = |pr: &PrRef, origin: LinkOrigin, is_saved: bool| ActiveLink {
        pr: pr.clone(),
        origin,
        saved: is_saved,
        snapshot: cached(pr),
        fresh: false,
    };

    // 1. Les choix explicites.
    if !saved.links.is_empty() {
        let mut statuses = Vec::new();
        for link in &saved.links {
            let lookup = report.and_then(|r| {
                r.links
                    .iter()
                    .find(|(p, _)| p.same(&link.pr))
                    .map(|(_, l)| l)
            });
            match lookup {
                Some(Lookup::Found(s)) => out.active.push(ActiveLink {
                    pr: link.pr.clone(),
                    origin: link.origin,
                    saved: true,
                    snapshot: Some(s.clone()),
                    fresh: true,
                }),
                other => {
                    if let Some(l) = other {
                        statuses.push(status_of(l));
                    }
                    out.active.push(stale(&link.pr, link.origin, true));
                }
            }
        }
        // Le plus grave l'emporte : droits, indisponibilité, puis réponse vide.
        if let Some(worst) = statuses
            .iter()
            .find(|s| matches!(s, ForgeStatus::Forbidden(_)))
            .or_else(|| {
                statuses
                    .iter()
                    .find(|s| matches!(s, ForgeStatus::Unavailable(_)))
            })
            .or_else(|| statuses.iter().find(|s| matches!(s, ForgeStatus::Empty)))
        {
            out.status = worst.clone();
        }
        return out;
    }

    // 2. Le reçu de publication de la tâche, s'il n'est pas masqué par un retrait.
    if let Some(p) = published.filter(|p| !saved.masks(p)) {
        match &p.link {
            PublishedLink::Compare => out.notes.push(
                tr(
                    "Publish gave a comparison link: no pull request was opened",
                    "« Publier » a donné un lien de comparaison : aucune pull request n’a été ouverte",
                )
                .into(),
            ),
            PublishedLink::Failed(e) => {
                out.notes.push(tr_format!("Publish did not open a pull request: {e}", "« Publier » n’a pas ouvert de pull request : {e}"))
            }
            PublishedLink::Missing => {}
            PublishedLink::Pull(pr) => {
                let remotes = report.map(|r| r.remotes.as_slice()).unwrap_or_default();
                match report.and_then(|r| r.published.as_ref()) {
                    Some(Lookup::Found(s)) if matches_published(p, s, remotes) => {
                        out.active.push(ActiveLink {
                            pr: pr.clone(),
                            origin: LinkOrigin::Published,
                            saved: false,
                            snapshot: Some(s.clone()),
                            fresh: true,
                        });
                        out.status = ForgeStatus::Fresh;
                        return out;
                    }
                    Some(Lookup::Found(s)) => out.notes.push(tr_format!(
                        "The published pull request {} comes from {}, not from the published branch {}",
                        "La pull request publiée {} vient de {}, pas de la branche publiée {}",
                        pr.label(),
                        s.source_label(),
                        p.branch
                    )),
                    Some(Lookup::Empty) => out.notes.push(tr_format!(
                        "The published pull request {} was not found",
                        "La pull request publiée {} est introuvable",
                        pr.label()
                    )),
                    other => {
                        // Forge muette : le reçu reste la meilleure source, avec son dernier état.
                        if let Some(l) = other {
                            out.status = status_of(l);
                        }
                        out.active.push(stale(pr, LinkOrigin::Published, false));
                        return out;
                    }
                }
            }
        }
    }

    // 3. La suggestion du worktree exact, masquée après un retrait.
    if saved.unlinked_at_ms.is_some() {
        if out.status == ForgeStatus::Fresh {
            out.status = ForgeStatus::Empty;
        }
        return out;
    }
    match report.and_then(|r| r.suggestion.as_ref()) {
        Some(Lookup::Found(s)) => {
            out.active.push(ActiveLink {
                pr: s.pr.clone(),
                origin: LinkOrigin::Suggested,
                saved: false,
                snapshot: Some(s.clone()),
                fresh: true,
            });
            out.status = ForgeStatus::Fresh;
        }
        Some(Lookup::Candidates(list)) => {
            out.candidates = list.clone();
            out.status = ForgeStatus::Fresh;
        }
        Some(other) => out.status = status_of(other),
        None if out.status == ForgeStatus::Fresh => out.status = ForgeStatus::Empty,
        None => {}
    }
    out
}

// ---------- accès à la forge (lecture seule) ----------

/// Les programmes appelés : `gh`, `glab` et `git` du PATH, ou les doubles de la démo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeTools {
    pub gh: String,
    pub git: String,
    /// `glab` et les instances déclarées. Vide : aucune instance GitLab n'est jointe.
    pub glab: GlabTools,
}

impl Default for ForgeTools {
    fn default() -> Self {
        Self {
            gh: "gh".into(),
            git: "git".into(),
            glab: GlabTools::local(),
        }
    }
}

impl ForgeTools {
    /// Harness simulé : `INSER_MOCK_FORGE_DIR` désigne un dossier qui contient les doubles `gh`,
    /// `glab` et `git`. Sans lui, la démo ne lit aucune forge.
    pub fn demo() -> Option<Self> {
        if !cfg!(feature = "automation") {
            return None;
        }
        let glab = |program: &str| GlabTools::of(program.into());
        if matches!(std::env::var("INSER_MOCK_FORGE").as_deref(), Ok("review" | "gitlab")) {
            return Some(Self {
                gh: "inser-test:gh".into(),
                git: "inser-test:git".into(),
                glab: glab("inser-test:glab"),
            });
        }
        let dir = PathBuf::from(std::env::var_os("INSER_MOCK_FORGE_DIR")?);
        if !dir.is_absolute() {
            return None;
        }
        let exe = |name: &str| {
            dir.join(if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.to_string()
            })
            .to_string_lossy()
            .into_owned()
        };
        Some(Self {
            gh: exe("gh"),
            git: exe("git"),
            glab: glab(&exe("glab")),
        })
    }
}

/// Seules ces lectures peuvent partir : `gh api --method GET --hostname github.com [--include] <chemin>`,
/// et, dans le dossier de la session (`git -C <dossier>`), `rev-parse --abbrev-ref HEAD`,
/// l'upstream de la branche et `remote -v`.
pub fn read_only(tools: &ForgeTools, request: &ExecRequest) -> Result<(), String> {
    let all: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let args: &[&str] = match all.as_slice() {
        ["-C", folder, rest @ ..] if request.program == tools.git && !folder.starts_with('-') => {
            rest
        }
        _ if request.program == tools.git => &[],
        all => all,
    };
    let allowed = if request.program == tools.gh {
        match args {
            // `--include` (US12) : en-têtes de quota et de pagination, toujours en lecture.
            // `--allow-escape-sequences` : les journaux de GitHub Actions, que `gh` refuse sinon.
            ["api", "--method", "GET", "--hostname", host, endpoint]
            | ["api", "--method", "GET", "--hostname", host, "--include", endpoint]
            | ["api", "--method", "GET", "--hostname", host, "--include", "--allow-escape-sequences", endpoint] => {
                *host == FORGE_HOST
                    && !endpoint.starts_with('-')
                    && (*endpoint == "user" || endpoint.starts_with("repos/"))
                    && endpoint.chars().all(|c| c.is_ascii_graphic())
            }
            _ => false,
        }
    } else if request.program == tools.git {
        matches!(
            args,
            ["rev-parse", "--abbrev-ref", "HEAD"]
                | [
                    "rev-parse",
                    "--abbrev-ref",
                    "--symbolic-full-name",
                    "@{upstream}"
                ]
                | ["remote", "-v"]
        )
    } else {
        false
    };
    if allowed {
        Ok(())
    } else {
        Err(tr(
            "Refused: the session panel only reads from GitHub",
            "Refusé : la fiche de session ne fait que lire GitHub",
        )
        .into())
    }
}

/// Lance une commande. Les tests fournissent une forge simulée.
#[async_trait]
pub trait ForgeRunner: Send + Sync {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError>;

    fn observed_account(&self, _account: &str) {}

    /// Tête qualifiée avant agrégation, sans préjuger du choix de la PR.
    fn observed_pr(&self, snapshot: &PrSnapshot) {
        self.observed_head(&snapshot.pr, &snapshot.account, &snapshot.head_sha);
    }

    fn observed_head(&self, _pr: &PrRef, _account: &str, _head: &str) {}
}

/// Même transport pour l’actualisation, la saisie et la recherche par branche.
/// Seules les identités utiles au refus sont transmises avant le rapport final.
pub enum ForgeObservation {
    Account(String),
    Head(PrRef, String, String),
}

pub struct ObservedForge {
    pub runner: std::sync::Arc<dyn ForgeRunner>,
    pub observations: crate::Sink<ForgeObservation>,
}

#[async_trait]
impl ForgeRunner for ObservedForge {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        self.runner.exec(request).await
    }

    fn observed_account(&self, account: &str) {
        (self.observations)(ForgeObservation::Account(account.into()));
    }

    fn observed_head(&self, pr: &PrRef, account: &str, head: &str) {
        (self.observations)(ForgeObservation::Head(pr.clone(), account.into(), head.into()));
    }
}

/// Les programmes de la machine locale.
pub struct LocalForge;

#[async_trait]
impl ForgeRunner for LocalForge {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        #[cfg(feature = "automation")]
        if request.program.starts_with("inser-test:") {
            return Ok(fixture::read(request));
        }
        LocalBackend.exec(request, CancelToken::default()).await
    }
}

/// Pourquoi une lecture n'a rien donné.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    NotFound,
    Forbidden(String),
    Unavailable(String),
}

impl From<Failure> for Lookup {
    fn from(f: Failure) -> Self {
        match f {
            Failure::NotFound => Lookup::Empty,
            Failure::Forbidden(e) => Lookup::Forbidden(e),
            Failure::Unavailable(e) => Lookup::Unavailable(e),
        }
    }
}

/// Aucun compte connecté à `gh` : un 401, le message de `gh` qui renvoie à `gh auth login`, ou
/// son code de sortie 4 (« authentification requise »). Un 403 authentifié n'en est pas un.
pub(crate) fn signed_out(out: &ExecOutput) -> bool {
    let err = out.stderr_text().to_ascii_lowercase();
    out.code == Some(4)
        || ["http 401", "requires authentication", "bad credentials", "must authenticate", "gh auth login"]
            .iter()
            .any(|k| err.contains(k))
}

/// Le motif d'une lecture refusée faute de compte connecté, avec le geste qui la débloque.
pub fn signed_out_reason() -> String {
    tr(
        "gh is not signed in to GitHub (run `gh auth login`, then read again)",
        "gh n’est pas connecté à GitHub (lance `gh auth login`, puis relis)",
    )
    .into()
}

/// La sortie standard d’erreur peut inclure une URL d’accès ou un identifiant.
fn said(out: &ExecOutput) -> String {
    let err = out.stderr_text().to_ascii_lowercase();
    if err.contains("rate limit") {
        return tr(
            "GitHub read limit reached",
            "Limite de lecture GitHub atteinte",
        )
        .into();
    }
    if signed_out(out) {
        return signed_out_reason();
    }
    if err.contains("error connecting") {
        return tr(
            "connection to api.github.com failed",
            "connexion à api.github.com impossible",
        )
        .into();
    }
    match out.code {
        Some(code) => tr_format!("exit code {code}", "code {code}"),
        None => tr("no response", "aucune réponse").into(),
    }
}

fn classify(out: &ExecOutput) -> Failure {
    if out.timed_out {
        return Failure::Unavailable(tr_format!(
            "GitHub did not respond within {} s",
            "GitHub n’a pas répondu en {} s",
            DEADLINE.as_secs()
        ));
    }
    let all = out.stderr_text().to_lowercase();
    if all.contains("http 404") || all.contains("not found") {
        return Failure::NotFound;
    }
    // Sans compte, rien ne distingue un dépôt privé d'un dépôt absent : le geste attendu est
    // de se connecter, pas « gh : code 1 ».
    if signed_out(out) && !all.contains("rate limit") {
        return Failure::Forbidden(signed_out_reason());
    }
    if [
        "http 401",
        "http 403",
        "gh auth login",
        "bad credentials",
        "resource not accessible",
        "must authenticate",
        "saml",
    ]
    .iter()
    .any(|k| all.contains(k))
    {
        // Un quota de lecture atteint n'est pas un refus de droits.
        if !all.contains("rate limit") {
            return Failure::Forbidden(tr_format!("gh: {}", "gh : {}", said(out)));
        }
    }
    Failure::Unavailable(tr_format!("gh: {}", "gh : {}", said(out)))
}

/// Encode une valeur de requête (`propriétaire:branche`) : tout sauf lettres, chiffres et
/// `-._~`, donc `:`, `{` et `}` aussi. `gh api` substitue `:owner`, `:repo`, `:branch` et `{…}`
/// dans son chemin (constaté sur gh 2.106.1) ; une valeur encodée n'en contient jamais. Aussi
/// la règle de la publication et de la pile (US75).
pub(super) fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

struct Forge<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
    /// Le dossier exact de la session, lu par `git -C`.
    folder: Option<PathBuf>,
    now_ms: i64,
}

impl Forge<'_> {
    /// `gh` part d'un dossier neutre : il ne lit ni le dépôt ni sa configuration. `git` vise le
    /// dossier de la session par `-C`, qui peut aussi être lu par un double en démo.
    async fn run(&self, program: &str, args: &[&str]) -> Result<ExecOutput, Failure> {
        let mut all: Vec<String> = Vec::new();
        if program == self.tools.git {
            let folder = self.folder.as_ref().ok_or_else(|| {
                Failure::Unavailable(tr("No session folder", "Aucun dossier de session").into())
            })?;
            all.push("-C".into());
            all.push(folder.to_string_lossy().into_owned());
        }
        all.extend(args.iter().map(|a| a.to_string()));
        let mut request = ExecRequest::new(program, std::env::temp_dir()).args(all);
        request.env = vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
        ];
        request.timeout = Some(DEADLINE);
        // Le contrôle reste actif quel que soit le lanceur.
        read_only(self.tools, &request).map_err(Failure::Forbidden)?;
        match self.runner.exec(&request).await {
            Ok(out) => Ok(out),
            Err(BackendError::ProgramNotFound(_)) => {
                Err(Failure::Unavailable(if program == self.tools.gh {
                    tr(
                    "gh not found. Install GitHub CLI (gh) to read this session’s pull request",
                    "gh introuvable : installe GitHub CLI (gh) pour lire la pull request de la session",
                )
                .into()
                } else {
                    tr("Git was not found", "git est introuvable").into()
                }))
            }
            Err(e) => Err(Failure::Unavailable(e.to_string())),
        }
    }

    async fn gh_get(&self, endpoint: &str) -> Result<Value, Failure> {
        // `gh` remplacerait `:owner`, `:repo`, `:branch` et `{…}` par des valeurs lues dans un
        // dépôt local : seul un chemin littéral part.
        if endpoint.contains([':', '{', '}']) {
            return Err(Failure::Forbidden(
                tr(
                    "Refused: a GitHub path that gh would rewrite",
                    "Refusé : un chemin GitHub que gh réécrirait",
                )
                .into(),
            ));
        }
        let out = self
            .run(
                &self.tools.gh,
                &["api", "--method", "GET", "--hostname", FORGE_HOST, endpoint],
            )
            .await?;
        if !out.success() || out.timed_out {
            return Err(classify(&out));
        }
        serde_json::from_slice(&out.stdout).map_err(|e| {
            Failure::Unavailable(tr_format!(
                "gh: could not read the response ({e})",
                "gh : réponse illisible ({e})"
            ))
        })
    }

    /// La sortie de git, ou `None` si la commande échoue (pas d'upstream, pas un dépôt).
    async fn git(&self, args: &[&str]) -> Result<Option<String>, Failure> {
        let out = self.run(&self.tools.git, args).await?;
        Ok((out.success() && !out.timed_out).then(|| out.stdout_text().trim().to_string()))
    }

    async fn account(&self) -> ForgeState {
        match self.gh_get("user").await {
            Ok(v) => match v["login"].as_str() {
                Some(login) if valid_login(login) => {
                    self.runner.observed_account(login);
                    ForgeState::Ready(login.into())
                }
                _ => ForgeState::Unavailable(
                    tr("gh: could not read the account", "gh : compte illisible").into(),
                ),
            },
            Err(Failure::Forbidden(e)) => ForgeState::Forbidden(e),
            Err(Failure::Unavailable(e)) => ForgeState::Unavailable(e),
            Err(Failure::NotFound) => ForgeState::Forbidden(
                tr("gh: no GitHub account", "gh : aucun compte GitHub").into(),
            ),
        }
    }

    async fn view(&self, pr: &PrRef, account: &str) -> Lookup {
        let endpoint = format!("repos/{}/{}/pulls/{}", pr.owner, pr.repo, pr.number);
        match self.gh_get(&endpoint).await {
            Ok(v) => match PrSnapshot::from_rest(&v, account, self.now_ms) {
                Some(s) if s.pr.same(pr) => {
                    self.runner.observed_pr(&s);
                    Lookup::Found(s)
                }
                _ => Lookup::Unavailable(
                    tr(
                        "gh: unexpected pull request response",
                        "gh : réponse inattendue pour la pull request",
                    )
                    .into(),
                ),
            },
            Err(f) => f.into(),
        }
    }

    /// Les PR de `base` dont la source est exactement `owner:reference`.
    async fn search(
        &self,
        base: &Remote,
        owner: &str,
        reference: &str,
        account: &str,
    ) -> Result<Vec<PrSnapshot>, Failure> {
        self.search_page(base, owner, reference, account)
            .await
            .map(|(list, _)| list)
    }

    /// [`Self::search`], et vrai si la page lue est pleine ([`PAGE_SIZE`]) : d'autres PR peuvent
    /// exister au-delà.
    async fn search_page(
        &self,
        base: &Remote,
        owner: &str,
        reference: &str,
        account: &str,
    ) -> Result<(Vec<PrSnapshot>, bool), Failure> {
        let endpoint = format!(
            "repos/{}/{}/pulls?head={}&state=all&per_page={PAGE_SIZE}",
            base.owner,
            base.repo,
            encode(&format!("{owner}:{reference}"))
        );
        let v = self.gh_get(&endpoint).await?;
        let list = v.as_array().ok_or_else(|| {
            Failure::Unavailable(tr("gh: unexpected response", "gh : réponse inattendue").into())
        })?;
        let snapshots = list
            .iter()
            .map(|p| {
                let item = PrSnapshot::from_rest(p, account, self.now_ms).filter(|s| {
                    s.pr.owner.eq_ignore_ascii_case(&base.owner)
                        && s.pr.repo.eq_ignore_ascii_case(&base.repo)
                });
                item.ok_or_else(|| {
                    Failure::Unavailable(
                        tr(
                            "gh: inconsistent pull request list",
                            "gh : liste de pull requests incohérente",
                        )
                        .into(),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let full = list.len() >= PAGE_SIZE;
        let snapshots = snapshots
            .into_iter()
            .filter(|s| {
                s.head_ref == reference
                    && s.head_owner
                        .as_deref()
                        .is_some_and(|o| o.eq_ignore_ascii_case(owner))
            })
            .inspect(|s| self.runner.observed_pr(s))
            .collect();
        Ok((snapshots, full))
    }

    /// Les remotes du dossier : nom et adresse, dans l'ordre de `git`.
    async fn remote_lines(&self) -> Result<Vec<(String, String)>, Failure> {
        let text = self.git(&["remote", "-v"]).await?.unwrap_or_default();
        let pair = |line: &str| {
            let mut parts = line.split_whitespace();
            Some((parts.next()?.to_string(), parts.next()?.to_string()))
        };
        Ok(text.lines().filter_map(pair).collect())
    }
}

/// Les dépôts GitHub parmi ces remotes, dédoublonnés.
fn github_remotes(lines: &[(String, String)]) -> Vec<Remote> {
    let mut out: Vec<Remote> = Vec::new();
    for (name, url) in lines {
        let Some((owner, repo)) = github_repo_of_remote(url) else {
            continue;
        };
        if !out.iter().any(|r| r.name == *name) {
            out.push(Remote {
                name: name.clone(),
                owner,
                repo,
            });
        }
    }
    out
}

/// Les dépôts distincts parmi les remotes, `MAX_REPOS` au plus.
fn distinct_repos(remotes: &[Remote]) -> Vec<Remote> {
    let mut out: Vec<Remote> = Vec::new();
    for r in remotes {
        if !out
            .iter()
            .any(|o| o.owner.eq_ignore_ascii_case(&r.owner) && o.repo.eq_ignore_ascii_case(&r.repo))
        {
            out.push(r.clone());
        }
    }
    out.truncate(MAX_REPOS);
    out
}

/// Le nombre de dépôts distincts parmi les remotes, sans borne.
fn distinct_repos_count(remotes: &[Remote]) -> usize {
    let mut seen: Vec<(String, String)> = Vec::new();
    for r in remotes {
        let key = (r.owner.to_lowercase(), r.repo.to_lowercase());
        if !seen.contains(&key) {
            seen.push(key);
        }
    }
    seen.len()
}

/// Rassemble des résultats par dépôt : une indisponibilité rend la liste incomplète, donc
/// inutilisable ; un dépôt sans droits est ignoré si un autre a répondu. `suggestion` : une
/// seule PR ouverte (ou une seule PR) est retenue ; sinon tout reste à choisir.
fn combine(results: Vec<Result<Vec<PrSnapshot>, Failure>>, suggestion: bool) -> Lookup {
    let mut found: Vec<PrSnapshot> = Vec::new();
    let (mut forbidden, mut answered) = (None, false);
    for result in results {
        match result {
            Ok(list) => {
                answered = true;
                for s in list {
                    if !found.iter().any(|f| f.pr.same(&s.pr)) {
                        found.push(s);
                    }
                }
            }
            Err(Failure::NotFound) => answered = true,
            Err(Failure::Unavailable(e)) => return Lookup::Unavailable(e),
            Err(Failure::Forbidden(e)) => forbidden = Some(e),
        }
    }
    if let (Some(e), false) = (&forbidden, answered) {
        return Lookup::Forbidden(e.clone());
    }
    // Les PR ouvertes d'abord : une ancienne PR fermée de la même branche ne fait pas hésiter.
    if suggestion && found.iter().any(|s| s.state == "OPEN") {
        found.retain(|s| s.state == "OPEN");
    }
    found.sort_by(|a, b| {
        a.pr.repo_key()
            .cmp(&b.pr.repo_key())
            .then(a.pr.number.cmp(&b.pr.number))
    });
    match found.len() {
        0 => Lookup::Empty,
        1 if suggestion => Lookup::Found(found.remove(0)),
        _ => Lookup::Candidates(found),
    }
}

/// La suggestion du worktree exact : sa branche et son upstream, cherchés dans les dépôts de
/// ses remotes. Aucune PR n'est retenue sur le seul nom de branche. Vrai en second : la tête du
/// dossier est détachée (US75), et rien n'est cherché.
async fn suggest(forge: &Forge<'_>, remotes: &[Remote], account: &str) -> (Lookup, bool) {
    let branch = match forge.git(&["rev-parse", "--abbrev-ref", "HEAD"]).await {
        Ok(Some(b)) if !b.is_empty() && b != "HEAD" => b,
        Ok(head) => return (Lookup::Empty, head.as_deref() == Some("HEAD")),
        Err(f) => return (f.into(), false),
    };
    (suggest_named(forge, remotes, account, branch).await, false)
}

async fn suggest_named(forge: &Forge<'_>, remotes: &[Remote], account: &str, branch: String) -> Lookup {
    let upstream = match forge
        .git(&[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ])
        .await
    {
        Ok(u) => u,
        Err(f) => return f.into(),
    };
    // Avec un upstream connu, seule sa source compte ; sinon chaque remote est une source possible.
    let upstream = upstream.and_then(|u| {
        remotes.iter().find_map(|r| {
            u.strip_prefix(&format!("{}/", r.name))
                .map(|b| (r.clone(), b.to_string()))
        })
    });
    let (owners, reference): (Vec<String>, String) = match upstream {
        Some((remote, b)) => (vec![remote.owner], b),
        None => (
            distinct_repos(remotes)
                .into_iter()
                .map(|r| r.owner)
                .collect(),
            branch,
        ),
    };
    let bases = distinct_repos(remotes);
    if bases.is_empty() {
        return Lookup::Empty;
    }
    let mut owners_seen: Vec<String> = Vec::new();
    for o in owners {
        if !owners_seen.iter().any(|s| s.eq_ignore_ascii_case(&o)) {
            owners_seen.push(o);
        }
    }
    let searches = bases
        .iter()
        .flat_map(|base| owners_seen.iter().map(move |owner| (base, owner)));
    let results = futures::future::join_all(
        searches.map(|(base, owner)| forge.search(base, owner, &reference, account)),
    )
    .await;
    combine(results, true)
}

fn folder_path(folder: Option<&str>) -> Option<PathBuf> {
    folder
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
}

/// Lit le compte, les choix explicites, le reçu et la suggestion du worktree exact.
pub async fn gather(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    request: &LinkRequest,
    now_ms: i64,
) -> LinkReport {
    gather_head(runner, tools, request, now_ms).await.0
}

fn read_lines(lines: &Option<Result<Vec<(String, String)>, Failure>>) -> &[(String, String)] {
    lines.as_ref().and_then(|l| l.as_ref().ok()).map(Vec::as_slice).unwrap_or_default()
}

/// [`gather`], et vrai si la suggestion a trouvé le dossier en tête détachée (US75). Aucune
/// commande de plus : c'est la réponse de `git rev-parse --abbrev-ref HEAD` de la suggestion.
/// Faux si la suggestion n'a pas eu lieu (choix explicite, retrait, reçu vérifié).
pub async fn gather_head(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    request: &LinkRequest,
    now_ms: i64,
) -> (LinkReport, bool) {
    let folder = folder_path(request.folder.as_deref());
    let forge = Forge {
        runner,
        tools,
        folder: folder.clone(),
        now_ms,
    };
    // Rien de lié ni à proposer (« Délier », choix illisible) : seuls les remotes disent encore quelle forge lire.
    let bare = folder.is_some() && !request.suggest && request.published.is_none() && request.links.is_empty();
    let wanted = bare || folder.is_some() && (request.suggest || request.published.is_some());
    let named = request.links.last().or(match request.published.as_ref().map(|p| &p.link) {
        Some(PublishedLink::Pull(pr)) => Some(pr),
        _ => None,
    });
    let gitlab = named.filter(|pr| pr.kind() == ForgeKind::GitLab).map(|pr| pr.host.clone());
    // Un GitLab déjà reconnu ou désigné : les remotes d'abord. Sinon GitHub, dans l'ordre de toujours.
    let early = bare || gitlab.is_some() || !tools.glab.hosts.is_empty();
    let mut lines = None;
    let mut place = gitlab::Place::GitHub;
    if early {
        lines = if wanted { Some(forge.remote_lines().await) } else { None };
        place = gitlab::whose(&forge, gitlab.as_deref(), named.is_some(), &lines).await;
        if let gitlab::Place::GitLab(host) = &place {
            return gitlab::gather(&forge, host, read_lines(&lines), request).await;
        }
    }
    let mut report = LinkReport { host: None, unread: None,
        read_at_ms: now_ms,
        forge: forge.account().await,
        remotes: Vec::new(),
        links: Vec::new(),
        published: None,
        suggestion: None,
    };
    if wanted && lines.is_none() {
        lines = Some(forge.remote_lines().await);
    }
    if !early {
        place = gitlab::whose(&forge, None, named.is_some(), &lines).await;
        if let gitlab::Place::GitLab(host) = &place {
            return gitlab::gather(&forge, host, read_lines(&lines), request).await;
        }
    }
    // Un hébergeur illisible, et rien d'autre : le dire, plutôt que l'état d'un compte GitHub sans rapport.
    if let gitlab::Place::Unread(host, why) = place {
        report.forge = ForgeState::Unavailable(why.text(&host));
        report.unread = Some((host, why));
        return (report, false);
    }
    let Some(account) = report.forge.account().map(str::to_string) else {
        return (report, false);
    };
    match lines {
        Some(Ok(lines)) => report.remotes = github_remotes(&lines),
        Some(Err(f)) if request.suggest => report.suggestion = Some(f.into()),
        _ => {}
    }
    for pr in request.links.iter().filter(|pr| pr.kind() == ForgeKind::GitHub) {
        let lookup = forge.view(pr, &account).await;
        report.links.push((pr.clone(), lookup));
    }
    if let Some(published) = request
        .published
        .as_ref()
        .filter(|_| request.links.is_empty())
    {
        if let PublishedLink::Pull(pr) = &published.link {
            let lookup = forge.view(pr, &account).await;
            let verified = matches!(&lookup, Lookup::Found(s) if matches_published(published, s, &report.remotes));
            report.published = Some(lookup);
            if verified {
                return (report, false);
            }
        }
    }
    let mut detached = false;
    if request.suggest
        && request.links.is_empty()
        && folder.is_some()
        && report.suggestion.is_none()
    {
        let (suggestion, head) = suggest(&forge, &report.remotes, &account).await;
        report.suggestion = Some(suggestion);
        detached = head;
    }
    (report, detached)
}

/// US75 · Ce que donne la recherche des PR de la branche d'origine d'une session en tête
/// détachée. Jamais une PR retenue d'office : `lookup` vaut `Candidates` (même pour une seule
/// PR, ouvertes, fusionnées et fermées comprises), `Empty`, `Unavailable` ou `Forbidden`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchSearch {
    pub lookup: Lookup,
    /// Un dépôt a refusé l'accès alors qu'un autre a répondu : le résultat est partiel.
    pub refused: Option<String>,
    /// La borne est atteinte : plus de [`MAX_REPOS`] dépôts distincts, ou une page pleine.
    pub bounded: bool,
    /// Le compte relu pour cette recherche : la fiche n'en mêle pas les PR à un rapport lu avec
    /// un autre compte.
    pub account: Option<String>,
}

/// US75 · Une 404 sur la liste des PR d'un dépôt : GitHub masque ainsi un dépôt privé hors des
/// droits du compte. Ce n'est pas une absence de PR.
fn repo_not_accessible(base: &Remote) -> String {
    tr_format!(
        "Repository not found or not accessible with this account: {}/{}",
        "Dépôt introuvable ou inaccessible avec ce compte : {}/{}",
        base.owner,
        base.repo
    )
}

/// US75 · Les PR dont la source est exactement `branch` dans les dépôts GitHub des remotes du
/// dossier ([`MAX_REPOS`] au plus, [`PAGE_SIZE`] résultats par recherche). Le couple propriétaire
/// **et** dépôt source doit être l'un de ces dépôts : un fork homonyme d'un même propriétaire
/// est écarté. Lancée seulement sur demande ; seules des lectures partent.
pub async fn search_branch(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    folder: Option<PathBuf>,
    branch: &str,
    now_ms: i64,
) -> Result<BranchSearch, InputRefusal> {
    if folder.is_none() {
        return Err(InputRefusal::NoRepository);
    }
    if branch.trim().is_empty() || branch.chars().any(char::is_control) {
        return Err(InputRefusal::Unreadable);
    }
    let forge = Forge {
        runner,
        tools,
        folder,
        now_ms,
    };
    let answer = |lookup: Lookup| BranchSearch {
        lookup,
        refused: None,
        bounded: false,
        account: None,
    };
    let lines = match forge.remote_lines().await {
        Ok(lines) => lines,
        Err(f) => return Ok(answer(f.into())),
    };
    match gitlab::place(runner, tools, &lines).await {
        gitlab::Place::GitLab(host) => return Ok(gitlab::search_branch(&forge, &host, &lines, branch).await),
        gitlab::Place::Unread(host, why) => return Err(InputRefusal::Unread(why.text(&host))),
        gitlab::Place::GitHub => {}
    }
    let remotes = github_remotes(&lines);
    let repos = distinct_repos(&remotes);
    if repos.is_empty() {
        return Err(InputRefusal::NoRepository);
    }
    let mut bounded = distinct_repos_count(&remotes) > repos.len();
    let account = match forge.account().await {
        ForgeState::Ready(a) => a,
        ForgeState::Unavailable(e) => return Ok(answer(Lookup::Unavailable(e))),
        ForgeState::Forbidden(e) => return Ok(answer(Lookup::Forbidden(e))),
    };
    let mut owners: Vec<&str> = Vec::new();
    for r in &repos {
        if !owners.iter().any(|o| o.eq_ignore_ascii_case(&r.owner)) {
            owners.push(&r.owner);
        }
    }
    let searches: Vec<(&Remote, &str)> = repos
        .iter()
        .flat_map(|base| owners.iter().map(move |owner| (base, *owner)))
        .collect();
    let pages = futures::future::join_all(
        searches
            .iter()
            .map(|(base, owner)| forge.search_page(base, owner, branch, &account)),
    )
    .await;
    let mut refused = None;
    let results = pages
        .into_iter()
        .zip(&searches)
        .map(|(page, (base, _))| match page {
            Ok((list, full)) => {
                bounded |= full;
                Ok(list
                    .into_iter()
                    .filter(|s| {
                        let (Some(owner), Some(repo)) = (&s.head_owner, &s.head_repo) else {
                            return false;
                        };
                        repos.iter().any(|r| {
                            r.owner.eq_ignore_ascii_case(owner) && r.repo.eq_ignore_ascii_case(repo)
                        })
                    })
                    .collect())
            }
            // Ici seulement, une 404 de liste est un dépôt introuvable ou inaccessible : jamais
            // compté comme une réponse sans PR (`combine` le compte ainsi ailleurs).
            Err(Failure::NotFound) => {
                let e = repo_not_accessible(base);
                refused.get_or_insert_with(|| e.clone());
                Err(Failure::Forbidden(e))
            }
            Err(Failure::Forbidden(e)) => {
                refused.get_or_insert_with(|| e.clone());
                Err(Failure::Forbidden(e))
            }
            Err(f) => Err(f),
        })
        .collect();
    let lookup = combine(results, false);
    // Tout refusé : le refus est la réponse. Une indisponibilité ne le fait pas oublier.
    if matches!(lookup, Lookup::Forbidden(_)) {
        refused = None;
    }
    Ok(BranchSearch {
        lookup,
        refused,
        bounded,
        account: Some(account),
    })
}

/// Une saisie de liaison : une PR qualifiée est lue ; un numéro seul est cherché dans chaque
/// dépôt GitHub du dossier et rend toujours des candidates à choisir.
pub async fn lookup_input(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    folder: Option<PathBuf>,
    input: &PrInput,
    now_ms: i64,
) -> Result<Lookup, InputRefusal> {
    if let PrInput::Qualified(pr) = input {
        if pr.kind() == ForgeKind::GitLab {
            return Ok(gitlab::view(runner, tools, pr, now_ms).await);
        }
    }
    let has_folder = folder.is_some();
    let forge = Forge {
        runner,
        tools,
        folder,
        now_ms,
    };
    let number = match input {
        PrInput::Qualified(_) => None,
        PrInput::Number(n) => Some(*n),
    };
    let bases = match number {
        Some(_) if !has_folder => return Err(InputRefusal::NoRepository),
        Some(n) => match forge.remote_lines().await {
            Ok(lines) => {
                match gitlab::place(runner, tools, &lines).await {
                    gitlab::Place::GitLab(host) => return Ok(gitlab::numbered(&forge, &host, &lines, n).await),
                    gitlab::Place::Unread(host, why) => return Err(InputRefusal::Unread(why.text(&host))),
                    gitlab::Place::GitHub => {}
                }
                let remotes = github_remotes(&lines);
                if remotes.is_empty() {
                    return Err(InputRefusal::NoRepository);
                }
                distinct_repos(&remotes)
            }
            Err(f) => return Ok(f.into()),
        },
        None => Vec::new(),
    };
    let account = match forge.account().await {
        ForgeState::Ready(a) => a,
        ForgeState::Unavailable(e) => return Ok(Lookup::Unavailable(e)),
        ForgeState::Forbidden(e) => return Ok(Lookup::Forbidden(e)),
    };
    match (input, number) {
        (PrInput::Qualified(pr), _) => Ok(forge.view(pr, &account).await),
        (_, Some(n)) => {
            let views = bases
                .iter()
                .filter_map(|b| PrRef::github(&b.owner, &b.repo, n))
                .map(|pr| {
                    let (forge, account) = (&forge, &account);
                    async move {
                        match forge.view(&pr, account).await {
                            Lookup::Found(s) => Ok(vec![s]),
                            Lookup::Empty => Err(Failure::NotFound),
                            Lookup::Forbidden(e) => Err(Failure::Forbidden(e)),
                            Lookup::Unavailable(e) => Err(Failure::Unavailable(e)),
                            Lookup::Candidates(list) => Ok(list),
                        }
                    }
                });
            Ok(combine(futures::future::join_all(views).await, false))
        }
        _ => Err(InputRefusal::Unreadable),
    }
}

pub mod gitlab;

#[cfg(test)]
mod tests;

#[cfg(feature = "automation")]
pub(super) mod fixture;
