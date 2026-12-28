//! Lot 05 · les moteurs d'un fil dans la liste de gauche (cartes et lignes). Comme T3 Code, deux
//! informations séparées : la pile des moteurs (le principal devant, puis les moteurs distincts
//! attestés des enfants du dernier tour connu et des relais précédents, trois logos au plus) et le nombre d'enfants encore
//! en cours. Les enfants viennent des cohortes (`inser_agents::thread::agents::cohorts`) lues dans
//! le journal déjà chargé au store : aucun appel au harness, aucune E/S au rendu. Le résultat est
//! gardé par session tant que son journal et son état ne changent pas : une frame ne reparcourt
//! pas l'histoire. Les anciens sous-agents, les choix du prochain envoi et le simple texte
//! d'un message ne font jamais foi pour les relais.

use std::cell::RefCell;
#[cfg(test)]
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px};
use gpui_kit::base::TestSupportExt as _;
use inser_agents::harness::{Block, Entry, Role, TaskState};
use inser_agents::store::{AgentsStore, engine_change_of, has_engine_change};
use inser_agents::thread::agents::{AgentStatus, ChildIdentity, NoFacts, cohorts};
use inser_agents::thread::notices::engine_name;
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

#[cfg(test)]
mod tests;

/// Au plus trois logos visibles, le principal compris.
pub const STACK_MAX: usize = 3;

/// Un enfant du dernier tour : son identité, son moteur s'il est attesté par l'hôte, et s'il
/// travaille encore d'après le journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrewChild {
    pub identity: ChildIdentity,
    pub engine: Option<String>,
    pub running: bool,
}

/// Les enfants du dernier tour connu d'un fil et ses moteurs principaux précédents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Crew {
    pub turn: Option<u32>,
    pub children: Vec<CrewChild>,
    previous: Vec<String>,
}

fn turn_of(entry: &Entry) -> Option<u32> {
    entry.turn.and_then(|t| u32::try_from(t).ok()).filter(|t| *t > 0)
}

/// Les enfants du tour le plus récent de `entries`. Les entrées d'avant ce tour ne sont pas
/// relues ; un retour tardif d'un tour ancien n'en fait pas partie. Un même enfant relivré ou
/// rangé sous deux appels ne compte qu'une fois.
pub fn crew(task_id: &str, entries: &[Entry], busy: bool) -> Crew {
    let Some(last) = entries.iter().filter_map(turn_of).max() else { return Crew::default() };
    // Tout ce qui touche au dernier tour suit sa première entrée.
    let start = entries.iter().position(|e| turn_of(e) == Some(last)).unwrap_or(0);
    let tail = &entries[start..];
    let mut seen = HashSet::new();
    let mut children: Vec<(i64, CrewChild)> = vec![];
    for cohort in cohorts(task_id, tail, busy, &NoFacts, |_| false) {
        for member in cohort.members {
            if member.identity.turn != Some(last) || !seen.insert(member.identity.agent_id.clone()) {
                continue;
            }
            let engine = member.agent.engine_reported.then(|| member.agent.engine.clone());
            children.push((member.agent.started_at, CrewChild { running: member.agent.status == AgentStatus::Run, engine, identity: member.identity }));
        }
    }
    // L'ordre des départs, quel que soit l'appel qui les range.
    children.sort_by_key(|(at, _)| *at);
    Crew { turn: Some(last), children: children.into_iter().map(|(_, c)| c).collect(), ..Crew::default() }
}

fn same_engine(a: &str, b: &str) -> bool {
    a == b || matches!((a, b), ("claude", "claude-bash") | ("claude-bash", "claude"))
}

fn assistant_activity(entry: &Entry) -> bool {
    entry.role == Role::Assistant && turn_of(entry).is_some() && entry.content.iter().any(|block| match block {
        Block::Text { text } | Block::Plan { text } => !text.trim().is_empty(),
        Block::ToolUse { .. } => true,
        _ => false,
    })
}

