//! La source vivante d'un hôte : le store et le daemon de cette fenêtre, Kernel ou Bash, vus depuis les
//! fils d'exécution du transport local.
//!
//! - Projets, sessions et demandes viennent du store, copiés sur le fil de l'interface ([`Feed`]).
//! - Un fil se lit par `harness_transcript`, que les deux daemons servent, et le contenu entier d'une
//!   demande par `harness_card_payload`.
//! - Une décision retourne sur le fil de l'interface : le poste et l'appareil prennent le même verrou
//!   ([`AgentsStore::answer_from_device`]).
//! - Un message aussi ([`AgentsStore::send_from_device`]), avec le dernier tour que l'appareil a lu et
//!   une clé : le daemon refuse si le fil a bougé, et dit ensuite ce que la clé est devenue.
//!
//! Un secret reconnu ne quitte pas l'hôte ([`HIDDEN`]) : titre, message et demande partent sans lui. Une
//! demande où il en manque un s'approuve ici, où elle se lit en entier.
//!
//! Ce que le daemon n'annonce pas n'est pas offert : sans `cardPayloadProtocol` 1, aucune demande
//! n'est lue ni tranchée à distance ; sans `sendAdmissionProtocol` 1, aucun message n'est envoyé. Créer
//! un fil n'est jamais offert.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use futures::future::{Either, select};
use gpui_kit::Context;
use inser_core::harness::attachment::live::{Act, Asked, Board, Closed, Effect, Line, Order, Post, Source, Thread, Unserved};
use inser_core::harness::attachment::link::keys::short;
use inser_core::harness::attachment::{Code, Decision, Event, Operation, Refusal, link::fingerprint, link::host};
use inser_core::harness::mobile::{ProjectSource, Resolution, ResolvedBy};
use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR;
use inser_core::i18n::tr;
use inser_core::secrets::{mask_known, singular, ticket};
use inser_core::tr_format;
use serde_json::Value;

use crate::catalog::{folder_key, is_archived};
use crate::derive::last_activity;
use crate::harness::{
    AnswerDecision, Block, Card, CardWriteDiff, Entry, HarnessClient, HarnessFuture, JournalCall, MessageOrigin, Role, TaskCall, TaskState,
};
use crate::store::approvals::device::{DeviceAnswer, approved_here_only};
use crate::store::device_message::{DeviceMessage, DeviceSend};
use crate::store::{AgentsStore, HarnessLink};
use crate::thread::approval::told_afar;
use crate::thread::notices::user_stop_error;
use crate::toasts::Tone;

/// Délai d'une lecture du daemon.
const READ: Duration = Duration::from_secs(20);
/// Le délai ordinaire d'une décision ou d'un message ([`HarnessSource::patience`]).
const DECIDE: Duration = Duration::from_secs(25);
/// Le temps laissé à l'interface pour rafraîchir sa copie ; au-delà, la dernière sert.
const REFRESH: Duration = Duration::from_millis(500);
/// Demandes closes gardées pour dire ce que le poste a répondu ; autant de réponses tardives.
const CLOSED: usize = 128;
/// Fils gardés en mémoire tant qu'ils n'ont pas bougé.
const CACHED: usize = 4;
/// Ce qu'un appareil lit à la place d'une valeur reconnue comme un secret. Sans étoiles : un appareil
/// met les messages en forme.
const HIDDEN: &str = "[secret]";
/// Le temps qu'une lecture de la liste passe à lire des fils pour leur titre ([`doubtful`]).
const LEARN: Duration = Duration::from_secs(2);

/// Ce que le fil de l'interface copie du store.
#[derive(Clone, PartialEq)]
pub(super) struct Feed {
    offer: Result<BTreeSet<Operation>, Unserved>,
    generation: u64,
    bash: bool,
    projects: Vec<ProjectSource>,
    pub(super) threads: Vec<Thread>,
    /// Ce qui change quand un fil change : nombre d'entrées, dernière séquence, dernière heure.
    marks: HashMap<String, (usize, i64, i64)>,
    cards: Vec<Card>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            offer: Err(Unserved::NotReady),
            generation: 0,
            bash: false,
            projects: Vec::new(),
            threads: Vec::new(),
            marks: HashMap::new(),
            cards: Vec::new(),
        }
    }
}

