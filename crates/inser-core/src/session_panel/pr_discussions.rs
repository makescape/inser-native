//! US13 · Discussions et conflits de la PR liée (T066, T068).
//!
//! Pour une PR liée et lue maintenant (US11, [`ActiveLink`] frais), lit séparément les
//! commentaires généraux, les verdicts de revue, les fils de discussion du diff et l'état de
//! fusion. Chaque source garde ses pages et dit si elle est complète : un décompte n'est
//! définitif qu'après toutes les pages. Une absence réelle (liste vide lue en entier) n'est jamais
//! confondue avec une réponse incomplète ([`Gap`]).
//!
//! Contrat publié pour US14 et US16 : [`DiscussionKey`] (PR qualifiée, compte, tête complète),
//! [`FeedbackRef`] (identité distante d'un retour), [`ReviewThread`], [`Verdict`],
//! [`GeneralComment`] et [`MergeState`]. Les axes « résolu », « ancien » et « verdict remplacé »
//! restent séparés. Les fichiers en conflit ne sont jamais déduits : GitHub ne les donne pas.
//!
//! Seules ces lectures partent ([`allowed`]) : `gh api --method GET --hostname github.com` sur
//! `user`, la PR, ses commentaires généraux et ses revues ; `gh api graphql --hostname github.com`
//! avec la seule requête constante [`THREADS_QUERY`] (fils de revue, variables validées) ;
//! `git -C <dossier> rev-parse --show-toplevel HEAD` et `git -C <dossier> status --porcelain=v1 -z
//! --untracked-files=no` pour vérifier la version locale. Aucune mutation, aucune requête libre,
//! aucune adresse hors de la PR, aucune sortie brute gardée.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::forge::ForgeKind;
use super::pr_link::{ActiveLink, ForgeRunner, ForgeTools, LocalForge, PrRef, FORGE_HOST, valid_login};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::git::seal;
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

/// Délai de chaque lecture, réseau compris.
const DEADLINE: Duration = super::GH_DEADLINE;
/// Retours par page (au plus 100 pour GitHub).
pub const PAGE_SIZE: u32 = 50;
/// Pages lues au plus par source ; au-delà, la source est tronquée.
pub const MAX_PAGES: u32 = 10;
/// Caractères gardés d'un texte de la forge.
pub const MAX_BODY: usize = 1_500;
/// Dernières lignes gardées de l'extrait du diff.
pub const MAX_EXCERPT_LINES: usize = 12;
/// Attente après un quota de lecture atteint.
pub const QUOTA_WAIT_MS: i64 = 60_000;
/// Taille maximale d'une réponse lue.
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
/// Fichiers modifiés gardés au plus ; au-delà, tout fichier est tenu pour modifié.
const MAX_CHANGED: usize = 5_000;

/// La seule requête GraphQL envoyée : lecture des fils de revue d'une PR, page par page.
pub const THREADS_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!,$first:Int!,$cursor:String){viewer{login}repository(owner:$owner,name:$name){nameWithOwner pullRequest(number:$number){number headRefOid reviewThreads(first:$first,after:$cursor){pageInfo{hasNextPage endCursor}nodes{id isResolved isOutdated path line startLine originalLine originalStartLine diffSide startDiffSide subjectType resolvedBy{login}comments(first:1){totalCount nodes{fullDatabaseId url body createdAt author{login}commit{oid}originalCommit{oid}diffHunk}}latest:comments(last:1){nodes{createdAt updatedAt author{login}}}}}}}}";

// ---------- identité ----------

/// Un nom GitHub de propriétaire ou de dépôt.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Une révision complète : 40 (SHA-1) ou 64 (SHA-256) chiffres hexadécimaux.
fn full_sha(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Ce qu'une lecture de discussions vise : la PR qualifiée, le compte qui l'a lue et sa tête
/// complète. Aucune branche n'en fait partie.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiscussionKey {
    pub pr: PrRef,
    pub account: String,
    /// Révision complète, en minuscules.
    pub head_sha: String,
}

impl DiscussionKey {
    pub fn new(pr: PrRef, account: &str, head_sha: &str) -> Option<Self> {
        (pr.is_valid() && pr.kind().valid_login(account) && full_sha(head_sha)).then(|| Self {
            pr,
            account: account.into(),
            head_sha: head_sha.to_ascii_lowercase(),
        })
    }

    /// Seule une PR lue maintenant, avec son état, ouvre une lecture des discussions.
    pub fn of(link: &ActiveLink) -> Option<Self> {
        let snapshot = link.snapshot.as_ref().filter(|_| link.fresh)?;
        if !snapshot.pr.same(&link.pr) {
            return None;
        }
        Self::new(snapshot.pr.clone(), &snapshot.account, &snapshot.head_sha)
    }

    pub fn short_sha(&self) -> &str {
        &self.head_sha[..7]
    }
}

/// Ce que la fiche demande de lire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscussionRequest {
    pub key: DiscussionKey,
    /// Le dossier exact de la session, pour vérifier la version locale.
    pub folder: Option<String>,
    /// Retours par page (1 à 100).
    pub page_size: u32,
}

impl DiscussionRequest {
    pub fn new(key: DiscussionKey, folder: Option<String>) -> Self {
        Self {
            key,
            folder,
            page_size: PAGE_SIZE,
        }
    }
}

// ---------- retours ----------

/// Côté du diff : la base (`LEFT`) ou la tête (`RIGHT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffSide {
    Left,
    Right,
}

/// Où un fil est ancré : plage, côté et révision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    /// Première ligne d'une plage sur le même côté.
    pub start_line: Option<u32>,
    pub line: Option<u32>,
    pub side: DiffSide,
    /// Révision complète, si la forge la donne.
    pub commit: Option<String>,
}

/// Les trois états d'un fil, du plus au moins prioritaire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThreadStatus {
    Open,
    Outdated,
    Resolved,
}

/// Un fil de discussion du diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewThread {
    /// Identifiant distant du fil.
    pub id: String,
    /// Identifiant du premier commentaire.
    pub comment_id: Option<u64>,
    /// La discussion sur GitHub, toujours dans la PR lue.
    pub url: String,
    pub author: Option<String>,
    /// Chemin dans le dépôt, nettoyé pour l'affichage.
    pub path: String,
    /// Le nettoyage a changé le chemin : il ne sert pas de cible.
    pub path_changed: bool,
    /// Commentaire sur le fichier entier, sans ligne.
    pub file_level: bool,
    pub resolved: bool,
    pub outdated: bool,
    pub resolved_by: Option<String>,
    /// Ancrage sur la révision courante ; `None` si la ligne n'existe plus.
    pub current: Option<Anchor>,
    /// Ancrage d'origine.
    pub original: Option<Anchor>,
    /// Les dernières lignes de l'extrait du diff.
    pub excerpt: String,
    pub body: String,
    /// Commentaires du fil.
    pub comments: u32,
    pub last_at_ms: Option<i64>,
    pub last_author: Option<String>,
    /// Repris d'une lecture précédente, non relu par la dernière lecture incomplète.
    pub carried: bool,
}

impl ReviewThread {
    /// Résolu l'emporte sur ancien : un fil résolu n'est plus une demande.
    pub fn status(&self) -> ThreadStatus {
        if self.resolved {
            ThreadStatus::Resolved
        } else if self.outdated {
            ThreadStatus::Outdated
        } else {
            ThreadStatus::Open
        }
    }
}

