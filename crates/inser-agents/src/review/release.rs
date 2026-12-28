//! US21 · Libérer la copie gérée d'une session sans perdre son résultat (FR-021, AC-21.1 à .3).
//!
//! Trois décisions séparées : archiver le fil (`AgentsStore::archive_session`, aucune copie
//! touchée), libérer la copie (ici), supprimer la session (`harness_delete`, jamais appelé
//! d'ici). Le fil, ses reçus et son catalogue ne dépendent pas du dossier.
//!
//! Parcours : capacités annoncées explicitement → aperçu (lecture seule) → confirmation fraîche
//! → nettoyages approuvés des actions de projet, attendus (US20, `ProjectActions::prepare_release` ;
//! une action en cours, à vérifier ou un nettoyage inachevé garde la copie : [`Obstacle::ProjectActions`])
//! → fermeture des terminaux détenus (`AgentsStore::release_session`), puis de la session si elle est
//! seulement au repos (`harness_close`) → nouvelle vérification →
//! un seul appel `harness_worktree_release` portant le jeton de l'aperçu → reçu. Toute erreur
//! laisse l'effet incertain : la copie et le reçu sont relus (aperçu) avant tout nouvel essai,
//! et rien n'est réémis sans relecture réussie puis nouvelle confirmation.
//!
//! US54 · déclarer les deux méthodes ne suffit pas : les Kernel publiés (0.6.1, 0.6.8) les
//! déclarent, n'annoncent aucune garantie et rendent `{status, checkpoint|reason}`. Sans l'annonce
//! distincte ([`release_guaranteed`]), aucun appel ne part, pas même l'aperçu, et la copie est
//! conservée avec le refus expliqué ([`Obstacle::Unattested`]). Un hôte qui annonce doit encore
//! rendre `previewToken` et garanties complètes dans l'aperçu, sinon même refus.
//!
//! Store : [`WorktreeReleases`], global, créé à la première demande.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::HashMap;

use gpui_kit::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};

use super::settled_mark;
use crate::harness::release::{
    KeptReason, PREVIEW_METHOD, PreviewReply, RELEASE_METHOD, ReleaseCall, ReleasePreview, ReleasePreviewCall, ReleaseReceipt, ReleaseReply,
};
use crate::harness::{HarnessResult, JournalCall, JournalEvent, Placement, Role, TaskCall, TaskState, harness_client};
use crate::review::copy::is_lost;
use crate::review::terminals::project_actions::{CloseReadiness, ProjectActions};
use crate::store::{AgentsStore, HarnessLink};
use crate::toasts::{ToastOptions, Tone, toast};

#[path = "release/bash.rs"]
mod bash;
#[path = "release/kept.rs"]
mod kept;
pub use bash::{ManagedOffer, freed_text as managed_freed_text};
pub(crate) use bash::resumed_admission;

/// Fichiers privés nommés dans un obstacle.
const PRIVATE_NAMED: usize = 5;
/// Comment l'hôte marque un fichier privé dans `unrecoverable` : déjà dit par [`Obstacle::Private`].
const PRIVATE_MARK: &str = "private: ";

/// Durée de validité locale d'un aperçu : au-delà, la confirmation exige un nouvel aperçu.
pub const PREVIEW_TTL_MS: i64 = 120_000;

/// Ce qui empêche la libération, montré tel quel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obstacle {
    /// Les deux méthodes ne sont pas annoncées explicitement par le harness connecté.
    Unsupported,
    Bash,
    LinkDown,
    UnknownSession,
    /// L'hôte tient la session pour ouverte.
    NotClosed,
    /// Un tour travaille.
    Working,
    Waiting,
    /// Dossier direct (session `folder`, ou copie non gérée selon l'hôte).
    DirectFolder,
    /// Une fenêtre d'Inser détachée tient la session.
    OtherWindow,
    /// L'hôte n'annonce pas la garantie de libération, ou son aperçu n'atteste ni jeton ni
    /// contrôle exclusif au moment de l'effet.
    Unattested,
    /// L'aperçu répond pour une autre session.
    Mismatch,
    /// L'hôte n'a pas pu lire la copie : son motif.
    Unreadable(String),
    Tracked(usize),
    Untracked(usize),
    Submodules(usize),
    Links(usize),
    Unrecoverable(usize),
    /// Fichiers ignorés qui portent un secret : ils retiennent toujours la copie.
    Private(Vec<String>),
    /// Fichiers ignorés que l'utilisateur n'a pas choisi de supprimer ([`WorktreeReleases::discard_ignored`]).
    Ignored(u64),
    Unsaved(usize),
    Activities(Vec<String>),
    Shared(usize),
    /// L'aperçu n'est plus frais (tour, fil ou délai).
    Stale,
    /// La dernière réponse s'est perdue : relire avant tout essai.
    Uncertain,
    /// US20 : des actions de projet retiennent la copie (en cours, à vérifier, nettoyage
    /// inachevé).
    ProjectActions(CloseReadiness),
}

fn plural(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

/// Le texte d'un obstacle, en anglais puis en français.
pub fn obstacle_text(o: &Obstacle) -> String {
    match o {
        Obstacle::Unsupported => tr(
            "This harness doesn’t announce worktree release. The worktree is kept.",
            "Ce harness n’annonce pas la libération des copies. La copie est conservée.",
        )
        .into(),
        Obstacle::Bash => tr("Orcharness Bash can’t free worktrees.", "Orcharness Bash ne libère pas les copies.").into(),
        Obstacle::LinkDown => tr(
            "Lost connection to the harness. Reconnect, then preview again.",
            "Lien avec le harness interrompu. Reconnecte-le, puis relance l’aperçu.",
        )
        .into(),
        Obstacle::UnknownSession => tr("This session is no longer available.", "Cette session n’est plus disponible.").into(),
        Obstacle::NotClosed => tr("The session isn’t closed. Close it first.", "La session n’est pas fermée. Ferme-la d’abord.").into(),
        Obstacle::Working => tr(
            "A turn is working in this session. Wait for it to finish, or stop it.",
            "Un tour travaille dans cette session. Attends sa fin, ou arrête-le.",
        )
        .into(),
        Obstacle::Waiting => tr("The session is waiting for a decision.", "La session attend une décision.").into(),
        Obstacle::DirectFolder => tr(
            "This session works directly in the project folder. Only a managed worktree can be freed.",
            "Cette session travaille dans le dossier du projet. Seule une copie gérée peut être libérée.",
        )
        .into(),
        Obstacle::OtherWindow => tr(
            "Another window has this session open. Close it first.",
            "Une autre fenêtre a cette session ouverte. Ferme-la d’abord.",
        )
        .into(),
        Obstacle::Unattested => tr(
            "The harness does not attest that it rechecks this worktree exclusively when freeing it. The worktree is kept.",
            "Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer. La copie est conservée.",
        )
        .into(),
        Obstacle::Mismatch => tr(
            "The harness answered for another session. Nothing was freed.",
            "Le harness a répondu pour une autre session. Rien n’a été libéré.",
        )
        .into(),
        Obstacle::Unreadable(reason) if reason.trim().is_empty() => tr(
            "The harness could not read this worktree. It is kept.",
            "Le harness n’a pas pu lire cette copie. Elle est conservée.",
        )
        .into(),
        Obstacle::Unreadable(reason) => tr_format!(
            "The harness could not read this worktree. It is kept. ({reason})",
            "Le harness n’a pas pu lire cette copie. Elle est conservée. ({reason})"
        ),
        Obstacle::Tracked(n) => {
            let s = plural(*n);
            tr_format!("{n} modified tracked file{s}", "{n} fichier{s} suivi{s} modifié{s}")
        }
        Obstacle::Untracked(n) => {
            let s = plural(*n);
            tr_format!("{n} untracked file{s}", "{n} fichier{s} non suivi{s}")
        }
        Obstacle::Submodules(n) => {
            let s = plural(*n);
            tr_format!("{n} submodule{s}", "{n} sous-module{s}")
        }
        Obstacle::Links(n) => {
            let s = plural(*n);
            tr_format!("{n} link{s}", "{n} lien{s}")
        }
        Obstacle::Unrecoverable(n) => {
            let s = plural(*n);
            tr_format!("{n} object{s} that can’t be recovered elsewhere", "{n} objet{s} non récupérable{s} ailleurs")
        }
        Obstacle::Private(names) => {
            let (n, s) = (names.len(), plural(names.len()));
            let list = names.iter().take(PRIVATE_NAMED).cloned().collect::<Vec<_>>().join(", ");
            let list = if n > PRIVATE_NAMED { format!("{list}…") } else { list };
            tr_format!(
                "{n} private file{s} that Inser never deletes: {list}. Move or delete them yourself",
                "{n} fichier{s} privé{s} qu’Inser ne supprime jamais : {list}. Déplace-les ou supprime-les toi-même"
            )
        }
        Obstacle::Ignored(n) => {
            let s = if *n > 1 { "s" } else { "" };
            tr_format!("{n} file{s} ignored by git, kept unless you choose to delete them", "{n} fichier{s} ignoré{s} par git, conservé{s} sauf si tu choisis de les supprimer")
        }
        Obstacle::Unsaved(n) => {
            let s = plural(*n);
            tr_format!(
                "{n} recovery point{s} neither applied to the project nor on a branch",
                "{n} point{s} de reprise ni appliqué{s} au projet ni sur une branche"
            )
        }
        Obstacle::Activities(labels) => {
            let list = labels.join(", ");
            tr_format!("Still in use: {list}", "Encore utilisée : {list}")
        }
        Obstacle::Shared(n) => {
            let s = plural(*n);
            tr_format!("Shared with {n} other session{s}", "Partagée avec {n} autre{s} session{s}")
        }
        Obstacle::Stale => tr(
            "The preview is out of date. Preview again before confirming.",
            "L’aperçu n’est plus à jour. Relance l’aperçu avant de confirmer.",
        )
        .into(),
        Obstacle::Uncertain => tr(
            "The last answer was lost. The folder and its receipt are read again before any new try.",
            "La dernière réponse s’est perdue. Le dossier et son reçu sont relus avant tout nouvel essai.",
        )
        .into(),
        Obstacle::ProjectActions(r) => {
            let mut parts = vec![];
            if !r.active.is_empty() {
                let (n, list) = (r.active.len(), r.active.join(", "));
                parts.push(tr_format!("{n} running ({list})", "{n} en cours ({list})"));
            }
            if !r.to_verify.is_empty() {
                let (n, list) = (r.to_verify.len(), r.to_verify.join(", "));
                parts.push(tr_format!("{n} to verify ({list})", "{n} à vérifier ({list})"));
            }
            if !r.cleanup_incomplete.is_empty() {
                let (n, list) = (r.cleanup_incomplete.len(), r.cleanup_incomplete.join(", "));
                let s = plural(n);
                parts.push(tr_format!("{n} cleanup{s} not finished ({list})", "{n} nettoyage{s} inachevé{s} ({list})"));
            }
            let parts = parts.join(" · ");
            tr_format!(
                "Project actions keep this worktree: {parts}. Stop or check them in the Terminal tab, then try again.",
                "Des actions du projet retiennent cette copie : {parts}. Arrêtez-les ou vérifiez-les dans l’onglet Terminal, puis réessayez."
            )
        }
    }
}

/// Pourquoi l'hôte a conservé la copie.
pub fn kept_text(reason: KeptReason, detail: Option<&str>) -> String {
    let base = match reason {
        KeptReason::Changed => tr(
            "The worktree changed since the preview. It was kept. Preview again.",
            "La copie a changé depuis l’aperçu. Elle est conservée. Relance l’aperçu.",
        ),
        KeptReason::Busy => tr("The worktree is in use. It was kept.", "La copie est utilisée. Elle est conservée."),
        KeptReason::Shared => tr("The folder is shared. It was kept.", "Le dossier est partagé. Il est conservé."),
        KeptReason::NotManaged => tr("This folder isn’t a managed worktree. It was kept.", "Ce dossier n’est pas une copie gérée. Il est conservé."),
        KeptReason::NotClosed => tr("The session isn’t closed. The worktree was kept.", "La session n’est pas fermée. La copie est conservée."),
        KeptReason::Expired => tr(
            "The preview permit expired. The worktree was kept. Preview again.",
            "Le permis de l’aperçu a expiré. La copie est conservée. Relance l’aperçu.",
        ),
        KeptReason::Unrecoverable => tr(
            "Some work can’t be recovered elsewhere. The worktree was kept.",
            "Du travail n’est pas récupérable ailleurs. La copie est conservée.",
        ),
        KeptReason::Other => tr("The harness kept the worktree.", "Le harness a conservé la copie."),
    };
    match detail.and_then(|d| kept::detail(reason, d)) {
        Some(d) => format!("{base} ({d})"),
        None => base.to_string(),
    }
}

/// Ce que la fenêtre dit quand une demande de libération est partie et que son issue n'a pas pu
/// être relue (US54 · R02) : ce qui est su, puis comment le savoir. Ni « conservée » ni
/// « supprimée » : l'hôte a pu libérer la copie avant que sa réponse se perde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownOutcome {
    /// Les faits, à la place des obstacles (dont les textes disent « conservée »).
    pub facts: Vec<String>,
    /// Ce que l'utilisateur peut faire pour savoir.
    pub advice: String,
}

