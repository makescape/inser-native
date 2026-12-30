//! Le fil (`thread/Timeline.tsx`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié. Rendu de
//! chat/MessagesTimeline.tsx (défilement, espacement des lignes, pied de liste avec les
//! approbations, état vide), chat/TimelineOverlays.tsx (ScrollToEndButton).
//!
//! Les lignes planifiées par `plan_timeline`, collé en bas pendant le flux tant qu'on y est
//! (`FollowMode::Tail` de la liste GPUI : seules les lignes visibles sont montées) ; « Défiler
//! jusqu'à la fin » quand on remonte. Le compositeur occupe sa propre zone sous la liste.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Element, ElementId, Entity, FocusHandle, FollowMode, GlobalElementId,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, ListAlignment, ListOffset, ListState, ParentElement, Pixels, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, container_query, div, list, point, px,
};
use inser_agents::compose::references::sent::SentQuotes;
use inser_agents::derive::cards_of;
use inser_agents::harness::{Card, DeltaKind, QuestionRequest, RequestKind as CardKind, TaskState};
use inser_agents::review::tabs::{ReviewTabs, ReviewTabsEvent};
use inser_agents::store::{AgentsEvent, AgentsStore, CutReply, DecisionMessages, Echo, EntryReveal};
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_agents::thread::find::find_blocks;
use inser_agents::thread::nav::{JumpPosition, JumpTarget, ThreadNav, ThreadNavEvent, destination};
use inser_agents::thread::lineage::{Link, kept_row, with_origins};
use inser_agents::thread::rows::{DisplayRow, PlanOptions, Row, UserRow, build_rows, fold_owners, mark_guides, plan_timeline};
use inser_agents::thread::turn_edits::merge_turn_edits;
use inser_core::i18n::tr;
use inser_ui::primitives::Lucide;
use inser_ui::typography;

use super::changes_card::changes_card_view;
use super::parts::{BtnKind, th_button};
use super::pending_approval::PendingApproval;
use super::rows_view::memory_note::{NotesChanged, PROPOSED, ThreadNotes};
use super::rows_view::{FindEnv, RowEnv, assistant_message, reveal_status, revealed_row, row_content, task_error, thinking_row, waiting_row};
use crate::theme::{CONTENT_MAX_REM, ThreadTheme, ThreadTypography as _};
use crate::widgets::chat_markdown::FindMark;

/// La place de la barre de recherche en tête du fil (`pt-14`) : une occurrence n'est jamais montrée dessous.
pub const FIND_BAR_PX: f32 = 56.0;
/// Marge sous une occurrence, au-dessus du compositeur (`TARGET_INSET_PX`).
pub const TARGET_INSET_PX: f32 = 16.0;

/// Un élément de la liste du fil.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// En-tête de liste (16 px).
    Header,
    /// Une ligne ; `turn` : le rang de son tour (un message de l'utilisateur ouvre le suivant).
    Row { row: DisplayRow, turn: usize },
    /// La réponse en flux.
    Delta(String),
    /// La réflexion en cours (aperçu du delta de raisonnement).
    Thinking(Option<String>),
    /// L'agent attend ses sous-agents (combien travaillent).
    Waiting(usize),
    /// L'échec de la tâche.
    Failed(String),
    /// Une demande d'approbation (la sienne, ou celle d'un travailleur : `from`).
    Approval { card: Card, from: Option<String> },
    /// Une précision à donner au moteur. La réponse ne vaut jamais autorisation.
    Question { request: QuestionRequest, from: Option<String> },
    /// La proposition de plan de la session et sa décision (US02), hors des autorisations.
    Plan(plan_card::PlanView),
    /// La révision de mission proposée au coordinateur (DEV-INS-8, AC-5.3).
    Mission(Box<mission_card::MissionCardView>),
    /// La carte des changements (`done`, `turning`, `asking`).
    Changes { done: bool, turning: bool, asking: bool },
    /// Pied : 16 px plus la hauteur du compositeur.
    Footer,
}

/// Les entrées du fil, telles que la vue les montre (pures, testables).
pub struct TimelineInput<'a> {
    pub rows: &'a [Row],
    pub turning: bool,
    pub expanded: &'a HashSet<String>,
    pub delta: Option<(DeltaKind, &'a str)>,
    pub approvals: Vec<(Card, Option<String>)>,
    /// La session elle-même attend une carte, y compris celle de confiance hors du fil.
    pub cards_pending: bool,
    pub error: Option<&'a str>,
}

/// Les éléments du fil.
pub fn timeline_items(input: &TimelineInput) -> Vec<Item> {
    items_with_questions(input, Vec::new())
}

fn items_with_questions(input: &TimelineInput, questions: Vec<(QuestionRequest, Option<String>)>) -> Vec<Item> {
    let waiting = input.cards_pending
        || input.approvals.iter().any(|(_, from)| from.is_none())
        || questions.iter().any(|(_, from)| from.is_none());
    let (mut items, live_work) = history_items(input.rows, input.turning, input.expanded, waiting);
    append_tail(&mut items, input, questions, waiting, live_work);
    items
}

/// Ce que les lignes montrent déjà du travail en cours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LiveWork {
    #[default]
    None,
    /// Une étape en cours : sa ligne tient lieu de « Réflexion ».
    Step,
    /// Seulement des sous-agents au travail.
    Agents(usize),
}

fn history_items(rows: &[Row], turning: bool, expanded: &HashSet<String>, waiting: bool) -> (Vec<Item>, LiveWork) {
    let plan = plan_timeline(rows, &PlanOptions { turning, started_at: None, expanded: expanded.clone() });
    let running = |row: &DisplayRow| match row {
        DisplayRow::Agents(a) => a.agents.iter().filter(|a| a.status == inser_agents::thread::agents::AgentStatus::Run).count(),
        _ => 0,
    };
    let live_work = match plan.iter().map(running).sum() {
        _ if plan.iter().any(|r| matches!(r, DisplayRow::Work { live: true, .. })) => LiveWork::Step,
        0 => LiveWork::None,
        agents => LiveWork::Agents(agents),
    };
    let mut items = Vec::with_capacity(plan.len() + 5);
    items.push(Item::Header);
    let mut turn: Option<usize> = None;
    for row in plan {
        // Le tour reste déplié, mais il attend une décision de l’utilisateur.
        if waiting && matches!(row, DisplayRow::Working { .. }) {
            continue;
        }
        if matches!(row, DisplayRow::User { .. }) || turn.is_none() {
            turn = Some(turn.map_or(0, |t| t + 1));
        }
        items.push(Item::Row { row, turn: turn.unwrap_or(0) });
    }
    (items, live_work)
}

fn append_tail(
    items: &mut Vec<Item>,
    input: &TimelineInput,
    questions: Vec<(QuestionRequest, Option<String>)>,
    waiting: bool,
    live_work: LiveWork,
) {
    let text_delta = matches!(input.delta, Some((DeltaKind::Text, _)));
    if let Some((DeltaKind::Text, text)) = input.delta
        && !text.is_empty()
    {
        items.push(Item::Delta(text.to_string()));
    }
    if input.turning && !waiting && !text_delta && live_work != LiveWork::Step {
        let preview = match input.delta {
            Some((DeltaKind::Reasoning, text)) => Some(text.to_string()),
            _ => None,
        };
        items.push(match live_work {
            LiveWork::Agents(count) if preview.is_none() => Item::Waiting(count),
            _ => Item::Thinking(preview),
        });
    }
    if let Some(error) = input.error {
        items.push(Item::Failed(error.to_string()));
    }
    let decisions = items.len();
    for (card, from) in &input.approvals {
        items.push(Item::Approval { card: card.clone(), from: from.clone() });
    }
    for (request, from) in questions {
        items.push(Item::Question { request, from });
    }
    // AC-3.5 : les demandes de la session précèdent celles des travailleurs, quel que soit leur type.
    items[decisions..].sort_by_key(|item| matches!(item, Item::Approval { from: Some(_), .. } | Item::Question { from: Some(_), .. }));
    items.push(Item::Changes { done: !input.rows.is_empty(), turning: input.turning, asking: waiting });
    items.push(Item::Footer);
}

/// La proposition de plan suit les demandes et précède la carte des changements.
fn with_plan(items: &mut Vec<Item>, plan: Option<plan_card::PlanView>) {
    let Some(plan) = plan else { return };
    let at = items.iter().rposition(|item| matches!(item, Item::Changes { .. })).unwrap_or(items.len());
    items.insert(at, Item::Plan(plan));
}

/// Les entrées du fil avec la réponse coupée (`AgentsStore::cut`) insérée après `after_seq` ;
/// elle ne passe jamais au transcript (son `seq` d'affichage ne peut croiser aucun vrai).
pub fn with_cut_reply(entries: &[inser_agents::harness::Entry], cut: &inser_agents::store::CutReply) -> Vec<inser_agents::harness::Entry> {
    use inser_agents::harness::{Block, Entry, Role};
    let at = entries.iter().position(|e| e.seq > cut.after_seq).unwrap_or(entries.len());
    let mut out = entries.to_vec();
    let reply = Entry {
        v: 1,
        seq: i64::MAX - cut.after_seq.max(0),
        ts_ms: cut.ts,
        turn: entries.get(at.saturating_sub(1)).and_then(|e| e.turn),
        role: Role::Assistant,
        message: None,
        content: vec![Block::text(cut.text.clone())],
        origin: None,
    };
    out.insert(at, reply);
    out
}