/// Un commentaire général de la PR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneralComment {
    pub id: u64,
    pub url: String,
    pub author: Option<String>,
    pub body: String,
    pub created_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VerdictState {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

/// Une revue publiée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub id: u64,
    pub url: String,
    pub author: Option<String>,
    pub state: VerdictState,
    pub commit: Option<String>,
    pub submitted_at_ms: Option<i64>,
    pub body: String,
    /// Un verdict plus récent du même auteur le remplace.
    pub superseded: bool,
    /// Donné sur la tête lue.
    pub on_head: bool,
}

impl Verdict {
    /// Une demande de changements non remplacée bloque, quelle que soit sa révision.
    pub fn blocking(&self) -> bool {
        self.state == VerdictState::ChangesRequested && !self.superseded
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mergeability {
    Mergeable,
    Conflicting,
    /// GitHub calcule encore, ou ne le dit pas.
    Unknown,
}

/// L'état de fusion de la PR. Les fichiers en conflit ne sont pas fournis par GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeState {
    pub mergeable: Mergeability,
    /// `mergeable_state` de GitHub, s'il est connu (`clean`, `dirty`, `blocked`…).
    pub detail: Option<String>,
    pub base_ref: String,
    /// La tête vue par cette lecture.
    pub head_sha: String,
}

/// Pourquoi une source n'est pas complète.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gap {
    /// Pas lue : une étape précédente a échoué.
    NotRead,
    Unavailable(String),
    Forbidden(String),
    /// Quota de lecture atteint.
    Throttled(String),
    /// Un autre compte répond : rien n'est gardé.
    AccountChanged(String),
    /// Plus de pages que permis.
    Truncated(u32),
}

/// Une source lue page par page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source<T> {
    pub items: Vec<T>,
    /// Pages lues avec succès.
    pub pages: u32,
    /// `None` : toutes les pages ont été lues.
    pub gap: Option<Gap>,
}

impl<T> Default for Source<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            pages: 0,
            gap: Some(Gap::NotRead),
        }
    }
}

impl<T> Source<T> {
    pub fn complete(&self) -> bool {
        self.gap.is_none()
    }
}

/// La version du dossier de la session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalVersion {
    /// Le dossier demandé.
    pub folder: String,
    /// La racine du dépôt Git de ce dossier.
    pub root: String,
    /// La révision extraite, complète.
    pub head: String,
    /// Fichiers modifiés (index ou copie de travail), séparateur `/`.
    pub changed_paths: Vec<String>,
    /// Trop de fichiers modifiés : chacun est tenu pour modifié.
    pub truncated: bool,
}

fn folder_key(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let path = path.trim_end_matches('/');
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

impl LocalVersion {
    /// Le dossier de la session est la racine du dépôt : les chemins de la forge s'y appliquent.
    pub fn root_matches(&self) -> bool {
        !self.folder.trim().is_empty() && folder_key(&self.folder) == folder_key(&self.root)
    }

    pub fn changed(&self, path: &str) -> bool {
        self.truncated || self.changed_paths.iter().any(|p| p == path)
    }
}

/// Un décompte de demandes ouvertes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    /// Toutes les pages ont été lues.
    Exact(usize),
    /// Lecture incomplète : au moins ce nombre.
    AtLeast(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// Les demandes ouvertes d'abord ; le reste replié, consultable.
    #[default]
    Active,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroupKind {
    Open,
    General,
    Verdicts,
    Outdated,
    Resolved,
}

/// Un retour de la forge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feedback<'a> {
    Thread(&'a ReviewThread),
    General(&'a GeneralComment),
    Verdict(&'a Verdict),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeedbackKind {
    General,
    Verdict,
    Thread,
}

/// L'identité distante d'un retour, pour une sélection (US14) ou une action (US16).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FeedbackRef {
    pub key: DiscussionKey,
    pub kind: FeedbackKind,
    pub remote_id: String,
    pub url: String,
}

impl Feedback<'_> {
    pub fn reference(&self, key: &DiscussionKey) -> FeedbackRef {
        let (kind, remote_id, url) = match self {
            Self::Thread(t) => (FeedbackKind::Thread, t.id.clone(), t.url.clone()),
            Self::General(g) => (FeedbackKind::General, g.id.to_string(), g.url.clone()),
            Self::Verdict(v) => (FeedbackKind::Verdict, v.id.to_string(), v.url.clone()),
        };
        FeedbackRef {
            key: key.clone(),
            kind,
            remote_id,
            url,
        }
    }
}

/// Un groupe de retours ; `folded` : replié, son nombre reste visible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group<'a> {
    pub kind: GroupKind,
    pub items: Vec<Feedback<'a>>,
    pub folded: bool,
}

/// Une source pour les mentions d'incomplétude.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    Merge,
    General,
    Verdicts,
    Threads,
}

/// Ce que la forge a répondu pour une PR, daté et rattaché à sa clé.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscussionReport {
    pub key: DiscussionKey,
    pub read_at_ms: i64,
    pub general: Source<GeneralComment>,
    pub verdicts: Source<Verdict>,
    pub threads: Source<ReviewThread>,
    pub merge: Result<MergeState, Gap>,
    /// La tête lue par la forge, si elle n'est plus celle de la clé.
    pub head_moved: Option<String>,
    /// Déplacement observé, mais compte non confirmé : aucun SHA ni texte réutilisable.
    pub head_moved_unverified: bool,
    /// Pas de nouvelle lecture avant cet instant (quota).
    pub retry_after_ms: Option<i64>,
    /// La version du dossier de la session, ou pourquoi elle est inconnue.
    pub local: Result<LocalVersion, String>,
}

impl DiscussionReport {
    /// Rien encore lu.
    pub fn unread(key: DiscussionKey, now_ms: i64) -> Self {
        Self {
            key,
            read_at_ms: now_ms,
            general: Source::default(),
            verdicts: Source::default(),
            threads: Source::default(),
            merge: Err(Gap::NotRead),
            head_moved: None,
            head_moved_unverified: false,
            retry_after_ms: None,
            local: Err(tr("Not read yet", "Pas encore lue").into()),
        }
    }

    /// Toutes les sources lues en entier sur la tête attendue.
    pub fn complete(&self) -> bool {
        self.general.complete()
            && self.verdicts.complete()
            && self.threads.complete()
            && self.merge.is_ok()
            && self.head_moved.is_none()
            && !self.head_moved_unverified
    }

    /// Les sources incomplètes et leur motif.
    pub fn gaps(&self) -> Vec<(SourceKind, &Gap)> {
        let mut out = Vec::new();
        if let Err(gap) = &self.merge {
            out.push((SourceKind::Merge, gap));
        }
        for (kind, gap) in [
            (SourceKind::General, &self.general.gap),
            (SourceKind::Verdicts, &self.verdicts.gap),
            (SourceKind::Threads, &self.threads.gap),
        ] {
            if let Some(gap) = gap {
                out.push((kind, gap));
            }
        }
        out
    }

    /// Un changement de lecteur compromet aussi une vérification simultanée.
    pub fn account_change(&self) -> Option<&str> {
        self.gaps().into_iter().find_map(|(_, gap)| match gap {
            Gap::AccountChanged(why) => Some(why.as_str()),
            _ => None,
        })
    }

    /// Une nouvelle lecture est permise (quota respecté).
    pub fn may_read(&self, now_ms: i64) -> bool {
        self.retry_after_ms.is_none_or(|at| now_ms >= at)
    }

