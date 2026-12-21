//! Historiques locaux de Codex et de Claude Code pour la page « Forfait et usage » (lot 5,
//! AC-5.1), lus seulement quand l'utilisateur le demande : les JSONL de `$CODEX_HOME` (ou
//! `~/.codex`, `sessions/` et `archived_sessions/`) et de `$CLAUDE_CONFIG_DIR` (ou `~/.claude`,
//! `projects/`), en lecture seule, hors du fil principal, ligne à ligne (une ligne trop longue est
//! sautée sans être gardée), avec un cache par fichier (taille et date), gardé sur disque d'un
//! lancement à l'autre ([`LocalHistory::with_cache`]) ; seuls les fichiers nouveaux ou changés
//! sont relus, sur tous les cœurs. Les sessions que le
//! harness compte déjà sont lues dans son journal SQLite (ouvert en lecture seule) et écartées ;
//! un journal illisible exclut les historiques locaux. Le profil Bash d'Inser est une source
//! du journal distincte. La fenêtre reçoit les compteurs par quart d'heure, les estimations,
//! les noms de fournisseurs et les modèles autorisés, jamais les messages ni les chemins.

mod bash;
mod codex;
mod pricing;
#[cfg(test)]
mod usage_tests;
pub use pricing::{Bucket, Counts, prices_as_of};
use pricing::{Buckets, Request};

use crate::i18n::tr;
use crate::tr_format;
use serde::de::{self, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Un quart d'heure UTC : la fenêtre range chaque tranche sur ses jours et heures locaux.
const SLOT_MS: i64 = 15 * 60_000;
/// Une ligne plus longue (une réponse énorme, une image collée) est sautée sans être gardée.
const MAX_LINE: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Codex,
    Claude,
}

impl Source {
    /// Le fournisseur du registre du harness (`EngineDescriptor.provider`).
    fn provider(self) -> &'static str {
        match self {
            Self::Codex => "chatgpt",
            Self::Claude => "claude",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }
}

/// Ce que reçoit la fenêtre : des nombres par fournisseur, et ce qui n'a pas pu être compté.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub providers: Vec<ProviderSlots>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSlots {
    pub provider: String,
    /// Sessions distinctes qui ont commencé un tour dans la plage.
    pub tasks: u64,
    pub slots: Vec<Slot>,
    #[serde(default)]
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub start_ms: i64,
    pub turns: u64,
    pub tokens: u64,
}

/// Version du cache sur disque : à changer avec tout ce qui change ce qu'un fichier donne
/// (lecture des lignes, `Event`, `Kind`). Un cache d'une autre version est ignoré et refait.
const CACHE_VERSION: u32 = 3;

/// Le cache ne conserve ni chemin ni identifiant fourni par les journaux.
fn key(bytes: &[u8]) -> String {
    use ring::digest::{SHA256, digest};
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for byte in digest(&SHA256, bytes).as_ref() {
        write!(out, "{byte:02x}").expect("String");
    }
    out
}

fn cache_key(path: &Path) -> String {
    key(path.as_os_str().as_encoded_bytes())
}

/// Les historiques lus, gardés d'une lecture à l'autre tant que le fichier ne change pas.
#[derive(Default)]
pub struct LocalHistory {
    files: Mutex<HashMap<String, CachedFile>>,
    /// Le cache sur disque ; `None` : en mémoire seulement.
    store: Option<PathBuf>,
    /// Le cache sur disque a été chargé (une fois, à la première lecture).
    loaded: AtomicBool,
}

struct CachedFile {
    size: u64,
    modified: SystemTime,
    /// Reconnu comme un historique de sa source ; sinon rien n'en est compté.
    known: bool,
    undated: bool,
    /// Les sessions du fichier ; un événement en garde l'indice.
    sessions: Vec<String>,
    events: Vec<Event>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Event {
    time: i64,
    session: usize,
    kind: Kind,
}

#[derive(Debug, Serialize, Deserialize)]
enum Kind {
    /// Un tour commencé par l'utilisateur, par son identifiant (une copie le répète).
    Turn(String),
    /// Ce qu'un relevé de Codex ajoute à son total, et le tour qui le portait.
    CodexTokens { count: u64, total: u64, turn: Option<String>, request: Option<Request> },
    /// Une réponse de Claude : comptée une fois par message et requête.
    ClaudeTokens { message: String, request: Option<String>, counts: Counts },
}

/// Ce qu'un fichier a donné : ses événements, ou rien de reconnu (format inconnu).
struct Parsed {
    sessions: Vec<String>,
    events: Vec<Event>,
    /// Au moins une ligne a été reconnue comme une ligne de cet historique.
    known: bool,
    undated: bool,
}

/// Les sessions que le journal du harness compte déjà, par source.
#[derive(Default)]
struct ManagedSessions {
    codex: HashSet<String>,
    claude: HashSet<String>,
}

/// Lit le journal du harness en lecture seule, seulement les identifiants de session des
/// moteurs : `threadId` d'un relevé Codex, `sessionId` de l'ouverture d'une session Claude (et
/// `session` d'un relevé Claude quand c'est un texte ; c'est un nombre dans termorcharness 0.2.4).
fn managed_sessions(data: &Path) -> rusqlite::Result<ManagedSessions> {
    use rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(
        data.join("journal.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.pragma_update(None, "query_only", true)?;
    let mut statement = db.prepare(
        "SELECT DISTINCT kind, id FROM (SELECT kind, CASE kind
            WHEN 'engine.codex.usage' THEN json_extract(payload, '$.threadId')
            WHEN 'engine.claude.init' THEN json_extract(payload, '$.sessionId')
            WHEN 'engine.claude.usage' THEN json_extract(payload, '$.session') END AS id
         FROM events WHERE kind IN ('engine.codex.usage', 'engine.claude.init', 'engine.claude.usage'))
         WHERE typeof(id) = 'text'",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
    let mut sessions = ManagedSessions::default();
    for row in rows {
        let (kind, id) = row?;
        if kind == "engine.codex.usage" {
            sessions.codex.insert(key(id.as_bytes()));
        } else {
            sessions.claude.insert(key(id.as_bytes()));
        }
    }
    Ok(sessions)
}

// ---------- heures ----------

/// RFC 3339 strict, avec validation des jours et des décalages de fuseau.
fn time(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value).ok().map(|t| t.timestamp_millis())
}

// ---------- lignes ----------

/// Lit une ligne dans `line` (sans la fin de ligne) ; `Ok(None)` à la fin, `Ok(Some(false))` pour
/// une ligne de plus de `MAX_LINE` octets, sautée sans être gardée.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Option<bool>> {
    line.clear();
    let mut long = false;
    let mut read_any = false;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(read_any.then_some(!long));
        }
        read_any = true;
        let (chunk, done) = match buffer.iter().position(|&c| c == b'\n') {
            Some(i) => (&buffer[..i], i + 1),
            None => (buffer, buffer.len()),
        };
        let end = done < buffer.len() || buffer.get(done - 1) == Some(&b'\n');
        if !long {
            if line.len() + chunk.len() > MAX_LINE {
                long = true;
                line.clear();
                line.shrink_to(64 * 1024);
            } else {
                line.extend_from_slice(chunk);
            }
        }
        reader.consume(done);
        if end {
            return Ok(Some(!long));
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLine<'a> {
    timestamp: &'a str,
    session_id: String,
    #[serde(rename = "type")]
    kind: &'a str,
    uuid: Option<String>,
    request_id: Option<String>,
    #[serde(default)]
    is_sidechain: bool,
    #[serde(default)]
    is_meta: bool,
    #[serde(default)]
    is_compact_summary: bool,
    #[serde(default)]
    is_visible_in_transcript_only: bool,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    usage: Option<ClaudeUsage>,
    #[serde(default)]
    content: UserContent,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
}

impl ClaudeUsage {
    fn counts(&self) -> Counts {
        Counts {
            input: self.input_tokens,
            cache_read: self.cache_read_input_tokens,
            cache_write: self.cache_creation_input_tokens,
            output: self.output_tokens,
            ..Counts::default()
        }
    }
}

/// Le message porte-t-il une saisie de l'utilisateur (texte non vide, image, document) ? Lu sans
/// garder le contenu : seule la réponse remonte.
#[derive(Default)]
struct UserContent(bool);

impl<'de> Deserialize<'de> for UserContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Parts;
        impl<'de> Visitor<'de> for Parts {
            type Value = UserContent;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(tr("text or a list of parts", "un texte ou une liste de parties"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(UserContent(!v.is_empty()))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(UserContent(false))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut user = false;
                while let Some(part) = seq.next_element::<Part>()? {
                    user |= part.0;
                }
                Ok(UserContent(user))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(UserContent(false))
            }
        }
        deserializer.deserialize_any(Parts)
    }
}