/// `Some` tant que l'issue d'une libération envoyée reste inconnue (doute non levé par une relecture).
pub fn unknown_outcome(slot: &ReleaseSlot) -> Option<UnknownOutcome> {
    if !slot.uncertain || slot.step == Step::Released {
        return None;
    }
    // L'hôte n'annonce plus la garantie (ni les méthodes) : la relecture attend son retour.
    let unguaranteed = slot.obstacles.iter().any(|o| matches!(o, Obstacle::Unattested | Obstacle::Unsupported));
    let mut facts: Vec<String> = slot
        .obstacles
        .iter()
        .filter(|o| !matches!(o, Obstacle::Uncertain | Obstacle::Unattested | Obstacle::Unsupported))
        .map(|o| match o {
            Obstacle::Mismatch => tr("The harness answered for another session.", "Le harness a répondu pour une autre session.").to_string(),
            o => obstacle_text(o),
        })
        .collect();
    if unguaranteed {
        facts.insert(
            0,
            tr(
                "The harness doesn’t announce the release guarantee right now, so Inser can’t read the folder and its receipt again.",
                "Le harness n’annonce pas la garantie de libération pour l’instant : Inser ne peut pas relire le dossier et son reçu.",
            )
            .to_string(),
        );
    }
    facts.push(
        tr(
            "A request to free this worktree was sent and its answer was lost. Inser doesn’t know whether the worktree is still there.",
            "Une demande de libération de cette copie est partie et sa réponse s’est perdue. Inser ne sait pas si la copie est encore là.",
        )
        .to_string(),
    );
    let advice = if unguaranteed {
        tr(
            "To find out, look in the worktree folder. Once the harness announces the guarantee again, Preview again reads the folder and its receipt.",
            "Pour le savoir, regarde dans le dossier de la copie. Quand le harness annoncera de nouveau la garantie, « Relancer l’aperçu » relira le dossier et son reçu.",
        )
    } else {
        tr(
            "To find out, look in the worktree folder, or use Preview again to read the folder and its receipt.",
            "Pour le savoir, regarde dans le dossier de la copie, ou relance l’aperçu pour relire le dossier et son reçu.",
        )
    }
    .to_string();
    Some(UnknownOutcome { facts, advice })
}

/// La seule version de l'annonce de libération qu'Inser parle (US54).
pub const RELEASE_PROTOCOL: u32 = 1;

/// L'hôte annonce-t-il la garantie de libération, distincte de ses méthodes ? Déclarer
/// `harness_worktree_release` ne prouve rien : un hôte ancien ignore les champs qu'il ne connaît
/// pas (le jeton) et exécute quand même. Seul endroit où l'annonce est lue.
pub fn release_guaranteed(s: &AgentsStore) -> bool {
    s.session_protocols.worktree_release_protocol == Some(RELEASE_PROTOCOL)
}

/// Le harness connecté peut-il libérer ? Exige l'annonce explicite des deux méthodes, puis celle
/// de la garantie : sans elle, la copie est conservée et rien ne part, pas même l'aperçu (AC-54.3).
pub fn capability_obstacle(s: &AgentsStore) -> Option<Obstacle> {
    if s.is_bash() {
        Some(Obstacle::Bash)
    } else if s.link != HarnessLink::Ready {
        Some(Obstacle::LinkDown)
    } else if !(s.harness_announces(PREVIEW_METHOD) && s.harness_announces(RELEASE_METHOD)) {
        Some(Obstacle::Unsupported)
    } else if !release_guaranteed(s) {
        Some(Obstacle::Unattested)
    } else {
        None
    }
}

/// Ce que l'état de la session interdit : un tour qui travaille, une décision qui attend. Au repos,
/// elle est fermée par la confirmation, juste avant la libération.
pub fn activity_obstacle(s: &AgentsStore, id: &str) -> Option<Obstacle> {
    if s.waiting(id) {
        Some(Obstacle::Waiting)
    } else {
        matches!(s.tasks.get(id)?.state, TaskState::Starting | TaskState::Running).then_some(Obstacle::Working)
    }
}

/// La session travaille-t-elle dans le dossier même du projet, sans copie à libérer ?
pub fn works_in_project(s: &AgentsStore, id: &str) -> bool {
    s.meta.get(id).and_then(|m| m.placement) == Some(Placement::Folder) && !s.works_in_copy(id)
}

/// Ce que la fenêtre sait d'elle-même : session, placement, activité, autre fenêtre.
pub fn local_obstacles(s: &AgentsStore, id: &str) -> Vec<Obstacle> {
    if !s.tasks.contains_key(id) {
        return vec![Obstacle::UnknownSession];
    }
    let mut out = vec![];
    if works_in_project(s, id) {
        out.push(Obstacle::DirectFolder);
    }
    out.extend(activity_obstacle(s, id));
    if s.is_detached(id) {
        out.push(Obstacle::OtherWindow);
    }
    out
}

/// US20 : les actions de projet de la copie qui la retiennent, d'après le store des actions de
/// la fenêtre (session déjà ouverte). Rien sans store ni session ouverte.
pub fn actions_obstacle(id: &str, cx: &App) -> Option<Obstacle> {
    let readiness = ProjectActions::try_global(cx)?.read(cx).close_readiness(id)?;
    readiness.keep_folder.then_some(Obstacle::ProjectActions(readiness))
}

