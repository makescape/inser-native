//! Appliquer, restaurer, bifurquer, publier, rebaser (port de `review/actions.ts`, lot 4, AC-4.3,
//! AC-4.5), d'après Codescape (`review/actions.rs`) : chaque action est confirmée d'abord, avec
//! ce qu'elle écrira ; jamais pendant un tour ; si un tour s'est terminé depuis l'ouverture de la
//! confirmation, ce qui est montré est relu et la confirmation redemandée. Un refus du harness
//! reste tel quel avec « Réessayer » (ou le choix qui le lève : publier quand même, poser les
//! conflits) ; une réponse perdue fait relire l'état avant tout nouvel essai ; rien n'est annoncé
//! réussi sans réponse.
//!
//! Store : [`ReviewActions`] (`useReviewActions`), global ; événement [`ReviewActionsEvent`].

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use std::collections::HashMap;

use futures::future::join_all;
use gpui_kit::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};

use super::copy::{
    Ask, FlagState, RefusalNext, Workspace, applied_text, as_published, as_rebased, blocked_reason, checkpoint_arg,
    checkpoint_turns, flag_state, is_lost, lost_text, published_notice, read_refusal_for_rpc, rebased_text, restored_text,
    workspace_of,
};
use super::files::TaskFiles;
use super::publication::{publish_blocked, receipt_of};
use crate::harness::{
    ForkCall, ForkView, JournalCall, JournalEvent, PublishCall, RebaseCall, RestoreCall, TaskCall, fresh_task_id, harness_client,
};
use crate::store::{AgentsStore, ChangesSlot, HarnessLink, PrHeadRead};
use crate::toasts::{ToastAction, ToastOptions, Tone};

/// US21 · Libérer la copie gérée d'une session fermée : aperçu, fermeture des terminaux,
/// confirmation fraîche, contrôle de l'hôte au moment de l'effet, relecture après un doute.
#[path = "release.rs"]
pub mod release;
/// US32 · T160 : le contrat d'application d'un essai comparé (hôte réel bloquant, double).
pub mod apply_host;
/// US32 · T158 et T160 : choix, aperçu figé et application locale du favori d'une comparaison.
pub mod comparison_apply;

/// Le refus du dernier essai, tel quel ; `lost` : réponse perdue, l'état est relu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionError {
    pub text: String,
    pub lost: bool,
}

/// Ce que « Annuler » remet : un retour, ou une reprise (rebase).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UndoOf {
    #[default]
    Restore,
    Rebase,
}

/// L'état des actions d'une session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActionSlot {
    /// L'action en attente de confirmation.
    pub ask: Option<Ask>,
    /// L'état de la session quand la confirmation s'est ouverte ([`settled_mark`]).
    pub asked_on: Option<String>,
    pub acting: bool,
    pub error: Option<ActionError>,
    /// L'état est relu après une réponse perdue : « Réessayer » attend la fin.
    pub rereading: bool,
    /// Ce que la dernière action a fait, jusqu'à la suivante.
    pub notice: Option<String>,
    /// Ce que la dernière action laisse à vérifier (pull request non ouverte, recherche incomplète).
    pub warning: Option<String>,
    /// L'adresse que la dernière action a donnée (pull request) : libellé et adresse, copiée d'un clic.
    pub link: Option<(String, String)>,
    /// La sauvegarde du dernier retour : « Annuler la restauration » (ou « le rebase ») la remet.
    pub undo: Option<String>,
    pub undo_of: UndoOf,
    /// L'id de la copie en cours de confirmation : le même à chaque essai.
    pub fork_id: Option<String>,
    /// Les tours qui ont un checkpoint ; `None` : pas encore lus.
    pub checkpoints: Option<Vec<i64>>,
    pub checkpoints_error: Option<String>,
    pub workspace: Option<Workspace>,
    /// La dernière publication et la dernière reprise de la session, lues au journal.
    pub published: Option<JournalEvent>,
    published_scope: Option<PrHeadRead>,
    pub rebased: Option<JournalEvent>,
}

