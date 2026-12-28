//! US30 · Lancer une consigne sur plusieurs moteurs (T150). Pur.
//!
//! Un groupe local fige une révision, l'empreinte de la consigne et des pièces, puis deux à
//! quatre variantes ordonnées. Chaque variante garde ses tentatives ; une tentative possède une
//! identité stable, une copie à elle et, une fois admise, un identifiant de tâche. Le groupe est
//! écrit avant tout lancement ; chaque transition est idempotente pour qu'un double clic, une
//! seconde vue ou une réponse perdue ne relance jamais un essai déjà parti.
//!
//! La base n'est acceptée que si l'hôte l'a prouvée sur la copie **avant** l'admission
//! ([`CopyProof::verified_before_admission`]). Une base constatée après coup est refusée.
//!
//! Interface réservée aux US31 et US32 : [`ComparisonGroup::attempt_refs`] (groupe, variante,
//! tentative, tâche, révision, version, état, lien vers la tentative précédente) et les champs
//! inconnus de l'enveloppe, conservés tels quels à chaque réécriture (`extra`).

use std::collections::BTreeSet;

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::catalog::folder_key;
use crate::compose::excerpts::digest;
use crate::harness::{AttachmentInput, Isolation, PermissionMode};

pub mod host;

/// Au moins deux variantes : une seule n'est pas une comparaison.
pub const MIN_VARIANTS: usize = 2;
/// Autant que de volets (`store::MAX_PANES`).
pub const MAX_VARIANTS: usize = 4;
/// Version de l'enveloppe persistée. Une enveloppe plus récente reste en lecture seule.
pub const GROUP_VERSION: u32 = 1;
/// Plafond d'une consigne (`TurnFields::consigne`) : jamais tronquée en silence.
pub const CONSIGNE_MAX_BYTES: usize = 64 * 1024;

/// Un couple moteur et modèle choisi, avec son compte ou son instance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantChoice {
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

impl VariantChoice {
    fn key(&self) -> (String, String, String, String) {
        let s = |o: &Option<String>| o.clone().unwrap_or_default();
        (self.engine.clone(), s(&self.model), s(&self.account), s(&self.instance))
    }
}

/// Ce que l'hôte et le store disent du moteur d'une variante.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineFacts {
    /// Nom affiché du moteur.
    pub name: String,
    /// Proposé et utilisable par ce profil.
    pub usable: bool,
    /// `None` : l'hôte ne l'a pas dit, jamais lu comme isolé.
    pub isolation: Option<Isolation>,
    /// Le moteur reçoit des pièces jointes.
    pub accepts_pieces: bool,
}

/// La demande telle que l'écran la confirme.
#[derive(Debug, Clone, PartialEq)]
pub struct ComparisonRequest {
    pub repo: Option<String>,
    pub consigne: String,
    pub pieces: Vec<AttachmentInput>,
    pub variants: Vec<VariantChoice>,
    pub mode: PermissionMode,
}

/// Ce que l'hôte lit du projet : révision résolue, branche, changements non inclus.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoState {
    pub revision: Option<String>,
    pub branch: Option<String>,
    /// Chemins modifiés ou non suivis : ils ne seront pas dans les copies.
    pub dirty: Vec<String>,
}

/// Ce que l'hôte garantit sur la base des copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Guarantee {
    /// Copie créée sur la révision demandée et prouvée avant l'admission de la tâche.
    BeforeAdmission,
    /// Aucune garantie : la raison est montrée et rien ne part.
    Absent(String),
}

/// La base figée du groupe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Base {
    pub repo: String,
    pub revision: String,
    #[serde(default)]
    pub branch: Option<String>,
    /// Changements du dossier exclus des copies, triés.
    #[serde(default)]
    pub excluded: Vec<String>,
}

/// Ce qui empêche le départ ; chaque cas demande une décision explicite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    NoGuarantee(String),
    NoProject,
    RepoUnreadable(String),
    NoRevision,
    TooFew(usize),
    TooMany(usize),
    Duplicate(String),
    Unusable(String),
    NotIsolated(String),
    EmptyMessage,
    SessionCommand,
    MessageTooLong(usize),
    /// Pièces refusées par ces variantes : rien n'est retiré à la place de l'utilisateur.
    IncompatiblePieces { pieces: Vec<String>, variants: Vec<String> },
}

pub(crate) fn session_command_refusal() -> &'static str {
    tr(
        "Use this command in an existing session. It cannot be sent to several engines.",
        "Utilise cette commande dans une session existante. Elle ne peut pas être envoyée à plusieurs moteurs.",
    )
}

impl Blocker {
    pub fn text(&self) -> String {
        match self {
            Self::NoGuarantee(why) => why.clone(),
            Self::NoProject => tr(
                "Choose a Git project. A comparison starts every trial from the same commit.",
                "Choisis un projet Git : une comparaison part du même commit pour chaque essai.",
            )
            .into(),
            Self::RepoUnreadable(e) => tr_format!("Couldn't read the project: {e}", "Lecture du projet impossible : {e}"),
            Self::NoRevision => tr(
                "This project has no commit to start from. Make a first commit, then prepare again.",
                "Ce projet n’a aucun commit de départ. Fais un premier commit, puis prépare à nouveau.",
            )
            .into(),
            Self::TooFew(n) => tr_format!(
                "Choose at least {MIN_VARIANTS} engine and model pairs ({n} chosen).",
                "Choisis au moins {MIN_VARIANTS} couples moteur et modèle ({n} choisi(s))."
            ),
            Self::TooMany(n) => tr_format!(
                "Choose at most {MAX_VARIANTS} engine and model pairs, one per pane ({n} chosen).",
                "Choisis au plus {MAX_VARIANTS} couples moteur et modèle, un par volet ({n} choisis)."
            ),
            Self::Duplicate(label) => tr_format!("{label} is chosen twice.", "{label} est choisi deux fois."),
            Self::Unusable(label) => tr_format!(
                "{label} isn't available on this profile. Remove it or choose another engine.",
                "{label} n’est pas disponible sur ce profil. Retire-le ou choisis un autre moteur."
            ),
            Self::NotIsolated(label) => tr_format!(
                "{label} uses its own tools: the harness can't confine its writes to its copy.",
                "{label} utilise ses propres outils : le harness ne peut pas limiter ses écritures à sa copie."
            ),
            Self::EmptyMessage => tr("Write the instruction to send to every trial.", "Écris la consigne à envoyer à chaque essai.").into(),
            Self::SessionCommand => session_command_refusal().into(),
            Self::MessageTooLong(bytes) => tr_format!(
                "The instruction is {bytes} bytes; the limit is {CONSIGNE_MAX_BYTES}. Shorten it: nothing is cut automatically.",
                "La consigne fait {bytes} octets pour une limite de {CONSIGNE_MAX_BYTES}. Raccourcis-la : rien n’est coupé automatiquement."
            ),
            Self::IncompatiblePieces { pieces, variants } => tr_format!(
                "{} can't receive {}. Remove these attachments or these engines yourself.",
                "{} ne peut pas recevoir {}. Retire toi-même ces pièces ou ces moteurs.",
                variants.join(", "),
                pieces.join(", ")
            ),
        }
    }
}