/// Une partie d'un message : son `type` seulement (`text`, `image`, `document` : une saisie).
struct Part(bool);

impl<'de> Deserialize<'de> for Part {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct One;
        impl<'de> Visitor<'de> for One {
            type Value = Part;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(tr("a message part", "une partie de message"))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut user = false;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "type" {
                        let kind = map.next_value::<std::borrow::Cow<'de, str>>()?;
                        user = matches!(kind.as_ref(), "text" | "image" | "document");
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Part(user))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(Part(false))
            }
        }
        deserializer.deserialize_any(One)
    }
}

/// L'indice de `id` parmi les sessions du fichier.
fn session_index(sessions: &mut Vec<String>, id: &str) -> usize {
    match sessions.iter().position(|s| s == id) {
        Some(i) => i,
        None => {
            sessions.push(id.to_owned());
            sessions.len() - 1
        }
    }
}

/// Les événements d'un historique, ligne à ligne ; une ligne illisible ou coupée est sautée.
fn read_events(mut reader: impl BufRead, source: Source) -> io::Result<Parsed> {
    let mut parsed = Parsed { sessions: Vec::new(), events: Vec::new(), known: false, undated: false };
    let mut line = Vec::new();
    let mut codex = codex::Reader::default();
    while let Some(kept) = next_line(&mut reader, &mut line)? {
        if !kept {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&line) else { continue };
        match source {
            Source::Codex => codex.read(text, &mut parsed),
            Source::Claude if text.contains("\"usage\"") || (text.contains("\"user\"") && !text.contains("\"type\":\"tool_result\"")) => {
                let Ok(event) = serde_json::from_str::<ClaudeLine>(text) else { continue };
                parsed.known = true;
                let Some(time) = time(event.timestamp) else { parsed.undated = true; continue };
                let message = event.message;
                let kind = match event.kind {
                    "user"
                        if !event.is_sidechain
                            && !event.is_meta
                            && !event.is_compact_summary
                            && !event.is_visible_in_transcript_only
                            && message.as_ref().is_some_and(|m| m.content.0) =>
                    {
                        let Some(uuid) = event.uuid else { continue };
                        Kind::Turn(key(uuid.as_bytes()))
                    }
                    "assistant" => {
                        let Some(message) = message else { continue };
                        let (Some(id), Some(usage)) = (message.id, message.usage) else { continue };
                        Kind::ClaudeTokens { message: key(id.as_bytes()), request: event.request_id.map(|r| key(r.as_bytes())), counts: usage.counts() }
                    }
                    _ => continue,
                };
                let session = session_index(&mut parsed.sessions, &key(event.session_id.as_bytes()));
                parsed.events.push(Event { time, session, kind });
            }
            // Une ligne Claude d'un autre type (résumé, instantané) : l'historique est bien reconnu.
            Source::Claude if !parsed.known && text.contains("\"sessionId\"") => parsed.known = true,
            _ => {}
        }
    }
    Ok(parsed)
}

// ---------- comptes ----------

