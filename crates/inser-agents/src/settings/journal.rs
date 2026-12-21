//! Port de `settings/useJournal.ts` — lecture du journal du harness par pages (`harness_journal`,
//! lot 5 : Journal et historique des Approbations) : les 100 plus récents (500 pour la page
//! « Journal », JRN-A02), puis « Plus ancien » depuis le dernier `seq` lu, sans perdre ni doubler
//! deux événements du même `seq` (Bash ; le noyau garde un curseur strict, JRN-A03). La page
//! « Journal » relit sa première page quand un tour commence ou finit. Une réponse d'un ancien
//! filtre ou d'une ancienne connexion est ignorée ; « Plus ancien » attend la fin d'une lecture.
//!
//! Le hook devient une petite entité, une par page qui lit le journal :
//! `let journal = cx.new(|cx| JournalPages::new(JournalFilter::kind("permission.decided"), cx));`
//! Elle suit le store global (`connected`, `epoch`) : relue à chaque connexion ou relance,
//! oubliée à la déconnexion. La vue l'observe (`cx.observe(&journal, …)`) ou s'abonne à
//! [`JournalPagesEvent::Changed`].

use std::collections::HashMap;

use gpui_kit::{Context, EventEmitter, Subscription, Task};

use crate::harness::{HarnessFuture, HarnessResult, JournalCall, JournalEvent, TaskState, harness_client};
use crate::store::AgentsStore;

use super::follow::unavailable;
use super::journal_turns::JournalFill;

/// Événements lus par page (Approbations ; la page « Journal » lit [`JournalFill::page`]).
pub const JOURNAL_PAGE: u32 = 100;

/// Ce que la page lit : un type d'événement, une tâche, ou tout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalFilter {
    pub kind: Option<String>,
    pub task_id: Option<String>,
}

impl JournalFilter {
    pub fn kind(kind: impl Into<String>) -> Self {
        Self { kind: Some(kind.into()), task_id: None }
    }

    fn call(&self, before_seq: Option<i64>, limit: u32) -> JournalCall {
        JournalCall {
            limit,
            kind: self.kind.clone().filter(|k| !k.is_empty()),
            kinds: None,
            task_id: self.task_id.clone().filter(|t| !t.is_empty()),
            before_seq,
        }
    }
}

/// Où reprendre la lecture : le plus petit `seq` lu, et combien d'événements lus le portent.
/// Sur Bash, la page suivante le relit (`beforeSeq` = ce `seq` + 1, ces événements demandés en
/// plus) : un événement du même `seq` coupé à la frontière (Bash en donne deux) n'est pas
/// perdu, et ceux déjà lus ne sont pas doublés ([`merge_older`]). Le noyau ne répète jamais un
/// `seq` et plafonne `limit` à 500 : son curseur reste strict (`beforeSeq` = ce `seq`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub seq: i64,
    pub ties: u32,
}

/// Le curseur après les événements lus (du plus récent au plus ancien) ; `None` s'il n'y en a pas.
pub fn cursor_of(events: &[JournalEvent]) -> Option<Cursor> {
    let seq = events.last()?.seq;
    Some(Cursor { seq, ties: events.iter().rev().take_while(|e| e.seq == seq).count() as u32 })
}

/// Ajoute une page lue depuis `cursor` : ce qui est plus ancien, et ce qui porte le même `seq`
/// sans être déjà lu. Un événement se reconnaît à son identité, pas à sa charge : Bash recalcule
/// celle de `task.created`. Rend le nombre d'événements ajoutés (aucun : la fin du journal).
pub fn merge_older(events: &mut Vec<JournalEvent>, page: Vec<JournalEvent>, cursor: Cursor) -> usize {
    let before = events.len();
    let held = before.saturating_sub(cursor.ties as usize)..before;
    let same = |a: &JournalEvent, b: &JournalEvent| (a.seq, &a.task_id, &a.kind, a.turn) == (b.seq, &b.task_id, &b.kind, b.turn);
    for e in page {
        if e.seq < cursor.seq || (e.seq == cursor.seq && !events[held.clone()].iter().any(|h| same(h, &e))) {
            events.push(e);
        }
    }
    events.len() - before
}

