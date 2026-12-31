//! US16 · Revue publique et actions sur une discussion (T078, T080).
//!
//! Une revue publique part d'un aperçu figé ([`ReviewPreview`]) : compte, PR, base, tête relue,
//! verdict (commentaire, approbation, demande de changements), corps et notes ancrées. Répondre,
//! résoudre et rouvrir un fil sont trois actions distinctes ([`PublicAction`]), chacune avec sa
//! propre intention ([`Intent`]), sa propre identité distante et son propre reçu ([`Receipt`]).
//!
//! Avant chaque effet : relire le compte, la PR (ouverte, même dépôt, même base, même tête),
//! l'auteur, les droits du compte sur le dépôt et, pour les notes, les lignes commentables du
//! diff de la tête relue ; pour un fil, ses capacités (`viewerCanReply`, `viewerCanResolve`,
//! `viewerCanUnresolve`), son état, sa PR et son premier commentaire. Après chaque effet, une
//! lecture de contrôle rapproche l'effet réel de son intention, en écartant ce qui existait déjà
//! ([`Intent::baseline`]) et ce qu'une autre intention a déjà revendiqué. Un accusé perdu ne
//! fait jamais renvoyer : l'intention reste « À vérifier » avec le lien de la forge.
//!
//! Les actions sont sérialisées par PR et compte ([`Flight`]). Les textes de la forge sont des
//! données : ils ne sont jamais interprétés et seule une égalité exacte rapproche un contenu.
//!
//! Transport ([`PublicForge`]) : GitHub vise le SHA relu (`commit_id`) mais ne garantit ni que
//! c'est encore la tête au moment de l'effet, ni un effet unique quand la réponse se perd. En
//! production, [`execute`] refuse donc toute mutation ; seule [`journal::execute_consented`]
//! peut publier, avec un accord exact sur l'aperçu et sa limite ([`journal::Consent`]) et le
//! journal du profil local ([`journal::Journal`]) qui persiste l'intention avant l'effet et relit
//! le reçu après. Les doubles de recette ne sont sélectionnables qu'avec la feature `automation`,
//! `INSER_HARNESS=mock` et `INSER_MOCK_PUBLIC_REVIEW` ([`recette_allowed`]).
//!
//! Seules ces commandes passent ([`allowed`]) : lectures `gh api --method GET` de `user`, du
//! dépôt, de la PR, de ses fichiers, de ses revues, de ses commentaires et de ceux d'une revue ; la requête
//! constante [`THREAD_QUERY`] ; `POST` d'une revue ou d'une réponse avec un corps JSON borné et
//! validé sur l'entrée standard ; les mutations constantes [`RESOLVE_MUTATION`] et
//! [`REOPEN_MUTATION`] sur un identifiant de fil validé.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::pr_ci::Reply;
use super::pr_discussions::DiscussionKey;
use super::forge::ForgeKind;
use super::pr_link::{FORGE_HOST, ForgeRunner, ForgeTools, LocalForge, PrRef};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

#[cfg(any(test, feature = "automation"))]
pub mod double;
pub mod journal;
mod gitlab;
#[cfg(test)]
mod tests;

/// Délai de chaque commande, réseau compris.
const DEADLINE: Duration = super::GH_DEADLINE;
/// Caractères au plus d'un corps (limite de GitHub).
pub const MAX_BODY: usize = 65_536;
/// Notes au plus dans une revue.
pub const MAX_NOTES: usize = 50;
/// Éléments par page lue.
pub const PAGE_SIZE: u32 = 100;
/// Pages de fichiers lues au plus (3 000 fichiers, la limite de GitHub).
pub const MAX_FILE_PAGES: u32 = 30;
/// Pages de revues ou de commentaires lues au plus.
pub const MAX_REVIEW_PAGES: u32 = 10;
/// Pages de commentaires d'une PR lues au plus (3 000 commentaires), les plus récents d'abord.
pub const MAX_COMMENT_PAGES: u32 = 30;
const NEWEST: &str = "sort=created&direction=desc&";
/// Commentaires récents d'un fil relus par la requête de contrôle.
pub const THREAD_TAIL: u32 = 50;
/// Taille au plus d'un corps envoyé.
const MAX_INPUT: usize = 1024 * 1024;
/// Taille au plus d'une réponse lue.
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
/// Variable dédiée des doubles de recette.
pub const RECETTE_ENV: &str = "INSER_MOCK_PUBLIC_REVIEW";
/// Version du journal des intentions.
pub const LEDGER_VERSION: u32 = 1;

/// Lecture de contrôle d'un fil : capacités du compte, état, PR, premier et derniers commentaires.
pub const THREAD_QUERY: &str = "query($id:ID!){viewer{login}node(id:$id){... on PullRequestReviewThread{id isResolved isOutdated viewerCanResolve viewerCanUnresolve viewerCanReply path pullRequest{number headRefOid repository{nameWithOwner}}first:comments(first:1){nodes{fullDatabaseId}}comments(last:50){totalCount nodes{fullDatabaseId url body author{login}}}}}}";
/// Résoudre un fil, et lui seul.
pub const RESOLVE_MUTATION: &str = "mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{id isResolved}}}";
/// Rouvrir un fil, et lui seul.
pub const REOPEN_MUTATION: &str = "mutation($id:ID!){unresolveReviewThread(input:{threadId:$id}){thread{id isResolved}}}";

// ---------- identité ----------

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn valid_login(login: &str) -> bool {
    let bare = login.strip_suffix("[bot]").unwrap_or(login);
    !bare.is_empty() && bare.len() <= 64 && bare.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn full_sha(sha: &str) -> bool {
    super::pr_ci::full_sha(sha)
}

/// Un identifiant GraphQL de fil (`PRRT_…`).
fn valid_node_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '=' | '+' | '/'))
}

/// Ce qu'une action publique vise exactement : hôte et dépôt de la PR, compte affiché, base et
/// tête relues, session et profil qui l'ont préparée.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub pr: PrRef,
    pub account: String,
    pub base_ref: String,
    /// Révision complète, en minuscules.
    pub head_sha: String,
    pub session: String,
    pub profile: String,
}

impl Scope {
    pub fn new(key: &DiscussionKey, base_ref: &str, session: &str, profile: &str) -> Option<Self> {
        let base_ok = !base_ref.is_empty() && base_ref.len() <= 255 && base_ref.chars().all(|c| c.is_ascii_graphic());
        (key.pr.is_valid() && base_ok && !session.trim().is_empty() && !profile.trim().is_empty()).then(|| Self {
            pr: key.pr.clone(),
            account: key.account.clone(),
            base_ref: base_ref.into(),
            head_sha: key.head_sha.clone(),
            session: session.into(),
            profile: profile.into(),
        })
    }

    /// La clé de sérialisation : une action à la fois par PR et compte.
    pub fn key(&self) -> String {
        format!("{}@{}", self.pr.key(), self.account.to_ascii_lowercase())
    }

    pub fn short_sha(&self) -> &str {
        self.head_sha.get(..7).unwrap_or(&self.head_sha)
    }
}

/// La session et le profil courants, comparés à ceux de l'intention avant tout effet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub session: String,
    pub profile: String,
}

// ---------- contenu ----------

/// Le verdict d'une revue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewEvent {
    Comment,
    Approve,
    RequestChanges,
}

impl ReviewEvent {
    pub const ALL: [Self; 3] = [Self::Comment, Self::Approve, Self::RequestChanges];

    fn api(self) -> &'static str {
        match self {
            Self::Comment => "COMMENT",
            Self::Approve => "APPROVE",
            Self::RequestChanges => "REQUEST_CHANGES",
        }
    }

    /// L'état de la revue publiée.
    fn state(self) -> &'static str {
        match self {
            Self::Comment => "COMMENTED",
            Self::Approve => "APPROVED",
            Self::RequestChanges => "CHANGES_REQUESTED",
        }
    }

    /// GitHub exige un corps pour un commentaire et une demande de changements.
    pub fn needs_body(self) -> bool {
        self != Self::Approve
    }

    /// Un verdict qui engage : interdit à l'auteur, réservé à un droit d'écriture.
    pub fn decisive(self) -> bool {
        self != Self::Comment
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoteSide {
    Left,
    Right,
}

impl NoteSide {
    fn api(self) -> &'static str {
        match self {
            Self::Left => "LEFT",
            Self::Right => "RIGHT",
        }
    }
}

/// Où une note se pose dans le diff de la tête relue : fichier, côté et plage sur ce côté.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteAnchor {
    pub path: String,
    pub side: NoteSide,
    pub start_line: Option<u32>,
    pub line: u32,
}

/// Une note destinée à GitHub ; `id` est local, jamais publié.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicNote {
    pub id: String,
    pub anchor: NoteAnchor,
    pub body: String,
}

/// L'aperçu confirmé : exactement ce qui sera publié, et sous quelle identité.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewPreview {
    /// Identifiant unique : un aperçu ne sert qu'une fois.
    pub id: String,
    pub scope: Scope,
    pub event: ReviewEvent,
    pub body: String,
    pub notes: Vec<PublicNote>,
    pub created_at_ms: i64,
}

