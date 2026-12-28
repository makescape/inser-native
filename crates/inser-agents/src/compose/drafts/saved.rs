//! Brouillons mis de côté par l'utilisateur. Aucune entrée dans la file d'envoi.
//! Un petit index par profil et session, les messages (jusqu'à 64 Mio de fichiers
//! décodés chacun) à part. Toujours publier la destination avant de retirer la
//! source. Une fermeture entre les deux laisse une copie, jamais un message perdu.

use super::*;
use crate::compose::attachments::ATTACHMENT_LIMITS;
use crate::persist::{Storage, storage};
use crate::store::AgentsStore;
use inser_core::i18n::tr;

#[cfg(test)]
mod tests;

const INDEX_LIMIT: u64 = 256 * 1024;
const MESSAGE_LIMIT: u64 = 96 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedDraft {
    pub id: u64,
    pub preview: String,
    pub files: usize,
    pub cards: usize,
    pub goal: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDrafts {
    scope: DraftScope,
    pub entries: Vec<SavedDraft>,
}

/// L'index de la première version ne contient que le début du texte. Les
/// précisions restent en mémoire pendant la consultation de la liste.
#[derive(Debug, PartialEq, Eq)]
pub struct SavedPreview {
    pub first: String,
    pub last: Option<String>,
    pub characters: usize,
    pub details: Vec<SavedPiece>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SavedPiece {
    File(String),
    Comment(String),
    Reference(String),
    Excerpt,
}

fn ends(text: &str) -> (String, Option<String>, usize) {
    const FIRST: usize = 24;
    const LAST: usize = 16;
    // Un jeton peut traverser la coupure de début ou de fin. Ne jamais
    // masquer séparément les deux fragments.
    let clean = crate::compose::excerpts::prepare(text, None).text;
    let clean = clean.trim();
    let length = clean.chars().count();
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    if length <= FIRST + LAST {
        return (one_line(clean), None, length);
    }
    let first = clean.chars().take(FIRST).collect::<String>();
    let last = clean.chars().skip(length - LAST).collect::<String>();
    (one_line(&first), Some(one_line(&last)), length)
}

fn fragment(text: &str) -> String {
    let (first, last, _) = ends(text);
    match last {
        Some(last) => format!("{first} … {last}"),
        None => first,
    }
}

impl SavedPreview {
    fn new(draft: &Draft, set: Option<&ExcerptSet>) -> Self {
        let (first, last, characters) = ends(&draft.text);
        let cards = set.into_iter().flat_map(|s| &s.pieces).map(|p| match p {
            Piece::Reference(r) => SavedPiece::Reference(fragment(r.instruction())),
            Piece::Note(note) => SavedPiece::Comment(fragment(&note.comment)),
            _ => SavedPiece::Excerpt,
        });
        let files = draft.files.iter().map(|file| {
            let name = file.name.rsplit(['/', '\\']).next().unwrap_or_default();
            SavedPiece::File(fragment(name))
        });
        Self { first, last, characters, details: cards.chain(files).take(8).collect() }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    key: String,
    draft: Draft,
    goal: bool,
    pieces: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DraftStamp(u64, u64, u64);

#[derive(Clone, Copy)]
pub enum DraftAction {
    Save,
    Restore { id: u64, swap: bool },
    Remove(u64),
}

fn unavailable() -> String {
    tr("Can’t read or save these drafts. Check local storage and reopen the list.",
        "Lecture ou écriture des brouillons impossible. Vérifie le stockage local et rouvre la liste.").into()
}

fn changed() -> String {
    tr("The session or draft changed. Check the composer and reopen the list.",
        "La session ou le brouillon a changé. Vérifie le champ et rouvre la liste.").into()
}

fn copied() -> String {
    tr("The move was interrupted. Check both the saved drafts and the composer before continuing.",
        "Déplacement interrompu. Vérifie les brouillons mis de côté et le champ avant de continuer.").into()
}

fn key(scope: &DraftScope) -> String {
    format!("inser.agents.drafts.1.{}", digest(&format!("{}\0{}", scope.profile, scope.task)))
}

fn read(store: &Storage, name: &str, limit: u64) -> Result<Option<String>, String> {
    let text = match store.key_path(name) {
        Some(path) => inser_core::backend::preview::launch::read_private(&path, limit).map_err(|_| unavailable())?,
        None => store.try_get(name).map_err(|_| unavailable())?,
    };
    if text.as_ref().is_some_and(|s| s.len() as u64 > limit) { return Err(unavailable()) }
    Ok(text)
}

fn index(store: &Storage, name: &str) -> Result<Vec<SavedDraft>, String> {
    let Some(text) = read(store, name, INDEX_LIMIT)? else { return Ok(Vec::new()) };
    let entries: Vec<SavedDraft> = serde_json::from_str(&text).map_err(|_| unavailable())?;
    let mut ids = HashSet::new();
    if entries.iter().any(|e| !ids.insert(e.id) || e.preview.len() > 512 || e.files > ATTACHMENT_LIMITS.files
        || e.cards.checked_add(e.files).is_none())
    {
        return Err(unavailable());
    }
    Ok(entries)
}

fn publish(store: &Storage, name: &str, entries: &[SavedDraft]) -> Result<(), String> {
    if entries.is_empty() { return store.remove(name).map_err(|_| unavailable()) }
    if serde_json::to_vec(entries).map_err(|_| unavailable())?.len() as u64 > INDEX_LIMIT {
        return Err(tr("The saved draft list is full. Remove one before saving another.",
            "La liste des brouillons est pleine. Retire un brouillon avant d’en ajouter un autre.").into());
    }
    store.set_private_durable(name, &entries).map_err(|_| unavailable())
}

fn summary(id: u64, draft: &Draft, goal: bool, cards: usize) -> SavedDraft {
    // Masquer avant de couper : un jeton tronqué peut ne plus être reconnu.
    let text = crate::compose::excerpts::prepare(&draft.text, None).text;
    let preview = text.trim_start().chars().take(96).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    SavedDraft { id, preview, files: draft.files.len(), cards, goal }
}

fn checked(set: &ExcerptSet, scope: &DraftScope) -> bool {
    set.profile == scope.profile && set.task == scope.task && set.writable() && set.version < u64::MAX - 1
        && !set.pieces.iter().any(|p| matches!(p, Piece::Other { .. }))
}

fn valid_files(draft: &Draft) -> bool {
    draft.files.len() <= ATTACHMENT_LIMITS.files && draft.files.iter().try_fold(0_u64, |total, file| {
        let (mime, data) = file.content.strip_prefix("data:")?.split_once(";base64,")?;
        let encoded = data.trim_end_matches('=');
        (!file.name.is_empty() && !mime.is_empty() && file.size <= ATTACHMENT_LIMITS.bytes
            && data.len() as u64 == file.size.div_ceil(3) * 4 && encoded.len() as u64 * 3 / 4 == file.size
            && encoded.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/')))
            .then(|| total + file.size)
    }).is_some_and(|size| size <= ATTACHMENT_LIMITS.bytes)
}

fn message(store: &Storage, scope: &DraftScope, entry: &SavedDraft) -> Result<(Draft, Option<ExcerptSet>), String> {
    let name = format!("{}.{}", key(scope), entry.id);
    let text = read(store, &name, MESSAGE_LIMIT)?.ok_or_else(unavailable)?;
    let body: Message = serde_json::from_str(&text).map_err(|_| unavailable())?;
    let set = body.pieces.as_ref().map(|raw| {
        ExcerptSet::parse(raw).filter(|set| checked(set, scope)).ok_or_else(unavailable)
    }).transpose()?;
    if body.key != name || !valid_files(&body.draft) || body.goal && body.draft.text.trim().is_empty()
        || is_empty_draft(Some(&body.draft)) && set.as_ref().is_none_or(|s| s.pieces.is_empty())
        || summary(entry.id, &body.draft, body.goal, set.as_ref().map_or(0, |s| s.pieces.len())) != *entry
    {
        return Err(unavailable());
    }
    Ok((body.draft, set))
}

impl SavedDrafts {
    pub fn read(scope: &DraftScope, cx: &App) -> Result<Self, String> {
        if AgentsStore::try_global(cx).and_then(|s| s.read(cx).saved_draft_scope(&scope.task)).as_ref() != Some(scope) {
            return Err(changed());
        }
        Ok(Self { scope: scope.clone(), entries: index(&storage(cx), &key(scope))? })
    }

    /// Les lignes indistinctes au début d'un volet étroit. Ne pas rouvrir
    /// un message court sans carte : le numéro distingue les copies exactes.
    pub fn similar_rows(&self) -> HashSet<u64> {
        let mut prefixes = HashMap::new();
        let mut similar = HashSet::new();
        for e in &self.entries {
            let prefix = e.preview.chars().take(24).collect::<String>();
            if let Some(other) = prefixes.insert(prefix, e.id) {
                similar.extend([other, e.id]);
            }
        }
        self.entries.iter().filter(|e| similar.contains(&e.id)
            && (e.cards != 0 || e.preview.chars().count() > 24)).map(|e| e.id).collect()
    }

    /// La vérification des pièces jointes peut relire plusieurs Mio. La vue
    /// revérifie encore la liste et le profil avant d'afficher ce résultat.
    pub fn preview(&self, id: u64, cx: &App) -> Task<Option<SavedPreview>> {
        let Some(entry) = self.entries.iter().find(|e| e.id == id).cloned() else { return Task::ready(None) };
        if !self.current(cx) { return Task::ready(None) }
        let store = storage(cx);
        let scope = self.scope.clone();
        cx.background_executor().spawn(async move {
            let (draft, set) = message(&store, &scope, &entry).ok()?;
            Some(SavedPreview::new(&draft, set.as_ref()))
        })
    }

    pub fn current(&self, cx: &App) -> bool {
        Self::read(&self.scope, cx).as_ref() == Ok(self)
    }

    pub(crate) fn forget(scope: &DraftScope, cx: &App) -> Result<(), String> {
        let store = storage(cx);
        let name = key(scope);
        if index(&store, &name)?.is_empty() { return Ok(()) }
        let _guard = store.guard(&name).map_err(|_| unavailable())?;
        for item in index(&store, &name)? {
            store.remove(&format!("{name}.{}", item.id)).map_err(|_| unavailable())?;
        }
        store.remove(&name).map_err(|_| unavailable())
    }
}

impl DraftsStore {
    pub fn saved_version(&self) -> u64 {
        self.saved_version
    }

    pub fn draft_stamp(&self, task: &str) -> DraftStamp {
        DraftStamp(self.draft_generation(task), self.edit_revision(task), self.excerpts_version(task))
    }

    pub fn has_draft(&self, task: &str) -> bool {
        self.occupied(task) || self.drafts.get(task).is_some_and(|d| !d.text.is_empty())
    }

    /// La liste vue et le brouillon vu sont tous deux revalidés. Deux fenêtres
    /// partagent DraftsStore, deux processus se départagent sur le même index.
    pub fn change_saved_drafts(
        &mut self, seen: &SavedDrafts, stamp: DraftStamp, action: DraftAction, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let scope = &seen.scope;
        let task = &scope.task;
        if AgentsStore::global(cx).read(cx).saved_draft_scope(task).as_ref() != Some(scope) { return Err(changed()) }
        let store = storage(cx);
        let name = key(scope);
        let _guard = store.guard(&name).map_err(|_| unavailable())?;
        let mut entries = index(&store, &name)?;
        self.saved_version = self.saved_version.wrapping_add(1);
        cx.notify();
        if entries != seen.entries || stamp != self.draft_stamp(task) { return Err(changed()) }
        let remove = |entries: &mut Vec<SavedDraft>, id: u64| {
            let i = entries.iter().position(|e| e.id == id).ok_or_else(changed)?;
            entries.remove(i);
            publish(&store, &name, entries)?;
            store.remove(&format!("{name}.{id}")).map_err(|_| unavailable())
        };
        if let DraftAction::Remove(id) = action { return remove(&mut entries, id) }
        if self.correction_id(task).is_some() || self.returned_message(task).is_some() {
            return Err(tr("Finish the correction or review the undone message before changing drafts.",
                "Termine la correction ou vérifie le message annulé avant de changer de brouillon.").into());
        }
        if !self.loaded || self.may_hide(task) || self.recovered.contains(task) || self.excerpts_hidden(task)
            || !self.excerpts_saved(task) || self.reading_attachments(task) || self.picking_folder(task)
            || self.excerpt_set(task).is_some_and(|s| !s.pieces.is_empty() && !checked(s, scope))
        {
            return Err(tr("Finish reviewing or loading this draft before moving it.",
                "Termine la relecture ou le chargement du brouillon avant de le déplacer.").into());
        }
        let occupied = self.has_draft(task);
        let restore = if let DraftAction::Restore { id, swap } = action {
            if occupied != swap { return Err(changed()) }
            let entry = entries.iter().find(|e| e.id == id).ok_or_else(changed)?;
            let (draft, pieces) = message(&store, scope, entry)?;
            Some((id, draft, pieces, entry.goal))
        } else { None };
        if occupied {
            let set = self.excerpt_set(task).filter(|s| !s.pieces.is_empty());
            let draft = self.draft(task);
            if self.goal_mode(task) && draft.text.trim().is_empty() {
                return Err(tr("Write a goal or leave goal mode before saving.",
                    "Écris un objectif ou quitte le mode Objectif avant de mettre ce brouillon de côté.").into());
            }
            if is_empty_draft(Some(&draft)) && set.is_none() {
                return Err(tr("Write a message before saving it.", "Écris un message avant de le mettre de côté.").into());
            }
            let id = rand::random::<u64>();
            let entry = summary(id, &draft, self.goal_mode(task), set.map_or(0, |s| s.pieces.len()));
            let item_key = format!("{name}.{id}");
            let body = Message { key: item_key.clone(), draft, goal: entry.goal, pieces: set.map(ExcerptSet::to_value) };
            if entries.iter().any(|e| e.id == id) || !valid_files(&body.draft) || !self.flush_rewind(task, cx) {
                return Err(unavailable());
            }
            let saved = (|| {
                store.set_private_durable(&item_key, &body).map_err(|_| unavailable())?;
                drop(body);
                // N'effacer le champ que si la copie entière est relisible avec ses cartes.
                drop(message(&store, scope, &entry)?);
                entries.insert(0, entry);
                publish(&store, &name, &entries)
            })();
            if let Err(error) = saved {
                // La synchronisation du répertoire peut échouer après publication.
                // Retirer la copie incomplète seulement si l'index ne l'annonce pas.
                if index(&store, &name).is_ok_and(|rows| !rows.iter().any(|e| e.id == id)) {
                    store.remove(&item_key).map_err(|_| unavailable())?;
                }
                return Err(error);
            }
            if !self.drop_draft(task, cx) || !self.excerpts_saved(task) { return Err(copied()) }
        } else if restore.is_none() {
            return Err(tr("Write a message before saving it.", "Écris un message avant de le mettre de côté.").into());
        }
        if let Some((id, draft, pieces, goal)) = restore {
            self.restore_detached(task, draft, pieces, goal, cx).map_err(|_| copied())?;
            self.next_draft(task);
            remove(&mut entries, id).map_err(|_| copied())?;
        }
        Ok(())
    }
}