    /// Les demandes ouvertes relues par cette lecture ; exact seulement si tous les fils ont été lus.
    pub fn active_count(&self) -> Count {
        let n = self
            .threads
            .items
            .iter()
            .filter(|t| !t.carried && t.status() == ThreadStatus::Open)
            .count();
        if self.complete() {
            Count::Exact(n)
        } else {
            Count::AtLeast(n)
        }
    }

    /// Les demandes de changements non remplacées.
    pub fn blocking_verdicts(&self) -> usize {
        self.verdicts.items.iter().filter(|v| v.blocking()).count()
    }

    /// Les retours groupés : fils ouverts d'abord, commentaires généraux à part, puis verdicts,
    /// fils anciens et fils résolus. Le filtre actif replie les trois derniers groupes.
    pub fn groups(&self, filter: Filter) -> Vec<Group<'_>> {
        let threads = |status: ThreadStatus| {
            let mut list: Vec<&ReviewThread> = self
                .threads
                .items
                .iter()
                .filter(|t| t.status() == status)
                .collect();
            list.sort_by(|a, b| {
                a.carried
                    .cmp(&b.carried)
                    .then_with(|| a.path.cmp(&b.path))
                    .then_with(|| {
                        a.current
                            .as_ref()
                            .and_then(|c| c.line)
                            .cmp(&b.current.as_ref().and_then(|c| c.line))
                    })
            });
            list.into_iter().map(Feedback::Thread).collect::<Vec<_>>()
        };
        let mut verdicts: Vec<&Verdict> = self.verdicts.items.iter().collect();
        verdicts.sort_by_key(|v| {
            (
                v.superseded,
                !v.blocking(),
                std::cmp::Reverse(v.submitted_at_ms),
            )
        });
        let folded = filter == Filter::Active;
        [
            (GroupKind::Open, threads(ThreadStatus::Open), false),
            (
                GroupKind::General,
                self.general.items.iter().map(Feedback::General).collect(),
                false,
            ),
            (
                GroupKind::Verdicts,
                verdicts.into_iter().map(Feedback::Verdict).collect(),
                folded,
            ),
            (GroupKind::Outdated, threads(ThreadStatus::Outdated), folded),
            (GroupKind::Resolved, threads(ThreadStatus::Resolved), folded),
        ]
        .into_iter()
        .filter(|(_, items, _)| !items.is_empty())
        .map(|(kind, items, folded)| Group {
            kind,
            items,
            folded,
        })
        .collect()
    }

    /// Après une lecture incomplète des fils, garde ceux de la lecture précédente (même PR, même
    /// compte, même tête) qu'elle n'a pas relus, marqués comme non confirmés.
    pub fn carry_from(&mut self, previous: &DiscussionReport) {
        if self.threads.complete()
            || previous.key != self.key
            || self.head_moved.is_some()
            || self.head_moved_unverified
            || self
                .gaps()
                .iter()
                .any(|(_, gap)| matches!(gap, Gap::Forbidden(_) | Gap::AccountChanged(_)))
        {
            return;
        }
        let seen: HashSet<String> = self.threads.items.iter().map(|t| t.id.clone()).collect();
        for thread in &previous.threads.items {
            if self.threads.items.len() >= (MAX_PAGES * 100) as usize {
                break;
            }
            if !seen.contains(&thread.id) {
                self.threads.items.push(ReviewThread {
                    carried: true,
                    ..thread.clone()
                });
            }
        }
    }
}

// ---------- contrôle des commandes ----------

fn positive(text: &str) -> Option<u64> {
    (!text.is_empty() && text.len() <= 10 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse::<u64>().ok())
        .flatten()
        .filter(|n| *n > 0)
}

fn page_size_ok(text: &str) -> bool {
    positive(text).is_some_and(|n| n <= 100)
}

/// Un curseur GraphQL opaque : base64 et quelques séparateurs, sans espace ni `@`.
fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty()
        && cursor.len() <= 200
        && cursor.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-' | ':' | '.')
        })
}

/// `?per_page=K&page=P`, rien d'autre.
fn page_query(query: &str) -> bool {
    match query.split('&').collect::<Vec<_>>().as_slice() {
        [per, page] => {
            per.strip_prefix("per_page=").is_some_and(page_size_ok)
                && page
                    .strip_prefix("page=")
                    .and_then(positive)
                    .is_some_and(|p| p <= u64::from(MAX_PAGES))
        }
        _ => false,
    }
}

/// `user`, la PR, ses commentaires généraux ou ses revues.
fn rest_endpoint(endpoint: &str) -> bool {
    if !endpoint.chars().all(|c| c.is_ascii_graphic()) {
        return false;
    }
    let (path, query) = match endpoint.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (endpoint, None),
    };
    match (path.split('/').collect::<Vec<_>>().as_slice(), query) {
        (["user"], None) => true,
        (["repos", owner, repo, "pulls", number], None) => {
            valid_name(owner) && valid_name(repo) && positive(number).is_some()
        }
        (["repos", owner, repo, "issues" | "pulls", number, list], Some(query)) => {
            let kind = path.split('/').nth(3);
            let list_ok = matches!(
                (kind, *list),
                (Some("issues"), "comments") | (Some("pulls"), "reviews")
            );
            list_ok
                && valid_name(owner)
                && valid_name(repo)
                && positive(number).is_some()
                && page_query(query)
        }
        _ => false,
    }
}

/// Seules les lectures décrites en tête de module passent, quel que soit le lanceur.
pub fn allowed(tools: &ForgeTools, request: &ExecRequest) -> Result<(), String> {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let ok = if request.program == tools.gh {
        match args.as_slice() {
            ["api", "--method", "GET", "--hostname", host, endpoint]
            | ["api", "--method", "GET", "--hostname", host, "--include", endpoint] => {
                *host == FORGE_HOST && rest_endpoint(endpoint)
            }
            ["api", "graphql", "--hostname", host, "-f", query, "-f", owner, "-f", name, "-F", number, "-F", first, rest @ ..]
            | ["api", "graphql", "--hostname", host, "--include", "-f", query, "-f", owner, "-f", name, "-F", number, "-F", first, rest @ ..] => {
                *host == FORGE_HOST
                    && query.strip_prefix("query=") == Some(THREADS_QUERY)
                    && owner.strip_prefix("owner=").is_some_and(valid_name)
                    && name.strip_prefix("name=").is_some_and(valid_name)
                    && number.strip_prefix("number=").and_then(positive).is_some()
                    && first.strip_prefix("first=").is_some_and(page_size_ok)
                    && match rest {
                        [] => true,
                        ["-f", cursor] => cursor.strip_prefix("cursor=").is_some_and(valid_cursor),
                        _ => false,
                    }
            }
            _ => false,
        }
    } else if request.program == tools.git {
        match args.as_slice() {
            ["-C", folder, "rev-parse", "--show-toplevel", "HEAD"] => {
                !folder.is_empty() && !folder.starts_with('-')
            }
            ["-C", folder, settings @ .., "status", "--porcelain=v1", "-z", "--untracked-files=no", "--ignore-submodules=dirty"] => {
                !folder.is_empty()
                    && !folder.starts_with('-')
                    && settings.chunks(2).all(|pair| matches!(pair, ["-c", setting] if seal::imposes(setting)))
            }
            ["-C", folder, probe @ ..] if seal::PROBES.contains(&probe) || seal::COMMON == probe => !folder.is_empty() && !folder.starts_with('-'),
            ["-C", folder, "--literal-pathspecs", "ls-tree", "-z", "--full-tree", sha, "--", path] => {
                !folder.is_empty()
                    && !folder.starts_with('-')
                    && full_sha(sha)
                    && !path.contains(['\\', ':'])
                    && path.len() <= 400
                    && !path.chars().any(|c| c.is_control() || deceptive(c))
                    && path.split('/').all(|c| !matches!(c, "" | "." | ".."))
            }
            ["-C", folder, "hash-object", "--no-filters", "--stdin"] => {
                !folder.is_empty()
                    && !folder.starts_with('-')
                    && request
                        .stdin
                        .as_ref()
                        .is_some_and(|s| s.len() <= 1024 * 1024)
            }
            _ => false,
        }
    } else {
        false
    };
    if ok {
        Ok(())
    } else {
        Err(tr(
            "Refused: the session panel only reads pull request discussions",
            "Refusé : la fiche de session ne fait que lire les discussions de la pull request",
        )
        .into())
    }
}