/// Une action publique, chacune séparée des autres.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PublicAction {
    Review(ReviewPreview),
    #[serde(rename_all = "camelCase")]
    Reply { scope: Scope, thread_id: String, comment_id: u64, body: String },
    #[serde(rename_all = "camelCase")]
    Resolve { scope: Scope, thread_id: String },
    #[serde(rename_all = "camelCase")]
    Reopen { scope: Scope, thread_id: String },
}

impl PublicAction {
    pub fn scope(&self) -> &Scope {
        match self {
            Self::Review(p) => &p.scope,
            Self::Reply { scope, .. } | Self::Resolve { scope, .. } | Self::Reopen { scope, .. } => scope,
        }
    }

    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Review(_) => None,
            Self::Reply { thread_id, .. } | Self::Resolve { thread_id, .. } | Self::Reopen { thread_id, .. } => Some(thread_id),
        }
    }
}

/// Ce que la lecture de contrôle a retrouvé : l'identité distante, son lien et, pour une revue,
/// l'identifiant de chaque note publiée.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub remote_id: String,
    pub url: String,
    #[serde(default)]
    pub notes: Vec<(String, u64)>,
    pub at_ms: i64,
}

/// L'état d'une intention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum IntentState {
    /// Confirmée par l'utilisateur, rien n'est parti.
    Prepared,
    /// La commande part ou est partie, sans résultat connu.
    Sending,
    Confirmed { receipt: Receipt },
    /// Une partie seulement est publiée ; les notes manquantes restent locales.
    Partial { receipt: Receipt, missing: Vec<String> },
    /// Bloquée avant tout effet ; rien n'est parti, le contenu reste éditable.
    Refused { refusals: Vec<Refusal>, notes: Vec<(String, Refusal)> },
    /// La forge a refusé et la lecture de contrôle confirme l'absence d'effet.
    Failed { reason: String },
    /// Effet indéterminé : « À vérifier », jamais renvoyée automatiquement.
    #[serde(rename_all = "camelCase")]
    Unknown { reason: String, absent_reads: u32 },
}

/// Une intention d'action publique, gardée en cas d'échec et de relance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Intent {
    pub id: String,
    pub action: PublicAction,
    pub created_at_ms: i64,
    pub state: IntentState,
    /// Identifiants distants vus juste avant l'envoi : jamais pris pour notre effet.
    #[serde(default)]
    pub baseline: Vec<String>,
    /// Brouillons que GitLab a créés pour cette revue, dans l'ordre d'envoi (notes, puis résumé). Une reprise ne
    /// publie qu'eux ; absents d'un journal plus ancien, aucun n'est alors publié sans demander.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<u64>,
}

impl Intent {
    pub fn new(id: &str, action: PublicAction, now_ms: i64) -> Self {
        Self { id: id.into(), action, created_at_ms: now_ms, state: IntentState::Prepared, baseline: Vec::new(), drafts: Vec::new() }
    }

    /// Un envoi est parti sans résultat sûr : aucun renvoi possible.
    pub fn blocks_resend(&self) -> bool {
        matches!(self.state, IntentState::Sending | IntentState::Unknown { .. })
    }

    /// Une relance de l'application : un envoi en cours devient « À vérifier ». « En cours » est écrit avant toute
    /// commande : une action restée « préparée » n'est pas partie, elle redevient modifiable.
    pub fn after_restart(&mut self) {
        let untouched = self.baseline.is_empty() && self.drafts.is_empty();
        self.state = match self.state {
            IntentState::Prepared if untouched => IntentState::Failed {
                reason: tr("Inser stopped before sending: nothing was sent", "Inser s’est arrêté avant l’envoi : rien n’est parti").into(),
            },
            IntentState::Prepared | IntentState::Sending => IntentState::Unknown {
                reason: tr(
                    "Inser stopped while this action was being sent",
                    "Inser s’est arrêté pendant l’envoi de cette action",
                )
                .into(),
                absent_reads: 0,
            },
            _ => return,
        };
    }

    /// Le lien de la forge où vérifier : la PR.
    pub fn forge_url(&self) -> String {
        match &self.state {
            IntentState::Confirmed { receipt } | IntentState::Partial { receipt, .. } if !receipt.url.is_empty() => receipt.url.clone(),
            _ => self.action.scope().pr.url(),
        }
    }

    /// Les identités distantes que cette intention revendique.
    pub fn claims(&self) -> Vec<String> {
        match &self.state {
            IntentState::Confirmed { receipt } | IntentState::Partial { receipt, .. } => {
                let mut out = vec![receipt.remote_id.clone()];
                out.extend(receipt.notes.iter().map(|(_, id)| id.to_string()));
                out
            }
            _ => Vec::new(),
        }
    }
}

// ---------- motifs ----------

/// Pourquoi une action est bloquée ou n'est pas lancée.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "why", content = "detail", rename_all = "camelCase")]
pub enum Refusal {
    TransportRefused(String),
    ScopeMismatch,
    HostUnsupported,
    AccountChanged,
    ReadFailed(String),
    PrMismatch,
    PrClosed,
    HeadMoved(String),
    BaseChanged(String),
    OwnPullRequest,
    NoPermission,
    PermissionUnknown,
    EmptyBody,
    BodyTooLong,
    UnsafeText,
    TooManyNotes,
    DiffIncomplete,
    LineNotCommentable,
    ReviewsIncomplete,
    ThreadNotFound,
    ThreadMismatch,
    CannotReply,
    CannotResolve,
    CannotReopen,
    AlreadyResolved,
    AlreadyOpen,
    Busy,
    AlreadySent,
    /// L'accord ne porte pas exactement sur ce qui partirait.
    ConsentMismatch,
    /// L'accord est trop ancien (ou daté du futur).
    ConsentExpired,
    /// La limite de GitHub n'a pas été montrée avec l'aperçu accepté.
    LimitsNotShown,
    /// Une autre action publique sur la PR a eu lieu après l'aperçu accepté.
    StaleConsent,
    /// Une action précédente sur la PR a un effet indéterminé ; lien de la forge.
    Unresolved(String),
    /// Le journal local du profil n'est pas fiable : rien n'est envoyé.
    StorageUnavailable(String),
    /// Pas assez de relectures sans trace pour libérer un envoi incertain.
    StillUnverified,
}

impl Refusal {
    pub fn text(&self) -> String {
        match self {
            Self::TransportRefused(reason) => tr_format!("Not sent: {reason}", "Non envoyé : {reason}"),
            Self::ScopeMismatch => tr(
                "This action was prepared in another session or profile: prepare it again here",
                "Cette action a été préparée dans une autre session ou un autre profil : prépare-la de nouveau ici",
            )
            .into(),
            Self::HostUnsupported => tr("Only github.com is supported", "Seul github.com est pris en charge").into(),
            Self::AccountChanged => tr(
                "The GitHub account is no longer the one shown in the preview",
                "Le compte GitHub n’est plus celui de l’aperçu",
            )
            .into(),
            Self::ReadFailed(reason) => tr_format!("Could not check GitHub: {reason}", "Vérification GitHub impossible : {reason}"),
            Self::PrMismatch => tr(
                "GitHub returned another pull request or repository",
                "GitHub a renvoyé une autre pull request ou un autre dépôt",
            )
            .into(),
            Self::PrClosed => tr("The pull request is no longer open", "La pull request n’est plus ouverte").into(),
            Self::HeadMoved(sha) => tr_format!(
                "The pull request moved to {sha}: read the anchors again and preview again",
                "La pull request est passée à {sha} : relis les ancrages et refais l’aperçu"
            ),
            Self::BaseChanged(base) => tr_format!(
                "The target branch changed to {base}: preview again",
                "La branche cible est devenue {base} : refais l’aperçu"
            ),
            Self::OwnPullRequest => tr(
                "You authored this pull request: GitHub does not let you approve it or request changes",
                "Tu es l’auteur de cette pull request : GitHub ne te laisse ni l’approuver ni y demander des changements",
            )
            .into(),
            Self::NoPermission => tr(
                "This account cannot give this verdict on the repository",
                "Ce compte ne peut pas donner ce verdict sur le dépôt",
            )
            .into(),
            Self::PermissionUnknown => tr(
                "This account’s rights on the repository could not be checked",
                "Les droits de ce compte sur le dépôt n’ont pas pu être vérifiés",
            )
            .into(),
            Self::EmptyBody => tr("Write a message first", "Écris d’abord un message").into(),
            Self::BodyTooLong => tr("The message is too long for GitHub", "Le message est trop long pour GitHub").into(),
            Self::UnsafeText => tr(
                "The message contains invisible or control characters",
                "Le message contient des caractères invisibles ou de contrôle",
            )
            .into(),
            Self::TooManyNotes => tr_format!("At most {MAX_NOTES} notes per review", "Au plus {MAX_NOTES} notes par revue"),
            Self::DiffIncomplete => tr(
                "The pull request diff could not be read entirely: notes cannot be checked",
                "Le diff de la pull request n’a pas pu être lu en entier : les notes ne peuvent pas être vérifiées",
            )
            .into(),
            Self::LineNotCommentable => tr(
                "This line is no longer in the diff of the reviewed revision",
                "Cette ligne n’est plus dans le diff de la révision relue",
            )
            .into(),
            Self::ReviewsIncomplete => tr(
                "Existing reviews could not be read entirely: the result could not be verified",
                "Les revues existantes n’ont pas pu être lues en entier : le résultat ne pourrait pas être vérifié",
            )
            .into(),
            Self::ThreadNotFound => tr("This discussion no longer exists", "Cette discussion n’existe plus").into(),
            Self::ThreadMismatch => tr(
                "This discussion belongs to another pull request or comment",
                "Cette discussion appartient à une autre pull request ou à un autre commentaire",
            )
            .into(),
            Self::CannotReply => tr("This account cannot reply to this discussion", "Ce compte ne peut pas répondre à cette discussion").into(),
            Self::CannotResolve => tr("This account cannot resolve this discussion", "Ce compte ne peut pas résoudre cette discussion").into(),
            Self::CannotReopen => tr("This account cannot reopen this discussion", "Ce compte ne peut pas rouvrir cette discussion").into(),
            Self::AlreadyResolved => tr("This discussion is already resolved", "Cette discussion est déjà résolue").into(),
            Self::AlreadyOpen => tr("This discussion is already open", "Cette discussion est déjà ouverte").into(),
            Self::Busy => tr(
                "Another public action on this pull request is in progress",
                "Une autre action publique sur cette pull request est en cours",
            )
            .into(),
            Self::AlreadySent => tr(
                "Already sent: check the result on GitHub, it is never sent twice",
                "Déjà envoyée : vérifie le résultat sur GitHub, elle n’est jamais envoyée deux fois",
            )
            .into(),
            Self::ConsentMismatch => tr(
                "What would be sent is not exactly the preview you agreed to: preview again",
                "Ce qui partirait n’est pas exactement l’aperçu accepté : refais l’aperçu",
            )
            .into(),
            Self::ConsentExpired => tr(
                "Your agreement on this preview is too old: preview again",
                "Ton accord sur cet aperçu est trop ancien : refais l’aperçu",
            )
            .into(),
            Self::LimitsNotShown => tr(
                "GitHub’s publication limits were not shown with this preview: preview again",
                "Les limites de publication de GitHub n’ont pas été montrées avec cet aperçu : refais l’aperçu",
            )
            .into(),
            Self::StaleConsent => tr(
                "Another public action on this pull request happened after your preview: preview again",
                "Une autre action publique a eu lieu sur cette pull request après ton aperçu : refais l’aperçu",
            )
            .into(),
            Self::Unresolved(url) => tr_format!(
                "A previous public action on this pull request has an uncertain result: check it on GitHub first ({url})",
                "Une action publique précédente sur cette pull request a un résultat incertain : vérifie-la d’abord sur GitHub ({url})"
            ),
            Self::StorageUnavailable(reason) => tr_format!(
                "This profile’s local journal is not reliable ({reason}): nothing was sent",
                "Le journal local de ce profil n’est pas fiable ({reason}) : rien n’est parti"
            ),
            Self::StillUnverified => tr(
                "Check GitHub again before releasing this action",
                "Vérifie de nouveau GitHub avant de libérer cette action",
            )
            .into(),
        }
    }
}