/// La plus petite plage à remplacer pour passer de `old` à `new` : (début, fin dans `old`, nombre dans `new`).
pub fn splice_range<T: PartialEq>(old: &[T], new: &[T]) -> Option<(usize, usize, usize)> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old.iter().rev().zip(new.iter().rev()).take(max_suffix).take_while(|(a, b)| a == b).count();
    Some((prefix, old.len() - suffix, new.len() - suffix - prefix))
}

fn last_user(items: &[Item]) -> Option<&str> {
    items.iter().rev().find_map(|item| match item {
        Item::Row { row: DisplayRow::User { row, .. }, .. } => Some(row.id.as_str()),
        _ => None,
    })
}

fn row_index(items: &[Item], id: &str) -> Option<usize> {
    items.iter().rposition(|it| matches!(it, Item::Row { row, .. } if row.id() == id))
}

/// Le delta n'a pas encore d'identifiant. Dans le même tour, il peut avoir grandi
/// ou avoir été remplacé par la réponse définitive pendant le transfert.
fn delta_target(items: &[Item], start: usize, prefix: &str) -> Option<usize> {
    let (ix, reply) = items.iter().enumerate().skip(start)
        .take_while(|(_, it)| !matches!(it, Item::Row { row: DisplayRow::User { .. }, .. }))
        .filter(|(_, it)| matches!(it, Item::Delta(_) | Item::Row { row: DisplayRow::Assistant { .. }, .. }))
        .last()?;
    match reply {
        Item::Delta(text) if text.starts_with(prefix) => Some(ix),
        Item::Row { row: DisplayRow::Assistant { row, .. }, .. }
            if !row.progress && row.text.starts_with(prefix) => Some(ix),
        _ => None,
    }
}

/// La réponse et le repli du tour peuvent arriver dans deux notifications distinctes.
fn reply_anchor(old: &[Item], next: &[Item], top: ListOffset) -> Option<ListOffset> {
    let item_ix = match old.get(top.item_ix)? {
        Item::Delta(text) => {
            let start = match last_user(&old[..top.item_ix]) {
                Some(id) => row_index(next, id)? + 1,
                None => 0,
            };
            let ix = delta_target(next, start, text)?;
            if let Item::Row { row: DisplayRow::Assistant { row: reply, .. }, .. } = &next[ix]
                && old.iter().any(|item| matches!(item, Item::Row { row: DisplayRow::Assistant { row, .. }, .. } if row.id == reply.id))
            {
                return None;
            }
            ix
        }
        Item::Row { row: DisplayRow::Assistant { row: current, .. }, .. } => next.iter().position(|item| {
            matches!(item, Item::Row { row: DisplayRow::Assistant { row, .. }, .. } if row == current)
        })?,
        _ => return None,
    };
    Some(ListOffset { item_ix, ..top })
}

/// Les mêmes indices pour le modèle et la liste virtualisée. Un delta ne parcourt que les
/// éléments situés après les lignes de l'historique.
fn reconcile(items: &mut Vec<Item>, offset: usize, mut next: Vec<Item>, list: &ListState) {
    let Some((start, end, count)) = splice_range(&items[offset..], &next) else { return };
    let range = offset + start..offset + end;
    let same_delta = matches!((&items[range.clone()], &next[start..start + count]), ([Item::Delta(_)], [Item::Delta(_)]));
    let anchor = if offset == 0 && !list.is_following_tail() {
        let top = list.logical_scroll_top();
        if range.contains(&top.item_ix) { reply_anchor(items, &next, top) } else { None }
    } else {
        None
    };
    items.splice(range.clone(), next.drain(start..start + count));
    if same_delta {
        // Remplacer la ligne remettrait à zéro le décalage d'une lecture en plein message.
        list.remeasure_items(range);
    } else {
        list.splice(range, count);
        if let Some(top) = anchor {
            list.scroll_to(top);
        }
    }
}

/// Les rangs (dans la liste) des messages de l'utilisateur.
pub fn user_items(items: &[Item]) -> Vec<usize> {
    items.iter().enumerate().filter(|(_, it)| matches!(it, Item::Row { row: DisplayRow::User { .. }, .. })).map(|(i, _)| i).collect()
}

/// Où l'on est pour un saut : collé au bout, avant le premier tour, ou dans un tour.
pub fn jump_position(users: &[usize], following: bool, top_item: usize, top_offset_zero: bool) -> JumpPosition {
    if following {
        return JumpPosition::Bottom;
    }
    let k = users.iter().rposition(|u| *u <= top_item);
    match k {
        None => JumpPosition::Before,
        Some(k) => JumpPosition::Turn { index: k, at_top: users[k] == top_item && top_offset_zero },
    }
}

/// Le transcript est immuable entre deux ajouts ou réécritures. Les deltas, les demandes
/// et les changements d'une autre session laissent ses lignes et les résultats de Ctrl+F intacts.
#[derive(Default)]
struct History {
    version: Option<(u64, i64, usize, bool)>,
    echo: Option<Echo>,
    cut: Option<CutReply>,
    reverts: Option<BTreeMap<i64, String>>,
    /// Les sessions d'où vient celle-ci, et l'état de leurs messages gardés.
    origins: Vec<Link>,
    /// La preuve peut arriver après le transcript, sans changement de son nombre de lignes.
    decisions: BTreeMap<String, DecisionMessages>,
    quotes: BTreeMap<String, SentQuotes>,
    language: Option<inser_core::i18n::Language>,
    /// Les lignes de cette session.
    own: Rc<Vec<Row>>,
    /// Les mêmes, après les messages gardés de ses origines.
    rows: Rc<Vec<Row>>,
    expanded: Rc<HashSet<String>>,
    waiting: bool,
    live_work: LiveWork,
    item_count: usize,
}

impl History {
    /// `None` si la liste GPUI garde ses lignes et n'a qu'à rapprocher la fin du fil.
    fn sync(
        &mut self,
        store: &AgentsStore,
        id: &str,
        turning: bool,
        waiting: bool,
        expanded: &Rc<HashSet<String>>,
    ) -> Option<Vec<Item>> {
        let entries = store.logs.get(id).map(|l| l.entries.as_slice()).unwrap_or_default();
        let version = (store.epoch, store.transcript_revision(id), entries.len(), turning);
        let echo = store.echoes.get(id);
        let cut = store.cut.get(id);
        let reverts = store.engine_reverts.get(id);
        let origins = store.origins(id);
        let decisions: BTreeMap<_, _> = std::iter::once(id)
            .chain(origins.iter().map(|link| link.origin.fork.other.as_str()))
            .filter_map(|task| Some((task.to_owned(), inser_agents::search::decisions_in(store, task)?.clone())))
            .collect();
        let quotes: BTreeMap<_, _> = std::iter::once(id)
            .chain(origins.iter().map(|link| link.origin.fork.other.as_str()))
            .filter_map(|task| Some((task.to_owned(), store.sent_quotes(task)?.clone())))
            .collect();
        let language = (!decisions.is_empty() || !quotes.is_empty()).then(inser_core::i18n::current);
        if self.version != Some(version)
            || self.echo.as_ref() != echo
            || self.cut.as_ref() != cut
            || self.reverts.as_ref() != reverts
            || self.origins != origins
            || self.decisions != decisions
            || self.quotes != quotes
            || self.language != language
        {
            let with_cut;
            let entries = if let Some(cut) = cut {
                with_cut = with_cut_reply(entries, cut);
                &with_cut[..]
            } else {
                entries
            };
            let mut rows = build_rows(entries, turning);
            mark_guides(&mut rows, entries);
            if let Some(reverts) = reverts {
                inser_agents::thread::rows::mark_reverted_switches(&mut rows, reverts);
            }
            if let Some(echo) = echo {
                rows.push(Row::User(UserRow { id: format!("echo:{}", echo.id), ts: echo.ts, text: echo.text.clone(), quoted: None, origin: None }));
            }
            let mut rows = merge_turn_edits(rows);
            // Seules les lignes montrées et cherchées changent. Les actions retrouvent
            // le tour par sa séquence et rendent toujours le vrai texte du journal.
            if let Some(messages) = decisions.get(id) {
                present_decisions(&mut rows, id, messages, store, false);
            }
            if let Some(proofs) = quotes.get(id) {
                present_quotes(&mut rows, id, proofs, store, false);
            }
            self.own = Rc::new(rows);
            self.rows = if origins.is_empty() {
                self.own.clone()
            } else {
                let mut all = with_origins(id, (*self.own).clone(), &origins, |source| store.entries_of(source));
                for (source, messages) in &decisions {
                    if source != id {
                        present_decisions(&mut all, source, messages, store, true);
                    }
                }
                for (source, proofs) in &quotes {
                    if source != id {
                        present_quotes(&mut all, source, proofs, store, true);
                    }
                }
                Rc::new(all)
            };
            self.origins = origins;
            self.decisions = decisions;
            self.quotes = quotes;
            self.language = language;
            self.version = Some(version);
            self.echo = echo.cloned();
            self.cut = cut.cloned();
            self.reverts = reverts.cloned();
        } else if self.waiting == waiting && Rc::ptr_eq(&self.expanded, expanded) {
            return None;
        }
        let (items, live_work) = history_items(&self.rows, turning, expanded, waiting);
        self.expanded = expanded.clone();
        self.waiting = waiting;
        self.live_work = live_work;
        self.item_count = items.len();
        Some(items)
    }
}