/// Ce que l'aperçu montre et qui empêche la libération. `discard_ignored` : l'utilisateur a choisi de
/// supprimer aussi les fichiers ignorés montrés ; sinon ils retiennent la copie. Les fichiers privés
/// la retiennent dans les deux cas. Un fichier ignoré apparu après l'aperçu périme le jeton.
pub fn preview_obstacles(p: &ReleasePreview, discard_ignored: bool) -> Vec<Obstacle> {
    let mut out = vec![];
    if !p.managed {
        out.push(Obstacle::DirectFolder);
    }
    if !p.task_closed {
        out.push(Obstacle::NotClosed);
    }
    let counts = [
        (p.tracked.len(), Obstacle::Tracked as fn(usize) -> Obstacle),
        (p.untracked.len(), Obstacle::Untracked),
        (p.submodules.len(), Obstacle::Submodules),
        (p.links.len(), Obstacle::Links),
        (unrecoverable(p).count(), Obstacle::Unrecoverable),
        (p.recovery.iter().filter(|r| !r.saved).count(), Obstacle::Unsaved),
        (p.shared_with.len(), Obstacle::Shared),
    ];
    out.extend(counts.into_iter().filter(|(n, _)| *n > 0).map(|(n, make)| make(n)));
    if !p.ignored_private.is_empty() {
        out.push(Obstacle::Private(p.ignored_private.clone()));
    }
    if gives_up(p) && !discard_ignored {
        out.push(Obstacle::Ignored(p.ignored_files.max(p.ignored.len() as u64)));
    }
    if !p.activities.is_empty() {
        out.push(Obstacle::Activities(p.activities.iter().map(|a| a.label.clone()).collect()));
    }
    let attested = p.preview_token.as_deref().is_some_and(|t| !t.trim().is_empty())
        && p.guarantees.is_some_and(|g| g.complete());
    if !attested {
        out.push(Obstacle::Unattested);
    }
    out
}

/// Ce que rien d'autre ne garde, sans les fichiers privés, que l'hôte y répète et que leur propre
/// obstacle nomme.
pub fn unrecoverable(p: &ReleasePreview) -> impl Iterator<Item = &String> {
    p.unrecoverable.iter().filter(|o| !o.starts_with(PRIVATE_MARK))
}

/// Les obstacles de l'aperçu que l'utilisateur doit lever. Une session ouverte n'en est pas un : la
/// confirmation la ferme d'abord, et l'hôte revérifie qu'elle l'est.
fn to_clear(p: &ReleasePreview, discard_ignored: bool) -> impl Iterator<Item = Obstacle> {
    preview_obstacles(p, discard_ignored).into_iter().filter(|o| *o != Obstacle::NotClosed)
}

/// L'aperçu montre-t-il des fichiers ignorés que l'utilisateur peut choisir de supprimer ?
pub fn gives_up(p: &ReleasePreview) -> bool {
    !p.ignored.is_empty() || p.ignored_files > 0
}

/// Où en est la libération d'une session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Step {
    #[default]
    Idle,
    /// Aperçu (ou relecture) en cours.
    Reading,
    /// Aperçu montré, en attente de confirmation.
    Ready,
    /// Terminaux détenus en cours de fermeture ; rien n'est parti.
    Closing,
    /// L'appel est parti.
    Releasing,
    Released,
    /// L'hôte a conservé la copie (motif dans `error`).
    Kept,
}

/// L'état de la libération d'une session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReleaseSlot {
    pub step: Step,
    /// La preuve transmise par ce menu Bash. Un aperçu Kernel n'en a jamais.
    pub managed: Option<Box<ManagedOffer>>,
    /// L'aperçu montré ; `None` dès qu'il ne vaut plus.
    pub preview: Option<ReleasePreview>,
    /// Heure locale de lecture de l'aperçu.
    pub read_at_ms: i64,
    /// L'état de la session à la lecture de l'aperçu ([`settled_mark`]).
    pub mark: Option<String>,
    pub obstacles: Vec<Obstacle>,
    /// « Supprimer aussi les fichiers ignorés », pour l'aperçu montré seulement : décoché à chaque
    /// lecture.
    pub discard_ignored: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub receipt: Option<ReleaseReceipt>,
    /// Une réponse s'est perdue : aucun envoi avant une relecture réussie.
    pub uncertain: bool,
    /// Change à chaque confirmation ou abandon : un envoi d'une génération passée n'a pas lieu.
    pub generation: u64,
    /// Appels effectivement partis.
    pub sent: u32,
}

/// Les libérations de la fenêtre ont changé (`task_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeReleasesEvent {
    Changed(String),
}

#[derive(Debug, Default)]
pub struct WorktreeReleases {
    pub slots: HashMap<String, ReleaseSlot>,
}

impl EventEmitter<WorktreeReleasesEvent> for WorktreeReleases {}

struct ReleasesGlobal(Entity<WorktreeReleases>);
impl Global for ReleasesGlobal {}

/// L'attente de l'état « fermée » après la réponse de `harness_close`.
const CLOSE_EVERY: std::time::Duration = std::time::Duration::from_millis(50);
const CLOSE_TRIES: usize = 100;

/// La dernière entrée du travail de `id` : un message ou une étape, pas une notice comme celle de sa
/// fermeture.
fn last_work(id: &str, cx: &App) -> i64 {
    AgentsStore::try_global(cx)
        .and_then(|s| s.read(cx).logs.get(id)?.entries.iter().rev().find(|e| e.role != Role::System).map(|e| e.seq))
        .unwrap_or(0)
}

static EMPTY: std::sync::LazyLock<ReleaseSlot> = std::sync::LazyLock::new(ReleaseSlot::default);

fn joined(obstacles: &[Obstacle]) -> Option<String> {
    (!obstacles.is_empty()).then(|| obstacles.iter().map(obstacle_text).collect::<Vec<_>>().join(" · "))
}

impl WorktreeReleases {
    pub fn global(cx: &mut App) -> Entity<WorktreeReleases> {
        if cx.try_global::<ReleasesGlobal>().is_none() {
            let store = AgentsStore::try_global(cx);
            let entity = cx.new(|cx| {
                if let Some(store) = store {
                    cx.observe(&store, |r: &mut WorktreeReleases, store, cx| r.forget_resumed(&store, cx)).detach();
                }
                WorktreeReleases::default()
            });
            cx.set_global(ReleasesGlobal(entity));
        }
        cx.global::<ReleasesGlobal>().0.clone()
    }

    pub fn slot(&self, id: &str) -> &ReleaseSlot {
        self.slots.get(id).unwrap_or(&EMPTY)
    }

    fn patch(&mut self, id: &str, change: impl FnOnce(&mut ReleaseSlot), cx: &mut Context<Self>) {
        change(self.slots.entry(id.to_string()).or_default());
        cx.emit(WorktreeReleasesEvent::Changed(id.to_string()));
        cx.notify();
    }