/// Contrôles, caractères invisibles ou bidirectionnels : ils déguisent un texte.
fn deceptive(c: char) -> bool {
    matches!(c as u32, 0x00..=0x08 | 0x0b..=0x1f | 0x7f..=0x9f | 0xad | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x2064 | 0xfeff)
}

/// Un corps acceptable : visible tel quel dans l'aperçu.
pub fn body_refusal(body: &str, required: bool) -> Option<Refusal> {
    if required && body.trim().is_empty() {
        Some(Refusal::EmptyBody)
    } else if body.chars().count() > MAX_BODY {
        Some(Refusal::BodyTooLong)
    } else if body.chars().any(|c| deceptive(c) || c == '\r') {
        Some(Refusal::UnsafeText)
    } else {
        None
    }
}

// ---------- diff ----------

/// Les lignes commentables d'un bloc du diff, par côté.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hunk {
    pub left: Vec<u32>,
    pub right: Vec<u32>,
}

/// Les blocs d'un `patch` GitHub ; `None` s'il est illisible.
pub fn parse_patch(patch: &str) -> Option<Vec<Hunk>> {
    let mut hunks = Vec::new();
    let mut at: Option<(u32, u32)> = None;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("@@ -") {
            let (left, rest) = rest.split_once(" +")?;
            let (right, _) = rest.split_once(" @@")?;
            let start = |r: &str| r.split(',').next()?.parse::<u32>().ok();
            at = Some((start(left)?, start(right)?));
            hunks.push(Hunk::default());
            continue;
        }
        let (Some((l, r)), Some(hunk)) = (at.as_mut(), hunks.last_mut()) else {
            return None;
        };
        match line.chars().next() {
            Some(' ') | None => {
                hunk.left.push(*l);
                hunk.right.push(*r);
                *l += 1;
                *r += 1;
            }
            Some('-') => {
                hunk.left.push(*l);
                *l += 1;
            }
            Some('+') => {
                hunk.right.push(*r);
                *r += 1;
            }
            Some('\\') => {}
            Some(_) => return None,
        }
    }
    (!hunks.is_empty()).then_some(hunks)
}

/// Les fichiers du diff de la tête relue et leurs lignes commentables ; `None` : pas de patch
/// lisible (binaire, trop gros).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffMap {
    files: HashMap<String, Option<Vec<Hunk>>>,
}

impl DiffMap {
    pub fn from_files(files: impl IntoIterator<Item = (String, Option<String>)>) -> Self {
        Self { files: files.into_iter().map(|(p, patch)| (p, patch.as_deref().and_then(parse_patch))).collect() }
    }

    /// Une note est permise sur un côté et une plage d'un même bloc.
    pub fn allows(&self, a: &NoteAnchor) -> bool {
        let Some(Some(hunks)) = self.files.get(&a.path) else {
            return false;
        };
        hunks.iter().any(|h| {
            let lines = match a.side {
                NoteSide::Left => &h.left,
                NoteSide::Right => &h.right,
            };
            lines.contains(&a.line) && a.start_line.is_none_or(|s| s < a.line && lines.contains(&s))
        })
    }
}

// ---------- vérifications (logique pure) ----------

/// Les droits du compte sur le dépôt, tels que GitHub les donne.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub admin: bool,
    pub maintain: bool,
    pub push: bool,
    pub triage: bool,
    pub pull: bool,
}

impl Permissions {
    fn write(&self) -> bool {
        self.admin || self.maintain || self.push
    }
}

/// La PR relue juste avant l'action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrState {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub open: bool,
    pub head_sha: String,
    pub base_ref: String,
    pub author: Option<String>,
}

/// Ce que la relecture d'avant revue a vu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub account: Option<String>,
    pub pr: Option<PrState>,
    pub permissions: Option<Permissions>,
    pub diff: Option<DiffMap>,
    /// Revues déjà présentes ; `None` : lecture incomplète.
    pub reviews: Option<Vec<String>>,
    pub failure: Option<String>,
}

/// Le verdict possible pour ce compte, connu dès la lecture de la PR et des droits.
pub fn event_refusal(event: ReviewEvent, account: &str, author: Option<&str>, permissions: Option<&Permissions>) -> Option<Refusal> {
    if event.decisive() && author.is_some_and(|a| a.eq_ignore_ascii_case(account)) {
        return Some(Refusal::OwnPullRequest);
    }
    match permissions {
        None => Some(Refusal::PermissionUnknown),
        Some(p) if event.decisive() && !p.write() => Some(Refusal::NoPermission),
        Some(p) if !p.pull && !p.write() && !p.triage => Some(Refusal::NoPermission),
        Some(_) => None,
    }
}

/// Le résultat des vérifications : motifs bloquants et motifs propres à chaque note.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    pub blocking: Vec<Refusal>,
    pub notes: Vec<(String, Refusal)>,
}

impl Check {
    pub fn ok(&self) -> bool {
        self.blocking.is_empty() && self.notes.is_empty()
    }
}

/// Le contenu d'un aperçu, sans lecture : corps, notes et leur nombre.
pub fn content_check(preview: &ReviewPreview) -> Check {
    let mut check = Check::default();
    // GitLab publie chaque note seule : le résumé n'y est exigé que s'il n'y a rien d'autre.
    let required = preview.event.needs_body() && (preview.scope.pr.kind() == ForgeKind::GitHub || preview.notes.is_empty());
    if let Some(r) = body_refusal(&preview.body, required) {
        check.blocking.push(r);
    }
    if preview.notes.len() > MAX_NOTES {
        check.blocking.push(Refusal::TooManyNotes);
    }
    let mut ids = HashSet::new();
    for n in &preview.notes {
        let anchor_ok = n.anchor.line > 0
            && n.anchor.path.len() <= 400
            && !n.anchor.path.is_empty()
            && !n.anchor.path.chars().any(deceptive)
            && ids.insert(n.id.clone());
        if !anchor_ok {
            check.notes.push((n.id.clone(), Refusal::LineNotCommentable));
        } else if let Some(r) = body_refusal(&n.body, true) {
            check.notes.push((n.id.clone(), r));
        }
    }
    check
}