/// Une variante telle que le récapitulatif la montre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownVariant {
    pub choice: VariantChoice,
    pub label: String,
    pub isolation: Option<Isolation>,
}

/// Le récapitulatif à confirmer une seule fois.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preparation {
    /// Identité de cette décision : un double clic retrouve le même groupe.
    pub decision: String,
    pub profile: Option<String>,
    pub base: Option<Base>,
    pub variants: Vec<ShownVariant>,
    pub pieces: Vec<String>,
    pub mode: PermissionMode,
    pub consigne_bytes: usize,
    pub message_digest: String,
    pub pieces_digest: String,
    pub fingerprint: String,
    pub blockers: Vec<Blocker>,
}

impl Preparation {
    pub fn ready(&self) -> bool {
        self.blockers.is_empty() && self.base.is_some()
    }

    pub(crate) fn matches_request(&self, req: &ComparisonRequest) -> bool {
        self.base.as_ref().map(|b| &b.repo) == req.repo.as_ref()
            && self.message_digest == digest(&req.consigne)
            && self.pieces_digest == pieces_digest(&req.pieces)
            && self.mode == req.mode
            && self.variants.iter().map(|v| &v.choice).eq(&req.variants)
    }

    pub fn group_id(&self) -> String {
        group_id_of(&self.decision)
    }
}

pub fn group_id_of(decision: &str) -> String {
    format!("cmp-{decision}")
}

/// Le nom d'une variante : moteur, modèle et compte ou instance.
pub fn variant_label(name: &str, choice: &VariantChoice) -> String {
    let mut out = name.to_string();
    if let Some(model) = choice.model.as_deref().filter(|m| !m.is_empty()) {
        out.push_str(" · ");
        out.push_str(model);
    }
    if let Some(who) = choice.instance.as_deref().or(choice.account.as_deref()).filter(|a| !a.is_empty()) {
        out.push_str(" · ");
        out.push_str(who);
    }
    out
}

fn fingerprint(base: &Option<Base>, message_digest: &str, pieces_digest: &str, variants: &[VariantChoice], mode: PermissionMode) -> String {
    digest(
        &serde_json::json!({
            "base": base,
            "message": message_digest,
            "pieces": pieces_digest,
            "variants": variants,
            "mode": mode,
        })
        .to_string(),
    )
}

fn pieces_digest(pieces: &[AttachmentInput]) -> String {
    let parts: Vec<String> = pieces.iter().map(|p| format!("{}:{}", p.name, digest(&p.content))).collect();
    digest(&parts.join("\n"))
}

/// Prépare le départ : révision, exclusions, pièces, variantes, limites et refus.
pub fn prepare(
    req: &ComparisonRequest,
    facts: impl Fn(&VariantChoice) -> EngineFacts,
    // `None` : non lu (aucune garantie, donc aucun appel).
    repo: Option<Result<RepoState, String>>,
    guarantee: &Guarantee,
    decision: &str,
) -> Preparation {
    let mut blockers = Vec::new();
    if let Guarantee::Absent(why) = guarantee {
        blockers.push(Blocker::NoGuarantee(why.clone()));
    }
    let n = req.variants.len();
    if n < MIN_VARIANTS {
        blockers.push(Blocker::TooFew(n));
    }
    if n > MAX_VARIANTS {
        blockers.push(Blocker::TooMany(n));
    }
    let mut seen = BTreeSet::new();
    let mut variants = Vec::new();
    let mut refusing = Vec::new();
    for choice in &req.variants {
        let f = facts(choice);
        let label = variant_label(&f.name, choice);
        if !seen.insert(choice.key()) {
            blockers.push(Blocker::Duplicate(label.clone()));
        }
        if !f.usable {
            blockers.push(Blocker::Unusable(label.clone()));
        } else if f.isolation != Some(Isolation::Kernel) {
            blockers.push(Blocker::NotIsolated(label.clone()));
        }
        if !f.accepts_pieces {
            refusing.push(label.clone());
        }
        variants.push(ShownVariant { choice: choice.clone(), label, isolation: f.isolation });
    }
    let pieces: Vec<String> = req.pieces.iter().map(|p| p.name.clone()).collect();
    if !pieces.is_empty() && !refusing.is_empty() {
        blockers.push(Blocker::IncompatiblePieces { pieces: pieces.clone(), variants: refusing });
    }
    if crate::compose::mentions::session_command(&req.consigne).is_some() {
        blockers.push(Blocker::SessionCommand);
    }
    if req.consigne.trim().is_empty() && req.pieces.is_empty() {
        blockers.push(Blocker::EmptyMessage);
    }
    if req.consigne.len() > CONSIGNE_MAX_BYTES {
        blockers.push(Blocker::MessageTooLong(req.consigne.len()));
    }
    let base = match (&req.repo, repo) {
        (None, _) => {
            blockers.push(Blocker::NoProject);
            None
        }
        // Sans garantie, le projet n'est pas lu : le refus suffit.
        (Some(_), None) => {
            if *guarantee == Guarantee::BeforeAdmission {
                blockers.push(Blocker::RepoUnreadable(tr("not read", "non lu").into()));
            }
            None
        }
        (Some(_), Some(Err(e))) => {
            blockers.push(Blocker::RepoUnreadable(e));
            None
        }
        (Some(path), Some(Ok(state))) => match state.revision.filter(|r| !r.trim().is_empty()) {
            None => {
                blockers.push(Blocker::NoRevision);
                None
            }
            Some(revision) => {
                let mut excluded = state.dirty;
                excluded.sort();
                excluded.dedup();
                Some(Base { repo: path.clone(), revision, branch: state.branch, excluded })
            }
        },
    };
    let message_digest = digest(&req.consigne);
    let pieces_digest = pieces_digest(&req.pieces);
    let fingerprint = fingerprint(&base, &message_digest, &pieces_digest, &req.variants, req.mode);
    Preparation {
        decision: decision.to_string(),
        profile: None,
        base,
        variants,
        pieces,
        mode: req.mode,
        consigne_bytes: req.consigne.len(),
        message_digest,
        pieces_digest,
        fingerprint,
        blockers,
    }
}

