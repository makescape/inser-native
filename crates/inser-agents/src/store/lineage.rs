//! Les sessions d'où vient une session, et les messages qu'elle en a gardés
//! (`thread/lineage.rs`). Ils se lisent dans la session d'origine : le harness ne les recopie pas.

use gpui_kit::{App, Context};
use serde::Deserialize;
use serde_json::Value;

use super::AgentsStore;
use crate::harness::{Block, CONVERSATION_FORK_RECEIPT_METHOD, Entry, HarnessClient, Role, VerifiedSessionFolder, desktop_task};
use crate::review::folder::{local_folder_path, verified_bash_folder};
use crate::thread::lineage::{self, Kept, Link};

/// Une chaîne plus longue n'aide plus personne ; un journal abîmé ne fait pas boucler la lecture.
const MAX_ORIGINS: usize = 8;

/// Cette preuve se lit à côté de la notice du daemon, jamais dans le texte d’un message.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct BashSource {
    task_id: String,
    source: String,
    created: i64,
    created_ms: i64,
    source_created: i64,
    source_created_ms: i64,
    anchor_turn: u32,
}

/// Un geste de navigation reste lié aux deux créations, même après un changement
/// de fenêtre. La source n’est jamais choisie à partir du titre ou du dossier seul.
#[derive(Clone, PartialEq, Eq)]
pub struct BashSourceLink {
    pair: BashSource,
    repo: String,
    generation: u64,
    epoch: u64,
    profile: String,
}

impl BashSource {
    fn matches(&self, id: &str, marker: &Entry) -> bool {
        self.task_id == id && self.source != id && desktop_task(id) && desktop_task(&self.source)
            && self.source_created > 0 && self.created > self.source_created && self.created_ms > 0 && self.source_created_ms > 0
            && self.anchor_turn > 0 && marker.seq == 1 && marker.role == Role::System && marker.turn == Some(0) && marker.ts_ms == self.created_ms
            && matches!(&marker.content[..], [Block::Notice {kind, text}] if kind == "conversation.forked" && *text == self.anchor_turn.to_string())
    }

    fn verified(&self, repo: &str, child: &VerifiedSessionFolder, source: &VerifiedSessionFolder) -> bool {
        child.task_id == self.task_id && child.created == self.created && child.created_ms == self.created_ms
            && source.task_id == self.source && source.created == self.source_created && source.created_ms == self.source_created_ms
            && child.origin == repo && source.origin == repo && child.folder == repo && source.folder == repo
            && !child.identity.is_empty() && child.identity == source.identity
    }
}

impl BashSourceLink {
    fn current(&self, store: &AgentsStore, cx: &App) -> bool {
        let pair = &self.pair;
        store.is_bash() && store.response_host(cx) && store.harness_offers(CONVERSATION_FORK_RECEIPT_METHOD)
            && self.generation == store.connection_generation() && self.epoch == store.epoch && self.profile == store.draft_profile()
            && local_folder_path(&self.repo)
            && [&pair.task_id, &pair.source].into_iter().all(|id| {
                store.can_move_session(id) && store.tasks.get(id).is_some_and(|task| task.task_id == *id && task.repo == self.repo)
            })
            && store.logs.get(&pair.task_id).filter(|log| log.loaded).and_then(|log| log.entries.first())
                .is_some_and(|marker| pair.matches(&pair.task_id, marker))
    }

    async fn verified(&self, client: &HarnessClient) -> bool {
        let (child, source) = futures::join!(
            verified_bash_folder(client, &self.pair.task_id, &self.repo),
            verified_bash_folder(client, &self.pair.source, &self.repo),
        );
        matches!((child, source), (Some(child), Some(source)) if self.pair.verified(&self.repo, &child, &source))
    }
}

impl AgentsStore {
    /// Les origines de `id`, de la plus proche à la plus lointaine.
    pub fn origins(&self, id: &str) -> Vec<Link> {
        let mut links: Vec<Link> = Vec::new();
        let mut at = id.to_string();
        while let Some(origin) = lineage::origin(self.entries_of(&at)) {
            let source = origin.fork.other.clone();
            if source == id || links.len() == MAX_ORIGINS || links.iter().any(|link| link.origin.fork.other == source) {
                break;
            }
            let entries = self.entries_of(&source);
            let kept = match self.logs.get(&source) {
                _ if origin.fork.after.is_none_or(|after| after == 0) => Kept::None,
                _ if !self.tasks.contains_key(&source) => Kept::Gone,
                Some(log) if log.loaded => Kept::Read { missing: lineage::missing(entries, &origin) },
                _ if self.rt.loading_transcripts.contains_key(&source) => Kept::Reading,
                _ => Kept::Unread,
            };
            links.push(Link { origin, kept, version: (self.transcript_revision(&source), entries.len()) });
            at = source;
        }
        links
    }