/// Toutes les vérifications d'une revue contre la relecture.
pub fn check_review(preview: &ReviewPreview, seen: &Seen) -> Check {
    let mut check = content_check(preview);
    let scope = &preview.scope;
    if let Some(reason) = &seen.failure {
        check.blocking.push(Refusal::ReadFailed(reason.clone()));
        return check;
    }
    match &seen.account {
        Some(a) if a.eq_ignore_ascii_case(&scope.account) => {}
        _ => {
            check.blocking.push(Refusal::AccountChanged);
            return check;
        }
    }
    let Some(pr) = &seen.pr else {
        check.blocking.push(Refusal::PrMismatch);
        return check;
    };
    if !pr.owner.eq_ignore_ascii_case(&scope.pr.owner) || !pr.repo.eq_ignore_ascii_case(&scope.pr.repo) || pr.number != scope.pr.number {
        check.blocking.push(Refusal::PrMismatch);
        return check;
    }
    if !pr.open {
        check.blocking.push(Refusal::PrClosed);
    }
    if pr.head_sha != scope.head_sha {
        check.blocking.push(Refusal::HeadMoved(pr.head_sha.get(..7).unwrap_or(&pr.head_sha).into()));
    }
    if pr.base_ref != scope.base_ref {
        check.blocking.push(Refusal::BaseChanged(pr.base_ref.clone()));
    }
    if let Some(r) = event_refusal(preview.event, &scope.account, pr.author.as_deref(), seen.permissions.as_ref()) {
        check.blocking.push(r);
    }
    if seen.reviews.is_none() {
        check.blocking.push(Refusal::ReviewsIncomplete);
    }
    if !preview.notes.is_empty() {
        match &seen.diff {
            None => check.blocking.push(Refusal::DiffIncomplete),
            Some(diff) => {
                for n in &preview.notes {
                    if !diff.allows(&n.anchor) && !check.notes.iter().any(|(id, _)| id == &n.id) {
                        check.notes.push((n.id.clone(), Refusal::LineNotCommentable));
                    }
                }
            }
        }
    }
    check
}

/// Un commentaire d'un fil, relu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenComment {
    pub id: u64,
    pub author: Option<String>,
    pub body: String,
    pub url: String,
}

/// Un fil relu juste avant ou juste après une action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSeen {
    pub viewer: Option<String>,
    pub id: String,
    pub repo: String,
    pub number: u64,
    pub head_sha: String,
    pub resolved: bool,
    pub outdated: bool,
    pub can_resolve: bool,
    pub can_unresolve: bool,
    pub can_reply: bool,
    pub first_comment: Option<u64>,
    pub comments: Vec<SeenComment>,
    pub total: u32,
}

/// Les vérifications d'une réponse, d'une résolution ou d'une réouverture.
pub fn check_thread(action: &PublicAction, seen: Result<&ThreadSeen, &Refusal>) -> Vec<Refusal> {
    let scope = action.scope();
    let mut out = Vec::new();
    if let PublicAction::Reply { body, .. } = action {
        if let Some(r) = body_refusal(body, true) {
            out.push(r);
        }
    }
    let seen = match seen {
        Ok(seen) => seen,
        Err(r) => {
            out.push(r.clone());
            return out;
        }
    };
    if !seen.viewer.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(&scope.account)) {
        out.push(Refusal::AccountChanged);
        return out;
    }
    if Some(seen.id.as_str()) != action.thread_id()
        || !seen.repo.eq_ignore_ascii_case(&format!("{}/{}", scope.pr.owner, scope.pr.repo))
        || seen.number != scope.pr.number
    {
        out.push(Refusal::ThreadMismatch);
        return out;
    }
    if seen.head_sha != scope.head_sha {
        out.push(Refusal::HeadMoved(seen.head_sha.get(..7).unwrap_or(&seen.head_sha).into()));
    }
    match action {
        PublicAction::Reply { comment_id, .. } => {
            if seen.first_comment != Some(*comment_id) {
                out.push(Refusal::ThreadMismatch);
            } else if !seen.can_reply {
                out.push(Refusal::CannotReply);
            }
        }
        PublicAction::Resolve { .. } => {
            if seen.resolved {
                out.push(Refusal::AlreadyResolved);
            } else if !seen.can_resolve {
                out.push(Refusal::CannotResolve);
            }
        }
        PublicAction::Reopen { .. } => {
            if !seen.resolved {
                out.push(Refusal::AlreadyOpen);
            } else if !seen.can_unresolve {
                out.push(Refusal::CannotReopen);
            }
        }
        PublicAction::Review(_) => out.push(Refusal::ThreadMismatch),
    }
    out
}

// ---------- contrôle des commandes ----------

fn positive(text: &str) -> Option<u64> {
    (!text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse::<u64>().ok()).flatten().filter(|n| *n > 0)
}

/// `per_page=K&page=P`, rien d'autre.
fn page_query(query: &str, max_pages: u32) -> bool {
    match query.split('&').collect::<Vec<_>>().as_slice() {
        [per, page] => {
            per.strip_prefix("per_page=").and_then(positive).is_some_and(|n| n <= 100)
                && page.strip_prefix("page=").and_then(positive).is_some_and(|p| p <= u64::from(max_pages))
        }
        _ => false,
    }
}

fn get_endpoint(endpoint: &str) -> bool {
    if !endpoint.chars().all(|c| c.is_ascii_graphic()) {
        return false;
    }
    let (path, query) = match endpoint.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (endpoint, None),
    };
    let parts: Vec<&str> = path.split('/').collect();
    match (parts.as_slice(), query) {
        (["user"], None) => true,
        (["repos", o, r], None) => valid_name(o) && valid_name(r),
        (["repos", o, r, "pulls", n], None) => valid_name(o) && valid_name(r) && positive(n).is_some(),
        (["repos", o, r, "pulls", n, "files"], Some(q)) => valid_name(o) && valid_name(r) && positive(n).is_some() && page_query(q, MAX_FILE_PAGES),
        (["repos", o, r, "pulls", n, "reviews"], Some(q)) => valid_name(o) && valid_name(r) && positive(n).is_some() && page_query(q, MAX_REVIEW_PAGES),
        (["repos", o, r, "pulls", n, "comments"], Some(q)) => {
            valid_name(o) && valid_name(r) && positive(n).is_some() && q.strip_prefix(NEWEST).is_some_and(|q| page_query(q, MAX_COMMENT_PAGES))
        }
        (["repos", o, r, "pulls", n, "reviews", id, "comments"], Some(q)) => {
            valid_name(o) && valid_name(r) && positive(n).is_some() && positive(id).is_some() && page_query(q, MAX_REVIEW_PAGES)
        }
        _ => false,
    }
}

/// Le corps d'une revue : les seules clés attendues, un verdict connu, une tête complète, des
/// notes ancrées.
fn review_input(v: &Value) -> bool {
    let Some(map) = v.as_object() else { return false };
    let keys_ok = map.keys().all(|k| matches!(k.as_str(), "commit_id" | "body" | "event" | "comments"));
    let notes_ok = match map.get("comments") {
        None => true,
        Some(Value::Array(list)) => {
            list.len() <= MAX_NOTES
                && list.iter().all(|n| {
                    n.as_object().is_some_and(|n| {
                        n.keys().all(|k| matches!(k.as_str(), "path" | "body" | "line" | "side" | "start_line" | "start_side"))
                            && n.get("path").and_then(Value::as_str).is_some()
                            && n.get("body").and_then(Value::as_str).is_some()
                            && n.get("line").and_then(Value::as_u64).is_some()
                            && matches!(n.get("side").and_then(Value::as_str), Some("LEFT" | "RIGHT"))
                    })
                })
        }
        Some(_) => false,
    };
    keys_ok
        && notes_ok
        && map.get("commit_id").and_then(Value::as_str).is_some_and(full_sha)
        && matches!(map.get("event").and_then(Value::as_str), Some("COMMENT" | "APPROVE" | "REQUEST_CHANGES"))
        && map.get("body").is_none_or(Value::is_string)
}

fn post_allowed(endpoint: &str, input: Option<&Vec<u8>>) -> bool {
    let Some(input) = input.filter(|i| i.len() <= MAX_INPUT) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<Value>(input) else {
        return false;
    };
    let parts: Vec<&str> = endpoint.split('/').collect();
    match parts.as_slice() {
        ["repos", o, r, "pulls", n, "reviews"] => valid_name(o) && valid_name(r) && positive(n).is_some() && review_input(&v),
        ["repos", o, r, "pulls", n, "comments", id, "replies"] => {
            valid_name(o)
                && valid_name(r)
                && positive(n).is_some()
                && positive(id).is_some()
                && v.as_object().is_some_and(|m| m.len() == 1 && m.get("body").is_some_and(Value::is_string))
        }
        _ => false,
    }
}

