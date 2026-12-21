//! US32 · T159 : le favori d'un groupe comparé, l'aperçu figé de son application et les reçus
//! par essai. Pur.
//!
//! Trois décisions distinctes, jamais confondues :
//!
//! 1. **Choisir** ([`ChoiceFile::select`]) : réversible, n'écrit rien dans le projet. Chaque
//!    sélection ou retrait incrémente [`ChoiceFile::revision`] ; une fenêtre qui choisit sur un
//!    état qu'elle n'a pas vu est refusée (garde en concurrence). Une nouvelle sélection retire
//!    l'aperçu figé : la confirmation précédente est invalidée.
//! 2. **Relire** ([`ChoiceFile::freeze`]) : un aperçu figé ([`FrozenPreview`]) relie le favori à
//!    son point de sauvegarde (version du diff de sa copie), à sa base prouvée et à l'empreinte
//!    du projet cible. Une lecture arrivée après un changement de favori est écartée.
//! 3. **Appliquer** ([`ChoiceFile::begin`] puis [`ChoiceFile::settle`]) : l'intention est écrite
//!    avant l'appel (`sending`) ; une réponse perdue laisse un reçu `uncertain` qui bloque tout
//!    nouvel essai jusqu'à sa réconciliation ([`ChoiceFile::reconcile`]). Une confirmation
//!    dupliquée ne réapplique rien.
//!
//! Les reçus ne sont jamais effacés et ne touchent à aucune copie : les autres essais restent
//! consultables et récupérables.

use std::collections::BTreeSet;

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::catalog::folder_key;
use crate::compose::excerpts::digest;
use crate::new_session::comparison::{AttemptState, ComparisonGroup, short_revision};

/// Version du fichier du choix. Un fichier plus récent reste en lecture seule.
pub const CHOICE_VERSION: u32 = 1;
/// Les chemins gardés dans un aperçu ; au-delà, l'aperçu le dit.
pub const PREVIEW_FILES_MAX: usize = 200;

/// L'état du projet cible tel que l'hôte l'a lu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetState {
    pub repo: String,
    #[serde(default)]
    pub revision: Option<String>,
    /// Les fichiers non commités du projet, triés.
    #[serde(default)]
    pub dirty: Vec<String>,
    /// L'empreinte du contenu de ces fichiers, si l'hôte la fournit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

impl TargetState {
    pub fn new(repo: &str, revision: Option<&str>, dirty: &[&str], digest: Option<&str>) -> Self {
        let mut dirty: Vec<String> = dirty.iter().map(|d| d.to_string()).collect();
        dirty.sort();
        dirty.dedup();
        Self { repo: repo.into(), revision: revision.map(Into::into), dirty, digest: digest.map(Into::into) }
    }

    /// L'empreinte comparée avant l'application : dépôt, révision, fichiers non commités, contenu.
    pub fn fingerprint(&self) -> String {
        let mut dirty = self.dirty.clone();
        dirty.sort();
        digest(&format!(
            "{}\n{}\n{}\n{}",
            folder_key(&self.repo),
            self.revision.as_deref().unwrap_or(""),
            dirty.join("\n"),
            self.digest.as_deref().unwrap_or("")
        ))
    }
}

/// L'essai retenu. Une sélection n'est pas une application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub attempt_id: String,
    pub task_id: String,
    pub variant: usize,
    pub label: String,
    pub chosen_at_ms: i64,
}

/// Ce que la relecture a montré, figé : la copie, son point, la base et le projet cible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenPreview {
    pub preview_id: String,
    /// La révision du choix sur laquelle l'aperçu a été figé.
    pub selection: u64,
    pub attempt_id: String,
    pub task_id: String,
    pub variant: usize,
    pub label: String,
    pub copy_root: String,
    /// La révision Git prouvée sur la copie avant son admission (US30).
    pub base_revision: String,
    /// Le point de sauvegarde de l'essai : la version du diff relu (US31).
    pub diff_version: String,
    pub files: Vec<String>,
    #[serde(default)]
    pub files_cut: bool,
    pub add: u64,
    pub del: u64,
    /// Le test de l'essai, s'il porte sur cette version, et son verdict.
    #[serde(default)]
    pub check_current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_passed: Option<bool>,
    pub target: TargetState,
    pub frozen_at_ms: i64,
}

