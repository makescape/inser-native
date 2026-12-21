//! Les relevés Codex sont cumulatifs. Le compteur de la session écarte les répétitions,
//! celui de la dernière requête permet de choisir le tarif sans additionner les prompts.

use super::pricing::{model_name, Counts, Request, Tier};
use super::{key, session_index, time, Event, Kind, Parsed};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Line<'a, T> {
    #[serde(rename = "type")]
    kind: &'a str,
    timestamp: Option<&'a str>,
    payload: T,
}

#[derive(Deserialize)]
struct Session {
    id: String,
}

#[derive(Deserialize)]
struct Context {
    turn_id: Option<String>,
    model: Option<String>,
    #[serde(alias = "serviceTier")]
    service_tier: Option<Value>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Payload {
    #[serde(alias = "turn_started")]
    TaskStarted { turn_id: String, root_turn_id: Option<String> },
    TokenCount {
        info: Option<Box<Info>>,
        turn_id: Option<String>,
        #[serde(alias = "serviceTier")]
        service_tier: Option<Value>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Info {
    total_token_usage: Option<Usage>,
    last_token_usage: Option<Usage>,
    #[serde(alias = "serviceTier")]
    service_tier: Option<Value>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(alias = "serviceTier")]
    service_tier: Option<Value>,
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    total_tokens: Option<u64>,
}

impl Usage {
    fn counts(&self) -> Option<Counts> {
        // La lecture et l'écriture sont déjà dans l'entrée, le raisonnement dans la sortie.
        // Comme le Kernel, faute de durée on retient le tarif d'écriture longue.
        let cache_read = self.cached_input_tokens?;
        let cache_write_long = self.cache_write_input_tokens?;
        let input = self.input_tokens?.checked_sub(cache_read)?.checked_sub(cache_write_long)?;
        let counts = Counts { input, cache_read, cache_write_long, output: self.output_tokens?, ..Counts::default() };
        (counts.total()? == self.total_tokens?).then_some(counts)
    }
}

#[derive(Default)]
pub(super) struct Reader {
    session: Option<usize>,
    turn: Option<String>,
    model: Option<String>,
    tier: Tier,
    total: Option<u64>,
}

impl Reader {
    fn set_turn(&mut self, id: &str) {
        let id = key(id.as_bytes());
        if self.turn.as_ref() != Some(&id) {
            self.turn = Some(id);
            self.model = None;
            self.tier = Tier::Reference;
        }
    }

    pub(super) fn read(&mut self, text: &str, parsed: &mut Parsed) {
        let Some(session) = self.session else {
            if text.contains("\"session_meta\"") {
                if let Ok(meta) = serde_json::from_str::<Line<Session>>(text) {
                    if meta.kind == "session_meta" && !meta.payload.id.is_empty() {
                        self.session = Some(session_index(&mut parsed.sessions, &key(meta.payload.id.as_bytes())));
                        parsed.known = true;
                    }
                }
            }
            return;
        };
        if text.contains("\"turn_context\"") {
            if let Ok(line) = serde_json::from_str::<Line<Context>>(text) {
                if line.kind == "turn_context" {
                    let context = line.payload;
                    if let Some(id) = context.turn_id.as_deref() {
                        self.set_turn(id);
                    }
                    self.model = model_name(context.model.as_deref());
                    self.tier = self.tier.with(context.service_tier.as_ref());
                    return;
                }
            }
        }
        if !text.contains("\"event_msg\"")
            || !(text.contains("\"token_count\"") || text.contains("\"task_started\"") || text.contains("\"turn_started\""))
        {
            return;
        }
        let Ok(line) = serde_json::from_str::<Line<Payload>>(text) else { return };
        if line.kind != "event_msg" {
            return;
        }
        let kind = match line.payload {
            Payload::TaskStarted { turn_id, root_turn_id } => {
                self.set_turn(&turn_id);
                if root_turn_id.is_some_and(|root| root != turn_id) {
                    return;
                }
                Kind::Turn(key(turn_id.as_bytes()))
            }
            Payload::TokenCount { info: Some(info), turn_id, service_tier } => {
                let Some(cumulative) = info.total_token_usage.as_ref() else { return };
                let Some(total) = cumulative.total_tokens else { return };
                if self.total.is_some_and(|seen| total <= seen) {
                    return;
                }
                let before = self.total.replace(total);
                if total == 0 {
                    return;
                }
                // Une reprise peut commencer au milieu d'un fil. Seul le dernier appel est
                // alors attribuable à cette date, le cumul antérieur reste hors du relevé.
                let last = info.last_token_usage.as_ref();
                let count = before.map_or_else(|| last.and_then(|u| u.total_tokens).filter(|n| *n <= total).unwrap_or(total), |n| total - n);
                if count == 0 {
                    return;
                }
                let turn = turn_id.map(|id| key(id.as_bytes())).or_else(|| self.turn.clone());
                let tier = self
                    .tier
                    .with(service_tier.as_ref())
                    .with(info.service_tier.as_ref())
                    .with(cumulative.service_tier.as_ref())
                    .with(last.and_then(|u| u.service_tier.as_ref()));
                // Une copie peut manquer un point intermédiaire. Buckets::add ne tarife que
                // le delta exact, après rapprochement des cumuls de tous les fragments.
                let request = last.and_then(Usage::counts).filter(|c| c.total().is_some_and(|n| n > 0 && n <= count)).map(|counts| Request {
                    model: self.model.clone().filter(|_| turn == self.turn),
                    tier,
                    counts,
                });
                Kind::CodexTokens { count, total, turn, request }
            }
            _ => return,
        };
        // Même sans date valable le cumul a avancé. Ne jamais le reporter sur l'appel suivant.
        if let Some(time) = line.timestamp.and_then(time) {
            parsed.events.push(Event { time, session, kind });
        } else {
            parsed.undated = true;
        }
    }
}