    /// Une session repartie n'a plus la copie libérée : le Kernel la recrée. Son reçu est oublié.
    fn forget_resumed(&mut self, store: &Entity<AgentsStore>, cx: &mut Context<Self>) {
        let resumed: Vec<String> = {
            let tasks = &store.read(cx).tasks;
            let working = |id: &str| tasks.get(id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running));
            self.slots.iter().filter(|(id, slot)| slot.step == Step::Released && working(id)).map(|(id, _)| id.clone()).collect()
        };
        for id in resumed {
            self.patch(
                &id,
                |s| {
                    s.step = Step::Idle;
                    s.preview = None;
                    s.receipt = None;
                    s.managed = None;
                    s.notice = None;
                    s.error = None;
                    s.obstacles.clear();
                },
                cx,
            );
        }
    }

    fn busy(&self, id: &str) -> bool {
        matches!(self.slot(id).step, Step::Reading | Step::Closing | Step::Releasing)
    }

    fn gate(&self, id: &str, s: &AgentsStore, cx: &App) -> Option<Obstacle> {
        match &self.slot(id).managed {
            Some(offer) => (!offer.current(id, cx)).then_some(Obstacle::Stale),
            None => capability_obstacle(s),
        }
    }

    /// Demande (ou redemande) l'aperçu, même après une libération : la copie a pu être recréée, et
    /// son reçu n'est montré que si l'hôte le rend encore. Sans capacité ou devant un obstacle local, rien ne part.
    pub fn preview(&mut self, id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.busy(id) {
            return Task::ready(());
        }
        let blocked: Vec<Obstacle> = {
            let s = AgentsStore::global(cx);
            let s = s.read(cx);
            self.gate(id, s, cx).into_iter().chain(local_obstacles(s, id)).collect()
        };
        if !blocked.is_empty() {
            self.patch(
                id,
                |s| {
                    s.step = Step::Idle;
                    s.preview = None;
                    s.notice = None;
                    s.receipt = None;
                    s.error = joined(&blocked);
                    s.obstacles = blocked;
                    if s.uncertain {
                        s.obstacles.push(Obstacle::Uncertain);
                    }
                },
                cx,
            );
            return Task::ready(());
        }
        self.read(id, cx)
    }

    /// Lit l'aperçu : la copie présente, ou son reçu si elle a déjà été libérée.
    fn read(&mut self, id: &str, cx: &mut Context<Self>) -> Task<()> {
        self.patch(
            id,
            |s| {
                s.step = Step::Reading;
                if s.managed.is_some() { s.generation = s.generation.wrapping_add(1); }
                s.preview = None;
                s.notice = None;
                s.receipt = None;
                s.discard_ignored = false;
            },
            cx,
        );
        let managed = self.slot(id).managed.clone();
        let call = managed.is_none().then(|| harness_client(cx).worktree_release_preview(ReleasePreviewCall { task_id: id.to_string() }));
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = match (managed, call) {
                (Some(offer), _) => offer.preview(cx).await,
                (_, Some(read)) => read.await,
                _ => return,
            };
            let _ = this.update(cx, |r, cx| {
                if r.slot(&id).step != Step::Reading { return }
                let result = if r.slot(&id).managed.as_ref().is_some_and(|offer| !offer.current(&id, cx)) {
                    Err(obstacle_text(&Obstacle::Stale))
                } else { result };
                r.read_done(&id, result, cx);
            });
        })
    }

    fn read_done(&mut self, id: &str, result: HarnessResult<PreviewReply>, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let (mark, local) = {
            let s = store.read(cx);
            (settled_mark(s, id), local_obstacles(s, id))
        };
        let result = match result {
            Ok(PreviewReply::Unread { reason }) => {
                self.patch(
                    id,
                    |s| {
                        s.step = Step::Idle;
                        // Bash a déjà traduit un code fermé. Le Kernel donne un motif libre.
                        let reason = if s.managed.is_some() { reason } else { kept::preview(&reason).into() };
                        s.obstacles = vec![Obstacle::Unreadable(reason)];
                        if s.uncertain {
                            s.obstacles.push(Obstacle::Uncertain);
                        }
                        s.error = joined(&s.obstacles);
                    },
                    cx,
                );
                return;
            }
            Ok(PreviewReply::Read(p)) => Ok(*p),
            Err(e) => Err(e),
        };
        match result {
            Ok(p) if p.task_id != id => self.patch(
                id,
                |s| {
                    s.step = Step::Idle;
                    s.obstacles = vec![Obstacle::Mismatch];
                    if s.uncertain {
                        s.obstacles.push(Obstacle::Uncertain);
                    }
                    s.error = joined(&s.obstacles);
                },
                cx,
            ),
            Ok(p) => {
                if let Some(receipt) = p.released.clone() {
                    let notice = if let Some(offer) = &self.slot(id).managed {
                        if !offer.remember(&receipt, cx) {
                            return self.read_done(id, Err(obstacle_text(&Obstacle::Stale)), cx);
                        }
                        managed_freed_text()
                    } else {
                        if p.managed && p.task_closed && p.path == receipt.path {
                            remember_release(id, &receipt, cx);
                        }
                        released_text(receipt.checkpoint.is_some())
                    };
                    self.patch(
                        id,
                        |s| {
                            s.step = Step::Released;
                            s.uncertain = false;
                            s.obstacles.clear();
                            s.error = None;
                            s.notice = Some(notice);
                            s.receipt = Some(receipt);
                        },
                        cx,
                    );
                    return;
                }
                let mut obstacles = local;
                obstacles.extend(actions_obstacle(id, cx));
                for o in to_clear(&p, false) {
                    // Bash ne délivre aucun jeton quand il a découvert un écart.
                    if self.slot(id).managed.is_some() && o == Obstacle::Unattested
                        && (!p.tracked.is_empty() || !p.untracked.is_empty())
                    {
                        continue;
                    }
                    if !obstacles.contains(&o) {
                        obstacles.push(o);
                    }
                }
                self.patch(
                    id,
                    |s| {
                        let reread = std::mem::take(&mut s.uncertain);
                        s.step = Step::Ready;
                        s.preview = Some(p);
                        s.read_at_ms = crate::now_ms();
                        s.mark = Some(mark);
                        s.error = None;
                        s.notice = reread.then(|| {
                            tr(
                                "Folder read again: it is still there. Check the preview before confirming again.",
                                "Dossier relu : il est toujours là. Vérifie l’aperçu avant de confirmer à nouveau.",
                            )
                            .to_string()
                        });
                        s.obstacles = obstacles;
                    },
                    cx,
                );
            }
            Err(e) => self.patch(
                id,
                |s| {
                    s.step = Step::Idle;
                    s.obstacles = if s.uncertain { vec![Obstacle::Uncertain] } else { vec![] };
                    s.error = Some(tr_format!(
                        "Could not read the worktree state: {e}",
                        "Impossible de lire l’état de la copie : {e}"
                    ));
                },
                cx,
            ),
        }
    }

    /// Ce qui empêche, maintenant, la confirmation de l'aperçu montré.
    fn blocked_now(&self, id: &str, p: &ReleasePreview, cx: &App) -> Vec<Obstacle> {
        let Some(store) = AgentsStore::try_global(cx) else { return vec![Obstacle::UnknownSession] };
        let s = store.read(cx);
        let slot = self.slot(id);
        let mut out: Vec<Obstacle> = self.gate(id, s, cx).into_iter().chain(local_obstacles(s, id)).collect();
        out.extend(actions_obstacle(id, cx));
        for o in to_clear(p, slot.discard_ignored) {
            if !out.contains(&o) {
                out.push(o);
            }
        }
        let fresh = slot.mark.as_deref() == Some(settled_mark(s, id).as_str())
            && crate::now_ms().saturating_sub(slot.read_at_ms) <= PREVIEW_TTL_MS;
        let invalid = slot.managed.as_ref().is_some_and(|offer| slot.discard_ignored || !offer.can_send(p));
        if (!fresh || invalid) && !out.contains(&Obstacle::Stale) {
            out.push(Obstacle::Stale);
        }
        out
    }

    fn refuse(&mut self, id: &str, obstacles: Vec<Obstacle>, cx: &mut Context<Self>) {
        let stale = obstacles.contains(&Obstacle::Stale);
        self.patch(
            id,
            |s| {
                s.error = joined(&obstacles);
                if stale {
                    s.step = Step::Idle;
                    s.preview = None;
                } else {
                    s.step = Step::Ready;
                }
                s.obstacles = obstacles;
            },
            cx,
        );
    }

    /// « Supprimer aussi les fichiers ignorés » : vaut pour l'aperçu montré, jamais pour un suivant.
    pub fn discard_ignored(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let slot = self.slot(id);
        if slot.managed.is_some() { return }
        let Some(p) = slot.preview.as_ref().filter(|p| slot.step == Step::Ready && gives_up(p)) else { return };
        let ignored = preview_obstacles(p, false).into_iter().find(|o| matches!(o, Obstacle::Ignored(_)));
        self.patch(
            id,
            |s| {
                s.discard_ignored = on;
                s.obstacles.retain(|o| !matches!(o, Obstacle::Ignored(_)));
                s.obstacles.extend(ignored.filter(|_| !on));
                // Le refus précédent répétait les obstacles d'avant ce choix.
                s.error = None;
            },
            cx,
        );
    }

    /// Confirme l'aperçu montré : vérifie, ferme les terminaux détenus, revérifie, puis envoie une
    /// seule fois. Après une réponse perdue : relit, n'envoie pas.
    pub fn confirm(&mut self, id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.busy(id) || self.slot(id).step == Step::Released {
            return Task::ready(());
        }
        if self.slot(id).uncertain {
            return self.preview(id, cx);
        }
        let Some(p) = self.slot(id).preview.clone() else {
            // Sans aperçu, l'hôte qui ne peut pas libérer garde son explication (US54).
            let why = AgentsStore::try_global(cx).and_then(|s| capability_obstacle(s.read(cx))).unwrap_or(Obstacle::Stale);
            self.patch(id, |s| s.error = Some(obstacle_text(&why)), cx);
            return Task::ready(());
        };
        let blocked = self.blocked_now(id, &p, cx);
        if !blocked.is_empty() {
            self.refuse(id, blocked, cx);
            return Task::ready(());
        }
        let generation = self.slot(id).generation + 1;
        self.patch(
            id,
            |s| {
                s.step = Step::Closing;
                s.generation = generation;
                s.error = None;
                s.notice = None;
            },
            cx,
        );
        // US20 : les nettoyages approuvés de la copie partent et sont attendus ; une action qui
        // retient la copie arrête tout ici, avant la fermeture des terminaux.
        // Une libération Bash ne déclenche jamais les scripts de projet du Kernel.
        let managed = self.slot(id).managed.is_some();
        let preparing = if managed { None } else {
            ProjectActions::try_global(cx).map(|a| a.update(cx, |a, cx| a.prepare_release(id, cx)))
        };
        let terminals = managed.then(|| crate::review::terminals::TaskTerminals::global(cx).read(cx).terminals_of(id));
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            if let Some(preparing) = preparing {
                preparing.await;
            }
            if managed && !Self::verify_before_effect(&this, &id, generation, cx).await { return }
            // Les terminaux que la fenêtre tient dans la copie : fermés, et attendus, avant l'appel.
            let Ok(Some(closing)) = this.update(cx, |r, cx| r.close_held(&id, generation, terminals.as_deref(), cx)) else { return };
            closing.await;
            if !Self::close_session(&this, &id, generation, cx).await {
                return;
            }
            if managed && !Self::verify_before_effect(&this, &id, generation, cx).await { return }
            let Ok(Some((call, proof))) = this.update(cx, |r, cx| {
                r.send(&id, generation, cx).map(|call| (call, r.slot(&id).managed.clone()))
            }) else { return };
            let result = call.await;
            let result = match proof {
                Some(offer) => offer.verify_reply(result, cx).await,
                None => result,
            };
            let reread = this.update(cx, |r, cx| r.sent_done(&id, &p.path, result, cx));
            if let Ok(Some(read)) = reread {
                read.await;
            }
        })
    }

    /// Après les nettoyages : revérifie (actions de projet comprises), puis ferme les terminaux
    /// détenus. `None` : abandonné ou bloqué, rien n'est fermé.
    fn close_held(&mut self, id: &str, generation: u64, terminals: Option<&[u64]>, cx: &mut Context<Self>) -> Option<Task<()>> {
        let slot = self.slot(id);
        if slot.generation != generation || slot.step != Step::Closing {
            return None;
        }
        let p = slot.preview.clone()?;
        let blocked = self.blocked_now(id, &p, cx);
        if !blocked.is_empty() {
            self.refuse(id, blocked, cx);
            return None;
        }
        if terminals.is_some_and(|seen| Self::new_terminal(id, seen, cx)) {
            self.refuse(id, vec![Obstacle::Stale], cx);
            return None;
        }
        Some(AgentsStore::global(cx).update(cx, |s, cx| s.release_session(id, cx)))
    }

    /// Ferme la session au repos, que l'utilisateur vient de confirmer, et attend de la voir fermée.
    /// `false` : abandonnée, reprise entre-temps ou restée ouverte ; rien n'est libéré.
    async fn close_session(this: &WeakEntity<Self>, id: &str, generation: u64, cx: &mut AsyncApp) -> bool {
        let state = |cx: &mut AsyncApp| {
            cx.update(|cx| AgentsStore::try_global(cx).and_then(|s| s.read(cx).tasks.get(id).map(|t| t.state)))
        };
        if state(cx) == Some(TaskState::Closed) {
            return true;
        }
        let Ok(Some((call, seen))) = this.update(cx, |r, cx| {
            let slot = r.slot(id);
            let p = slot.preview.clone().filter(|_| slot.generation == generation && slot.step == Step::Closing)?;
            let blocked = r.blocked_now(id, &p, cx);
            if !blocked.is_empty() {
                r.refuse(id, blocked, cx);
                return None;
            }
            if slot.managed.is_some() && Self::new_terminal(id, &[], cx) {
                r.refuse(id, vec![Obstacle::Stale], cx);
                return None;
            }
            Some((harness_client(cx).close(TaskCall::new(id)), last_work(id, cx)))
        }) else { return false };
        let mut result = call.await;
        if result.is_ok() {
            // L'état suit la réponse par le flux des nouvelles.
            for _ in 0..CLOSE_TRIES {
                if state(cx) == Some(TaskState::Closed) {
                    break;
                }
                cx.background_executor().timer(CLOSE_EVERY).await;
            }
            if state(cx) != Some(TaskState::Closed) {
                result = Err(tr("it is still open", "elle est encore ouverte").into());
            }
        }
        this.update(cx, |r, cx| {
            if r.slot(id).generation != generation || r.slot(id).step != Step::Closing {
                return false;
            }
            let mark = AgentsStore::try_global(cx).map(|s| settled_mark(s.read(cx), id));
            let same = last_work(id, cx) == seen;
            if let Some(offer) = &r.slot(id).managed {
                if result.is_err() || !same {
                    r.refuse(id, vec![Obstacle::Stale], cx);
                    return false;
                }
                let Some(closed) = offer.after_close(cx) else {
                    r.refuse(id, vec![Obstacle::Stale], cx);
                    return false;
                };
                r.patch(id, |s| s.managed = Some(Box::new(closed)), cx);
            }
            r.patch(
                id,
                |s| match result {
                    // Fermer change la marque de l'aperçu, pas ce qu'il montrait. Un fil qui a avancé
                    // le périme ; l'hôte, lui, compare toute la copie au jeton.
                    Ok(()) if same => s.mark = mark,
                    Ok(()) => {}
                    Err(e) => {
                        s.step = Step::Ready;
                        s.error = Some(tr_format!(
                            "The session could not be closed: {e}. Nothing was freed.",
                            "La session n’a pas pu être fermée : {e}. Rien n’a été libéré."
                        ));
                    }
                },
                cx,
            );
            r.slot(id).step == Step::Closing
        })
        .unwrap_or(false)
    }

    /// Revérifie après la fermeture des terminaux, puis part. `None` : abandonné ou bloqué.
    fn send(&mut self, id: &str, generation: u64, cx: &mut Context<Self>) -> Option<crate::harness::HarnessFuture<ReleaseReply>> {
        let slot = self.slot(id);
        if slot.generation != generation || slot.step != Step::Closing {
            return None;
        }
        let p = slot.preview.clone()?;
        let blocked = self.blocked_now(id, &p, cx);
        if !blocked.is_empty() {
            self.refuse(id, blocked, cx);
            return None;
        }
        let token = p.preview_token.clone()?;
        if slot.managed.is_some() && (Self::new_terminal(id, &[], cx)
            || !AgentsStore::global(cx).read(cx).tasks.get(id).is_some_and(|t| t.state == TaskState::Closed))
        {
            self.refuse(id, vec![Obstacle::Stale], cx);
            return None;
        }
        let discard_ignored = (slot.managed.is_none() && slot.discard_ignored && gives_up(&p)).then_some(true);
        self.patch(
            id,
            |s| {
                s.step = Step::Releasing;
                s.sent += 1;
            },
            cx,
        );
        Some(harness_client(cx).worktree_release(ReleaseCall { task_id: id.to_string(), preview_token: token, discard_ignored }))
    }

    /// La réponse : libérée, conservée, ou incertaine (rend la relecture à attendre).
    fn sent_done(&mut self, id: &str, path: &str, result: HarnessResult<ReleaseReply>, cx: &mut Context<Self>) -> Option<Task<()>> {
        match result {
            Ok(ReleaseReply::Released { receipt }) if receipt.path == path => {
                let notice = if let Some(offer) = &self.slot(id).managed {
                    if !offer.remember(&receipt, cx) {
                        return self.sent_done(id, path, Err(obstacle_text(&Obstacle::Stale)), cx);
                    }
                    managed_freed_text()
                } else {
                    remember_release(id, &receipt, cx);
                    released_text(receipt.checkpoint.is_some())
                };
                self.patch(
                    id,
                    |s| {
                        s.step = Step::Released;
                        s.preview = None;
                        s.obstacles.clear();
                        s.error = None;
                        s.notice = Some(notice.clone());
                        s.receipt = Some(receipt);
                    },
                    cx,
                );
                toast(cx, notice, Tone::Success, ToastOptions::default());
                None
            }
            Ok(ReleaseReply::Kept { reason, detail }) => {
                let text = kept_text(reason, detail.as_deref());
                self.patch(
                    id,
                    |s| {
                        s.step = Step::Kept;
                        s.preview = None;
                        s.obstacles.clear();
                        s.error = Some(text);
                    },
                    cx,
                );
                None
            }
            // Réponse perdue, illisible, refus ou reçu d'un autre chemin : l'effet est incertain.
            other => {
                let link_lost = AgentsStore::global(cx).read(cx).link != HarnessLink::Ready;
                let reason = match other {
                    Err(e) => e,
                    Ok(_) => tr("The receipt names another folder.", "Le reçu désigne un autre dossier.").to_string(),
                };
                // La relecture repasse par la garde d'annonce : l'hôte joignable maintenant peut ne
                // plus être celui qui annonçait. Sans elle, rien ne part ; le doute reste affiché.
                let capability = AgentsStore::global(cx).read(cx);
                if let Some(blocked) = self.gate(id, capability, cx) {
                    self.patch(
                        id,
                        |s| {
                            s.uncertain = true;
                            s.step = Step::Idle;
                            s.preview = None;
                            s.obstacles = vec![blocked, Obstacle::Uncertain];
                            s.error = joined(&s.obstacles);
                        },
                        cx,
                    );
                    return None;
                }
                let lost = is_lost(&reason, link_lost);
                let text = if lost {
                    tr_format!(
                        "No answer from the harness ({reason}). The folder and its receipt are read again; nothing is sent again before that.",
                        "Pas de réponse du harness ({reason}). Le dossier et son reçu sont relus ; rien n’est renvoyé avant."
                    )
                } else {
                    tr_format!(
                        "{reason}. The folder and its receipt are read again before any new try.",
                        "{reason}. Le dossier et son reçu sont relus avant tout nouvel essai."
                    )
                };
                self.patch(
                    id,
                    |s| {
                        s.uncertain = true;
                        s.preview = None;
                        s.obstacles = vec![Obstacle::Uncertain];
                        s.error = Some(text);
                    },
                    cx,
                );
                Some(self.read(id, cx))
            }
        }
    }

    /// « Conserver la copie » : ferme l'aperçu ; une fermeture de terminaux en cours n'envoie
    /// rien ensuite. Sans effet une fois l'appel parti.
    pub fn keep(&mut self, id: &str, cx: &mut Context<Self>) {
        self.close_preview(id, true, cx);
    }

    /// Ferme l'aperçu sans message.
    pub fn cancel(&mut self, id: &str, cx: &mut Context<Self>) {
        self.close_preview(id, false, cx);
    }

    fn close_preview(&mut self, id: &str, notice: bool, cx: &mut Context<Self>) {
        // Libérée : le reçu et son avis restent tels quels (« Fermer » n'est pas « Conserver »).
        if matches!(self.slot(id).step, Step::Releasing | Step::Reading | Step::Released) {
            return;
        }
        self.patch(
            id,
            |s| {
                s.generation += 1;
                s.step = Step::Idle;
                s.managed = None;
                s.preview = None;
                s.error = None;
                s.obstacles = if s.uncertain { vec![Obstacle::Uncertain] } else { vec![] };
                // Issue d'une libération envoyée inconnue : rien ne dit que la copie est conservée.
                s.notice = (notice && !s.uncertain).then(|| tr("Worktree kept. Nothing was deleted.", "Copie conservée. Rien n’a été supprimé.").to_string());
            },
            cx,
        );
    }
}