static EMPTY: std::sync::LazyLock<ActionSlot> = std::sync::LazyLock::new(ActionSlot::default);

/// L'état des actions de `task_id` ; jamais ouvertes : un état vide.
pub fn slot_of<'a>(slots: &'a HashMap<String, ActionSlot>, task_id: &str) -> &'a ActionSlot {
    slots.get(task_id).unwrap_or(&EMPTY)
}

/// L'état de la session vu par la confirmation : un tour fini depuis le change.
pub fn settled_mark(store: &AgentsStore, task_id: &str) -> String {
    let task = store.tasks.get(task_id).map(|t| (t.state, &t.repo));
    let seq = store.logs.get(task_id).and_then(|l| l.entries.last()).map_or(0, |e| e.seq);
    let source = store.changes.get(task_id).and_then(ChangesSlot::data)
        .map(|d| (&d.repo, &d.base, &d.checkpoint, &d.applied));
    let revisions = (store.epoch, store.transcript_revision(task_id), store.changes_revision(task_id));
    format!("{task:?}|{seq}|{source:?}|{revisions:?}")
}

/// US32 · T160 : pourquoi « Appliquer au projet » n'est pas proposé pour un essai comparé.
pub fn comparison_trial_refusal() -> &'static str {
    tr(
        "This session is a trial of a comparison. Choose it in the comparison, review its diff, then apply it from there. Nothing was sent.",
        "Cette session est un essai d’une comparaison. Retiens-la dans la comparaison, relis son diff, puis applique-la depuis la comparaison. Rien n’a été envoyé.",
    )
}

/// Les actions d'une session ont changé (`task_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewActionsEvent {
    Changed(String),
}

/// Le store des actions de la colonne.
#[derive(Debug, Default)]
pub struct ReviewActions {
    pub slots: HashMap<String, ActionSlot>,
}

impl EventEmitter<ReviewActionsEvent> for ReviewActions {}

struct ReviewActionsGlobal(Entity<ReviewActions>);
impl Global for ReviewActionsGlobal {}

/// Le résultat d'une action confirmée.
enum Done {
    Applied(crate::harness::Applied, String),
    Restored(crate::harness::CheckpointRestored),
    Published(Box<crate::harness::Published>),
    Rebased(crate::harness::Rebased),
    Forked(ForkView),
}

impl ReviewActions {
    pub fn init(cx: &mut App) {
        if cx.try_global::<ReviewActionsGlobal>().is_none() {
            let actions = cx.new(|_| ReviewActions::default());
            cx.set_global(ReviewActionsGlobal(actions));
        }
    }

    pub fn global(cx: &mut App) -> Entity<ReviewActions> {
        Self::init(cx);
        cx.global::<ReviewActionsGlobal>().0.clone()
    }

    pub fn slot(&self, task_id: &str) -> &ActionSlot {
        slot_of(&self.slots, task_id)
    }

    fn patch(&mut self, task_id: &str, change: impl FnOnce(&mut ActionSlot), cx: &mut Context<Self>) {
        change(self.slots.entry(task_id.to_string()).or_default());
        cx.emit(ReviewActionsEvent::Changed(task_id.to_string()));
        cx.notify();
    }

    /// L’ordre du journal prime sur celui des réponses. Une lecture vide
    /// concurrente ne retire pas un reçu déjà connu de la même session.
    fn observe_publication(&mut self, task_id: &str, scope: PrHeadRead, event: Option<JournalEvent>, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let slot = self.slot(task_id);
        if !scope.same_session(s) || event.as_ref().is_some_and(|e| e.task_id != task_id || e.kind != "task.changes_published") {
            return;
        }
        if slot.published_scope.as_ref().is_some_and(|previous| previous.same_session(s))
            && slot.published.as_ref().is_some_and(|old| event.as_ref().is_none_or(|new| new.seq <= old.seq))
        {
            return;
        }
        if let Some(published) = AgentsStore::published_pr(event.as_ref()) {
            store.update(cx, |s, cx| s.note_publication(task_id, &published, cx));
        }
        if event.is_none() && self.slot(task_id).published.is_none() { return; }
        self.patch(task_id, |slot| {
            slot.published = event;
            slot.published_scope = Some(scope);
        }, cx);
    }

