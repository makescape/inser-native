//! Métadonnées que le bloc envoyé ne donne pas (plage au sein du message source,
//! bornes complètes d’un diff). Ni nouvelle copie des textes, ni chemin de dossier.

use super::*;
use crate::compose::excerpts::compose_checked;
use crate::compose::notes::{ReviewNote, sent::split_notes, shown::Compared};
use crate::store::AgentsStore;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct QuoteOrigin {
    range: Option<(usize, usize)>,
    version: String,
    author: String,
    masked: usize,
    folder: String,
}

impl QuoteOrigin {
    pub(super) fn of(r: &Reference) -> Option<Self> {
        Some(Self {
            range: r.range, version: r.version.clone()?, author: r.author.clone()?,
            masked: r.masked, folder: digest(&r.origin),
        })
    }
}

impl Mark {
    fn restore(&self, store: &AgentsStore, body: &str) -> Option<Reference> {
        let wire = body.get(self.at..self.at.checked_add(self.len)?)?;
        let task = wire.get(self.task.clone())?;
        let folder = &store.tasks.get(task)?.repo;
        let project = (!crate::derive::is_loose(task, folder)).then(|| crate::catalog::folder_key(folder));
        let passage = wire.get(self.text.clone())?;
        let label = wire.get(self.title.clone())?.to_owned();
        let location = wire.get(self.title.end..self.task.start)?.strip_prefix('"')?.strip_suffix(", thread ")?;
        let place = if location.is_empty() { "" } else { location.strip_prefix(" (")?.strip_suffix(')')? };
        let source = store.logs.get(task).filter(|log| log.loaded);
        if let Some(log) = source
            && source_version(&log.entries, self.seq, None)? != self.version
        {
            return None;
        }
        let origin = if let Some(saved) = &self.origin {
            if digest(folder) != saved.folder { return None }
            saved.clone()
        } else {
            // Ancien reçu. Sans plage enregistrée, seule une occurrence exacte et
            // unique dans la version attestée du message permet de la retrouver.
            let entry = source?.entries.iter().find(|e| e.seq == self.seq)?;
            let text = entry.content.iter().filter_map(Block::message_text).collect::<Vec<_>>().join("\n");
            let range = if wire.starts_with("Quote ") {
                let at = text.find(passage)?;
                if text.rfind(passage)? != at { return None }
                Some((at, at + passage.len()))
            } else {
                if text != passage { return None }
                None
            };
            let author = match entry.role { Role::Assistant => "assistant", Role::User => "user", _ => return None };
            QuoteOrigin { range, version: digest(&text), author: author.into(), masked: 0, folder: digest(folder) }
        };
        let instruction = match &self.instruction {
            None => None,
            Some(span) => Some(wire.get(span.clone())?.to_owned()),
        };
        let r = Reference {
            v: if instruction.is_some() { REFERENCE_WITH_INSTRUCTION } else { REFERENCE_V },
            id: "reference".into(), profile: store.draft_profile(), origin: folder.clone(), project,
            source: SourceKey::Message { task: task.into(), seq: self.seq },
            label, place: place.into(), author: Some(origin.author), version: Some(origin.version),
            range: origin.range, masked: origin.masked, text: passage.into(), digest: digest(passage),
            // Le retour au brouillon n’accorde jamais un nouveau transfert.
            instruction, consent: None, pull: None,
        };
        (r.valid() && reference_block(&r) == wire).then_some(r)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct NoteOrigin {
    at: usize,
    len: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkout: Option<String>,
    format: u32,
    base: String,
    head: String,
    commit: Option<String>,
    masked: usize,
    identity: String,
}

impl NoteOrigin {
    pub(super) fn of(note: &ReviewNote, at: usize, len: usize) -> Option<Self> {
        if !note.valid() || note.detached { return None }
        let commit = match &note.compared {
            Some(Compared::Commit { id } | Compared::SingleCommit { id }) => Some(id.clone()),
            _ => None,
        };
        let mut normalized = note.clone();
        normalized.id.clear();
        normalized.comment = normalized.comment.trim().into();
        Some(Self {
            at, len, format: note.note_format, base: note.base.clone(), head: note.head.clone(), commit,
            checkout: note.checkout.clone(),
            masked: note.masked, identity: digest(&serde_json::to_string(&normalized).ok()?),
        })
    }

    fn restore(&self, store: &AgentsStore, task: &str, body: &str) -> Option<ReviewNote> {
        let wire = body.get(self.at..self.at.checked_add(self.len)?)?;
        let (rest, mut notes) = split_notes(wire);
        if !rest.is_empty() || notes.len() != 1 { return None }
        let n = notes.pop()?;
        let compared = match (&self.commit, n.compared) {
            (Some(id), Compared::Commit { .. }) => Some(Compared::Commit { id: id.clone() }),
            (Some(id), Compared::SingleCommit { .. }) => Some(Compared::SingleCommit { id: id.clone() }),
            (None, Compared::Session) if self.format == 1 => None,
            (None, other) => Some(other),
            _ => return None,
        };
        let mut note = ReviewNote {
            checkout: self.checkout.clone(),
            id: "note".into(), note_format: self.format, repo: store.tasks.get(task)?.repo.clone(),
            path: n.path, old_path: n.old_path, old_path_unknown: n.old_path_unknown, side: n.side, first_line: n.first, last_line: n.last,
            base: self.base.clone(), head: self.head.clone(), digest: digest(&n.excerpt),
            excerpt: n.excerpt, comment: n.comment, masked: self.masked, detached: false,
            compared, unchanged: n.unchanged,
        };
        if Self::of(&note, self.at, self.len)? != *self {
            // Le diff peut désigner la copie alors que le fil nomme son projet.
            // Seule l’identité exacte de la note d’origine départage les deux.
            // Pendant l’actualisation, on n’emprunte au relevé précédent que ce
            // nom. L’envoi exigera encore la relecture des lignes et du tour.
            note.repo.clone_from(&store.changes.get(task)?.data()?.repo);
            if Self::of(&note, self.at, self.len)? != *self { return None }
        }
        (note_block(&note) == wire).then_some(note)
    }
}

pub(crate) struct Restored {
    pub text_len: usize,
    pub pieces: Vec<Piece>,
}

impl Restored {
    pub(crate) fn summary(&self, body: &str) -> String {
        let mut lines = Vec::new();
        if let Some(text) = body.get(..self.text_len).filter(|s| !s.is_empty()) {
            lines.push(text.to_owned());
        }
        for piece in &self.pieces {
            match piece {
                Piece::Reference(r) => {
                    lines.push(format!("{} « {} »", tr("Quote", "Citation"), r.text));
                    if !r.instruction().is_empty() {
                        lines.push(format!("{} · {}", tr("Instruction", "Consigne"), r.instruction()));
                    }
                }
                Piece::Note(n) => {
                    let label = if n.is_quote() { tr("Code quote", "Citation de code") } else { tr("Review note", "Remarque") };
                    lines.push(format!("{label} · {} · {}", n.display_path(), n.place_label()));
                    lines.push(if n.comment.is_empty() { n.excerpt.clone() } else { n.comment.clone() });
                }
                _ => return body.to_owned(),
            }
        }
        lines.join("\n")
    }
}

impl Receipt {
    /// La preuve voyage avec l’étape d’annulation avant que l’entrée disparaisse du fil.
    pub(crate) fn token(&self, operation: &str, turn: i64) -> String {
        digest(&format!("{}\0{operation}\0{turn}", self.seal))
    }

    pub(crate) fn restore(&self, store: &AgentsStore, task: &str, scope: &str, body: &str) -> Option<Restored> {
        if !self.matches(scope, body) { return None }
        let mut parts = Vec::new();
        for mark in &self.marks {
            parts.push((mark.at, Piece::Reference(mark.restore(store, body)?)));
        }
        for note in &self.notes {
            parts.push((note.at, Piece::Note(note.restore(store, task, body)?)));
        }
        parts.sort_unstable_by_key(|(at, _)| *at);
        let start = parts.first()?.0;
        let free = if start == 0 { "" } else { body.get(..start)?.strip_suffix("\n\n")? };
        let pieces = parts.into_iter().map(|(_, p)| p).collect::<Vec<_>>();
        // Toutes les pièces reconnues doivent reformer exactement la fin du message.
        // Un texte libre identique n’est jamais consommé par cette comparaison.
        (compose_checked(free, &pieces, |_| Ok(())).ok()? == body).then_some(Restored { text_len: free.len(), pieces })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TaskLog;
    use serde_json::json;

    #[test]
    fn dev_ins_199_la_generation_reste_dans_le_recu_local_de_la_remarque() {
        use crate::compose::notes::shown::{Anchor, capture_shown};
        use crate::harness::{DiffKind, DiffLine};
        let task = "desk-test";
        let mut store = AgentsStore::empty();
        store.tasks.insert(task.into(), serde_json::from_value(json!({
            "taskId":task, "repo":"/projet", "engine":"claude", "state":"idle"
        })).unwrap());
        let anchor = Anchor {
            compared: Compared::Unstaged, repo: "/projet".into(), checkout: Some(digest("copie")),
            base: String::new(), head: String::new(),
        };
        let line = DiffLine { kind: DiffKind::Add, a: None, b: Some(1), text: "RIZ".into() };
        let note = capture_shown(&anchor, "sillon.txt", None, &[line], (0, 0), "Quel poids ?", "n1".into()).unwrap();
        let wire = note_block(&note);
        assert!(!wire.contains(anchor.checkout.as_deref().unwrap()));
        assert!(!wire.contains("/projet"));
        let saved = NoteOrigin::of(&note, 0, wire.len()).unwrap();
        let mut read: NoteOrigin = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(read.restore(&store, task, &wire).unwrap().checkout, note.checkout);
        read.checkout = Some(digest("autre copie"));
        assert!(read.restore(&store, task, &wire).is_none());
    }

    #[test]
    fn dev_ins_205_portee_et_generation_de_la_remarque_apres_relecture_du_recu() {
        use crate::compose::notes::shown::{Anchor, capture_shown};
        use crate::harness::{DiffKind, DiffLine};
        let task = "desk-test";
        let mut store = AgentsStore::empty();
        store.tasks.insert(task.into(), serde_json::from_value(json!({
            "taskId":task, "repo":"/projet", "engine":"claude", "state":"idle"
        })).unwrap());
        let (base, head) = ("a".repeat(40), "b".repeat(40));
        let single = Compared::SingleCommit { id: head.clone() };
        for (compared, from, to) in [
            (Compared::BranchFolder { name: "sujet/(l'été),x".into() }, base.clone(), String::new()),
            (single.clone(), base, head.clone()),
            (single, String::new(), head.clone()),
        ] {
            let anchor = Anchor { compared, repo: "/projet".into(), checkout: Some(digest("copie")), base: from, head: to };
            let line = DiffLine { kind: DiffKind::Add, a: None, b: Some(1), text: "SEIGLE".into() };
            let note = capture_shown(&anchor, "sillon.txt", None, &[line], (0, 0), "Quel poids ?", "n1".into()).unwrap();
            let wire = note_block(&note);
            assert!(!wire.contains(anchor.checkout.as_deref().unwrap()) && !wire.contains("/projet"));
            let saved = NoteOrigin::of(&note, 0, wire.len()).unwrap();
            let restored = saved.restore(&store, task, &wire).unwrap();
            assert_eq!(restored.compared, note.compared);
            assert_eq!(restored.checkout, note.checkout);
            assert_eq!((restored.base, restored.head), (note.base, note.head));
            let altered = NoteOrigin { checkout: Some(digest("autre copie")), ..saved };
            assert!(altered.restore(&store, task, &wire).is_none());
        }
    }

    #[test]
    fn dev_ins_193_ancien_recu_source_et_occurrence_uniques_obligatoires() {
        let task = "desk-test";
        let mut store = AgentsStore::empty();
        store.tasks.insert(task.into(), serde_json::from_value(json!({
            "taskId":task, "repo":"/exemple", "engine":"claude", "state":"idle"
        })).unwrap());
        for (text, unique) in [("FRAMBOISE ici", true), ("FRAMBOISE puis FRAMBOISE", false)] {
            let source = MessageSnapshot {
                task: task.into(), seq: 799, project: Some("/exemple".into()), place: "exemple".into(),
                origin: "/exemple".into(), title: "Test en été".into(), author: "assistant".into(),
                text: text.into(), archived: false,
            };
            let entry = Entry {
                v: 1, seq: 799, ts_ms: 10, turn: Some(12), role: Role::Assistant,
                message: None, content: vec![Block::text(text)], origin: None,
            };
            let profile = store.draft_profile();
            let mut reference = quote(&source, Some(0..9), &profile, Some("/exemple"), false).unwrap();
            reference.id = "r1".into();
            reference.set_instruction(&quote_instruction("MELON").unwrap()).unwrap();
            let wire = reference_block(&reference);
            let mut set = ExcerptSet::new(&profile, task);
            set.pieces.push(Piece::Reference(reference.clone()));
            let key = "test";
            let mut receipt = Receipt::record(key, key_digest("message"), &wire, &set, |_| std::slice::from_ref(&entry)).unwrap();
            receipt.marks[0].origin = None;
            // Forme de l’ancien reçu. Il ne contenait que les positions dans le message envoyé.
            let payload = serde_json::to_string(&(key, &receipt.key_digest, &receipt.marks, digest(&wire))).unwrap();
            receipt.seal = digest(&payload);
            let old = serde_json::to_value(&receipt).unwrap();
            assert!(old.get("notes").is_none() && old["marks"][0].get("origin").is_none());
            let receipt: Receipt = serde_json::from_value(old).unwrap();
            assert_eq!(receipt.display(key, &wire).unwrap().quotes[0].text, "FRAMBOISE");
            store.logs.remove(task);
            assert!(receipt.restore(&store, task, key, &wire).is_none());
            store.logs.insert(task.into(), TaskLog { loaded: true, entries: vec![entry], delta: None });
            let cards = receipt.restore(&store, task, key, &wire);
            assert_eq!(cards.is_some(), unique);
            if let Some(cards) = cards {
                let [Piece::Reference(r)] = cards.pieces.as_slice() else { panic!() };
                assert_eq!(r.instruction(), "MELON");
                assert_eq!(r.range, reference.range);
                assert_eq!(r.source, reference.source);
                assert_eq!(r.version, reference.version);
                assert!(r.consent.is_none());
            }
            store.logs.get_mut(task).unwrap().entries[0].turn = Some(13);
            assert!(receipt.restore(&store, task, key, &wire).is_none());
        }
    }
}