/// L'état d'une application, par essai.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplyState {
    /// L'intention est écrite, l'appel est parti ou va partir.
    Sending,
    Applied,
    /// Refus net de l'hôte : rien n'a été écrit.
    Refused,
    /// Réponse perdue : l'effet est inconnu tant que fichiers et reçu ne sont pas confrontés.
    Uncertain,
    /// Réconcilié : aucun reçu et le projet est resté tel qu'avant.
    NotApplied,
}

impl ApplyState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sending => tr("Sent, waiting for the answer", "Envoyée, réponse attendue"),
            Self::Applied => tr("Applied to the project", "Appliquée au projet"),
            Self::Refused => tr("Refused, nothing written", "Refusée, rien n’a été écrit"),
            Self::Uncertain => tr("No answer, to check before anything else", "Sans réponse, à vérifier avant toute autre action"),
            Self::NotApplied => tr("Checked: not applied", "Vérifiée : non appliquée"),
        }
    }
}

/// Le reçu de l'hôte : ce qu'il a écrit et l'état du projet ensuite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReceipt {
    pub apply_id: String,
    pub files: Vec<String>,
    pub target_after: TargetState,
    pub at_ms: i64,
}

/// Une application demandée, gardée telle quelle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyRecord {
    /// La clé d'idempotence envoyée à l'hôte.
    pub apply_id: String,
    pub preview_id: String,
    pub attempt_id: String,
    pub task_id: String,
    pub label: String,
    pub diff_version: String,
    pub files: Vec<String>,
    pub target_before: TargetState,
    pub state: ApplyState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ApplyReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub sent_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ApplyRecord {
    /// L'effet reste inconnu : rien ne part avant sa réconciliation.
    pub fn open(&self) -> bool {
        matches!(self.state, ApplyState::Sending | ApplyState::Uncertain)
    }
}

/// Le choix persisté d'un groupe, distinct du groupe d'US30 et des preuves d'US31.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceFile {
    pub version: u32,
    pub group_id: String,
    pub profile: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<Favorite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<FrozenPreview>,
    #[serde(default)]
    pub applications: Vec<ApplyRecord>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Pourquoi un choix, un aperçu ou une application est refusé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceRefusal {
    /// Une autre fenêtre a changé le favori depuis l'affichage.
    Concurrent { favorite: Option<String> },
    UnknownAttempt,
    /// L'essai n'a pas démarré, a échoué ou n'est plus la tentative courante.
    NotChoosable,
    /// Une application est en cours.
    InFlight,
    /// L'aperçu ne correspond plus au favori (réponse tardive ou nouvelle sélection).
    StalePreview,
    NoPreview,
    AlreadyApplied,
    /// Une application précédente n'a pas de résultat confirmé.
    Unresolved { label: String },
}

impl ChoiceRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Concurrent { favorite: Some(f) } => tr_format!(
                "The favorite changed in another window: {f} is now chosen. Check it before choosing again.",
                "Le favori a changé dans une autre fenêtre : {f} est maintenant retenu. Vérifie-le avant de choisir à nouveau."
            ),
            Self::Concurrent { favorite: None } => tr(
                "The favorite was cleared in another window. Check before choosing again.",
                "Le favori a été retiré dans une autre fenêtre. Vérifie avant de choisir à nouveau.",
            )
            .into(),
            Self::UnknownAttempt => tr("This trial isn’t part of the comparison.", "Cet essai ne fait pas partie de la comparaison.").into(),
            Self::NotChoosable => tr(
                "Only a started trial, in its current attempt, can be chosen.",
                "Seul un essai démarré, dans sa tentative courante, peut être retenu.",
            )
            .into(),
            Self::InFlight => tr(
                "An application is in progress. Wait for its result.",
                "Une application est en cours. Attends son résultat.",
            )
            .into(),
            Self::StalePreview => tr(
                "This preview no longer matches the favorite. Review the diff again.",
                "Cet aperçu ne correspond plus au favori. Relis le diff à nouveau.",
            )
            .into(),
            Self::NoPreview => tr("Review the favorite’s diff before applying it.", "Relis le diff du favori avant de l’appliquer.").into(),
            Self::AlreadyApplied => tr(
                "This review was already applied. Nothing was applied again.",
                "Cette revue a déjà été appliquée. Rien n’a été appliqué à nouveau.",
            )
            .into(),
            Self::Unresolved { label } => tr_format!(
                "The application of {label} has no confirmed result. Check the files and the receipt first: nothing will be sent again before.",
                "L’application de {label} n’a pas de résultat confirmé. Vérifie d’abord les fichiers et le reçu : rien ne repartira avant."
            ),
        }
    }
}

