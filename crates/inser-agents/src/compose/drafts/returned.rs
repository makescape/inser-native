//! Cartes ajoutées par une annulation. Le texte du message n’est pas recopié
//! dans le marqueur. L’hôte le redonne au rétablissement du tour.

use super::*;
use crate::compose::references::sent::Restored;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ReturnedCards {
    prompt: String,
    text_len: usize,
    // L’identifiant distingue deux cartes identiques. Une retouche rend la carte
    // à la personne, même si elle revient ensuite au même contenu.
    stamps: BTreeMap<String, String>,
}

fn fingerprint(piece: &Piece) -> Option<String> {
    let value = match piece {
        Piece::Reference(r) => serde_json::to_string(r),
        Piece::Note(n) => serde_json::to_string(n),
        _ => return None,
    };
    Some(digest(&value.ok()?))
}

impl ReturnedMessage {
    pub(crate) fn original_text<'a>(&self, prompt: &'a str) -> Option<&'a str> {
        match &self.cards {
            None => Some(prompt),
            Some(saved) if saved.prompt == digest(prompt) => prompt.get(..saved.text_len),
            _ => None,
        }
    }
}

impl DraftsStore {
    /// Écrit les cartes avant de modifier le champ. Les identifiants dépendent de
    /// l’opération pour qu’une coupure entre les deux écritures ne les double pas.
    fn write_returned_set(&mut self, key: &str, mut set: ExcerptSet, cx: &mut Context<Self>) -> Result<(), ()> {
        set.version = set.version.checked_add(1).ok_or(())?;
        let entry = format!("{key}{EXCERPTS}");
        let store = local_store(cx);
        let written = if set.pieces.is_empty() {
            store.delete(StoreName::Drafts, &entry)
        } else {
            store.put(StoreName::Drafts, &entry, &set.to_value())
        };
        if let Err(e) = written {
            self.warn(&e, cx);
            return Err(());
        }
        self.notes_checked.remove(key);
        self.shown_read.remove(key);
        self.excerpts_known.insert(key.to_owned());
        self.excerpts.insert(key.to_owned(), set);
        cx.emit(DraftsEvent::Changed);
        cx.notify();
        Ok(())
    }

    pub(crate) fn put_returned_cards(
        &mut self, key: &str, message: &mut ReturnedMessage, prompt: &str, restored: Restored, cx: &mut Context<Self>,
    ) -> Result<(), ()> {
        if self.excerpts_ready(key, cx).is_err() || !self.excerpts_saved(key) { return Err(()) }
        let mut set = self.excerpts.get(key).cloned().unwrap_or_else(|| ExcerptSet::new(&message.profile, key));
        if !set.writable() || set.task != key || (!set.pieces.is_empty() && set.profile != message.profile) {
            // Garder le texte complet devant un brouillon d’un autre profil ou d’une version plus récente.
            return Ok(());
        }
        set.profile.clone_from(&message.profile);
        let mut stamps = BTreeMap::new();
        let mut add = Vec::new();
        let operation = digest(&message.operation);
        for (index, mut piece) in restored.pieces.into_iter().enumerate() {
            let id = format!("undo-{operation}-{index}");
            match &mut piece {
                Piece::Note(n) => n.id.clone_from(&id),
                Piece::Reference(r) => r.id.clone_from(&id),
                _ => return Err(()),
            }
            if let Some(old) = set.pieces.iter().find(|p| p.id() == Some(&id)) {
                if *old != piece { continue }
            } else {
                add.push(piece.clone());
            }
            stamps.insert(id, fingerprint(&piece).ok_or(())?);
        }
        if !add.is_empty() {
            set.pieces.splice(..0, add);
            self.write_returned_set(key, set, cx)?;
        }
        message.cards = Some(ReturnedCards { prompt: digest(prompt), text_len: restored.text_len, stamps });
        Ok(())
    }

    pub(crate) fn take_returned_cards(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.returned.get(key).is_none_or(|m| m.cards.is_none()) { return true }
        if self.excerpts_ready(key, cx).is_err() || !self.excerpts_saved(key) { return false }
        let Some(mut set) = self.excerpts.get(key).cloned() else { return true };
        let Some(saved) = self.returned.get(key).filter(|m| m.profile == set.profile) else { return true };
        let Some(cards) = &saved.cards else { return true };
        if set.task != key || !set.writable() { return true }
        let count = set.pieces.len();
        set.pieces.retain(|p| {
            let Some(stamp) = p.id().and_then(|id| cards.stamps.get(id)) else { return true };
            fingerprint(p).as_ref() != Some(stamp)
        });
        count == set.pieces.len() || self.write_returned_set(key, set, cx).is_ok()
    }

    pub(super) fn release_changed_cards(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(cards) = self.returned.get_mut(key).and_then(|m| m.cards.as_mut()) else { return };
        let Some(set) = self.excerpts.get(key) else { return };
        let count = cards.stamps.len();
        cards.stamps.retain(|id, stamp| {
            set.pieces.iter().find(|p| p.id() == Some(id.as_str())).and_then(fingerprint).as_ref() == Some(stamp)
        });
        if cards.stamps.len() != count {
            self.write(key, cx);
        }
    }
}