// ---------- textes de la forge ----------

/// Contrôles, espaces et caractères invisibles ou bidirectionnels : ils déguisent un texte.
fn deceptive(c: char) -> bool {
    matches!(c as u32, 0x00..=0x08 | 0x0b..=0x1f | 0x7f..=0x9f | 0xad | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x2064 | 0xfeff)
}

/// Un texte affichable : sans caractère trompeur, `\r\n` ramené à `\n`, `max` caractères au plus.
fn clean(text: &str, max: usize) -> String {
    let text = text.replace("\r\n", "\n");
    let mut out: String = text
        .chars()
        .filter(|c| !deceptive(*c) && *c != '\r')
        .take(max + 1)
        .collect();
    if out.chars().count() > max {
        out = out.chars().take(max).collect();
        out.push('…');
    }
    out.trim().to_string()
}

fn login(v: &Value) -> Option<String> {
    v["login"]
        .as_str()
        .filter(|l| valid_login(l))
        .map(str::to_string)
}

fn time_ms(v: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(v.as_str()?)
        .ok()
        .map(|d| d.timestamp_millis())
}

fn sha_of(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| full_sha(s))
        .map(str::to_ascii_lowercase)
}

fn line_of(v: &Value) -> Option<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
}

/// Une adresse de la PR lue (`…/pull/12#discussion_r1`), sinon l'adresse de la PR.
fn pr_url(v: &Value, pr: &PrRef) -> String {
    let base = pr.url();
    match v.as_str() {
        Some(url)
            if url.len() <= 300
                && url.chars().all(|c| c.is_ascii_graphic())
                && url.strip_prefix(&base).is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with('#') || rest.starts_with("/files#")
                }) =>
        {
            url.to_string()
        }
        _ => base,
    }
}

/// Les dernières lignes de l'extrait du diff : celles qui précèdent la ligne commentée.
fn excerpt(v: &Value) -> String {
    let text = clean(v.as_str().unwrap_or_default(), 64 * 1024);
    let lines: Vec<String> = text.lines().map(|l| clean(l, 200)).collect();
    let skip = lines.len().saturating_sub(MAX_EXCERPT_LINES);
    lines[skip..].join("\n")
}

fn side_of(v: &Value) -> Option<DiffSide> {
    match v.as_str()? {
        "LEFT" => Some(DiffSide::Left),
        "RIGHT" => Some(DiffSide::Right),
        _ => None,
    }
}

/// Un élément lu : gardé, volontairement écarté, ou incohérent (la source devient incomplète).
enum Parsed<T> {
    Item(T),
    Skip,
    Bad,
}

fn parse_general(v: &Value, key: &DiscussionKey) -> Parsed<GeneralComment> {
    let Some(id) = v["id"].as_u64() else {
        return Parsed::Bad;
    };
    Parsed::Item(GeneralComment {
        id,
        url: pr_url(&v["html_url"], &key.pr),
        author: login(&v["user"]),
        body: clean(v["body"].as_str().unwrap_or_default(), MAX_BODY),
        created_at_ms: time_ms(&v["created_at"]),
        updated_at_ms: time_ms(&v["updated_at"]),
    })
}

fn parse_review(v: &Value, key: &DiscussionKey) -> Parsed<Verdict> {
    let (Some(id), Some(state)) = (v["id"].as_u64(), v["state"].as_str()) else {
        return Parsed::Bad;
    };
    let body = clean(v["body"].as_str().unwrap_or_default(), MAX_BODY);
    let state = match state {
        "APPROVED" => VerdictState::Approved,
        "CHANGES_REQUESTED" => VerdictState::ChangesRequested,
        "DISMISSED" => VerdictState::Dismissed,
        // Un conteneur de commentaires du diff : ceux-ci sont lus avec les fils.
        "COMMENTED" if body.is_empty() => return Parsed::Skip,
        "COMMENTED" => VerdictState::Commented,
        // Une revue en attente n'est visible que de son auteur : jamais montrée.
        "PENDING" => return Parsed::Skip,
        _ => return Parsed::Bad,
    };
    let commit = sha_of(&v["commit_id"]);
    Parsed::Item(Verdict {
        id,
        url: pr_url(&v["html_url"], &key.pr),
        author: login(&v["user"]),
        state,
        on_head: commit.as_deref() == Some(key.head_sha.as_str()),
        commit,
        submitted_at_ms: time_ms(&v["submitted_at"]),
        body,
        superseded: false,
    })
}

/// Pour chaque auteur, seul le dernier verdict (approbation, changements, rejet) compte.
fn mark_superseded(verdicts: &mut [Verdict]) {
    let decisive = |v: &Verdict| v.state != VerdictState::Commented;
    for i in 0..verdicts.len() {
        if !decisive(&verdicts[i]) || verdicts[i].author.is_none() {
            continue;
        }
        let later = verdicts.iter().any(|o| {
            decisive(o)
                && o.author == verdicts[i].author
                && (o.submitted_at_ms, o.id) > (verdicts[i].submitted_at_ms, verdicts[i].id)
        });
        verdicts[i].superseded = later;
    }
}