/// Seules les commandes décrites en tête de module passent, quel que soit le lanceur.
pub fn allowed(tools: &ForgeTools, request: &ExecRequest) -> Result<(), String> {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let ok = request.program == tools.gh
        && match args.as_slice() {
            ["api", "--method", "GET", "--hostname", host, "--include", endpoint] => {
                *host == FORGE_HOST && request.stdin.is_none() && get_endpoint(endpoint)
            }
            ["api", "--method", "POST", "--hostname", host, "--include", endpoint, "--input", "-"] => {
                *host == FORGE_HOST && post_allowed(endpoint, request.stdin.as_ref())
            }
            ["api", "graphql", "--hostname", host, "--include", "-f", query, "-f", id] => {
                let query = query.strip_prefix("query=");
                *host == FORGE_HOST
                    && request.stdin.is_none()
                    && matches!(query, Some(q) if q == THREAD_QUERY || q == RESOLVE_MUTATION || q == REOPEN_MUTATION)
                    && id.strip_prefix("id=").is_some_and(valid_node_id)
            }
            _ => false,
        };
    if ok {
        Ok(())
    } else {
        Err(tr(
            "Refused: only the planned public review commands may run",
            "Refusé : seules les commandes prévues de la revue publique peuvent partir",
        )
        .into())
    }
}

// ---------- transport ----------

/// Les doubles de recette demandés.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecetteVariant {
    /// Un autre compte, autorisé, relit la PR.
    OtherAccount,
    /// Le compte relit sa propre PR.
    Author,
}

/// Les doubles de recette exigent la feature `automation`, le harness simulé et la variable
/// dédiée ; aucune autre combinaison ne les sélectionne.
pub fn recette_allowed(automation: bool, harness: Option<&str>, variable: Option<&str>) -> Option<RecetteVariant> {
    if !automation || harness != Some("mock") {
        return None;
    }
    match variable {
        Some("recette") => Some(RecetteVariant::OtherAccount),
        Some("recette-auteur") => Some(RecetteVariant::Author),
        _ => None,
    }
}

#[cfg(feature = "automation")]
static RECETTE: LazyLock<Mutex<Option<(RecetteVariant, &'static double::FakeForge)>>> = LazyLock::new(|| Mutex::new(None));

/// Où partent les commandes d'US16, et si les mutations sont permises.
pub struct PublicForge<'a> {
    runner: &'a dyn ForgeRunner,
    tools: ForgeTools,
    writes: Result<(), String>,
    /// Les mutations refusées par défaut peuvent partir par [`journal::execute_consented`].
    consent_unlocks: bool,
    recette: bool,
    flights: Flights,
}

/// La lecture des discussions US13 et les écritures US16 partagent le même état de test.
#[cfg(feature = "automation")]
pub(super) fn recette_thread_resolved(thread_id: &str) -> Option<bool> {
    let slot = RECETTE.lock().unwrap_or_else(|p| p.into_inner());
    let (_, forge) = (*slot)?;
    let world = forge.world();
    world.threads.iter().find(|t| t.id == thread_id).map(|t| t.resolved)
}

/// Les lectures et mutations reçues par la forge de recette, pour les preuves (aucun texte).
#[cfg(feature = "automation")]
pub fn recette_counts() -> Option<(u32, Vec<String>)> {
    let slot = RECETTE.lock().unwrap_or_else(|p| p.into_inner());
    slot.map(|(_, forge)| {
        let w = forge.world();
        (w.reads, w.mutations.clone())
    })
}

impl PublicForge<'static> {
    /// La machine : lectures par `gh`. Les mutations sont refusées par [`execute`] ; elles ne
    /// partent que par [`journal::execute_consented`], avec un accord exact sur l'aperçu et le
    /// journal du profil. GitHub ne garantit ni que la tête consentie est encore celle de la PR
    /// au moment de l'effet, ni un effet unique en cas de réponse perdue.
    pub fn production() -> Self {
        Self {
            runner: &LocalForge,
            tools: ForgeTools::default(),
            writes: Err(production_refusal()),
            consent_unlocks: true,
            recette: false,
            flights: IN_FLIGHT.clone(),
        }
    }

    /// La forge factice de recette, si elle est permise ([`recette_allowed`]).
    pub fn recette() -> Option<Self> {
        let variant = recette_allowed(
            cfg!(feature = "automation"),
            std::env::var("INSER_HARNESS").ok().as_deref(),
            std::env::var(RECETTE_ENV).ok().as_deref(),
        )?;
        #[cfg(feature = "automation")]
        {
            let mut slot = RECETTE.lock().unwrap_or_else(|p| p.into_inner());
            let forge = match *slot {
                Some((v, forge)) if v == variant => forge,
                _ => {
                    let world = double::World::recette(variant == RecetteVariant::Author);
                    let mut world = world;
                    // Recette : la première revue et la première résolution perdent leur accusé.
                    world.cut_review.push_back(double::Cut::LoseAck);
                    world.cut_resolve.push_back(double::Cut::LoseAck);
                    let forge: &'static double::FakeForge = Box::leak(Box::new(double::FakeForge::new(world)));
                    *slot = Some((variant, forge));
                    forge
                }
            };
            Some(Self {
                runner: forge,
                tools: ForgeTools { gh: "inser-test:gh-review".into(), git: "inser-test:git".into(), glab: Default::default() },
                writes: Ok(()),
                consent_unlocks: false,
                recette: true,
                flights: IN_FLIGHT.clone(),
            })
        }
        #[cfg(not(feature = "automation"))]
        {
            let _ = variant;
            None
        }
    }

    /// La recette si elle est permise, sinon la machine.
    pub fn select() -> Self {
        Self::recette().unwrap_or_else(Self::production)
    }
}

impl<'a> PublicForge<'a> {
    /// Une forge injectée (tests, recette) ; jamais disponible dans l'application livrée.
    #[cfg(any(test, feature = "automation"))]
    pub fn injected(runner: &'a dyn ForgeRunner, tools: ForgeTools) -> Self {
        Self { runner, tools, writes: Ok(()), consent_unlocks: false, recette: false, flights: Flights::default() }
    }

    /// Le transport de production avec un lanceur injecté : mêmes refus, aucune commande réelle.
    #[cfg(test)]
    pub fn production_injected(runner: &'a dyn ForgeRunner, tools: ForgeTools) -> Self {
        Self { runner, tools, writes: Err(production_refusal()), consent_unlocks: true, recette: false, flights: Flights::default() }
    }

    /// Réserve la PR et le compte pour une action ; `None` : une autre est en cours.
    pub fn take_flight(&self, key: &str) -> Option<Flight> {
        Flight::take(&self.flights, key)
    }

    /// Les mêmes lectures, mutations refusées pour ce motif, même avec un accord.
    pub fn without_writes(mut self, reason: String) -> Self {
        self.writes = Err(reason);
        self.consent_unlocks = false;
        self
    }

    /// Les mutations sans accord ([`execute`]) ; en production : toujours refusées, avec le motif.
    pub fn can_write(&self) -> Result<(), String> {
        self.writes.clone()
    }

    /// Les mutations peuvent partir par [`journal::execute_consented`] (accord exact et journal
    /// du profil exigés, puis toutes les vérifications de la forge).
    pub fn writes_with_consent(&self) -> bool {
        self.writes.is_ok() || self.consent_unlocks
    }

    /// Le motif de refus d'une action consentie, avant toute commande.
    fn consented_gate(&self) -> Result<(), String> {
        match &self.writes {
            Ok(()) => Ok(()),
            Err(_) if self.consent_unlocks => Ok(()),
            Err(reason) => Err(reason.clone()),
        }
    }

    pub fn is_recette(&self) -> bool {
        self.recette
    }
}

fn production_refusal() -> String {
    tr(
        "publishing to GitHub needs your explicit agreement on the preview and this profile’s local journal",
        "publier sur GitHub exige ton accord explicite sur l’aperçu et le journal local de ce profil",
    )
    .into()
}

// ---------- sérialisation ----------

/// Les actions en cours, par PR et compte.
type Flights = Arc<Mutex<HashSet<String>>>;

/// Le registre partagé par la machine et la recette, pour tout le processus.
static IN_FLIGHT: LazyLock<Flights> = LazyLock::new(Flights::default);

/// Une action publique en cours pour une PR et un compte ; libérée à la fin.
pub struct Flight {
    key: String,
    set: Flights,
}

impl Flight {
    fn take(set: &Flights, key: &str) -> Option<Self> {
        let mut guard = set.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(key.to_string()).then(|| Self { key: key.to_string(), set: set.clone() })
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.set.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.key);
    }
}

// ---------- journal ----------

/// Les intentions d'un profil, gardées entre deux lancements.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    pub version: u32,
    pub intents: Vec<Intent>,
    /// Les intentions arrêtées avant tout envoi : leur texte est à rendre au brouillon. Dit à la lecture, jamais écrit.
    #[serde(skip)]
    pub unsent: Vec<String>,
}

impl Ledger {
    pub fn after_restart(&mut self) {
        self.intents.iter_mut().for_each(Intent::after_restart);
    }

    /// Les identités distantes revendiquées par les autres intentions.
    pub fn claimed(&self, except: &str) -> HashSet<String> {
        self.intents.iter().filter(|i| i.id != except).flat_map(Intent::claims).collect()
    }
}

/// Lit le journal ; absent : vide ; illisible : une erreur, le fichier reste tel quel.
pub fn load_ledger(path: &Path) -> Result<Ledger, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let ledger: Ledger = serde_json::from_slice(&bytes).map_err(|e| tr_format!(
                "Unreadable public review journal ({e})",
                "Journal des revues publiques illisible ({e})"
            ))?;
            if ledger.version > LEDGER_VERSION {
                return Err(tr("Public review journal from a newer version", "Journal des revues publiques d’une version plus récente").into());
            }
            Ok(ledger)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ledger::default()),
        Err(e) => Err(e.to_string()),
    }
}

