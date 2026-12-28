//! Profil Bash contrôlé par Inser, distinct du journal SQLite du Kernel. Un fichier
//! numérique par tour, une ligne assistant par requête (remplacée si le même message
//! revient). Le récapitulatif du tour ne s'ajoute jamais aux lignes assistant.

use super::pricing::{model_name, Buckets, Request, Tier};
use super::{key, next_line, tr, Counts, ManagedSessions, ProviderSlots, Report, Slot, SLOT_MS};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, BufReader, Read};
use std::ops::RangeInclusive;
use std::path::Path;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    task_id: String,
    native_id: Option<String>,
    engine: Option<String>,
    turns: Option<u64>,
    fast: Option<serde_json::Value>,
    #[serde(default)]
    usage: Vec<Event>,
    #[serde(default)]
    turn_events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    kind: String,
    turn: Option<u64>,
    ts_ms: Option<i64>,
    #[serde(default)]
    payload: Payload,
}

#[derive(Default, Deserialize)]
struct Payload {
    from: Option<String>,
    to: Option<String>,
    #[serde(default)]
    models: Vec<Counts>,
}

#[derive(Deserialize)]
struct Line {
    role: String,
    ts_ms: Option<i64>,
    backend: Option<String>,
    agent: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    cost_usd: serde_json::Value,
    session_id: Option<String>,
    message_id: Option<String>,
    model: Option<String>,
    turn: Option<u64>,
    #[serde(alias = "serviceTier", alias = "fast")]
    service_tier: Option<serde_json::Value>,
    input_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    cache_write_1h_tokens: Option<u64>,
    output_tokens: Option<u64>,
    request_tokens: Option<u64>,
}

impl Line {
    fn counts(&self) -> Option<Counts> {
        // Les rapports Bash sont déjà disjoints, contrairement aux relevés Codex natifs.
        let written = self.cache_write_tokens?;
        let cache_write_long = self.cache_write_1h_tokens.unwrap_or(written);
        let counts = Counts {
            input: self.input_tokens?,
            cache_read: self.cache_read_tokens?,
            cache_write: written.checked_sub(cache_write_long)?,
            cache_write_long,
            output: self.output_tokens?,
        };
        let total = counts.total()?;
        self.request_tokens.is_none_or(|t| t == total).then_some(counts)
    }
}

fn provider(engine: &str) -> Option<&'static str> {
    match engine {
        "codex" => Some("chatgpt"),
        "claude" | "claude-bash" => Some("claude"),
        "opencode" => Some("opencode"),
        "grok" => Some("grok"),
        _ => None,
    }
}

#[derive(Default)]
struct Turn {
    started: Option<i64>,
    provider: Option<&'static str>,
    tier: Tier,
    model: Option<String>,
    requests: HashMap<String, Line>,
    summary: Option<(i64, Counts)>,
}