/// Remonter les relais depuis le moteur effectif. Un départ suivi d'un retour sans
/// réponse ni appel d'outil n'atteste aucun travail du moteur essayé. Le numéro de
/// séquence du transcript correspond au journal pour Kernel seulement.
fn previous_engines(main: &str, entries: &[Entry], reverted: impl Fn(i64) -> bool) -> Vec<String> {
    let mut previous: Vec<String> = vec![];
    let mut engine = main.to_string();
    let mut main_seen = false;
    let mut skip_segment = false;
    for entry in entries.iter().rev() {
        if entry.role == Role::System {
            let [Block::Notice { kind, text }] = entry.content.as_slice() else { continue };
            if kind != "task.engine_changed" {
                continue;
            }
            if text.len() > 1024 || text.matches('>').count() != 1 || text.chars().any(char::is_control) {
                break;
            }
            let Some(((from, _), (to, _))) = engine_change_of(text) else { break };
            if to != engine || from.len() > 128 || !from.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) {
                break;
            }
            if from != to {
                engine = from;
                skip_segment = reverted(entry.seq);
            }
        } else if !skip_segment && assistant_activity(entry) {
            skip_segment = true;
            if same_engine(&engine, main) {
                main_seen = true;
            } else if main_seen && !previous.iter().any(|known| same_engine(known, &engine)) {
                previous.push(engine.clone());
                if previous.len() == STACK_MAX - 1 {
                    break;
                }
            }
        }
    }
    previous
}

/// La pile des moteurs d'une session et le nombre de ses enfants encore en cours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineStack {
    /// Le moteur de la session (celui de l'envoi), toujours devant.
    pub main: String,
    /// Les moteurs distincts attestés des enfants, en cours d'abord.
    pub children: Vec<String>,
    /// Les précédents moteurs principaux, du plus récent au plus ancien.
    previous: Vec<String>,
    /// Les enfants encore en cours, ni terminés, ni en échec, ni interrompus.
    pub running: usize,
}

/// `None` sans autre moteur attesté ni enfant en cours : la session
/// garde alors sa seule icône. `interrupted` : l'arrêt ciblé de cet enfant est confirmé.
pub fn engine_stack(main: &str, crew: &Crew, interrupted: impl Fn(&ChildIdentity) -> bool) -> Option<EngineStack> {
    let mut children: Vec<String> = vec![];
    let (active, others): (Vec<_>, Vec<_>) = crew.children.iter().partition(|c| c.running && !interrupted(&c.identity));
    let running = active.len();
    for child in active.into_iter().chain(others) {
        if let Some(engine) = &child.engine
            && !children.iter().any(|known| same_engine(known, engine))
        {
            children.push(engine.clone());
        }
    }
    (!children.is_empty() || running > 0 || !crew.previous.is_empty()).then(|| EngineStack {
        main: main.to_string(), children, previous: crew.previous.clone(), running,
    })
}

impl EngineStack {
    /// Un seul logo par moteur, même s'il joue plusieurs rôles.
    fn others(&self) -> impl Iterator<Item = &str> {
        let previous = self.previous.iter().filter(|e| !self.children.iter().any(|child| same_engine(child, e)));
        self.children.iter().chain(previous).map(String::as_str).filter(|e| !same_engine(e, &self.main))
    }

    /// Les logos visibles : le principal, puis au plus deux autres.
    pub fn shown(&self) -> Vec<&str> {
        std::iter::once(self.main.as_str()).chain(self.others()).take(STACK_MAX).collect()
    }

    /// Les moteurs distincts qui ne tiennent pas dans la pile.
    pub fn overflow(&self) -> usize {
        self.others().count().saturating_sub(STACK_MAX - 1)
    }

    /// Le nom accessible et l'aide : rôle du principal, moteurs des enfants, décompte, excédent.
    pub fn spoken(&self) -> String {
        let mut parts = vec![self.main_text()];
        parts.extend(self.children_text());
        parts.extend(self.previous_text());
        parts.extend(self.running_text());
        match self.overflow() {
            0 => {}
            1 => parts.push(tr("1 more engine not shown", "1 autre moteur non affiché").into()),
            n => parts.push(tr_format!("{n} more engines not shown", "{n} autres moteurs non affichés")),
        }
        parts.join(" · ")
    }

    pub(super) fn main_text(&self) -> String {
        let main = engine_name(&self.main);
        tr_format!("Main engine: {main}", "Moteur principal : {main}")
    }