fn present_quotes(rows: &mut [Row], source: &str, proofs: &SentQuotes, store: &AgentsStore, kept: bool) {
    let mut entries = HashMap::new();
    for e in store.entries_of(source) {
        entries.entry(e.seq).and_modify(|seen| *seen = None).or_insert(Some(e));
    }
    for row in rows {
        let Row::User(user) = row else { continue };
        let id = match kept_row(&user.id) {
            Some(origin) if kept && origin.source == source => origin.row,
            None if !kept => &user.id,
            _ => continue,
        };
        if let Some(key) = id.strip_prefix("echo:").filter(|_| !kept) {
            user.quoted = proofs.echo(key, &user.text);
        } else if let Some(Some(e)) = id.strip_suffix(":0").and_then(|n| n.parse().ok()).and_then(|seq: i64| entries.get(&seq))
            && e.content.first().and_then(|b| b.message_text()) == Some(user.text.as_str())
        {
            user.quoted = proofs.entry(e);
        }
    }
}

fn present_decisions(rows: &mut [Row], source: &str, messages: &DecisionMessages, store: &AgentsStore, kept: bool) {
    let entries = store.entries_of(source);
    let mut labels: HashMap<_, _> = entries.iter().filter_map(|e| Some((e.seq, (e, messages.display(source, e)?)))).collect();
    // Deux entrées avec le même numéro ne permettent pas d'identifier la ligne.
    for entry in entries {
        if labels.get(&entry.seq).is_some_and(|(first, _)| !std::ptr::eq(*first, entry)) {
            labels.remove(&entry.seq);
        }
    }
    for row in rows {
        let Row::User(user) = row else { continue };
        let id = match kept_row(&user.id) {
            Some(origin) if kept && origin.source == source => origin.row,
            None if !kept => &user.id,
            _ => continue,
        };
        if let Some((_, label)) = id.strip_suffix(":0").and_then(|n| n.parse().ok()).and_then(|seq: i64| labels.get(&seq)) {
            user.text.clone_from(label);
        }
    }
}

enum ReadingAnchor {
    Row(String),
    Delta { user: Option<String>, previous: Option<String>, prefix: String },
    Approval { task: String, id: String },
    Question { task: String, id: String },
    Index,
}

impl ReadingAnchor {
    fn at(items: &[Item], index: usize) -> Self {
        match items.get(index) {
            Some(Item::Row { row, .. }) => Self::Row(row.id().to_owned()),
            Some(Item::Delta(text)) => Self::delta(&items[..index], text),
            Some(Item::Approval { card, .. }) => Self::Approval { task: card.task_id.clone(), id: card.id.clone() },
            Some(Item::Question { request, .. }) => {
                Self::Question { task: request.task_id.clone(), id: request.id.clone() }
            }
            _ => Self::Index,
        }
    }

    fn delta(before: &[Item], prefix: &str) -> Self {
        let previous = before.iter().rev()
            .take_while(|it| !matches!(it, Item::Row { row: DisplayRow::User { .. }, .. }))
            .find_map(|it| match it {
                Item::Row { row: DisplayRow::Assistant { row, .. }, .. } => Some(row.id.clone()),
                _ => None,
            });
        Self::Delta { user: last_user(before).map(str::to_owned), previous, prefix: prefix.to_owned() }
    }

    fn resolve(self, items: &[Item], mut top: ListOffset) -> Option<ListOffset> {
        match self {
            Self::Row(id) => top.item_ix = row_index(items, &id).unwrap_or(top.item_ix),
            // Une demande résolue ne doit pas transmettre son décalage à celle qui la remplace.
            Self::Approval { task, id } => {
                top.item_ix = items.iter().position(|it| {
                    matches!(it, Item::Approval { card, .. } if card.task_id == task && card.id == id)
                })?;
            }
            Self::Question { task, id } => {
                top.item_ix = items.iter().position(|it| {
                    matches!(it, Item::Question { request, .. } if request.task_id == task && request.id == id)
                })?;
            }
            Self::Delta { user, previous, prefix } => {
                let start = match user {
                    Some(id) => row_index(items, &id)? + 1,
                    None => 0,
                };
                if let Some(ix) = delta_target(items, start, &prefix).filter(|&ix| {
                    !matches!(&items[ix], Item::Row { row: DisplayRow::Assistant { row, .. }, .. }
                        if previous.as_deref() == Some(row.id.as_str()))
                }) {
                    top.item_ix = ix;
                } else {
                    // Si le tour a été annulé, rester sur sa consigne. Le même index
                    // peut maintenant désigner une autre réponse, même de texte identique.
                    top = ListOffset { item_ix: start.checked_sub(1)?, offset_in_item: px(0.) };
                }
            }
            Self::Index => {}
        }
        (top.item_ix < items.len()).then_some(top)
    }
}

/// Les seules données de lecture qui passent d'une fenêtre à l'autre.
pub(super) struct ReadingPosition {
    top: Option<(ListOffset, ReadingAnchor)>,
    open: Rc<HashSet<String>>,
    find: Option<Rc<FindEnv>>,
}

pub struct Timeline {
    task_id: SharedString,
    store: Entity<AgentsStore>,
    list: ListState,
    items: Vec<Item>,
    open: Rc<HashSet<String>>,
    approvals: HashMap<String, Entity<PendingApproval>>,
    pub(super) decision_return: Option<FocusHandle>,
    inset: Pixels,
    pub(super) lane_inset: Pixels,
    empty: bool,
    turning: bool,
    waiting: bool,
    /// Inclut les demandes relayées qui restent accessibles au pied du fil.
    has_requests: bool,
    ticker: Option<Task<()>>,
    history: History,
    /// L'occurrence de la recherche montrée : son bloc et sa marque.
    find: Option<Rc<FindEnv>>,
    /// La recherche est ouverte : de la place en tête du fil.
    find_open: bool,
    serial: u64,
    /// La ligne rouverte, mise en évidence un instant, et son tour si on vient d'une fiche.
    revealed: Option<String>,
    revealed_turn: Option<u32>,
    reveal_timer: Option<Task<()>>,
    /// La réponse lue à voix haute, tant que le fil la suit des yeux.
    read_row: Option<String>,
    _subs: Vec<Subscription>,
}

/// Durée de la mise en évidence d'un message cité rouvert (US08).
pub const REVEAL_HIGHLIGHT: Duration = Duration::from_millis(2500);