/// Ce que le transport demande au fil de l'interface.
pub(super) enum Job {
    Refresh(mpsc::Sender<()>),
    Decide { generation: u64, card: String, decision: AnswerDecision, key: String, taken: Arc<AtomicBool>, reply: mpsc::Sender<DeviceAnswer> },
    Send { generation: u64, message: DeviceMessage, taken: Arc<AtomicBool>, reply: mpsc::Sender<DeviceSend> },
}

/// Une demande telle qu'un appareil la lit.
pub(super) struct Detail {
    /// Le résumé de la carte à cette lecture, tel quel : un autre impose de relire.
    told: String,
    pub(super) summary: String,
    pub(super) lines: Vec<String>,
    incomplete: bool,
    /// Une valeur manque : l'appareil n'a pas tout sous les yeux.
    pub(super) masked: bool,
    /// Les secrets connus du fil à cette lecture : un de plus impose de relire.
    known: Vec<String>,
}

impl Detail {
    /// Le résumé et le détail se masquent ensemble : un secret reconnu dans l'un quitte aussi l'autre, et
    /// tous deux perdent ceux que le fil a déjà révélés.
    pub(super) fn new(told: String, lines: Vec<String>, incomplete: bool, mut known: Vec<String>) -> Self {
        let whole = lines.join("\n");
        let mut shown = mask_known(&[&told, &whole], HIDDEN, &mut known);
        // Sans secret, l'appareil lit exactement ce qui sera fait, caractères de contrôle compris.
        if shown.iter().all(|(_, count)| *count == 0) {
            return Self { summary: told.clone(), told, lines, incomplete, masked: false, known };
        }
        let (whole, _) = shown.swap_remove(1);
        let (summary, _) = shown.swap_remove(0);
        Self { told, summary, lines: whole.lines().map(str::to_owned).collect(), incomplete, masked: true, known }
    }
}

type Cached = (u64, (usize, i64, i64), Vec<Line>);

pub(super) struct HarnessSource {
    /// Distingue les cartes de ce lancement de celles d'un précédent.
    run: String,
    feed: Mutex<Feed>,
    closed: Mutex<Vec<Closed>>,
    details: Mutex<HashMap<String, Arc<Detail>>>,
    threads: Mutex<HashMap<String, Cached>>,
    /// Les secrets reconnus dans chaque fil, message ou demande : ils quittent aussi son titre et ce qui
    /// les répète sans les nommer. En mémoire seulement.
    known: Mutex<HashMap<String, Vec<String>>>,
    client: Mutex<Option<HarnessClient>>,
    /// Les messages dont le daemon n'a pas encore répondu : rien ne se conclut à leur sujet.
    sending: Mutex<HashSet<String>>,
    /// Les décisions remises au daemon et ce qu'il en a dit : `None` tant que rien n'est sûr. Une carte
    /// encore ouverte ne prouve rien pour elles, et une réponse tardive reste une preuve.
    deciding: Mutex<HashMap<String, Option<bool>>>,
    /// Délai d'une décision ou d'un message, réponse du daemon comprise ; un essai le raccourcit.
    pub(super) patience: Mutex<Duration>,
    jobs: UnboundedSender<Job>,
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Attend un appel du daemon depuis un fil du transport, sans jamais y rester.
fn wait<T>(call: HarnessFuture<T>, limit: Duration) -> Option<Result<T, String>> {
    smol::block_on(async {
        match select(call, smol::Timer::after(limit)).await {
            Either::Left((answer, _)) => Some(answer),
            Either::Right(_) => None,
        }
    })
}

/// La clé d'un message pour le daemon : propre à l'appareil et à son envoi, sans les nommer.
fn message_key(post: &Post) -> String {
    format!("{}{}", super::DEVICE_KEY, fingerprint(&format!("{}\n{}", post.device, post.key)))
}

/// La clé d'une décision, propre à l'appareil et à son envoi.
fn decision_key(order: &Order) -> String {
    format!("{}\n{}", order.device, order.key)
}

/// Ce que le fil de l'hôte dira de l'auteur d'un message, avec un daemon qui garde cette origine.
fn author(post: &Post) -> Option<MessageOrigin> {
    let client = format!("{} {}", tr("paired device", "appareil associé"), short(&post.device));
    MessageOrigin::new(&client, &message_key(post)[..23])
}

/// L'identifiant d'un projet pour les appareils : stable, propre à cet hôte, sans le chemin.
pub(super) fn project_id(host_id: &str, repo: &str) -> String {
    format!("p-{}", &fingerprint(&format!("{host_id}\n{}", folder_key(repo)))[..24])
}

pub(super) fn project_label(repo: &str) -> String {
    let name = repo.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
    if name.is_empty() { tr("No project", "Sans projet").into() } else { name.into() }
}

impl HarnessSource {
    pub(super) fn new(run: String, jobs: UnboundedSender<Job>) -> Self {
        Self {
            run,
            feed: Mutex::default(),
            closed: Mutex::default(),
            details: Mutex::default(),
            threads: Mutex::default(),
            known: Mutex::default(),
            client: Mutex::new(None),
            sending: Mutex::default(),
            deciding: Mutex::default(),
            patience: Mutex::new(DECIDE),
            jobs,
        }
    }