    pub(super) fn children_text(&self) -> Option<String> {
        (!self.children.is_empty()).then(|| {
            let names = self.children.iter().map(|e| engine_name(e)).collect::<Vec<_>>().join(", ");
            tr_format!("Subagent engines: {names}", "Moteurs des sous-agents : {names}")
        })
    }

    pub(super) fn previous_text(&self) -> Option<String> {
        let names = self.previous.iter().map(|e| engine_name(e)).collect::<Vec<_>>().join(", ");
        match self.previous.len() {
            0 => None,
            1 => Some(tr_format!("Previous engine: {names}", "Moteur précédent : {names}")),
            _ => Some(tr_format!("Previous engines: {names}", "Moteurs précédents : {names}")),
        }
    }

    /// « 2 sous-agents en cours » ; `None` quand aucun ne travaille (pas de 0 affiché).
    pub fn running_text(&self) -> Option<String> {
        match self.running {
            0 => None,
            1 => Some(tr("1 subagent in progress", "1 sous-agent en cours").into()),
            n => Some(tr_format!("{n} subagents in progress", "{n} sous-agents en cours")),
        }
    }
}

/// La connexion et la révision permettent de distinguer deux historiques de
/// même longueur dont les numéros de séquence coïncident après une relecture.
#[derive(PartialEq, Eq)]
struct Stamp {
    transcript: (u64, i64, usize, i64, i64),
    busy: bool,
    reverts: Option<(usize, i64)>,
}

struct CachedCrew {
    stamp: Stamp,
    main: String,
    // Sans notice, une relecture à l'identique n'ajoute aucun relais possible.
    history_loaded: Option<bool>,
    crew: Rc<Crew>,
}

/// Les enfants de chaque session, relus seulement quand son journal ou son état change.
#[derive(Default)]
pub(crate) struct CrewCache {
    slots: RefCell<HashMap<String, CachedCrew>>,
    /// Les relectures faites (preuve qu'une frame ne relit rien).
    #[cfg(test)]
    reads: Cell<usize>,
}

impl CrewCache {
    /// Les enfants du dernier tour de `id` ; `None` sans journal au store.
    fn get(&self, s: &AgentsStore, id: &str, main: &str) -> Option<Rc<Crew>> {
        let log = s.logs.get(id)?;
        let entries = &log.entries;
        let (first, last) = (entries.first()?.seq, entries.last()?.seq);
        let busy = matches!(s.tasks.get(id).map(|t| t.state), Some(TaskState::Running | TaskState::Starting));
        let reverts = s.engine_reverts.get(id).filter(|_| !s.is_bash());
        let stamp = Stamp {
            transcript: (s.epoch, s.transcript_revision(id), entries.len(), first, last),
            busy,
            reverts: reverts.and_then(|m| m.last_key_value().map(|(&seq, _)| (m.len(), seq))),
        };
        if let Some(known) = self.slots.borrow().get(id)
            && known.stamp == stamp && known.main == main
            && known.history_loaded.is_none_or(|loaded| loaded == log.loaded)
        {
            return Some(known.crew.clone());
        }
        #[cfg(test)]
        self.reads.set(self.reads.get() + 1);
        let mut read = crew(id, entries, busy);
        let history_loaded = has_engine_change(entries).then_some(log.loaded);
        if history_loaded == Some(true) {
            read.previous = previous_engines(main, entries, |seq| reverts.is_some_and(|m| m.contains_key(&seq)));
        }
        let read = Rc::new(read);
        self.slots.borrow_mut().insert(id.to_string(), CachedCrew { stamp, main: main.to_string(), history_loaded, crew: read.clone() });
        Some(read)
    }

    /// Oublie les sessions qui ne sont plus listées.
    pub(crate) fn retain(&self, ids: &[String]) {
        let visible: HashSet<_> = ids.iter().map(String::as_str).collect();
        self.slots.borrow_mut().retain(|id, _| visible.contains(id.as_str()));
    }

    #[cfg(test)]
    pub(crate) fn reads(&self) -> usize {
        self.reads.get()
    }
}

