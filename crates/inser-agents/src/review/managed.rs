//! Contrôle en lecture seule de la copie créée par Bash. Le menu ne connaît
//! qu'une session. Seule sa création relue identifie la copie auprès du daemon.

use gpui_kit::{App, Entity, Global};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::actions::{ReviewActions, settled_mark};
use super::folder::local_folder_path;
use crate::compose::excerpts::digest;
use crate::compose::queue::QueueState;
use crate::harness::{HarnessClient, Placement, TaskState, current_harness_client, desktop_task};
use crate::harness::managed::{ManagedRelease, ManagedReport, ManagedWorktreeCheck};
use crate::harness::release::ReleaseReceipt;
use crate::store::{AgentsStore, ChangesSlot};
use crate::toasts::{ToastOptions, ToastsStore, Tone, toast};
use crate::zone::number;

#[cfg(test)]
mod tests;

/// La relecture du reçu ne confère jamais l'accès au diagnostic ou au menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::review) enum Read {
    Worktree,
    Receipt,
}

/// L'identité observée lors de l'ouverture du menu, sans conserver de chemin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyCheck {
    read: Read,
    known: Option<(String, Box<ManagedRelease>)>,
    id: String,
    generation: u64,
    epoch: u64,
    profile: String,
    identity: String,
    work: String,
}

/// Le daemon vérifie une seule copie à la fois. Un nouveau contrôle sur le
/// même fil ne doit pas faire passer le premier pour un refus « occupé ».
#[derive(Default)]
struct Checking {
    pending: Option<(CopyCheck, u64)>,
    result: Option<u64>,
}
impl Global for Checking {}

fn changed() -> &'static str {
    tr("The session or connection changed. Check the worktree again.",
       "La session ou la connexion a changé. Vérifie de nouveau la copie.")
}

fn unavailable() -> &'static str {
    tr("Reconnect to the local Bash host that manages this worktree.",
       "Reconnecte-toi à l’hôte Bash local qui gère cette copie.")
}

fn busy() -> &'static str {
    tr("Wait until the session is idle and the queue is empty, then check again.",
       "Attends que la session soit au repos et la file vide, puis vérifie de nouveau.")
}

impl CopyCheck {
    /// L'annonce seule permet d'expliquer un contrôle indisponible. Elle ne
    /// donne jamais la permission de lire une session d'un autre profil.
    pub fn advertised(s: &AgentsStore) -> bool {
        s.is_bash() && s.rpc_protocol == Some(4) && s.session_protocols.managed_worktree_protocol == Some(1)
    }