impl Timeline {
    pub fn new(task_id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id: SharedString = task_id.into();
        let store = AgentsStore::global(cx);
        let list = ListState::new(0, ListAlignment::Top, px(800.0));
        list.set_follow_mode(FollowMode::Tail);
        let nav = ThreadNav::global(cx);
        let tabs = ReviewTabs::global(cx);
        let images = super::images::ThreadImages::global(cx);
        let documents = document::ThreadDocuments::global(cx);
        let notes = ThreadNotes::global(cx);
        let subs = vec![
            // US47 : un document ouvert ou refermé sous son message change la hauteur de la ligne.
            cx.subscribe(&documents, |this, _, e: &document::ThreadDocumentsEvent, cx| {
                let document::ThreadDocumentsEvent::Changed { task_id, message } = e else { return };
                if task_id != this.task_id.as_ref() {
                    return;
                }
                match message.as_deref().and_then(|m| row_index(&this.items, m)) {
                    Some(i) => this.list.remeasure_items(i..i + 1),
                    None => this.list.remeasure_items(0..this.items.len()),
                }
                cx.notify();
            }),
            // Une note proposée passe de sa carte à une ligne, ou s'ouvre à la rédaction.
            cx.subscribe(&notes, |this, _, _: &NotesChanged, cx| {
                let rows: Vec<usize> = this.items.iter().enumerate()
                    .filter(|(_, item)| matches!(item, Item::Row { row: DisplayRow::Notice(n), .. } if n.notice == PROPOSED))
                    .map(|(i, _)| i).collect();
                for i in &rows {
                    this.list.remeasure_items(*i..*i + 1);
                }
                if !rows.is_empty() {
                    cx.notify();
                }
            }),
            cx.subscribe(&tabs, |this, _, ReviewTabsEvent::Changed(id), cx| {
                if id == this.task_id.as_ref()
                    && let Some(i) = this.items.iter().rposition(|item| matches!(item, Item::Changes { .. }))
                {
                    this.list.remeasure_items(i..i + 1);
                    cx.notify();
                }
            }),
            cx.subscribe(&images, |this, _, read: &super::images::ImagesRead, cx| {
                if (read.task_id == this.task_id.as_ref() || kept_row(&read.row).is_some())
                    && let Some(i) = row_index(&this.items, &read.row)
                {
                    // Lu jusqu'au bout, le fil y reste quand l'image arrive.
                    let tail = this.list.is_following_tail();
                    this.list.remeasure_items(i..i + 1);
                    if tail {
                        this.list.set_follow_mode(FollowMode::Tail);
                        this.list.scroll_to_end();
                    }
                    cx.notify();
                }
            }),
            cx.observe_in(&store, window, |this, store, window, cx| {
                // Avant que refresh retire la carte, le dernier rendu indique encore si
                // son champ, un de ses boutons ou son menu détenait le clavier.
                if let Some(target) = &this.decision_return
                    && this.approvals.iter().any(|(id, view)| {
                        !store.read(cx).cards.contains_key(id) && view.read(cx).contains_focus(window, cx)
                    })
                {
                    window.focus(target, cx);
                }
                this.refresh(cx);
            }),
            // US08 : une citation rouverte vise ce fil, et lui seul.
            cx.subscribe(&store, |this, _, ev: &AgentsEvent, cx| {
                if let AgentsEvent::RevealEntry { task, .. } = ev
                    && task == this.task_id.as_ref()
                {
                    this.take_reveal(cx);
                }
            }),
            cx.subscribe(&nav, |this, _, ev: &ThreadNavEvent, cx| {
                if let ThreadNavEvent::Jump(req) = ev
                    && req.task_id == this.task_id.as_ref()
                {
                    this.jump(req.direction, cx);
                } else if let Some(item_ix) = this.items.iter().position(|item| match (ev,item) {
                    (ThreadNavEvent::Decision(id),Item::Approval { card, .. }) => id==this.task_id.as_ref() && card.task_id==*id,
                    (ThreadNavEvent::Decision(id),Item::Question { request, .. }) => id==this.task_id.as_ref() && request.task_id==*id,
                    (ThreadNavEvent::Request(k),Item::Approval { card, .. }) => k.thread==this.task_id.as_ref() && k.matches_card(card),
                    (ThreadNavEvent::Request(k),Item::Question { request, .. }) => k.thread==this.task_id.as_ref() && k.matches_question(request),
                    _=>false,
                })
                {
                    this.list.scroll_to(ListOffset { item_ix, offset_in_item: px(0.0) });
                    cx.notify();
                }
            }),
        ];
        let mut subs = subs;
        subs.push(mission_card::follow(cx));
        subs.extend(super::playback::follow(task_id.clone(), cx));
        if let Some(reading) = super::reading::reading(cx) { subs.push(cx.observe(&reading, |this, reading, cx| this.follow_reading(&reading, cx))) }
        // Le transcript, s'il n'est pas encore là.
        let id = task_id.to_string();
        store.update(cx, |s, cx| s.load_transcript(&id, false, cx)).detach();
        let mut this = Self {
            task_id,
            store,
            list,
            items: Vec::new(),
            open: Rc::new(HashSet::new()),
            approvals: HashMap::new(),
            decision_return: None,
            inset: px(0.0),
            lane_inset: px(0.0),
            empty: false,
            turning: false,
            waiting: false,
            has_requests: false,
            ticker: None,
            history: History::default(),
            find: None,
            find_open: false,
            serial: 0,
            revealed: None,
            revealed_turn: None,
            reveal_timer: None,
            read_row: None,
            _subs: subs,
        };
        this.refresh(cx);
        this
    }

    pub fn task_id(&self) -> &SharedString {
        &self.task_id
    }

    pub(super) fn position(&self) -> ReadingPosition {
        let top = (!self.list.is_following_tail()).then(|| {
            let offset = self.list.logical_scroll_top();
            let key = ReadingAnchor::at(&self.items, offset.item_ix);
            (offset, key)
        });
        ReadingPosition { top, open: self.open.clone(), find: self.find.clone() }
    }

    pub(super) fn restore(&mut self, position: ReadingPosition, cx: &mut Context<Self>) {
        self.open = position.open;
        // Le tour a pu se terminer et replier l'étape lue entre les deux fenêtres.
        if let Some((_, ReadingAnchor::Row(id))) = &position.top
            && row_index(&self.items, id).is_none()
            && let Some(fold) = fold_owners(self.rows(), self.turning).remove(id)
        {
            Rc::make_mut(&mut self.open).insert(fold);
        }
        if !self.open.is_empty() {
            self.refresh(cx);
        }
        self.find = position.find;
        if let Some(found) = &self.find {
            self.serial = found.mark.serial;
        }
        if let Some((top, key)) = position.top
            && let Some(top) = key.resolve(&self.items, top)
        {
            self.list.scroll_to(top);
        }
        cx.notify();
    }

    /// Marge basse facultative pour les intégrations externes. Le fil natif n'en a pas besoin.
    pub fn set_inset(&mut self, inset: Pixels, cx: &mut Context<Self>) {
        if self.inset != inset {
            self.inset = inset;
            if let Some(last) = self.items.len().checked_sub(1) {
                self.list.remeasure_items(last..last + 1);
            }
            cx.notify();
        }
    }

