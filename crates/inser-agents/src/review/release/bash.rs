//! Une libération Bash est toujours liée à la création et à la connexion
//! qu'a lues ce menu. Le placement et le nom du dossier ne prouvent rien.

use super::*;
use crate::harness::{HarnessClient, current_harness_client, managed::{ManagedWorktreeCheck, reason}};
use crate::review::{folder::local_folder_path, managed::{CopyCheck, Read, before_release}};

#[cfg(test)]
#[path = "bash/tests.rs"]
mod tests;

/// À la relance, le reçu n’a pas été conservé dans la file. Seule la
/// séquence complète d’un cycle de cette copie peut prouver l’admission.
/// Le journal de Bash est lu du plus récent au plus ancien, sans commande.
pub(crate) fn resumed_admission(id: &str, origin: &str, key: &str, events: &[JournalEvent]) -> bool {
    use crate::compose::references::sent::quote_key_digest;
    use crate::harness::managed::ManagedRelease;
    use serde_json::Value;
    let Some((creation, rest)) = events.split_last() else { return false };
    if events.iter().any(|e| e.task_id != id || e.seq <= 0 || e.ts_ms <= 0 || e.payload.contains_key("truncated"))
        || events.windows(2).any(|w| w[0].seq <= w[1].seq)
        || rest.iter().any(|e| matches!(e.kind.as_str(), "task.created" | "task.deleted"))
    {
        return false;
    }
    let request = ManagedWorktreeCheck {
        task_id: id.into(), expected_created: creation.seq as u64, expected_created_ms: creation.ts_ms as u64,
    };
    let Some(binding) = Binding::new(request, origin, creation) else { return false };
    let digest = quote_key_digest(true, key);
    let Some(index) = rest.iter().position(|e| e.payload.get("idempotencyKeyDigest").and_then(Value::as_str) == Some(&digest)) else {
        return false;
    };
    let [turn, active, _, started, ..] = &rest[index..] else { return false };
    binding.transition_matches(&rest[index + 2..index + 4])
        && active.kind == "task.worktree_recreated" && active.turn.is_none()
        && active.payload.get("path").and_then(Value::as_str) == Some(&binding.path)
        && active.payload.get("checkpoint").and_then(Value::as_str) == Some(&binding.checkpoint)
        && turn.payload.get("repo").and_then(Value::as_str) == Some(&binding.path)
        && ManagedRelease::admission(id, started.seq, key, events).is_some()
}

fn stale() -> String {
    tr(
        "Bash could not confirm this worktree. Reopen the session menu and check again.",
        "Bash n’a pas pu confirmer cette copie. Rouvre le menu de la session et vérifie de nouveau.",
    ).into()
}

