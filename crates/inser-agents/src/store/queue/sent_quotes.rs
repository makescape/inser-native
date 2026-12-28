//! L’affichage des citations n’intervient ni dans le départ ni dans la reprise d’une file.
//! Un reçu illisible ou une admission absente laissent toujours le texte original visible.

use super::*;
use crate::compose::excerpts::digest;
use crate::compose::references::sent::{Receipt, Restored, SentQuotes, quote_key_digest};
use crate::persist::{Storage, storage};
use std::rc::Rc;

const MAX_RECEIPTS: usize = 128;
const MAX_BYTES: u64 = 512 * 1024;
const KINDS: [&str; 3] = ["turn.queued_by_user", "turn.started", "turn.admission_failed"];

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::store) struct Quotes {
    profile: String,
    shown: SentQuotes,
    read: Option<Task<()>>,
}

fn scope(profile: &str, task: &str) -> String {
    format!("inser.agents.quotes.1.{}", digest(&format!("{profile}\0{task}")))
}

fn read(store: &Storage, scope: &str) -> Result<Vec<Receipt>, ()> {
    let raw = match store.key_path(scope) {
        Some(path) => inser_core::backend::preview::launch::read_private(&path, MAX_BYTES).map_err(|_| ())?,
        None => store.try_get(scope).map_err(|_| ())?,
    };
    let Some(raw) = raw else { return Ok(Vec::new()) };
    let receipts: Vec<Receipt> = serde_json::from_str(&raw).map_err(|_| ())?;
    (receipts.len() <= MAX_RECEIPTS).then_some(receipts).ok_or(())
}

fn save(store: &Storage, scope: &str, receipt: Receipt) -> Result<Vec<Receipt>, ()> {
    let _guard = store.guard(scope).map_err(|_| ())?;
    let mut records = read(store, scope)?;
    if records.iter().any(|r| r.key_digest == receipt.key_digest) {
        return Err(());
    }
    records.push(receipt);
    if records.len() > MAX_RECEIPTS {
        records.remove(0);
    }
    // Même un grand nombre de citations multiples reste borné. Les anciennes
    // entrées restent consultables en texte complet depuis le journal.
    while serde_json::to_vec(&records).map_err(|_| ())?.len() as u64 > MAX_BYTES {
        if records.len() == 1 {
            return Err(());
        }
        records.drain(..(records.len() / 4).max(1));
    }
    store.set_private_durable(scope, &records).map_err(|_| ())?;
    Ok(records)
}

fn candidate(entry: &Entry) -> bool {
    entry.role == Role::User && entry.origin.is_none()
        && matches!(entry.content.as_slice(), [Block::Text { text }] if has_blocks(text))
}

// Filtre de lecture uniquement. Une ressemblance ne permet jamais de retirer du texte.
fn has_blocks(text: &str) -> bool {
    text.contains(" from thread \"") || text.contains("Review note on ") || text.contains("Code quote from ")
}

impl AgentsStore {
    /// Sert uniquement à conseiller une relecture du texte intégral, jamais à le remplacer.
    pub(in crate::store) fn review_blocks(text: &str) -> bool {
        has_blocks(text)
    }

    pub(in crate::store) fn learn_quote_link(&mut self, status: Option<&HarnessStatus>) {
        self.rt.bash_quote_admission = self.is_bash() && status.is_some_and(|s| {
            s.is_bash() && s.available && s.session_protocols.idempotency_protocol == Some(1)
                && s.data_dir.as_ref().is_some_and(|path| !path.trim().is_empty())
        });
    }

    fn quote_link(&self) -> bool {
        !self.is_bash() || (self.rt.bash_quote_admission && self.rpc_protocol == Some(4) && self.connected_profile().is_some())
    }

    /// La preuve porte sur l’envoi normal de cette pièce typée, jamais sur une
    /// relance de quota, une correction ou un texte libre d’apparence identique.
    pub(super) fn queued_admission_key(&self, task: &str, m: &QueuedMessage) -> Option<String> {
        if !self.is_bash() {
            return Some(m.id.clone());
        }
        if !self.connected || self.link != HarnessLink::Ready || !m.bash || m.task_id != task || !m.attended
            || m.origin.is_some() || m.confirmed_to.is_some() || m.correction.is_some()
            || m.id.is_empty() || m.id.len() > 256 || !has_blocks(&m.text)
        {
            return None;
        }
        self.sent_quotes(task)?.admits(&m.id, &m.text).then(|| m.id.clone())
    }

    pub fn sent_quotes(&self, task: &str) -> Option<&SentQuotes> {
        let quotes = self.rt.sent_quotes.get(task)?;
        (self.quote_link() && quotes.profile == self.draft_profile()).then_some(&quotes.shown)
    }

    fn admitted_cards(&self, task: &str, turn: i64) -> Option<(&Receipt, String)> {
        self.connected_profile()?;
        let log = self.logs.get(task).filter(|log| log.loaded)?;
        let first = log.entries.iter().find(|e| e.turn == Some(turn) && e.role == Role::User)?;
        if log.entries.iter().filter(|e| e.seq == first.seq).count() != 1 { return None }
        self.sent_quotes(task)?.admitted(first)
    }

    /// Lié à l’opération et au tour physique avant que le transcript ne change.
    pub(in crate::store) fn rewind_piece_token(&self, task: &str, turn: i64, operation: &str) -> Option<String> {
        let (receipt, _) = self.admitted_cards(task, turn)?;
        Some(receipt.token(operation, turn))
    }