impl Turn {
    fn read(&mut self, path: &Path, ids: &mut ManagedSessions, ids_only: bool) -> io::Result<()> {
        let mut reader = BufReader::new(fs::File::open(path)?);
        let mut buf = Vec::new();
        let mut opencode = false;
        while let Some(kept) = next_line(&mut reader, &mut buf)? {
            if !kept {
                continue;
            }
            let Ok(mut line) = serde_json::from_slice::<Line>(&buf) else { continue };
            match line.role.as_str() {
                "start" => {
                    if line.agent.is_none() {
                        opencode = line.backend.as_deref() == Some("opencode");
                    }
                    self.provider = line.backend.as_deref().and_then(provider).or(self.provider);
                    self.model = model_name(line.model.as_deref());
                    self.started = self.started.filter(|t| *t > 0).or(line.ts_ms);
                    self.tier = self.tier.with(line.service_tier.as_ref());
                    if self.provider == Some("claude") {
                        if let Some(id) = line.session_id {
                            ids.claude.insert(key(id.as_bytes()));
                        }
                    }
                    if ids_only {
                        break;
                    }
                }
                "assistant" if !ids_only => {
                    let id = match (&line.message_id, line.turn) {
                        (Some(id), _) if !id.is_empty() => key(id.as_bytes()),
                        (_, Some(turn)) => turn.to_string(),
                        _ => continue,
                    };
                    // Seul le pilote OpenCode rapporte ici le montant de la requête.
                    // Un enfant du même journal peut employer un autre pilote (cumul ACP).
                    if !opencode || line.agent.is_some() {
                        line.cost_usd = serde_json::Value::Null;
                    }
                    self.requests.insert(id, line);
                }
                "summary" if self.summary.is_none() => {
                    self.summary = line.ts_ms.zip(line.counts());
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Provider {
    slots: BTreeMap<i64, Slot>,
    buckets: Buckets,
    tasks: HashSet<String>,
}

impl Provider {
    fn slot(&mut self, time: i64) -> &mut Slot {
        let start_ms = time.div_euclid(SLOT_MS) * SLOT_MS;
        self.slots.entry(start_ms).or_insert(Slot { start_ms, ..Slot::default() })
    }

    fn add(&mut self, time: i64, count: u64, request: Option<&Request>, reported_usd: Option<f64>) {
        if count > 0 {
            let slot = self.slot(time);
            slot.tokens = slot.tokens.saturating_add(count);
            let start_ms = slot.start_ms;
            self.buckets.add_with_report(start_ms, count, request, reported_usd);
        }
    }
}

#[derive(Default)]
struct Profile {
    providers: BTreeMap<&'static str, Provider>,
    seen: HashSet<String>,
    ids: ManagedSessions,
    incomplete: bool,
    undated: bool,
}

impl Profile {
    fn session(&mut self, dir: &Path, range: Option<&RangeInclusive<i64>>, kernel: &ManagedSessions) -> io::Result<()> {
        let path = dir.join("session.json");
        if !regular(&path)? {
            return Ok(());
        }
        // serde ignore les champs de conversation, consignes et comptes pendant la lecture.
        let reader = BufReader::new(fs::File::open(path)?.take(128 * 1024 * 1024));
        let session: Session = serde_json::from_reader(reader).map_err(|_| io::ErrorKind::InvalidData)?;
        if session.task_id.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let task = key(session.task_id.as_bytes());
        if !self.seen.insert(task.clone()) {
            return Ok(());
        }
        let mut ids = ManagedSessions::default();
        if session.engine.as_deref().and_then(provider) == Some("claude") {
            if let Some(id) = session.native_id {
                ids.claude.insert(key(id.as_bytes()));
            }
        }
        let mut turns = BTreeMap::<u64, Turn>::new();
        let mut engine = session
            .turn_events
            .iter()
            .find(|e| e.kind == "task.engine_changed")
            .and_then(|e| e.payload.from.as_deref())
            .or(session.engine.as_deref());
        // L'identifiant initial Claude correspond aussi au dossier de la session.
        if engine.and_then(provider) == Some("claude") {
            if let Some(id) = dir.file_name() {
                ids.claude.insert(key(id.as_encoded_bytes()));
            }
        }
        for event in &session.turn_events {
            match event.kind.as_str() {
                "task.engine_changed" => engine = event.payload.to.as_deref(),
                "turn.started" => {
                    if let Some(n) = event.turn {
                        let turn = turns.entry(n).or_default();
                        turn.started = event.ts_ms;
                        turn.provider = engine.and_then(provider);
                    }
                }
                _ => {}
            }
        }
        for event in &session.usage {
            if event.kind == "budget.usage" {
                if let Some(n) = event.turn {
                    let mut counts = Counts::default();
                    for entry in &event.payload.models {
                        counts.add(*entry);
                    }
                    turns.entry(n).or_default().summary = Some((event.ts_ms.unwrap_or_default(), counts));
                }
            }
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with("codex-") && name.ends_with(".thread") {
                let mut id = String::new();
                fs::File::open(entry.path())?.take(256).read_to_string(&mut id)?;
                if id.trim().is_empty() || id.len() == 256 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                ids.codex.insert(key(id.trim().as_bytes()));
                continue;
            }
            let Some(n) = name.strip_suffix(".jsonl").and_then(|n| n.parse::<u64>().ok()) else { continue };
            if n == 0 || name != format!("{n}.jsonl") || session.turns.is_some_and(|last| n > last) {
                continue;
            }
            let turn = turns.entry(n).or_default();
            if session.turns == Some(n) {
                turn.tier = Tier::of(session.fast.as_ref());
            }
            turn.read(&entry.path(), &mut ids, range.is_none())?;
        }
        let duplicate_codex = !ids.codex.is_disjoint(&kernel.codex) || !ids.codex.is_disjoint(&self.ids.codex);
        let duplicate_claude = !ids.claude.is_disjoint(&kernel.claude) || !ids.claude.is_disjoint(&self.ids.claude);
        self.ids.codex.extend(ids.codex);
        self.ids.claude.extend(ids.claude);
        let Some(range) = range else { return Ok(()) };
        for (_, turn) in turns {
            let Some(name) = turn.provider.or_else(|| session.engine.as_deref().and_then(provider)) else {
                self.incomplete = true;
                continue;
            };
            if (name == "chatgpt" && duplicate_codex) || (name == "claude" && duplicate_claude) {
                continue;
            }
            let in_range = |at| at > 0 && range.contains(&at);
            let row = self.providers.entry(name).or_default();
            if let Some(started) = turn.started.filter(|time| in_range(*time)) {
                row.tasks.insert(task.clone());
                row.slot(started).turns += 1;
            }
            if turn.requests.is_empty() {
                // Le palier dépend du prompt de chaque requête. Un total de tour sans détail
                // de requêtes a donc des tokens, mais aucun prix calculable ici.
                if let Some((at, counts)) = turn.summary {
                    if at <= 0 {
                        self.undated = true;
                    } else if in_range(at) {
                        if let Some(tokens) = counts.total() {
                            row.add(at, tokens, Some(&Request { counts, ..Request::default() }), None);
                        }
                    }
                }
                continue;
            }
            for line in turn.requests.into_values() {
                let Some(at) = line.ts_ms.filter(|t| *t > 0) else {
                    self.undated = true;
                    continue;
                };
                if !in_range(at) {
                    continue;
                }
                let Some(counts) = line.counts() else {
                    self.incomplete = true;
                    if let Some(tokens) = line.request_tokens {
                        row.add(at, tokens, None, None);
                    }
                    continue;
                };
                let tier = turn.tier.with(line.service_tier.as_ref());
                let model = (name == "chatgpt")
                    .then(|| match &line.model {
                        Some(model) => model_name(Some(model)),
                        None => turn.model.clone(),
                    })
                    .flatten();
                let request = Request { model, counts, tier };
                if let Some(count) = counts.total() {
                    let reported = line.cost_usd.as_f64().filter(|usd| name == "opencode" && usd.is_finite() && *usd >= 0.0);
                    row.add(at, count, Some(&request), reported);
                }
            }
        }
        Ok(())
    }
}

fn regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Seuls le profil choisi par Inser et son marqueur dédié sont acceptés. Aucun chemin
/// fourni par un JSON ne peut sélectionner un autre fichier ou un autre compte.
fn scan(dir: &Path, range: Option<RangeInclusive<i64>>, kernel: &ManagedSessions) -> io::Result<Profile> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Profile::default()),
        Ok(meta) if meta.is_dir() => {}
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    if !regular(&dir.join("orcharness-bash.data"))? || regular(&dir.join("journal.sqlite3"))? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut profile = Profile::default();
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    for dir in dirs {
        if profile.session(&dir, range.as_ref(), kernel).is_err() {
            profile.incomplete = true;
        }
    }
    Ok(profile)
}

/// Une lecture des CLI n'a besoin que des identifiants. Elle s'arrête aux en-têtes
/// et n'est pas bloquée par une date ou une ventilation manquante dans un relevé.
pub(super) fn managed(dir: &Path) -> io::Result<ManagedSessions> {
    let profile = scan(dir, None, &ManagedSessions::default())?;
    if profile.incomplete {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(profile.ids)
}

pub(super) fn read(dir: &Path, since: i64, until: i64, kernel: &ManagedSessions) -> io::Result<Report> {
    let profile = scan(dir, Some(since..=until), kernel)?;
    let mut report = Report::default();
    for (provider, row) in profile.providers {
        if !row.slots.is_empty() {
            report.providers.push(ProviderSlots {
                provider: provider.to_owned(),
                tasks: row.tasks.len() as u64,
                slots: row.slots.into_values().collect(),
                buckets: row.buckets.collect(),
            });
        }
    }
    if profile.incomplete {
        report.warnings.push(tr("Some Bash records could not be read.", "Certains relevés Bash sont illisibles.").into());
    }
    if profile.undated {
        report.warnings.push(tr("Undated Bash records were excluded.", "Les relevés Bash sans date valide ont été écartés.").into());
    }
    Ok(report)
}
