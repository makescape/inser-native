//! Le texte d’une citation ne suffit jamais à lui attribuer une source dans le fil.
//! Les positions viennent de la pièce typée, prises lors de l’écriture de son bloc.
//! Le reçu local ne garde ni deuxième copie du texte, ni chemin, ni clé d’envoi.

use super::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use crate::compose::attachments::split_attachments;
use crate::compose::excerpts::{ExcerptSet, Piece, prompt_block};
use crate::compose::notes::note_block;
use crate::compose::queue::key_digest;
use crate::harness::{Block, Entry, JournalEvent, Role};

mod recovery;
pub(crate) use recovery::Restored;

const MAX_QUOTES: usize = 32;

/// Chaque hôte donne sa propre empreinte de la clé. Bash utilise FNV-1a 128
/// (daemon/admission.rs). Ce repère ne remplace jamais le reçu du texte complet.
pub(crate) fn quote_key_digest(bash: bool, id: &str) -> String {
    if !bash {
        return key_digest(id);
    }
    let mut h = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58du128;
    for b in id.bytes() {
        h = (h ^ u128::from(b)).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
    }
    format!("{h:032x}")
}

/// L’index seul peut désigner une autre entrée après réécriture du transcript.
/// Même lecture que le sélecteur de citation, y compris les blocs de texte multiples.
pub(crate) fn source_version(entries: &[Entry], seq: i64, expected: Option<&Reference>) -> Option<String> {
    let mut matching = entries.iter().filter(|e| e.seq == seq);
    let e = matching.next()?;
    if matching.next().is_some() || expected.is_some_and(|r| r.profile.starts_with("bash-") && e.turn.is_none_or(|t| t <= 0)) {
        return None;
    }
    let role = match e.role {
        Role::User => "user",
        Role::Assistant => "assistant",
        _ => return None,
    };
    let text = e.content.iter().filter_map(Block::message_text).collect::<Vec<_>>().join("\n");
    let version = digest(&text);
    if expected.is_some_and(|r| r.author.as_deref() != Some(role) || r.version.as_ref() != Some(&version)) {
        return None;
    }
    Some(digest(&serde_json::to_string(&(seq, e.turn, role, version)).ok()?))
}

/// Une citation telle que le fil la montre, une fois son admission vérifiée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentQuote {
    pub task: String,
    pub seq: i64,
    pub version: String,
    pub title: String,
    pub text: String,
    pub instruction: Option<String>,
}