fn parse_thread(v: &Value, key: &DiscussionKey) -> Parsed<ReviewThread> {
    let id = v["id"]
        .as_str()
        .filter(|id| valid_cursor(id) && id.len() <= 100);
    let (Some(id), Some(resolved), Some(outdated), Some(raw_path)) = (
        id,
        v["isResolved"].as_bool(),
        v["isOutdated"].as_bool(),
        v["path"].as_str(),
    ) else {
        return Parsed::Bad;
    };
    let path = clean(raw_path, 400);
    let first = &v["comments"]["nodes"][0];
    let latest = &v["latest"]["nodes"][0];
    if path.is_empty()
        || !first.is_object()
        || !latest.is_object()
        || !v["comments"]["totalCount"]
            .as_u64()
            .is_some_and(|n| (1..=u32::MAX as u64).contains(&n))
        || !matches!(v["subjectType"].as_str(), Some("FILE" | "LINE"))
    {
        return Parsed::Bad;
    }
    let file_level = v["subjectType"].as_str() == Some("FILE");
    let side = side_of(&v["diffSide"]);
    // Une plage qui commence sur l'autre côté n'a pas de première ligne sur ce côté.
    let same_side = |start_side: &Value| start_side.is_null() || side_of(start_side) == side;
    let anchor = |line: &Value, start: &Value, commit: &Value| {
        side.map(|side| Anchor {
            start_line: line_of(start).filter(|_| same_side(&v["startDiffSide"])),
            line: line_of(line),
            side,
            commit: sha_of(commit),
        })
    };
    let current = anchor(&v["line"], &v["startLine"], &first["commit"]["oid"])
        .filter(|a| !outdated && (a.line.is_some() || file_level));
    let original = anchor(
        &v["originalLine"],
        &v["originalStartLine"],
        &first["originalCommit"]["oid"],
    );
    Parsed::Item(ReviewThread {
        id: id.into(),
        comment_id: first["fullDatabaseId"]
            .as_u64()
            .or_else(|| {
                first["fullDatabaseId"]
                    .as_str()
                    .filter(|s| s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.parse().ok())
            })
            .filter(|n| *n > 0),
        url: pr_url(&first["url"], &key.pr),
        author: login(&first["author"]),
        path_changed: path != raw_path,
        path,
        file_level,
        resolved,
        outdated,
        resolved_by: login(&v["resolvedBy"]),
        current,
        original,
        excerpt: excerpt(&first["diffHunk"]),
        body: clean(first["body"].as_str().unwrap_or_default(), MAX_BODY),
        comments: v["comments"]["totalCount"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        last_at_ms: time_ms(&latest["updatedAt"]).or_else(|| time_ms(&latest["createdAt"])),
        last_author: login(&latest["author"]),
        carried: false,
    })
}

const MERGE_STATES: [&str; 8] = [
    "clean",
    "dirty",
    "unknown",
    "blocked",
    "behind",
    "unstable",
    "has_hooks",
    "draft",
];

fn parse_merge(v: &Value, key: &DiscussionKey, observe: &mut dyn FnMut(&str)) -> Option<MergeState> {
    let base = &v["base"];
    let same = v["number"].as_u64() == Some(key.pr.number)
        && base["repo"]["owner"]["login"]
            .as_str()
            .is_some_and(|o| o.eq_ignore_ascii_case(&key.pr.owner))
        && base["repo"]["name"]
            .as_str()
            .is_some_and(|r| r.eq_ignore_ascii_case(&key.pr.repo));
    if !same {
        return None;
    }
    let head_sha = sha_of(&v["head"]["sha"])?;
    observe(&head_sha);
    let mergeable = match &v["mergeable"] {
        Value::Bool(true) => Mergeability::Mergeable,
        Value::Bool(false) => Mergeability::Conflicting,
        _ => Mergeability::Unknown,
    };
    Some(MergeState {
        mergeable,
        detail: v["mergeable_state"]
            .as_str()
            .filter(|s| MERGE_STATES.contains(s))
            .map(str::to_string),
        base_ref: clean(base["ref"].as_str()?, 200),
        head_sha,
    })
}

/// `git status --porcelain=v1 -z` : chemins modifiés, origine d'un renommage comprise.
fn parse_status(out: &str) -> (Vec<String>, bool) {
    if (!out.is_empty() && !out.ends_with('\0')) || out.contains(char::REPLACEMENT_CHARACTER) {
        return (vec![], true);
    }
    let mut paths = Vec::new();
    let mut tokens = out.split('\0').filter(|t| !t.is_empty());
    while let Some(entry) = tokens.next() {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            return (vec![], true);
        };
        if path.is_empty() || entry.as_bytes()[2] != b' ' {
            return (vec![], true);
        }
        paths.push(path.replace('\\', "/"));
        if code.contains(['R', 'C']) {
            let Some(origin) = tokens.next() else {
                return (vec![], true);
            };
            {
                paths.push(origin.replace('\\', "/"));
            }
        }
        if paths.len() > MAX_CHANGED {
            return (Vec::new(), true);
        }
    }
    (paths, false)
}

// ---------- lecture ----------

/// Pourquoi une commande n'a rien donné. Aucune sortie brute n'est gardée.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    Unavailable(String),
    Forbidden(String),
    Throttled(String),
}

impl From<Failure> for Gap {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Unavailable(e) => Gap::Unavailable(e),
            Failure::Forbidden(e) => Gap::Forbidden(e),
            Failure::Throttled(e) => Gap::Throttled(e),
        }
    }
}

fn unexpected() -> Failure {
    Failure::Unavailable(tr("gh: unexpected response", "gh : réponse inattendue").into())
}

fn classify(out: &ExecOutput) -> Failure {
    if out.timed_out {
        return Failure::Unavailable(tr_format!(
            "GitHub did not respond within {} s",
            "GitHub n’a pas répondu en {} s",
            DEADLINE.as_secs()
        ));
    }
    let err = out.stderr_text().to_lowercase();
    if err.contains("rate limit") || err.contains("abuse detection") {
        return Failure::Throttled(
            tr(
                "GitHub read limit reached",
                "Limite de lecture GitHub atteinte",
            )
            .into(),
        );
    }
    // Sur une PR existante, une ressource introuvable est une ressource inaccessible.
    if [
        "http 401",
        "http 403",
        "http 404",
        "not found",
        "gh auth login",
        "bad credentials",
        "resource not accessible",
        "must authenticate",
        "saml",
    ]
    .iter()
    .any(|k| err.contains(k))
    {
        return Failure::Forbidden(
            tr(
                "GitHub refused to show this pull request’s discussions",
                "GitHub refuse de montrer les discussions de cette pull request",
            )
            .into(),
        );
    }
    if err.contains("error connecting") {
        return Failure::Unavailable(
            tr(
                "connection to api.github.com failed",
                "connexion à api.github.com impossible",
            )
            .into(),
        );
    }
    Failure::Unavailable(match out.code {
        Some(code) => tr_format!("gh: exit code {code}", "gh : code {code}"),
        None => tr("gh: no response", "gh : aucune réponse").into(),
    })
}

struct Reader<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
    /// Quota atteint : plus rien ne part vers GitHub.
    throttled: Option<String>,
    now_ms: i64,
    retry_after_ms: Option<i64>,
}