    /// Copie le store. Rend `true` si un appareil verrait une différence.
    pub(super) fn update(&self, host_id: &str, client: Option<HarnessClient>, store: &AgentsStore) -> bool {
        *guard(&self.client) = client;
        let next = read_store(host_id, store);
        let mut feed = guard(&self.feed);
        if *feed == next {
            return false;
        }
        let shown: HashSet<(u64, &str)> = next.cards.iter().map(|c| (next.generation, c.id.as_str())).collect();
        let gone = feed.cards.iter().filter(|c| !shown.contains(&(feed.generation, c.id.as_str())));
        let gone: Vec<Closed> = gone
            .map(|c| Closed {
                card: self.card_key(feed.generation, &c.id),
                // Une autre connexion ne dit rien de ce que cette carte est devenue.
                decision: store.answer_given(&c.id).filter(|_| feed.generation == next.generation).map(decision_of),
            })
            .collect();
        let mut closed = guard(&self.closed);
        closed.extend(gone);
        let excess = closed.len().saturating_sub(CLOSED);
        closed.drain(..excess);
        let kept: HashSet<String> = next.cards.iter().map(|c| self.card_key(next.generation, &c.id)).collect();
        guard(&self.details).retain(|key, _| kept.contains(key));
        let served: HashSet<&str> = next.threads.iter().map(|t| t.id.as_str()).collect();
        guard(&self.known).retain(|id, _| served.contains(id.as_str()));
        *feed = next;
        true
    }

    fn card_key(&self, generation: u64, card: &str) -> String {
        format!("{}.{generation}:{card}", self.run)
    }

    /// La connexion et le numéro d'une carte de **ce** lancement.
    fn card_of<'a>(&self, key: &'a str) -> Option<(u64, &'a str)> {
        let (generation, card) = key.strip_prefix(&self.run)?.strip_prefix('.')?.split_once(':')?;
        Some((generation.parse().ok()?, card))
    }

    /// Le titre d'un fil, sans les secrets que le fil nomme. Un mot douteux fait lire le fil, une fois par
    /// lancement ; tant qu'il n'est pas lu, ce mot ne part pas.
    fn title(&self, thread: &Thread, until: Instant) -> String {
        let read = || guard(&self.known).contains_key(&thread.id);
        let doubt = thread.title.split_whitespace().any(doubtful) && !read();
        if doubt && Instant::now() < until {
            let _ = self.lines(&thread.id);
        }
        let title = mask_known(&[&thread.title], HIDDEN, &mut self.known(&thread.id)).remove(0).0;
        if !doubt || read() {
            return title;
        }
        title.split(' ').map(|word| if doubtful(word) { HIDDEN } else { word }).collect::<Vec<_>>().join(" ")
    }

    fn known(&self, session: &str) -> Vec<String> {
        guard(&self.known).get(session).cloned().unwrap_or_default()
    }

    fn client(&self) -> Result<HarnessClient, Unserved> {
        guard(&self.client).clone().ok_or(Unserved::NotReady)
    }

    fn detail(&self, key: &str, card: &Card) -> Arc<Detail> {
        let told = told_afar(card);
        let known = self.known(&card.task_id);
        if let Some(read) = guard(&self.details).get(key).filter(|d| d.told == told && d.known == known) {
            return read.clone();
        }
        // Le fil dit ce qui est secret : il se lit d'abord. S'il manque, la demande se masque seule.
        let _ = self.lines(&card.task_id);
        let known = self.known(&card.task_id);
        let (lines, incomplete) = self.client().map_or((Vec::new(), true), |c| read_detail(&c, card));
        let detail = Arc::new(Detail::new(told, lines, incomplete, known.clone()));
        // Un secret que seule la demande nomme quitte aussi les messages déjà lus.
        if detail.known != known {
            guard(&self.known).insert(card.task_id.clone(), detail.known.clone());
            guard(&self.threads).remove(&card.task_id);
        }
        // Une lecture manquée se retente : la carte reste sans réponse à distance d'ici là.
        if !detail.incomplete {
            guard(&self.details).insert(key.to_owned(), detail.clone());
        }
        detail
    }
}