/// Écrit le journal par remplacement atomique.
pub fn save_ledger(path: &Path, ledger: &Ledger) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(ledger).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

// ---------- exécution ----------

/// Lance une action confirmée : relire et vérifier, enregistrer « en cours » (`persist`), envoyer
/// une seule fois, puis relire pour rapprocher l'effet. `Err` : rien n'est lancé et l'intention
/// n'a pas changé (déjà envoyée, ou une autre action de la PR est en cours).
pub async fn execute<F: FnMut(&Intent) + Send>(
    forge: &PublicForge<'_>,
    intent: &mut Intent,
    current: &Current,
    claimed: &HashSet<String>,
    now_ms: i64,
    mut persist: F,
) -> Result<(), Refusal> {
    if intent.state != IntentState::Prepared {
        return Err(Refusal::AlreadySent);
    }
    let scope = intent.action.scope().clone();
    let refuse = |intent: &mut Intent, refusals: Vec<Refusal>, notes: Vec<(String, Refusal)>| {
        intent.state = IntentState::Refused { refusals, notes };
    };
    if scope.session != current.session || scope.profile != current.profile {
        refuse(intent, vec![Refusal::ScopeMismatch], vec![]);
        return Ok(());
    }
    if !scope.pr.is_valid() {
        refuse(intent, vec![Refusal::HostUnsupported], vec![]);
        return Ok(());
    }
    if let Err(reason) = forge.can_write() {
        refuse(intent, vec![Refusal::TransportRefused(reason)], vec![]);
        return Ok(());
    }
    let Some(_flight) = forge.take_flight(&scope.key()) else {
        return Err(Refusal::Busy);
    };
    let client = Client { forge };
    // Relire et vérifier juste avant l'effet.
    match verify(&client, &intent.action).await {
        Ok(baseline) => intent.baseline = baseline,
        Err((refusals, notes)) => {
            refuse(intent, refusals, notes);
            return Ok(());
        }
    }
    // L'intention est enregistrée « en cours » avant la commande : une relance la relira.
    intent.state = IntentState::Sending;
    persist(intent);
    let action = intent.action.clone();
    let sent = send(&client, &action, &mut |id| {
        intent.drafts.push(id);
        persist(intent);
        Ok(())
    }).await;
    let found = reconcile(&client, intent, claimed, now_ms).await;
    intent.state = settle(sent, found);
    persist(intent);
    Ok(())
}

/// Relit la forge juste avant l'effet : `Ok` donne les identités distantes déjà présentes
/// (jamais prises pour notre effet), `Err` les motifs bloquants et ceux de chaque note.
async fn verify(client: &Client<'_, '_>, action: &PublicAction) -> Result<Vec<String>, (Vec<Refusal>, Vec<(String, Refusal)>)> {
    if action.scope().pr.kind() == ForgeKind::GitLab {
        return gitlab::verify(client.forge, action).await;
    }
    match action {
        PublicAction::Review(preview) => {
            let seen = observe_review(client, preview).await;
            let check = check_review(preview, &seen);
            if !check.ok() {
                return Err((check.blocking, check.notes));
            }
            Ok(seen.reviews.unwrap_or_default())
        }
        action => {
            let thread_id = action.thread_id().unwrap_or_default().to_string();
            let seen = observe_thread(client, &thread_id).await;
            let refusals = check_thread(action, seen.as_ref());
            if !refusals.is_empty() {
                return Err((refusals, vec![]));
            }
            Ok(seen.map(|s| s.comments.iter().map(|c| c.id.to_string()).collect()).unwrap_or_default())
        }
    }
}

/// Relit la forge pour une intention « en cours » ou « À vérifier » ; aucune mutation, sauf sur GitLab la
/// publication des brouillons créés par cette revue ([`Intent::drafts`]).
pub async fn recheck(forge: &PublicForge<'_>, intent: &mut Intent, claimed: &HashSet<String>, now_ms: i64) {
    if !intent.blocks_resend() {
        return;
    }
    let Some(_flight) = forge.take_flight(&intent.action.scope().key()) else {
        return;
    };
    let client = Client { forge };
    intent.state = rechecked(&client, intent, claimed, now_ms).await;
}

/// L'état d'une intention incertaine après une lecture de contrôle.
async fn rechecked(client: &Client<'_, '_>, intent: &Intent, claimed: &HashSet<String>, now_ms: i64) -> IntentState {
    let absent = match &intent.state {
        IntentState::Unknown { absent_reads, .. } => *absent_reads,
        _ => 0,
    };
    match reconcile(client, intent, claimed, now_ms).await {
        Found::Confirmed(receipt) => IntentState::Confirmed { receipt },
        Found::Partial(receipt, missing) => IntentState::Partial { receipt, missing },
        Found::Absent => IntentState::Unknown { reason: unverified(), absent_reads: absent + 1 },
        Found::Unknown(reason) => IntentState::Unknown { reason, absent_reads: absent },
    }
}

fn unverified() -> String {
    tr(
        "The result could not be confirmed: check on GitHub before doing anything else",
        "Le résultat n’a pas pu être confirmé : vérifie sur GitHub avant toute autre action",
    )
    .into()
}

/// Ce qu'a donné l'envoi.
#[derive(Debug)]
// `NotSent` reprend tel quel `Answer::NotSent`, qu'il traduit : le même nom des deux côtés se lit mieux.
#[allow(clippy::enum_variant_names)]
enum Sent {
    Acked,
    /// La forge a refusé : en principe sans effet, la lecture de contrôle le confirme.
    Rejected(String),
    /// Aucune réponse sûre : l'effet a pu avoir lieu.
    Lost,
    /// La commande n'est pas partie.
    NotSent(String),
}

/// Ce que la lecture de contrôle a retrouvé.
#[derive(Debug)]
enum Found {
    Confirmed(Receipt),
    Partial(Receipt, Vec<String>),
    Absent,
    Unknown(String),
}

fn settle(sent: Sent, found: Found) -> IntentState {
    match (sent, found) {
        (_, Found::Confirmed(receipt)) => IntentState::Confirmed { receipt },
        (_, Found::Partial(receipt, missing)) => IntentState::Partial { receipt, missing },
        (Sent::Rejected(reason) | Sent::NotSent(reason), Found::Absent) => IntentState::Failed { reason },
        (Sent::Acked, Found::Absent) => IntentState::Unknown {
            reason: tr(
                "GitHub acknowledged the action but it could not be read back",
                "GitHub a accusé réception mais l’action n’a pas pu être relue",
            )
            .into(),
            absent_reads: 1,
        },
        (Sent::Lost, Found::Absent) => IntentState::Unknown { reason: unverified(), absent_reads: 1 },
        (_, Found::Unknown(reason)) => IntentState::Unknown { reason, absent_reads: 0 },
    }
}

// ---------- client borné ----------

/// Pourquoi une lecture n'a rien donné. Aucune sortie brute n'est gardée.
type ReadError = String;

struct Client<'a, 'f> {
    forge: &'a PublicForge<'f>,
}

/// La réponse d'une commande, sans sortie brute.
enum Answer {
    Ok(Value),
    Status(u16),
    Lost,
    NotSent(String),
}