/// Une copie liée est distincte du projet. Les points Git du projet restent lisibles
/// même quand le Kernel a libéré la copie. Le chemin attesté ne sert qu'à vérifier le reçu.
pub(crate) struct LinkedRelease {
    pub(crate) origin: String,
    pub(crate) receipt: ReleaseReceipt,
    /// La création liée au reçu est obligatoire pour une reprise de la copie Bash.
    pub(crate) managed: Option<crate::harness::managed::ManagedWorktreeCheck>,
}

const RELEASE_EVENTS: [&str; 7] = [
    "task.created", "task.worktree_release_started", "task.worktree_released",
    "task.worktree_release_cancelled", "task.worktree_recreated", "task.reopened", "task.deleted",
];

pub(crate) fn resume_events(id: &str, limit: u32) -> JournalCall {
    JournalCall {
        task_id: Some(id.into()), limit,
        kinds: Some(RELEASE_EVENTS.into_iter().chain(["turn.started"]).map(str::to_owned).collect()),
        ..Default::default()
    }
}

fn release_events(id: &str) -> JournalCall {
    JournalCall {
        task_id: Some(id.into()), limit: 2,
        kinds: Some(RELEASE_EVENTS.into_iter().map(str::to_owned).collect()),
        ..Default::default()
    }
}