/// Un mot de titre qui pourrait être un secret que seul le fil nomme : le titre reprend souvent le
/// premier message. Un numéro de ticket (`DEV-INS-12`) n'en est pas un.
pub(super) fn doubtful(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    singular(word) && !ticket(word)
}

fn decision_of(decision: AnswerDecision) -> Decision {
    match decision {
        AnswerDecision::Allow => Decision::Allow,
        AnswerDecision::Deny => Decision::Deny,
    }
}

/// Ce que le daemon connecté permet, d'après ce qu'il annonce.
fn offer(store: &AgentsStore) -> Result<BTreeSet<Operation>, Unserved> {
    if store.link != HarnessLink::Ready || !store.connected {
        return Err(Unserved::NotReady);
    }
    if !store.settings_method_offered("harness_transcript") {
        return Err(Unserved::Unsupported);
    }
    let decides = store.card_payload_protocol == Some(1)
        && store.settings_method_offered("harness_answer")
        && (store.is_bash() || store.settings_method_offered("harness_card_payload"))
        && store.read_only_service().is_none();
    let mut offered = if decides { host::answering() } else { host::reading() };
    if store.device_messages_offered() {
        offered.extend(host::sending());
    }
    Ok(offered)
}

pub(super) fn read_store(host_id: &str, store: &AgentsStore) -> Feed {
    let mut projects: Vec<ProjectSource> = Vec::new();
    let mut add = |repo: &str| {
        let id = project_id(host_id, repo);
        if !projects.iter().any(|p| p.id == id) {
            projects.push(ProjectSource { id: id.clone(), label: project_label(repo) });
        }
        id
    };
    let mut threads = Vec::new();
    let mut marks = HashMap::new();
    let waiting: HashSet<&str> = store.cards.values().map(|c| c.task_id.as_str()).collect();
    for (id, task) in &store.tasks {
        // Un travailleur appartient au fil de son coordinateur ; une session archivée est rangée.
        if store.coordinator_in(id).is_some() || is_archived(&store.catalog, id) {
            continue;
        }
        let entries = store.logs.get(id).map(|l| l.entries.as_slice()).unwrap_or_default();
        let last = entries.last();
        marks.insert(id.clone(), (entries.len(), last.map_or(0, |e| e.seq), last.map_or(0, |e| e.ts_ms)));
        let state = match task.state {
            TaskState::Running if waiting.contains(id.as_str()) => "waiting",
            TaskState::Starting => "starting",
            TaskState::Running => "running",
            TaskState::Idle => "idle",
            TaskState::Failed => "failed",
            TaskState::Closed => "closed",
        };
        threads.push(Thread {
            id: id.clone(),
            project: add(&task.repo),
            title: store.title_of(id),
            state: state.into(),
            turn: last_turn(entries),
        });
    }
    // L'ordre de la barre latérale : la plus récemment active d'abord. Celui du daemon change à la relance.
    threads.sort_by_key(|t| std::cmp::Reverse(last_activity(&t.id, store.logs.get(&t.id).map(|l| l.entries.as_slice()))));
    for repo in &store.projects {
        add(repo);
    }
    let served: HashSet<&str> = threads.iter().map(|t| t.id.as_str()).collect();
    let cards = store.cards.values().filter(|c| served.contains(c.task_id.as_str())).cloned().collect();
    Feed {
        offer: offer(store),
        generation: store.link_generation(),
        bash: store.is_bash(),
        projects,
        threads,
        marks,
        cards,
    }
}

fn last_turn(entries: &[Entry]) -> u32 {
    entries.iter().filter_map(|e| e.turn).max().and_then(|t| u32::try_from(t).ok()).unwrap_or(0)
}