    pub fn offer(s: &AgentsStore, id: &str) -> Option<Result<Self, &'static str>> {
        if s.released_copy(id).is_some() { return None }
        Self::for_read(s, id, Read::Worktree)
    }

    /// La relecture du reçu reste possible après la libération. Elle n'ouvre
    /// ni le diagnostic des fichiers ni une nouvelle libération.
    pub(in crate::review) fn for_read(s: &AgentsStore, id: &str, read: Read) -> Option<Result<Self, &'static str>> {
        if !Self::advertised(s) || s.meta.get(id)?.placement != Some(Placement::Worktree) || !s.tasks.contains_key(id) {
            return None;
        }
        Some(if s.managed_copy_host() { Self::snapshot(s, id, read) } else { Err(unavailable()) })
    }

    pub(in crate::review) fn receipt_only(&self) -> bool {
        self.read == Read::Receipt
    }

    pub(in crate::review) fn same_receipt(&self, request: &ManagedWorktreeCheck, receipt: &ReleaseReceipt) -> bool {
        self.known.as_ref().is_none_or(|(path, known)| {
            *path == digest(&receipt.path)
                && ManagedRelease::new(&self.id, request.clone(), receipt).as_ref() == Some(known.as_ref())
        })
    }

    fn snapshot(s: &AgentsStore, id: &str, read: Read) -> Result<Self, &'static str> {
        let task = s.tasks.get(id).ok_or_else(changed)?;
        if !desktop_task(id) || task.task_id != id || !local_folder_path(&task.repo)
            || !s.can_move_session(id) || s.switching_harness() || !s.session_connected(id)
        {
            return Err(changed());
        }
        if !matches!(task.state, TaskState::Idle | TaskState::Closed)
            || s.can_stop_turn(id) || s.stopping_turn(id) || s.pending_requests(id) != 0 || s.waiting(id)
            || s.turn_edit_busy(id) || s.variant_busy(id) || s.compaction_in_flight(id) || s.fresh_context_uncertain(id)
            || s.fresh_context_sending(id) || s.steering.intents.contains_key(id)
            || read == Read::Receipt && task.state != TaskState::Closed
        {
            return Err(busy());
        }
        let queue = s.queues.get(id);
        if queue.is_some_and(|q| q.relay_pause.is_some() || q.urgent.is_some() || q.stop_on_admission.is_some()) {
            return Err(busy());
        }
        let profile = s.draft_profile();
        // Une file relue peut attendre précisément ce reçu. Ne pas mettre
        // ses textes ou ses pièces dans l'empreinte, ni l'autoriser à partir.
        let pending = if let Some(q) = queue.filter(|q| !q.items.is_empty()) {
            if read != Read::Receipt || !s.queue_loaded_for_profile() || q.items.iter().any(|m| {
                !m.bash || m.task_id != id || m.id.is_empty()
                    || !matches!(m.state, QueueState::Waiting | QueueState::Uncertain | QueueState::Absent)
                    || m.draft.as_ref().is_some_and(|d| d.profile != profile)
                    || m.correction.as_ref().is_some_and(|c| c.revising || c.profile != profile)
            }) {
                return Err(busy());
            }
            Some((q.hold, q.items.iter().map(|m| (&m.id, m.state, m.sent_at)).collect::<Vec<_>>()))
        } else {
            None
        };
        // Une même copie peut être libérée plusieurs fois au même commit.
        // Le booléen de présentation ne distingue pas ces cycles.
        let known = match (read, s.changes.get(id)) {
            (Read::Receipt, Some(ChangesSlot::Released { origin, path, remade: true, managed: Some(proof) }))
                if origin == &task.repo => Some((digest(path), proof.clone())),
            (Read::Receipt, Some(ChangesSlot::Released { .. })) => return Err(changed()),
            _ => None,
        };
        let last = s.logs.get(id).and_then(|l| l.entries.last()).map(|e| (e.turn, e.ts_ms));
        let identity = digest(&serde_json::json!([settled_mark(s, id), last, pending]).to_string());
        let turn = s.logs.get(id).and_then(|l| l.entries.iter().rev().find(|e| e.role != crate::harness::Role::System))
            .map(|e| (e.seq, e.turn, e.ts_ms));
        let work = digest(&serde_json::json!([
            task.repo, task.engine, task.instance, task.account, task.isolation, s.conversation_revision(id), turn,
            s.released_copy(id),
        ]).to_string());
        Ok(Self {
            read, known, id: id.into(), generation: s.connection_generation(), epoch: s.epoch, profile, identity, work,
        })
    }

    /// La fermeture demandée peut ajouter un avis système. Elle n'autorise
    /// jamais de changement de travail, d'hôte ou de profil.
    pub(crate) fn same_work(&self, now: &Self) -> bool {
        !self.receipt_only() && !now.receipt_only() && self.id == now.id && self.generation == now.generation && self.epoch == now.epoch
            && self.profile == now.profile && self.work == now.work
    }

    pub(crate) fn current(&self, store: &Entity<AgentsStore>, client: &HarnessClient, cx: &App) -> bool {
        AgentsStore::try_global(cx).as_ref() == Some(store)
            && current_harness_client(cx).is_some_and(|c| c.same(client))
            && !ReviewActions::try_global(cx).is_some_and(|a| a.read(cx).slot(&self.id).acting)
            && Self::for_read(store.read(cx), &self.id, self.read).and_then(Result::ok).as_ref() == Some(self)
            && store.read(cx).managed_copy_current(cx)
    }

    pub fn run(&self, cx: &mut App) {
        if self.receipt_only() { return }
        let Some((store, client)) = AgentsStore::try_global(cx).zip(current_harness_client(cx))
            .filter(|(s, c)| self.current(s, c, cx))
        else {
            show_result(cx, changed().into(), Tone::Warning);
            return;
        };
        let notices = ToastsStore::global(cx);
        if let Some((prior, ticket)) = cx.default_global::<Checking>().pending.clone() {
            if &prior == self && notices.read(cx).items().iter().any(|t| t.id == ticket) { return }
            notices.update(cx, |t, cx| t.dismiss(ticket, cx));
        }
        dismiss_result(cx);
        let ticket = toast(cx, tr("Checking worktree…", "Vérification de la copie…"), Tone::Info, ToastOptions::duration(20_000));
        cx.default_global::<Checking>().pending = Some((self.clone(), ticket));
        let check = self.clone();
        cx.spawn(async move |cx| {
            let current = |cx: &mut App| {
                cx.global::<Checking>().pending.as_ref().is_some_and(|(_, active)| *active == ticket)
                    && check.current(&store, &client, cx)
            };
            let result = if cx.update(current) {
                match client.managed_creation(check.id.clone()).await {
                    Ok(creation) if cx.update(current) => client.managed_report(creation).await.ok(),
                    _ => None,
                }
            } else { None };
            cx.update(|cx| {
                if cx.global::<Checking>().pending.as_ref().is_none_or(|(_, active)| *active != ticket) { return }
                let valid = current(cx);
                cx.default_global::<Checking>().pending = None;
                notices.update(cx, |t, cx| t.dismiss(ticket, cx));
                let (message, tone) = if valid { report(result) } else { (changed().into(), Tone::Warning) };
                show_result(cx, message, tone);
            });
        }).detach();
    }
}