/// Les tours et tokens de `source` dans `[since, until]`, sans les sessions `excluded`, les
/// répétitions écartées : un tour recopié (bifurcation) compte une fois, un relevé Codex répété
/// aussi, une réponse Claude une fois par message et requête (son plus grand relevé).
fn summarize<'a>(
    source: Source,
    files: impl Iterator<Item = &'a CachedFile>,
    since: i64,
    until: i64,
    excluded: &HashSet<String>,
) -> Option<ProviderSlots> {
    let mut tasks: HashSet<&str> = HashSet::new();
    let mut turns: HashSet<&str> = HashSet::new();
    let mut codex_usage = Vec::new();
    let mut buckets = Buckets::default();
    let mut claude_usage: HashMap<(&str, Option<&str>), (i64, Counts)> = HashMap::new();
    let mut slots: BTreeMap<i64, Slot> = BTreeMap::new();
    let slot_of = |time: i64| time.div_euclid(SLOT_MS) * SLOT_MS;
    // Une bifurcation locale peut répéter les tours d'une session gérée.
    let files: Vec<_> = files.collect();
    let mut managed_turns = HashSet::new();
    let mut managed_messages = HashSet::new();
    for file in &files {
        for event in &file.events {
            if excluded.contains(&file.sessions[event.session]) {
                match &event.kind {
                    Kind::Turn(id) | Kind::CodexTokens { turn: Some(id), .. } => { managed_turns.insert(id); }
                    Kind::ClaudeTokens { message, .. } => { managed_messages.insert(message); }
                    _ => {}
                }
            }
        }
    }
    for file in files {
        for event in &file.events {
            let session = file.sessions[event.session].as_str();
            if excluded.contains(session) {
                continue;
            }
            let start = slot_of(event.time);
            match &event.kind {
                Kind::CodexTokens { count, total, turn, request } => {
                    let point = (*total, turn.as_deref().unwrap_or(session));
                    codex_usage.push((point, event.time, *count, session, turn.as_ref(), request.as_ref()));
                }
                _ if !(since..=until).contains(&event.time) => continue,
                Kind::Turn(id) => {
                    if !managed_turns.contains(id) && turns.insert(id.as_str()) {
                        tasks.insert(session);
                        slots.entry(start).or_insert(Slot { start_ms: start, turns: 0, tokens: 0 }).turns += 1;
                    }
                }
                Kind::ClaudeTokens { message, request, counts } => {
                    if managed_messages.contains(message) {
                        continue;
                    }
                    let entry = claude_usage.entry((message.as_str(), request.as_deref())).or_insert((start, *counts));
                    entry.0 = entry.0.min(start);
                    if counts.total() > entry.1.total() {
                        entry.1 = *counts;
                    }
                }
            }
        }
    }
    // Deux fragments peuvent couvrir des intervalles qui se chevauchent sans avoir
    // le même cumul final. Une reprise conserve la session, une copie conserve le tour.
    // Rapprocher les cumuls avant de filtrer par date, même si l'horloge a reculé.
    // À relevé égal, un palier incompatible prime sur toute estimation de référence.
    codex_usage.sort_unstable_by_key(|(point, time, _, _, _, request)| {
        let rank = match request {
            Some(r) if r.tier == pricing::Tier::Unknown => 0,
            Some(r) if r.model.is_some() && r.tier == pricing::Tier::Standard => 1,
            Some(r) if r.model.is_some() => 2,
            Some(_) => 3,
            None => 4,
        };
        (*point, *time, rank)
    });
    // La copie la mieux documentée peut ne contenir que la dernière requête.
    // Garder toute l'étendue observée, sans appliquer son tarif à un delta plus grand.
    for group in codex_usage.chunk_by_mut(|a, b| a.0 == b.0) {
        let Some(((_, _, width, ..), others)) = group.split_first_mut() else { continue };
        for (_, _, count, ..) in others {
            *width = (*width).max(*count);
        }
    }
    let mut sessions = HashMap::new();
    let mut copies = HashMap::new();
    for ((total, _), time, mut count, session, turn, request) in codex_usage {
        let mut advance = |seen: &mut u64| {
            count = count.min(total.saturating_sub(*seen));
            *seen = (*seen).max(total);
        };
        advance(sessions.entry(session).or_default());
        if let Some(id) = turn {
            if managed_turns.contains(id) {
                continue;
            }
            advance(copies.entry(id).or_default());
        }
        if (since..=until).contains(&time) && count > 0 {
            let start = slot_of(time);
            buckets.add(start, count, request);
            let slot = slots.entry(start).or_insert(Slot { start_ms: start, turns: 0, tokens: 0 });
            slot.tokens = slot.tokens.saturating_add(count);
        }
    }
    for (start, counts) in claude_usage.into_values() {
        let Some(count) = counts.total() else { continue };
        buckets.add(start, count, Some(&Request { counts, ..Request::default() }));
        let slot = slots.entry(start).or_insert(Slot { start_ms: start, turns: 0, tokens: 0 });
        slot.tokens = slot.tokens.saturating_add(count);
    }
    slots.retain(|_, s| s.turns > 0 || s.tokens > 0);
    (!slots.is_empty()).then(|| ProviderSlots {
        provider: source.provider().to_owned(),
        buckets: buckets.collect(),
        tasks: tasks.len() as u64,
        slots: slots.into_values().collect(),
    })
}

impl LocalHistory {
    /// Des historiques dont le cache est aussi gardé dans `store` (chargé à la première lecture,
    /// réécrit après une lecture qui a changé quelque chose).
    pub fn with_cache(store: PathBuf) -> Self {
        Self { store: Some(store), ..Self::default() }
    }

    /// Lit les deux historiques de la machine ; `journal` : le dossier de données du harness, ou
    /// pourquoi il n'est pas connu (rien n'est alors ajouté).
    pub fn read(&self, since: i64, until: i64, journal: Result<PathBuf, String>) -> Report {
        self.read_profiles(since, until, journal, None)
    }