/// Un écart entre l'aperçu figé et ce qui est relu juste avant l'application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    FavoriteChanged { now: Option<String> },
    TrialUnavailable(String),
    BaseUnproven,
    DiffUnread,
    DiffChanged { from: String, to: String },
    FilesChanged,
    TargetUnreadable(String),
    TargetRevision { from: Option<String>, to: Option<String> },
    TargetFiles { added: Vec<String>, removed: Vec<String> },
    TargetContent,
}

fn rev_label(r: &Option<String>) -> String {
    r.as_deref().map(short_revision).unwrap_or_else(|| tr("none", "aucune").into())
}

impl Drift {
    pub fn text(&self) -> String {
        match self {
            Self::FavoriteChanged { now: Some(f) } => {
                tr_format!("The favorite is now {f}.", "Le favori est maintenant {f}.")
            }
            Self::FavoriteChanged { now: None } => tr("The favorite was cleared.", "Le favori a été retiré.").into(),
            Self::TrialUnavailable(why) => tr_format!("The trial can’t be applied now: {why}", "L’essai ne peut pas être appliqué maintenant : {why}"),
            Self::BaseUnproven => tr("The trial’s base is no longer proven.", "La base de l’essai n’est plus prouvée.").into(),
            Self::DiffUnread => tr("The trial’s diff couldn’t be read again.", "Le diff de l’essai n’a pas pu être relu.").into(),
            Self::DiffChanged { from, to } => tr_format!(
                "The trial moved from checkpoint {} to {}.",
                "L’essai est passé du checkpoint {} à {}.",
                short_revision(from),
                short_revision(to)
            ),
            Self::FilesChanged => tr("The trial’s changed files differ from the review.", "Les fichiers modifiés de l’essai diffèrent de la revue.").into(),
            Self::TargetUnreadable(e) => tr_format!("The project couldn’t be read: {e}", "Le projet n’a pas pu être lu : {e}"),
            Self::TargetRevision { from, to } => tr_format!(
                "The project moved from {} to {}.",
                "Le projet est passé de {} à {}.",
                rev_label(from),
                rev_label(to)
            ),
            Self::TargetFiles { added, removed } => {
                let mut parts = Vec::new();
                if !added.is_empty() {
                    parts.push(tr_format!("now modified: {}", "désormais modifiés : {}", added.join(", ")));
                }
                if !removed.is_empty() {
                    parts.push(tr_format!("no longer modified: {}", "plus modifiés : {}", removed.join(", ")));
                }
                tr_format!("Project files changed ({}).", "Fichiers du projet changés ({}).", parts.join(" ; "))
            }
            Self::TargetContent => {
                tr("Uncommitted files of the project changed.", "Des fichiers non commités du projet ont changé.").into()
            }
        }
    }
}

/// Pourquoi le projet cible ne peut pas recevoir ce diff, même relu à l'instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incompatibility {
    /// Le projet n'est plus sur la base commune de la comparaison.
    BaseMoved { base: String, now: Option<String> },
    /// Des fichiers du diff ont des changements non commités dans le projet.
    Overlap(Vec<String>),
}

impl Incompatibility {
    pub fn text(&self) -> String {
        match self {
            Self::BaseMoved { base, now } => tr_format!(
                "The project is at {} instead of the comparison base {}: the diff wasn’t made for it.",
                "Le projet est à {} au lieu de la base {} de la comparaison : le diff n’a pas été fait pour lui.",
                rev_label(now),
                short_revision(base)
            ),
            Self::Overlap(files) => tr_format!(
                "Uncommitted changes in the project touch the same files: {}.",
                "Des changements non commités du projet touchent les mêmes fichiers : {}.",
                files.join(", ")
            ),
        }
    }
}

/// Le projet peut-il recevoir ce diff tel quel ?
pub fn incompatibilities(base_revision: &str, files: &[String], target: &TargetState) -> Vec<Incompatibility> {
    let mut out = Vec::new();
    if target.revision.as_deref() != Some(base_revision) {
        out.push(Incompatibility::BaseMoved { base: base_revision.into(), now: target.revision.clone() });
    }
    let dirty: BTreeSet<&str> = target.dirty.iter().map(String::as_str).collect();
    let overlap: Vec<String> = files.iter().filter(|f| dirty.contains(f.as_str())).cloned().collect();
    if !overlap.is_empty() {
        out.push(Incompatibility::Overlap(overlap));
    }
    out
}