/// Les deux dernières transitions, de la plus récente à la plus ancienne.
/// Un début seul, annulé ou suivi d'une reprise ne justifie même pas un aperçu.
fn completed_release<'a>(id: &str, events: &'a [JournalEvent]) -> Option<(&'a str, &'a str)> {
    let [done, started] = events else { return None };
    if done.kind != "task.worktree_released" || started.kind != "task.worktree_release_started"
        || started.seq <= 0 || done.seq <= started.seq
        || events.iter().any(|e| e.task_id != id || e.payload.contains_key("truncated"))
    {
        return None;
    }
    let path = done.payload.get("path")?.as_str()?;
    let checkpoint = done.payload.get("checkpoint")?.as_str()?;
    (crate::review::folder::local_folder_path(path) && !checkpoint.trim().is_empty()
        && started.payload.get("path")?.as_str()? == path
        && started.payload.get("checkpoint")?.as_str()? == checkpoint).then_some((path, checkpoint))
}

fn linked_creation(id: &str, origin: &str, path: &str, event: &JournalEvent, started: i64) -> bool {
    let p = &event.payload;
    event.task_id == id && event.kind == "task.created" && event.seq > 0 && event.seq < started
        && origin != path && crate::review::folder::local_folder_path(origin)
        && p.get("repo").and_then(|v| v.as_str()) == Some(origin)
        && p.get("inPlace").and_then(|v| v.as_bool()) == Some(false)
        && p.get("worktree").and_then(|v| v.as_str()) == Some(path)
        && p.get("gitDir").is_none_or(|v| v.is_null())
        && p.get("truncated").is_none_or(|v| v.is_string() && p.get("sessionPathsComplete").and_then(|v| v.as_bool()) == Some(true))
}

/// La lecture d’un reçu peut traverser une reconnexion ou la reprise d’une session.
/// Garder la même source depuis l’ouverture du menu jusqu’à la dernière vérification.
struct ReceiptSource {
    store: Entity<AgentsStore>,
    client: crate::harness::HarnessClient,
    epoch: u64,
    connection: u64,
    profile: String,
    id: String,
    origin: String,
    own: bool,
}

impl ReceiptSource {
    fn new(id: &str, cx: &App) -> Option<Self> {
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        let source = Self {
            store: store.clone(),
            client: crate::harness::current_harness_client(cx)?,
            epoch: s.epoch,
            connection: s.connection_generation(),
            profile: s.draft_profile(),
            id: id.into(),
            origin: s.tasks.get(id)?.repo.clone(),
            own: s.works_in_copy(id),
        };
        source.current(cx).then_some(source)
    }

    fn current(&self, cx: &App) -> bool {
        let s = self.store.read(cx);
        let id = &self.id;
        AgentsStore::try_global(cx).as_ref() == Some(&self.store)
            && crate::harness::current_harness_client(cx).is_some_and(|c| c.same(&self.client))
            && s.epoch == self.epoch && s.connection_generation() == self.connection && s.draft_profile() == self.profile
            && s.session_connected(id) && s.can_move_session(id)
            && s.tasks.get(id).is_some_and(|t| t.task_id == *id && t.repo == self.origin && matches!(t.state, TaskState::Closed | TaskState::Failed))
            && s.works_in_copy(id) == self.own && capability_obstacle(s).is_none() && local_obstacles(s, id).is_empty()
    }

    async fn read(&self, created: Option<&JournalEvent>, confirmed: Option<&ReleaseReceipt>, cx: &AsyncApp) -> Option<ReleaseReceipt> {
        let id = self.id.as_str();
        let current = || cx.update(|cx| self.current(cx));
        if !current() {
            return None;
        }
        let events = self.client.journal(release_events(id)).await.ok()?;
        let (path, checkpoint) = completed_release(id, &events)?;
        if !current() {
            return None;
        }
        if self.own {
            // Variante ou règle : le dossier de la tâche est déjà la copie.
            if path != self.origin {
                return None;
            }
        } else {
            let records;
            let creation = match created {
                Some(event) => event,
                None => {
                    records = self.client.journal(JournalCall {
                        task_id: Some(id.into()), kind: Some("task.created".into()), limit: 2, ..Default::default()
                    }).await.ok()?;
                    let [event] = records.as_slice() else { return None };
                    event
                }
            };
            if !linked_creation(id, &self.origin, path, creation, events[1].seq) || !current() {
                return None;
            }
        }
        let receipt = match confirmed {
            Some(receipt) => receipt.clone(),
            None => cx.update(|cx| read_release_receipt(id, path, cx))?.await.ok()??,
        };
        if receipt.path != path || receipt.receipt.trim().is_empty() || receipt.checkpoint.as_deref() != Some(checkpoint)
            || !current() || self.client.journal(release_events(id)).await.ok()? != events || !current()
        {
            return None;
        }
        Some(receipt)
    }
}

/// Lecture seule, indépendante du chargement des changements et du dialogue de confirmation.
pub(crate) async fn linked_release(
    id: &str, origin: &str, created: Option<&JournalEvent>, confirmed: Option<&ReleaseReceipt>, cx: &AsyncApp,
) -> Option<LinkedRelease> {
    if cx.update(|cx| AgentsStore::try_global(cx).is_some_and(|store| store.read(cx).is_bash())) {
        return bash::linked(id, origin, created, confirmed, cx).await;
    }
    let source = cx.update(|cx| ReceiptSource::new(id, cx))?;
    if source.own || source.origin != origin {
        return None;
    }
    let receipt = source.read(created, confirmed, cx).await?;
    Some(LinkedRelease { origin: source.origin, receipt, managed: None })
}

/// Une carte peut ouvrir son menu sans que le fil ait jamais été chargé.
/// Seules les transitions du fil choisi sont lues. `false` invalide le menu.
pub fn check_released_copy(id: &str, menu: std::rc::Weak<()>, cx: &mut App) -> Option<Task<bool>> {
    let source = ReceiptSource::new(id, cx)?;
    let s = source.store.read(cx);
    if s.released_copy(id).is_some() || !s.harness_announces("harness_journal") {
        return None;
    }
    Some(cx.spawn(async move |cx| {
        let receipt = source.read(None, None, cx).await;
        if menu.upgrade().is_none() || !cx.update(|cx| source.current(cx)) {
            return false;
        }
        if let Some(receipt) = receipt {
            source.store.update(cx, |s, cx| {
                if source.own {
                    s.record_release(&source.id, &receipt, cx);
                } else {
                    s.record_linked_release(&source.id, LinkedRelease { origin: source.origin, receipt, managed: None }, cx);
                }
            });
        }
        true
    }))
}

/// Un reçu renvoyé directement par la confirmation évite de redemander un aperçu.
fn remember_release(id: &str, receipt: &ReleaseReceipt, cx: &mut App) {
    let store = AgentsStore::global(cx);
    if store.update(cx, |s, cx| s.record_release(id, receipt, cx)) {
        return;
    }
    let Some(origin) = store.read(cx).tasks.get(id).map(|t| t.repo.clone()) else { return };
    let (id, receipt) = (id.to_owned(), receipt.clone());
    cx.spawn(async move |cx| {
        if let Some(checked) = linked_release(&id, &origin, None, Some(&receipt), cx).await {
            store.update(cx, |s, cx| s.record_linked_release(&id, checked, cx));
        }
    }).detach();
}

