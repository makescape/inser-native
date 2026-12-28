//! US48 · AC-48.4 · un lien révocable vers **un seul fil**, en lecture seule, jusqu'à une échéance.
//!
//! Contrat `inser.thread/1`. Il reprend les refus et la règle d'accès d'`inser.guest/1`
//! ([`super::check`]) sans en élargir le contenu : ce n'est ni une version de bibliothèque, ni un
//! rattachement (`attachment`). Un lecteur ne devient jamais un appareil associé, ne reçoit ni
//! projet, ni session, ni identifiant du fil, et ne peut rien écrire.
//!
//! - **Contenu figé.** À la création, les messages du fil jusqu'au tour choisi sont expurgés, mis en
//!   pages et copiés. Le serveur ne lit que cette copie : un tour ajouté ensuite, un autre fil ou
//!   une autre version n'existent pas pour lui.
//! - **Contrôle à chaque page.** Secret, révocation et échéance sont relus avant et après chaque
//!   lecture, puis pendant l'envoi ([`ThreadStore::still`]).
//! - **Révocation.** Le lien est fermé d'abord, puis la copie est effacée du disque. Ce qui a déjà été
//!   lu ne peut pas être repris.
//!
//! Ce contrat est servi par le transport local de l'hôte (`attachment::link`), à un lecteur du
//! **même** utilisateur sur la **même** machine. Aucun lien public n'existe.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use super::{check, expurgate, valid_duration, valid_share_id, AccessState, Method, Refusal, Right, State};
use crate::catalog::sha256_of_bytes;
use crate::harness::private_files as files;
use crate::i18n::tr;

pub const CONTRACT: &str = "inser.thread/1";
/// Partages gardés au plus, clos compris ; les plus anciens clos cèdent leur place.
pub const MAX_SHARES: usize = 64;
/// Au-delà, le fil est trop long pour un partage : choisir un tour antérieur.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
/// Un message plus long est coupé, et l'aperçu le dit.
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024;
/// Lecteurs reconnus par lien ; au-delà, le plus ancien serait recompté s'il revenait.
const MAX_READERS: usize = 128;
const PAGE_BYTES: usize = 64 * 1024;
const PAGE_MESSAGES: usize = 40;
const RECORD_MAX: u64 = 64 * 1024;
const PAGE_MAX: u64 = 1024 * 1024;
const FORMAT: u32 = 1;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Qui parle dans un message partagé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    User,
    Agent,
}

impl Author {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => tr("You", "Toi"),
            Self::Agent => tr("Agent", "Agent"),
        }
    }

    /// Vu par le lecteur : l'auteur du fil n'est pas lui.
    pub fn reader_label(self) -> &'static str {
        match self {
            Self::User => tr("Thread owner", "Propriétaire du fil"),
            Self::Agent => tr("Agent", "Agent"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub turn: u32,
    pub author: Author,
    pub text: String,
}

/// Le fil tel que le propriétaire l'a sous les yeux, avant expurgation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capture {
    /// Identifiant de la session : reste sur l'hôte.
    pub session: String,
    pub title: String,
    pub messages: Vec<Message>,
    /// Tour de chaque fichier ou image joint par l'utilisateur : compté, jamais partagé.
    pub attached: Vec<u32>,
}

impl Capture {
    pub fn last_turn(&self) -> u32 {
        self.messages.iter().map(|m| m.turn).max().unwrap_or(0)
    }
}

/// Exactement ce que le lecteur recevra. Le propriétaire le voit avant de créer le lien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub session: String,
    pub title: String,
    pub last_turn: u32,
    pub messages: Vec<Message>,
    /// Valeurs qui se lisaient comme des secrets, remplacées par `[…]`.
    pub secrets: usize,
    /// Chemins personnels et valeurs privées remplacés par `[…]`.
    pub redacted: usize,
    /// Messages coupés à [`MAX_MESSAGE_BYTES`].
    pub clipped: usize,
    /// Fichiers et images joints aux messages, laissés de côté.
    pub attached: usize,
}