/// Ce qui a changé depuis le récapitulatif confirmé : une nouvelle décision est requise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Divergence {
    Revision { from: Option<String>, to: Option<String> },
    Branch { from: Option<String>, to: Option<String> },
    Exclusions { added: Vec<String>, removed: Vec<String> },
    Message,
    Pieces,
    Variants,
    Mode,
}

impl Divergence {
    pub fn text(&self) -> String {
        let short = |r: &Option<String>| r.as_deref().map(short_revision).unwrap_or_else(|| tr("none", "aucune").into());
        match self {
            Self::Revision { from, to } => tr_format!(
                "The project moved from {} to {}.",
                "Le projet est passé de {} à {}.",
                short(from),
                short(to)
            ),
            Self::Branch { from, to } => tr_format!(
                "The branch changed from {} to {}.",
                "La branche est passée de {} à {}.",
                from.clone().unwrap_or_else(|| tr("detached HEAD", "HEAD détachée").into()),
                to.clone().unwrap_or_else(|| tr("detached HEAD", "HEAD détachée").into())
            ),
            Self::Exclusions { added, removed } => {
                let none = || tr("none", "aucune").to_string();
                let a = if added.is_empty() { none() } else { added.join(", ") };
                let r = if removed.is_empty() { none() } else { removed.join(", ") };
                tr_format!(
                    "Uncommitted changes differ (new: {a}; gone: {r}).",
                    "Les changements non inclus ont changé (nouveaux : {a} ; disparus : {r})."
                )
            }
            Self::Message => tr("The instruction changed.", "La consigne a changé.").into(),
            Self::Pieces => tr("The attachments changed.", "Les pièces jointes ont changé.").into(),
            Self::Variants => tr("The chosen engines changed.", "Les moteurs choisis ont changé.").into(),
            Self::Mode => tr("The mode changed.", "Le mode a changé.").into(),
        }
    }
}

/// Les sept premiers caractères d'une révision.
pub fn short_revision(revision: &str) -> String {
    revision.chars().take(7).collect()
}

/// Rien de vide : le récapitulatif confirmé vaut encore.
pub fn diverges(shown: &Preparation, now: &Preparation) -> Vec<Divergence> {
    let mut out = Vec::new();
    let rev = |p: &Preparation| p.base.as_ref().map(|b| b.revision.clone());
    let branch = |p: &Preparation| p.base.as_ref().and_then(|b| b.branch.clone());
    let excluded = |p: &Preparation| p.base.as_ref().map(|b| b.excluded.clone()).unwrap_or_default();
    if rev(shown) != rev(now) {
        out.push(Divergence::Revision { from: rev(shown), to: rev(now) });
    }
    if branch(shown) != branch(now) {
        out.push(Divergence::Branch { from: branch(shown), to: branch(now) });
    }
    let (before, after) = (excluded(shown), excluded(now));
    if before != after {
        out.push(Divergence::Exclusions {
            added: after.iter().filter(|p| !before.contains(p)).cloned().collect(),
            removed: before.iter().filter(|p| !after.contains(p)).cloned().collect(),
        });
    }
    if shown.message_digest != now.message_digest {
        out.push(Divergence::Message);
    }
    if shown.pieces_digest != now.pieces_digest {
        out.push(Divergence::Pieces);
    }
    if shown.variants.iter().map(|v| &v.choice).ne(now.variants.iter().map(|v| &v.choice)) {
        out.push(Divergence::Variants);
    }
    if shown.mode != now.mode {
        out.push(Divergence::Mode);
    }
    // Repli : une empreinte différente sans écart nommé reste un écart.
    if out.is_empty() && shown.fingerprint != now.fingerprint {
        out.push(Divergence::Variants);
    }
    out
}

/// Pourquoi un départ confirmé n'a pas lieu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartRefusal {
    Blocked(Vec<Blocker>),
    /// Les conditions ont changé depuis le récapitulatif : nouvelle décision.
    Diverged(Vec<Divergence>),
    Storage(String),
}

impl StartRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Blocked(b) => b.iter().map(Blocker::text).collect::<Vec<_>>().join(" "),
            Self::Diverged(d) => {
                let changes = d.iter().map(Divergence::text).collect::<Vec<_>>().join(" ");
                tr_format!(
                    "{changes} Review the summary again: nothing was started.",
                    "{changes} Relis le récapitulatif : rien n’a démarré."
                )
            }
            Self::Storage(e) => tr_format!(
                "The comparison couldn’t be saved ({e}). Nothing was started.",
                "La comparaison n’a pas pu être enregistrée ({e}). Rien n’a démarré."
            ),
        }
    }
}

/// Où en est une tentative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttemptState {
    /// Écrite, rien n'est encore demandé.
    Reserved,
    /// La copie est demandée ; aucune tâche n'est encore partie.
    Preparing,
    /// Le démarrage est parti avec cet identifiant de tâche.
    Admitting,
    /// Réponse perdue : la tâche existe peut-être. Relire avant toute nouvelle tentative.
    Uncertain,
    /// Base prouvée avant admission, tâche démarrée.
    Started,
    /// Échec certain : une nouvelle tentative est possible.
    Failed,
    /// Base ou isolation refusée : jamais présentée comme identique.
    Refused,
}

impl AttemptState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reserved => tr("Waiting", "En attente"),
            Self::Preparing => tr("Preparing its copy", "Préparation de sa copie"),
            Self::Admitting => tr("Starting", "Démarrage"),
            Self::Uncertain => tr("No answer, check before retrying", "Sans réponse, à vérifier avant de relancer"),
            Self::Started => tr("Started", "Démarré"),
            Self::Failed => tr("Failed", "Échec"),
            Self::Refused => tr("Refused, different base", "Refusé, base différente"),
        }
    }

    /// Une tentative en cours ou incertaine : rien ne doit la doubler.
    pub fn pending(self) -> bool {
        matches!(self, Self::Reserved | Self::Preparing | Self::Admitting | Self::Uncertain)
    }

    /// Une nouvelle tentative peut la remplacer.
    pub fn retryable(self) -> bool {
        matches!(self, Self::Failed | Self::Refused)
    }
}