/// La pile de la session `id` d'après le store : ses arrêts ciblés confirmés sont lus ici.
pub(crate) fn stack_of(cache: &CrewCache, s: &AgentsStore, id: &str, main: &str) -> Option<EngineStack> {
    let crew = cache.get(s, id, main)?;
    engine_stack(main, &crew, |child| s.child_interrupted(child))
}

/// Les sous-agents en cours d'une carte de Studio, comme T3 Code les compte.
pub(crate) fn running(id: &str, stack: &EngineStack, cx: &App) -> Option<AnyElement> {
    let label: SharedString = stack.running_text()?.into();
    let tooltip = label.clone();
    Some(
        div()
            .id(SharedString::from(format!("agents-session-children-running-{id}")))
            .test_support()
            .role(gpui_kit::Role::Label)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .text_role(typography::THREAD_META.tabular(), cx)
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(tooltip.clone(), w, cx))
            .child(Icon::new(Lucide::Bot).with_size(px(14.0)))
            .child(stack.running.to_string())
            .into_any_element(),
    )
}

/// Le moteur d’une carte de Studio ou sa pile, avec le nombre de moteurs masqués.
pub(crate) fn logos(id: &str, main: &str, stack: Option<&EngineStack>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let Some(stack) = stack else {
        return div().flex_none().opacity(0.6).child(provider_icon(main, 14.0, t.fg_muted, cx)).into_any_element();
    };
    let spoken: SharedString = stack.spoken().into();
    let shown = stack.shown();
    let overflow = stack.overflow();
    let tooltip = spoken.clone();
    div()
        .id(SharedString::from(format!("agents-session-engines-{id}")))
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(spoken)
        .flex()
        .flex_none()
        .flex_row_reverse()
        .items_center()
        .opacity(0.6)
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tooltip.clone(), w, cx))
        .when(overflow > 0, |d| d.child(
            div()
                .id(SharedString::from(format!("agents-session-engines-more-{id}")))
                .test_support()
                .flex_none()
                .ml(px(3.0))
                .text_role(typography::CAPTION.tabular(), cx)
                .text_color(t.fg_muted)
                .child(format!("+{overflow}")),
        ))
        .children(shown.iter().enumerate().rev().map(|(i, engine)| div().flex_none().when(i > 0, |d| d.ml(px(-OVERLAP))).child(provider_icon(engine, 14.0, t.fg_muted, cx))))
        .into_any_element()
}

/// Recouvrement de deux logos voisins : la pile reste étroite et laisse sa place au titre.
const OVERLAP: f32 = 4.0;

/// Les moteurs d'une carte ou d'une ligne : l'icône seule sans pile, sinon la pile, son excédent
/// et le nombre d'enfants en cours, avec un nom accessible et une aide qui disent tout.
pub(crate) fn engines(id: &str, main: &str, stack: Option<&EngineStack>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let Some(stack) = stack else {
        return div().flex_none().child(provider_icon(main, 13.0, t.fg_muted, cx)).into_any_element();
    };
    let spoken: SharedString = stack.spoken().into();
    let shown = stack.shown();
    let overflow = stack.overflow();
    // Peinte en dernier, l'icône du principal passe devant ses voisines ; l'ordre visuel reste
    // principal puis enfants.
    let logos = div().flex().flex_none().flex_row_reverse().items_center().children(
        shown.iter().enumerate().rev().map(|(i, engine)| div().flex_none().when(i > 0, |d| d.ml(px(-OVERLAP))).child(provider_icon(engine, 13.0, t.fg_muted, cx))),
    );
    let tooltip = spoken.clone();
    div()
        .id(SharedString::from(format!("agents-session-engines-{id}")))
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(spoken)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.0))
        .text_role(typography::CAPTION.tabular(), cx)
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tooltip.clone(), w, cx))
        .child(logos)
        .when(overflow > 0, |d| d.child(div().flex_none().text_color(t.fg_faint).child(format!("+{overflow}"))))
        .when_some(stack.running_text(), |d, running| {
            d.child(
                div()
                    .id(SharedString::from(format!("agents-session-children-running-{id}")))
                    .test_support()
                    .role(gpui_kit::Role::Label)
                    .aria_label(running)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .text_color(t.accent)
                    .child(Icon::new(Lucide::Bot).with_size(px(11.0)))
                    .child(stack.running.to_string()),
            )
        })
        .into_any_element()
}