/// Prépare la copie partagée jusqu'au tour `last_turn` compris. `private` : dossier du projet,
/// identifiants de session et de profil. Les secrets reconnaissables et les chemins personnels sont
/// retirés dans tous les cas, avant la coupe des messages longs.
pub fn prepare(capture: &Capture, last_turn: u32, private: &[&str]) -> Result<Preview, Refusal> {
    let mut clipped = 0;
    let shared: Vec<&Message> = capture.messages.iter().filter(|m| m.turn <= last_turn).collect();
    let texts: Vec<&str> = std::iter::once(capture.title.as_str()).chain(shared.iter().map(|m| m.text.as_str())).collect();
    let clean = expurgate(&texts, private);
    let (secrets, redacted) = clean.iter().fold((0, 0), |(s, p), c| (s + c.secrets, p + c.passages));
    let mut clean = clean.into_iter().map(|c| c.text);
    let title = clean.next().unwrap_or_default();
    let mut messages = Vec::new();
    for (message, mut text) in shared.into_iter().zip(clean) {
        if text.trim().is_empty() {
            continue;
        }
        if text.len() > MAX_MESSAGE_BYTES {
            let mut end = MAX_MESSAGE_BYTES;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str(" […]");
            clipped += 1;
        }
        messages.push(Message { text, ..message.clone() });
    }
    let bytes: usize = messages.iter().map(|m| m.text.len()).sum();
    if messages.is_empty() || bytes > MAX_BYTES {
        return Err(Refusal::Invalid);
    }
    let last_turn = messages.iter().map(|m| m.turn).max().unwrap_or(0);
    let attached = capture.attached.iter().filter(|turn| **turn <= last_turn).count();
    Ok(Preview { session: capture.session.clone(), title, last_turn, messages, secrets, redacted, clipped, attached })
}

/// Ce qu'un lecteur demande. Les demandes hors du lien ont une forme : elles sont refusées, pas
/// ignorées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Ask {
    /// L'en-tête : titre, dernier tour partagé, nombre de pages, échéance.
    Open,
    Page { index: u32 },
    /// La page qui contient ce tour. Un tour postérieur au partage est hors du lien.
    Turn { turn: u32 },
    Thread { id: String },
    Version { id: String },
    Project,
    Tools,
    /// La suite du fil : jamais servie.
    Live,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cover {
    pub title: String,
    pub last_turn: u32,
    pub pages: u32,
    pub messages: u32,
    pub shared_ms: i64,
    pub expires_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub index: u32,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Reply {
    Cover(Cover),
    Page(Page),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageRef {
    sha256: String,
    first_turn: u32,
    last_turn: u32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    format: u32,
    id: String,
    session: String,
    title: String,
    last_turn: u32,
    messages: u32,
    pages: Vec<PageRef>,
    created_ms: i64,
    expires_ms: i64,
    #[serde(default)]
    revoked_ms: Option<i64>,
    /// Lecteurs distincts, et l'empreinte des derniers pour ne pas les recompter.
    #[serde(default)]
    opened: u32,
    #[serde(default)]
    readers: VecDeque<String>,
    token_sha256: String,
}

impl Record {
    fn access(&self) -> AccessState {
        AccessState { right: Right::Read, expires_ms: self.expires_ms, revoked_ms: self.revoked_ms }
    }

    fn summary(&self, now_ms: i64) -> Summary {
        Summary {
            id: self.id.clone(),
            session: self.session.clone(),
            title: self.title.clone(),
            last_turn: self.last_turn,
            created_ms: self.created_ms,
            expires_ms: self.expires_ms,
            opened: self.opened,
            state: self.access().state(now_ms),
        }
    }
}

/// Un partage vu par son propriétaire. Ni secret ni empreinte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub id: String,
    pub session: String,
    pub title: String,
    pub last_turn: u32,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// Lecteurs distincts : une copie d'Inser qui relit, ou vérifie le lien, compte une fois.
    pub opened: u32,
    pub state: State,
}

/// Le partage et son secret, remis une seule fois.
#[derive(Clone, PartialEq, Eq)]
pub struct Created {
    pub share: String,
    pub token: String,
    pub expires_ms: i64,
}

impl fmt::Debug for Created {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Created").field("share", &self.share).field("token", &"<masqué>").finish()
    }
}

/// Les fils partagés d'un hôte, dans son dossier privé. L'hôte en tient le verrou.
pub struct ThreadStore {
    dir: PathBuf,
    clock: Clock,
    records: Mutex<BTreeMap<String, Record>>,
}