fn show_result(cx: &mut App, message: String, tone: Tone) {
    dismiss_result(cx);
    let ticket = toast(cx, message, tone, ToastOptions::duration(12_000));
    cx.default_global::<Checking>().result = Some(ticket);
}

fn dismiss_result(cx: &mut App) {
    if let Some(ticket) = cx.default_global::<Checking>().result.take() {
        ToastsStore::global(cx).update(cx, |s, cx| s.dismiss(ticket, cx));
    }
}

/// L'aperçu remplace le diagnostic de la copie, même si sa réponse est encore attendue.
pub(crate) fn before_release(id: &str, cx: &mut App) {
    dismiss_result(cx);
    let pending = &mut cx.default_global::<Checking>().pending;
    if pending.as_ref().is_some_and(|(check, _)| check.id == id)
        && let Some((_, ticket)) = pending.take()
    {
        ToastsStore::global(cx).update(cx, |s, cx| s.dismiss(ticket, cx));
    }
}

fn report(result: Option<ManagedReport>) -> (String, Tone) {
    match result {
        Some(ManagedReport::Verified { files, bytes }) => {
            let count = number(files as f64, 0, 0);
            let size = number(bytes as f64, 0, 0);
            let files = if files == 1 { tr_format!("{count} file", "{count} fichier") }
                else { tr_format!("{count} files", "{count} fichiers") };
            let bytes = if bytes == 1 { tr_format!("{size} byte", "{size} octet") }
                else { tr_format!("{size} bytes", "{size} octets") };
            (tr_format!(
                "Worktree matches the starting commit. {files}, {bytes}. Nothing removed.",
                "Copie conforme au commit de départ. {files}, {bytes}. Aucune suppression.",
            ), Tone::Success)
        }
        Some(ManagedReport::Blocked(reason)) => (
            tr_format!("Worktree kept. {reason}", "Copie conservée. {reason}"), Tone::Warning,
        ),
        None => (tr(
            "Worktree kept. Bash could not verify its origin or files. Check again.",
            "Copie conservée. Bash n’a pas pu vérifier son origine ou ses fichiers. Vérifie de nouveau.",
        ).into(), Tone::Warning),
    }
}