type PartialReply<'a> = &'a mut (dyn FnMut(&[u8]) + Send + 'a);

impl Reader<'_> {
    async fn run(&mut self, program: &str, args: Vec<String>) -> Result<ExecOutput, Failure> {
        self.run_with_input(program, args, None, None).await
    }

    fn request(&self, program: &str, args: Vec<String>, input: Option<Vec<u8>>) -> ExecRequest {
        let mut request = ExecRequest::new(program, std::env::temp_dir()).args(args);
        request.stdin = input;
        request.env = vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
            ("GIT_NO_LAZY_FETCH".into(), "1".into()),
            ("GIT_NO_REPLACE_OBJECTS".into(), "1".into()),
        ];
        request.timeout = Some(DEADLINE);
        if program == self.tools.git {
            // Avant git 2.45, `GIT_NO_LAZY_FETCH` est inconnu.
            request.env.push(("GIT_ALLOW_PROTOCOL".into(), String::new()));
        }
        request
    }

    /// De quoi lire les fichiers de `folder` sans aucun programme nommé par le dépôt.
    async fn sealing(&mut self, folder: &str) -> Result<seal::Sealing, Failure> {
        let mut settings = None;
        for (probe, args) in seal::PROBES.iter().enumerate() {
            let args = ["-C", folder].iter().chain(*args).map(|a| a.to_string()).collect();
            let request = self.request(&self.tools.git, args, None);
            allowed(self.tools, &request).map_err(Failure::Forbidden)?;
            // Un refus de l'option se lit dans le code de sortie.
            let output = self.runner.exec(&request).await.map_err(|e| Failure::Unavailable(e.to_string()))?;
            settings = seal::answer(probe, &output, seal::Keep::Users).map_err(Failure::Unavailable)?;
            if settings.is_some() {
                break;
            }
        }
        let common = self.git(folder, seal::COMMON).await?;
        let settings = settings.unwrap_or_default();
        settings.here(Path::new(folder), common.trim_end_matches(['\r', '\n'])).map_err(|e| Failure::Unavailable(e.to_string()))
    }

    async fn run_with_input(
        &mut self,
        program: &str,
        args: Vec<String>,
        input: Option<Vec<u8>>,
        partial: Option<PartialReply<'_>>,
    ) -> Result<ExecOutput, Failure> {
        self.run_request(self.request(program, args, input), partial).await
    }

    async fn run_request(&mut self, request: ExecRequest, partial: Option<PartialReply<'_>>) -> Result<ExecOutput, Failure> {
        let gh = request.program == self.tools.gh;
        if let (true, Some(e)) = (gh, &self.throttled) {
            return Err(Failure::Throttled(e.clone()));
        }
        // Le contrôle reste actif quel que soit le lanceur.
        allowed(self.tools, &request).map_err(Failure::Forbidden)?;
        let mut out = match self.runner.exec(&request).await {
            Ok(out) => out,
            Err(BackendError::ProgramNotFound(_)) => {
                return Err(Failure::Unavailable(if gh {
                    tr(
                        "gh not found. Install GitHub CLI (gh) to read this pull request’s discussions",
                        "gh introuvable : installe GitHub CLI (gh) pour lire les discussions de la pull request",
                    )
                    .into()
                } else {
                    tr("Git was not found", "git est introuvable").into()
                }))
            }
            Err(_) => {
                return Err(Failure::Unavailable(
                    tr(
                        "The command could not start",
                        "La commande n’a pas pu démarrer",
                    )
                    .into(),
                ))
            }
        };
        if gh && out.stdout.len() <= MAX_OUTPUT {
            let reply = super::pr_ci::Reply::parse(&out.stdout);
            // gh peut quitter en erreur malgré un HTTP 200 GraphQL partiel.
            // Seule l’identité est exploitable, même au dernier crédit.
            if let Some(partial) = partial.filter(|_| !out.success() && matches!(reply.status, Some(200..=299))) {
                partial(&reply.body);
            }
            let delay = reply.wait_until(self.now_ms);
            if reply.status == Some(429)
                || reply.header("x-ratelimit-remaining") == Some("0")
                || delay.is_some()
            {
                self.retry_after_ms = delay.filter(|at| *at > self.now_ms);
                let reason = tr(
                    "GitHub read limit reached",
                    "Limite de lecture GitHub atteinte",
                )
                .to_string();
                self.throttled = Some(reason.clone());
                // Le dernier crédit peut révéler une tête ou une identité.
                // Aucune autre commande gh ne part.
                let has_identity = request.args.last().is_some_and(|s| s == "user")
                    || request.args.get(1).is_some_and(|s| s == "graphql")
                    || request.args.last().is_some_and(|s| s.rsplit_once("/pulls/").is_some_and(|(_, n)| positive(n).is_some()));
                if !has_identity || !out.success() || out.timed_out || !matches!(reply.status, Some(200..=299)) {
                    return Err(Failure::Throttled(reason));
                }
            }
            if matches!(reply.status, Some(401 | 403 | 404)) {
                return Err(Failure::Forbidden(
                    tr(
                        "Discussions unavailable to this account",
                        "Discussions indisponibles pour ce compte",
                    )
                    .into(),
                ));
            }
            if reply.status.is_some_and(|code| !(200..300).contains(&code)) {
                return Err(classify(&out));
            }
            out.stdout = reply.body;
        }
        if !out.success() || out.timed_out {
            let failure = classify(&out);
            if let (true, Failure::Throttled(e)) = (gh, &failure) {
                self.throttled = Some(e.clone());
            }
            return Err(failure);
        }
        if out.stdout.len() > MAX_OUTPUT {
            return Err(Failure::Unavailable(
                tr("gh: response too large", "gh : réponse trop volumineuse").into(),
            ));
        }
        Ok(out)
    }

    async fn json(&mut self, args: Vec<String>) -> Result<Value, Failure> {
        let gh = self.tools.gh.clone();
        let out = self.run(&gh, args).await?;
        serde_json::from_slice(&out.stdout).map_err(|_| unexpected())
    }

    async fn get(&mut self, endpoint: &str) -> Result<Value, Failure> {
        self.json(
            [
                "api",
                "--method",
                "GET",
                "--hostname",
                FORGE_HOST,
                "--include",
                endpoint,
            ]
            .map(String::from)
            .to_vec(),
        )
        .await
    }

    /// Même au dernier crédit, un compte valide peut contredire la lecture.
    /// Il ne suffit jamais à rendre le contenu après un refus de quota.
    async fn account(&mut self, expected: &str) -> Result<Value, Failure> {
        let reply = self.get("user").await;
        match &self.throttled {
            Some(reason) if reply.as_ref().ok().and_then(login).is_none_or(|a| a == expected) => {
                Err(Failure::Throttled(reason.clone()))
            }
            _ => reply,
        }
    }

    async fn threads_page(
        &mut self,
        key: &DiscussionKey,
        first: u32,
        cursor: Option<&str>,
        observe: &mut (dyn FnMut(&str) + Send),
    ) -> Result<Value, Gap> {
        let mut args: Vec<String> = vec![
            "api".into(),
            "graphql".into(),
            "--hostname".into(),
            FORGE_HOST.into(),
            "--include".into(),
            "-f".into(),
            format!("query={THREADS_QUERY}"),
            "-f".into(),
            format!("owner={}", key.pr.owner),
            "-f".into(),
            format!("name={}", key.pr.repo),
            "-F".into(),
            format!("number={}", key.pr.number),
            "-F".into(),
            format!("first={first}"),
        ];
        if let Some(cursor) = cursor {
            args.push("-f".into());
            args.push(format!("cursor={cursor}"));
        }
        let gh = self.tools.gh.clone();
        let mut changed = None;
        let result = self.run_with_input(&gh, args, None, Some(&mut |body| {
            if let Ok(v) = serde_json::from_slice(body) {
                match thread_identity(&v, key) {
                    Ok(head) => observe(&head),
                    Err(gap @ Gap::AccountChanged(_)) => changed = Some(gap),
                    Err(_) => {}
                }
            }
        })).await;
        let out = result.map_err(|f| changed.unwrap_or_else(|| f.into()))?;
        serde_json::from_slice(&out.stdout).map_err(|_| unexpected().into())
    }

    async fn git(&mut self, folder: &str, args: &[&str]) -> Result<String, Failure> {
        let git = self.tools.git.clone();
        let all = ["-C", folder]
            .iter()
            .chain(args)
            .map(|a| a.to_string())
            .collect();
        Ok(self.run(&git, all).await?.stdout_text())
    }
}