    /// Ouvre ou ferme un repli (tour, groupe, étape).
    pub fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut open = (*self.open).clone();
        if !open.remove(id) {
            open.insert(id.to_string());
        }
        self.open = Rc::new(open);
        self.refresh(cx);
    }

    /// Ouvre ces replis (recherche).
    pub fn open_all(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if ids.iter().all(|id| self.open.contains(id)) {
            return;
        }
        let mut open = (*self.open).clone();
        open.extend(ids.iter().cloned());
        self.open = Rc::new(open);
        self.refresh(cx);
    }

    /// Les lignes affichées, messages gardés d'une autre session compris (recherche :
    /// `find_blocks`).
    pub fn rows(&self) -> &[Row] {
        &self.history.rows
    }

    /// Les mêmes, partagées avec la barre de recherche.
    pub fn shown_rows(&self) -> Rc<Vec<Row>> {
        self.history.rows.clone()
    }

    /// Instantané commun au fil et à la fiche, sans recopier les réponses ni les sorties d’outils.
    /// Seulement les lignes de cette session : la fiche parle de son travail.
    pub fn shared_rows(&self) -> Rc<Vec<Row>> {
        self.history.own.clone()
    }

    pub fn turning(&self) -> bool {
        self.turning
    }

    /// La recherche s'ouvre ou se ferme : 56 px en tête du fil pour la barre ; fermée, plus de surbrillance.
    pub fn set_find_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.find_open != open {
            self.find_open = open;
            if !self.items.is_empty() {
                self.list.remeasure_items(0..1);
            }
        }
        if !open {
            self.clear_find(cx);
        }
        cx.notify();
    }

    /// Retire la surbrillance de la recherche.
    pub fn clear_find(&mut self, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            cx.notify();
        }
    }

    /// Montre une occurrence (`Timeline.showHit`) : ouvre ses replis, défile jusqu'à sa ligne,
    /// puis le bloc la surligne et la centre (sous la barre de recherche, au-dessus du compositeur).
    pub fn reveal_hit(&mut self, query: &str, key: &str, ordinal: usize, open: &[String], cx: &mut Context<Self>) {
        self.serial += 1;
        self.find = Some(Rc::new(FindEnv {
            key: key.to_string(),
            mark: FindMark { query: query.to_string().into(), ordinal, serial: self.serial },
            pending: Rc::new(Cell::new(true)),
        }));
        self.reveal_block(key, open, cx);
    }

    /// Une lecture commence, ou se suit de nouveau : sa ligne revient à l'écran. Ensuite, chaque mot
    /// demande sa place, que [`CenterReveal`] ne donne que s'il n'est pas déjà visible.
    fn follow_reading(&mut self, reading: &Entity<super::reading::Reading>, cx: &mut Context<Self>) {
        let row = reading.read(cx).followed(&self.task_id).map(str::to_owned);
        if self.read_row == row { return }
        self.read_row = row;
        if let Some(ix) = self.read_row.as_deref().and_then(|row| row_index(&self.items, row)) {
            self.list.pause_following_tail();
            let viewport = self.list.viewport_bounds();
            if self.list.bounds_for_item(ix).is_none_or(|b| b.bottom() <= viewport.top() || b.top() >= viewport.bottom()) {
                self.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.0) });
            }
        }
        cx.notify();
    }

    /// Un geste de défilement : la lecture continue sans emmener l'écran.
    fn let_go_of_reading(&self, cx: &mut App) {
        if self.read_row.is_some() && let Some(reading) = super::reading::reading(cx) { reading.update(cx, |r, cx| r.let_go(&self.task_id, cx)) }
    }

    /// Amène à l'écran le bloc d'une occurrence (clé `find_blocks`) : ouvre ses replis, puis
    /// défile jusqu'à sa ligne.
    pub fn reveal_block(&mut self, key: &str, open: &[String], cx: &mut Context<Self>) {
        self.open_all(open, cx);
        let index = self.item_of_block(key);
        if let Some(ix) = index {
            self.list.pause_following_tail();
            // Une ligne distante peut n'avoir encore aucune mesure. L'amener par
            // son indice, puis laisser CenterReveal centrer les glyphes cherchés.
            let viewport = self.list.viewport_bounds();
            if self.list.bounds_for_item(ix).is_none_or(|b| b.bottom() <= viewport.top() || b.top() >= viewport.bottom()) {
                self.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.0) });
            }
            cx.notify();
        }
    }

    /// Le rang dans la liste de la ligne qui affiche le bloc `key`.
    fn item_of_block(&self, key: &str) -> Option<usize> {
        let row_id = key.split_once(':').map(|(_, id)| id).unwrap_or(key);
        self.items.iter().position(|it| match it {
            Item::Row { row, .. } => {
                row.id() == row_id
                    || matches!(row, DisplayRow::Work { row, .. } if row.items.iter().any(|i| i.id() == row_id))
            }
            _ => false,
        })
    }

    /// Le fil est-il assez large pour ses grandes marges (conteneur ≥ 640 px) ?
    pub fn wide(&self, _: &ThreadTheme, window: &Window) -> bool {
        let width = self.list.viewport_bounds().size.width;
        let width = if width > px(0.0) { width } else { window.viewport_size().width };
        width >= px(640.0)
    }

    /// Le nombre d'occurrences de `query` dans le fil (barre de recherche).
    pub fn count_matches(&self, query: &str) -> usize {
        find_blocks(self.rows(), query, self.turning).iter().map(|b| b.count).sum()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let missions = inser_agents::review::missions::Missions::global(cx);
        let store = self.store.read(cx);
        let Some(task) = store.tasks.get(self.task_id.as_ref()) else {
            self.turning = false;
            self.waiting = false;
            self.has_requests = false;
            self.empty = false;
            self.history = History::default();
            self.set_items(0, vec![], cx);
            self.sync_ticker(cx);
            return;
        };
        let log = store.logs.get(self.task_id.as_ref());
        let cards = cards_of(store.cards.values(), &task.task_id);
        // Les demandes de ses travailleurs (lot C, AC-3.5), nommées par leur travailleur ; la
        // confiance d'un projet reste dans leur session.
        let mut worker_cards: Vec<Card> = store
            .cards
            .values()
            .filter(|c| c.kind != CardKind::Trust && store.coordinator_in(&c.task_id).as_deref() == Some(task.task_id.as_str()))
            .cloned()
            .collect();
        worker_cards.sort_by(|a, b| inser_agents::derive::natural_cmp(&a.id, &b.id));
        // Le message qui vient de partir : sa bulle et « Travaille depuis » tout de suite.
        let turning = matches!(task.state, TaskState::Starting | TaskState::Running) || store.echoes.contains_key(self.task_id.as_ref());
        let mut approvals: Vec<(Card, Option<String>)> =
            cards.iter().filter(|c| c.kind != CardKind::Trust).map(|c| (c.clone(), None)).collect();
        approvals.extend(worker_cards.into_iter().map(|c| {
            let from = store.title_of(&c.task_id);
            (c, Some(from))
        }));
        let questions: Vec<_> = store.questions.values().filter_map(|request| {
            if request.task_id == task.task_id {
                Some((request.clone(), None))
            } else if store.coordinator_in(&request.task_id).as_deref() == Some(task.task_id.as_str()) {
                Some((request.clone(), Some(store.title_of(&request.task_id))))
            } else {
                None
            }
        }).collect();
        // Une demande relayée bloque son travailleur. Le coordinateur peut continuer
        // de réfléchir et de montrer son activité tant qu'il n'attend pas sa propre réponse.
        let waiting = store.waiting(&task.task_id);
        self.has_requests = !cards.is_empty() || !approvals.is_empty() || !questions.is_empty();
        let error = (task.state == TaskState::Failed).then_some(task.error.as_deref()).flatten();
        let (offset, mut items) = match self.history.sync(store, &self.task_id, turning, waiting, &self.open) {
            Some(items) => (0, items),
            None => (self.history.item_count, Vec::new()),
        };
        let delta = log.and_then(|l| l.delta.as_ref());
        append_tail(&mut items, &TimelineInput {
            rows: self.rows(),
            turning,
            expanded: &self.open,
            delta: delta.map(|d| (d.kind, d.text.as_str())),
            approvals,
            cards_pending: !cards.is_empty(),
            error,
        }, questions, waiting, self.history.live_work);
        with_plan(&mut items, plan_card::plan_view(store, &task.task_id));
        mission_card::with_mission(&mut items, mission_card::mission_view(missions.read(cx), store, &task.task_id));
        if store.service_review().is_some() {
            items.retain(|item| !matches!(item, Item::Approval { .. } | Item::Question { .. } | Item::Plan(_) | Item::Mission(_)));
            self.has_requests = false;
        }
        self.empty = log.is_some_and(|l| l.loaded) && self.rows().is_empty() && !turning && delta.is_none() && !self.has_requests && task.error.is_none();
        self.turning = turning;
        self.waiting = waiting;
        self.set_items(offset, items, cx);
        if offset == 0 {
            self.sync_ticker(cx);
        }
        // US08 : une citation rouverte avant le montage du fil ou le chargement du transcript.
        self.take_reveal(cx);
        // DEV-INS-8 : la mission de la session, lue une fois par lien.
        mission_card::ensure_read(&self.task_id, cx);
    }

    /// US08 : prend la demande de révélation de ce fil (une seule fois, transcript chargé) ;
    /// montre le message cité ou, s'il manque, laisse le fil où il est avec une notice.
    fn take_reveal(&mut self, cx: &mut Context<Self>) {
        let id = self.task_id.to_string();
        let Some(reveal) = self.store.update(cx, |s, _| s.take_reveal(&id)) else { return };
        let (seq, parent) = match reveal {
            EntryReveal::Found(seq) => (Some(seq), None),
            EntryReveal::Missing(_) => (None, None),
            EntryReveal::Parent { turn, seq } => (seq, Some(turn)),
        };
        if !seq.is_some_and(|seq| self.reveal_entry(seq, parent, cx)) {
            let missing = if parent.is_some() {
                tr("The parent turn is no longer available.", "Le tour parent n’est plus disponible.")
            } else {
                super::references::quoted_message_missing()
            };
            toast(cx, missing, Tone::Warning, ToastOptions::default());
        }
    }

    /// Défile jusqu'au message `seq` (ouvre son repli s'il est plié) et le met en évidence un
    /// instant, avec une annonce. `false` : aucune ligne du fil ne montre ce message.
    fn reveal_entry(&mut self, seq: i64, parent: Option<u32>, cx: &mut Context<Self>) -> bool {
        let prefix = format!("{seq}:");
        let Some(row) = self
            .rows()
            .iter()
            .filter(|r| matches!(r, Row::User(_)) || parent.is_none() && matches!(r, Row::Guide(_) | Row::Assistant(_)))
            .map(Row::id)
            .find(|id| id.starts_with(&prefix))
            .map(str::to_owned)
        else {
            return false;
        };
        if let Some(fold) = fold_owners(self.rows(), self.turning).remove(&row) {
            self.open_all(&[fold], cx);
        }
        let Some(ix) = row_index(&self.items, &row) else { return false };
        self.list.pause_following_tail();
        self.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.0) });
        self.revealed = Some(row);
        self.revealed_turn = parent;
        self.reveal_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REVEAL_HIGHLIGHT).await;
            let _ = this.update(cx, |t, cx| {
                t.revealed = None;
                t.revealed_turn = None;
                cx.notify();
            });
        }));
        cx.notify();
        true
    }

    /// Une seconde de plus pour « Travaille depuis » et les durées qui défilent.
    fn sync_ticker(&mut self, cx: &mut Context<Self>) {
        let live = (self.turning && !self.waiting)
            || self.items.iter().any(|it| matches!(it, Item::Row { row: DisplayRow::Agents(a), .. } if a.agents.iter().any(|a| a.ended_at.is_none())));
        if live && self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        } else if !live {
            self.ticker = None;
        }
    }

    fn set_items(&mut self, offset: usize, items: Vec<Item>, cx: &mut Context<Self>) {
        // Les approbations gardent leur saisie tant que leur carte est là.
        let ids: HashSet<String> = items.iter().filter_map(|it| if let Item::Approval { card, .. } = it { Some(card.id.clone()) } else { None }).collect();
        self.approvals.retain(|id, _| ids.contains(id));
        reconcile(&mut self.items, offset, items, &self.list);
        cx.notify();
    }

    fn approval(&mut self, card: &Card, from: Option<&String>, window: &mut Window, cx: &mut Context<Self>) -> Entity<PendingApproval> {
        let from: Option<SharedString> = from.map(|f| f.clone().into());
        if let Some(view) = self.approvals.get(&card.id) {
            if view.read(cx).card() != card {
                let (card, from) = (card.clone(), from.clone());
                view.update(cx, |v, cx| v.set_card(card, from, cx));
            }
            return view.clone();
        }
        let view = cx.new(|cx| PendingApproval::new(card.clone(), from, window, cx));
        self.approvals.insert(card.id.clone(), view.clone());
        view
    }

    /// Saut de tour (Alt+Page préc. / suiv.) : d'un message de l'utilisateur à l'autre, puis le bout.
    fn jump(&mut self, direction: i8, cx: &mut Context<Self>) {
        let users = user_items(&self.items);
        let top = self.list.logical_scroll_top();
        let position = jump_position(&users, self.list.is_following_tail(), top.item_ix, top.offset_in_item == px(0.0));
        match destination(users.len(), position, direction) {
            JumpTarget::Stay => {}
            JumpTarget::Bottom => {
                self.list.set_follow_mode(FollowMode::Tail);
                self.list.scroll_to_end();
            }
            JumpTarget::Turn(k) => {
                self.list.pause_following_tail();
                self.list.scroll_to(ListOffset { item_ix: users[k], offset_in_item: px(0.0) });
            }
        }
        cx.notify();
    }

    fn render_item(&mut self, ix: usize, env: &RowEnv, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let th = env.th;
        let Some(item) = self.items.get(ix).cloned() else { return div().into_any_element() };
        let key = item_id(&item);
        let read = self.read_row.is_some() && matches!(&item, Item::Row { row, .. } if self.read_row.as_deref() == Some(row.id()));
        let content: AnyElement = match item {
            Item::Header => return div().h(px(16.0) + if self.find_open { px(FIND_BAR_PX) } else { px(0.0) }).into_any_element(),
            Item::Footer => return div().h(px(16.0) + self.inset).into_any_element(),
            Item::Row { row, .. } => {
                let content = row_content(&row, &super::rows_view::lineage::row_env(&row, env), window, cx);
                match self.revealed.as_deref() {
                    Some(id) if id == row.id() => revealed_row(id, content, &th),
                    _ => content,
                }
            }
            Item::Delta(text) => {
                let row = inser_agents::thread::rows::AssistantRow { id: "delta".into(), ts: inser_agents::now_ms(), text, progress: false, shown: vec![] };
                div().pb(px(8.0)).child(assistant_message(&row, false, true, env, window, cx)).into_any_element()
            }
            Item::Thinking(preview) => thinking_row(preview.as_deref(), &th),
            Item::Waiting(count) => waiting_row(count, &th),
            Item::Failed(message) => task_error(&message, &th),
            Item::Approval { card, from } => self.approval(&card, from.as_ref(), window, cx).into_any_element(),
            Item::Question { request, from } => {
                super::pending_question::question_card(&request, from, self.decision_return.clone(), window, cx)
            }
            Item::Plan(_) => plan_card::plan_card(&self.task_id, window, cx),
            Item::Mission(_) => mission_card::mission_card(&self.task_id, window, cx),
            Item::Changes { done, turning, asking } => match changes_card_view(&self.task_id, done, turning, asking, &th, cx) {
                Some(card) => card,
                None => return div().into_any_element(),
            },
        };
        let content = lane_in(&th, content).id(key).into_any_element();
        // La ligne de l'occurrence cherchée : sa demande de défilement est recentrée.
        match self.find.as_ref().filter(|f| f.pending.get() && Some(ix) == self.item_of_block(&f.key)) {
            Some(find) => CenterReveal { child: content, pending: find.pending.clone(), bottom: self.inset, list: self.list.clone() }.into_any_element(),
            None if read => CenterReveal { child: content, pending: Rc::default(), bottom: self.inset, list: self.list.clone() }.into_any_element(),
            None => content,
        }
    }
}