/// Ce que l'appareil doit voir avant de répondre : le diff d'un fichier, sinon le code, la commande ou
/// les paramètres demandés. `true` : il en manque.
fn read_detail(client: &HarnessClient, card: &Card) -> (Vec<String>, bool) {
    let answer = wait(client.call("harness_card_payload", serde_json::json!({ "cardId": card.id })), READ);
    let Some(Ok(answer)) = answer else { return (readable(&card.input), true) };
    let written = answer.get("writeDiff").filter(|v| !v.is_null()).map(|v| serde_json::from_value::<CardWriteDiff>(v.clone()));
    match written {
        Some(Ok(CardWriteDiff::Text { diff, truncated })) => (named(&diff, card), truncated),
        // Un fichier binaire ou illisible ne se juge pas à distance.
        Some(_) => (readable(&card.input), true),
        None => {
            let payload = answer["payload"].as_str().unwrap_or_default();
            let input = serde_json::from_str::<Value>(payload);
            let whole = input.is_ok() && answer["truncated"] == false;
            (input.map_or_else(|_| payload.lines().map(str::to_owned).collect(), |v| readable(&v)), !whole)
        }
    }
}

/// Le diff d'un fichier, avec son nom : le daemon écrit « before » et « after », qui ne disent rien à
/// qui n'a que ces lignes sous les yeux.
pub(super) fn named(diff: &str, card: &Card) -> Vec<String> {
    let path = card.input.get("path").and_then(Value::as_str).filter(|p| !p.is_empty() && !p.contains('\n'));
    let line = |(i, line): (usize, &str)| match (i, line, path) {
        (0, "--- before", Some(path)) => format!("--- {path}"),
        (1, "+++ after", Some(path)) => format!("+++ {path}"),
        _ => line.to_owned(),
    };
    diff.lines().enumerate().map(line).collect()
}

/// Un paramètre par ligne ; un texte sur plusieurs lignes garde les siennes.
pub(super) fn readable(input: &Value) -> Vec<String> {
    let Value::Object(fields) = input else { return input.to_string().lines().map(str::to_owned).collect() };
    let mut lines = Vec::new();
    // Ils décrivent les réponses plus larges offertes sur cet ordinateur. Un accord venu d'un appareil vaut
    // toujours une fois : les montrer ferait croire le contraire.
    let wider = |name: &str| matches!(name, "allowForTurn" | "nextTurn");
    for (name, value) in fields.iter().filter(|(name, _)| !wider(name)) {
        match value {
            Value::String(text) if text.contains('\n') => {
                lines.push(format!("{name}:"));
                lines.extend(text.lines().map(str::to_owned));
            }
            Value::String(text) => lines.push(format!("{name}: {text}")),
            other => lines.push(format!("{name}: {other}")),
        }
    }
    lines
}

/// Les seuls avis servis : le tour a échoué, s'est arrêté, ou une limite d'usage le retient. Leur texte
/// ne part jamais : il peut citer un compte, un chemin ou l'installation de cette machine. Tout autre
/// avis, présent ou futur (skills, règles, serveurs, moteurs, mémoire…), reste sur l'hôte.
fn shared_notice(kind: &str, text: &str) -> Option<&'static str> {
    let text = text.trim();
    match kind {
        "turn.failed" if user_stop_error(text) || text == SCHEDULED_TIME_LIMIT_ERROR => Some("turn.stopped"),
        "turn.failed" | "task.failed" => Some("turn.failed"),
        "turn.interrupted" => Some("turn.stopped"),
        // `rate limit <fenêtre>: allowed_warning` ne retient rien : seul un refus compte.
        "engine.claude.rate_limit" if text.ends_with(": rejected") => Some("limit.reached"),
        "task.quota_wait" => Some("limit.reached"),
        kind if kind.starts_with("engine.") && kind.ends_with(".quota_fallback") => Some("limit.reached"),
        _ => None,
    }
}