    pub fn entries_of(&self, id: &str) -> &[Entry] {
        self.logs.get(id).map(|log| log.entries.as_slice()).unwrap_or_default()
    }

    /// Le titre d'une session, ou `None` quand il n'y en a pas : son identifiant ne se montre pas.
    pub fn title_known(&self, id: &str) -> Option<String> {
        let title = self.title_of(id);
        (self.tasks.contains_key(id) && title != id && !title.trim().is_empty()).then_some(title)
    }

    /// Le fil de `id` vient d'être lu : celui de son origine l'est aussi, puis la sienne.
    pub(crate) fn read_origin(&mut self, id: &str, fork_source: Option<Value>, cx: &mut Context<Self>) {
        if self.is_bash() {
            let link = fork_source.and_then(|raw| serde_json::from_value::<BashSource>(raw).ok())
                .filter(|pair| pair.task_id == id).map(|pair| BashSourceLink {
                    pair, repo: self.tasks.get(id).map(|task| task.repo.clone()).unwrap_or_default(),
                    generation: self.connection_generation(), epoch: self.epoch, profile: self.draft_profile(),
                });
            let Some(link) = link.filter(|link| link.current(self, cx)) else {
                self.rt.history.bash_sources.remove(id);
                return;
            };
            if !self.rt.history.bash_sources.get(id).is_some_and(|(previous, _)| *previous == link) {
                self.rt.history.bash_sources.insert(id.into(), (link.clone(), false));
                self.check_bash_source(link, false, cx);
            }
            return;
        }
        let Some(origin) = lineage::origin(self.entries_of(id)) else { return };
        let source = origin.fork.other;
        if source != id && self.tasks.contains_key(&source) {
            self.load_transcript(&source, false, cx).detach();
        }
    }

    pub fn bash_source_link(&self, id: &str, row: &crate::thread::rows::NoticeRow, cx: &App) -> Option<(String, BashSourceLink)> {
        let (link, true) = self.rt.history.bash_sources.get(id)? else { return None };
        if row.id != "1:0" || row.notice != "conversation.forked" || link.pair.created_ms != row.ts
            || row.text != link.pair.anchor_turn.to_string() || !link.current(self, cx)
        {
            return None;
        }
        Some((self.title_known(&link.pair.source)?, link.clone()))
    }

    pub fn open_bash_source(&mut self, link: BashSourceLink, cx: &mut Context<Self>) {
        if self.rt.history.bash_sources.get(&link.pair.task_id).is_some_and(|(known, valid)| *valid && *known == link)
            && link.current(self, cx)
        {
            self.check_bash_source(link, true, cx);
        }
    }

    /// La preuve est relue au clic. Une suppression, un remplacement au même
    /// chemin ou une reconnexion ne doivent jamais conduire au mauvais fil.
    fn check_bash_source(&self, link: BashSourceLink, open: bool, cx: &mut Context<Self>) {
        let client = Self::client(cx);
        cx.spawn(async move |this, cx| {
            let verified = link.verified(&client).await;
            let _ = this.update(cx, |s, cx| {
                let BashSource { task_id, source, .. } = &link.pair;
                if s.rt.history.bash_sources.get(task_id).is_none_or(|(known, _)| *known != link) {
                    return;
                }
                if !verified || !link.current(s, cx) {
                    s.rt.history.bash_sources.remove(task_id);
                } else if open {
                    if s.is_detached(task_id) || s.shown_panes().contains(task_id) {
                        s.open_related_session(task_id, source, cx);
                    }
                } else {
                    s.rt.history.bash_sources.insert(task_id.clone(), (link.clone(), true));
                    if s.title_known(source).is_none() {
                        s.load_transcript(source, false, cx).detach();
                    }
                }
                s.changed(cx);
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests;