/// Après une relecture d'elle-même (un tour commence ou finit), rend aussi ce qui était déjà lu de plus
/// ancien : la ligne consultée reste. `fresh` : la relecture ; `shown` : la liste montrée. Vrai si
/// les deux se suivent ; sinon (trop de nouveautés pour se rejoindre) `fresh` reste seule, sans
/// trou caché.
pub fn keep_older(fresh: &mut Vec<JournalEvent>, shown: &[JournalEvent]) -> bool {
    let (Some(cursor), Some(newest)) = (cursor_of(fresh), shown.first()) else { return false };
    if cursor.seq > newest.seq {
        return false;
    }
    merge_older(fresh, shown.to_vec(), cursor);
    true
}

/// Ce qu'une lecture fait de la liste montrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// Relit depuis le plus récent ; une liste montrée reste jusqu'à la réponse complète.
    Reload,
    /// Relit d'elle-même au début ou à la fin d'un tour : les pages plus anciennes déjà lues restent.
    Follow,
    /// « Plus ancien » : ajoute à la liste.
    Older,
}

/// Le statut annonce le travail avant que le fil ne reçoive le début du tour.
#[derive(Debug, Default)]
struct TurnStarts {
    /// État et dernier numéro de tour reçu dans le fil de chaque session au travail.
    working: HashMap<String, (TaskState, Option<i64>)>,
    /// Le début attendu doit suivre ce seq, même sans fin écrite (Bash).
    after: HashMap<String, i64>,
    /// Un début ou une fin dans le filtre depuis la dernière demande de première page.
    pending: bool,
    /// Les reprises du travail vues, par session.
    starts: HashMap<String, u64>,
    /// `starts` au moment de la dernière relecture demandée.
    asked: HashMap<String, u64>,
    /// `starts` au moment de la lecture des événements montrés.
    read: HashMap<String, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalPagesEvent {
    Changed,
}

/// Les pages lues du journal.
pub struct JournalPages {
    pub filter: JournalFilter,
    /// `None` tant que rien n'est lu (ou après un changement de filtre).
    pub events: Option<Vec<JournalEvent>>,
    /// Change à chaque changement de `events` : une vue peut garder ce qu'elle en tire.
    pub revision: u64,
    pub error: Option<String>,
    /// Le harness n'a pas `harness_journal`.
    pub missing: bool,
    pub loading: bool,
    /// D'autres événements, plus anciens, peuvent suivre. Page « Journal » : seule une page vide
    /// (ou sans rien de nouveau) prouve la fin, une page plus courte que demandé est sondée ;
    /// Approbations : une page plus courte que demandé la prouve.
    pub more: bool,
    /// « Plus ancien » en cours.
    pub older: bool,
    pub older_error: Option<String>,
    /// La page en échec peut rester bien au-delà des pages d'une relecture sans recouvrement.
    failed_cursor: Option<Cursor>,
    /// Lecture d'appoint (page « Journal ») : des pages plus grandes, et d'autres pages, en
    /// nombre borné, quand une page donne trop peu de lignes. `None` : des pages de
    /// [`JOURNAL_PAGE`], une par lecture (Approbations).
    fill: Option<JournalFill>,
    generation: u64,
    /// Événements déjà reçus pendant la relecture et suite éventuelle, avant publication.
    buffer: Option<(Vec<JournalEvent>, bool)>,
    turns: TurnStarts,
    /// `connected` et `epoch` du store vus en dernier.
    seen: Option<(bool, u64)>,
    _store: Option<Subscription>,
}

impl EventEmitter<JournalPagesEvent> for JournalPages {}

impl JournalPages {
    /// Lit le journal tout de suite si le store est connecté, puis à chaque (re)connexion.
    pub fn new(filter: JournalFilter, cx: &mut Context<Self>) -> Self {
        Self::with_fill(filter, None, cx)
    }

    /// Comme [`new`](Self::new), avec une lecture d'appoint.
    pub fn with_fill(filter: JournalFilter, fill: Option<JournalFill>, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let observe = cx.observe(&store, |this: &mut Self, store, cx| {
            let s = store.read(cx);
            let (connected, epoch) = (s.connected, s.epoch);
            this.watch_turns(s);
            this.follow(connected, epoch, cx);
            this.follow_turns(cx);
        });
        let mut this = Self {
            filter,
            events: None,
            revision: 0,
            error: None,
            missing: false,
            loading: false,
            more: false,
            older: false,
            older_error: None,
            failed_cursor: None,
            fill,
            generation: 0,
            buffer: None,
            turns: TurnStarts::default(),
            seen: None,
            _store: Some(observe),
        };
        let (connected, epoch) = {
            let s = store.read(cx);
            this.watch_turns(s);
            (s.connected, s.epoch)
        };
        this.follow(connected, epoch, cx);
        this
    }