/// Les lignes servies d'un fil : messages, outils appelés et fins de tour anormales
/// ([`shared_notice`]). Ni raisonnement, ni sortie d'outil, ni secret reconnu ici ou déjà dans `known`.
pub(super) fn lines_of(entries: &[Entry], known: &mut Vec<String>) -> Vec<Line> {
    let mut events: Vec<Event> = Vec::new();
    let mut turn = 0;
    let push = |events: &mut Vec<Event>, turn: u32, kind: &str, text: Option<String>| {
        let turn = (turn > 0).then_some(turn);
        events.push(Event { seq: 0, kind: kind.into(), turn, request_id: None, revision: None, text });
    };
    for entry in entries {
        let own = entry.turn.and_then(|t| u32::try_from(t).ok()).filter(|t| *t > 0);
        if let Some(next) = own.filter(|t| *t > turn) {
            turn = next;
            push(&mut events, turn, "turn.started", None);
        }
        for block in &entry.content {
            match (block, entry.role) {
                (Block::Text { text } | Block::Plan { text }, role) if !text.trim().is_empty() => {
                    let kind = if role == Role::User { "message.user" } else { "message" };
                    push(&mut events, own.unwrap_or(turn), kind, Some(text.clone()));
                }
                (Block::ToolUse { name, .. }, _) => push(&mut events, own.unwrap_or(turn), "tool", Some(name.clone())),
                (Block::Notice { kind, text }, _) => {
                    // Un moteur peut répéter la même limite : une seule ligne de suite suffit.
                    if let Some(kind) = shared_notice(kind, text).filter(|kind| events.last().is_none_or(|e| e.kind != *kind)) {
                        push(&mut events, own.unwrap_or(turn), kind, None);
                    }
                }
                _ => {}
            }
        }
    }
    // Le fil entier se masque d'un coup, avant toute coupe : un secret nommé une fois quitte aussi les
    // messages où rien ne le signale. La marque suit le texte masqué : un secret reconnu après coup change
    // une ligne déjà servie, donc l'époque, et l'appareil remplace ce qu'il avait lu.
    let texts: Vec<&str> = events.iter().map(|e| e.text.as_deref().unwrap_or_default()).collect();
    let masked = mask_known(&texts, HIDDEN, known);
    let line = |(n, (mut event, (text, _))): (usize, (Event, (String, usize)))| {
        let mark = fingerprint(&format!("{n}\n{}\n{}\n{text}", event.turn.unwrap_or(0), event.kind))[..32].to_owned();
        event.text = event.text.map(|_| text);
        Line { mark, event }
    };
    events.into_iter().zip(masked).enumerate().map(line).collect()
}

impl Source for HarnessSource {
    fn offer(&self) -> Result<BTreeSet<Operation>, Unserved> {
        guard(&self.feed).offer.clone()
    }

    fn board(&self) -> Result<Board, Unserved> {
        let (done, refreshed) = mpsc::channel();
        if self.jobs.unbounded_send(Job::Refresh(done)).is_ok() {
            let _ = refreshed.recv_timeout(REFRESH);
        }
        let feed = guard(&self.feed).clone();
        let offered = feed.offer?;
        let mut asked = Vec::new();
        // Sans le droit de lire les demandes, leur contenu n'est pas demandé au daemon.
        for card in feed.cards.iter().filter(|_| offered.contains(&Operation::DiffRead)) {
            let key = self.card_key(feed.generation, &card.id);
            let detail = self.detail(&key, card);
            asked.push(Asked {
                card: key,
                session: card.task_id.clone(),
                turn: u32::try_from(card.turn).unwrap_or(0),
                effect: card.name.clone(),
                summary: detail.summary.clone(),
                detail: detail.lines.clone(),
                incomplete: detail.incomplete,
                deny_only: detail.masked || approved_here_only(card),
            });
        }
        let until = Instant::now() + LEARN;
        let threads = feed.threads.into_iter().map(|t| Thread { title: self.title(&t, until), ..t }).collect();
        Ok(Board { projects: feed.projects, threads, asked, closed: guard(&self.closed).clone() })
    }

    fn lines(&self, session: &str) -> Result<Vec<Line>, Unserved> {
        let (generation, bash, mark) = {
            let feed = guard(&self.feed);
            (feed.generation, feed.bash, feed.marks.get(session).copied().unwrap_or_default())
        };
        if let Some((_, _, lines)) = guard(&self.threads).get(session).filter(|(g, m, _)| (*g, *m) == (generation, mark)) {
            return Ok(lines.clone());
        }
        let client = self.client()?;
        let read = if bash { client.bash_transcript(session) } else { client.transcript(TaskCall::new(session)) };
        let entries = wait(read, READ).and_then(Result::ok).ok_or(Unserved::NotReady)?;
        let mut known = self.known(session);
        let lines = lines_of(&entries, &mut known);
        guard(&self.known).insert(session.to_owned(), known);
        let mut threads = guard(&self.threads);
        if threads.len() >= CACHED && !threads.contains_key(session) {
            threads.clear();
        }
        threads.insert(session.to_owned(), (generation, mark, lines.clone()));
        Ok(lines)
    }