/// Une liste REST lue page par page, jusqu'à une page incomplète ou [`MAX_PAGES`].
async fn rest_pages<T>(
    reader: &mut Reader<'_>,
    base: &str,
    page_size: u32,
    key: &DiscussionKey,
    parse: fn(&Value, &DiscussionKey) -> Parsed<T>,
    id: fn(&T) -> u64,
) -> Source<T> {
    let mut source = Source {
        items: Vec::new(),
        pages: 0,
        gap: None,
    };
    let mut seen = HashSet::new();
    let mut bad = false;
    for page in 1..=MAX_PAGES {
        let list = match reader
            .get(&format!("{base}?per_page={page_size}&page={page}"))
            .await
        {
            Ok(Value::Array(list)) => list,
            Ok(_) => {
                source.gap = Some(unexpected().into());
                return source;
            }
            Err(f) => {
                source.gap = Some(f.into());
                return source;
            }
        };
        source.pages += 1;
        if list.len() > page_size as usize {
            source.gap = Some(unexpected().into());
            return source;
        }
        for v in &list {
            match parse(v, key) {
                Parsed::Item(item) if seen.insert(id(&item)) => source.items.push(item),
                Parsed::Item(_) => bad = true,
                Parsed::Skip => {}
                Parsed::Bad => bad = true,
            }
        }
        if list.len() < page_size as usize {
            if bad {
                source.gap = Some(unexpected().into());
            }
            return source;
        }
    }
    source.gap = Some(Gap::Truncated(MAX_PAGES));
    source
}

/// Une page ne témoigne que pour la PR demandée, même si les fils sont illisibles.
fn thread_identity(v: &Value, key: &DiscussionKey) -> Result<String, Gap> {
    let repo = &v["data"]["repository"];
    let pull = &repo["pullRequest"];
    if !repo["nameWithOwner"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(&format!("{}/{}", key.pr.owner, key.pr.repo)))
        || pull["number"].as_u64() != Some(key.pr.number)
    {
        return Err(unexpected().into());
    }
    let viewer = login(&v["data"]["viewer"]);
    let head = sha_of(&pull["headRefOid"]);
    if viewer.as_deref() != Some(&key.account) && (viewer.is_some() || head.is_some()) {
        return Err(Gap::AccountChanged(tr("GitHub account changed", "Le compte GitHub a changé").into()));
    }
    head.ok_or_else(|| unexpected().into())
}

/// Les fils de revue, par la requête constante, page par page.
async fn thread_pages(
    reader: &mut Reader<'_>,
    key: &DiscussionKey,
    page_size: u32,
    observe: &mut (dyn FnMut(&str) + Send),
) -> Source<ReviewThread> {
    let mut source = Source {
        items: Vec::new(),
        pages: 0,
        gap: None,
    };
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut bad = false;
    for _ in 0..MAX_PAGES {
        let v = match reader.threads_page(key, page_size, cursor.as_deref(), observe).await {
            Ok(v) => v,
            Err(gap) => {
                source.gap = Some(gap);
                return source;
            }
        };
        let head = match thread_identity(&v, key) {
            Ok(head) => head,
            Err(gap) => {
                source.gap = Some(gap);
                return source;
            }
        };
        observe(&head);
        if let Some(reason) = &reader.throttled {
            source.gap = Some(Gap::Throttled(reason.clone()));
            return source;
        }
        let threads = &v["data"]["repository"]["pullRequest"]["reviewThreads"];
        let (false, Some(nodes), Some(next)) = (
            v.get("errors").is_some_and(|e| !e.is_null()),
            threads["nodes"].as_array(),
            threads["pageInfo"]["hasNextPage"].as_bool(),
        ) else {
            source.gap = Some(unexpected().into());
            return source;
        };
        source.pages += 1;
        if head != key.head_sha || nodes.len() > page_size as usize || (next && nodes.is_empty()) {
            source.gap = Some(unexpected().into());
            return source;
        }
        for node in nodes {
            match parse_thread(node, key) {
                Parsed::Item(t) if seen.insert(t.id.clone()) => source.items.push(t),
                Parsed::Item(_) => bad = true,
                Parsed::Skip => {}
                Parsed::Bad => bad = true,
            }
        }
        if !next {
            if bad {
                source.gap = Some(unexpected().into());
            }
            return source;
        }
        match threads["pageInfo"]["endCursor"]
            .as_str()
            .filter(|c| valid_cursor(c))
        {
            Some(c) if cursor.as_deref() != Some(c) => cursor = Some(c.to_string()),
            Some(_) => {
                source.gap = Some(unexpected().into());
                return source;
            }
            None => {
                source.gap = Some(unexpected().into());
                return source;
            }
        }
    }
    source.gap = Some(Gap::Truncated(MAX_PAGES));
    source
}

/// La racine, la tête et les fichiers modifiés du dossier de la session. Aucun programme que le dépôt
/// nomme n'est lancé (`git::seal`).
async fn local_version(reader: &mut Reader<'_>, folder: &str) -> Result<LocalVersion, String> {
    let text = |f: Failure| match f {
        Failure::Unavailable(e) | Failure::Forbidden(e) | Failure::Throttled(e) => e,
    };
    let unreadable = || -> String {
        tr(
            "The session folder is not a readable Git repository",
            "Le dossier de la session n’est pas un dépôt Git lisible",
        )
        .into()
    };
    let out = reader
        .git(folder, &["rev-parse", "--show-toplevel", "HEAD"])
        .await
        .map_err(text)?;
    let mut lines = out.lines();
    let (Some(root), Some(head)) = (lines.next(), lines.next()) else {
        return Err(unreadable());
    };
    if root.is_empty() || lines.next().is_some() || !full_sha(head) {
        return Err(unreadable());
    }
    let sealing = reader.sealing(folder).await.map_err(text)?;
    let status = ["-C", folder, "status", "--porcelain=v1", "-z", "--untracked-files=no", "--ignore-submodules=dirty"];
    let status = reader.request(&reader.tools.git, status.map(String::from).into(), None);
    let status = reader.run_request(sealing.seal(status), None).await.map_err(text)?;
    let (changed_paths, truncated) = parse_status(&status.stdout_text());
    Ok(LocalVersion {
        folder: folder.into(),
        root: root.into(),
        head: head.to_ascii_lowercase(),
        changed_paths,
        truncated,
    })
}

/// Relit la version du dossier de la session juste avant un saut : aucune lecture GitHub.
pub async fn read_local_version(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    folder: &str,
) -> Result<LocalVersion, String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err(tr("No session folder", "Aucun dossier de session").into());
    }
    local_version(
        &mut Reader {
            runner,
            tools,
            throttled: None,
            now_ms: 0,
            retry_after_ms: None,
        },
        folder,
    )
    .await
}

/// Le même motif pour chaque source non lue.
/// Le texte reste celui que le harness a permis de lire. On compare son
/// empreinte Git au blob de la révision relue, sans écrire d'objet Git ni
/// déréférencer de chemin local. Un extrait incertain ne doit pas ouvrir une ligne.
pub async fn matches_review_text(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    local: &LocalVersion,
    path: &str,
    content: &str,
    line: Option<u32>,
) -> bool {
    if !local.root_matches()
        || local.changed(path)
        || !full_sha(&local.head)
        || content.len() > 1024 * 1024
        || content.contains('\0')
        || line.is_some_and(|n| n == 0 || n as usize > content.lines().count())
    {
        return false;
    }
    let mut reader = Reader {
        runner,
        tools,
        throttled: None,
        now_ms: 0,
        retry_after_ms: None,
    };
    let Ok(tree) = reader
        .git(
            &local.folder,
            &[
                "--literal-pathspecs",
                "ls-tree",
                "-z",
                "--full-tree",
                &local.head,
                "--",
                path,
            ],
        )
        .await
    else {
        return false;
    };
    let Some((info, name)) = tree.strip_suffix('\0').and_then(|v| v.split_once('\t')) else {
        return false;
    };
    if name != path {
        return false;
    }
    let words: Vec<_> = info.split_ascii_whitespace().collect();
    let ["100644" | "100755", "blob", oid] = words.as_slice() else {
        return false;
    };
    if !full_sha(oid) {
        return false;
    }
    let args = [
        "-C",
        &local.folder,
        "hash-object",
        "--no-filters",
        "--stdin",
    ]
    .map(str::to_string)
    .to_vec();
    reader
        .run_with_input(&tools.git, args, Some(content.as_bytes().to_vec()), None)
        .await
        .is_ok_and(|r| r.stdout_text().trim() == *oid)
}