    /// Une fin peut suivre le début pendant une même lecture. Les deux demandent une seule
    /// relecture, mais seul le début change le tour actif de la session.
    fn watch_turns(&mut self, store: &AgentsStore) {
        if self.fill.is_none() {
            return;
        }
        if self.seen != Some((store.connected, store.epoch)) {
            self.turns = TurnStarts::default();
        }
        let mut now = HashMap::new();
        let selected = |task: &str| self.filter.task_id.as_ref().is_none_or(|t| t == task);
        for t in store.tasks.values().filter(|t| matches!(t.state, TaskState::Starting | TaskState::Running)) {
            let task = &t.task_id;
            let previous = self.turns.working.get(task).copied();
            // Attendre la réponse en vol : elle peut déjà couvrir cette entrée du fil.
            let last = if self.reading() { None } else { store.logs.get(task).and_then(|log| log.entries.iter().rev().find(|e| e.turn.is_some())) };
            let turn = last.and_then(|e| e.turn).or_else(|| previous.and_then(|(_, n)| n));
            now.insert(task.clone(), (t.state, turn));
            // Running peut lui-même précéder turn.started. Une fois par nouveau tour du fil,
            // rattraper une lecture trop tôt, sans suivre chaque morceau de réponse.
            let late = previous.is_some_and(|(_, n)| n != turn)
                && last.is_some_and(|e| self.events.as_ref().and_then(|l| l.first()).is_none_or(|head| head.seq < e.seq));
            if late && selected(task)
                && let Some(old) = self.events.iter().flatten().find(|e| &e.task_id == task && e.turn.is_some())
                && old.turn != turn
            {
                self.turns.after.insert(task.clone(), old.seq);
            }
            if previous.is_none_or(|(state, _)| state != t.state) || late {
                *self.turns.starts.entry(task.clone()).or_default() += 1;
                self.turns.pending |= selected(task);
            }
        }
        for task in self.turns.working.keys() {
            if !now.contains_key(task) && selected(task) {
                // Au repos, le début sortant peut encore attendre la sonde en tampon.
                // La réponse de fin, elle, peut déjà contenir le début suivant.
                let last = |events: &[JournalEvent]| events.iter().find(|e| &e.task_id == task && e.turn.is_some()).map(|e| e.seq);
                let shown = self.events.as_deref().and_then(last);
                let buffered = self.buffer.as_ref().and_then(|(events, _)| last(events));
                if let Some(seq) = shown.max(buffered) {
                    self.turns.after.insert(task.clone(), seq);
                }
                self.turns.pending = true;
            }
        }
        self.turns.working = now;
    }

    /// Page « Journal » : une relecture à la fois, sans relancer un échec au prochain signal du store.
    fn follow_turns(&mut self, cx: &mut Context<Self>) {
        if self.fill.is_some() && self.turns.pending && !self.reading() && self.seen.is_some_and(|(connected, _)| connected) {
            self.read_latest(Reading::Follow, cx).detach();
        }
    }

    /// Événements demandés par page.
    pub fn page(&self) -> u32 {
        self.fill.map_or(JOURNAL_PAGE, |f| f.page)
    }

    /// Une lecture est en cours (relecture ou « Plus ancien », appoint compris).
    pub fn reading(&self) -> bool {
        self.loading || self.older
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(JournalPagesEvent::Changed);
        cx.notify();
    }

    fn forget(&mut self) {
        self.events = None;
        self.buffer = None;
        self.more = false;
        self.loading = false;
        self.older = false;
        self.error = None;
        self.older_error = None;
        self.failed_cursor = None;
        self.missing = false;
        self.revision += 1;
    }

    /// Le store a changé : une connexion (ou une relance) relit, une déconnexion oublie les réponses en vol.
    fn follow(&mut self, connected: bool, epoch: u64, cx: &mut Context<Self>) {
        if self.seen == Some((connected, epoch)) {
            return;
        }
        self.seen = Some((connected, epoch));
        self.forget();
        if connected {
            self.reload(cx).detach();
        } else {
            self.generation += 1;
            self.changed(cx);
        }
    }

    /// Change le filtre : la page d'avant n'est plus la bonne.
    pub fn set_filter(&mut self, filter: JournalFilter, cx: &mut Context<Self>) {
        if filter == self.filter {
            return;
        }
        self.filter = filter;
        self.forget();
        if self.seen.is_some_and(|(connected, _)| connected) {
            self.reload(cx).detach();
        } else {
            self.changed(cx);
        }
    }