impl ThreadStore {
    /// `dir` : créé au premier partage, `0700`. Un enregistrement illisible est refusé, pas effacé.
    pub fn open(dir: PathBuf, clock: Clock) -> Result<Self, String> {
        let mut records = BTreeMap::new();
        if dir.exists() {
            files::check_dir(&dir)?;
            let entries = std::fs::read_dir(&dir).map_err(|e| e.to_string())?;
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")).filter(|id| valid_share_id(id)) else {
                    continue;
                };
                let Some(bytes) = files::read(&entry.path(), RECORD_MAX)? else { continue };
                let record = serde_json::from_slice::<Record>(&bytes).ok().filter(|r| r.format == FORMAT && r.id == id);
                let Some(record) = record else {
                    return Err(crate::tr_format!(
                        "Unreadable shared thread: {}. The file was left as it is.",
                        "Fil partagé illisible : {}. Le fichier est resté tel quel.",
                        entry.path().display()
                    ));
                };
                records.insert(id.to_owned(), record);
            }
        }
        let store = Self { dir, clock, records: Mutex::new(records) };
        store.sweep();
        Ok(store)
    }

    fn records(&self) -> MutexGuard<'_, BTreeMap<String, Record>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn page_path(&self, share: &str, index: usize) -> PathBuf {
        self.dir.join(format!("{share}.{index}"))
    }

    fn write(&self, record: &Record) -> Result<(), Refusal> {
        let bytes = serde_json::to_vec(record).map_err(|_| Refusal::Unavailable)?;
        files::write(&self.dir, &format!("{}.json", record.id), &bytes).map_err(|_| Refusal::Unavailable)
    }

    /// Efface **toutes** les pages : l'échec de l'une n'épargne jamais les suivantes.
    fn erase_pages(&self, record: &Record) -> bool {
        let mut erased = true;
        for index in 0..record.pages.len() {
            if files::remove(&self.page_path(&record.id, index)).is_err() {
                erased = false;
            }
        }
        erased
    }

    /// Les copies d'un lien clos ne servent plus : elles quittent le disque.
    fn sweep(&self) {
        let now = (self.clock)();
        for record in self.records().values().filter(|r| r.access().state(now) != State::Active) {
            self.erase_pages(record);
        }
    }

    /// Fige l'aperçu et rend le secret, une seule fois. `random` remplit l'identité puis le secret.
    pub fn create(&self, preview: &Preview, duration_ms: i64, random: impl Fn(&mut [u8]) -> bool) -> Result<Created, Refusal> {
        valid_duration(duration_ms)?;
        let mut id = [0u8; 16];
        let mut token = [0u8; 32];
        if !random(&mut id) || !random(&mut token) {
            return Err(Refusal::Unavailable);
        }
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (share, token) = (format!("s{}", hex(&id)), hex(&token));
        let now = (self.clock)();
        let expires_ms = now.checked_add(duration_ms).ok_or(Refusal::Invalid)?;
        files::private_dir(&self.dir).map_err(|_| Refusal::Unavailable)?;
        let mut records = self.records();
        if records.len() >= MAX_SHARES {
            let closed = records.values().filter(|r| r.access().state(now) != State::Active).min_by_key(|r| r.created_ms);
            let Some(oldest) = closed.map(|r| r.id.clone()) else { return Err(Refusal::Busy) };
            if let Some(record) = records.remove(&oldest) {
                self.erase_pages(&record);
                let _ = files::remove(&self.dir.join(format!("{oldest}.json")));
            }
        }
        let mut record = Record {
            format: FORMAT,
            id: share.clone(),
            session: preview.session.clone(),
            title: preview.title.clone(),
            last_turn: preview.last_turn,
            messages: u32::try_from(preview.messages.len()).unwrap_or(u32::MAX),
            pages: Vec::new(),
            created_ms: now,
            expires_ms,
            revoked_ms: None,
            opened: 0,
            readers: VecDeque::new(),
            token_sha256: sha256_of_bytes(token.as_bytes()),
        };
        for (index, messages) in paged(&preview.messages).into_iter().enumerate() {
            let page = Page { index: u32::try_from(index).map_err(|_| Refusal::Invalid)?, messages };
            let written = serde_json::to_vec(&page)
                .map_err(|_| Refusal::Unavailable)
                .and_then(|bytes| {
                    record.pages.push(PageRef {
                        sha256: sha256_of_bytes(&bytes),
                        first_turn: page.messages.first().map_or(0, |m| m.turn),
                        last_turn: page.messages.last().map_or(0, |m| m.turn),
                    });
                    files::write(&self.dir, &format!("{share}.{index}"), &bytes).map_err(|_| Refusal::Unavailable)
                });
            if let Err(refusal) = written {
                self.erase_pages(&record);
                return Err(refusal);
            }
        }
        // L'enregistrement vient en dernier : un arrêt avant lui ne laisse aucun lien ouvert.
        if let Err(refusal) = self.write(&record) {
            self.erase_pages(&record);
            return Err(refusal);
        }
        records.insert(share.clone(), record);
        Ok(Created { share, token, expires_ms })
    }

    /// Les partages, du plus récent au plus ancien ; ceux d'un seul fil avec `session`.
    pub fn list(&self, session: Option<&str>) -> Vec<Summary> {
        let now = (self.clock)();
        let mut list: Vec<Summary> = self
            .records()
            .values()
            .filter(|r| session.is_none_or(|s| r.session == s))
            .map(|r| r.summary(now))
            .collect();
        list.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// Ferme le lien puis efface sa copie. Le lien reste fermé en mémoire même si l'écriture échoue ;
    /// l'appelant doit alors le dire.
    pub fn revoke(&self, share: &str) -> Result<bool, Refusal> {
        let now = (self.clock)();
        let mut records = self.records();
        let Some(record) = records.get_mut(share) else { return Err(Refusal::NotFound) };
        if record.revoked_ms.is_some() {
            return Ok(false);
        }
        record.revoked_ms = Some(now);
        let record = record.clone();
        drop(records);
        let written = self.write(&record);
        let erased = self.erase_pages(&record);
        written?;
        if erased { Ok(true) } else { Err(Refusal::Unavailable) }
    }

    /// Lien inconnu et secret faux donnent la même réponse. Puis révocation et échéance.
    fn admit(&self, share: &str, token: &str) -> Result<Record, Refusal> {
        let digest = sha256_of_bytes(token.as_bytes());
        let record = self.records().get(share).cloned().ok_or(Refusal::NotFound)?;
        if !same_digest(&record.token_sha256, &digest) {
            return Err(Refusal::NotFound);
        }
        check(&record.access(), Method::Open, (self.clock)())?;
        Ok(record)
    }

    /// Le lien est-il encore ouvert ? Relu entre deux morceaux d'une réponse en cours d'envoi.
    pub fn still(&self, share: &str) -> Result<(), Refusal> {
        let record = self.records().get(share).map(Record::access).ok_or(Refusal::NotFound)?;
        check(&record, Method::Piece, (self.clock)())
    }

    /// Note un lecteur la première fois. `reader` est la clé qu'il a prouvée, jetable et propre à sa
    /// copie d'Inser ; seule une empreinte courte en est gardée.
    fn welcome(&self, share: &str, reader: &str) {
        let print = sha256_of_bytes(format!("{share}\n{reader}").as_bytes())[..16].to_owned();
        let mut records = self.records();
        let Some(kept) = records.get_mut(share).filter(|r| !r.readers.contains(&print)) else { return };
        if kept.readers.len() >= MAX_READERS {
            kept.readers.pop_front();
        }
        kept.readers.push_back(print);
        kept.opened = kept.opened.saturating_add(1);
        // Un compteur perdu ne change aucun droit.
        let _ = self.write(kept);
    }

    /// Répond à `reader`, l'identifiant de la clé que le lecteur a prouvée. Il ne donne aucun droit.
    pub fn serve(&self, share: &str, token: &str, ask: &Ask, reader: &str) -> Result<Reply, Refusal> {
        let record = self.admit(share, token)?;
        let index = match ask {
            Ask::Open => {
                self.welcome(share, reader);
                return Ok(Reply::Cover(Cover {
                    title: record.title,
                    last_turn: record.last_turn,
                    pages: u32::try_from(record.pages.len()).unwrap_or(u32::MAX),
                    messages: record.messages,
                    shared_ms: record.created_ms,
                    expires_ms: record.expires_ms,
                }));
            }
            Ask::Page { index } => *index as usize,
            Ask::Turn { turn } => {
                let found = record.pages.iter().position(|p| (p.first_turn..=p.last_turn).contains(turn));
                found.ok_or(Refusal::Outside)?
            }
            _ => return Err(Refusal::Outside),
        };
        let expected = record.pages.get(index).ok_or(Refusal::Outside)?;
        let bytes = files::read(&self.page_path(share, index), PAGE_MAX);
        // Relu après le chargement : une révocation ou une échéance entre-temps ne livre rien.
        self.admit(share, token)?;
        let bytes = bytes.ok().flatten().ok_or(Refusal::Unavailable)?;
        if sha256_of_bytes(&bytes) != expected.sha256 {
            return Err(Refusal::Unavailable);
        }
        let page = serde_json::from_slice(&bytes).map_err(|_| Refusal::Unavailable)?;
        // Lire une page sans passer par l'en-tête est aussi une ouverture.
        self.welcome(share, reader);
        Ok(Reply::Page(page))
    }
}

fn paged(messages: &[Message]) -> Vec<Vec<Message>> {
    let mut pages: Vec<Vec<Message>> = Vec::new();
    let mut bytes = 0;
    for message in messages {
        let full = pages.last().is_none_or(|p| p.len() >= PAGE_MESSAGES || bytes + message.text.len() > PAGE_BYTES);
        if full {
            pages.push(Vec::new());
            bytes = 0;
        }
        bytes += message.text.len();
        if let Some(page) = pages.last_mut() {
            page.push(message.clone());
        }
    }
    pages
}

fn same_digest(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Le refus d'un code reçu du serveur ; un code inconnu ne vaut jamais un accord.
pub fn refusal_of(code: &str) -> Refusal {
    Refusal::ALL.into_iter().find(|r| r.code() == code).unwrap_or(Refusal::Unavailable)
}

#[cfg(test)]
#[path = "thread/tests.rs"]
mod tests;