/// Ce qui est relu juste avant l'application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    /// `Err` : l'essai ne peut pas être appliqué (tour en cours, demande en attente, absent).
    pub trial: Result<(), String>,
    pub base_revision: Option<String>,
    pub diff_version: Option<String>,
    pub files: Option<Vec<String>>,
    pub target: Result<TargetState, String>,
}

/// Les écarts entre l'aperçu figé et l'état relu. Vide : la confirmation reste valable.
pub fn drifts(preview: &FrozenPreview, file: &ChoiceFile, live: &Live) -> Vec<Drift> {
    let mut out = Vec::new();
    let same_favorite = file.favorite.as_ref().is_some_and(|f| f.attempt_id == preview.attempt_id);
    if file.revision != preview.selection || !same_favorite {
        out.push(Drift::FavoriteChanged { now: file.favorite.as_ref().map(|f| f.label.clone()) });
    }
    if let Err(why) = &live.trial {
        out.push(Drift::TrialUnavailable(why.clone()));
    }
    if live.base_revision.as_deref() != Some(preview.base_revision.as_str()) {
        out.push(Drift::BaseUnproven);
    }
    match &live.diff_version {
        None => out.push(Drift::DiffUnread),
        Some(v) if v != &preview.diff_version => out.push(Drift::DiffChanged { from: preview.diff_version.clone(), to: v.clone() }),
        Some(_) => {
            if live.files.as_ref().is_some_and(|f| bounded(f.clone()).0 != preview.files) {
                out.push(Drift::FilesChanged);
            }
        }
    }
    match &live.target {
        Err(e) => out.push(Drift::TargetUnreadable(e.clone())),
        Ok(t) => {
            let before = &preview.target;
            if folder_key(&t.repo) != folder_key(&before.repo) || t.revision != before.revision {
                out.push(Drift::TargetRevision { from: before.revision.clone(), to: t.revision.clone() });
            }
            let (was, now): (BTreeSet<&String>, BTreeSet<&String>) = (before.dirty.iter().collect(), t.dirty.iter().collect());
            let added: Vec<String> = now.difference(&was).map(|s| s.to_string()).collect();
            let removed: Vec<String> = was.difference(&now).map(|s| s.to_string()).collect();
            if !added.is_empty() || !removed.is_empty() {
                out.push(Drift::TargetFiles { added, removed });
            } else if t.fingerprint() != before.fingerprint() && t.revision == before.revision {
                out.push(Drift::TargetContent);
            }
        }
    }
    out
}

/// Les chemins triés et bornés d'un diff.
pub fn bounded(mut files: Vec<String>) -> (Vec<String>, bool) {
    files.sort();
    files.dedup();
    let cut = files.len() > PREVIEW_FILES_MAX;
    files.truncate(PREVIEW_FILES_MAX);
    (files, cut)
}

/// Ce que l'hôte a dit d'une application dont la réponse s'est perdue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// L'hôte rend le reçu de cette clé : l'application a eu lieu.
    Receipt(ApplyReceipt),
    /// L'hôte ne connaît pas cette clé ; le projet tel qu'il est maintenant.
    NoReceipt(TargetState),
    /// Reçu ou projet illisible.
    Unknown(String),
}

/// La réponse de l'hôte à l'application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Applied(ApplyReceipt),
    Refused(String),
    Lost(String),
}

impl ChoiceFile {
    pub fn new(group: &ComparisonGroup) -> Self {
        Self {
            version: CHOICE_VERSION,
            group_id: group.group_id.clone(),
            profile: group.profile.clone(),
            revision: 0,
            favorite: None,
            preview: None,
            applications: Vec::new(),
            extra: Map::new(),
        }
    }

    /// Le favori, l'aperçu et les reçus visent des tentatives du groupe et leurs tâches exactes.
    pub fn consistent(&self, group: &ComparisonGroup) -> bool {
        let known = |attempt: &str, task: &str| group.find(attempt).is_some_and(|(_, a)| a.task_id.as_deref() == Some(task));
        self.version == CHOICE_VERSION
            && self.group_id == group.group_id
            && self.profile == group.profile
            && self.favorite.as_ref().is_none_or(|f| known(&f.attempt_id, &f.task_id))
            && self.preview.as_ref().is_none_or(|p| known(&p.attempt_id, &p.task_id))
            && self.applications.iter().all(|r| known(&r.attempt_id, &r.task_id))
    }