    fn decide(&self, order: &Order) -> Effect {
        let gone = |code| Effect::Refused(Refusal::new(code));
        let Some((generation, card)) = self.card_of(&order.card) else { return gone(Code::RequestExpired) };
        let taken = Arc::new(AtomicBool::new(false));
        let (reply, answered) = mpsc::channel();
        let decision = match order.decision {
            Decision::Allow => AnswerDecision::Allow,
            Decision::Deny => AnswerDecision::Deny,
        };
        let key = decision_key(order);
        self.note_decision(&key, None);
        let job = Job::Decide { generation, card: card.into(), decision, key: key.clone(), taken: taken.clone(), reply };
        if self.jobs.unbounded_send(job).is_err() {
            guard(&self.deciding).remove(&key);
            return gone(Code::HostOffline);
        }
        let patience = *guard(&self.patience);
        let answer = answered.recv_timeout(patience);
        // L'interface n'a pas pris la décision à temps : personne d'autre ne la prendra.
        let dropped = answer.is_err() && !taken.swap(true, Ordering::SeqCst);
        if dropped || answer.is_ok_and(|a| a != DeviceAnswer::Uncertain) {
            guard(&self.deciding).remove(&key);
        }
        match answer {
            Ok(DeviceAnswer::Applied) => Effect::Applied,
            Ok(DeviceAnswer::Taken(given)) => Effect::Refused(Refusal {
                resolution: given.map(|decision| Resolution {
                    decision: decision_of(decision),
                    revision: order.revision,
                    at_ms: crate::now_ms(),
                    by: ResolvedBy::Host,
                }),
                ..Refusal::new(Code::RequestResolved)
            }),
            Ok(DeviceAnswer::Gone) => gone(Code::RequestExpired),
            Ok(DeviceAnswer::HereOnly) => gone(Code::DecideOnHost),
            Ok(DeviceAnswer::Refused) => gone(Code::HostRefused),
            Err(_) if dropped => gone(Code::HostOffline),
            Ok(DeviceAnswer::Uncertain) | Err(_) => Effect::Uncertain,
        }
    }

    fn send(&self, post: &Post, text: &str) -> Effect {
        let refused = |code| Effect::Refused(Refusal::new(code));
        let taken = Arc::new(AtomicBool::new(false));
        let (reply, answered) = mpsc::channel();
        let key = message_key(post);
        let message = DeviceMessage {
            task_id: post.session.clone(),
            text: text.to_owned(),
            after: post.turn,
            key: key.clone(),
            origin: author(post),
        };
        let generation = guard(&self.feed).generation;
        guard(&self.sending).insert(key.clone());
        let job = Job::Send { generation, message, taken: taken.clone(), reply };
        if self.jobs.unbounded_send(job).is_err() {
            guard(&self.sending).remove(&key);
            return refused(Code::HostOffline);
        }
        let patience = *guard(&self.patience);
        match answered.recv_timeout(patience) {
            Ok(DeviceSend::Taken) => Effect::Applied,
            Ok(DeviceSend::Moved) => refused(Code::TurnChanged),
            Ok(DeviceSend::Busy) => refused(Code::AgentBusy),
            Ok(DeviceSend::Gone) => refused(Code::NotFound),
            Ok(DeviceSend::Away) => refused(Code::HostOffline),
            Ok(DeviceSend::Refused) => refused(Code::HostRefused),
            Ok(DeviceSend::Uncertain) => Effect::Uncertain,
            // L'interface n'a pas pris le message à temps : elle ne l'enverra plus.
            Err(_) if !taken.swap(true, Ordering::SeqCst) => {
                guard(&self.sending).remove(&key);
                refused(Code::HostOffline)
            }
            Err(_) => Effect::Uncertain,
        }
    }

    fn evidence(&self, act: &Act) -> Option<bool> {
        match act {
            Act::Decision(order) => self.decided(order),
            Act::Message(post) => self.sent(post),
        }
    }
}

impl HarnessSource {
    /// Note où en est une décision. Celles sans réponse sûre ne cèdent jamais leur place.
    fn note_decision(&self, key: &str, known: Option<bool>) {
        let mut deciding = guard(&self.deciding);
        if deciding.len() >= CLOSED {
            deciding.retain(|_, known| known.is_none());
        }
        deciding.insert(key.to_owned(), known);
    }