    fn read_profiles(&self, since: i64, until: i64, journal: Result<PathBuf, String>, bash: Option<Result<PathBuf, String>>) -> Report {
        let home = std::env::var_os("USERPROFILE")
            .filter(|p| !p.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|p| !p.is_empty()))
            .map(PathBuf::from);
        let codex = configured_home("CODEX_HOME", home.as_deref(), ".codex");
        let claude = configured_home("CLAUDE_CONFIG_DIR", home.as_deref(), ".claude");
        let managed = journal.ok().and_then(|path| managed_sessions(&path).ok());
        self.read_filtered(codex.as_deref(), claude.as_deref(), since, until, managed, bash)
    }

    #[cfg(test)]
    fn read_homes(&self, codex: Option<&Path>, claude: Option<&Path>, since: i64, until: i64, journal: Result<&Path, ()>) -> Report {
        self.read_filtered(codex, claude, since, until, journal.ok().and_then(|path| managed_sessions(path).ok()), None)
    }

    fn read_filtered(&self, codex: Option<&Path>, claude: Option<&Path>, since: i64, until: i64, mut managed: Option<ManagedSessions>, bash: Option<Result<PathBuf, String>>) -> Report {
        let mut report = Report::default();
        if let (Some(managed), Some(bash)) = (&mut managed, bash) {
            match bash.ok().and_then(|dir| bash::managed(&dir).ok()) {
                Some(ids) => {
                    managed.codex.extend(ids.codex);
                    managed.claude.extend(ids.claude);
                }
                _ => {
                    report.warnings.push(tr(
                        "Local history excluded. Could not check for duplicate Bash sessions.",
                        "Historiques locaux écartés. Impossible de vérifier les doublons avec Bash.",
                    ).into());
                    return report;
                }
            }
        }
        // Une lecture à la fois : une seconde fenêtre attend, puis trouve le cache à jour.
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(store) = &self.store {
            if !self.loaded.swap(true, Ordering::SeqCst) {
                *files = load_cache(store);
            }
        }
        let before = files.len();
        let mut changed = false;
        let mut seen: HashSet<String> = HashSet::new();
        for (source, home, roots) in [
            (Source::Codex, codex, &["sessions", "archived_sessions"][..]),
            (Source::Claude, claude, &["projects"][..]),
        ] {
            let Some(home) = home else { continue };
            // Sans la liste des sessions du harness, un compte pourrait doubler : rien n'est lu.
            let excluded = match &managed {
                Some(ids) => match source {
                    Source::Codex => &ids.codex,
                    Source::Claude => &ids.claude,
                },
                _ => {
                    if roots.iter().any(|r| home.join(r).is_dir()) {
                        report.warnings.push(tr_format!(
                                "{} history excluded. Could not read the harness log to check for duplicate sessions.",
                                "Historique {} non compté : le journal du harness est illisible, les sessions déjà comptées ne peuvent pas être écartées.",
                            source.name()
                        ));
                    }
                    continue;
                }
            };
            let mut paths = Vec::new();
            let mut errors = 0;
            let mut unknown = 0;
            // Les fichiers de la source, avec la taille et la date lues avant toute lecture : un
            // fichier qui grandit pendant qu'on le lit sera relu la fois suivante.
            let mut found: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
            for root in roots {
                let root = home.join(root);
                match fs::symlink_metadata(&root) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        errors += 1;
                        continue;
                    }
                    Ok(m) if !m.is_dir() => {
                        errors += 1;
                        continue;
                    }
                    Ok(_) => {}
                }
                for entry in ignore::WalkBuilder::new(&root).standard_filters(false).follow_links(false).build() {
                    let Ok(entry) = entry else {
                        errors += 1;
                        continue;
                    };
                    if !entry.file_type().is_some_and(|t| t.is_file()) || entry.path().extension().is_none_or(|e| e != "jsonl") {
                        continue;
                    }
                    if source == Source::Claude && workflow_journal(entry.path()) {
                        continue;
                    }
                    let path = entry.into_path();
                    match fs::symlink_metadata(&path).and_then(|m| if m.is_file() { Ok((m.len(), m.modified()?)) } else { Err(io::ErrorKind::InvalidData.into()) }) {
                        Ok((size, modified)) => found.push((path, size, modified)),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => errors += 1,
                    }
                }
            }
            // Seuls les fichiers nouveaux ou changés sont relus, en parallèle.
            let stale: Vec<&(PathBuf, u64, SystemTime)> =
                found.iter().filter(|(path, size, modified)| files.get(&cache_key(path)).is_none_or(|f| f.size != *size || f.modified != *modified)).collect();
            for ((path, _, _), parsed) in stale.iter().copied().zip(parse_all(&stale, source)) {
                match parsed {
                    Ok(file) => {
                        files.insert(cache_key(path), file);
                        changed = true;
                    }
                    Err(e) => {
                        files.remove(&cache_key(path));
                        if e.kind() != io::ErrorKind::NotFound {
                            errors += 1;
                        }
                    }
                }
            }
            for (path, _, _) in &found {
                let path = cache_key(path);
                let Some(file) = files.get(&path) else { continue };
                seen.insert(path.clone());
                if file.known {
                    paths.push(path);
                } else {
                    unknown += 1;
                }
            }
            if errors > 0 {
                report.warnings.push(tr_format!(
                    "Incomplete {} history. Some files could not be read.",
                    "Historique {} incomplet : certains fichiers sont illisibles.", source.name()));
            }
            if unknown > 0 {
                report.warnings.push(tr_format!(
                    "{} history: {unknown} file{s} skipped due to an unknown format.",
                    "Historique {} : {unknown} fichier{s} au format inconnu, non compté{s}.",
                    source.name(),
                    s = if unknown > 1 { "s" } else { "" }
                ));
            }
            if paths.iter().any(|p| files.get(p).is_some_and(|f| f.undated)) {
                report.warnings.push(tr_format!(
                    "Some {} records have no valid date and were excluded.",
                    "Certains relevés {} sans date valide ont été écartés.", source.name()));
            }
            paths.sort();
            if let Some(row) = summarize(source, paths.iter().filter_map(|p| files.get(p)), since, until, excluded) {
                report.providers.push(row);
            }
        }
        // Un fichier disparu quitte le cache ; ceux d'une source non lue cette fois aussi.
        files.retain(|path, _| seen.contains(path));
        if let Some(store) = self.store.as_deref().filter(|_| changed || files.len() != before) {
            if let Err(e) = save_cache(store, &files) {
                // Sans cache, la prochaine ouverture relit tout : plus lent, jamais faux.
                eprintln!("{}", tr_format!(
                    "inser: could not write local history cache ({:?})",
                    "inser : cache des historiques locaux non écrit ({:?})", e.kind()));
            }
        }
        report
    }
}

/// Le journal d'un workflow de Claude Code (`<session>/subagents/workflows/<wf>/journal.jsonl` :
/// lancement, début et résultat de ses agents) : pas un historique de session, et sans tokens ;
/// ceux de ses agents sont dans les `agent-*.jsonl` d'à côté, lus comme les autres.
fn workflow_journal(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == "journal.jsonl")
        && path.parent().and_then(Path::parent).and_then(Path::file_name).is_some_and(|n| n == "workflows")
}

/// Lit `todo` (chemin, taille, date) sur tous les cœurs ; un résultat par fichier, dans l'ordre.
fn parse_all(todo: &[&(PathBuf, u64, SystemTime)], source: Source) -> Vec<io::Result<CachedFile>> {
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(todo.len()).max(1);
    let next = AtomicUsize::new(0);
    let mut out: Vec<Option<io::Result<CachedFile>>> = todo.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((path, size, modified)) = todo.get(i) else { break };
                        done.push((i, parse_file(path, *size, *modified, source)));
                    }
                    done
                })
            })
            .collect();
        for handle in handles {
            // Une panique d'un fil laisse ses fichiers sans résultat : comptés illisibles plus bas.
            if let Ok(done) = handle.join() {
                for (i, result) in done {
                    out[i] = Some(result);
                }
            }
        }
    });
    out.into_iter().map(|r| r.unwrap_or_else(|| Err(io::Error::other(tr("Read interrupted", "lecture interrompue"))))).collect()
}