impl Client<'_, '_> {
    async fn run(&self, args: Vec<String>, stdin: Option<Vec<u8>>) -> Answer {
        let mut request = ExecRequest::new(self.forge.tools.gh.clone(), std::env::temp_dir()).args(args);
        request.stdin = stdin;
        request.env = vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
        ];
        request.timeout = Some(DEADLINE);
        // Le contrôle reste actif quel que soit le lanceur.
        if let Err(e) = allowed(&self.forge.tools, &request) {
            return Answer::NotSent(e);
        }
        let out: ExecOutput = match self.forge.runner.exec(&request).await {
            Ok(out) => out,
            Err(BackendError::ProgramNotFound(_)) => {
                return Answer::NotSent(tr("gh not found", "gh introuvable").into());
            }
            Err(_) => return Answer::NotSent(tr("The command could not start", "La commande n’a pas pu démarrer").into()),
        };
        if out.timed_out || out.cancelled || out.stdout.len() > MAX_OUTPUT {
            return Answer::Lost;
        }
        let reply = Reply::parse(&out.stdout);
        match reply.status {
            Some(code) if (200..300).contains(&code) => match serde_json::from_slice(&reply.body) {
                Ok(v) => Answer::Ok(v),
                Err(_) => Answer::Lost,
            },
            Some(code) if (400..500).contains(&code) => Answer::Status(code),
            Some(_) => Answer::Lost,
            None if out.success() => serde_json::from_slice(&reply.body).map_or(Answer::Lost, Answer::Ok),
            None => Answer::Lost,
        }
    }

    async fn get(&self, endpoint: &str) -> Result<Value, ReadError> {
        let args = ["api", "--method", "GET", "--hostname", FORGE_HOST, "--include", endpoint].map(String::from).to_vec();
        match self.run(args, None).await {
            Answer::Ok(v) => Ok(v),
            Answer::Status(401 | 403 | 404) => Err(tr("GitHub refused this read", "GitHub refuse cette lecture").into()),
            Answer::Status(429) => Err(tr("GitHub read limit reached", "Limite de lecture GitHub atteinte").into()),
            Answer::Status(code) => Err(tr_format!("GitHub answered {code}", "GitHub a répondu {code}")),
            Answer::Lost => Err(tr("GitHub did not answer", "GitHub n’a pas répondu").into()),
            Answer::NotSent(e) => Err(e),
        }
    }

    async fn graphql(&self, query: &str, id: &str) -> Answer {
        let args = vec![
            "api".into(),
            "graphql".into(),
            "--hostname".into(),
            FORGE_HOST.into(),
            "--include".into(),
            "-f".into(),
            format!("query={query}"),
            "-f".into(),
            format!("id={id}"),
        ];
        self.run(args, None).await
    }

    /// Une liste paginée lue en entier, sinon `None`.
    async fn pages(&self, base: &str, max_pages: u32) -> Option<Vec<Value>> {
        self.pages_until(&format!("{base}?"), max_pages, |_| false).await.filter(|(_, whole)| *whole).map(|(list, _)| list)
    }

    /// Les pages d'une liste jusqu'à `enough`, sa fin ou la limite ; `true` : lue jusqu'à sa fin. `None` : une page
    /// manque.
    async fn pages_until(&self, base: &str, max_pages: u32, enough: impl Fn(&[Value]) -> bool) -> Option<(Vec<Value>, bool)> {
        let mut out = Vec::new();
        for page in 1..=max_pages {
            let Ok(Value::Array(list)) = self.get(&format!("{base}per_page={PAGE_SIZE}&page={page}")).await else {
                return None;
            };
            let n = list.len();
            if n > PAGE_SIZE as usize {
                return None;
            }
            out.extend(list);
            if n < PAGE_SIZE as usize {
                return Some((out, true));
            }
            if enough(&out) {
                break;
            }
        }
        Some((out, false))
    }
}

fn login_of(v: &Value) -> Option<String> {
    v["login"].as_str().filter(|l| valid_login(l)).map(str::to_string)
}

/// Les corps sont comparés tels que GitHub les rend : fins de ligne ramenées à `\n`.
fn same_text(a: &str, b: &str) -> bool {
    a.replace("\r\n", "\n").trim_end() == b.replace("\r\n", "\n").trim_end()
}

// ---------- relectures ----------

async fn observe_review(client: &Client<'_, '_>, preview: &ReviewPreview) -> Seen {
    let scope = &preview.scope;
    let base = format!("repos/{}/{}", scope.pr.owner, scope.pr.repo);
    let pull = format!("{base}/pulls/{}", scope.pr.number);
    let mut seen = Seen::default();
    match client.get("user").await {
        Ok(v) => seen.account = login_of(&v),
        Err(e) => {
            seen.failure = Some(e);
            return seen;
        }
    }
    if !seen.account.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&scope.account)) {
        return seen;
    }
    seen.permissions = client.get(&base).await.ok().and_then(|v| {
        let p = v.get("permissions")?;
        let flag = |k: &str| p.get(k).and_then(Value::as_bool);
        Some(Permissions {
            admin: flag("admin")?,
            maintain: flag("maintain").unwrap_or(false),
            push: flag("push")?,
            triage: flag("triage").unwrap_or(false),
            pull: flag("pull")?,
        })
    });
    match client.get(&pull).await {
        Ok(v) => {
            seen.pr = (|| {
                Some(PrState {
                    owner: v["base"]["repo"]["owner"]["login"].as_str()?.into(),
                    repo: v["base"]["repo"]["name"].as_str()?.into(),
                    number: v["number"].as_u64()?,
                    open: v["state"].as_str()? == "open",
                    head_sha: v["head"]["sha"].as_str().filter(|s| full_sha(s))?.to_ascii_lowercase(),
                    base_ref: v["base"]["ref"].as_str()?.into(),
                    author: login_of(&v["user"]),
                })
            })();
        }
        Err(e) => {
            seen.failure = Some(e);
            return seen;
        }
    }
    if !preview.notes.is_empty() {
        seen.diff = client.pages(&format!("{pull}/files"), MAX_FILE_PAGES).await.and_then(|files| {
            let mut out = Vec::new();
            for f in files {
                out.push((f["filename"].as_str()?.to_string(), f["patch"].as_str().map(str::to_string)));
            }
            Some(DiffMap::from_files(out))
        });
    }
    seen.reviews = client
        .pages(&format!("{pull}/reviews"), MAX_REVIEW_PAGES)
        .await
        .and_then(|list| list.iter().map(|r| r["id"].as_u64().map(|id| id.to_string())).collect());
    // Le compte ne doit pas avoir changé pendant la relecture.
    match client.get("user").await {
        Ok(v) if login_of(&v) == seen.account => {}
        Ok(_) => seen.account = None,
        Err(e) => seen.failure = Some(e),
    }
    seen
}