    /// La dernière application dont l'effet reste inconnu.
    pub fn open_record(&self) -> Option<&ApplyRecord> {
        self.applications.iter().rev().find(|r| r.open())
    }

    /// Le dernier état d'application de chaque essai.
    pub fn state_of(&self, attempt_id: &str) -> Option<&ApplyRecord> {
        self.applications.iter().rev().find(|r| r.attempt_id == attempt_id)
    }

    pub fn record(&self, apply_id: &str) -> Option<&ApplyRecord> {
        self.applications.iter().find(|r| r.apply_id == apply_id)
    }

    fn record_mut(&mut self, apply_id: &str) -> Option<&mut ApplyRecord> {
        self.applications.iter_mut().find(|r| r.apply_id == apply_id)
    }

    /// Retient `attempt_id` sur l'état `seen` affiché. `Ok(false)` : déjà retenu.
    pub fn select(&mut self, group: &ComparisonGroup, attempt_id: &str, seen: u64, now: i64) -> Result<bool, ChoiceRefusal> {
        if seen != self.revision {
            return Err(ChoiceRefusal::Concurrent { favorite: self.favorite.as_ref().map(|f| f.label.clone()) });
        }
        if self.applications.iter().any(|r| r.state == ApplyState::Sending) {
            return Err(ChoiceRefusal::InFlight);
        }
        let (variant, attempt) = group.find(attempt_id).ok_or(ChoiceRefusal::UnknownAttempt)?;
        let current = group.variants[variant].current();
        let task = attempt.task_id.clone().filter(|_| current.attempt_id == attempt_id && attempt.state == AttemptState::Started);
        let Some(task_id) = task else { return Err(ChoiceRefusal::NotChoosable) };
        if self.favorite.as_ref().is_some_and(|f| f.attempt_id == attempt_id) {
            return Ok(false);
        }
        self.favorite =
            Some(Favorite { attempt_id: attempt_id.into(), task_id, variant, label: group.variants[variant].label.clone(), chosen_at_ms: now });
        self.revision += 1;
        self.preview = None;
        Ok(true)
    }

    /// Retire le favori sur l'état `seen` affiché. `Ok(false)` : aucun favori.
    pub fn clear(&mut self, seen: u64) -> Result<bool, ChoiceRefusal> {
        if seen != self.revision {
            return Err(ChoiceRefusal::Concurrent { favorite: self.favorite.as_ref().map(|f| f.label.clone()) });
        }
        if self.applications.iter().any(|r| r.state == ApplyState::Sending) {
            return Err(ChoiceRefusal::InFlight);
        }
        if self.favorite.is_none() {
            return Ok(false);
        }
        self.favorite = None;
        self.preview = None;
        self.revision += 1;
        Ok(true)
    }

    /// Fige l'aperçu, seulement pour le favori et la révision sur lesquels il a été lu.
    pub fn freeze(&mut self, preview: FrozenPreview) -> Result<bool, ChoiceRefusal> {
        let same = self.favorite.as_ref().is_some_and(|f| f.attempt_id == preview.attempt_id && f.task_id == preview.task_id);
        if preview.selection != self.revision || !same {
            return Err(ChoiceRefusal::StalePreview);
        }
        let unchanged = |p: &FrozenPreview| FrozenPreview { preview_id: String::new(), frozen_at_ms: 0, ..p.clone() };
        if self.preview.as_ref().is_some_and(|p| unchanged(p) == unchanged(&preview)) {
            return Ok(false);
        }
        self.preview = Some(preview);
        Ok(true)
    }

    /// Retire l'aperçu `preview_id` : une nouvelle revue est exigée.
    pub fn invalidate(&mut self, preview_id: &str) -> bool {
        if self.preview.as_ref().is_some_and(|p| p.preview_id == preview_id) {
            self.preview = None;
            return true;
        }
        false
    }

