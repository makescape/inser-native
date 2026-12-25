//! Lot 05 · les moteurs d'un fil dans la liste de gauche (cartes et lignes). Comme T3 Code, deux
//! informations séparées : la pile des moteurs (le principal devant, puis les moteurs distincts
//! attestés des enfants du dernier tour connu, trois logos au plus) et le nombre d'enfants encore
//! en cours. Les enfants viennent des cohortes (`inser_agents::thread::agents::cohorts`) lues dans
//! le journal déjà chargé au store : aucun appel au harness, aucune E/S au rendu. Le résultat est
//! gardé par session tant que son journal et son état ne changent pas : une frame ne reparcourt
//! pas l'histoire. Seul le tour le plus récent du journal compte ; un moteur que l'hôte n'a pas
//! donné (supposé), un tour ancien ou un simple texte n'ajoutent rien. Rien ne change l'envoi, le
//! classement ni les clics.

use std::cell::RefCell;
#[cfg(test)]
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px};
use gpui_kit::base::TestSupportExt as _;
use inser_agents::harness::{Entry, TaskState};
use inser_agents::store::AgentsStore;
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

/// Les enfants du dernier tour connu d'un fil, dans l'ordre de leur départ.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Crew {
    pub turn: Option<u32>,
    pub children: Vec<CrewChild>,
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
    Crew { turn: Some(last), children: children.into_iter().map(|(_, c)| c).collect() }
}

/// La pile des moteurs d'une session et le nombre de ses enfants encore en cours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineStack {
    /// Le moteur de la session (celui de l'envoi), toujours devant.
    pub main: String,
    /// Les moteurs distincts attestés des enfants, dans l'ordre des départs (le principal
    /// compris s'il a des enfants).
    pub children: Vec<String>,
    /// Les enfants encore en cours, ni terminés, ni en échec, ni interrompus.
    pub running: usize,
}

/// `None` sans enfant au dernier tour, ou sans moteur attesté ni enfant en cours : la session
/// garde alors sa seule icône. `interrupted` : l'arrêt ciblé de cet enfant est confirmé.
pub fn engine_stack(main: &str, crew: &Crew, interrupted: impl Fn(&ChildIdentity) -> bool) -> Option<EngineStack> {
    let mut children: Vec<String> = vec![];
    for engine in crew.children.iter().filter_map(|c| c.engine.as_deref()) {
        // « claude » et « claude-bash » sont le même moteur pour l'œil.
        if !children.iter().any(|known| engine_name(known) == engine_name(engine)) {
            children.push(engine.to_string());
        }
    }
    let running = crew.children.iter().filter(|c| c.running && !interrupted(&c.identity)).count();
    (!children.is_empty() || running > 0).then(|| EngineStack { main: main.to_string(), children, running })
}

impl EngineStack {
    /// Les moteurs des enfants autres que le principal.
    fn others(&self) -> impl Iterator<Item = &str> {
        let main = engine_name(&self.main);
        self.children.iter().map(String::as_str).filter(move |e| engine_name(e) != main)
    }

    /// Les logos visibles : le principal, puis au plus deux autres.
    pub fn shown(&self) -> Vec<&str> {
        std::iter::once(self.main.as_str()).chain(self.others()).take(STACK_MAX).collect()
    }

    /// Les moteurs des enfants qui ne tiennent pas dans la pile.
    pub fn overflow(&self) -> usize {
        self.others().count().saturating_sub(STACK_MAX - 1)
    }

    /// Le nom accessible et l'aide : rôle du principal, moteurs des enfants, décompte, excédent.
    pub fn spoken(&self) -> String {
        let main = engine_name(&self.main);
        let mut parts = vec![tr_format!("Main engine: {main}", "Moteur principal : {main}")];
        if !self.children.is_empty() {
            let names = self.children.iter().map(|e| engine_name(e)).collect::<Vec<_>>().join(", ");
            parts.push(tr_format!("Subagent engines: {names}", "Moteurs des sous-agents : {names}"));
        }
        parts.extend(self.running_text());
        match self.overflow() {
            0 => {}
            1 => parts.push(tr("1 more engine not shown", "1 autre moteur non affiché").into()),
            n => parts.push(tr_format!("{n} more engines not shown", "{n} autres moteurs non affichés")),
        }
        parts.join(" · ")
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
type Stamp = (u64, i64, usize, i64, i64, bool);

/// Les enfants de chaque session, relus seulement quand son journal ou son état change.
#[derive(Default)]
pub(crate) struct CrewCache {
    slots: RefCell<HashMap<String, (Stamp, Rc<Crew>)>>,
    /// Les relectures faites (preuve qu'une frame ne relit rien).
    #[cfg(test)]
    reads: Cell<usize>,
}

impl CrewCache {
    /// Les enfants du dernier tour de `id` ; `None` sans journal au store.
    pub(crate) fn get(&self, s: &AgentsStore, id: &str) -> Option<Rc<Crew>> {
        let entries = &s.logs.get(id)?.entries;
        let (first, last) = (entries.first()?.seq, entries.last()?.seq);
        let busy = matches!(s.tasks.get(id).map(|t| t.state), Some(TaskState::Running | TaskState::Starting));
        let stamp = (s.epoch, s.transcript_revision(id), entries.len(), first, last, busy);
        if let Some((known, crew)) = self.slots.borrow().get(id)
            && *known == stamp
        {
            return Some(crew.clone());
        }
        #[cfg(test)]
        self.reads.set(self.reads.get() + 1);
        let read = Rc::new(crew(id, entries, busy));
        self.slots.borrow_mut().insert(id.to_string(), (stamp, read.clone()));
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
    let crew = cache.get(s, id)?;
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

/// Le moteur d'une carte de Studio, ou sa pile, à la place et à la force de T3 Code.
pub(crate) fn logos(id: &str, main: &str, stack: Option<&EngineStack>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let Some(stack) = stack else {
        return div().flex_none().opacity(0.6).child(provider_icon(main, 14.0, t.fg_muted, cx)).into_any_element();
    };
    let spoken: SharedString = stack.spoken().into();
    let shown = stack.shown();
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