    /// Le daemon garde la clé d'un message aussi longtemps que sa session. S'il ne la connaît pas, rien
    /// n'a été pris ; s'il ne connaît pas la session, ou ne sait pas répondre, rien n'est prouvé.
    fn sent(&self, post: &Post) -> Option<bool> {
        guard(&self.feed).offer.as_ref().ok()?;
        let key = message_key(post);
        // Le premier envoi attend encore sa réponse : il peut toujours être pris.
        if guard(&self.sending).contains(&key) {
            return None;
        }
        wait(self.client().ok()?.send_admitted(&post.session, &key), READ)?.ok()
    }

    /// Une réponse tardive du daemon prime. Sinon, le journal du Kernel nomme la carte de chaque
    /// décision. Bash ne l'écrit pas : seule une carte encore ouverte y prouve que rien n'a été pris, et
    /// seulement si aucune réponse de cet appareil n'a pu partir.
    fn decided(&self, order: &Order) -> Option<bool> {
        let tried = guard(&self.deciding).get(&decision_key(order)).copied();
        if let Some(Some(applied)) = tried {
            return Some(applied);
        }
        let feed = guard(&self.feed).clone();
        feed.offer.ok()?;
        if tried.is_none()
            && let Some((generation, card)) = self.card_of(&order.card)
            && generation == feed.generation
            && feed.cards.iter().any(|c| c.id == card)
        {
            return Some(false);
        }
        if feed.bash {
            return None;
        }
        let card = order.card.rsplit_once(':')?.1;
        let call = JournalCall {
            limit: 200,
            kinds: Some(vec!["permission.decided".into()]),
            task_id: Some(order.session.clone()),
            ..JournalCall::default()
        };
        let events = wait(self.client().ok()?.journal(call), READ)?.ok()?;
        // Un numéro de carte peut resservir après un redémarrage du daemon : l'heure les départage.
        let decided = events.iter().find(|e| e.ts_ms >= order.at_ms - 5_000 && e.payload.get("cardId").is_some_and(|c| c == card))?;
        let allowed = decided.payload.get("decision")?.get("decision")? == "allow";
        Some(allowed == (order.decision == Decision::Allow))
    }
}

/// Exécute une demande du transport sur le fil de l'interface.
pub(super) fn run(job: Job, source: &Arc<HarnessSource>, host_id: &str, store: &mut AgentsStore, cx: &mut Context<AgentsStore>) {
    match job {
        Job::Refresh(done) => {
            let client = crate::harness::current_harness_client(cx);
            source.update(host_id, client, store);
            let _ = done.send(());
        }
        Job::Decide { generation, card, decision, key, taken, reply } => {
            // Le transport a cessé d'attendre : la réponse a été donnée pour nulle, elle le reste.
            if taken.swap(true, Ordering::SeqCst) {
                return;
            }
            let about = store.cards.get(&card).map(|c| c.summary.clone()).unwrap_or_default();
            let answer = store.answer_from_device(generation, &card, decision, cx);
            let source = source.clone();
            cx.spawn(async move |_, cx| {
                let answer = answer.await;
                if answer != DeviceAnswer::Uncertain {
                    source.note_decision(&key, Some(answer == DeviceAnswer::Applied));
                }
                let _ = reply.send(answer);
                // La carte disparaît ici sans clic : dire qui l'a tranchée, et comment.
                if answer == DeviceAnswer::Applied {
                    let text = match decision {
                        AnswerDecision::Allow => tr_format!("Approved once from a paired device: {about}", "Approuvé une fois depuis un appareil associé : {about}"),
                        AnswerDecision::Deny => tr_format!("Denied from a paired device: {about}", "Refusé depuis un appareil associé : {about}"),
                    };
                    cx.update(|cx| AgentsStore::toast(cx, text, Tone::Info));
                }
            })
            .detach();
        }
        Job::Send { generation, message, taken, reply } => {
            if taken.swap(true, Ordering::SeqCst) {
                return;
            }
            let (source, key, title) = (source.clone(), message.key.clone(), store.title_of(&message.task_id));
            let sent = store.send_from_device(generation, message, cx);
            cx.spawn(async move |_, cx| {
                let outcome = sent.await;
                guard(&source.sending).remove(&key);
                let _ = reply.send(outcome);
                // Un tour commence ici sans geste sur ce poste : dire d'où il vient.
                if outcome == DeviceSend::Taken {
                    let text = tr_format!("Message received from a paired device: {title}", "Message reçu d'un appareil associé : {title}");
                    cx.update(|cx| AgentsStore::toast(cx, text, Tone::Info));
                }
            })
            .detach();
        }
    }
}