pub fn freed_text() -> String {
    super::released_text(true)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Binding {
    request: ManagedWorktreeCheck,
    origin: String,
    path: String,
    checkpoint: String,
}

impl Binding {
    fn new(request: ManagedWorktreeCheck, origin: &str, row: &JournalEvent) -> Option<Self> {
        let p = &row.payload;
        let path = p.get("worktree")?.as_str()?;
        let checkpoint = p.get("base")?.as_str()?;
        if !request.valid() || row.seq <= 0 || row.ts_ms <= 0 || row.turn.is_some()
            || row.seq as u64 != request.expected_created || row.ts_ms as u64 != request.expected_created_ms
            || !linked_creation(&request.task_id, origin, path, row, i64::MAX)
            || p.contains_key("truncated") || p.get("managedWorktree")?.as_bool() != Some(true)
            || !local_folder_path(path) || !matches!(checkpoint.len(), 40 | 64) || !checkpoint.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Self { request, origin: origin.into(), path: path.into(), checkpoint: checkpoint.into() })
    }

    fn receipt_matches(&self, receipt: &ReleaseReceipt) -> bool {
        receipt.path == self.path && receipt.checkpoint.as_deref() == Some(&self.checkpoint)
            && crate::harness::managed::ManagedRelease::new(&self.request.task_id, self.request.clone(), receipt).is_some()
    }

    fn transition_matches(&self, events: &[JournalEvent]) -> bool {
        completed_release(&self.request.task_id, events).is_some_and(|(path, checkpoint)| {
            path == self.path && checkpoint == self.checkpoint && events[1].seq as u64 > self.request.expected_created
        })
    }

    fn confirms(&self, events: &[JournalEvent], receipt: &ReleaseReceipt) -> bool {
        self.transition_matches(events) && self.receipt_matches(receipt)
            && receipt.receipt == format!("release-{}", events[1].seq)
    }

    fn inventory_matches(&self, p: &ReleasePreview) -> bool {
        if p.task_id != self.request.task_id || !p.managed || p.path != self.path
            || p.branch.is_some() || p.published.is_some() || !p.kept.is_empty()
            || gives_up(p) || !p.ignored_groups.is_empty() || !p.ignored_private.is_empty() || p.ignored_bytes != 0
            || !p.activities.is_empty() || !p.shared_with.is_empty() || !p.links.is_empty() || !p.submodules.is_empty()
            || p.head.as_ref().is_some_and(|head| head != &self.checkpoint)
            || p.recovery.iter().any(|point| !point.saved || point.name != self.checkpoint)
        {
            return false;
        }
        // Un dossier déjà retiré ou présentant un écart ne livre ni HEAD
        // vérifié ni jeton. L'un ne donne jamais le droit de traiter l'autre.
        let blocked = !p.tracked.is_empty() || !p.untracked.is_empty() || !p.unrecoverable.is_empty();
        let no_permit = p.preview_token.is_none() && p.expires_at_ms.is_none() && p.guarantees.is_none();
        match p.released.as_ref() {
            Some(receipt) => !blocked && no_permit && p.task_closed && p.head.is_none() && p.recovery.is_empty()
                && self.receipt_matches(receipt),
            None if blocked => no_permit,
            None => p.head.is_some() && p.recovery.len() == 1,
        }
    }

    fn can_send(&self, p: &ReleasePreview, now: i64) -> bool {
        self.inventory_matches(p) && p.released.is_none() && p.expires_at_ms.is_some_and(|end| end > now)
            && to_clear(p, false).next().is_none()
    }

    fn linked(&self, receipt: ReleaseReceipt) -> LinkedRelease {
        LinkedRelease { origin: self.origin.clone(), managed: Some(self.request.clone()), receipt }
    }
}

/// Sans le lien courant, aucune requête, même en lecture seule. La poignée
/// exacte du transport est gardée pendant chaque enchaînement de lectures.
struct Reader {
    store: Entity<AgentsStore>,
    client: HarnessClient,
    stamp: CopyCheck,
    id: String,
    origin: String,
    closed: bool,
}

impl Reader {
    fn new(id: &str, cx: &App) -> Option<Self> {
        Self::open(id, Read::Worktree, cx)
    }

    fn open(id: &str, read: Read, cx: &App) -> Option<Self> {
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        let stamp = CopyCheck::for_read(s, id, read)?.ok()?;
        let task = s.tasks.get(id)?;
        let reader = Self {
            store: store.clone(), client: current_harness_client(cx)?, stamp, id: id.into(),
            origin: task.repo.clone(), closed: task.state == TaskState::Closed,
        };
        reader.current(cx).then_some(reader)
    }

    fn current(&self, cx: &App) -> bool {
        let s = self.store.read(cx);
        self.stamp.current(&self.store, &self.client, cx) && s.managed_release_current(cx)
            && !s.is_detached(&self.id) && !s.works_in_copy(&self.id)
            && !(self.stamp.receipt_only() && cx.try_global::<ReleasesGlobal>().is_some_and(|r| r.0.read(cx).busy(&self.id)))
            && s.tasks.get(&self.id).is_some_and(|t| t.repo == self.origin)
    }

    async fn creation(&self, row: Option<&JournalEvent>, cx: &AsyncApp) -> Option<Binding> {
        let current = || cx.update(|cx| self.current(cx));
        if !current() { return None }
        let request = self.client.managed_creation(self.id.clone()).await.ok()?;
        if !current() { return None }
        let rows;
        let event = match row {
            Some(row) => row,
            None => {
                rows = self.client.bash_journal(JournalCall {
                    task_id: Some(self.id.clone()), kind: Some("task.created".into()), limit: 2, ..Default::default()
                }).await.ok()?;
                let [event] = rows.as_slice() else { return None };
                if !current() { return None }
                event
            }
        };
        Binding::new(request, &self.origin, event)
    }

    async fn events(&self, cx: &AsyncApp) -> Option<Vec<JournalEvent>> {
        if !self.closed || !cx.update(|cx| self.current(cx)) { return None }
        let events = self.client.bash_journal(release_events(&self.id)).await.ok()?;
        cx.update(|cx| self.current(cx)).then_some(events)
    }