    pub(in crate::store) fn preview_cards(&self, task: &str, turn: i64, text: &str) -> Option<Restored> {
        let (receipt, body) = self.admitted_cards(task, turn)?;
        if body != text { return None }
        receipt.restore(self, task, &scope(&self.draft_profile(), task), text)
    }

    /// Le reçu privé ne suffit pas seul. Il faut aussi le relevé d’admission
    /// pris avant le geste et la consigne exacte rendue par l’hôte sous sa clé.
    pub(in crate::store) fn returned_cards(
        &self, task: &str, turn: i64, operation: &str, token: &str, text: &str, cx: &App,
    ) -> Option<Restored> {
        if !self.quote_link() || operation.is_empty() || self.connected_profile().is_none() { return None }
        let scope = scope(&self.draft_profile(), task);
        let receipts = read(&storage(cx), &scope).ok()?;
        let mut found = receipts.iter().filter(|r| r.token(operation, turn) == token);
        let receipt = found.next()?;
        if found.next().is_some() || receipts.iter().filter(|r| r.key_digest == receipt.key_digest).count() != 1 {
            return None;
        }
        receipt.restore(self, task, &scope, text)
    }

    fn quote_records(&mut self, task: &str, profile: String, records: Vec<Receipt>) {
        let slot = self.rt.sent_quotes.entry(task.to_owned()).or_default();
        if slot.profile != profile {
            *slot = Quotes::default();
            slot.shown.scope = scope(&profile, task);
            slot.shown.bash = self.bash;
            slot.profile = profile;
        }
        slot.shown.receipts = Rc::new(records);
    }

    /// La file peut sortir après relance, avant le chargement du premier tour cité.
    pub(super) fn restore_sent_quote(&mut self, task: &str, message: &QueuedMessage, cx: &App) {
        if !self.quote_link() || message.origin.is_some() || !has_blocks(&message.text) {
            return;
        }
        let id = quote_key_digest(self.is_bash(), &message.id);
        if self.sent_quotes(task).is_some_and(|q| q.receipts.iter().any(|r| r.key_digest == id)) {
            return;
        }
        let profile = self.draft_profile();
        if let Ok(records) = read(&storage(cx), &scope(&profile, task))
            && records.iter().any(|r| r.key_digest == id)
        {
            self.quote_records(task, profile, records);
        }
    }

    /// La file vient d’être écrite, les pièces du brouillon n’ont pas encore été retirées.
    pub(super) fn remember_quotes(&mut self, task: &str, id: &str, cx: &mut Context<Self>) {
        if !self.quote_link() {
            return;
        }
        let drafts = DraftsStore::global(cx);
        let Some(set) = drafts.read(cx).excerpt_set(task) else { return };
        let profile = self.draft_profile();
        if set.profile != profile || set.task != task {
            return;
        }
        let Some(m) = self.queues.get(task).and_then(|q| q.items.iter().find(|m| m.id == id)) else { return };
        let key = scope(&profile, task);
        let digest = quote_key_digest(self.is_bash(), id);
        let Some(proof) = Receipt::record(&key, digest, &m.text, set, |source| self.entries_of(source)) else { return };
        if let Ok(records) = save(&storage(cx), &key, proof) {
            self.quote_records(task, profile, records);
        }
    }

    fn read_quote_records(&mut self, task: &str, cx: &App) -> Option<String> {
        let profile = self.draft_profile();
        let key = scope(&profile, task);
        let Ok(records) = read(&storage(cx), &key) else {
            self.rt.sent_quotes.remove(task);
            return None;
        };
        if records.is_empty() {
            self.rt.sent_quotes.remove(task);
            return None;
        }
        self.quote_records(task, profile, records);
        Some(key)
    }

    /// Bash peut réutiliser toutes les positions après une édition. Les preuves
    /// sont donc refaites à partir du transcript et de ses départs à chaque lecture.
    pub(in crate::store) fn read_bash_quotes(&mut self, task: &str, entries: &[Entry], starts: &[JournalEvent], cx: &App) {
        if !self.quote_link() || !self.tasks.contains_key(task) {
            self.rt.sent_quotes.remove(task);
            return;
        }
        if entries.iter().any(candidate) {
            self.read_quote_records(task, cx);
        }
        if let Some(slot) = self.rt.sent_quotes.get_mut(task) {
            slot.shown.verify_bash(task, entries, starts);
        }
    }

    /// Pas de lecture sur les deltas, les seuls résultats ou les vieux fils sans reçu.
    pub(in crate::store) fn reread_quotes(&mut self, task: &str, entries: &[Entry], cx: &mut Context<Self>) {
        if self.is_bash() || !entries.iter().any(candidate) || !self.tasks.contains_key(task) {
            return;
        }
        let Some(key) = self.read_quote_records(task, cx) else { return };
        let generation = self.rt.generation;
        let read = Self::client(cx).journal(JournalCall {
            task_id: Some(task.to_owned()), limit: 400,
            kinds: Some(KINDS.map(String::from).to_vec()), ..Default::default()
        });
        let id = task.to_owned();
        let pending = cx.spawn(async move |this, cx| {
            let events = read.await.unwrap_or_default();
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation || s.is_bash() || !s.tasks.contains_key(&id) {
                    return;
                }
                let Some(slot) = s.rt.sent_quotes.get_mut(&id).filter(|q| q.shown.scope == key) else { return };
                slot.shown.verify(&id, &events);
                s.changed_volatile(cx);
            });
        });
        if let Some(slot) = self.rt.sent_quotes.get_mut(task) {
            // Une relecture plus récente remplace la précédente, même après un Undo/Redo.
            slot.read = Some(pending);
        }
    }
}