/// Recentre la demande de défilement d'une occurrence (`showHit`) : déjà visible entre la barre
/// de recherche et le compositeur, rien ne bouge ; sinon, la liste la place au milieu de la partie
/// visible, jamais à moins de 56 px du haut.
struct CenterReveal {
    child: AnyElement,
    pending: Rc<Cell<bool>>,
    list: ListState,
    /// La hauteur du compositeur, au pied du fil.
    bottom: Pixels,
}

impl Element for CenterReveal {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.prepaint(window, cx);
        let Some(line) = window.take_autoscroll() else { return };
        let viewport = window.content_mask().bounds;
        // Une seule fois par demande : la suite (sélection, autres défilements) reste intacte.
        self.pending.set(false);
        // Déjà visible à sa place : la demande telle quelle (la liste ne bouge pas).
        // Réémettre la demande ferait recommencer le prepaint de List dans cette image.
        // GPUI 0.3.15 conserve alors les nœuds AccessKit du premier passage et les duplique.
        if let Some(target) = center_request(line, viewport, self.bottom) {
            let distance = target.top() - viewport.top();
            let list = self.list.clone();
            window.defer(cx, move |window, _| {
                list.scroll_by(distance);
                window.refresh();
            });
        }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.paint(window, cx);
    }
}

/// La demande qui centre `line` dans `viewport` (moins `bottom` au pied et 56 px en tête), ou
/// `None` si la ligne y est déjà visible.
pub fn center_request(line: Bounds<Pixels>, viewport: Bounds<Pixels>, bottom: Pixels) -> Option<Bounds<Pixels>> {
    let top = line.top() - viewport.top();
    let visible = viewport.size.height - bottom;
    if top >= px(FIND_BAR_PX) && top + line.size.height <= visible - px(TARGET_INSET_PX) {
        return None;
    }
    let above = px(FIND_BAR_PX).max((visible - line.size.height) / 2.0);
    let start = line.top() - above;
    Some(Bounds::from_corners(point(line.left(), start), point(line.right(), start + viewport.size.height)))
}

/// Même colonne pour la liste et le bloc de saisie. Intégrer le centrage aux marges de la liste
/// garde sa largeur de mesure constante quand la carte déplace une colonne déjà à 46 rem.
pub(super) fn lane_padding(th: &ThreadTheme, width: Pixels, inset: Pixels) -> (Pixels, Pixels) {
    let gutter = if width >= px(640.0) { th.rem(3.0) } else { px(12.0) };
    let left = gutter.max((width - inset - th.rem(CONTENT_MAX_REM)) / 2.0);
    (left, left + inset)
}

/// Colonne du fil, centrée et limitée à 46 rem.
pub fn lane(th: &ThreadTheme, content: impl IntoElement) -> AnyElement {
    lane_in(th, content).into_any_element()
}

fn lane_in(th: &ThreadTheme, content: impl IntoElement) -> gpui_kit::Div {
    div().w_full().flex().flex_col().items_center().child(div().w_full().min_w_0().max_w(th.rem(CONTENT_MAX_REM)).child(content))
}