/// Ce que l'hôte prouve d'une copie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyProof {
    /// Racine de la copie, seule écrite par la tentative.
    pub root: String,
    /// La révision de départ lue sur la copie.
    pub head: String,
    /// La lecture a eu lieu avant toute admission de la tâche.
    pub verified_before_admission: bool,
}

/// Une tentative d'une variante.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub attempt_id: String,
    pub state: AttemptState,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub copy: Option<CopyProof>,
    /// La tentative précédente de la même variante.
    #[serde(default)]
    pub previous: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    pub updated_at_ms: i64,
    /// Champs ajoutés par une version ultérieure (US31, US32), gardés tels quels.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Une variante et ses tentatives, la dernière étant la courante.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variant {
    pub choice: VariantChoice,
    pub label: String,
    pub attempts: Vec<Attempt>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Variant {
    pub fn current(&self) -> &Attempt {
        self.attempts.last().expect("une variante a toujours une tentative")
    }
}

/// L'enveloppe persistée dans le profil, écrite avant tout lancement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonGroup {
    pub version: u32,
    pub group_id: String,
    pub profile: String,
    pub created_at_ms: i64,
    pub base: Base,
    pub consigne: String,
    #[serde(default)]
    pub pieces: Vec<AttachmentInput>,
    pub message_digest: String,
    pub pieces_digest: String,
    pub fingerprint: String,
    pub mode: PermissionMode,
    pub variants: Vec<Variant>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Référence d'une tentative pour la comparaison des preuves (US31) et le choix (US32).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptRef {
    pub group_id: String,
    pub profile: String,
    pub version: u32,
    pub variant: usize,
    pub label: String,
    pub attempt_id: String,
    pub previous: Option<String>,
    pub task_id: Option<String>,
    pub base_revision: String,
    pub copy_root: Option<String>,
    pub state: AttemptState,
}

/// Pourquoi une copie n'est pas acceptée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyRefusal {
    BaseDiverged { expected: String, found: String },
    VerifiedAfterStart,
    InProject,
    Shared(String),
}

impl CopyRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::BaseDiverged { expected, found } => tr_format!(
                "The copy starts from {} instead of {}. This trial isn't comparable and wasn't started.",
                "La copie part de {} au lieu de {} : cet essai n’est pas comparable et n’a pas démarré.",
                short_revision(found),
                short_revision(expected)
            ),
            Self::VerifiedAfterStart => tr(
                "The host only checks the base after the agent starts writing. This trial wasn't started.",
                "L’hôte ne vérifie la base qu’après le début des écritures. Cet essai n’a pas démarré.",
            )
            .into(),
            Self::InProject => tr(
                "The copy is the project folder itself. This trial wasn't started.",
                "La copie est le dossier du projet lui-même. Cet essai n’a pas démarré.",
            )
            .into(),
            Self::Shared(root) => tr_format!(
                "The copy {root} is already used by another trial. This trial wasn't started.",
                "La copie {root} sert déjà à un autre essai. Cet essai n’a pas démarré."
            ),
        }
    }
}

/// Pourquoi une variante ne peut pas être relancée maintenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryRefusal {
    UnknownVariant,
    /// En cours, incertaine ou démarrée : la relancer la doublerait.
    NotRetryable(AttemptState),
}

impl RetryRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::UnknownVariant => tr("This trial no longer exists.", "Cet essai n’existe plus.").into(),
            Self::NotRetryable(AttemptState::Uncertain) => tr(
                "This trial may have started. Reopen the group to check it before retrying.",
                "Cet essai a peut-être démarré. Rouvre le groupe pour le vérifier avant de relancer.",
            )
            .into(),
            Self::NotRetryable(AttemptState::Started) => tr("This trial already started.", "Cet essai a déjà démarré.").into(),
            Self::NotRetryable(_) => tr("This trial is already starting.", "Cet essai est déjà en cours de démarrage.").into(),
        }
    }
}

/// Ce qu'a donné le démarrage d'une tentative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Started,
    /// Réponse perdue après l'envoi.
    Lost(String),
    /// Refus certain.
    Refused(String),
}

/// Ce que la relecture de l'hôte dit d'une tâche, cherchée par son identifiant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// Listée ; `base` : la révision de départ relue sur sa copie.
    Listed { base: Option<String> },
    /// Absente d'une liste complète.
    Absent,
    /// Relecture impossible : rien ne change.
    Unknown(String),
}

fn attempt(id: String, previous: Option<String>, now: i64) -> Attempt {
    Attempt {
        attempt_id: id,
        state: AttemptState::Reserved,
        task_id: None,
        copy: None,
        previous,
        reason: None,
        updated_at_ms: now,
        extra: Map::new(),
    }
}

fn attempt_id(group: &str, variant: usize, n: usize) -> String {
    format!("{group}-v{}-a{n}", variant + 1)
}