    /// La page la plus récente (`None`), ou celle qui reprend au curseur ; et le nombre
    /// d'événements demandés.
    fn read_page(&self, cursor: Option<Cursor>, cx: &mut Context<Self>) -> (HarnessFuture<Vec<JournalEvent>>, u32) {
        let client = harness_client(cx);
        let bash = AgentsStore::global(cx).read(cx).is_bash();
        let call = match cursor {
            None => self.filter.call(None, self.page()),
            Some(c) if bash => self.filter.call(Some(c.seq.saturating_add(1)), self.page().saturating_add(c.ties)),
            Some(c) => self.filter.call(Some(c.seq), self.page()),
        };
        let limit = call.limit;
        (if bash { client.bash_journal(call) } else { client.journal(call) }, limit)
    }

    /// Relit la première page (puis, avec une lecture d'appoint, quelques pages de plus). Les
    /// lignes montrées restent jusqu'à la réponse complète.
    pub fn reload(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.read_latest(Reading::Reload, cx)
    }

    fn read_latest(&mut self, reading: Reading, cx: &mut Context<Self>) -> Task<()> {
        self.generation += 1;
        self.buffer = None;
        self.turns.pending = false;
        self.turns.asked = self.turns.starts.clone();
        self.loading = true;
        self.error = None;
        if self.fill.is_none() {
            self.older_error = None;
        }
        self.older = false;
        self.changed(cx);
        let read = self.read_page(None, cx);
        self.drive(read, None, reading, 0, cx)
    }

    /// « Plus ancien » : la page avant le dernier `seq` lu (puis, avec une lecture d'appoint,
    /// quelques pages de plus). Sans effet pendant une autre lecture.
    pub fn load_older(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if self.reading() {
            return Task::ready(());
        }
        let Some(events) = self.events.as_ref() else { return Task::ready(()) };
        let Some(cursor) = cursor_of(events) else { return Task::ready(()) };
        let rows = self.fill.map_or(0, |f| (f.need)(events).rows);
        self.older = true;
        if self.fill.is_none() {
            self.older_error = None;
        }
        self.changed(cx);
        let read = self.read_page(Some(cursor), cx);
        self.drive(read, Some(cursor), Reading::Older, rows, cx)
    }