/// L'identifiant d'un élément de la liste (DEV-INS-25), stable tant que l'élément reste le même.
/// La liste ne nomme pas ses éléments : sans lui, deux lignes qui rendent un même identifiant
/// (« Modifier depuis ici » de deux messages d'un même tour : `variant-edit-<tour>`) auraient le
/// même chemin, donc le même nœud d'accessibilité, et l'un des deux serait perdu.
fn item_id(item: &Item) -> ElementId {
    let name = match item {
        Item::Header => "timeline-header".to_string(),
        Item::Row { row, .. } => format!("timeline-{}-{}", row.kind(), row.id()),
        Item::Delta(_) => "timeline-delta".to_string(),
        Item::Thinking(_) | Item::Waiting(_) => "timeline-thinking".to_string(),
        Item::Failed(_) => "timeline-failed".to_string(),
        Item::Approval { card, .. } => format!("timeline-approval-{}", card.id),
        Item::Question { request, .. } => format!("timeline-question-{}", request.id),
        Item::Plan(_) => "timeline-plan".to_string(),
        Item::Mission(_) => "timeline-mission".to_string(),
        Item::Changes { .. } => "timeline-changes".to_string(),
        Item::Footer => "timeline-footer".to_string(),
    };
    ElementId::Name(name.into())
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let inset = self.lane_inset;
        let store = self.store.read(cx);
        let review = store.service_review().map(|notice| {
            let retry = matches!(store.link, inser_agents::store::HarnessLink::Lost { .. });
            div().flex_none().flex().flex_wrap().items_center().justify_center().gap(px(8.0)).p(px(12.0))
                .child(div().id("service-review").role(gpui_kit::Role::Status).aria_label(notice.clone())
                    .th_role(typography::BODY, &th).text_color(th.muted_fg).child(notice).test_support())
                .when(retry, |d| d.child(
                    super::queue_tray::th_text_button("service-review-retry", tr("Retry", "Réessayer"), false, &th)
                        .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.connect(cx)).detach()))
                        .test_support(),
                ))
        });
        if self.empty && review.is_none() {
            let hint = tr("Send a message to start the conversation.", "Envoie un message pour démarrer la conversation.");
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .pb(self.inset)
                .pr(inset)
                .child(div().id("timeline-empty").role(gpui_kit::Role::Label).aria_label(hint).th_role(typography::BODY, &th).text_color(th.muted_fg).child(hint))
                .into_any_element();
        }
        let weak = cx.entity().downgrade();
        let env = RowEnv {
            th,
            task_id: self.task_id.clone(),
            open: self.open.clone(),
            toggle: Rc::new(move |id: &str, cx: &mut App| {
                let id = id.to_string();
                let _ = weak.update(cx, |t, cx| t.toggle(&id, cx));
            }),
            now: inser_agents::now_ms(),
            find: self.find.clone(),
        };
        let rows = list(self.list.clone(), cx.processor(move |this, ix, window, cx| this.render_item(ix, &env, window, cx)));
        // La hauteur totale reste inconnue tant qu'une partie du fil n'a pas été mesurée.
        let at_end = self.list.is_following_tail() || self.list.is_scrolled_to_end() == Some(true);
        let turning = self.turning && !self.waiting;
        let to_end = if self.has_requests { tr("View request", "Voir la demande") } else { tr("Scroll to bottom", "Défiler jusqu'à la fin") };
        let list_state = self.list.clone();
        let timeline = div()
            .id("thread-timeline")
            .relative()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .on_scroll(cx.listener(|this, _, _, cx| this.let_go_of_reading(cx)))
            .child(container_query(move |size, _, _| {
                let (left, right) = lane_padding(&th, size.width, inset);
                rows.size_full().pl(left).pr(right)
            }))
            .when(self.revealed.is_some(), |d| d.child(match self.revealed_turn {
                Some(turn) => super::rows_view::reveal_announcement(inser_core::tr_format!("Turn {turn} shown", "Tour {turn} affiché")),
                None => reveal_status(),
            }))
            .when(!at_end, |d| {
                d.child(
                    div().absolute().left_0().right(inset).bottom(self.inset + px(4.0)).flex().justify_center().py(px(6.0)).child(
                        th_button(&th, "scroll-to-end", BtnKind::Glass)
                            .aria_label(to_end)
                            .child(Icon::new(Lucide::ChevronDown).with_size(th.rem(0.875)))
                            .child(to_end)
                            .when(turning, |b| b.child(div().text_color(th.muted_fg).child(tr("· Agent working", "· L'agent travaille"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.let_go_of_reading(cx);
                                list_state.set_follow_mode(FollowMode::Tail);
                                list_state.scroll_to_end();
                                cx.notify();
                            }))
                            .test_support(),
                    ),
                )
            })
            .test_support();
        match review {
            Some(notice) => div().size_full().flex().flex_col()
                .child(div().flex_1().min_h_0().child(timeline)).child(notice).into_any_element(),
            None => timeline.into_any_element(),
        }
    }
}

pub fn init(_cx: &mut App) {}

pub mod document;
pub mod mission_card;
mod plan_card;

#[cfg(test)]
mod tests_scroll;

#[cfg(test)]
mod tests_reveal;

#[cfg(test)]
mod tests_ids;

#[cfg(test)]
mod tests_kept;

#[cfg(test)]
mod tests_decisions;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_deltas_et_les_questions_preservent_les_lignes_du_fil() {
        use inser_agents::harness::{Block, Entry, Role};