    async fn preview(&self, binding: &Binding, cx: &AsyncApp) -> Option<Box<ReleasePreview>> {
        if !cx.update(|cx| self.current(cx)) { return None }
        let reply = self.client.managed_release_preview(binding.request.clone()).await.ok()?;
        let PreviewReply::Read(p) = reply else { return None };
        (cx.update(|cx| self.current(cx)) && (!self.stamp.receipt_only() || p.released.is_some()) && binding.inventory_matches(&p)
            && p.task_closed == self.closed).then_some(p)
    }

    /// Ne pas afficher un reçu du cycle précédent. Un départ, une annulation
    /// ou une recréation, même pendant la lecture du reçu, le périme.
    async fn receipt(
        &self, binding: &Binding, events: &[JournalEvent], confirmed: Option<&ReleaseReceipt>, cx: &AsyncApp,
    ) -> Option<LinkedRelease> {
        if !binding.transition_matches(events) { return None }
        let receipt = match confirmed {
            Some(receipt) if !self.stamp.receipt_only() => receipt.clone(),
            // Une relecture indépendante demande toujours le reçu au daemon
            // après avoir constaté la fin du cycle, jamais un permis local.
            _ => self.preview(binding, cx).await?.released?,
        };
        if confirmed.is_some_and(|r| r != &receipt) || !binding.confirms(events, &receipt)
            || !self.stamp.same_receipt(&binding.request, &receipt) || &self.creation(None, cx).await? != binding
            || self.events(cx).await? != events
        {
            return None;
        }
        Some(binding.linked(receipt))
    }
}

/// Passe du menu au dialogue, jamais dans le catalogue. La confirmation ne
/// reçoit pas un simple identifiant de session réutilisable après reconnexion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedOffer {
    store: gpui_kit::EntityId,
    stamp: CopyCheck,
    binding: Binding,
}

impl ManagedOffer {
    pub fn read_menu(id: &str, menu: std::rc::Weak<()>, cx: &mut App) -> Option<Task<Option<Self>>> {
        let reader = Reader::new(id, cx)?;
        if reader.store.read(cx).released_copy(id).is_some() { return None }
        Some(cx.spawn(async move |cx| {
            let binding = reader.creation(None, cx).await?;
            if reader.closed {
                let events = reader.events(cx).await?;
                let last = events.first()?;
                if matches!(last.kind.as_str(), "task.worktree_released" | "task.worktree_release_started") {
                    let checked = reader.receipt(&binding, &events, None, cx).await?;
                    menu.upgrade()?;
                    reader.store.update(cx, |s, cx| s.record_linked_release(&reader.id, checked, cx));
                    return None;
                }
            }
            Some(Self { store: reader.store.entity_id(), stamp: reader.stamp, binding })
        }))
    }

    pub fn matches(&self, s: &AgentsStore, id: &str) -> bool {
        self.binding.request.task_id == id && s.managed_release_host() && !s.is_detached(id)
            && CopyCheck::offer(s, id).and_then(Result::ok).as_ref() == Some(&self.stamp)
    }

    fn reader(&self, cx: &App) -> Option<Reader> {
        let reader = Reader::new(&self.binding.request.task_id, cx)?;
        (reader.store.entity_id() == self.store && reader.stamp == self.stamp).then_some(reader)
    }

    pub fn current(&self, id: &str, cx: &App) -> bool {
        self.binding.request.task_id == id && self.reader(cx).is_some()
    }

    /// La seule transition volontaire entre l'aperçu et le retrait est la
    /// fermeture du fil au repos. Elle n'autorise aucun autre changement.
    pub(super) fn after_close(&self, cx: &App) -> Option<Self> {
        let now = Reader::new(&self.binding.request.task_id, cx)?;
        (now.closed && now.store.entity_id() == self.store && self.stamp.same_work(&now.stamp))
            .then(|| Self { stamp: now.stamp, ..self.clone() })
    }

    pub fn select(&self, id: &str, cx: &mut App) -> bool {
        if self.current(id, cx) && WorktreeReleases::global(cx).update(cx, |r, cx| {
            if r.busy(id) { return false }
            r.patch(id, |slot| {
                slot.managed = Some(Box::new(self.clone()));
                slot.preview = None;
                slot.discard_ignored = false;
                slot.step = Step::Idle;
            }, cx);
            true
        }) {
            before_release(id, cx);
            return true;
        }
        toast(cx, stale(), Tone::Warning, ToastOptions::default());
        false
    }

    pub(super) async fn recheck(&self, cx: &AsyncApp) -> bool {
        let Some(reader) = cx.update(|cx| self.reader(cx)) else { return false };
        reader.creation(None, cx).await.as_ref() == Some(&self.binding)
    }