fn fail_all(report: &mut DiscussionReport, gap: Gap) {
    report.merge = Err(gap.clone());
    report.general.gap = Some(gap.clone());
    report.verdicts.gap = Some(gap.clone());
    report.threads.gap = Some(gap);
}

/// Lit le compte, l'état de fusion, les commentaires généraux, les revues, les fils et la
/// version locale, dans cet ordre et un à un. Un quota atteint arrête toute lecture GitHub ; un
/// autre compte ne laisse aucune donnée.
pub async fn read_discussions(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    request: &DiscussionRequest,
    now_ms: i64,
) -> DiscussionReport {
    read_discussions_with_heads(runner, tools, request, now_ms, &|_| {}).await
}

/// Le signal de tête ne sert qu’à invalider une opération en cours. Les textes
/// et l’état de fusion restent soumis aux contrôles de fin de lecture.
pub async fn read_discussions_with_heads(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    request: &DiscussionRequest,
    now_ms: i64,
    on_head: &(dyn Fn(&str) + Sync),
) -> DiscussionReport {
    let key = &request.key;
    if key.pr.kind() == ForgeKind::GitLab {
        return gitlab::read(runner, tools, request, now_ms, on_head).await;
    }
    let page_size = request.page_size.clamp(1, 100);
    let mut report = DiscussionReport::unread(key.clone(), now_ms);
    let mut reader = Reader {
        runner,
        tools,
        throttled: None,
        now_ms,
        retry_after_ms: None,
    };
    let base = format!("repos/{}/{}", key.pr.owner, key.pr.repo);

    let account = reader.account(&key.account).await;
    let account = match account.as_ref().map(login) {
        Ok(Some(account)) => account,
        Ok(None) => {
            fail_all(&mut report, unexpected().into());
            return report;
        }
        Err(f) => {
            fail_all(&mut report, f.clone().into());
            if matches!(f, Failure::Throttled(_)) {
                report.retry_after_ms = Some(
                    reader
                        .retry_after_ms
                        .unwrap_or_else(|| now_ms.saturating_add(QUOTA_WAIT_MS)),
                );
            }
            return report;
        }
    };
    if account != key.account {
        if reader.throttled.is_some() {
            report.retry_after_ms = Some(reader.retry_after_ms.unwrap_or_else(|| now_ms.saturating_add(QUOTA_WAIT_MS)));
        }
        fail_all(
            &mut report,
            Gap::AccountChanged(
                tr(
                    "The GitHub account changed since this pull request was read",
                    "Le compte GitHub a changé depuis la lecture de cette pull request",
                )
                .into(),
            ),
        );
        return report;
    }

    let mut moved = None;
    let mut observe = |head: &str| {
        on_head(head);
        if head != key.head_sha {
            moved = Some(head.to_string());
        }
    };
    report.merge = match reader.get(&format!("{base}/pulls/{}", key.pr.number)).await {
        Ok(v) => parse_merge(&v, key, &mut observe).ok_or_else(|| unexpected().into()),
        Err(f) => Err(f.into()),
    };
    report.general = rest_pages(
        &mut reader,
        &format!("{base}/issues/{}/comments", key.pr.number),
        page_size,
        key,
        parse_general,
        |c| c.id,
    )
    .await;
    report.verdicts = rest_pages(
        &mut reader,
        &format!("{base}/pulls/{}/reviews", key.pr.number),
        page_size,
        key,
        parse_review,
        |v| v.id,
    )
    .await;
    mark_superseded(&mut report.verdicts.items);
    // GraphQL identifie lui-même le lecteur. Un dernier crédit peut donc
    // confirmer cette tête, jamais les données REST encore sans second /user.
    let mut verified = None;
    report.threads = thread_pages(&mut reader, key, page_size, &mut |head| {
        observe(head);
        if head != key.head_sha { verified = Some(head.to_string()); }
    }).await;
    // Une lecture paginée peut traverser un changement de tête ou de compte.
    // Ne jamais réattribuer les textes et extraits d'un autre lecteur.
    // Un refus REST peut précéder une page GraphQL sous un autre compte.
    // Le changement de lecteur prime, même si le dernier crédit est consommé.
    let mut rejected = report.gaps().into_iter().map(|(_, gap)| gap)
        .filter(|gap| matches!(gap, Gap::AccountChanged(_) | Gap::Forbidden(_)))
        .min_by_key(|gap| !matches!(gap, Gap::AccountChanged(_)))
        .cloned();
    if rejected.is_none() {
        rejected = reader.throttled.clone().map(Gap::Throttled);
    }
    if rejected.is_none() {
        let after = reader.get(&format!("{base}/pulls/{}", key.pr.number)).await;
        report.merge = match after {
            Ok(v) => parse_merge(&v, key, &mut observe).ok_or_else(|| unexpected().into()),
            Err(f) => Err(f.into()),
        };
        rejected = match reader.account(&key.account).await {
            Ok(v) if login(&v).as_deref() == Some(key.account.as_str()) => report
                .merge
                .as_ref()
                .err()
                .filter(|gap| matches!(gap, Gap::Forbidden(_)))
                .cloned(),
            Ok(_) => Some(Gap::AccountChanged(
                tr("GitHub account changed", "Le compte GitHub a changé").into(),
            )),
            Err(f) => Some(f.into()),
        };
    }
    report.head_moved = moved;
    if let Some(gap) = rejected {
        let moved = report.head_moved.is_some();
        report = DiscussionReport::unread(key.clone(), now_ms);
        if matches!(gap, Gap::Throttled(_)) {
            report.head_moved = verified;
        }
        report.head_moved_unverified = moved && report.head_moved.is_none();
        fail_all(&mut report, gap);
        if reader.throttled.is_some() {
            report.retry_after_ms = Some(
                reader
                    .retry_after_ms
                    .unwrap_or_else(|| now_ms.saturating_add(QUOTA_WAIT_MS)),
            );
        }
        return report;
    }
    report.local = match request
        .folder
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
    {
        Some(folder) => local_version(&mut reader, folder).await,
        None => Err(tr("No session folder", "Aucun dossier de session").into()),
    };
    report
}

mod gitlab;

/// Les programmes de la machine, ou les doubles de la démo. Sans double, la démo ne lit rien :
/// [`ForgeTools::demo`] ne donne alors aucun outil.
pub struct LocalDiscussionForge;

#[async_trait]
impl ForgeRunner for LocalDiscussionForge {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        #[cfg(feature = "automation")]
        if request.program.starts_with("inser-test:") {
            if request.program == "inser-test:glab" {
                return super::pr_link::LocalForge.exec(request).await;
            }
            return Ok(fixture::read(request));
        }
        LocalForge.exec(request).await
    }
}

#[cfg(test)]
mod tests;

#[cfg(feature = "automation")]
mod fixture;