fn nested(a: &str, b: &str) -> bool {
    let (a, b) = (folder_key(a), folder_key(b));
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

impl ComparisonGroup {
    /// Valider avant toute utilisation de current() ou reprise sur une donnée persistée.
    pub(crate) fn consistent(&self) -> bool {
        if self.version != GROUP_VERSION || !(MIN_VARIANTS..=MAX_VARIANTS).contains(&self.variants.len())
            || self.base.revision.trim().is_empty() || self.base.repo.trim().is_empty()
            || self.message_digest != digest(&self.consigne) || self.pieces_digest != pieces_digest(&self.pieces)
        {
            return false;
        }
        let choices: Vec<_> = self.variants.iter().map(|v| v.choice.clone()).collect();
        if self.fingerprint != fingerprint(&Some(self.base.clone()), &self.message_digest, &self.pieces_digest, &choices, self.mode) {
            return false;
        }
        let mut tasks = BTreeSet::new();
        self.variants.iter().enumerate().all(|(i, v)| {
            !v.attempts.is_empty() && v.attempts.iter().enumerate().all(|(n, a)| {
                let prior = (n > 0).then(|| attempt_id(&self.group_id, i, n));
                a.attempt_id == attempt_id(&self.group_id, i, n + 1) && a.previous == prior
                    && a.task_id.as_deref().is_none_or(|id| crate::harness::desktop_task(id) && tasks.insert(id))
                    && (a.state != AttemptState::Started || a.task_id.is_some())
                    && (!matches!(a.state, AttemptState::Started | AttemptState::Admitting)
                        || a.copy.as_ref().is_some_and(|c| c.verified_before_admission && c.head == self.base.revision
                            && !c.root.is_empty() && !nested(&c.root, &self.base.repo)))
            })
        })
    }

    /// Le groupe d'un récapitulatif prêt ; une tentative réservée par variante.
    pub fn new(prep: &Preparation, req: &ComparisonRequest, profile: &str, now: i64) -> Result<Self, Vec<Blocker>> {
        let Some(base) = prep.base.clone().filter(|_| prep.ready()) else { return Err(prep.blockers.clone()) };
        let group_id = prep.group_id();
        let variants = prep
            .variants
            .iter()
            .enumerate()
            .map(|(i, v)| Variant {
                choice: v.choice.clone(),
                label: v.label.clone(),
                attempts: vec![attempt(attempt_id(&group_id, i, 1), None, now)],
                extra: Map::new(),
            })
            .collect();
        Ok(Self {
            version: GROUP_VERSION,
            group_id,
            profile: profile.to_string(),
            created_at_ms: now,
            base,
            consigne: req.consigne.clone(),
            pieces: req.pieces.clone(),
            message_digest: prep.message_digest.clone(),
            pieces_digest: prep.pieces_digest.clone(),
            fingerprint: prep.fingerprint.clone(),
            mode: prep.mode,
            variants,
            extra: Map::new(),
        })
    }

    /// Les tentatives courantes encore réservées : celles qu'un lancement doit démarrer.
    pub fn reserved(&self) -> Vec<String> {
        self.variants
            .iter()
            .map(Variant::current)
            .filter(|a| a.state == AttemptState::Reserved)
            .map(|a| a.attempt_id.clone())
            .collect()
    }

    pub fn find(&self, attempt_id: &str) -> Option<(usize, &Attempt)> {
        self.variants.iter().enumerate().find_map(|(i, v)| v.attempts.iter().find(|a| a.attempt_id == attempt_id).map(|a| (i, a)))
    }

    fn find_mut(&mut self, attempt_id: &str) -> Option<&mut Attempt> {
        self.variants.iter_mut().flat_map(|v| v.attempts.iter_mut()).find(|a| a.attempt_id == attempt_id)
    }

    /// La tentative de cette tâche, rapprochée par identité seulement.
    pub fn attempt_of_task(&self, task_id: &str) -> Option<&Attempt> {
        self.variants.iter().flat_map(|v| v.attempts.iter()).find(|a| a.task_id.as_deref() == Some(task_id))
    }

    /// Réservée → préparation. `false` : déjà prise (double clic, autre vue).
    pub fn claim(&mut self, attempt_id: &str, now: i64) -> bool {
        match self.find_mut(attempt_id) {
            Some(a) if a.state == AttemptState::Reserved => {
                a.state = AttemptState::Preparing;
                a.updated_at_ms = now;
                true
            }
            _ => false,
        }
    }

    /// Vérifie la copie avant toute admission. Un refus est gardé sur la tentative.
    pub fn accept_copy(&mut self, attempt_id: &str, proof: CopyProof, now: i64) -> Result<(), CopyRefusal> {
        let base = self.base.clone();
        let others: Vec<String> = self
            .variants
            .iter()
            .flat_map(|v| v.attempts.iter())
            .filter(|a| a.attempt_id != attempt_id)
            .filter_map(|a| a.copy.as_ref().map(|c| c.root.clone()))
            .collect();
        let refusal = if !proof.verified_before_admission {
            Some(CopyRefusal::VerifiedAfterStart)
        } else if proof.head != base.revision {
            Some(CopyRefusal::BaseDiverged { expected: base.revision.clone(), found: proof.head.clone() })
        } else if proof.root.trim().is_empty() || nested(&proof.root, &base.repo) {
            Some(CopyRefusal::InProject)
        } else {
            others.iter().find(|o| nested(o, &proof.root)).map(|o| CopyRefusal::Shared(o.clone()))
        };
        let Some(a) = self.find_mut(attempt_id).filter(|a| a.state == AttemptState::Preparing) else {
            return Err(CopyRefusal::Shared(proof.root));
        };
        a.updated_at_ms = now;
        a.copy = Some(proof);
        match refusal {
            None => Ok(()),
            Some(r) => {
                a.state = AttemptState::Refused;
                a.reason = Some(r.text());
                Err(r)
            }
        }
    }

    /// La copie prouvée de cette tentative, prête à être admise.
    pub fn admissible(&self, attempt_id: &str) -> Option<&CopyProof> {
        let (_, a) = self.find(attempt_id)?;
        (a.state == AttemptState::Preparing && a.task_id.is_none()).then_some(a.copy.as_ref()).flatten()
    }

    /// Le démarrage va partir : écrit avant l'envoi. `false` : déjà parti ou refusé.
    pub fn admitting(&mut self, attempt_id: &str, now: i64) -> bool {
        match self.find_mut(attempt_id) {
            Some(a) if a.state == AttemptState::Preparing && a.copy.is_some() && a.task_id.is_none() => {
                a.state = AttemptState::Admitting;
                a.updated_at_ms = now;
                true
            }
            _ => false,
        }
    }

    /// L'identifiant de la tâche dont le démarrage part, écrit avant toute réponse.
    pub fn bind_task(&mut self, attempt_id: &str, task_id: &str, now: i64) -> bool {
        match self.find_mut(attempt_id) {
            Some(a) if a.state == AttemptState::Admitting && a.task_id.is_none() => {
                a.task_id = Some(task_id.to_string());
                a.updated_at_ms = now;
                true
            }
            _ => false,
        }
    }

    /// Échec avant l'admission (copie impossible) ou abandon.
    pub fn fail(&mut self, attempt_id: &str, reason: String, uncertain: bool, now: i64) {
        if let Some(a) = self.find_mut(attempt_id).filter(|a| matches!(a.state, AttemptState::Preparing | AttemptState::Admitting)) {
            a.state = if uncertain { AttemptState::Uncertain } else { AttemptState::Failed };
            a.reason = Some(reason);
            a.updated_at_ms = now;
        }
    }

    /// La réponse du démarrage.
    pub fn settle(&mut self, attempt_id: &str, outcome: Admission, now: i64) {
        let Some(a) = self.find_mut(attempt_id).filter(|a| a.state == AttemptState::Admitting) else { return };
        a.updated_at_ms = now;
        match outcome {
            Admission::Started => {
                a.state = AttemptState::Started;
                a.reason = None;
            }
            Admission::Lost(e) => {
                a.state = AttemptState::Uncertain;
                a.reason = Some(e);
            }
            Admission::Refused(e) => {
                a.state = AttemptState::Failed;
                a.reason = Some(e);
            }
        }
    }

    /// La relecture d'une tentative interrompue, par l'identifiant de sa tâche.
    pub fn reconcile(&mut self, attempt_id: &str, seen: Seen, now: i64) {
        let revision = self.base.revision.clone();
        let Some(a) = self.find_mut(attempt_id) else { return };
        match (a.state, &a.task_id) {
            // Aucune tâche n'est partie : la préparation s'est arrêtée avant l'envoi.
            (AttemptState::Preparing, None) => {
                a.state = AttemptState::Failed;
                a.reason = Some(
                    tr("Interrupted before its start was sent. You can retry it.", "Interrompu avant l’envoi du démarrage. Tu peux le relancer.").into(),
                );
                a.updated_at_ms = now;
            }
            // Démarrage parti sans identité gardée : seule une vérification humaine tranche.
            (AttemptState::Admitting | AttemptState::Uncertain, None) => {
                a.state = AttemptState::Uncertain;
                a.reason = Some(
                    tr(
                        "Its start was sent but its session ID wasn't saved. Check the session list before retrying.",
                        "Son démarrage est parti sans que l’identifiant de session soit gardé. Vérifie la liste des sessions avant de relancer.",
                    )
                    .into(),
                );
                a.updated_at_ms = now;
            }
            (AttemptState::Admitting | AttemptState::Uncertain, Some(_)) => match seen {
                Seen::Listed { base } if base.as_deref() == Some(revision.as_str()) => {
                    a.state = AttemptState::Started;
                    a.reason = None;
                    a.updated_at_ms = now;
                }
                Seen::Listed { base } => {
                    a.state = AttemptState::Refused;
                    a.reason = Some(
                        CopyRefusal::BaseDiverged {
                            expected: revision,
                            found: base.unwrap_or_else(|| tr("an unknown revision", "une révision inconnue").into()),
                        }
                        .text(),
                    );
                    a.updated_at_ms = now;
                }
                Seen::Absent => {
                    a.state = AttemptState::Failed;
                    a.reason = Some(tr("The host has no such session. You can retry it.", "L’hôte n’a pas cette session. Tu peux la relancer.").into());
                    a.updated_at_ms = now;
                }
                Seen::Unknown(e) => {
                    a.state = AttemptState::Uncertain;
                    a.reason = Some(e);
                    a.updated_at_ms = now;
                }
            },
            _ => {}
        }
    }

    /// Une nouvelle tentative de la seule variante `variant`, sur la même base, liée à la
    /// précédente. Refusée tant que la courante peut encore exister.
    pub fn retry(&mut self, variant: usize, now: i64) -> Result<String, RetryRefusal> {
        let group = self.group_id.clone();
        let v = self.variants.get_mut(variant).ok_or(RetryRefusal::UnknownVariant)?;
        let current = v.current();
        if !current.state.retryable() {
            return Err(RetryRefusal::NotRetryable(current.state));
        }
        let id = attempt_id(&group, variant, v.attempts.len() + 1);
        let previous = Some(current.attempt_id.clone());
        v.attempts.push(attempt(id.clone(), previous, now));
        Ok(id)
    }

    /// Les tentatives interrompues à relire avant toute nouvelle action.
    pub fn interrupted(&self) -> Vec<String> {
        self.variants
            .iter()
            .flat_map(|v| v.attempts.iter())
            .filter(|a| matches!(a.state, AttemptState::Preparing | AttemptState::Admitting | AttemptState::Uncertain))
            .map(|a| a.attempt_id.clone())
            .collect()
    }

    /// Interface des US31 et US32.
    pub fn attempt_refs(&self) -> Vec<AttemptRef> {
        self.variants
            .iter()
            .enumerate()
            .flat_map(|(i, v)| {
                v.attempts.iter().map(move |a| AttemptRef {
                    group_id: self.group_id.clone(),
                    profile: self.profile.clone(),
                    version: self.version,
                    variant: i,
                    label: v.label.clone(),
                    attempt_id: a.attempt_id.clone(),
                    previous: a.previous.clone(),
                    task_id: a.task_id.clone(),
                    base_revision: self.base.revision.clone(),
                    copy_root: a.copy.as_ref().map(|c| c.root.clone()),
                    state: a.state,
                })
            })
            .collect()
    }

    /// Les tâches démarrées, dans l'ordre des variantes, pour les volets.
    pub fn started_tasks(&self) -> Vec<String> {
        self.variants
            .iter()
            .filter_map(|v| v.attempts.iter().rev().find(|a| a.state == AttemptState::Started))
            .filter_map(|a| a.task_id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO: &str = "/synth/us30/projet";
    const REV: &str = "c0ffee1234567890";

    fn choice(engine: &str, model: Option<&str>) -> VariantChoice {
        VariantChoice { engine: engine.into(), model: model.map(Into::into), ..Default::default() }
    }

    fn request(variants: Vec<VariantChoice>) -> ComparisonRequest {
        ComparisonRequest {
            repo: Some(REPO.into()),
            consigne: "Corrige le filtre des sessions fermées.".into(),
            pieces: vec![],
            variants,
            mode: PermissionMode::Auto,
        }
    }

    fn kernel(c: &VariantChoice) -> EngineFacts {
        let isolation = if c.engine == "opencode" { Isolation::Native } else { Isolation::Kernel };
        EngineFacts { name: c.engine.clone(), usable: c.engine != "absent", isolation: Some(isolation), accepts_pieces: c.engine != "texte" }
    }

    fn clean() -> Option<Result<RepoState, String>> {
        Some(Ok(RepoState { revision: Some(REV.into()), branch: Some("main".into()), dirty: vec![] }))
    }

    fn three() -> Vec<VariantChoice> {
        vec![choice("claude", Some("claude-opus-5-5")), choice("codex", None), choice("claude", Some("claude-sonnet-5"))]
    }

    fn group() -> ComparisonGroup {
        let req = request(three());
        let prep = prepare(&req, kernel, clean(), &Guarantee::BeforeAdmission, "d1");
        ComparisonGroup::new(&prep, &req, "kernel", 1).unwrap()
    }

    fn proof(root: &str, head: &str) -> CopyProof {
        CopyProof { root: root.into(), head: head.into(), verified_before_admission: true }
    }

    #[test]
    fn fresh_context_commande_locale_ne_part_pas_en_comparaison() {
        let mut req = request(three());
        for text in ["/clear", " /ClEaR une instruction", "/fork", "/btw question", "/side"] {
            req.consigne = text.into();
            let prep = prepare(&req, kernel, clean(), &Guarantee::BeforeAdmission, "d1");
            assert!(!prep.ready(), "{text}");
            assert!(ComparisonGroup::new(&prep, &req, "kernel", 1).is_err());
        }
        req.consigne = "Explique /clear dans le guide.".into();
        assert!(prepare(&req, kernel, clean(), &Guarantee::BeforeAdmission, "d1").ready());
    }

    #[test]
    fn us30_preparation_fige_la_revision_et_refuse_sans_garantie() {
        let req = request(three());
        let prep = prepare(&req, kernel, clean(), &Guarantee::BeforeAdmission, "d1");
        assert!(prep.ready(), "{:?}", prep.blockers);
        assert_eq!(prep.base.as_ref().map(|b| b.revision.as_str()), Some(REV));
        assert_eq!(prep.variants.len(), 3);
        assert_eq!(prep.group_id(), "cmp-d1");

        let absent = prepare(&req, kernel, None, &Guarantee::Absent("sans révision imposée".into()), "d1");
        assert!(!absent.ready());
        assert_eq!(absent.blockers, [Blocker::NoGuarantee("sans révision imposée".into())]);
        assert!(ComparisonGroup::new(&absent, &req, "kernel", 1).is_err());
    }

    #[test]
    fn us30_limites_doublons_isolation_et_message() {
        let one = prepare(&request(vec![choice("claude", None)]), kernel, clean(), &Guarantee::BeforeAdmission, "d");
        assert!(one.blockers.contains(&Blocker::TooFew(1)));
        let five = prepare(&request(vec![choice("a", None), choice("b", None), choice("c", None), choice("d", None), choice("e", None)]), kernel, clean(), &Guarantee::BeforeAdmission, "d");
        assert!(five.blockers.contains(&Blocker::TooMany(5)));
        let dup = prepare(&request(vec![choice("claude", None), choice("claude", None)]), kernel, clean(), &Guarantee::BeforeAdmission, "d");
        assert_eq!(dup.blockers, [Blocker::Duplicate("claude".into())]);
        let native = prepare(&request(vec![choice("claude", None), choice("opencode", None), choice("absent", None)]), kernel, clean(), &Guarantee::BeforeAdmission, "d");
        assert_eq!(native.blockers, [Blocker::NotIsolated("opencode".into()), Blocker::Unusable("absent".into())]);
        let mut long = request(three());
        long.consigne = "x".repeat(CONSIGNE_MAX_BYTES + 1);
        let long = prepare(&long, kernel, clean(), &Guarantee::BeforeAdmission, "d");
        assert_eq!(long.blockers, [Blocker::MessageTooLong(CONSIGNE_MAX_BYTES + 1)]);
        let mut empty = request(three());
        empty.consigne = "  ".into();
        assert_eq!(prepare(&empty, kernel, clean(), &Guarantee::BeforeAdmission, "d").blockers, [Blocker::EmptyMessage]);
        let mut loose = request(three());
        loose.repo = None;
        assert_eq!(prepare(&loose, kernel, clean(), &Guarantee::BeforeAdmission, "d").blockers, [Blocker::NoProject]);
        let unborn = Some(Ok(RepoState { revision: None, branch: Some("main".into()), dirty: vec![] }));
        assert_eq!(prepare(&request(three()), kernel, unborn, &Guarantee::BeforeAdmission, "d").blockers, [Blocker::NoRevision]);
    }

    // AC-30.2 : exclusions explicites, pièce incompatible jamais retirée, conditions divergentes.
    #[test]
    fn us30_exclusions_pieces_et_divergences_demandent_une_decision() {
        let dirty = Some(Ok(RepoState { revision: Some(REV.into()), branch: Some("main".into()), dirty: vec!["notes.txt".into(), "a.rs".into()] }));
        let mut req = request(vec![choice("claude", None), choice("texte", None)]);
        req.pieces = vec![AttachmentInput { name: "plan.md".into(), content: "data:text/plain;base64,QQ==".into() }];
        let prep = prepare(&req, kernel, dirty.clone(), &Guarantee::BeforeAdmission, "d");
        assert_eq!(prep.base.as_ref().unwrap().excluded, ["a.rs", "notes.txt"]);
        assert_eq!(prep.pieces, ["plan.md"]);
        assert_eq!(prep.blockers, [Blocker::IncompatiblePieces { pieces: vec!["plan.md".into()], variants: vec!["texte".into()] }]);
        assert!(prep.blockers[0].text().contains("plan.md"));

        let req = request(three());
        let shown = prepare(&req, kernel, dirty.clone(), &Guarantee::BeforeAdmission, "d");
        assert!(shown.ready());
        assert!(diverges(&shown, &prepare(&req, kernel, dirty, &Guarantee::BeforeAdmission, "d")).is_empty());
        let moved = Some(Ok(RepoState { revision: Some("beef002".into()), branch: Some("main".into()), dirty: vec!["a.rs".into(), "b.rs".into()] }));
        let now = prepare(&req, kernel, moved, &Guarantee::BeforeAdmission, "d");
        let diff = diverges(&shown, &now);
        assert_eq!(
            diff,
            [
                Divergence::Revision { from: Some(REV.into()), to: Some("beef002".into()) },
                Divergence::Exclusions { added: vec!["b.rs".into()], removed: vec!["notes.txt".into()] },
            ]
        );
        assert!(diff[0].text().contains("c0ffee1") && diff[0].text().contains("beef002"));
        let mut other = req.clone();
        other.consigne.push('!');
        assert_eq!(diverges(&shown, &prepare(&other, kernel, clean(), &Guarantee::BeforeAdmission, "d"))[1..], [Divergence::Message]);
    }

    // AC-30.1 : une copie par tentative, à la base figée, prouvée avant l'admission.
    #[test]
    fn us30_copie_verifiee_avant_admission_distincte_et_sur_la_base() {
        let mut g = group();
        let ids = g.reserved();
        assert_eq!(ids.len(), 3);
        assert!(g.claim(&ids[0], 2) && !g.claim(&ids[0], 3), "double clic : une seule prise");
        assert_eq!(g.accept_copy(&ids[0], proof("/synth/copies/a", REV), 3), Ok(()));
        assert!(g.admitting(&ids[0], 4) && !g.admitting(&ids[0], 4));
        assert!(g.bind_task(&ids[0], "desk-1-a", 4) && !g.bind_task(&ids[0], "desk-1-b", 4));
        assert_eq!(g.attempt_of_task("desk-1-a").map(|a| a.attempt_id.as_str()), Some(ids[0].as_str()));

        assert!(g.claim(&ids[1], 5));
        assert_eq!(g.accept_copy(&ids[1], proof("/synth/copies/a", REV), 5), Err(CopyRefusal::Shared("/synth/copies/a".into())));
        assert_eq!(g.find(&ids[1]).unwrap().1.state, AttemptState::Refused);
        assert!(g.admissible(&ids[1]).is_none());

        assert!(g.claim(&ids[2], 6));
        let after = CopyProof { verified_before_admission: false, ..proof("/synth/copies/c", REV) };
        assert_eq!(g.accept_copy(&ids[2], after, 6), Err(CopyRefusal::VerifiedAfterStart));
        let mut h = group();
        let c = h.reserved()[2].clone();
        h.claim(&c, 1);
        assert_eq!(
            h.accept_copy(&c, proof("/synth/copies/c", "beef002"), 1),
            Err(CopyRefusal::BaseDiverged { expected: REV.into(), found: "beef002".into() })
        );
        let mut i = group();
        let c = i.reserved()[2].clone();
        i.claim(&c, 1);
        assert_eq!(i.accept_copy(&c, proof(&format!("{REPO}/"), REV), 1), Err(CopyRefusal::InProject));
    }

    // AC-30.3 : la reprise vise une seule variante, garde la base et le lien.
    #[test]
    fn us30_reprise_ciblee_liee_et_sans_doublon() {
        let mut g = group();
        let ids = g.reserved();
        for (n, id) in ids.iter().enumerate() {
            g.claim(id, 1);
            g.accept_copy(id, proof(&format!("/synth/copies/{n}"), REV), 1).unwrap();
            assert!(g.admitting(id, 1) && g.bind_task(id, &format!("desk-{n}"), 1));
        }
        g.settle(&ids[0], Admission::Started, 2);
        g.settle(&ids[1], Admission::Refused("quota".into()), 2);
        g.settle(&ids[2], Admission::Lost("harness did not respond to harness_start".into()), 2);
        assert_eq!(g.retry(2, 3), Err(RetryRefusal::NotRetryable(AttemptState::Uncertain)));
        assert_eq!(g.retry(0, 3), Err(RetryRefusal::NotRetryable(AttemptState::Started)));
        let next = g.retry(1, 3).unwrap();
        assert_eq!(g.retry(1, 3), Err(RetryRefusal::NotRetryable(AttemptState::Reserved)), "double clic");
        assert_eq!(g.reserved(), std::slice::from_ref(&next));
        let refs = g.attempt_refs();
        let new = refs.iter().find(|r| r.attempt_id == next).unwrap();
        assert_eq!((new.previous.as_deref(), new.base_revision.as_str(), new.variant), (Some(ids[1].as_str()), REV, 1));
        assert_eq!(refs.len(), 4);

        // Relecture par identité : listée sur la bonne base, puis absente, puis illisible.
        let mut seen = g.clone();
        seen.reconcile(&ids[2], Seen::Unknown("hors ligne".into()), 4);
        assert_eq!(seen.find(&ids[2]).unwrap().1.state, AttemptState::Uncertain);
        seen.reconcile(&ids[2], Seen::Listed { base: Some(REV.into()) }, 4);
        assert_eq!(seen.find(&ids[2]).unwrap().1.state, AttemptState::Started);
        assert_eq!(seen.started_tasks(), ["desk-0", "desk-2"]);
        let mut gone = g.clone();
        gone.reconcile(&ids[2], Seen::Absent, 4);
        assert_eq!(gone.find(&ids[2]).unwrap().1.state, AttemptState::Failed);
        let mut moved = g;
        moved.reconcile(&ids[2], Seen::Listed { base: Some("beef002".into()) }, 4);
        assert_eq!(moved.find(&ids[2]).unwrap().1.state, AttemptState::Refused);
    }

    #[test]
    fn us30_enveloppe_garde_les_champs_inconnus_et_la_version() {
        let g = group();
        let mut value = serde_json::to_value(&g).unwrap();
        value["favorite"] = serde_json::json!({"attempt": "x"});
        value["variants"][0]["evidence"] = serde_json::json!([1]);
        let read: ComparisonGroup = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(read.version, GROUP_VERSION);
        assert_eq!(serde_json::to_value(&read).unwrap(), value);
        assert_eq!(read.variants[0].current().state, AttemptState::Reserved);
        assert!(value["variants"][0]["attempts"][0]["state"] == "reserved");
    }

    #[test]
    fn us30_textes_en_anglais_puis_francais() {
        use inser_core::i18n::{Language, with_language};
        let refusal = CopyRefusal::BaseDiverged { expected: REV.into(), found: "beef002".into() };
        with_language(Language::English, || {
            assert_eq!(refusal.text(), "The copy starts from beef002 instead of c0ffee1. This trial isn't comparable and wasn't started.");
        });
        with_language(Language::French, || {
            assert_eq!(refusal.text(), "La copie part de beef002 au lieu de c0ffee1 : cet essai n’est pas comparable et n’a pas démarré.");
            assert_eq!(AttemptState::Uncertain.label(), "Sans réponse, à vérifier avant de relancer");
        });
    }
}