impl SentQuote {
    pub fn label(&self) -> String {
        let label = tr("Quote", "Citation");
        if self.title.trim().is_empty() { label.into() } else { format!("{label} · {}", self.title) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotedMessage {
    /// Le message sans ses seules citations attestées, avec les remarques de revue éventuelles.
    pub body: String,
    pub quotes: Vec<SentQuote>,
}

/// Une consultation en lecture seule. La carte et la recherche utilisent le même résultat,
/// indépendamment des mises à jour du texte en cours de génération.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SentQuotes {
    pub(crate) scope: String,
    pub(crate) receipts: Rc<Vec<Receipt>>,
    pub(crate) bash: bool,
    admissions: Rc<BTreeMap<i64, Admission>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Admission {
    turn: i64,
    key: String,
    /// La position Bash est réutilisable. Vérifier aussi les éventuels suffixes de fichiers.
    full: Option<String>,
}

impl SentQuotes {
    /// La preuve vient de l’association unique admission/départ au journal. Un échec,
    /// un doublon ou un champ coupé ne permettent pas de conclure.
    pub(crate) fn verify(&mut self, task: &str, events: &[JournalEvent]) {
        let mut seqs = HashSet::new();
        let mut by_id = HashMap::<&str, Vec<&JournalEvent>>::new();
        let mut counts = HashMap::<&str, usize>::new();
        self.admissions = Rc::default();
        for event in events {
            if event.task_id != task || event.seq <= 0 || !seqs.insert(event.seq) {
                return;
            }
            if let Some(id) = event.payload.get("admissionId").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                by_id.entry(id).or_default().push(event);
            }
            if let Some(key) = event.payload.get("idempotencyKeyDigest").and_then(|v| v.as_str()) {
                *counts.entry(key).or_default() += 1;
            }
        }
        let mut admitted = BTreeMap::new();
        for mut pair in by_id.into_values().filter(|v| v.len() == 2) {
            pair.sort_unstable_by_key(|e| e.seq);
            let (queued, started) = (pair[0], pair[1]);
            if queued.kind != "turn.queued_by_user" || queued.turn.is_some() || started.kind != "turn.started"
                || queued.payload.contains_key("decision") || started.payload.contains_key("decision")
            {
                continue;
            }
            let Some(turn) = started.turn.filter(|n| *n > 0) else { continue };
            let Some(key) = queued.payload.get("idempotencyKeyDigest").and_then(|v| v.as_str()) else { continue };
            if counts.get(key) == Some(&1) && self.receipts.iter().any(|r| {
                r.key_digest == key && r.matches_journal(&self.scope, queued, started)
            }) {
                admitted.insert(started.seq, Admission { turn, key: key.to_owned(), full: None });
            }
        }
        self.admissions = Rc::new(admitted);
    }

    pub(crate) fn verify_bash(&mut self, task: &str, entries: &[Entry], starts: &[JournalEvent]) {
        self.admissions = Rc::default();
        if !self.bash {
            return;
        }
        let mut by_turn = HashMap::new();
        let mut seqs = HashSet::new();
        let mut keys = HashSet::new();
        for start in starts {
            let Some(turn) = start.turn.filter(|n| *n > 0) else { return };
            if start.task_id != task || start.kind != "turn.started" || start.seq <= 0 || !seqs.insert(start.seq)
                || by_turn.insert(turn, start).is_some()
                || start.payload.get("idempotencyKeyDigest").and_then(|v| v.as_str()).is_some_and(|k| !keys.insert(k))
            {
                return;
            }
        }
        let mut admitted = BTreeMap::new();
        let mut seen = HashSet::new();
        seqs.clear();
        for group in entries.chunk_by(|a, b| a.turn == b.turn) {
            if group.iter().any(|e| e.seq <= 0 || !seqs.insert(e.seq)) {
                return;
            }
            let Some(turn) = group[0].turn.filter(|n| *n > 1) else { continue };
            if !seen.insert(turn) {
                return;
            }
            let Some(start) = by_turn.get(&turn) else { continue };
            let Some(key) = start.payload.get("idempotencyKeyDigest").and_then(|v| v.as_str()) else { continue };
            if !self.receipts.iter().any(|r| r.key_digest == key) {
                continue;
            }
            // Le daemon écrit le prompt en tête du tour, précédé au plus de sa
            // notice de changement de moteur. Un guidage n’est jamais ce prompt.
            let rows = match group {
                [e, rest @ ..] if e.role == Role::System && matches!(
                    e.content.as_slice(), [Block::Notice { kind, .. }] if kind == "task.engine_changed"
                ) => rest,
                _ => group,
            };
            let Some((e, other)) = rows.split_first() else { continue };
            let [Block::Text { text }] = e.content.as_slice() else { continue };
            if e.role != Role::User || e.origin.is_some()
                || start.payload.get("consigne").and_then(|v| v.as_str()) != Some(text)
                || other.iter().any(|row| row.role == Role::User && row.content == e.content)
            {
                continue;
            }
            // Une simple liste ressemblant au suffixe de pièces jointes ne
            // suffit pas à la détacher de la consigne vérifiée par le reçu.
            let (prompt, files) = split_attachments(text);
            match (start.payload.get("editorPrompt"), start.payload.get("editorAttachments")) {
                (None, None) if files.is_empty() => {}
                (Some(original), Some(serde_json::Value::Array(paths))) if !files.is_empty()
                    && original.as_str() == Some(&prompt) && paths.len() == files.len()
                    && paths.iter().zip(files).all(|(item, file)| item["path"].as_str() == Some(&file.path)) => {}
                _ => continue,
            }
            admitted.insert(e.seq, Admission { turn, key: key.to_owned(), full: Some(digest(text)) });
        }
        self.admissions = Rc::new(admitted);
    }

    fn by_key(&self, key: &str) -> Option<&Receipt> {
        let mut matches = self.receipts.iter().filter(|r| r.key_digest == key);
        let r = matches.next()?;
        matches.next().is_none().then_some(r)
    }

    pub(crate) fn admits(&self, id: &str, text: &str) -> bool {
        self.by_key(&quote_key_digest(self.bash, id)).is_some_and(|r| r.matches(&self.scope, text))
    }

    pub fn echo(&self, id: &str, text: &str) -> Option<Arc<QuotedMessage>> {
        self.by_key(&quote_key_digest(self.bash, id))?.display(&self.scope, text).map(Arc::new)
    }

    pub(crate) fn admitted(&self, e: &Entry) -> Option<(&Receipt, String)> {
        let admission = self.admissions.get(&e.seq)?;
        let [Block::Text { text }] = e.content.as_slice() else { return None };
        if e.role != Role::User || e.origin.is_some() || e.turn != Some(admission.turn)
            || admission.full.as_ref().is_some_and(|expected| *expected != digest(text))
        {
            return None;
        }
        let receipt = self.by_key(&admission.key)?;
        let body = split_attachments(text).0;
        receipt.matches(&self.scope, &body).then_some((receipt, body))
    }

    pub fn entry(&self, e: &Entry) -> Option<Arc<QuotedMessage>> {
        let (receipt, body) = self.admitted(e)?;
        receipt.display(&self.scope, &body).map(Arc::new)
    }
}

/// Plages dans le bloc, et position du bloc dans le message entier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Mark {
    at: usize,
    len: usize,
    task: Range<usize>,
    seq: i64,
    version: String,
    title: Range<usize>,
    text: Range<usize>,
    instruction: Option<Range<usize>>,
    // Absent des premiers reçus DEV-INS-175. Leur empreinte reste identique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<recovery::QuoteOrigin>,
}

fn append(block: &mut String, text: &str) -> Range<usize> {
    let start = block.len();
    block.push_str(text);
    start..block.len()
}

fn literal(block: &mut String, text: &str) -> Range<usize> {
    let fence = fence_for(text);
    block.push_str(&fence);
    block.push('\n');
    let range = append(block, text);
    block.push('\n');
    block.push_str(&fence);
    range
}

/// Le même rédacteur sert à l’aperçu, à l’envoi et au relevé des bornes.
pub(super) fn block(r: &Reference, task: &str, seq: i64) -> (String, Mark) {
    let what = if r.range.is_some() { "Quote" } else { "Message" };
    let mut block = format!("{what} from thread \"");
    let title = append(&mut block, &r.label);
    block.push('"');
    if !r.place.is_empty() {
        block.push_str(&format!(" ({})", r.place));
    }
    block.push_str(", thread ");
    let task = append(&mut block, task);
    block.push_str(&format!(", message {seq}"));
    if let Some(author) = &r.author {
        block.push_str(&format!(" by {author}"));
    }
    block.push_str(":\n");
    let text = literal(&mut block, &r.text);
    let instruction = r.instruction.as_deref().map(|note| {
        block.push_str("\n\nUser instruction for this quote:\n");
        literal(&mut block, note)
    });
    let mark = Mark { at: 0, len: block.len(), task, seq, version: String::new(), title, text, instruction, origin: None };
    (block, mark)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub key_digest: String,
    marks: Vec<Mark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<recovery::NoteOrigin>,
    seal: String,
}

impl Receipt {
    /// La pièce jointe peut ajouter un suffixe à la consigne au départ. Un hôte
    /// qui coupe les charges longues garde l'identifiant et l'empreinte de clé.
    fn matches_journal(&self, scope: &str, queued: &JournalEvent, started: &JournalEvent) -> bool {
        let mut prompt = None;
        for event in [queued, started] {
            match event.payload.get("consigne") {
                Some(serde_json::Value::String(text)) => {
                    if let Some(first) = prompt {
                        if first != text && first != &split_attachments(text).0 {
                            return false;
                        }
                    } else {
                        prompt = Some(text);
                    }
                }
                None if event.payload.get("truncated").is_some_and(|v| v.is_string()) => {}
                _ => return false,
            }
        }
        prompt.is_none_or(|p| self.seal(scope, &split_attachments(p).0).as_ref() == Some(&self.seal))
    }