async fn observe_thread(client: &Client<'_, '_>, thread_id: &str) -> Result<ThreadSeen, Refusal> {
    if !valid_node_id(thread_id) {
        return Err(Refusal::ThreadNotFound);
    }
    let v = match client.graphql(THREAD_QUERY, thread_id).await {
        Answer::Ok(v) => v,
        Answer::Status(code) => return Err(Refusal::ReadFailed(tr_format!("GitHub answered {code}", "GitHub a répondu {code}"))),
        Answer::Lost => return Err(Refusal::ReadFailed(tr("GitHub did not answer", "GitHub n’a pas répondu").into())),
        Answer::NotSent(e) => return Err(Refusal::ReadFailed(e)),
    };
    if v.get("errors").is_some_and(|e| !e.is_null()) {
        return Err(Refusal::ReadFailed(tr("GitHub returned an error", "GitHub a renvoyé une erreur").into()));
    }
    let node = &v["data"]["node"];
    if node.is_null() {
        return Err(Refusal::ThreadNotFound);
    }
    let parse = || -> Option<ThreadSeen> {
        let comments = node["comments"]["nodes"]
            .as_array()?
            .iter()
            .map(|c| {
                Some(SeenComment {
                    id: c["fullDatabaseId"].as_u64().or_else(|| c["fullDatabaseId"].as_str()?.parse().ok())?,
                    author: login_of(&c["author"]),
                    body: c["body"].as_str().unwrap_or_default().to_string(),
                    url: c["url"].as_str().unwrap_or_default().to_string(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let first = &node["first"]["nodes"][0]["fullDatabaseId"];
        Some(ThreadSeen {
            viewer: login_of(&v["data"]["viewer"]),
            id: node["id"].as_str()?.into(),
            repo: node["pullRequest"]["repository"]["nameWithOwner"].as_str()?.into(),
            number: node["pullRequest"]["number"].as_u64()?,
            head_sha: node["pullRequest"]["headRefOid"].as_str().filter(|s| full_sha(s))?.to_ascii_lowercase(),
            resolved: node["isResolved"].as_bool()?,
            outdated: node["isOutdated"].as_bool()?,
            can_resolve: node["viewerCanResolve"].as_bool()?,
            can_unresolve: node["viewerCanUnresolve"].as_bool()?,
            can_reply: node["viewerCanReply"].as_bool()?,
            first_comment: first.as_u64().or_else(|| first.as_str()?.parse().ok()),
            comments,
            total: u32::try_from(node["comments"]["totalCount"].as_u64()?).ok()?,
        })
    };
    parse().ok_or_else(|| Refusal::ReadFailed(tr("gh: unexpected response", "gh : réponse inattendue").into()))
}

// ---------- envoi ----------

fn review_payload(preview: &ReviewPreview) -> Value {
    let notes: Vec<Value> = preview
        .notes
        .iter()
        .map(|n| {
            let mut v = json!({"path": n.anchor.path, "body": n.body, "line": n.anchor.line, "side": n.anchor.side.api()});
            if let Some(start) = n.anchor.start_line {
                v["start_line"] = json!(start);
                v["start_side"] = json!(n.anchor.side.api());
            }
            v
        })
        .collect();
    json!({"commit_id": preview.scope.head_sha, "event": preview.event.api(), "body": preview.body, "comments": notes})
}

/// Garde l'identifiant d'un brouillon de GitLab dès sa création. `Err` : il n'est pas gardé, rien ne doit être publié.
type Keep<'k> = &'k mut (dyn FnMut(u64) -> Result<(), Refusal> + Send);

/// Envoie l'action une seule fois.
async fn send(client: &Client<'_, '_>, action: &PublicAction, keep: Keep<'_>) -> Sent {
    let scope = action.scope();
    if scope.pr.kind() == ForgeKind::GitLab {
        return gitlab::send(client.forge, action, keep).await;
    }
    let pull = format!("repos/{}/{}/pulls/{}", scope.pr.owner, scope.pr.repo, scope.pr.number);
    let post = |endpoint: String| ["api", "--method", "POST", "--hostname", FORGE_HOST, "--include"].iter().map(|s| s.to_string()).chain([endpoint, "--input".into(), "-".into()]).collect::<Vec<String>>();
    let answer = match action {
        PublicAction::Review(preview) => client.run(post(format!("{pull}/reviews")), Some(review_payload(preview).to_string().into_bytes())).await,
        PublicAction::Reply { comment_id, body, .. } => {
            client.run(post(format!("{pull}/comments/{comment_id}/replies")), Some(json!({"body": body}).to_string().into_bytes())).await
        }
        PublicAction::Resolve { thread_id, .. } => client.graphql(RESOLVE_MUTATION, thread_id).await,
        PublicAction::Reopen { thread_id, .. } => client.graphql(REOPEN_MUTATION, thread_id).await,
    };
    match answer {
        Answer::Ok(v) if v.get("errors").is_some_and(|e| !e.is_null()) => {
            Sent::Rejected(tr("GitHub refused the action", "GitHub a refusé l’action").into())
        }
        Answer::Ok(_) => Sent::Acked,
        Answer::Status(code) => Sent::Rejected(tr_format!("GitHub refused the action ({code})", "GitHub a refusé l’action ({code})")),
        Answer::Lost => Sent::Lost,
        Answer::NotSent(e) => Sent::NotSent(e),
    }
}

// ---------- lecture de contrôle ----------

async fn reconcile(client: &Client<'_, '_>, intent: &Intent, claimed: &HashSet<String>, now_ms: i64) -> Found {
    let excluded: HashSet<&str> = intent.baseline.iter().map(String::as_str).chain(claimed.iter().map(String::as_str)).collect();
    if intent.action.scope().pr.kind() == ForgeKind::GitLab {
        return gitlab::reconcile(client.forge, intent, &excluded, now_ms).await;
    }
    match &intent.action {
        PublicAction::Review(preview) => reconcile_review(client, preview, &excluded, now_ms).await,
        action => reconcile_thread(client, action, &excluded, now_ms).await,
    }
}

async fn reconcile_review(client: &Client<'_, '_>, preview: &ReviewPreview, excluded: &HashSet<&str>, now_ms: i64) -> Found {
    let scope = &preview.scope;
    let pull = format!("repos/{}/{}/pulls/{}", scope.pr.owner, scope.pr.repo, scope.pr.number);
    match client.get("user").await {
        Ok(v) if login_of(&v).is_some_and(|a| a.eq_ignore_ascii_case(&scope.account)) => {}
        Ok(_) => return Found::Unknown(Refusal::AccountChanged.text()),
        Err(e) => return Found::Unknown(e),
    }
    let Some(reviews) = client.pages(&format!("{pull}/reviews"), MAX_REVIEW_PAGES).await else {
        return Found::Unknown(Refusal::ReviewsIncomplete.text());
    };
    let ours: Vec<&Value> = reviews
        .iter()
        .filter(|r| {
            r["id"].as_u64().is_some_and(|id| !excluded.contains(id.to_string().as_str()))
                && login_of(&r["user"]).is_some_and(|a| a.eq_ignore_ascii_case(&scope.account))
                && r["commit_id"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(&scope.head_sha))
                && r["body"].as_str().is_some_and(|b| same_text(b, &preview.body))
                && matches!(r["state"].as_str(), Some(s) if s == preview.event.state() || s == "PENDING")
        })
        .collect();
    let review = match ours.as_slice() {
        [] => return Found::Absent,
        [one] => *one,
        _ => {
            return Found::Unknown(tr(
                "Several matching reviews were found on GitHub",
                "Plusieurs revues correspondantes existent sur GitHub",
            )
            .into())
        }
    };
    let Some(id) = review["id"].as_u64() else {
        return Found::Unknown(unverified());
    };
    let url = review["html_url"].as_str().filter(|u| u.starts_with(&scope.pr.url())).map_or_else(|| scope.pr.url(), str::to_string);
    if review["state"].as_str() == Some("PENDING") {
        return Found::Unknown(tr(
            "The review is still pending on GitHub: finish or delete it there",
            "La revue est encore en attente sur GitHub : termine-la ou supprime-la là-bas",
        )
        .into());
    }
    // La revue dit combien de commentaires elle contient, sans ligne ni côté.
    let held = client.pages(&format!("{pull}/reviews/{id}/comments"), MAX_REVIEW_PAGES).await;
    let Some(held) = held.and_then(|list| list.iter().map(|c| c["id"].as_u64()).collect::<Option<HashSet<u64>>>()) else {
        return Found::Unknown(unverified());
    };
    let unexpected = || Found::Unknown(tr(
        "The published review contains comments that were not in the preview",
        "La revue publiée contient des commentaires absents de l’aperçu",
    )
    .into());
    if held.len() > preview.notes.len() {
        return unexpected();
    }
    // Le reste se lit sur la PR, où chaque commentaire nomme sa revue. Tous retrouvés, inutile d'aller plus loin ;
    // dite absente, une note se réécrit : la liste doit alors être lue jusqu'à sa fin.
    let ours = |c: &&Value| c["pull_request_review_id"].as_u64() == Some(id);
    let listed = |all: &[Value]| all.iter().filter(ours).filter_map(|c| c["id"].as_u64()).collect::<HashSet<u64>>();
    let all_there = held.len() == preview.notes.len();
    let read = if preview.notes.is_empty() {
        Some((Vec::new(), true))
    } else {
        client.pages_until(&format!("{pull}/comments?{NEWEST}"), MAX_COMMENT_PAGES, |all| all_there && listed(all).is_superset(&held)).await
    };
    let Some((all, _)) = read.filter(|(all, whole)| (*whole || all_there) && listed(all) == held) else {
        return Found::Unknown(unverified());
    };
    let comments: Vec<&Value> = all.iter().filter(ours).collect();
    let mut used = HashSet::new();
    let mut notes = Vec::new();
    let mut missing = Vec::new();
    for n in &preview.notes {
        let found = comments.iter().find(|c| {
            let cid = c["id"].as_u64();
            cid.is_some_and(|cid| !used.contains(&cid))
                && c["path"].as_str() == Some(n.anchor.path.as_str())
                // Les lignes du commit relu : `line` suit les push suivants, puis disparaît.
                && c["original_line"].as_u64() == Some(u64::from(n.anchor.line))
                && c["side"].as_str() == Some(n.anchor.side.api())
                && c["original_start_line"].as_u64() == n.anchor.start_line.map(u64::from)
                && c["body"].as_str().is_some_and(|b| same_text(b, &n.body))
        });
        match found.and_then(|c| c["id"].as_u64()) {
            Some(cid) => {
                used.insert(cid);
                notes.push((n.id.clone(), cid));
            }
            None => missing.push(n.id.clone()),
        }
    }
    if comments.len() > used.len() {
        return unexpected();
    }
    let receipt = Receipt { remote_id: id.to_string(), url, notes, at_ms: now_ms };
    if missing.is_empty() {
        Found::Confirmed(receipt)
    } else {
        Found::Partial(receipt, missing)
    }
}

async fn reconcile_thread(client: &Client<'_, '_>, action: &PublicAction, excluded: &HashSet<&str>, now_ms: i64) -> Found {
    let seen = observe_thread(client, action.thread_id().unwrap_or_default()).await;
    found_in_thread(action, seen, excluded, now_ms)
}

/// L'effet d'une action de fil, dans ce qui vient d'être relu.
fn found_in_thread(action: &PublicAction, seen: Result<ThreadSeen, Refusal>, excluded: &HashSet<&str>, now_ms: i64) -> Found {
    let scope = action.scope();
    let thread_id = action.thread_id().unwrap_or_default();
    let seen = match seen {
        Ok(seen) => seen,
        Err(r) => return Found::Unknown(r.text()),
    };
    if !seen.viewer.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(&scope.account)) {
        return Found::Unknown(Refusal::AccountChanged.text());
    }
    if seen.id != thread_id || !seen.repo.eq_ignore_ascii_case(&format!("{}/{}", scope.pr.owner, scope.pr.repo)) || seen.number != scope.pr.number {
        return Found::Unknown(Refusal::ThreadMismatch.text());
    }
    let thread_receipt = || Receipt { remote_id: seen.id.clone(), url: scope.pr.url(), notes: vec![], at_ms: now_ms };
    match action {
        PublicAction::Reply { body, .. } => {
            let ours: Vec<&SeenComment> = seen
                .comments
                .iter()
                .filter(|c| {
                    !excluded.contains(c.id.to_string().as_str())
                        && c.author.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&scope.account))
                        && same_text(&c.body, body)
                })
                .collect();
            match ours.as_slice() {
                [one] => Found::Confirmed(Receipt {
                    remote_id: one.id.to_string(),
                    url: Some(one.url.clone()).filter(|u| u.starts_with(&scope.pr.url())).unwrap_or_else(|| scope.pr.url()),
                    notes: vec![],
                    at_ms: now_ms,
                }),
                [] if seen.total as usize <= seen.comments.len() => Found::Absent,
                [] => Found::Unknown(unverified()),
                _ => Found::Unknown(tr(
                    "Several matching replies were found on GitHub",
                    "Plusieurs réponses correspondantes existent sur GitHub",
                )
                .into()),
            }
        }
        PublicAction::Resolve { .. } if seen.resolved => Found::Confirmed(thread_receipt()),
        PublicAction::Reopen { .. } if !seen.resolved => Found::Confirmed(thread_receipt()),
        _ => Found::Absent,
    }
}