    /// Mène une lecture : la page `read` (la plus récente si `cursor` est `None`), puis les
    /// pages d'appoint, et (page « Journal ») une page de plus, une fois, pour sonder la suite
    /// d'une page courte non vide. Sans lecture d'appoint (Approbations), une page courte
    /// prouve la fin, comme avant le Journal par tours. Une relecture d'une liste montrée la garde
    /// jusqu'à la fin, puis la remplace d'un coup ([`Reading::Follow`] garde les plus anciens). Une réponse d'une ancienne lecture est ignorée ; un échec d'une page plus
    /// ancienne garde ce qui est lu et se dit sous « Plus ancien ».
    fn drive(&mut self, read: (HarnessFuture<Vec<JournalEvent>>, u32), cursor: Option<Cursor>, reading: Reading, rows_before: usize, cx: &mut Context<Self>) -> Task<()> {
        let generation = self.generation;
        let store = AgentsStore::global(cx);
        let key = store.read(cx).preview.task_key();
        let staged = reading != Reading::Older && self.events.is_some();
        cx.spawn(async move |this, cx| {
            let ((mut read, mut limit), mut cursor, mut extra, mut probed) = (read, cursor, 0u32, false);
            loop {
                let result: HarnessResult<Vec<JournalEvent>> = read.await;
                if let Ok(page) = &result {
                    store.update(cx, |s, cx| s.preview.remember_page(key.clone(), page, cx)).await;
                }
                let next = this.update(cx, |this, cx| {
                    if generation != this.generation {
                        return None;
                    }
                    let mut next = None;
                    let mut failed = None;
                    match (result, cursor) {
                        (Ok(page), _) => {
                            let short = page.len() < limit as usize;
                            // Approbations : une page courte prouve la fin.
                            let ends = short && this.fill.is_none();
                            let more = match cursor {
                                None => {
                                    let more = !page.is_empty() && !ends;
                                    if staged {
                                        this.buffer = Some((page, more));
                                    } else {
                                        this.events = Some(page);
                                        this.revision += 1;
                                        this.more = more;
                                        this.turns.read = this.turns.asked.clone();
                                    }
                                    this.missing = false;
                                    more
                                }
                                Some(c) => {
                                    if staged {
                                        let (list, more) = this.buffer.get_or_insert_with(|| (Vec::new(), true));
                                        *more = merge_older(list, page, c) > 0 && !ends;
                                        *more
                                    } else {
                                        let added = merge_older(this.events.get_or_insert_with(Vec::new), page, c);
                                        if added > 0 {
                                            this.revision += 1;
                                        }
                                        this.more = added > 0 && !ends;
                                        this.more
                                    }
                                }
                            };
                            let list: &[JournalEvent] = if staged { this.buffer.as_ref().map_or(&[], |(l, _)| l) } else { this.events.as_deref().unwrap_or_default() };
                            let fill = this.fill.is_some_and(|f| f.wants_more(rows_before, (f.need)(list), extra, more));
                            let probe = more && short && !probed && this.fill.is_some();
                            if (fill || probe)
                                && let Some(c) = cursor_of(list)
                            {
                                probed |= short;
                                extra += u32::from(fill);
                                next = Some((c, this.read_page(Some(c), cx)));
                            }
                        }
                        (Err(e), None) if unavailable(&e, "harness_journal") => this.missing = true,
                        (Err(e), None) => this.error = Some(e),
                        (Err(e), Some(c)) => failed = Some((c, e)),
                    }
                    if next.is_none() && let Some((mut list, mut more)) = this.buffer.take() {
                        if reading == Reading::Follow && keep_older(&mut list, this.events.as_deref().unwrap_or_default()) {
                            // La fin prouvée par l'une des deux lectures le reste.
                            more &= this.more;
                        }
                        this.events = Some(list);
                        this.more = more;
                        this.revision += 1;
                        this.turns.read = this.turns.asked.clone();
                    }
                    if this.failed_cursor.is_some() || failed.is_some() {
                        let at = this.events.as_deref().and_then(cursor_of);
                        // Retrouver la coupure ne suffit pas : la franchir, y compris à
                        // seq égal sur Bash, ou prouver qu'il n'y a plus rien à lire.
                        let passed = at.zip(this.failed_cursor).is_some_and(|(c, f)| {
                            c.seq < f.seq || (c.seq == f.seq && c.ties > f.ties)
                        });
                        if !this.more || passed {
                            this.failed_cursor = None;
                            this.older_error = None;
                        }
                        // L'appoint d'une relecture peut échouer dans les pages déjà couvertes.
                        if let Some((c, e)) = failed
                            && this.more && at == Some(c) && this.failed_cursor.is_none_or(|f| f == c)
                        {
                            this.failed_cursor = this.fill.map(|_| c);
                            this.older_error = Some(e);
                        }
                    }
                    if next.is_none() {
                        match reading {
                            Reading::Reload | Reading::Follow => this.loading = false,
                            Reading::Older => this.older = false,
                        }
                        this.watch_turns(AgentsStore::global(cx).read(cx));
                        this.follow_turns(cx);
                    }
                    this.changed(cx);
                    next
                });
                let Ok(Some((c, (page, asked)))) = next else {
                    store.update(cx, |s, cx| s.preview.flush_page(key, cx)).await;
                    return;
                };
                cursor = Some(c);
                (read, limit) = (page, asked);
            }
        })
    }

    /// Une relecture en retard ou sans le début du tour ne suffit pas pour dire « En cours ».
    pub fn turn_changed(&self, task: &str) -> bool {
        if self.turns.starts.get(task) != self.turns.read.get(task) {
            return true;
        }
        let Some((state, _)) = self.turns.working.get(task) else { return false };
        if *state == TaskState::Starting {
            return true;
        }
        let mut events = self.events.iter().flatten().filter(|e| e.task_id == task && e.turn.is_some());
        let Some(last) = events.next() else { return true };
        !std::iter::once(last).chain(events).take_while(|e| e.turn == last.turn).any(|e| {
            e.kind == "turn.started" && self.turns.after.get(task).is_none_or(|seq| e.seq > *seq)
        })
    }

    /// « Plus ancien » est à montrer : des événements, et d'autres à lire ou un échec à dire.
    pub fn shows_older(&self) -> bool {
        self.events.as_ref().is_some_and(|e| !e.is_empty()) && (self.more || self.older_error.is_some())
    }
}