/// Un fichier lu : `size` et `modified` sont ceux relevés avant la lecture.
fn parse_file(path: &Path, size: u64, modified: SystemTime, source: Source) -> io::Result<CachedFile> {
    let file = fs::OpenOptions::new().read(true).open(path)?;
    let parsed = read_events(BufReader::with_capacity(64 * 1024, file), source)?;
    let known = parsed.known || size == 0;
    Ok(CachedFile {
        size,
        modified,
        known,
        undated: parsed.undated,
        sessions: if known { parsed.sessions } else { Vec::new() },
        events: if known { parsed.events } else { Vec::new() },
    })
}

// ---------- cache sur disque ----------

/// Sur disque, les chemins et identifiants sont remplacés par leurs empreintes.
/// Seuls les compteurs, heures et modèles de la table sont conservés en clair.
#[derive(Serialize)]
struct StoredRef<'a> {
    version: u32,
    table_key: String,
    files: Vec<StoredFileRef<'a>>,
}

#[derive(Serialize)]
struct StoredFileRef<'a> {
    file_key: &'a str,
    size: u64,
    secs: u64,
    nanos: u32,
    known: bool,
    undated: bool,
    sessions: &'a [String],
    events: &'a [Event],
}

#[derive(Deserialize)]
struct Stored {
    version: u32,
    table_key: String,
    files: Vec<StoredFile>,
}

#[derive(Deserialize)]
struct StoredFile {
    file_key: String,
    size: u64,
    secs: u64,
    nanos: u32,
    known: bool,
    undated: bool,
    sessions: Vec<String>,
    events: Vec<Event>,
}

/// Le cache sur disque, ou rien s'il manque, est illisible ou d'une autre version : tout est
/// alors relu. Un événement qui pointe hors des sessions de son fichier invalide le cache entier.
fn load_cache(store: &Path) -> HashMap<String, CachedFile> {
    let Ok(bytes) = fs::read(store) else { return HashMap::new() };
    let Ok(stored) = serde_json::from_slice::<Stored>(&bytes) else { return HashMap::new() };
    let valid_key = |id: &str| id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit());
    let valid_event = |e: &Event| match &e.kind {
        Kind::Turn(id) => valid_key(id),
        Kind::CodexTokens { count, total, turn, request } => {
            *count > 0 && count <= total && turn.as_deref().is_none_or(valid_key)
                && request.as_ref().is_none_or(|r| {
                    r.counts.total().is_some_and(|n| n > 0 && n <= *count)
                        && r.model.as_deref().is_none_or(|m| pricing::model_name(Some(m)).as_deref() == Some(m))
                })
        }
        Kind::ClaudeTokens { message, request, counts } => {
            valid_key(message) && request.as_deref().is_none_or(valid_key) && counts.total().is_some()
        }
    };
    if stored.version != CACHE_VERSION || stored.table_key != pricing::table_key() || stored.files.iter().any(|f| {
        !valid_key(&f.file_key) || !f.sessions.iter().all(|id| valid_key(id))
            || f.nanos >= 1_000_000_000 || UNIX_EPOCH.checked_add(Duration::new(f.secs, f.nanos)).is_none()
            || f.events.iter().any(|e| e.session >= f.sessions.len() || chrono::DateTime::from_timestamp_millis(e.time).is_none() || !valid_event(e))
    }) {
        return HashMap::new();
    }
    stored
        .files
        .into_iter()
        .map(|f| {
            let modified = UNIX_EPOCH + Duration::new(f.secs, f.nanos);
            (f.file_key, CachedFile { size: f.size, modified, known: f.known, undated: f.undated, sessions: f.sessions, events: f.events })
        })
        .collect()
}

/// Écrit le cache d'un coup : fichier temporaire propre à ce processus, puis renommage. Un
/// lecteur ne voit jamais un cache à moitié écrit ; deux fenêtres qui écrivent : la dernière gagne.
fn save_cache(store: &Path, files: &HashMap<String, CachedFile>) -> io::Result<()> {
    let stored = StoredRef {
        version: CACHE_VERSION,
        table_key: pricing::table_key(),
        files: files
            .iter()
            .filter_map(|(file_key, f)| {
                // Une date d'avant 1970 : ce fichier sera relu, sans plus.
                let since = f.modified.duration_since(UNIX_EPOCH).ok()?;
                Some(StoredFileRef {
                    file_key,
                    size: f.size,
                    secs: since.as_secs(),
                    nanos: since.subsec_nanos(),
                    known: f.known,
                    undated: f.undated,
                    sessions: &f.sessions,
                    events: &f.events,
                })
            })
            .collect(),
    };
    if let Some(dir) = store.parent() {
        fs::create_dir_all(dir)?;
    }
    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);
    let temp = store.with_extension(format!("tmp-{}-{}", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed)));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let written = serde_json::to_vec(&stored).map_err(io::Error::other).and_then(|bytes| io::Write::write_all(&mut file, &bytes));
    drop(file);
    let renamed = written.and_then(|()| fs::rename(&temp, store));
    if renamed.is_err() {
        let _ = fs::remove_file(&temp);
    }
    renamed
}

fn configured_home(var: &str, home: Option<&Path>, default: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|p| p.join(default)))
}

/// Les historiques locaux de `[since_ms, until_ms]`, sur demande de la fenêtre (jamais d'office) :
/// lus hors du fil principal, les sessions du harness qui tourne écartées.
pub async fn local_activity(
    history: &Arc<LocalHistory>,
    harness: &Arc<crate::harness::HarnessState>,
    since_ms: i64,
    until_ms: i64,
) -> Result<Report, String> {
    if until_ms < since_ms {
        return Err(tr("Empty range: untilMs must be after sinceMs", "plage vide : untilMs doit suivre sinceMs").into());
    }
    let (history, harness) = (Arc::clone(history), Arc::clone(harness));
    tokio::task::spawn_blocking(move || {
        let journal = harness.data_dir();
        history.read_profiles(since_ms, until_ms, journal, Some(harness.bash_data_dir()))
    })
    .await
    .map_err(|e| e.to_string())
}