    /// Lit les checkpoints, le dossier de la session, sa dernière publication et sa dernière
    /// reprise (journal).
    pub fn load(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        if store.read(cx).is_bash() {
            return Task::ready(());
        }
        let client = harness_client(cx);
        let (repo, placement) = {
            let s = store.read(cx);
            (s.tasks.get(task_id).map(|t| t.repo.clone()), s.meta.get(task_id).and_then(|m| m.placement))
        };
        let journal = |kind: &str, limit: u32| {
            client.journal(JournalCall { limit, kind: Some(kind.to_string()), task_id: Some(task_id.to_string()), ..Default::default() })
        };
        let checkpoints = journal("checkpoint.created", 200);
        let key = store.read(cx).preview.task_key();
        let created = journal("task.created", 1);
        let scope = store.read(cx).pr_head_read(task_id);
        let published = journal("task.changes_published", 1);
        let rebased = journal("task.rebased", 1);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let mut preview_cx = cx.clone();
            let created = async {
                let result = created.await;
                if let Ok(events) = &result {
                    store.update(&mut preview_cx, |s, cx| s.preview.remember_page(key, events, cx)).await;
                }
                result
            };
            let receipt = async {
                if let Ok(events) = published.await {
                    let _ = this.update(cx, |a, cx| a.observe_publication(&task_id, scope, events.into_iter().next(), cx));
                }
            };
            let (checkpoints, created, (), rebased) = futures::join!(checkpoints, created, receipt, rebased);
            // `None` : illisible, ce qui était lu reste.
            let latest = |r: Result<Vec<JournalEvent>, String>| r.ok().map(|e| e.into_iter().next());
            let (created, rebased) = (latest(created), latest(rebased));
            let _ = this.update(cx, |a, cx| {
                a.patch(
                    &task_id,
                    |slot| {
                        match checkpoints {
                            Ok(events) => {
                                slot.checkpoints = Some(checkpoint_turns(&events));
                                slot.checkpoints_error = None;
                            }
                            Err(e) => slot.checkpoints_error = Some(e),
                        }
                        slot.workspace = repo.and_then(|r| workspace_of(created.flatten().as_ref(), &r, placement));
                        if let Some(r) = rebased {
                            slot.rebased = r;
                        }
                    },
                    cx,
                );
            });
        })
    }

    /// Ouvre la confirmation de `ask`.
    pub fn open(&mut self, task_id: &str, ask: Ask, cx: &mut Context<Self>) {
        if self.slot(task_id).acting || AgentsStore::global(cx).read(cx).is_bash() {
            return;
        }
        let mark = settled_mark(AgentsStore::global(cx).read(cx), task_id);
        // Une nouvelle copie : un nouvel id ; le même tant que cette confirmation reste ouverte.
        let fork_id = matches!(ask, Ask::Fork { .. }).then(fresh_task_id);
        self.patch(
            task_id,
            |s| {
                s.ask = Some(ask);
                s.asked_on = Some(mark);
                s.error = None;
                s.notice = None;
                s.warning = None;
                s.link = None;
                s.fork_id = fork_id;
            },
            cx,
        );
    }

    /// Change les champs de la publication en cours de confirmation (branche, message).
    /// US15 : après une réponse perdue, branche et message restent ceux de l'essai incertain ;
    /// un nouvel essai ne peut viser une autre branche.
    pub fn edit(&mut self, task_id: &str, branch: Option<String>, message: Option<String>, cx: &mut Context<Self>) {
        let slot = self.slot(task_id);
        if !matches!(slot.ask, Some(Ask::Publish { .. })) || slot.acting || slot.error.as_ref().is_some_and(|e| e.lost) {
            return;
        }
        self.patch(
            task_id,
            |s| {
                if let Some(Ask::Publish { branch: b, message: m, .. }) = &mut s.ask {
                    if let Some(branch) = branch {
                        *b = branch;
                    }
                    if let Some(message) = message {
                        *m = message;
                    }
                }
            },
            cx,
        );
    }

    pub fn cancel(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if !self.slot(task_id).acting {
            self.patch(
                task_id,
                |s| {
                    s.ask = None;
                    s.error = None;
                    s.fork_id = None;
                },
                cx,
            );
        }
    }

    pub fn dismiss_notice(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.patch(
            task_id,
            |s| {
                s.notice = None;
                s.warning = None;
                s.link = None;
            },
            cx,
        );
    }

    /// Relit ce que la colonne montre de la session : changements, checkpoints, fichiers (et le fil).
    fn reread(&mut self, task_id: &str, transcript: bool, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        let mut reads = vec![store.update(cx, |s, cx| s.load_changes(task_id, cx)), self.load(task_id, cx)];
        if transcript {
            reads.push(store.update(cx, |s, cx| s.load_transcript(task_id, true, cx)));
        }
        let files = TaskFiles::global(cx);
        if files.read(cx).tasks.contains_key(task_id) {
            reads.push(files.update(cx, |f, cx| f.refresh(task_id, cx)));
        }
        cx.spawn(async move |_, _| {
            join_all(reads).await;
        })
    }

    /// Une publication ou une reprise dont la réponse s'est perdue : le journal la montre si elle
    /// a eu lieu depuis `since`.
    fn find_delivered(&mut self, task_id: &str, publish: bool, since: i64, cx: &mut Context<Self>) -> bool {
        let slot = self.slot(task_id);
        let event = if publish { slot.published.clone() } else { slot.rebased.clone() };
        let Some(event) = event.filter(|e| e.seq > since) else { return false };
        if publish {
            let Some(p) = as_published(&event) else { return false };
            let (notice, link, warning) = published_notice(&p);
            self.patch(
                task_id,
                |s| {
                    s.notice = Some(notice);
                    s.link = link.map(|(l, u)| (l.to_string(), u));
                    s.warning = warning;
                },
                cx,
            );
        } else {
            let Some(r) = as_rebased(&event) else { return false };
            self.patch(
                task_id,
                |s| {
                    s.notice = Some(rebased_text(&r.new_base, &r.changes, &r.conflicts));
                    s.undo = Some(r.backup.clone());
                    s.undo_of = UndoOf::Rebase;
                },
                cx,
            );
        }
        true
    }

    fn forked(&mut self, task_id: &str, fork_id: &str, turn: i64, cx: &mut Context<Self>) {
        let origin = if turn == 0 {
            tr("at the start of the session", "du départ de la session").to_owned()
        } else {
            tr_format!("at turn {turn}", "du tour {turn}")
        };
        let notice = tr_format!(
            "Session forked {origin}. It appears as closed in the session list.",
            "Session bifurquée {origin} : elle est fermée dans la liste."
        );
        self.patch(task_id, |s| s.notice = Some(notice), cx);
        let from = task_id.to_string();
        let id = fork_id.to_string();
        let action = ToastAction::new(tr("Open", "Ouvrir"), move |cx: &mut App| {
            let store = AgentsStore::global(cx);
            store.update(cx, |s, cx| s.open_related_session(&from, &id, cx));
        });
        crate::toasts::toast(cx, tr("Session forked", "Session bifurquée"), Tone::Success, ToastOptions { action: Some(action), ..Default::default() });
    }

    /// Vérifier avant de toucher aux terminaux, puis au moment de lancer la commande.
    fn can_confirm(&mut self, store: &Entity<AgentsStore>, task_id: &str, cx: &mut Context<Self>) -> bool {
        let s = store.read(cx);
        // US32 · T160 : un essai comparé travaille dans sa copie ; `harness_apply_changes` ne prend
        // que la tâche, ne vise pas le projet relu et refuse ce cas. Jamais appelé pour lui.
        let trial = matches!(self.slot(task_id).ask, Some(Ask::Apply)) && s.comparison_of_task(task_id, cx).is_some();
        let blocked = if trial {
            Some(comparison_trial_refusal())
        } else if s.is_bash() {
            Some(tr("The diff is read-only with Orcharness Bash.", "Le diff est en lecture seule avec Orcharness Bash."))
        } else if s.link != HarnessLink::Ready {
            Some(tr("Lost connection to the harness. Reconnect before confirming.", "Lien avec le harness interrompu. Reconnecte-le avant de confirmer."))
        } else if let Some(task) = s.tasks.get(task_id) {
            let state = format!("{:?}", task.state).to_lowercase();
            blocked_reason(Some(&state), s.pending_requests(task_id), false).or_else(|| {
                (!matches!(s.changes.get(task_id),
                    Some(ChangesSlot::Ready { data }) if data.state == crate::harness::ChangesState::Ready)
                ).then_some(tr("Changes are out of date. Reload them before confirming.", "Les changements ne sont pas à jour. Recharge-les avant de confirmer."))
            })
        } else {
            Some(tr("This session is no longer available.", "Cette session n'est plus disponible."))
        };
        if let Some(blocked) = blocked {
            self.patch(task_id, |s| {
                s.acting = false;
                s.error = Some(ActionError { text: blocked.into(), lost: false });
            }, cx);
            return false;
        }
        let mark = settled_mark(s, task_id);
        if Some(&mark) != self.slot(task_id).asked_on.as_ref() {
            self.patch(
                task_id,
                |s| {
                    s.acting = false;
                    s.asked_on = Some(mark);
                    s.error = Some(ActionError {
                        text: tr(
                            "A turn ended or changes were refreshed. Review the diff again before confirming.",
                            "Un tour s'est terminé depuis l'ouverture ou les changements ont été actualisés. Relis le diff puis confirme à nouveau.",
                        ).into(),
                        lost: false,
                    });
                },
                cx,
            );
            self.reread(task_id, false, cx).detach();
            return false;
        }
        true
    }

    /// Lance l'action confirmée (ou la relance : « Réessayer »).
    pub fn confirm(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let slot = self.slot(task_id).clone();
        let Some(ask) = slot.ask.clone() else { return Task::ready(()) };
        if slot.acting || slot.rereading {
            return Task::ready(());
        }
        let store = AgentsStore::global(cx);
        if !self.can_confirm(&store, task_id, cx) {
            return Task::ready(());
        }
        let s = store.read(cx);
        // US15 : la capacité `changes.publish` connue, et jamais un second commit ni push.
        if matches!(ask, Ask::Publish { .. }) {
            let flag = flag_state(s.flags.flags.as_deref(), "changes.publish");
            let known = slot.published.as_ref().and_then(|e| receipt_of(e, task_id));
            if let Some(reason) = publish_blocked(flag, known.as_ref()) {
                self.patch(task_id, |s| s.error = Some(ActionError { text: reason, lost: false }), cx);
                return Task::ready(());
            }
        }
        let scope = s.pr_head_read(task_id);
        let title = s.title_of(task_id);
        let repo = s.changes[task_id].data().expect("diff validé").repo.clone();
        self.patch(
            task_id,
            |s| {
                s.acting = true;
                s.error = None;
                s.notice = None;
                s.warning = None;
                s.link = None;
            },
            cx,
        );
        let client = harness_client(cx);
        let key = store.read(cx).preview.task_key();
        let fork_id = slot.fork_id.clone().unwrap_or_else(fresh_task_id);
        // Ce que le journal montrait avant l'essai : une réponse perdue se reconnaît à ce qui s'y ajoute.
        let since = match ask {
            Ask::Publish { .. } => slot.published.as_ref().map_or(0, |e| e.seq),
            Ask::Rebase { .. } => slot.rebased.as_ref().map_or(0, |e| e.seq),
            _ => 0,
        };
        // Restaurer et rebaser réécrivent le dossier : ses terminaux sont fermés, et attendus, avant.
        let release = matches!(ask, Ask::Restore { .. } | Ask::Undo { .. } | Ask::Rebase { .. })
            .then(|| store.update(cx, |s, cx| s.release_session(task_id, cx)));
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            if let Some(release) = release {
                release.await;
            }
            // US15 : le journal relu au clic, car une autre fenêtre a pu publier depuis la
            // dernière lecture. Illisible : rien ne part, l'incertitude reste affichée.
            if matches!(ask, Ask::Publish { .. }) {
                let read = client
                    .journal(JournalCall {
                        limit: 1,
                        kind: Some("task.changes_published".into()),
                        task_id: Some(task_id.clone()),
                        ..Default::default()
                    })
                    .await;
                let refusal = match read {
                    Ok(events) => events.into_iter().next().and_then(|event| {
                        let receipt = receipt_of(&event, &task_id)?;
                        publish_blocked(FlagState::Unknown, Some(&receipt)).map(|reason| (reason, Some(event)))
                    }),
                    Err(e) => Some((
                        tr_format!(
                            "Earlier publications of this session couldn’t be checked ({e}). Nothing was sent.",
                            "Les publications précédentes de la session n’ont pas pu être vérifiées ({e}). Rien n’est parti."
                        ),
                        None,
                    )),
                };
                if let Some((reason, event)) = refusal {
                    let _ = this.update(cx, |a, cx| {
                        if event.is_some() {
                            a.observe_publication(&task_id, scope, event, cx);
                        }
                        a.patch(
                            &task_id,
                            |s| {
                                s.acting = false;
                                s.error = Some(ActionError { text: reason, lost: false });
                            },
                            cx,
                        )
                    });
                    return;
                }
            }
            // Une décision, une nouvelle lecture ou une rupture du lien peut être arrivée
            // pendant la fermeture des terminaux ou avant le premier réveil de la tâche.
            if !matches!(this.update(cx, |a, cx| a.can_confirm(&store, &task_id, cx)), Ok(true)) {
                return;
            }
            let t = task_id.clone();
            let outcome: Result<Done, String> = match &ask {
                Ask::Apply => {
                    let project = repo.split(['\\', '/']).rfind(|p| !p.is_empty()).unwrap_or(&repo).to_string();
                    client.apply_changes(TaskCall::new(&t)).await.map(|a| Done::Applied(a, project))
                }
                Ask::Restore { turn } => client.restore_checkpoint(RestoreCall { task_id: t, checkpoint: checkpoint_arg(*turn) }).await.map(Done::Restored),
                Ask::Undo { backup, .. } => client.restore_checkpoint(RestoreCall { task_id: t, checkpoint: backup.clone() }).await.map(Done::Restored),
                Ask::Publish { branch, message, allow_tainted } => client
                    .publish_changes(PublishCall {
                        branch: Some(branch.trim().to_string()).filter(|b| !b.is_empty()),
                        message: Some(message.trim().to_string()).filter(|m| !m.is_empty()),
                        title: (title != t).then(|| title.clone()),
                        allow_tainted: *allow_tainted,
                        task_id: t,
                    })
                    .await
                    .map(|p| Done::Published(Box::new(p))),
                Ask::Rebase { with_conflicts } => {
                    client.rebase_task(RebaseCall { task_id: t, with_conflicts: *with_conflicts }).await.map(Done::Rebased)
                }
                Ask::Fork { turn } => client
                    .fork_task(ForkCall { task_id: t, checkpoint: checkpoint_arg(*turn), fork_id: fork_id.clone() })
                    .await
                    .map(Done::Forked),
            };
            match outcome {
                Ok(done) => Self::succeeded(&this, &store, &task_id, &ask, done, cx).await,
                Err(reason) => Self::refused(&this, &store, client, key, &task_id, &ask, reason, &fork_id, since, cx).await,
            }
        })
    }

    async fn succeeded(this: &WeakEntity<Self>, store: &Entity<AgentsStore>, task_id: &str, ask: &Ask, done: Done, cx: &mut AsyncApp) {
        let reread = this.update(cx, |a, cx| {
            match done {
                Done::Applied(applied, project) => {
                    a.patch(
                        task_id,
                        |s| {
                            s.acting = false;
                            s.ask = None;
                            s.notice = Some(applied_text(&applied, &project));
                        },
                        cx,
                    );
                    Some(a.reread(task_id, false, cx))
                }
                Done::Restored(restored) => {
                    let n = restored.files.len();
                    let notice = match ask {
                        Ask::Undo { rebase: true, .. } => {
                            let s = if n > 1 || (n == 0 && !is_fr()) { "s" } else { "" };
                            tr_format!(
                                "Rebase undone. Folder restored · {n} file{s} rewritten or removed.",
                                "Rebase annulé : le dossier a repris son état d'avant · {n} fichier{s} réécrit{s} ou retiré{s}."
                            )
                        }
                        Ask::Undo { .. } => restored_text(None, n),
                        Ask::Restore { turn } => restored_text(Some(*turn), n),
                        _ => String::new(),
                    };
                    let undo = (!matches!(ask, Ask::Undo { .. })).then(|| restored.backup.clone());
                    a.patch(
                        task_id,
                        |s| {
                            s.acting = false;
                            s.ask = None;
                            s.notice = Some(notice);
                            // Annuler un retour ne s'annule pas d'ici.
                            s.undo = undo;
                            s.undo_of = UndoOf::Restore;
                        },
                        cx,
                    );
                    Some(a.reread(task_id, true, cx))
                }
                Done::Published(p) => {
                    let (notice, link, warning) = published_notice(&p);
                    a.patch(
                        task_id,
                        |s| {
                            s.acting = false;
                            s.ask = None;
                            s.notice = Some(notice);
                            s.link = link.map(|(l, u)| (l.to_string(), u));
                            s.warning = warning;
                        },
                        cx,
                    );
                    Some(a.reread(task_id, false, cx))
                }
                Done::Rebased(r) => {
                    a.patch(
                        task_id,
                        |s| {
                            s.acting = false;
                            s.ask = None;
                            s.notice = Some(rebased_text(&r.new_base, &r.changes, &r.conflicts));
                            s.undo = Some(r.backup.clone());
                            s.undo_of = UndoOf::Rebase;
                        },
                        cx,
                    );
                    Some(a.reread(task_id, true, cx))
                }
                Done::Forked(fork) => {
                    let id = fork.task_id.clone();
                    store.update(cx, |s, cx| s.adopt_fork(task_id, fork, cx));
                    if let Ask::Fork { turn } = ask {
                        a.forked(task_id, &id, *turn, cx);
                    }
                    a.patch(
                        task_id,
                        |s| {
                            s.acting = false;
                            s.ask = None;
                            s.fork_id = None;
                        },
                        cx,
                    );
                    None
                }
            }
        });
        if let Ok(Some(reread)) = reread {
            reread.await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn refused(
        this: &WeakEntity<Self>,
        store: &Entity<AgentsStore>,
        client: crate::harness::HarnessClient,
        key: String,
        task_id: &str,
        ask: &Ask,
        reason: String,
        fork_id: &str,
        since: i64,
        cx: &mut AsyncApp,
    ) {
        let (link_lost, rpc) = store.read_with(cx, |s, _| (s.link != HarnessLink::Ready, s.rpc_protocol));
        if !is_lost(&reason, link_lost) {
            // Le refus qui se lève d'un choix (session contaminée, conflits) : la confirmation passe à ce choix.
            let (text, next) = read_refusal_for_rpc(&reason, rpc, task_id);
            let next = match (next, ask) {
                (Some(RefusalNext::AllowTainted), Ask::Publish { branch, message, allow_tainted: false }) => {
                    Some(Ask::Publish { branch: branch.clone(), message: message.clone(), allow_tainted: true })
                }
                (Some(RefusalNext::WithConflicts), Ask::Rebase { with_conflicts: false }) => Some(Ask::Rebase { with_conflicts: true }),
                _ => None,
            };
            let _ = this.update(cx, |a, cx| {
                a.patch(
                    task_id,
                    |s| {
                        s.acting = false;
                        s.error = Some(ActionError { text: if next.is_some() { text } else { reason }, lost: false });
                        if next.is_some() {
                            s.ask = next;
                        }
                    },
                    cx,
                );
            });
            return;
        }
        // Le harness a pu le faire : l'état est relu avant tout nouvel essai.
        let _ = this.update(cx, |a, cx| {
            a.patch(
                task_id,
                |s| {
                    s.acting = false;
                    s.rereading = true;
                    s.error = Some(ActionError { text: lost_text(ask, &reason), lost: true });
                },
                cx,
            )
        });
        if let Ask::Fork { turn } = ask {
            // Une copie dont la réponse s'est perdue : le journal dit si le harness l'a créée.
            let created = client
                .journal(JournalCall { limit: 1, kind: Some("task.created".into()), task_id: Some(fork_id.to_string()), ..Default::default() })
                .await;
            if let Ok(events) = &created {
                store.update(cx, |s, cx| s.preview.remember_page(key, events, cx)).await;
            }
            let created = created.ok().and_then(|e| e.into_iter().next());
            let repo = created.as_ref().and_then(|c| c.payload.get("repo").and_then(|r| r.as_str()).map(str::to_string));
            if let (Some(created), Some(repo)) = (created, repo) {
                let fork = ForkView {
                    task_id: fork_id.to_string(),
                    source: task_id.to_string(),
                    checkpoint: checkpoint_arg(*turn),
                    turn: Some(*turn),
                    repo,
                    worktree: created.payload.get("inPlace") != Some(&serde_json::Value::Bool(true)),
                };
                store.update(cx, |s, cx| s.adopt_fork(task_id, fork, cx));
                let _ = this.update(cx, |a, cx| {
                    a.forked(task_id, fork_id, *turn, cx);
                    a.patch(
                        task_id,
                        |s| {
                            s.ask = None;
                            s.fork_id = None;
                            s.error = None;
                        },
                        cx,
                    );
                });
            }
        }
        let transcript = !matches!(ask, Ask::Apply | Ask::Publish { .. });
        if let Ok(reread) = this.update(cx, |a, cx| a.reread(task_id, transcript, cx)) {
            reread.await;
        }
        let _ = this.update(cx, |a, cx| {
            let publish = matches!(ask, Ask::Publish { .. });
            if (publish || matches!(ask, Ask::Rebase { .. })) && a.find_delivered(task_id, publish, since, cx) {
                a.patch(
                    task_id,
                    |s| {
                        s.ask = None;
                        s.error = None;
                    },
                    cx,
                );
            }
            a.patch(task_id, |s| s.rereading = false, cx);
        });
    }
}

/// US14 (T071) : préparer une correction depuis la PR liée et l'envoyer une seule fois par la
/// file du fil choisi, sans aucune action sur GitHub (`review/correction.rs`).
#[path = "correction.rs"]
pub mod correction;

#[cfg(test)]
mod tests;