    pub(super) fn can_send(&self, p: &ReleasePreview) -> bool {
        !self.stamp.receipt_only() && self.binding.can_send(p, crate::now_ms())
    }

    pub(super) async fn preview(&self, cx: &AsyncApp) -> HarnessResult<PreviewReply> {
        let reader = cx.update(|cx| self.reader(cx)).ok_or_else(stale)?;
        if reader.creation(None, cx).await.as_ref() != Some(&self.binding) { return Err(stale()) }
        let p = reader.preview(&self.binding, cx).await.ok_or_else(stale)?;
        if let Some(receipt) = &p.released {
            let events = reader.events(cx).await.ok_or_else(stale)?;
            reader.receipt(&self.binding, &events, Some(receipt), cx).await.ok_or_else(stale)?;
        } else {
            // Les écarts ne sont pas un inventaire exhaustif. Bash donne
            // le premier nom publiable, sinon un code localisé ici.
            if let Some(code) = p.unrecoverable.first() {
                return Ok(PreviewReply::Unread { reason: reason(code).into() });
            }
            if !self.can_send(&p) && p.tracked.is_empty() && p.untracked.is_empty() {
                return Err(stale());
            }
            if !p.tracked.iter().chain(&p.untracked).all(|name| displayable(name)) {
                return Ok(PreviewReply::Unread { reason: reason("unverified").into() });
            }
        }
        Ok(PreviewReply::Read(p))
    }

    pub(super) async fn verify_reply(&self, result: HarnessResult<ReleaseReply>, cx: &AsyncApp) -> HarnessResult<ReleaseReply> {
        let reader = cx.update(|cx| self.reader(cx)).ok_or_else(stale)?;
        match result {
            Ok(ReleaseReply::Released { receipt }) => {
                let events = reader.events(cx).await.ok_or_else(stale)?;
                reader.receipt(&self.binding, &events, Some(&receipt), cx).await.ok_or_else(stale)?;
                Ok(ReleaseReply::Released { receipt })
            }
            Ok(ReleaseReply::Kept { reason, .. }) => Ok(ReleaseReply::Kept { reason, detail: None }),
            Err(_) => Err(tr("Bash did not confirm the result.", "Bash n’a pas confirmé le résultat.").into()),
        }
    }

    pub(super) fn remember(&self, receipt: &ReleaseReceipt, cx: &mut App) -> bool {
        let Some(reader) = self.reader(cx) else { return false };
        reader.closed && self.binding.receipt_matches(receipt)
            && reader.store.update(cx, |s, cx| s.record_linked_release(&reader.id, self.binding.linked(receipt.clone()), cx))
    }
}

fn displayable(name: &str) -> bool {
    !name.chars().any(char::is_control) && !name.contains('\\')
        && name.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
}

impl WorktreeReleases {
    pub(super) fn new_terminal(id: &str, seen: &[u64], cx: &mut App) -> bool {
        crate::review::terminals::TaskTerminals::global(cx)
            .read(cx).terminals_of(id).iter().any(|term| !seen.contains(term))
    }

    /// La vérification est sans effet. Une annulation ou un nouvel aperçu
    /// pendant l'attente invalide seulement cette tentative.
    pub(super) async fn verify_before_effect(
        this: &WeakEntity<Self>, id: &str, generation: u64, cx: &mut AsyncApp,
    ) -> bool {
        let current = |slot: &ReleaseSlot| slot.generation == generation && slot.step == Step::Closing;
        let Ok(Some(offer)) = this.read_with(cx, |r, _| {
            let slot = r.slot(id);
            slot.managed.clone().filter(|_| current(slot))
        }) else { return false };
        let valid = offer.recheck(cx).await;
        this.update(cx, |r, cx| {
            let slot = r.slot(id);
            if !current(slot) { return false }
            if !valid || slot.managed.as_ref() != Some(&offer) {
                r.refuse(id, vec![Obstacle::Stale], cx);
                return false;
            }
            true
        }).unwrap_or(false)
    }
}

pub(super) async fn linked(
    id: &str, origin: &str, created: Option<&JournalEvent>, confirmed: Option<&ReleaseReceipt>, cx: &AsyncApp,
) -> Option<LinkedRelease> {
    let source = cx.update(|cx| Reader::open(id, Read::Receipt, cx))?;
    if source.origin != origin || !source.closed { return None }
    let events = source.events(cx).await?;
    completed_release(id, &events)?;
    let binding = source.creation(created, cx).await?;
    source.receipt(&binding, &events, confirmed, cx).await
}