/// Journal du profil Bash d'Inser. Cette lecture ne parcourt jamais les historiques des CLI.
pub async fn bash_activity(
    harness: &Arc<crate::harness::HarnessState>,
    since_ms: i64,
    until_ms: i64,
) -> Result<Report, String> {
    if until_ms < since_ms {
        return Err(tr("Empty activity range", "Plage d'activité vide").into());
    }
    let harness = Arc::clone(harness);
    tokio::task::spawn_blocking(move || {
        let unavailable = || tr("Cannot verify the Bash profile. Bash activity excluded.", "Profil Bash invérifiable. Activité Bash écartée.").to_owned();
        let dir = harness.bash_data_dir().map_err(|_| unavailable())?;
        if fs::symlink_metadata(&dir).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            return Ok(Report::default());
        }
        let kernel = harness.data_dir().ok().and_then(|data| managed_sessions(&data).ok()).ok_or_else(unavailable)?;
        bash::read(&dir, since_ms, until_ms, &kernel).map_err(|_| unavailable())
    })
    .await
    .map_err(|_| tr("Bash activity read interrupted", "Lecture de l'activité Bash interrompue").to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const STAMP: &str = "2026-11-20T15:00:00Z";

    fn codex_file(session: &str, turn: &str) -> String {
        let mut lines = vec![format!(r#"{{"timestamp":"{STAMP}","type":"session_meta","payload":{{"id":"{session}","cwd":"C:\\projet\\secret","instructions":"texte"}}}}"#)];
        for payload in [
            format!(r#"{{"type":"task_started","turn_id":"{turn}","root_turn_id":"{turn}"}}"#),
            r#"{"type":"user_message","message":"un texte de l'utilisateur"}"#.to_owned(),
            r#"{"type":"token_count","info":null}"#.to_owned(),
            r#"{"type":"token_count","info":{"total_token_usage":{"total_tokens":40}}}"#.to_owned(),
            r#"{"type":"token_count","info":{"total_token_usage":{"total_tokens":40}}}"#.to_owned(),
            r#"{"type":"token_count","info":{"total_token_usage":{"total_tokens":60}}}"#.to_owned(),
        ] {
            lines.push(format!(r#"{{"timestamp":"{STAMP}","type":"event_msg","payload":{payload}}}"#));
        }
        lines.join("\n")
    }

    fn claude_line(session: &str, kind: &str, fields: &str) -> String {
        format!(r#"{{"timestamp":"{STAMP}","type":"{kind}","sessionId":"{session}","cwd":"C:\\projet",{fields}}}"#)
    }

    fn cached(parsed: Parsed) -> CachedFile {
        CachedFile { size: 1, modified: SystemTime::UNIX_EPOCH, known: parsed.known, undated: parsed.undated, sessions: parsed.sessions, events: parsed.events }
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    #[test]
    fn rfc3339_timestamps_are_read_without_a_date_library() {
        assert_eq!(time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(time("2026-11-20T15:00:00Z"), Some(1_795_186_800_000));
        assert_eq!(time("2026-11-20T15:00:00.123456Z"), Some(1_795_186_800_123));
        assert_eq!(time("2026-11-20T16:00:00.5+01:00"), Some(1_795_186_800_500));
        assert_eq!(time("2024-02-29T00:00:00-00:30"), Some(1_709_166_600_000));
        for bad in ["", "torn", "2026-13-01T00:00:00Z", "2026-11-20 15:00", "2026-11-20T15:00:00", "2026-11-20T15:00:00.Z"] {
            assert_eq!(time(bad), None, "{bad}");
        }
    }

    #[test]
    fn codex_counts_new_usage_and_deduplicates_copied_turns() {
        let first = read_events(Cursor::new(codex_file("live", "turn")), Source::Codex).unwrap();
        let fork = read_events(Cursor::new(codex_file("copy", "turn")), Source::Codex).unwrap();
        let other = read_events(Cursor::new(codex_file("other", "another")), Source::Codex).unwrap();
        assert!(first.known);
        let files = [cached(first), cached(fork), cached(other)];
        let row = summarize(Source::Codex, files.iter(), 0, i64::MAX, &none()).unwrap();
        assert_eq!(row.provider, "chatgpt");
        assert_eq!(row.tasks, 2);
        assert_eq!(row.slots, vec![Slot { start_ms: time(STAMP).unwrap(), turns: 2, tokens: 120 }]);
    }

    #[test]
    fn claude_skips_internal_inputs_counts_each_request_once_and_excludes_managed_sessions() {
        let data = [
            claude_line("local", "user", r#""uuid":"a","message":{"role":"user","content":[{"type":"text","text":"example"}]}"#),
            claude_line("local", "user", r#""uuid":"b","message":{"content":[{"type":"tool_result","content":"x"}]}"#),
            claude_line("local", "user", r#""uuid":"c","isMeta":true,"message":{"content":"example"}"#),
            claude_line("local", "user", r#""uuid":"d","isSidechain":true,"message":{"content":"example"}"#),
            claude_line("local", "user", r#""uuid":"e","message":{"content":""}"#),
            claude_line("local", "assistant", r#""requestId":"r1","message":{"id":"m","content":[{"type":"text","text":"réponse"}],"usage":{"input_tokens":2,"output_tokens":1,"cache_read_input_tokens":10,"cache_creation_input_tokens":3}}"#),
            claude_line("duplicate", "assistant", r#""requestId":"r1","message":{"id":"m","usage":{"input_tokens":2,"output_tokens":5,"cache_read_input_tokens":10,"cache_creation_input_tokens":3}}"#),
            claude_line("local", "assistant", r#""requestId":"r2","message":{"id":"m","usage":{"output_tokens":32}}"#),
            claude_line("managed", "user", r#""uuid":"z","message":{"content":"example"}"#),
            claude_line("managed", "assistant", r#""requestId":"r3","message":{"id":"other","usage":{"output_tokens":900}}"#),
            r#"{"timestamp":"torn"#.to_owned(),
        ]
        .join("\n");
        let parsed = read_events(Cursor::new(data), Source::Claude).unwrap();
        let files = [cached(parsed)];
        let excluded = HashSet::from([key(b"managed")]);
        let row = summarize(Source::Claude, files.iter(), 0, i64::MAX, &excluded).unwrap();
        assert_eq!(row.tasks, 1);
        assert_eq!(row.slots, vec![Slot { start_ms: time(STAMP).unwrap(), turns: 1, tokens: 52 }]);
        assert!(summarize(Source::Claude, files.iter(), 0, time(STAMP).unwrap() - 1, &excluded).is_none());
    }

    #[test]
    fn a_line_over_the_bound_is_skipped_without_being_kept() {
        let long = format!(r#"{{"timestamp":"{STAMP}","type":"event_msg","payload":{{"type":"agent_message","message":"{}"}}}}"#, "x".repeat(MAX_LINE + 10));
        let mut data = codex_file("s", "t");
        data.push('\n');
        data.push_str(&long);
        data.push_str(&format!("\n{{\"timestamp\":\"{STAMP}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"total_token_usage\":{{\"total_tokens\":100}}}}}}}}"));
        let mut reader = BufReader::with_capacity(1024, Cursor::new(data.into_bytes()));
        let mut line = Vec::new();
        let mut kinds = Vec::new();
        while let Some(kept) = next_line(&mut reader, &mut line).unwrap() {
            kinds.push(kept);
            assert!(line.len() <= MAX_LINE);
        }
        assert_eq!(kinds.iter().filter(|k| !**k).count(), 1);
        assert!(*kinds.last().unwrap());
        let parsed = read_events(BufReader::new(Cursor::new(format!("{}\n{long}\n", codex_file("s", "t")).into_bytes())), Source::Codex).unwrap();
        assert_eq!(parsed.events.len(), 3);
    }

    fn journal(dir: &Path, rows: &str) {
        let db = rusqlite::Connection::open(dir.join("journal.sqlite3")).unwrap();
        db.execute_batch(&format!(
            "CREATE TABLE events (seq INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, task_id TEXT NOT NULL, turn INTEGER, kind TEXT NOT NULL, payload TEXT NOT NULL); {rows}"
        ))
        .unwrap();
    }

    #[test]
    fn reads_archives_excludes_journal_sessions_and_refreshes_changed_files() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("codex");
        let data = temp.path().join("harness");
        fs::create_dir_all(home.join("archived_sessions/2026/11")).unwrap();
        fs::create_dir_all(&data).unwrap();
        // Une session du harness, et un relevé Claude dont `session` est un nombre (termorcharness 0.2.4).
        journal(
            &data,
            r#"INSERT INTO events (ts_ms, task_id, kind, payload) VALUES
               (0, 't', 'engine.codex.usage', '{"threadId":"managed"}'),
               (0, 't', 'engine.claude.init', '{"sessionId":"claude-managed"}'),
               (0, 't', 'engine.claude.usage', '{"session":{"totalTokens":12}}'),
               (0, 't', 'engine.claude.usage', '{"session":42}');"#,
        );
        let log = home.join("archived_sessions/2026/11/a.jsonl");
        fs::write(&log, codex_file("managed", "turn")).unwrap();
        let history = LocalHistory::default();
        let read = |history: &LocalHistory| history.read_homes(Some(&home), None, 0, i64::MAX, Ok(&data));
        let first = read(&history);
        assert!(first.warnings.is_empty(), "{:?}", first.warnings);
        assert!(first.providers.is_empty());
        fs::write(&log, codex_file("not-managed", "turn-2")).unwrap();
        let second = read(&history);
        assert!(second.warnings.is_empty());
        assert_eq!(second.providers[0].slots[0].turns, 1);
        assert_eq!(second.providers[0].slots[0].tokens, 60);
        // Repris du cache : même réponse.
        assert_eq!(read(&history).providers[0].slots, second.providers[0].slots);
        // Le fichier disparu quitte le cache.
        fs::remove_file(&log).unwrap();
        assert!(read(&history).providers.is_empty());
        assert!(history.files.lock().unwrap().is_empty());
    }

    #[test]
    fn an_unreadable_journal_adds_nothing_and_says_so() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("claude");
        fs::create_dir_all(home.join("projects/p")).unwrap();
        fs::write(home.join("projects/p/s.jsonl"), claude_line("local", "user", r#""uuid":"a","message":{"content":"x"}"#)).unwrap();
        let history = LocalHistory::default();
        // Aucun journal dans ce dossier.
        let missing = history.read_homes(None, Some(&home), 0, i64::MAX, Ok(temp.path()));
        assert!(missing.providers.is_empty());
        assert_eq!(missing.warnings.len(), 1);
        assert!(missing.warnings[0].starts_with("Claude Code history excluded"));
        // Le harness ne tourne pas : son dossier n'est pas connu.
        let stopped = history.read_homes(None, Some(&home), 0, i64::MAX, Err(()));
        assert!(stopped.providers.is_empty());
        assert_eq!(stopped.warnings.len(), 1);
        // Un journal d'un autre format : illisible aussi.
        let other = temp.path().join("other");
        fs::create_dir_all(&other).unwrap();
        rusqlite::Connection::open(other.join("journal.sqlite3")).unwrap().execute_batch("CREATE TABLE autre (x);").unwrap();
        assert!(history.read_homes(None, Some(&home), 0, i64::MAX, Ok(&other)).providers.is_empty());
    }

    #[test]
    fn a_file_of_unknown_format_is_not_counted_and_is_reported() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("codex");
        let data = temp.path().join("harness");
        fs::create_dir_all(home.join("sessions")).unwrap();
        fs::create_dir_all(&data).unwrap();
        journal(&data, "");
        fs::write(home.join("sessions/a.jsonl"), codex_file("s", "t")).unwrap();
        // Des événements sans `session_meta` : à qui les compter ? Rien n'en est ajouté.
        fs::write(home.join("sessions/b.jsonl"), r#"{"timestamp":"2026-11-20T15:00:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"x"}}"#).unwrap();
        fs::write(home.join("sessions/notes.txt"), "pas un historique").unwrap();
        let report = LocalHistory::default().read_homes(Some(&home), None, 0, i64::MAX, Ok(&data));
        assert_eq!(report.providers.len(), 1);
        assert_eq!(report.providers[0].slots[0].turns, 1);
        assert_eq!(report.warnings, vec!["Codex history: 1 file skipped due to an unknown format.".to_owned()]);
    }

    #[test]
    fn a_claude_workflow_journal_is_neither_counted_nor_reported() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("claude");
        let data = temp.path().join("harness");
        let workflow = home.join("projects/C--projet/sess/subagents/workflows/wf_1");
        fs::create_dir_all(&workflow).unwrap();
        fs::create_dir_all(&data).unwrap();
        journal(&data, "");
        // Le journal du workflow : ni `sessionId` ni `usage`.
        fs::write(workflow.join("journal.jsonl"), [r#"{"type":"launched"}"#, r#"{"type":"started","agentId":"a","key":"k"}"#].join("\n")).unwrap();
        // Son agent, un historique comme un autre.
        fs::write(
            workflow.join("agent-a.jsonl"),
            claude_line("agent-session", "assistant", r#""requestId":"r","message":{"id":"m","usage":{"output_tokens":5}}"#),
        )
        .unwrap();
        // Ailleurs, un `journal.jsonl` sans rien de reconnu reste signalé.
        fs::write(home.join("projects/C--projet/journal.jsonl"), r#"{"type":"launched"}"#).unwrap();
        let report = LocalHistory::default().read_homes(None, Some(&home), 0, i64::MAX, Ok(&data));
        assert_eq!(report.providers[0].slots[0].tokens, 5);
        assert_eq!(report.warnings, vec!["Claude Code history: 1 file skipped due to an unknown format.".to_owned()]);
    }

    /// Un historique Codex et son journal du harness, dans `temp`.
    fn codex_home(temp: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let home = temp.join("codex");
        let data = temp.join("harness");
        fs::create_dir_all(home.join("sessions")).unwrap();
        fs::create_dir_all(&data).unwrap();
        journal(&data, "");
        let log = home.join("sessions/a.jsonl");
        fs::write(&log, codex_file("s", "t")).unwrap();
        (home, data, log)
    }

    #[test]
    fn the_disk_cache_is_reused_by_a_new_reader_and_refreshed_when_a_file_changes() {
        let temp = tempfile::tempdir().unwrap();
        let (home, data, log) = codex_home(temp.path());
        let store = temp.path().join("app/local-activity-cache.json");
        let read = |h: &LocalHistory| h.read_homes(Some(&home), None, 0, i64::MAX, Ok(&data));
        let first = read(&LocalHistory::with_cache(store.clone()));
        assert_eq!(first.providers[0].slots[0].tokens, 60);
        assert!(store.is_file());
        // Écrit d'un coup : aucun fichier temporaire ne reste.
        assert_eq!(fs::read_dir(store.parent().unwrap()).unwrap().count(), 1);

        // Un nouveau lecteur (lancement suivant) reprend le cache sans relire : la preuve, un
        // cache retouché (mêmes taille et date) est cru tel quel.
        let tampered = fs::read_to_string(&store).unwrap().replace(r#""count":40"#, r#""count":39"#);
        fs::write(&store, tampered).unwrap();
        assert_eq!(read(&LocalHistory::with_cache(store.clone())).providers[0].slots[0].tokens, 59);

        // Le fichier change de taille : relu, le cache aussi.
        fs::write(&log, format!("{}\n{}", codex_file("s", "t"), r#"{"timestamp":"2026-11-20T15:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":90}}}}"#)).unwrap();
        assert_eq!(read(&LocalHistory::with_cache(store.clone())).providers[0].slots[0].tokens, 90);
        assert_eq!(read(&LocalHistory::with_cache(store.clone())).providers[0].slots[0].tokens, 90);

        // Le fichier supprimé quitte le cache.
        fs::remove_file(&log).unwrap();
        assert!(read(&LocalHistory::with_cache(store.clone())).providers.is_empty());
        assert!(!fs::read_to_string(&store).unwrap().contains("a.jsonl"));
    }

    #[test]
    fn a_corrupt_or_foreign_cache_is_ignored_and_everything_is_read_again() {
        let temp = tempfile::tempdir().unwrap();
        let (home, data, _) = codex_home(temp.path());
        let store = temp.path().join("cache.json");
        let read = || LocalHistory::with_cache(store.clone()).read_homes(Some(&home), None, 0, i64::MAX, Ok(&data));
        let expected = read().providers[0].slots[0].tokens;
        let good = fs::read_to_string(&store).unwrap();
        // Écrit à moitié, illisible, d'une autre version, ou incohérent : relu, mêmes chiffres.
        for broken in [
            good[..good.len() / 2].to_string(),
            "pas du JSON".to_string(),
            good.replace(r#""count":40"#, r#""count":41"#),
            good.replace(r#""count":40"#, r#""count":39"#).replace(r#""nanos":"#, r#""nanos":4294967295,"discarded":"#),
            good.replace(r#""count":40"#, r#""count":41"#).replacen(&format!(r#""version":{CACHE_VERSION}"#), r#""version":999"#, 1),
            good.replace(r#""count":40"#, r#""count":41"#).replace(r#""session":0"#, r#""session":7"#),
        ] {
            fs::write(&store, &broken).unwrap();
            assert_eq!(read().providers[0].slots[0].tokens, expected, "{}", &broken[..broken.len().min(60)]);
            // Et le cache est refait, lisible.
            assert!(fs::read_to_string(&store).unwrap().starts_with(&format!(r#"{{"version":{CACHE_VERSION}"#)));
        }
    }

    #[test]
    fn only_numbers_reach_the_window() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("claude");
        let data = temp.path().join("harness");
        fs::create_dir_all(home.join("projects/C--projet-secret")).unwrap();
        fs::create_dir_all(&data).unwrap();
        journal(&data, "");
        fs::write(
            home.join("projects/C--projet-secret/sess.jsonl"),
            [
                claude_line("session-titre", "summary", r#""summary":"Titre confidentiel""#),
                claude_line("session-titre", "user", r#""uuid":"u1","message":{"content":"consigne confidentielle"}"#),
                claude_line("session-titre", "assistant", r#""requestId":"r","message":{"id":"m","content":[{"type":"text","text":"réponse confidentielle"}],"usage":{"output_tokens":7}}"#),
            ]
            .join("\n"),
        )
        .unwrap();
        let report = LocalHistory::default().read_homes(None, Some(&home), 0, i64::MAX, Ok(&data));
        let json = serde_json::to_string(&report).unwrap();
        for secret in ["confidentiel", "session-titre", "projet", "sess", "C:"] {
            assert!(!json.contains(secret), "{secret} dans {json}");
        }
        assert_eq!(report.providers[0].provider, "claude");
        assert_eq!(report.providers[0].slots[0].tokens, 7);
        assert!(json.contains("\"startMs\"") && json.contains("\"tasks\":1"));
    }
}
