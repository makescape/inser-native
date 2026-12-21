//! US21 · Libérer la copie gérée d'une session sans perdre son résultat (FR-021, AC-21.1 à .3).
//!
//! Trois décisions séparées : archiver le fil (`AgentsStore::archive_session`, aucune copie
//! touchée), libérer la copie (ici), supprimer la session (`harness_delete`, jamais appelé
//! d'ici). Le fil, ses reçus et son catalogue ne dépendent pas du dossier.
//!
//! Parcours : capacités annoncées explicitement → aperçu (lecture seule) → confirmation fraîche
//! → nettoyages approuvés des actions de projet, attendus (US20, `ProjectActions::prepare_release` ;
//! une action en cours, à vérifier ou un nettoyage inachevé garde la copie : [`Obstacle::ProjectActions`])
//! → fermeture des terminaux détenus (`AgentsStore::release_session`) → nouvelle vérification →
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

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};

use super::settled_mark;
use crate::harness::release::{
    KeptReason, PREVIEW_METHOD, RELEASE_METHOD, ReleaseCall, ReleasePreview, ReleasePreviewCall, ReleaseReceipt, ReleaseReply,
};
use crate::harness::{HarnessResult, Placement, TaskState, harness_client};
use crate::review::copy::is_lost;
use crate::review::terminals::project_actions::{CloseReadiness, ProjectActions};
use crate::store::{AgentsStore, HarnessLink};
use crate::toasts::{ToastOptions, Tone, toast};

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
    NotClosed,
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
    Tracked(usize),
    Untracked(usize),
    Submodules(usize),
    Links(usize),
    Unrecoverable(usize),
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
        Obstacle::Unsaved(n) => {
            let s = plural(*n);
            tr_format!("{n} recovery point{s} not saved", "{n} point{s} de reprise non sauvegardé{s}")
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
    match detail.map(str::trim).filter(|d| !d.is_empty()) {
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

/// Ce que la fenêtre sait d'elle-même : session, placement, fermeture, décision, autre fenêtre.
pub fn local_obstacles(s: &AgentsStore, id: &str) -> Vec<Obstacle> {
    let Some(task) = s.tasks.get(id) else { return vec![Obstacle::UnknownSession] };
    let mut out = vec![];
    if s.meta.get(id).and_then(|m| m.placement) == Some(Placement::Folder) {
        out.push(Obstacle::DirectFolder);
    }
    if task.state != TaskState::Closed {
        out.push(Obstacle::NotClosed);
    }
    if s.waiting(id) {
        out.push(Obstacle::Waiting);
    }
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

/// Ce que l'aperçu montre et qui empêche la libération. Les fichiers ignorés sont montrés
/// (supprimés avec la copie) sans bloquer ; leur apparition après l'aperçu périme le jeton.
pub fn preview_obstacles(p: &ReleasePreview) -> Vec<Obstacle> {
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
        (p.unrecoverable.len(), Obstacle::Unrecoverable),
        (p.recovery.iter().filter(|r| !r.saved).count(), Obstacle::Unsaved),
        (p.shared_with.len(), Obstacle::Shared),
    ];
    out.extend(counts.into_iter().filter(|(n, _)| *n > 0).map(|(n, make)| make(n)));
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
    /// L'aperçu montré ; `None` dès qu'il ne vaut plus.
    pub preview: Option<ReleasePreview>,
    /// Heure locale de lecture de l'aperçu.
    pub read_at_ms: i64,
    /// L'état de la session à la lecture de l'aperçu ([`settled_mark`]).
    pub mark: Option<String>,
    pub obstacles: Vec<Obstacle>,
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

static EMPTY: std::sync::LazyLock<ReleaseSlot> = std::sync::LazyLock::new(ReleaseSlot::default);

fn joined(obstacles: &[Obstacle]) -> Option<String> {
    (!obstacles.is_empty()).then(|| obstacles.iter().map(obstacle_text).collect::<Vec<_>>().join(" · "))
}

impl WorktreeReleases {
    pub fn global(cx: &mut App) -> Entity<WorktreeReleases> {
        if cx.try_global::<ReleasesGlobal>().is_none() {
            let entity = cx.new(|_| WorktreeReleases::default());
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

    fn busy(&self, id: &str) -> bool {
        matches!(self.slot(id).step, Step::Reading | Step::Closing | Step::Releasing)
    }

    /// Demande (ou redemande) l'aperçu. Sans capacité ou devant un obstacle local, rien ne part.
    pub fn preview(&mut self, id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.busy(id) {
            return Task::ready(());
        }
        let blocked: Vec<Obstacle> = {
            let s = AgentsStore::global(cx);
            let s = s.read(cx);
            capability_obstacle(s).into_iter().chain(local_obstacles(s, id)).collect()
        };
        if !blocked.is_empty() {
            self.patch(
                id,
                |s| {
                    s.step = Step::Idle;
                    s.preview = None;
                    s.notice = None;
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
                s.preview = None;
            },
            cx,
        );
        let call = harness_client(cx).worktree_release_preview(ReleasePreviewCall { task_id: id.to_string() });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |r, cx| r.read_done(&id, result, cx));
        })
    }

    fn read_done(&mut self, id: &str, result: HarnessResult<ReleasePreview>, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let (mark, local) = {
            let s = store.read(cx);
            (settled_mark(s, id), local_obstacles(s, id))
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
                    let notice = released_text(&receipt.path);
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
                for o in preview_obstacles(&p) {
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
        let mut out: Vec<Obstacle> = capability_obstacle(s).into_iter().chain(local_obstacles(s, id)).collect();
        out.extend(actions_obstacle(id, cx));
        for o in preview_obstacles(p) {
            if !out.contains(&o) {
                out.push(o);
            }
        }
        let fresh = slot.mark.as_deref() == Some(settled_mark(s, id).as_str())
            && crate::now_ms().saturating_sub(slot.read_at_ms) <= PREVIEW_TTL_MS;
        if !fresh {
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
        let preparing = ProjectActions::try_global(cx).map(|a| a.update(cx, |a, cx| a.prepare_release(id, cx)));
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            if let Some(preparing) = preparing {
                preparing.await;
            }
            // Les terminaux que la fenêtre tient dans la copie : fermés, et attendus, avant l'appel.
            let Ok(Some(closing)) = this.update(cx, |r, cx| r.close_held(&id, generation, cx)) else { return };
            closing.await;
            let Ok(Some(call)) = this.update(cx, |r, cx| r.send(&id, generation, cx)) else { return };
            let result = call.await;
            let reread = this.update(cx, |r, cx| r.sent_done(&id, &p.path, result, cx));
            if let Ok(Some(read)) = reread {
                read.await;
            }
        })
    }

    /// Après les nettoyages : revérifie (actions de projet comprises), puis ferme les terminaux
    /// détenus. `None` : abandonné ou bloqué, rien n'est fermé.
    fn close_held(&mut self, id: &str, generation: u64, cx: &mut Context<Self>) -> Option<Task<()>> {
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
        Some(AgentsStore::global(cx).update(cx, |s, cx| s.release_session(id, cx)))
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
        self.patch(
            id,
            |s| {
                s.step = Step::Releasing;
                s.sent += 1;
            },
            cx,
        );
        Some(harness_client(cx).worktree_release(ReleaseCall { task_id: id.to_string(), preview_token: token }))
    }

    /// La réponse : libérée, conservée, ou incertaine (rend la relecture à attendre).
    fn sent_done(&mut self, id: &str, path: &str, result: HarnessResult<ReleaseReply>, cx: &mut Context<Self>) -> Option<Task<()>> {
        match result {
            Ok(ReleaseReply::Released { receipt }) if receipt.path == path => {
                let notice = released_text(&receipt.path);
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
                if let Some(blocked) = capability_obstacle(capability) {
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

fn released_text(path: &str) -> String {
    tr_format!(
        "Worktree freed · {path}. The thread and its receipts stay available.",
        "Copie libérée · {path}. Le fil et ses reçus restent disponibles."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::release::{ActivityKind, HostGuarantees, RecoveryPoint, ReleaseActivity};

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

    /// Chaque élément à perdre bloque ; les fichiers ignorés seuls sont montrés sans bloquer ;
    /// sans jeton ou garantie complète, la copie est conservée.
    #[test]
    fn release_chaque_risque_bloque_et_l_attestation_est_exigee() {
        assert!(preview_obstacles(&clean()).is_empty());
        let mut p = clean();
        p.ignored.push("target/".into());
        assert!(preview_obstacles(&p).is_empty());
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
            assert_eq!(preview_obstacles(&p), [expected]);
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