        let mut store = AgentsStore::empty();
        let entry = |seq, role, text: &str| Entry { v: 1, seq, ts_ms: seq, turn: Some(1), role, message: None, content: vec![Block::text(text)], origin: None };
        store.logs.entry("a".into()).or_default().entries.push(entry(1, Role::User, "Inspecte"));
        let mut history = History::default();
        let mut items = Vec::new();
        let list = ListState::new(0, ListAlignment::Top, px(800.0));
        let expanded = Rc::new(HashSet::new());
        let mut refresh = |history: &mut History, store: &AgentsStore, delta, waiting, turning| {
            let (offset, mut next) = match history.sync(store, "a", turning, waiting, &expanded) {
                Some(items) => (0, items),
                None => (history.item_count, Vec::new()),
            };
            let input = TimelineInput {
                rows: &history.rows, turning, expanded: &expanded, delta, approvals: vec![], cards_pending: false, error: None,
            };
            let questions = if waiting {
                vec![(QuestionRequest { id: "q".into(), task_id: "a".into(), turn: 1, questions: vec![] }, None)]
            } else {
                vec![]
            };
            append_tail(&mut next, &input, questions.clone(), waiting, history.live_work);
            reconcile(&mut items, offset, next, &list);
            assert_eq!(list.item_count(), items.len());
            assert_eq!(items, items_with_questions(&input, questions));
            offset
        };
        assert_eq!(refresh(&mut history, &store, None, false, true), 0);
        let rows = history.rows.clone();
        for text in ["A", "Aé", "Aé🧭"] {
            let offset = refresh(&mut history, &store, Some((DeltaKind::Text, text)), false, true);
            assert_eq!(offset, history.item_count);
            assert!(offset > 0 && Rc::ptr_eq(&rows, &history.rows));
        }
        assert_eq!(refresh(&mut history, &store, None, true, true), 0);
        assert!(Rc::ptr_eq(&rows, &history.rows));
        assert_eq!(refresh(&mut history, &store, Some((DeltaKind::Reasoning, "…")), false, true), 0);
        store.logs.get_mut("a").unwrap().entries.push(entry(2, Role::Assistant, "Done"));
        assert_eq!(refresh(&mut history, &store, None, false, true), 0);
        assert!(!Rc::ptr_eq(&rows, &history.rows));
        assert_eq!(refresh(&mut history, &store, None, false, false), 0);
        assert_eq!(history.rows.len(), 2);
    }

    #[test]
    fn changements_hors_du_flux_et_reconnexion_a_longueur_egale() {
        let mut store = AgentsStore::empty();
        let mut history = History::default();
        let open = Rc::new(HashSet::new());
        let sync = |history: &mut History, store: &AgentsStore| history.sync(store, "a", true, false, &open);
        assert!(sync(&mut history, &store).is_some());
        assert!(sync(&mut history, &store).is_none());
        store.echoes.insert("a".into(), Echo { id: "u".into(), text: "Bonjour".into(), ts: 1, after_seq: 0, running_seen: false, switching: false });
        assert!(sync(&mut history, &store).is_some());
        assert!(matches!(history.rows.first(), Some(Row::User(u)) if u.text == "Bonjour"));
        store.echoes.remove("a");
        store.cut.insert("a".into(), CutReply { after_seq: 0, text: "Réponse partielle".into(), ts: 2 });
        assert!(sync(&mut history, &store).is_some());
        assert!(matches!(history.rows.first(), Some(Row::Assistant(a)) if a.text == "Réponse partielle"));
        store.engine_reverts.entry("a".into()).or_default().insert(12, "moteur repris".into());
        assert!(sync(&mut history, &store).is_some());
        let rows = history.rows.clone();
        assert!(history.sync(&store, "a", true, false, &Rc::new(HashSet::from(["fold".into()]))).is_some());
        assert!(Rc::ptr_eq(&rows, &history.rows));
        store.epoch += 1;
        assert!(sync(&mut history, &store).is_some());
        assert!(!Rc::ptr_eq(&rows, &history.rows));
    }

    /// La réponse coupée se place après l'entrée qui la précédait, même quand la suite arrive.
    #[test]
    fn reponse_coupee_a_sa_place() {
        use inser_agents::harness::{Block, Entry, Role};
        let entry = |seq, role, text: &str| Entry { v: 1, seq, ts_ms: 0, turn: Some(1), role, message: None, content: vec![Block::text(text)], origin: None };
        let cut = inser_agents::store::CutReply { after_seq: 2, text: "un\ntrente".into(), ts: 0 };
        let entries = [entry(1, Role::User, "écris"), entry(2, Role::System, "x"), entry(3, Role::User, "pong ?")];
        let with = with_cut_reply(&entries, &cut);
        let texts: Vec<String> =
            with.iter().map(|e| match &e.content[0] { Block::Text { text } => text.clone(), _ => String::new() }).collect();
        assert_eq!(texts, ["écris", "x", "un\ntrente", "pong ?"]);
        assert!(with.iter().filter(|e| e.seq == with[2].seq).count() == 1, "un seq d'affichage qui ne croise aucun vrai");
    }

    #[gpui_kit::test]
    fn occurrence_recentree_un_seul_passage_par_noeud(cx: &mut gpui_kit::TestAppContext) {
        let scene = cx.add_empty_window();
        let passes = Rc::new(Cell::new(0));
        let state = ListState::new(6, ListAlignment::Top, px(10.));
        struct Probe(ListState, Rc<Cell<usize>>);
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let count = self.1.clone();
                let state = self.0.clone();
                list(self.0.clone(), move |ix, _, _| {
                    if ix != 0 {
                        return div().w_full().h(px(48.)).into_any_element();
                    }
                    let count = count.clone();
                    let child = div().id("message").role(gpui_kit::Role::Label).aria_label("MANGUE et mangue")
                        .w_full().h(px(48.)).child(gpui_kit::canvas(move |line, w, _| {
                            count.set(count.get() + 1);
                            w.request_autoscroll(line);
                        }, |_, _, _, _| {}).w_full().h(px(20.))).into_any_element();
                    CenterReveal { child, pending: Rc::new(Cell::new(true)), bottom: px(0.), list: state.clone() }.into_any_element()
                }).size_full().into_any_element()
            }
        }
        scene.draw(point(px(0.), px(0.)), gpui_kit::size(px(300.), px(160.)), |_, cx| {
            cx.new(|_| Probe(state.clone(), passes.clone())).into_any_element()
        });
        assert_eq!(passes.get(), 1, "un seul prepaint du même identifiant accessible par image");
    }

    #[test]
    fn occurrence_recentree() {
        let viewport = Bounds::new(point(px(0.0), px(100.0)), gpui_kit::size(px(400.0), px(600.0)));
        let line = |y: f32| Bounds::new(point(px(10.0), px(y)), gpui_kit::size(px(50.0), px(20.0)));
        // Visible entre la barre (56 px) et le compositeur (200 px) : rien ne bouge.
        assert_eq!(center_request(line(300.0), viewport, px(200.0)), None);
        // Sous la barre de recherche : recentrée dans les 400 px visibles.
        let r = center_request(line(120.0), viewport, px(200.0)).unwrap();
        assert_eq!(r.top(), px(120.0 - 190.0));
        assert_eq!(r.size.height, px(600.0));
        // Sous le compositeur, de même.
        assert!(center_request(line(500.0), viewport, px(200.0)).is_some());
        // Peu de place : jamais à moins de 56 px du haut.
        let r = center_request(line(900.0), viewport, px(560.0)).unwrap();
        assert_eq!(r.top(), px(900.0 - 56.0));
    }

    #[test]
    fn plage_minimale() {
        assert_eq!(splice_range(&[1, 2, 3], &[1, 2, 3]), None);
        assert_eq!(splice_range(&[1, 2, 3], &[1, 2, 4, 3]), Some((2, 2, 1)));
        assert_eq!(splice_range(&[1, 2, 3], &[1, 3]), Some((1, 2, 0)));
        assert_eq!(splice_range::<i32>(&[], &[1, 2]), Some((0, 0, 2)));
        assert_eq!(splice_range(&[1, 2], &[]), Some((0, 2, 0)));
        assert_eq!(splice_range(&[1, 1], &[1, 1, 1]), Some((2, 2, 1)));
    }

    #[test]
    fn position_d_un_saut() {
        let users = [1, 4, 9];
        assert_eq!(jump_position(&users, true, 0, true), JumpPosition::Bottom);
        assert_eq!(jump_position(&users, false, 0, true), JumpPosition::Before);
        assert_eq!(jump_position(&users, false, 4, true), JumpPosition::Turn { index: 1, at_top: true });
        assert_eq!(jump_position(&users, false, 6, false), JumpPosition::Turn { index: 1, at_top: false });
    }

    #[test]
    fn les_demandes_relayees_suivent_les_siennes_sans_interrompre_le_coordinateur() {
        let request = QuestionRequest { id: "q".into(), task_id: "agent-w1".into(), turn: 1, questions: Vec::new() };
        let mut input = TimelineInput {
            rows: &[], turning: true, expanded: &HashSet::new(), delta: Some((DeltaKind::Reasoning, "…")),
            approvals: vec![], cards_pending: false, error: None,
        };
        let items = items_with_questions(&input, vec![(request.clone(), Some("Contrôles".into()))]);
        assert_eq!(items, vec![
            Item::Header,
            Item::Row { row: DisplayRow::Working { since: None }, turn: 0 },
            Item::Thinking(Some("…".into())),
            Item::Question { request, from: Some("Contrôles".into()) },
            Item::Changes { done: false, turning: true, asking: false },
            Item::Footer,
        ]);
        let card = serde_json::from_value(serde_json::json!({
            "id": "card-1", "taskId": "agent-w1", "turn": 1, "kind": "tool",
            "name": "fs.write", "summary": "test", "groupable": true
        })).expect("demande");
        input.approvals.push((card, Some("Contrôles".into())));
        assert!(timeline_items(&input).contains(&Item::Thinking(Some("…".into()))));
        let own = QuestionRequest { id: "propre".into(), task_id: "agent".into(), turn: 1, questions: Vec::new() };
        let items = items_with_questions(&input, vec![(own.clone(), None)]);
        assert_eq!(items[1], Item::Question { request: own, from: None });
        assert!(matches!(items[2], Item::Approval { from: Some(_), .. }));
        assert_eq!(items[3], Item::Changes { done: false, turning: true, asking: true });
    }

    /// Une consigne arrive pendant une commande : la commande reste la ligne vivante, sans repli
    /// « Worked for … » ni « Réflexion » ; la consigne la suit.
    #[test]
    fn une_consigne_garde_la_commande_en_cours() {
        use inser_agents::harness::{Block, Entry, Executor, Role};
        let entry = |seq: i64, role, block| Entry { v: 1, seq, ts_ms: seq * 1000, turn: Some(1), role, message: None, content: vec![block], origin: None };
        let call = Block::ToolUse { id: "bash-1-1".into(), name: "bash".into(), input: serde_json::json!({"command": "sleep 20"}), executor: Executor::Engine };
        let mut store = AgentsStore::empty();
        store.logs.entry("a".into()).or_default().entries =
            vec![entry(1, Role::User, Block::text("go")), entry(2, Role::Assistant, call), entry(3, Role::User, Block::text("et les tests"))];
        let mut history = History::default();
        let none = HashSet::new();
        history.sync(&store, "a", true, false, &Rc::new(none.clone())).expect("fil lu");
        let items = timeline_items(&TimelineInput { rows: &history.rows, turning: true, expanded: &none, delta: None, approvals: vec![], cards_pending: false, error: None });
        let kinds: Vec<_> = items.iter().filter_map(|i| if let Item::Row { row, .. } = i { Some(row.kind()) } else { None }).collect();
        assert_eq!(kinds, ["user", "working", "work", "user"]);
        assert!(items.iter().any(|i| matches!(i, Item::Row { row: DisplayRow::Work { live: true, .. }, .. })));
        assert!(!items.iter().any(|i| matches!(i, Item::Thinking(_))));
        assert_eq!(user_items(&items).len(), 2, "le saut de message atteint aussi la consigne");
    }

    #[test]
    fn fil_vide_et_reflexion() {
        let none = HashSet::new();
        let items = timeline_items(&TimelineInput { rows: &[], turning: true, expanded: &none, delta: None, approvals: vec![], cards_pending: false, error: None });
        assert!(items.iter().any(|i| matches!(i, Item::Thinking(None))));
        assert_eq!(items.first(), Some(&Item::Header));
        assert_eq!(items.last(), Some(&Item::Footer));
        // Des sous-agents au travail : le fil dit combien l'agent en attend.
        let agent = |id: &str, status| inser_agents::thread::agents::SubAgent {
            id: id.into(), engine: "codex".into(), engine_reported: true, requested: None, agent: String::new(), title: id.into(),
            status, started_at: 1, ended_at: None, activity: None,
        };
        use inser_agents::thread::agents::AgentStatus::{Done, Run};
        let agents = vec![agent("a", Run), agent("b", Done), agent("c", Run)];
        let rows = [
            Row::User(inser_agents::thread::rows::UserRow { id: "u".into(), ts: 1, text: "go".into(), quoted: None, origin: None }),
            Row::Agents(inser_agents::thread::rows::AgentsRow { turn: Some(1), id: "g".into(), ts: 2, call_id: "d".into(), agents }),
        ];
        let with = |delta| timeline_items(&TimelineInput { rows: &rows, turning: true, expanded: &none, delta, approvals: vec![], cards_pending: false, error: None });
        assert!(with(None).contains(&Item::Waiting(2)));
        assert!(with(Some((DeltaKind::Reasoning, "Je recoupe"))).contains(&Item::Thinking(Some("Je recoupe".into()))));
        // Une réponse en flux remplace la réflexion.
        let items = timeline_items(&TimelineInput {
            rows: &[],
            turning: true,
            expanded: &none,
            delta: Some((DeltaKind::Text, "Bonjour")),
            approvals: vec![],
            cards_pending: false,
            error: None,
        });
        assert!(items.contains(&Item::Delta("Bonjour".into())));
        assert!(!items.iter().any(|i| matches!(i, Item::Thinking(_))));
        // Une carte en attente : pas de réflexion.
        let items = timeline_items(&TimelineInput { rows: &[], turning: true, expanded: &none, delta: None, approvals: vec![], cards_pending: true, error: None });
        assert!(!items.iter().any(|i| matches!(i, Item::Thinking(_))));
    }
}