    /// Écrit l'intention d'appliquer l'aperçu `preview_id`, avant tout appel.
    pub fn begin(&mut self, preview_id: &str, now: i64) -> Result<ApplyRecord, ChoiceRefusal> {
        if let Some(open) = self.open_record() {
            return Err(if open.state == ApplyState::Sending && open.preview_id == preview_id {
                ChoiceRefusal::InFlight
            } else {
                ChoiceRefusal::Unresolved { label: open.label.clone() }
            });
        }
        if self.applications.iter().any(|r| r.preview_id == preview_id && r.state == ApplyState::Applied) {
            return Err(ChoiceRefusal::AlreadyApplied);
        }
        let Some(p) = self.preview.clone() else {
            return Err(ChoiceRefusal::NoPreview);
        };
        if p.preview_id != preview_id {
            return Err(ChoiceRefusal::StalePreview);
        }
        if p.selection != self.revision || self.favorite.as_ref().is_none_or(|f| f.attempt_id != p.attempt_id) {
            return Err(ChoiceRefusal::StalePreview);
        }
        let n = self.applications.iter().filter(|r| r.preview_id == preview_id).count() + 1;
        let record = ApplyRecord {
            apply_id: format!("{preview_id}-x{n}"),
            preview_id: preview_id.into(),
            attempt_id: p.attempt_id.clone(),
            task_id: p.task_id.clone(),
            label: p.label.clone(),
            diff_version: p.diff_version.clone(),
            files: p.files.clone(),
            target_before: p.target.clone(),
            state: ApplyState::Sending,
            receipt: None,
            reason: None,
            sent_at_ms: now,
            updated_at_ms: now,
            extra: Map::new(),
        };
        self.applications.push(record.clone());
        Ok(record)
    }

    /// La réponse de l'hôte. `false` : clé inconnue ou déjà réglée.
    pub fn settle(&mut self, apply_id: &str, outcome: Outcome, now: i64) -> bool {
        let Some(r) = self.record_mut(apply_id).filter(|r| r.open()) else { return false };
        let preview = r.preview_id.clone();
        match outcome {
            Outcome::Applied(receipt) => {
                r.state = ApplyState::Applied;
                r.receipt = Some(receipt);
                r.reason = None;
            }
            Outcome::Refused(why) => {
                r.state = ApplyState::Refused;
                r.reason = Some(why);
            }
            Outcome::Lost(why) => {
                r.state = ApplyState::Uncertain;
                r.reason = Some(why);
            }
        }
        r.updated_at_ms = now;
        let state = r.state;
        // Une application faite consomme l'aperçu ; le projet a changé, toute suite exige une revue.
        if state == ApplyState::Applied {
            self.invalidate(&preview);
        }
        true
    }

    /// Confronte le reçu et les fichiers d'une application sans réponse. Rien n'est renvoyé.
    pub fn reconcile(&mut self, apply_id: &str, seen: Seen, now: i64) -> Option<ApplyState> {
        let r = self.record_mut(apply_id).filter(|r| r.open())?;
        let preview = r.preview_id.clone();
        match seen {
            Seen::Receipt(receipt) if receipt.apply_id == r.apply_id => {
                r.state = ApplyState::Applied;
                r.receipt = Some(receipt);
                r.reason = None;
            }
            Seen::Receipt(_) => {
                r.state = ApplyState::Uncertain;
                r.reason = Some(tr("The host returned another receipt.", "L’hôte a rendu un autre reçu.").into());
            }
            Seen::NoReceipt(target) if target.fingerprint() == r.target_before.fingerprint() => {
                r.state = ApplyState::NotApplied;
                r.reason = Some(
                    tr(
                        "No receipt and the project is unchanged: nothing was applied.",
                        "Aucun reçu et le projet est inchangé : rien n’a été appliqué.",
                    )
                    .into(),
                );
            }
            Seen::NoReceipt(_) => {
                r.state = ApplyState::Uncertain;
                r.reason = Some(
                    tr(
                        "No receipt, but the project changed since the review: compare it with the trial’s diff before anything else.",
                        "Aucun reçu, mais le projet a changé depuis la revue : compare-le au diff de l’essai avant toute autre action.",
                    )
                    .into(),
                );
            }
            Seen::Unknown(e) => {
                r.state = ApplyState::Uncertain;
                r.reason = Some(e);
            }
        }
        r.updated_at_ms = now;
        let state = r.state;
        if state != ApplyState::Uncertain {
            // Appliquée ou non, l'ancien aperçu ne vaut plus : une nouvelle revue est exigée.
            self.invalidate(&preview);
        }
        Some(state)
    }
}

#[cfg(test)]
#[path = "choice_tests.rs"]
mod tests;