/// Après relance, une fiche devant un dossier absent peut relire le reçu sans toucher
/// à l'aperçu du dialogue, à son jeton de confirmation ou à ses notifications.
pub fn read_release_receipt(id: &str, path: &str, cx: &mut App) -> Option<crate::harness::HarnessFuture<Option<ReleaseReceipt>>> {
    let store = AgentsStore::try_global(cx)?;
    let s = store.read(cx);
    if path.is_empty() || capability_obstacle(s).is_some() || !local_obstacles(s, id).is_empty() {
        return None;
    }
    let (id, path) = (id.to_owned(), path.to_owned());
    let read = harness_client(cx).worktree_release_preview(ReleasePreviewCall { task_id: id.clone() });
    Some(Box::pin(async move { Ok(matching_receipt(&id, &path, read.await?)) }))
}

fn matching_receipt(id: &str, path: &str, reply: PreviewReply) -> Option<ReleaseReceipt> {
    let PreviewReply::Read(p) = reply else { return None };
    if p.task_id != id || p.path != path || !p.managed || !p.task_closed {
        return None;
    }
    p.released.filter(|r| r.path == path && !r.receipt.trim().is_empty())
}

/// `remade` : le reçu porte de quoi refaire la copie quand la session est rouverte.
pub fn released_text(remade: bool) -> String {
    if remade {
        tr("Worktree freed. Reopening the session makes it again.", "Copie libérée. Elle sera recréée si tu rouvres la session.")
    } else {
        tr("Worktree freed. The thread stays.", "Copie libérée. Le fil reste.")
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::release::{ActivityKind, HostGuarantees, RecoveryPoint, ReleaseActivity};

    #[test]
    fn dev_ins_247_motifs_du_kernel_sans_diagnostic_brut() {
        use inser_core::i18n::{Language, with_language};
        with_language(Language::French, || {
            let shown = kept_text(KeptReason::Changed, Some("new, untracked: controle-apercu.txt; changed, ignored: été/notes du jour.txt; gone, ignored: 1 files"));
            for text in ["La copie a changé", "Nouveau fichier non suivi", "controle-apercu.txt", "été/notes du jour.txt", "1 fichier ignoré"] {
                assert!(shown.contains(text), "{shown}");
            }
            for raw in ["untracked", "changed,", "ignored:", "1 files"] {
                assert!(!shown.contains(raw), "{shown}");
            }
            let head = kept_text(KeptReason::Changed, Some("HEAD is now 0123456789ab; new checkpoint 0123456789cd"));
            assert!(head.contains("0123456789ab") && head.contains("0123456789cd") && !head.contains("is now") && !head.contains("new checkpoint"));
            assert!(!kept_text(KeptReason::Changed, Some("this preview is of another session")).contains("another session"));
        });
        with_language(Language::English, || {
            let text = kept_text(KeptReason::Changed, Some("new, untracked: late notes.txt"));
            assert!(text.contains("New untracked file") && text.contains("late notes.txt"), "{text}");
        });
    }

    #[test]
    fn dev_ins_247_details_inconnus_ou_trompeurs_non_affiches() {
        for bad in [
            "unknown cause: /Users/host/private.txt", "new, untracked: ../secret", "new, untracked: /absent",
            "new, untracked: c:\\temp\\secret.txt", "new, untracked: dossier/\u{202e}trompeur.txt",
            "new, untracked: chemin\nmessage", "new, untracked: clef.key", "new, untracked: .env",
            "new, untracked: dossier/.git/config", "new, untracked: TOKEN=VALEURPRIVEE", "new, untracked: abc; détail inconnu",
            "HEAD is now /dossier", "new, untracked: doc, ../privé", "new, private: privé.pem",
        ] {
            let shown = kept_text(KeptReason::Changed, Some(bad));
            for token in ["unknown cause", "secret", "/absent", "\u{202e}", "message", "clef.key", ".env", ".git", "VALEURPRIVEE", "détail inconnu", "/dossier", "../privé", "privé.pem"] {
                assert!(!shown.contains(token), "{shown}");
            }
        }
        assert_eq!(kept_text(KeptReason::Other, Some("server panic")), kept_text(KeptReason::Other, None));
    }

    #[test]
    fn dev_ins_247_notification_identique_apres_liberation_confirmee() {
        use inser_core::i18n::{Language, with_language};
        with_language(Language::French, || {
            assert_eq!(managed_freed_text(), "Copie libérée. Elle sera recréée si tu rouvres la session.");
        });
        with_language(Language::English, || {
            assert_eq!(managed_freed_text(), released_text(true));
        });
    }

    #[gpui_kit::test]
    fn dev_ins_247_motif_ancien_apercu_connu_ou_neutre(cx: &mut gpui_kit::TestAppContext) {
        use inser_core::i18n::{Language, with_language};
        with_language(Language::French, || cx.update(|cx| {
            crate::persist::set_storage(cx, crate::persist::Storage::memory());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
            WorktreeReleases::global(cx).update(cx, |r, cx| {
                for (raw, known) in [
                    ("the task has an unfinished turn", true),
                    ("unexpected error reading /local/private.txt", false),
                ] {
                    r.read_done("a", Ok(PreviewReply::Unread { reason: raw.into() }), cx);
                    let slot = r.slot("a");
                    assert_eq!(slot.step, Step::Idle);
                    let shown = slot.error.as_deref().unwrap();
                    assert!(!shown.contains(raw) && shown.contains("copie"), "{shown}");
                    assert_eq!(shown.contains("tour inachevé"), known, "{shown}");
                }
            });
        }));
    }

    #[test]
    fn dev_ins_212_la_derniere_transition_doit_confirmer_la_creation() {
        use serde_json::json;
        let event = |seq, kind: &str, payload| JournalEvent {
            task_id: "t".into(), seq, kind: kind.into(), ts_ms: seq, turn: None,
            payload: serde_json::from_value(payload).unwrap(),
        };
        let data = json!({"checkpoint":"commit","path":"/copie"});
        let done = event(182, "task.worktree_released", data.clone());
        let start = event(181, "task.worktree_release_started", data.clone());
        let events = [done.clone(), start.clone()];
        assert_eq!(completed_release("t", &events), Some(("/copie", "commit")));
        assert_eq!(completed_release("autre", &events), None);
        assert_eq!(completed_release("t", &events[..1]), None);
        for kind in ["task.worktree_release_started", "task.worktree_release_cancelled", "task.worktree_recreated", "task.reopened"] {
            assert_eq!(completed_release("t", &[event(183, kind, data.clone()), done.clone()]), None);
        }
        for payload in [
            json!({"path":"/autre","checkpoint":"commit"}), json!({"path":"/copie","checkpoint":"cuivre"}),
            json!({"path":"/copie","checkpoint":"commit","truncated":"…"}), json!({}),
        ] {
            assert_eq!(completed_release("t", &[event(182, "task.worktree_released", payload), start.clone()]), None);
        }
        let mut creation = event(42, "task.created", json!({"repo":"/projet","worktree":"/copie","inPlace":false,"gitDir":null}));
        let valid = |created: &JournalEvent| linked_creation("t", "/projet", "/copie", created, 181);
        assert!(valid(&creation));
        for (field, value) in [("repo",json!("/autre")),("worktree",json!("/autre")),("inPlace",json!(true)),("gitDir",json!("/git"))] {
            let mut other = creation.clone();
            other.payload.insert(field.into(), value);
            assert!(!valid(&other));
        }
        creation.payload.insert("truncated".into(), json!("…"));
        assert!(!valid(&creation));
        creation.payload.insert("sessionPathsComplete".into(), json!(true));
        assert!(valid(&creation));
        creation.seq = 190;
        assert!(!valid(&creation));
    }

    #[test]
    fn la_fiche_ne_confond_pas_dossier_absent_et_copie_liberee() {
        let mut p = clean();
        let reply = |p: &ReleasePreview| PreviewReply::Read(Box::new(p.clone()));
        let (id, path) = (p.task_id.clone(), p.path.clone());
        assert_eq!(matching_receipt(&id, &path, reply(&p)), None);
        assert_eq!(matching_receipt(&id, &path, PreviewReply::Unread { reason: "missing".into() }), None);
        let receipt = ReleaseReceipt { receipt: "r1".into(), path: path.clone(), checkpoint: Some("abc".into()) };
        p.released = Some(receipt.clone());
        assert_eq!(matching_receipt(&id, &path, reply(&p)), Some(receipt));
        assert_eq!(matching_receipt("autre", &path, reply(&p)), None);
        assert_eq!(matching_receipt(&id, "/absent", reply(&p)), None);
        p.released.as_mut().unwrap().path = "/autre".into();
        assert_eq!(matching_receipt(&id, &path, reply(&p)), None);
    }

    fn clean() -> ReleasePreview {
        ReleasePreview {
            task_id: "desk-abc".into(),
            path: "/copies-simulees/a".into(),
            managed: true,
            task_closed: true,
            branch: Some("inser/a".into()),
            head: Some("c0ffee".into()),
            tracked: vec![],
            untracked: vec![],
            ignored: vec![],
            ignored_groups: vec![],
            ignored_files: 0,
            ignored_bytes: 0,
            ignored_private: vec![],
            published: None,
            submodules: vec![],
            links: vec![],
            unrecoverable: vec![],
            recovery: vec![RecoveryPoint { name: "checkpoint 1".into(), saved: true }],
            activities: vec![],
            shared_with: vec![],
            kept: vec![],
            released: None,
            preview_token: Some("t".into()),
            expires_at_ms: None,
            guarantees: Some(HostGuarantees { exclusive: true, revalidated: true, keeps_on_drift: true }),
        }
    }

    /// Chaque élément à perdre bloque ; les fichiers ignorés aussi, sauf si l'utilisateur les
    /// abandonne ; les privés toujours. Sans jeton ou garantie complète, la copie est conservée.
    #[test]
    fn release_chaque_risque_bloque_et_l_attestation_est_exigee() {
        assert!(preview_obstacles(&clean(), false).is_empty());
        let mut p = clean();
        p.ignored.push("target/".into());
        p.ignored_files = 1200;
        assert_eq!(preview_obstacles(&p, false), [Obstacle::Ignored(1200)]);
        assert!(preview_obstacles(&p, true).is_empty());
        // Un fichier privé n'est dit qu'une fois, et le choix ne le concerne pas.
        p.ignored_private.push(".env".into());
        p.unrecoverable.extend(["private: .env".into(), "vendor/x/ is a repository of its own".into()]);
        assert_eq!(preview_obstacles(&p, true), [Obstacle::Unrecoverable(1), Obstacle::Private(vec![".env".into()])]);
        type Change = Box<dyn Fn(&mut ReleasePreview)>;
        let cases: Vec<(Change, Obstacle)> = vec![
            (Box::new(|p| p.managed = false), Obstacle::DirectFolder),
            (Box::new(|p| p.task_closed = false), Obstacle::NotClosed),
            (Box::new(|p| p.tracked.push("a".into())), Obstacle::Tracked(1)),
            (Box::new(|p| p.untracked.extend(["a".into(), "b".into()])), Obstacle::Untracked(2)),
            (Box::new(|p| p.submodules.push("m".into())), Obstacle::Submodules(1)),
            (Box::new(|p| p.links.push("l".into())), Obstacle::Links(1)),
            (Box::new(|p| p.unrecoverable.push("o".into())), Obstacle::Unrecoverable(1)),
            (Box::new(|p| p.recovery[0].saved = false), Obstacle::Unsaved(1)),
            (Box::new(|p| p.shared_with.push("desk-b".into())), Obstacle::Shared(1)),
            (
                Box::new(|p| p.activities.push(ReleaseActivity { kind: ActivityKind::Preparation, label: "setup".into() })),
                Obstacle::Activities(vec!["setup".into()]),
            ),
            (Box::new(|p| p.preview_token = None), Obstacle::Unattested),
            (Box::new(|p| p.preview_token = Some("  ".into())), Obstacle::Unattested),
            (Box::new(|p| p.guarantees = None), Obstacle::Unattested),
            (Box::new(|p| p.guarantees.as_mut().unwrap().exclusive = false), Obstacle::Unattested),
            (Box::new(|p| p.guarantees.as_mut().unwrap().keeps_on_drift = false), Obstacle::Unattested),
        ];
        for (change, expected) in cases {
            let mut p = clean();
            change(&mut p);
            assert_eq!(preview_obstacles(&p, true), [expected]);
        }
    }

    #[test]
    fn release_les_textes_disent_l_obstacle_en_anglais() {
        assert_eq!(obstacle_text(&Obstacle::Untracked(2)), "2 untracked files");
        assert_eq!(obstacle_text(&Obstacle::Untracked(1)), "1 untracked file");
        assert!(obstacle_text(&Obstacle::Unattested).contains("does not attest"));
        assert!(kept_text(KeptReason::Changed, Some(" notes.md ")).ends_with("(notes.md)"));
    }

    /// US54 : l'annonce se lit dans le statut, distincte des méthodes. Un statut de Kernel publié
    /// (sans annonce) ne la donne pas ; Bash jamais ; l'annonce exacte, seule, la donne.
    #[test]
    fn release_l_annonce_se_lit_dans_le_statut_et_jamais_par_defaut() {
        use crate::harness::{HarnessStatus, SessionProtocols};
        use serde_json::json;
        let read = |v: serde_json::Value| SessionProtocols::from_status(&serde_json::from_value::<HarnessStatus>(v).unwrap());
        let published = json!({"available":true, "rpcProtocol":4, "version":"0.6.8+9a6a084", "turnEditProtocol":1});
        assert_eq!(read(published.clone()).worktree_release_protocol, None);
        let mut announced = published;
        announced["worktreeReleaseProtocol"] = json!(RELEASE_PROTOCOL);
        assert_eq!(read(announced.clone()).worktree_release_protocol, Some(RELEASE_PROTOCOL));
        announced["version"] = json!("orcharness-bash 0.5.2");
        assert_eq!(read(announced).worktree_release_protocol, None);
        let mut s = AgentsStore::empty();
        s.link = HarnessLink::Ready;
        s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD].into_iter().map(String::from).collect());
        assert!(!release_guaranteed(&s));
        assert_eq!(capability_obstacle(&s), Some(Obstacle::Unattested));
        s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL);
        assert!(release_guaranteed(&s));
        assert_eq!(capability_obstacle(&s), None);
    }

    /// US54 : une annonce de libération mal typée vaut une absence d'annonce. Le statut reste lu
    /// en entier : les autres capacités (changement de moteur, décisions de plan…) ne bougent pas.
    #[test]
    fn release_une_annonce_mal_typee_vaut_absence_et_le_statut_reste_lu() {
        use crate::harness::{HarnessStatus, SessionProtocols};
        use serde_json::{Value, json};
        let base = json!({"available":true, "rpcProtocol":4, "version":"0.6.8+9a6a084",
            "engineSwitchProtocol":1, "planDecisionProtocol":1, "turnEditProtocol":1});
        let control: HarnessStatus = serde_json::from_value(base.clone()).expect("statut de référence");
        // `{"$serde_json::private::RawValue":"1"}` : avec la fonctionnalité `raw_value` de
        // serde_json, une lecture via `Value` le prend pour l'entier 1 ; c'est un objet.
        let raw_object = json!({"$serde_json::private::RawValue": "1"});
        let bad = [json!(true), json!(false), json!("1"), json!(1.0), json!(-1), json!(0), json!(2), json!(4_294_967_297u64), Value::Null, json!([1]), json!({"v":1}), raw_object];
        for value in bad.into_iter().map(Some).chain([None]) {
            let mut raw = base.clone();
            if let Some(v) = value.clone() {
                raw["worktreeReleaseProtocol"] = v;
            }
            let status = serde_json::from_value::<HarnessStatus>(raw).unwrap_or_else(|e| panic!("{value:?} : statut illisible ({e})"));
            assert_eq!(status.engine_switch_protocol, Some(1), "{value:?}");
            let protocols = SessionProtocols::from_status(&status);
            assert_ne!(protocols.worktree_release_protocol, Some(RELEASE_PROTOCOL), "{value:?}");
            assert_eq!(
                SessionProtocols { worktree_release_protocol: None, ..protocols.clone() },
                SessionProtocols::from_status(&control),
                "{value:?} : les autres capacités changent"
            );
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD].into_iter().map(String::from).collect());
            s.session_protocols = protocols;
            assert!(!release_guaranteed(&s), "{value:?}");
            assert_eq!(capability_obstacle(&s), Some(Obstacle::Unattested), "{value:?}");
        }
        let mut announced = base;
        announced["worktreeReleaseProtocol"] = json!(1);
        let status: HarnessStatus = serde_json::from_value(announced).expect("statut annoncé");
        assert_eq!(SessionProtocols::from_status(&status).worktree_release_protocol, Some(RELEASE_PROTOCOL));
    }

    /// US54 · R02 : l'annonce lue depuis le texte JSON, sans `Value` intermédiaire. Seul l'entier
    /// littéral `1` annonce ; l'objet `RawValue`, un objet ordinaire, un tableau, une chaîne ne
    /// l'annoncent pas, et le reste du statut est lu (y compris le champ qui suit l'annonce).
    #[test]
    fn release_l_annonce_lue_du_texte_n_accepte_qu_un_entier_litteral() {
        use crate::harness::{HarnessStatus, SessionProtocols};
        let text = |v: &str| {
            format!(r#"{{"available":true,"rpcProtocol":4,"version":"0.6.8+9a6a084","worktreeReleaseProtocol":{v},"engineSwitchProtocol":1}}"#)
        };
        for value in [r#"{"$serde_json::private::RawValue":"1"}"#, r#"{"v":1}"#, "[1]", r#""1""#, "true", "1.0", "-1", "null", "4294967297"] {
            let status = serde_json::from_str::<HarnessStatus>(&text(value)).unwrap_or_else(|e| panic!("{value} : statut illisible ({e})"));
            assert_eq!(status.engine_switch_protocol, Some(1), "{value}");
            assert_eq!(SessionProtocols::from_status(&status).worktree_release_protocol, None, "{value}");
        }
        let status: HarnessStatus = serde_json::from_str(&text("1")).expect("statut annoncé");
        assert_eq!(SessionProtocols::from_status(&status).worktree_release_protocol, Some(RELEASE_PROTOCOL));
    }
}