    /// Une altération des positions, de la clé, du profil ou du texte rend la preuve inutilisable.
    fn seal(&self, scope: &str, body: &str) -> Option<String> {
        let original = (scope, &self.key_digest, &self.marks, digest(body));
        let payload = if self.notes.is_empty() {
            serde_json::to_string(&original)
        } else {
            serde_json::to_string(&(original, &self.notes))
        }.ok()?;
        Some(digest(&payload))
    }

    pub(crate) fn matches(&self, scope: &str, body: &str) -> bool {
        (1..=MAX_QUOTES).contains(&(self.notes.len() + self.marks.len()))
            && self.seal(scope, body).as_ref() == Some(&self.seal)
    }

    /// Appelée uniquement sur la voie du compositeur, après relecture de toutes les pièces.
    pub(crate) fn record<'a>(
        scope: &str, key_digest: String, body: &str, pieces: &ExcerptSet, entries: impl Fn(&str) -> &'a [Entry],
    ) -> Option<Self> {
        if !pieces.references().any(|r| matches!(r.source, SourceKey::Message { .. })) && pieces.notes().next().is_none() {
            return None;
        }
        // Toute la fin doit être celle des pièces dans l’ordre exact du brouillon.
        // En partant de la fin, une copie libre identique dans le texte reste libre.
        let mut tail = body;
        let mut marks = Vec::new();
        let mut notes = Vec::new();
        for piece in pieces.pieces.iter().rev() {
            let (wire, mark) = match piece {
                Piece::Reference(r) => match &r.source {
                    SourceKey::Message { task, seq } if r.valid() && r.profile == pieces.profile => {
                        let (wire, mut mark) = block(r, task, *seq);
                        mark.version = source_version(entries(task), *seq, Some(r))?;
                        mark.origin = Some(recovery::QuoteOrigin::of(r)?);
                        (wire, Some(mark))
                    }
                    SourceKey::Message { .. } => return None,
                    SourceKey::Pull(_) => (reference_block(r), None),
                },
                Piece::Excerpt(e) => (prompt_block(e), None),
                Piece::Note(n) => (note_block(n), None),
                Piece::Other { .. } => return None,
            };
            tail = tail.strip_suffix(&wire)?;
            if let Piece::Note(note) = piece {
                notes.push(recovery::NoteOrigin::of(note, tail.len(), wire.len())?);
            }
            if let Some(mut mark) = mark {
                mark.at = tail.len();
                marks.push(mark);
            }
            if marks.len() + notes.len() > MAX_QUOTES {
                return None;
            }
            if !tail.is_empty() {
                tail = tail.strip_suffix("\n\n")?;
            }
        }
        let mut proof = Self { key_digest, marks, notes, seal: String::new() };
        proof.seal = proof.seal(scope, body)?;
        Some(proof)
    }

    pub(crate) fn display(&self, scope: &str, body: &str) -> Option<QuotedMessage> {
        if self.marks.is_empty() || !self.matches(scope, body) {
            return None;
        }
        let mut rest = body.to_owned();
        let mut quotes = Vec::new();
        for m in &self.marks {
            let end = m.at.checked_add(m.len)?;
            let block = rest.get(m.at..end)?;
            let task = block.get(m.task.clone())?;
            let title = block.get(m.title.clone())?;
            quotes.push(SentQuote {
                task: task.to_owned(), seq: m.seq, version: m.version.clone(),
                title: if title == task { String::new() } else { title.to_owned() },
                text: block.get(m.text.clone())?.to_owned(),
                instruction: match &m.instruction {
                    Some(range) => Some(block.get(range.clone())?.to_owned()),
                    None => None,
                },
            });
            let range = if m.at > 0 {
                rest.get(..m.at)?.strip_suffix("\n\n")?.len()..end
            } else if end < rest.len() {
                rest.get(end..)?.strip_prefix("\n\n")?;
                0..end + 2
            } else {
                0..end
            };
            rest.replace_range(range, "");
        }
        quotes.reverse();
        Some(QuotedMessage { body: rest, quotes })
    }
}
