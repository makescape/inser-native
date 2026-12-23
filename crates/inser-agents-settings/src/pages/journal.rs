//! Page « Journal » (`settings/JournalPage.tsx`, lot 5, AC-5.2 ; JRN-A01) : le journal du harness
//! (`harness_journal`), toutes les sessions ou une seule, du plus récent au plus ancien, par pages
//! de 100 avec « Plus ancien » (une page qui ne donne qu'un ou deux tours en lit quelques autres,
//! en nombre borné). Trois vues : « Tours » (par défaut) replie chaque tour en une ligne (heure,
//! consigne, état, durée, refus, motif d'un échec), dépliable en étapes utiles puis en
//! événements techniques ; « Problèmes » ne garde que les échecs, interruptions et refus ;
//! « Tous les événements » montre chaque événement sur une ligne. Un en-tête par suite de lignes
//! d'une même session (aucun quand une session est choisie). Le regroupement est fait par
//! `inser_agents::settings::journal_turns` ; la page ne fait qu'afficher. Un clic sur un
//! événement montre sa charge complète. Ce texte vient de la machine et de modèles : il est
//! affiché comme texte, échappé (US90), jamais interprété. Les lignes loin de l'écran ne sont
//! pas dessinées (`content-visibility` de l'original) : elles gardent la hauteur mesurée à leur
//! dernier rendu.
//!
//! JRN-A02 : pages de 500 événements ; le regroupement est gardé en cache et refait seulement
//! quand les événements lus, l'état des sessions (`AgentsStore.tasks`), la vue ou la langue
//! changent ; un tour déplié ne construit qu'une tranche bornée de ses lignes, puis « Afficher
//! la suite ». Pendant une relecture, les lignes montrées (et leur focus) restent.
//!
//! JRN-A03 : une session qui commence un tour après la lecture n'est pas dite au travail sur
//! son dernier tour lu, neutre jusqu'à la relecture de la première page ; au dernier « Afficher
//! la suite », le focus va à la première ligne nouvelle.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use inser_agents::derive::by_activity;
use inser_agents::harness::{JournalEvent, TaskState, TaskView, escape_invisible_json, escape_invisible_text};
use inser_agents::now_ms;
use inser_agents::settings::follow::{clock, session_of};
use inser_agents::settings::journal::{JournalFilter, JournalPages};
use inser_agents::settings::journal_turns::{
    Grouping, Head, JOURNAL_FILL, JournalItem, JournalView, Step, TURN_SLICE, Turn, TurnState, cut_payload, error_text, event_key, event_summary,
    header_day, journal_items, local_day, problems_empty, prompt_text, show_more, state_label, technical_toggle, turn_meta, turn_name,
};
use inser_agents::settings::session_link::side_of;
use inser_agents::store::AgentsStore;
use inser_agents::zone::{LocalZone, to_local};
use inser_agents_ui::widgets::settings_ui::{FieldSelect, SelectOption, WithFocus, clickable_row, focusable, group, page_head, pending, selectable};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::tokens::Tokens;
use inser_ui::typography::{self, Typography as _};

use super::approvals::{journal_state, older_button, reload_button};
use crate::roles;

/// Nom d'une tâche dans la liste : le titre de sa session, « · chat latéral » pour un chat latéral.
pub fn session_label(store: &AgentsStore, id: &str) -> String {
    let s = session_of(side_of(store), id);
    let title = if store.tasks.contains_key(&s.id) { store.title_of(&s.id) } else { s.id.clone() };
    if s.side { tr_format!("{title} · side chat", "{title} · chat latéral") } else { title }
}

/// Les choix du champ Session : toutes, puis les sessions de la liste (la plus active d'abord),
/// puis les chats latéraux (lus avec leur session mère, par leur nom).
pub fn session_options(store: &AgentsStore) -> Vec<(String, String)> {
    let listed: Vec<TaskView> = store.listed_tasks().into_iter().cloned().collect();
    let sessions = by_activity(&listed, |id| store.logs.get(id).map(|l| l.entries.as_slice()));
    let mut out = vec![(String::new(), tr("All sessions", "Toutes les sessions").to_string())];
    out.extend(sessions.iter().map(|t| (t.task_id.clone(), session_label(store, &t.task_id))));
    out.extend(
        store
            .catalog
            .iter()
            .filter(|(id, e)| e.side.is_some() && store.tasks.contains_key(*id))
            .map(|(id, _)| (id.clone(), session_label(store, id))),
    );
    out
}

/// « 3 événements ».
pub fn event_count(n: usize) -> String {
    tr_format!("{n} event{}", "{n} événement{}", if n > 1 || (n == 0 && !is_fr()) { "s" } else { "" })
}

/// Ce que dit un journal vide.
pub fn journal_empty(filtered: bool) -> &'static str {
    if filtered { tr("No events for this session.", "Aucun événement pour cette session.") } else { tr("The log is empty.", "Le journal est vide.") }
}

/// La charge d'un événement, en JSON indenté (affichée comme texte). Les caractères ambigus
/// (marques de direction ou de largeur nulle d'un nom de client MCP, par exemple) sont échappés
/// visiblement (US90), dans la forme du JSON, qui reste valide.
pub fn payload_text(e: &JournalEvent) -> String {
    let pretty = serde_json::to_string_pretty(&e.payload).unwrap_or_default();
    pretty.split('\n').map(escape_invisible_json).collect::<Vec<_>>().join("\n")
}

/// Le résumé d'une ligne, échappé comme dans le fil ; une charge coupée le dit.
pub fn summary_text(e: &JournalEvent) -> String {
    escape_invisible_text(&event_summary(e))
}

/// La charge a été coupée par le harness.
pub fn truncated(e: &JournalEvent) -> bool {
    cut_payload(e).is_some()
}

/// Une ligne mesurée est-elle assez loin de la fenêtre pour ne pas être dessinée ? Une marge
/// d'une hauteur de fenêtre au-dessus et au-dessous (le défilement a un rendu de retard).
pub fn far_from_view(top: f32, bottom: f32, viewport: f32) -> bool {
    bottom < -viewport || top > 2.0 * viewport
}

/// Date et heure locales complètes (« 04/12/2026 14:02:31 »).
fn full_date(ms: i64) -> String {
    if ms == 0 {
        return tr("Time not provided", "Heure non fournie").into();
    }
    to_local(&LocalZone, ms).format(tr("%b %-d, %Y %H:%M:%S", "%d/%m/%Y %H:%M:%S")).to_string()
}

/// L'heure d'une ligne (« — » si le harness ne l'a pas donnée).
fn time_of(ms: i64, now: i64) -> String {
    if ms == 0 { "—".into() } else { clock(ms, now) }
}

/// La couleur de l'état d'un tour : un échec en rouge, une interruption par l'arrêt de l'app en
/// orange ; un arrêt voulu ou un tour sans fin écrite restent discrets, comme un tour terminé.
fn state_color(state: TurnState, t: &Tokens) -> Hsla {
    match state {
        TurnState::Failed => t.diag_error.into(),
        TurnState::Interrupted => t.diag_warning.into(),
        TurnState::Running => t.fg_soft.into(),
        TurnState::Finished | TurnState::Stopped | TurnState::NoEnd | TurnState::Unknown => t.fg_faint.into(),
    }
}

/// Un bouton d'une ligne (« Afficher la suite ») : arrêt de Tab, Entrée / Espace l'activent ;
/// sa poignée de focus est gardée par son id.
fn action_row(id: SharedString, label: String, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let name: SharedString = label.clone().into();
    WithFocus::new(id.clone(), move |focus, _, cx| {
        focusable(div().id(id).test_support(), &focus, true, cx)
            .role(gpui_kit::Role::Button)
            .aria_label(name)
            .flex()
            .min_h(px(32.0))
            .w_full()
            .items_center()
            .px(px(28.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(t.group_hover))
            .on_click(on_click)
            .child(div().min_w_0().flex_1().text_role(typography::LABEL, cx).text_color(t.fg_soft).child(label))
            .into_any_element()
    })
    .into_any_element()
}

/// Ce dont dépend le regroupement : il n'est refait que si l'un d'eux change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GroupKey {
    revision: u64,
    view: JournalView,
    headers: bool,
    complete: bool,
    /// Les sessions qui travaillent sur leur dernier tour lu (`AgentsStore.tasks`), triées.
    working: Vec<String>,
    french: bool,
}

/// Les événements lus et leurs lignes, partagés avec le rendu.
type Snapshot = (Rc<Vec<JournalEvent>>, Rc<Vec<JournalItem>>);

/// Le regroupement gardé : les événements lus (copiés une fois par révision) et les lignes.
struct Grouped {
    key: GroupKey,
    events: Rc<Vec<JournalEvent>>,
    items: Rc<Vec<JournalItem>>,
}

/// L'en-tête d'une ligne dépliable : un bouton (`aria-expanded`, nom complet), arrêt de Tab,
/// Entrée / Espace ouvrent. Sa poignée de focus est gardée par son id : une liste relue ne
/// perd pas le focus. `take_focus` : le focus y va au rendu (une ligne qui remplace un bouton
/// disparu).
#[allow(clippy::too_many_arguments)]
fn disclosure(
    id: SharedString,
    name: SharedString,
    open: bool,
    nested: bool,
    take_focus: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    content: AnyElement,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    WithFocus::new(id.clone(), move |focus, window, cx| {
        if take_focus {
            let focus = focus.clone();
            window.defer(cx, move |w, cx| focus.focus(w, cx));
        }
        let row = focusable(div().id(id).test_support(), &focus, true, cx);
        let row = if nested {
            row.min_h(px(32.0)).w_full().px(px(6.0)).py(px(5.0)).rounded(px(6.0)).cursor_pointer().hover(move |s| s.bg(t.group_hover))
        } else {
            clickable_row(row, 44.0, 14.0, 8.0, cx)
        };
        row.role(gpui_kit::Role::Button)
            .aria_label(name)
            .aria_expanded(open)
            .flex()
            .items_start()
            .gap(px(10.0))
            .on_click(toggle)
            .child(
                div()
                    .mt(px(4.0))
                    .flex_none()
                    .text_color(t.fg_faint)
                    .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0))),
            )
            .child(content)
            .into_any_element()
    })
    .into_any_element()
}

/// La colonne de l'heure : au moins 92 px, sur une ligne ; elle grandit avec la taille du texte
/// au lieu de passer sur deux lignes ou d'être coupée.
fn time_cell(id: String, time: String, cx: &App) -> impl IntoElement + use<> {
    div().id(SharedString::from(id)).test_support().min_w(px(92.0)).flex_none().whitespace_nowrap().pt(px(1.0)).text_role(roles::MONO_CAPTION, cx).text_color(cx.tokens().fg_faint).child(time)
}

/// Laisser revenir à la ligne les codes d'erreur longs, puis signaler une éventuelle coupure.
/// Le nom accessible du tour garde le motif entier.
fn failure_reason(cx: &App) -> gpui_kit::Div {
    div().mt(px(2.0)).line_clamp(4).text_ellipsis().text_role(typography::DESCRIPTION, cx).text_color(cx.tokens().diag_error)
}

pub struct JournalPage {
    store: Entity<AgentsStore>,
    journal: Entity<JournalPages>,
    task_id: String,
    view: JournalView,
    /// Les lignes ouvertes : tours (`Turn::key`) et événements (`event_key`).
    open: HashSet<String>,
    /// Les tours dont les événements techniques sont montrés.
    technical: HashSet<String>,
    /// Les lignes construites d'un tour déplié, par tranche (`{clé}:steps`, `{clé}:technical`) ;
    /// absente : [`TURN_SLICE`].
    slices: HashMap<String, usize>,
    grouped: Option<Grouped>,
    /// Les regroupements faits (tests : le cache sert).
    regroupings: usize,
    measured_font_size: u8,
    /// Boîte de chaque ligne au dernier rendu, hors filet du groupe (coordonnées de la fenêtre).
    placed: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// La ligne (clé d'événement) qui prend le focus à son prochain rendu.
    focus_next: RefCell<Option<String>>,
    tabs_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl JournalPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        // Une page qui ne donne qu'un ou deux tours en lit d'autres, en nombre borné.
        let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify()), cx.observe(&journal, |_, _, cx| cx.notify())];
        Self {
            store,
            journal,
            task_id: String::new(),
            view: JournalView::default(),
            open: HashSet::new(),
            technical: HashSet::new(),
            slices: HashMap::new(),
            grouped: None,
            regroupings: 0,
            measured_font_size: inser_ui::InserTheme::get(cx).appearance.font_size,
            placed: Rc::default(),
            focus_next: RefCell::default(),
            tabs_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    /// Change la session lue (`""` : toutes).
    pub fn set_task(&mut self, task_id: String, cx: &mut Context<Self>) {
        self.task_id = task_id.clone();
        self.open.clear();
        self.technical.clear();
        self.slices.clear();
        self.placed.borrow_mut().clear();
        self.focus_next.borrow_mut().take();
        let filter = JournalFilter { kind: None, task_id: (!task_id.is_empty()).then_some(task_id) };
        self.journal.update(cx, |j, cx| j.set_filter(filter, cx));
        cx.notify();
    }

    /// Change la vue : les mêmes événements lus, regroupés autrement.
    pub fn set_view(&mut self, view: JournalView, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            self.placed.borrow_mut().clear();
            self.focus_next.borrow_mut().take();
            cx.notify();
        }
    }

    /// Les événements lus et leurs lignes, regroupés à nouveau seulement si les événements, l'état
    /// des sessions, la vue ou la langue ont changé. `None` tant que rien n'est lu.
    fn grouped(&mut self, cx: &App) -> Option<Snapshot> {
        let filtered = !self.task_id.is_empty();
        let j = self.journal.read(cx);
        // Au travail sur le tour lu : une session qui a commencé un tour depuis la lecture ne
        // l'est pas (JRN-A03), son dernier tour lu reste neutre jusqu'à la relecture.
        let mut working: Vec<String> = self
            .store
            .read(cx)
            .tasks
            .values()
            .filter(|t| matches!(t.state, TaskState::Starting | TaskState::Running) && !j.turn_changed(&t.task_id))
            .map(|t| t.task_id.clone())
            .collect();
        working.sort();
        let events = j.events.as_ref()?;
        let key = GroupKey { revision: j.revision, view: self.view, headers: !filtered, complete: !j.more, working, french: is_fr() };
        if let Some(g) = self.grouped.as_ref().filter(|g| g.key == key) {
            return Some((g.events.clone(), g.items.clone()));
        }
        let events = match self.grouped.as_ref().filter(|g| g.key.revision == key.revision) {
            Some(g) => g.events.clone(),
            None => Rc::new(events.clone()),
        };
        let working = key.working.clone();
        let is_working = move |task: &str| working.binary_search_by(|w| w.as_str().cmp(task)).is_ok();
        let grouping = Grouping { headers: key.headers, complete: key.complete, day_of: &local_day, working: &is_working };
        let items = Rc::new(journal_items(&events, self.view, &grouping));
        self.regroupings += 1;
        self.grouped = Some(Grouped { key, events: events.clone(), items: items.clone() });
        Some((events, items))
    }

    /// « Afficher la suite » d'une tranche d'un tour déplié. Le dernier disparaît : le focus va
    /// à la première ligne nouvelle (`first_new`, sa clé d'événement).
    fn more_of(&self, slice: String, left: usize, first_new: String, cx: &mut Context<Self>) -> AnyElement {
        let id = SharedString::from(format!("journal-more-{slice}"));
        let on_click = cx.listener(move |this, _: &ClickEvent, _, cx| {
            *this.slices.entry(slice.clone()).or_insert(TURN_SLICE) += TURN_SLICE;
            if left <= TURN_SLICE {
                *this.focus_next.borrow_mut() = Some(first_new.clone());
            }
            cx.notify();
        });
        action_row(id, show_more(left), on_click, cx)
    }

    fn toggler(set: fn(&mut Self) -> &mut HashSet<String>, key: String, cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            // Une ligne qui se referme, même hors écran, doit être remesurée sans son détail.
            this.placed.borrow_mut().remove(&key);
            let set = set(this);
            if !set.remove(&key) {
                set.insert(key.clone());
            }
            cx.notify();
        })
    }

    fn tab_button(&self, view: JournalView, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let on = self.view == view;
        let label = view.label();
        div()
            .id(SharedString::from(format!("agents-journal-tab-{view:?}")))
            .test_support()
            .role(gpui_kit::Role::Tab)
            .aria_label(label)
            .aria_selected(on)
            .flex()
            .control(Control::LG, (26.0, 6.0), cx)
            .items_center()
            .whitespace_nowrap()
            .px(px(12.0))
            .text_role(typography::TAB, cx)
            .cursor_pointer()
            .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
            .when(!on, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
            .on_click(cx.listener(move |this, _, w, cx| {
                w.focus(&this.tabs_focus, cx);
                this.set_view(view, cx);
            }))
            .child(label)
            .into_any_element()
    }

    /// « Tours · Problèmes · Tous les événements » : une liste d'onglets, ← → pour passer de l'un à l'autre.
    fn tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent = cx.tokens().accent;
        div()
            .id("agents-journal-tabs")
            .role(gpui_kit::Role::TabList)
            .aria_label(tr("Log view", "Vue du journal"))
            .track_focus(&self.tabs_focus)
            .focus_visible(move |s| s.rounded(px(6.0)).shadow(vec![focus_ring(accent)]))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let step: isize = match e.keystroke.key.as_str() {
                    "left" => -1,
                    "right" => 1,
                    _ => return,
                };
                cx.stop_propagation();
                let views = JournalView::EVERY;
                let at = views.iter().position(|v| *v == this.view).unwrap_or(0) as isize;
                this.set_view(views[(at + step).rem_euclid(views.len() as isize) as usize], cx);
            }))
            // 2 px de marge pour l'anneau intérieur, rendus par des marges négatives.
            .p(px(2.0))
            .mx(px(-2.0))
            .mb(px(12.0))
            .flex()
            .flex_wrap()
            .gap(px(4.0))
            .children(JournalView::EVERY.map(|v| self.tab_button(v, cx)))
            .into_any_element()
    }

    /// L'en-tête d'une suite de lignes d'une session : son nom, et le jour quand il change.
    fn header(&self, index: usize, task_id: &str, day: Option<String>, labels: &[(String, String)], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label = labels
            .iter()
            .find(|(id, _)| id == task_id)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| session_label(self.store.read(cx), task_id));
        let label = escape_invisible_text(&label);
        let name: SharedString = match &day {
            Some(day) => format!("{label} · {day}").into(),
            None => label.clone().into(),
        };
        div()
            .id(SharedString::from(format!("journal-header-{index}")))
            .test_support()
            .role(gpui_kit::Role::Heading)
            .aria_label(name)
            .flex()
            .items_baseline()
            .gap(px(8.0))
            .px(px(14.0))
            .pt(px(10.0))
            .pb(px(6.0))
            .child(div().min_w_0().flex_1().truncate().text_role(typography::SECTION_HEADER, cx).text_color(t.fg_muted).child(label))
            .when_some(day, |d, day| d.child(div().flex_none().whitespace_nowrap().text_role(typography::CAPTION, cx).text_color(t.fg_faint).child(day)))
            .into_any_element()
    }

    /// Une ligne d'événement, sur un étage : heure, type (ou étape), résumé ; un clic montre sa
    /// charge complète.
    fn event_row(&self, e: &JournalEvent, step: Option<Step>, nested: bool, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let key = event_key(e);
        let open = self.open.contains(&key);
        let time = time_of(e.ts_ms, now);
        let summary = summary_text(e);
        let label: SharedString = match step {
            Some(s) => s.label().into(),
            None => e.kind.clone().into(),
        };
        let name: SharedString = format!("{time} · {label} · {summary}").into();
        let label_cell = match step {
            Some(s) => div().flex_none().whitespace_nowrap().text_role(typography::LABEL, cx).text_color(if s == Step::Denied || s == Step::Failed { t.diag_error } else { t.fg_muted }),
            None => div().flex_none().text_role(roles::MONO, cx).text_color(t.fg_muted),
        };
        let content = div()
            .flex()
            .min_w_0()
            .flex_1()
            .gap(px(10.0))
            .items_start()
            .child(time_cell(format!("journal-time-{key}"), time, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .min_w_0()
                    .flex_1()
                    .items_baseline()
                    .gap_x(px(8.0))
                    .child(label_cell.child(label))
                    .child(div().min_w(px(40.0)).flex_1().truncate().text_role(typography::LABEL, cx).text_color(t.fg).child(summary)),
            )
            .into_any_element();
        let id = SharedString::from(format!("journal-event-{key}"));
        // La première ligne d'une tranche montrée par le dernier « Afficher la suite ».
        let take_focus = self.focus_next.borrow_mut().take_if(|k| *k == key).is_some();
        let head = disclosure(id, name, open, nested, take_focus, Self::toggler(|p| &mut p.open, key, cx), content, cx);
        div().child(head).when(open, |d| d.child(self.payload(e, nested, cx))).into_any_element()
    }

    /// La charge complète d'un événement : `seq`, type, tâche, tour, date, puis le JSON.
    fn payload(&self, e: &JournalEvent, nested: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let mono = |label: &'static str, value: String| div().flex().gap(px(4.0)).child(label).child(div().text_color(t.fg_soft).child(value));
        div()
            .px(px(if nested { 6.0 } else { 14.0 }))
            .pb(px(12.0))
            .pl(px(if nested { 28.0 } else { 38.0 }))
            .child(
                div()
                    .mb(px(6.0))
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.0))
                    .gap_y(px(2.0))
                    .text_role(roles::MONO_CAPTION, cx)
                    .text_color(t.fg_muted)
                    .child(mono("seq", e.seq.to_string()))
                    .child(mono(tr("type", "type"), e.kind.clone()))
                    .child(mono("session", e.task_id.clone()))
                    .when_some(e.turn, |d, turn| d.child(mono(tr("turn", "tour"), turn.to_string())))
                    .child(div().text_color(t.fg_soft).child(full_date(e.ts_ms))),
            )
            .when(truncated(e), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("journal-truncated-{}", event_key(e))))
                        .role(gpui_kit::Role::Label)
                        .aria_label(tr(
                            "The harness truncated the payload to 4,096 characters. The content is shown as received.",
                            "Charge coupée par le harness à 4096 caractères : la voici telle qu'il l'a envoyée.",
                        ))
                        .mb(px(6.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.fg_muted)
                        .child(tr(
                            "The harness truncated the payload to 4,096 characters. The content is shown as received.",
                            "Charge coupée par le harness à 4096 caractères : la voici telle qu'il l'a envoyée.",
                        )),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!("journal-payload-{}", event_key(e))))
                    .test_support()
                    .max_h(px(384.0))
                    .overflow_y_scroll()
                    .rounded(px(8.0))
                    .bg(t.panel)
                    .p(px(10.0))
                    .text_role(typography::CODE_BLOCK, cx)
                    .text_color(t.fg_soft)
                    // Sélectionnable (`select-text`), affiché comme texte.
                    .child(selectable(SharedString::from(format!("journal-payload-text-{}", event_key(e))), &payload_text(e), cx)),
            )
            .into_any_element()
    }

    /// Une ligne de tour : heure, consigne, état, durée, refus ; le motif d'un échec dessous.
    /// Ouverte : ses étapes utiles, puis « Afficher les N événements techniques », chacune par
    /// tranche de [`TURN_SLICE`] lignes avec « Afficher la suite ». `reading` : une lecture est en
    /// cours (un début manquant peut encore arriver).
    fn turn_row(&self, turn: &Turn, events: &[JournalEvent], now: i64, reading: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let open = self.open.contains(&turn.key);
        let time = time_of(turn.ts_ms, now);
        let name: SharedString = turn_name(turn, &time, reading).into();
        let meta = turn_meta(turn).join(" · ");
        let error = error_text(turn);
        let content = div()
            .flex()
            .min_w_0()
            .flex_1()
            .gap(px(10.0))
            .items_start()
            .child(time_cell(format!("journal-time-{}", turn.key), time, cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        // Une ligne ; à l'étroit (texte agrandi, colonne étroite), l'état et la
                        // durée passent dessous au lieu de déborder.
                        div()
                            .flex()
                            .flex_wrap()
                            .min_w_0()
                            .items_baseline()
                            .gap_x(px(8.0))
                            .child(
                                div()
                                    .min_w(px(40.0))
                                    .flex_1()
                                    .truncate()
                                    .text_role(typography::LABEL, cx)
                                    .text_color(if turn.head == Head::Read { t.fg } else { t.fg_muted })
                                    .child(prompt_text(turn, reading)),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("journal-state-{}", turn.key)))
                                    .test_support()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_role(typography::CAPTION, cx)
                                    .text_color(state_color(turn.state, &t))
                                    .child(state_label(turn.state)),
                            )
                            .when(!meta.is_empty(), |d| {
                                d.child(div().min_w_0().truncate().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(meta))
                            }),
                    )
                    .when_some(error, |d, e| d.child(failure_reason(cx).child(e))),
            )
            .into_any_element();
        let id = SharedString::from(format!("journal-turn-{}", turn.key));
        let head = disclosure(id, name, open, false, false, Self::toggler(|p| &mut p.open, turn.key.clone(), cx), content, cx);
        if !open {
            return div().child(head).into_any_element();
        }
        let shown = self.technical.contains(&turn.key);
        let n = turn.technical.len();
        let slice = |name: &str| self.slices.get(&format!("{}:{name}", turn.key)).copied().unwrap_or(TURN_SLICE);
        let (steps_max, technical_max) = (slice("steps"), slice("technical"));
        let mut steps: Vec<AnyElement> = turn.steps.iter().take(steps_max).map(|(step, i)| self.event_row(&events[*i], Some(*step), true, now, cx)).collect();
        if turn.steps.len() > steps_max {
            steps.push(self.more_of(format!("{}:steps", turn.key), turn.steps.len() - steps_max, event_key(&events[turn.steps[steps_max].1]), cx));
        }
        let mut technical: Vec<AnyElement> = Vec::new();
        if shown {
            technical.extend(turn.technical.iter().take(technical_max).map(|i| self.event_row(&events[*i], None, true, now, cx)));
            if n > technical_max {
                technical.push(self.more_of(format!("{}:technical", turn.key), n - technical_max, event_key(&events[turn.technical[technical_max]]), cx));
            }
        }
        let toggle = (n > 0).then(|| {
            let label = technical_toggle(n, shown);
            let content = div().min_w_0().flex_1().text_role(typography::LABEL, cx).text_color(t.fg_soft).child(label.clone()).into_any_element();
            let id = SharedString::from(format!("journal-technical-{}", turn.key));
            disclosure(id, label.into(), shown, true, false, Self::toggler(|p| &mut p.technical, turn.key.clone(), cx), content, cx)
        });
        div()
            .child(head)
            .child(
                div()
                    .pl(px(32.0))
                    .pr(px(8.0))
                    .pb(px(8.0))
                    .when(steps.is_empty(), |d| {
                        d.child(div().px(px(6.0)).py(px(5.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("No notable step read.", "Aucune étape notable lue.")))
                    })
                    .children(steps)
                    .children(toggle)
                    .children(technical),
            )
            .into_any_element()
    }
}

impl Render for JournalPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let now = now_ms();
        let viewport = f32::from(window.viewport_size().height);
        let (options, labels): (Vec<SelectOption>, Vec<(String, String)>) = {
            let store = self.store.read(cx);
            let opts = session_options(store);
            (opts.iter().map(|(v, l)| SelectOption::new(v.clone(), l.clone())).collect(), opts)
        };
        let (count, more, reading) = {
            let j = self.journal.read(cx);
            (j.events.as_ref().map(Vec::len), j.more, j.reading())
        };
        let filtered = !self.task_id.is_empty();
        let font_size = inser_ui::InserTheme::get(cx).appearance.font_size;
        if self.measured_font_size != font_size {
            self.measured_font_size = font_size;
            self.placed.borrow_mut().clear();
        }
        let mut rows = Vec::new();
        let body: Vec<AnyElement> = match journal_state(&self.journal, cx) {
            Some(state) => vec![state],
            None => match self.grouped(cx) {
                None => vec![pending(journal_empty(filtered), cx)],
                Some((list, _)) if list.is_empty() => vec![pending(journal_empty(filtered), cx)],
                Some((list, items)) => {
                    if items.is_empty() {
                        vec![pending(problems_empty(more), cx)]
                    } else {
                        items
                            .iter()
                            .enumerate()
                            .map(|(i, item)| {
                                let key = match item {
                                    JournalItem::Header { .. } => format!("header-{i}"),
                                    JournalItem::Turn(turn) => turn.key.clone(),
                                    JournalItem::Event(e) => event_key(&list[*e]),
                                };
                                // Loin de l'écran et fermée : une boîte vide de la hauteur mesurée.
                                if !self.open.contains(&key)
                                    && let Some(b) = self.placed.borrow().get(&key).copied()
                                    && far_from_view(f32::from(b.top()), f32::from(b.bottom()), viewport)
                                {
                                    rows.push((key, true));
                                    return div().h(b.size.height).into_any_element();
                                }
                                rows.push((key, false));
                                match item {
                                    JournalItem::Header { task_id, day } => self.header(i, task_id, header_day(*day, now), &labels, cx),
                                    JournalItem::Turn(turn) => self.turn_row(turn, &list, now, reading, cx),
                                    JournalItem::Event(e) => self.event_row(&list[*e], None, false, now, cx),
                                }
                            })
                            .collect()
                    }
                }
            },
        };
        let this = cx.entity().downgrade();
        let select = FieldSelect::new("agents-journal-task", options, Some(self.task_id.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            let _ = this.update(cx, |p, cx| p.set_task(value, cx));
        });
        div()
            .child(page_head(
                tr("Log", "Journal"),
                tr(
                    "The harness records events for each session, newest first, one turn per line. Open a turn for its steps.",
                    "Les événements écrits par le harness pour chaque session, du plus récent au plus ancien, un tour par ligne. Ouvrir un tour montre ses étapes.",
                ),
                Some(reload_button("journal-reload", &self.journal, cx)),
                cx,
            ))
            .child(
                div()
                    .mb(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().flex_none().text_role(typography::LABEL, cx).text_color(t.fg_soft).child("Session"))
                    .child(div().min_w_0().flex_1().child(select))
                    .when_some(count, |d, n| {
                        d.child(div().flex_none().whitespace_nowrap().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(event_count(n)))
                    }),
            )
            .child(self.tabs(cx))
            .child({
                // Les lignes posées, dans l'ordre : leur place pour le rendu suivant.
                let placed = self.placed.clone();
                group(body, cx).on_children_prepainted(move |bounds, window, _| {
                    if bounds.len() != rows.len() {
                        return;
                    }
                    let mut placed = placed.borrow_mut();
                    let mut redraw = false;
                    for (i, ((key, spacer), mut b)) in rows.iter().zip(bounds).enumerate() {
                        // group() borde le parent de chaque ligne sauf la première. Seul
                        // l'intérieur sera remplacé, sinon le filet s'ajoute à chaque rendu.
                        if i > 0 {
                            b.origin.y += px(1.0);
                            b.size.height -= px(1.0);
                        }
                        if !spacer {
                            placed.insert(key.clone(), b);
                        } else if let Some(row) = placed.get_mut(key) && row.size.width == b.size.width {
                            // L'espace ne donne qu'une position, jamais une nouvelle hauteur.
                            row.origin = b.origin;
                            // Un saut a dépassé la marge : ne pas attendre un autre geste.
                            redraw |= row.bottom() > px(0.0) && row.top() < px(viewport);
                        } else {
                            // La largeur utile du panneau a changé : remesurer le texte.
                            placed.remove(key);
                            redraw = true;
                        }
                    }
                    if redraw {
                        window.request_animation_frame();
                    }
                })
            })
            .children(older_button(&self.journal, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(payload: serde_json::Value) -> JournalEvent {
        JournalEvent {
            seq: 3,
            ts_ms: 0,
            task_id: "desk-1".into(),
            turn: Some(2),
            kind: "turn.ended".into(),
            payload: payload.as_object().cloned().unwrap_or_default(),
        }
    }

    mod vue {
        use super::super::*;
        use std::sync::{Arc, Mutex};

        use futures::FutureExt as _;
        use gpui_kit::test::{ElementSnapshot, TestWindowExt as _};
        use gpui_kit::{TestAppContext, VisualTestContext};
        use inser_agents::harness::{EventSink, HarnessClient, HarnessFuture, HarnessTransport, JournalCall, set_harness_client};
        use inser_agents::harness::Subscription as HarnessSubscription;
        use inser_core::i18n::{Language, with_language};
        use serde_json::{Value, json};

        use crate::test_support::fresh;

        const A: &str = "desk-1795940000000-aaaaaa";

        /// Une réponse retenue, et de quoi la rendre.
        type Held = (futures::channel::oneshot::Sender<Result<Value, String>>, Result<Value, String>);

        /// Les réponses retenues : `budget` lectures encore servies tout de suite (`None` : toutes),
        /// les autres attendent [`Fake::release`].
        #[derive(Clone, Default)]
        struct Gate {
            budget: Arc<Mutex<Option<usize>>>,
            held: Arc<Mutex<Vec<Held>>>,
            calls: Arc<Mutex<usize>>,
        }

        /// Un faux harness qui ne sert que le journal (le plus récent d'abord), modifiable.
        #[derive(Clone)]
        struct Fake(Arc<Mutex<Vec<JournalEvent>>>, Gate);

        impl Fake {
            /// Les `n` lectures suivantes servies tout de suite, les autres retenues.
            fn hold_after(&self, n: usize) {
                *self.1.budget.lock().unwrap() = Some(n);
            }

            /// Sert les réponses retenues, puis toutes les suivantes, jusqu'à la fin des lectures.
            fn release(&self, cx: &mut VisualTestContext) {
                *self.1.budget.lock().unwrap() = None;
                loop {
                    let held: Vec<_> = std::mem::take(&mut *self.1.held.lock().unwrap());
                    if held.is_empty() {
                        break;
                    }
                    for (tx, result) in held {
                        let _ = tx.send(result);
                    }
                    settle(cx);
                }
            }

            /// Les lectures du journal reçues.
            fn calls(&self) -> usize {
                *self.1.calls.lock().unwrap()
            }

            fn waiting(&self) -> usize {
                self.1.held.lock().unwrap().len()
            }
        }

        impl HarnessTransport for Fake {
            fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
                let result = match method {
                    "harness_journal" => serde_json::from_value::<JournalCall>(params).map_err(|e| e.to_string()).map(|call| {
                        let events = self.0.lock().unwrap();
                        let page: Vec<&JournalEvent> = events
                            .iter()
                            .filter(|e| call.task_id.as_ref().is_none_or(|t| &e.task_id == t))
                            .filter(|e| call.before_seq.is_none_or(|b| e.seq < b))
                            .take(call.limit as usize)
                            .collect();
                        serde_json::to_value(page).unwrap_or(Value::Null)
                    }),
                    other => Err(format!("méthode inconnue : {other}")),
                };
                *self.1.calls.lock().unwrap() += 1;
                let mut budget = self.1.budget.lock().unwrap();
                match budget.as_mut() {
                    Some(0) => {
                        let (tx, rx) = futures::channel::oneshot::channel();
                        self.1.held.lock().unwrap().push((tx, result));
                        rx.map(|r| r.unwrap_or_else(|_| Err("abandonné".to_string()))).boxed()
                    }
                    Some(n) => {
                        *n -= 1;
                        async move { result }.boxed()
                    }
                    None => async move { result }.boxed(),
                }
            }

            fn subscribe(&self, _sink: EventSink) -> HarnessFuture<HarnessSubscription> {
                async { Err("pas d'abonnement".to_string()) }.boxed()
            }
        }

        fn ev(seq: i64, turn: Option<i64>, kind: &str, payload: Value) -> JournalEvent {
            JournalEvent { seq, ts_ms: now_ms() - 60_000 + seq * 100, task_id: A.into(), turn, kind: kind.into(), payload: payload.as_object().cloned().unwrap_or_default() }
        }

        /// Une session : sa création, un tour terminé (11 événements), un tour en échec avec un refus.
        fn journal() -> Vec<JournalEvent> {
            let t1 = Some(1);
            let t2 = Some(2);
            let mut events = vec![
                ev(1, None, "task.created", json!({"repo": "/src/app", "base": "0123456789"})),
                ev(10, t1, "turn.started", json!({"consigne": "Corrige le test"})),
                ev(11, t1, "turn.prompt_accepted", json!({})),
                ev(12, t1, "engine.codex.tools", json!({})),
                ev(13, t1, "tool.requested", json!({"name": "run_code", "input": {"code": "ls"}})),
                ev(14, t1, "permission.decided", json!({"by": "policy", "decision": {"decision": "allow"}})),
                ev(15, t1, "kernel.exec", json!({"code": "ls"})),
                ev(16, t1, "kernel.result", json!({"status": "ok"})),
                ev(17, t1, "engine.message", json!({"text": "Fait."})),
                ev(18, t1, "kernel.snapshot", json!({})),
                ev(19, t1, "checkpoint.created", json!({"commit": "95d2d976aa", "changes": []})),
                ev(20, t1, "turn.finished", json!({"executed": 1, "denied": 0})),
                ev(30, t2, "turn.started", json!({"consigne": "Écris le fichier"})),
                ev(31, t2, "permission.decided", json!({"by": "policy", "decision": {"decision": "deny"}, "key": "host:fs.write"})),
                ev(32, t2, "turn.failed", json!({"error": "quota dépassé"})),
            ];
            events.reverse();
            events
        }

        fn settle(cx: &mut VisualTestContext) {
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update(|w, _| w.refresh());
                cx.run_until_parked();
            }
        }

        fn connect(cx: &mut TestAppContext, events: Vec<JournalEvent>) -> Fake {
            let store = fresh(cx);
            let fake = Fake(Arc::new(Mutex::new(events)), Gate::default());
            cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(fake.clone()))));
            store.update(cx, |s, _| s.connected = true);
            fake
        }

        fn page(cx: &mut TestAppContext, events: Vec<JournalEvent>) -> (Entity<JournalPage>, Fake, VisualTestContext) {
            let fake = connect(cx, events);
            let (page, vcx) = cx.add_window_view(JournalPage::new);
            let mut vcx = vcx.clone();
            vcx.simulate_resize(gpui_kit::size(px(1280.0), px(4000.0)));
            settle(&mut vcx);
            (page, fake, vcx)
        }

        fn find(cx: &mut VisualTestContext, id: &str) -> Option<ElementSnapshot> {
            let id = id.to_string();
            cx.update(|w, cx| {
                w.render_frame(cx);
                let all = w.find_all(SharedString::from(id.clone()));
                assert!(all.len() <= 1, "{id} : identifiant présent une seule fois");
                all.into_iter().next()
            })
        }

        fn click(cx: &mut VisualTestContext, id: &str) {
            let id = id.to_string();
            cx.update(|w, cx| w.click(SharedString::from(id), cx));
            settle(cx);
        }

        fn key_of(events: &[JournalEvent], seq: i64) -> String {
            event_key(events.iter().find(|e| e.seq == seq).unwrap())
        }

        // Comme le panneau des réglages, le parent porte le défilement, pas le Journal.
        struct Panel {
            page: Entity<JournalPage>,
            scroll: gpui_kit::ScrollHandle,
        }

        impl Render for Panel {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().id("panel").test_support().size_full().overflow_y_scroll().track_scroll(&self.scroll).child(
                    div().w_full().max_w(px(768.0)).px(px(24.0)).child(self.page.clone()),
                )
            }
        }

        fn scrolling(cx: &mut TestAppContext) -> (Entity<JournalPage>, gpui_kit::ScrollHandle, VisualTestContext) {
            let now = now_ms();
            let events = (1..=326).rev().map(|seq| {
                let mut e = ev(seq, Some((seq - 1) * 20 / 326 + 1), "engine.message", json!({"text": "Étape"}));
                e.ts_ms = now;
                if seq <= 100 {
                    e.task_id = "desk-b".into();
                }
                e
            }).collect();
            connect(cx, events);
            let scroll = gpui_kit::ScrollHandle::new();
            let (panel, vcx) = cx.add_window_view(|w, cx| Panel { page: cx.new(|cx| JournalPage::new(w, cx)), scroll: scroll.clone() });
            let page = panel.read_with(vcx, |panel, _| panel.page.clone());
            vcx.simulate_resize(gpui_kit::size(px(1400.0), px(900.0)));
            page.update(vcx, |p, cx| p.set_view(JournalView::All, cx));
            settle(vcx);
            (page, scroll, vcx.clone())
        }

        #[gpui_kit::test]
        fn defilement_hauteurs_stables(cx: &mut TestAppContext) {
            let (page, scroll, mut vcx) = scrolling(cx);
            let heights = |vcx: &VisualTestContext| page.read_with(vcx, |p, _| {
                let b = p.placed.borrow();
                (b["header-0"].size.height, b["header-227"].size.height, b["1:desk-b:engine.message"].size.height, scroll.max_offset().y)
            });
            let before = heights(&vcx);
            assert!(before.3 > px(14000.0));
            assert!(vcx.update(|w, _| w.try_find("journal-event-1:desk-b:engine.message").is_none()), "la fin est virtualisée");
            for _ in 0..8 {
                vcx.update(|w, cx| w.render_frame(cx));
            }
            assert_eq!(heights(&vcx), before, "les entêtes, les événements et la portée restent stables");
            for delta in [-380.0, -420.0].into_iter().cycle().take(40) {
                vcx.update(|w, cx| w.scroll("panel", gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.0), px(delta))), cx));
            }
            assert_eq!(heights(&vcx), before);
            eprintln!("JRN-A05 · hauteurs et portée avant/après 40 gestes : {before:?} / {:?}", heights(&vcx));
            assert!(vcx.update(|w, _| w.find("journal-event-1:desk-b:engine.message").visible()));
        }

        #[gpui_kit::test]
        fn defilement_grands_sauts_au_repos(cx: &mut TestAppContext) {
            let (page, scroll, mut vcx) = scrolling(cx);
            let max = scroll.max_offset().y;
            for offset in [max / 2.0, max, px(0.0)] {
                scroll.set_offset(gpui_kit::point(px(0.0), -offset));
                vcx.update(|w, cx| {
                    w.render_frame(cx);
                    // Aucun autre geste : ne livrer que les trames demandées par la vue.
                    if w.simulate_next_frame(cx) > 0 {
                        w.render_frame(cx);
                    }
                    assert_eq!(w.simulate_next_frame(cx), 0, "pas de boucle au repos");
                    let mut visible = 0;
                    for (key, b) in page.read(cx).placed.borrow().iter() {
                        if b.bottom() > px(0.0) && b.top() < px(900.0) {
                            let id = if key.starts_with("header-") { format!("journal-{key}") } else { format!("journal-event-{key}") };
                            assert!(w.try_find(SharedString::from(id.clone())).is_some_and(|row| row.visible()), "{id} doit apparaître au repos");
                            visible += 1;
                        }
                    }
                    assert!(visible >= 15, "{visible} lignes à {offset:?}");
                    assert_eq!(-scroll.offset().y, offset);
                    eprintln!("JRN-A05 · saut à {offset:?} : {visible} lignes présentes au repos");
                });
            }
        }

        #[gpui_kit::test]
        fn defilement_taille_et_depliage(cx: &mut TestAppContext) {
            let (page, scroll, mut vcx) = scrolling(cx);
            let id = format!("journal-event-326:{A}:engine.message");
            let folded = scroll.max_offset().y;
            click(&mut vcx, &id);
            let open = scroll.max_offset().y;
            assert!(open > folded);
            scroll.set_offset(gpui_kit::point(px(0.0), -open));
            settle(&mut vcx);
            assert_eq!(scroll.max_offset().y, open);
            assert_eq!(find(&mut vcx, &id).unwrap().expanded(), Some(true));
            vcx.update(|w, cx| w.press("enter", cx));
            settle(&mut vcx);
            assert_eq!(scroll.max_offset().y, folded, "repli hors écran au clavier");
            scroll.set_offset(gpui_kit::point(px(0.0), px(0.0)));
            for (size, width) in [(17, 768.0), (17, 348.0), (26, 348.0), (26, 768.0), (13, 768.0)] {
                vcx.update(|_, cx| cx.global_mut::<inser_ui::InserTheme>().appearance.font_size = size);
                vcx.simulate_resize(gpui_kit::size(px(width), px(900.0)));
                settle(&mut vcx);
                // La place d'une ligne : son bouton et le retrait autour de lui.
                let height = find(&mut vcx, &id).unwrap().bounds().size.height + px(2.0 * inser_agents_ui::widgets::settings_ui::ROW_INSET);
                let far = page.read_with(&vcx, |p, _| p.placed.borrow()["1:desk-b:engine.message"].size.height);
                assert!((height - far).abs() <= px(1.0), "même ligne proche et lointaine à {size}/{width} : {height:?}, {far:?}");
                let after = scroll.max_offset().y;
                eprintln!("JRN-A05 · taille {size}, largeur {width} : proche {height:?}, loin {far:?}, défilement {after:?}");
                settle(&mut vcx);
                assert_eq!(scroll.max_offset().y, after);
            }
            assert_eq!(scroll.max_offset().y, folded);
        }

        #[gpui_kit::test]
        fn defilement_motif_etroit(cx: &mut TestAppContext) {
            let mut events = journal();
            let reason = "engine: Codex turn failed {\"codexErrorInfo\":\"usageLimitExceeded\",\"message\":\"quota\u{202E}\"}";
            events[0].payload.insert("error".into(), json!(reason));
            let (page, _, mut vcx) = page(cx, events);
            page.update(&mut vcx, |p, cx| p.set_view(JournalView::Problems, cx));
            vcx.update(|_, cx| cx.global_mut::<inser_ui::InserTheme>().appearance.font_size = 17);
            for lang in [Language::French, Language::English] {
                with_language(lang, || {
                    // Fenêtre de 720 px, navigation et marges déduites : 416 px pour la ligne.
                    for width in [720.0, 416.0, 720.0] {
                        vcx.simulate_resize(gpui_kit::size(px(width), px(545.0)));
                        let row = find(&mut vcx, &format!("journal-turn-{A}#2")).unwrap();
                        assert_eq!(row.expanded(), Some(false));
                        assert!(row.label().unwrap().contains(&escape_invisible_text(reason)));
                        let state = find(&mut vcx, &format!("journal-state-{A}#2")).unwrap().bounds();
                        let room = row.bounds().bottom() - state.bottom() - px(8.0);
                        let lines = if width == 416.0 { 3.0 } else { 2.0 };
                        assert!(room >= px(16.0 * 17.0 / 13.0 * lines - 1.0), "{lang:?} {width} : {room:?} pour le motif");
                    }
                });
            }
        }

        #[gpui_kit::test]
        fn defilement_motif_compose(cx: &mut TestAppContext) {
            let (_, _, mut vcx) = page(cx, journal());
            vcx.update(|_, cx| cx.global_mut::<inser_ui::InserTheme>().appearance.font_size = 17);
            let reason = r#"engine: Codex turn failed {"codexErrorInfo":"usageLimitExceeded"}"#;
            // 416 px, moins les marges, le chevron, l'heure et les intervalles.
            let width = px(264.0);
            for suffix in [String::new(), " détails".repeat(100)] {
                let text = gpui_kit::StyledText::new(format!("{reason}{suffix}"));
                let layout = text.layout().clone();
                vcx.draw(Default::default(), gpui_kit::size(width, px(545.0)), |_, cx| failure_reason(cx).w(width).child(text));
                eprintln!("JRN-A05 · motif à {width:?} : {:?}", layout.wrapped_text());
                assert!(layout.text().starts_with(reason), "{}", layout.wrapped_text());
                assert_eq!(layout.text().ends_with('…'), !suffix.is_empty());
                let end = layout.position_for_index(layout.len()).unwrap();
                assert!(end.x <= layout.bounds().right() + px(1.0), "fin à {end:?} : {}", layout.wrapped_text());
            }
        }

        // Points 1, 2, 3 · « Tours » par défaut : une ligne par tour (un bouton nommé en entier,
        // `aria-expanded`), un en-tête de session, aucun événement technique ; déplier montre
        // les étapes utiles, puis « Afficher les 8 événements techniques ».
        #[gpui_kit::test]
        fn tours_par_defaut_et_depliage(cx: &mut TestAppContext) {
            let events = journal();
            let (_page, _fake, mut vcx) = page(cx, events.clone());
            assert_eq!(find(&mut vcx, "agents-journal-tab-Turns").and_then(|t| t.selected()), Some(true));
            let header = find(&mut vcx, "journal-header-0").expect("en-tête de session");
            assert_eq!(header.role(), Some(gpui_kit::Role::Heading));
            assert!(find(&mut vcx, "journal-header-1").is_none(), "une seule session : un seul en-tête");
            let one = find(&mut vcx, &format!("journal-turn-{A}#1")).expect("tour 1");
            assert_eq!((one.role(), one.expanded()), (Some(gpui_kit::Role::Button), Some(false)));
            let name = one.label().unwrap_or_default().to_string();
            assert!(name.contains("Corrige le test · Done") && name.ends_with("turn 1"), "{name}");
            let two = find(&mut vcx, &format!("journal-turn-{A}#2")).expect("tour 2");
            let name = two.label().unwrap_or_default().to_string();
            assert!(name.contains("Écris le fichier · Failed") && name.contains("1 refusal · quota dépassé"), "{name}");
            // Hors tour : la création de la session a sa ligne.
            assert!(find(&mut vcx, &format!("journal-event-{}", key_of(&events, 1))).is_some());
            // Aucun événement d'un tour n'est dessiné tant qu'il est replié.
            for seq in [13, 15, 17] {
                assert!(find(&mut vcx, &format!("journal-event-{}", key_of(&events, seq))).is_none(), "{seq}");
            }
            click(&mut vcx, &format!("journal-turn-{A}#1"));
            assert_eq!(find(&mut vcx, &format!("journal-turn-{A}#1")).and_then(|t| t.expanded()), Some(true));
            for seq in [13, 17, 19] {
                assert!(find(&mut vcx, &format!("journal-event-{}", key_of(&events, seq))).is_some(), "étape {seq}");
            }
            assert!(find(&mut vcx, &format!("journal-event-{}", key_of(&events, 15))).is_none(), "technique replié");
            let toggle = find(&mut vcx, &format!("journal-technical-{A}#1")).expect("bascule");
            assert_eq!((toggle.label(), toggle.expanded()), (Some("Show 8 technical events"), Some(false)));
            click(&mut vcx, &format!("journal-technical-{A}#1"));
            for seq in [10, 11, 12, 14, 15, 16, 18, 20] {
                assert!(find(&mut vcx, &format!("journal-event-{}", key_of(&events, seq))).is_some(), "technique {seq}");
            }
            // La charge complète d'un événement reste à un clic.
            let exec = key_of(&events, 15);
            click(&mut vcx, &format!("journal-event-{exec}"));
            assert!(find(&mut vcx, &format!("journal-payload-{exec}")).is_some());
        }

        // JRN-A03 · point 3 · au dernier « Afficher la suite », le bouton disparaît : le focus va
        // à la première ligne nouvelle (au précédent, le bouton reste et garde le focus).
        #[gpui_kit::test]
        fn focus_apres_la_derniere_suite(cx: &mut TestAppContext) {
            let t = Some(1);
            let mut events = vec![ev(1, t, "turn.started", json!({"consigne": "Long"}))];
            events.extend((0..120).map(|i| ev(2 + i, t, "engine.message", json!({"text": format!("Étape {i}")}))));
            events.push(ev(200, t, "turn.finished", json!({})));
            events.reverse();
            let (_page, _fake, mut vcx) = page(cx, events.clone());
            vcx.simulate_resize(gpui_kit::size(px(1280.0), px(12000.0)));
            settle(&mut vcx);
            click(&mut vcx, &format!("journal-turn-{A}#1"));
            let more = format!("journal-more-{A}#1:steps");
            assert_eq!(find(&mut vcx, &more).and_then(|m| m.label().map(str::to_string)).as_deref(), Some("Show more (70 left)"));
            click(&mut vcx, &more);
            assert_eq!(find(&mut vcx, &more).and_then(|m| m.focused()), Some(true), "le bouton reste et garde le focus");
            assert_eq!(find(&mut vcx, &more).and_then(|m| m.label().map(str::to_string)).as_deref(), Some("Show more (20 left)"));
            click(&mut vcx, &more);
            assert!(find(&mut vcx, &more).is_none(), "plus de suite");
            // Étapes 0 à 99 déjà montrées : la première nouvelle est la 101e (seq 102).
            let first_new = format!("journal-event-{}", key_of(&events, 102));
            assert_eq!(find(&mut vcx, &first_new).and_then(|r| r.focused()), Some(true), "le focus va à la première ligne nouvelle");
            assert_eq!(find(&mut vcx, &format!("journal-event-{}", key_of(&events, 101))).and_then(|r| r.focused()), Some(false));
            // Il y reste aux rendus suivants.
            settle(&mut vcx);
            assert_eq!(find(&mut vcx, &first_new).and_then(|r| r.focused()), Some(true));
        }

        // Le focus d'une ligne ne se perd pas quand la liste est relue, même quand un tour
        // plus récent arrive au-dessus.
        #[gpui_kit::test]
        fn focus_garde_a_la_relecture(cx: &mut TestAppContext) {
            let (page, fake, mut vcx) = page(cx, journal());
            let id = format!("journal-turn-{A}#1");
            click(&mut vcx, &id);
            assert_eq!(find(&mut vcx, &id).and_then(|t| t.focused()), Some(true), "le clic donne le focus");
            fake.0.lock().unwrap().insert(0, ev(40, Some(3), "turn.started", json!({"consigne": "Encore"})));
            let journal = page.read_with(&vcx, |p, _| p.journal.clone());
            journal.update(&mut vcx, |j, cx| j.reload(cx).detach());
            settle(&mut vcx);
            assert!(find(&mut vcx, &format!("journal-turn-{A}#3")).is_some(), "relu");
            let row = find(&mut vcx, &id).expect("tour 1");
            assert_eq!((row.focused(), row.expanded()), (Some(true), Some(true)));
            // Au clavier : Entrée et Espace replient et déplient la ligne qui a le focus.
            for (key, open) in [("enter", false), ("space", true)] {
                vcx.update(|w, cx| w.press(key, cx));
                settle(&mut vcx);
                let row = find(&mut vcx, &id).expect("tour 1");
                assert_eq!((row.focused(), row.expanded()), (Some(true), Some(open)), "{key}");
            }
        }

        // Point 4 · « Problèmes » : l'échec seulement, puis un état vide clair ; « Tous les
        // événements » : chaque événement, sur une ligne. ← → passent d'un onglet à l'autre.
        #[gpui_kit::test]
        fn filtre_des_vues(cx: &mut TestAppContext) {
            let events = journal();
            let (page, fake, mut vcx) = page(cx, events.clone());
            click(&mut vcx, "agents-journal-tab-Problems");
            assert_eq!(find(&mut vcx, "agents-journal-tab-Problems").and_then(|t| t.selected()), Some(true));
            assert!(find(&mut vcx, &format!("journal-turn-{A}#1")).is_none());
            assert!(find(&mut vcx, &format!("journal-turn-{A}#2")).is_some());
            assert!(find(&mut vcx, &format!("journal-event-{}", key_of(&events, 1))).is_none(), "la création n'est pas un problème");
            vcx.update(|w, cx| w.press("right", cx));
            settle(&mut vcx);
            assert_eq!(page.read_with(&vcx, |p, _| p.view), JournalView::All);
            for e in &events {
                let row = find(&mut vcx, &format!("journal-event-{}", event_key(e))).expect("chaque événement");
                assert_eq!(row.expanded(), Some(false));
            }
            assert!(find(&mut vcx, &format!("journal-turn-{A}#1")).is_none());
            // Un journal sans problème : l'état vide le dit.
            fake.0.lock().unwrap().retain(|e| e.turn != Some(2));
            let journal = page.read_with(&vcx, |p, _| p.journal.clone());
            journal.update(&mut vcx, |j, cx| j.reload(cx).detach());
            page.update(&mut vcx, |p, cx| p.set_view(JournalView::Problems, cx));
            settle(&mut vcx);
            let text = vcx.update(|w, cx| {
                w.render_frame(cx);
                w.find_all(SharedString::from("agents-journal-tab-Problems")).len()
            });
            assert_eq!(text, 1);
            assert!(find(&mut vcx, &format!("journal-turn-{A}#2")).is_none());
        }

        fn task(state: TaskState) -> TaskView {
            TaskView { task_id: A.into(), repo: "/src/app".into(), engine: "codex".into(), account: None, instance: "codex".into(), isolation: None, state, error: None }
        }

        fn label_of(cx: &mut VisualTestContext, id: &str) -> String {
            find(cx, id).and_then(|e| e.label().map(str::to_string)).unwrap_or_default()
        }

        /// Combien de ces identifiants sont dessinés (un seul rendu).
        fn drawn(cx: &mut VisualTestContext, ids: &[String]) -> usize {
            cx.update(|w, cx| {
                w.render_frame(cx);
                ids.iter().filter(|id| !w.find_all(SharedString::from((*id).clone())).is_empty()).count()
            })
        }

        // JRN-A02 · points 1 et 5 · l'état d'un tour sans fin suit `AgentsStore.tasks` (neutre au
        // repos, « En cours » quand la session travaille) ; le regroupement est gardé en cache et
        // refait seulement quand les événements, l'état des sessions, la vue ou la langue changent.
        #[gpui_kit::test]
        fn etat_vrai_et_cache_du_regroupement(cx: &mut TestAppContext) {
            let mut events = journal();
            events.insert(0, ev(40, Some(3), "turn.started", json!({"consigne": "Encore"})));
            let (page, _fake, mut vcx) = page(cx, events);
            let store = page.read_with(&vcx, |p, _| p.store.clone());
            store.update(&mut vcx, |s, cx| {
                s.tasks.insert(A.into(), task(TaskState::Idle));
                cx.notify();
            });
            settle(&mut vcx);
            let id = format!("journal-turn-{A}#3");
            assert!(label_of(&mut vcx, &id).contains("Encore · No end recorded"), "{}", label_of(&mut vcx, &id));
            let t = vcx.update(|_, cx| *cx.tokens());
            for state in [TurnState::NoEnd, TurnState::Stopped, TurnState::Unknown] {
                assert_eq!(state_color(state, &t), Hsla::from(t.fg_faint), "{state:?} : aucune couleur d'alerte");
            }
            let regroupings = |vcx: &mut VisualTestContext| page.read_with(vcx, |p, _| p.regroupings);
            let r0 = regroupings(&mut vcx);
            for _ in 0..3 {
                vcx.update(|w, cx| {
                    w.refresh();
                    w.render_frame(cx);
                });
            }
            store.update(&mut vcx, |s, cx| {
                s.connected = true;
                cx.notify();
            });
            settle(&mut vcx);
            assert_eq!(regroupings(&mut vcx), r0, "rendus et changements sans effet : le cache sert");
            store.update(&mut vcx, |s, cx| {
                s.tasks.insert(A.into(), task(TaskState::Running));
                cx.notify();
            });
            settle(&mut vcx);
            assert!(label_of(&mut vcx, &id).contains("Encore · Running"));
            assert_eq!(regroupings(&mut vcx), r0 + 1, "l'état des sessions a changé");
            page.update(&mut vcx, |p, cx| p.set_view(JournalView::Problems, cx));
            settle(&mut vcx);
            assert_eq!(regroupings(&mut vcx), r0 + 2, "la vue a changé");
            page.update(&mut vcx, |p, cx| p.set_view(JournalView::Turns, cx));
            settle(&mut vcx);
            with_language(Language::French, || {
                vcx.update(|w, cx| w.render_frame(cx));
                assert!(label_of(&mut vcx, &id).contains("Encore · En cours"));
            });
            assert_eq!(regroupings(&mut vcx), r0 + 4, "la langue a changé");
            let journal = page.read_with(&vcx, |p, _| p.journal.clone());
            journal.update(&mut vcx, |j, cx| j.reload(cx).detach());
            settle(&mut vcx);
            assert_eq!(regroupings(&mut vcx), r0 + 6, "relu : une fois pour la langue revenue, une fois pour les événements");
        }

        // JRN-A03 · point 1 · Bash n'écrit pas de fin : le tour 1 fini, le tour 2 part de la file.
        // Tant que le journal relu ne le montre pas, le tour 1 ne redevient pas « En cours » ; la
        // première page est relue, puis le tour 2 est « En cours ».
        #[gpui_kit::test]
        fn en_cours_du_bon_tour(cx: &mut TestAppContext) {
            let t1 = Some(1);
            let events = vec![
                ev(11, t1, "engine.message", json!({"text": "Fait."})),
                ev(10, t1, "turn.started", json!({"consigne": "Premier"})),
                ev(1, None, "task.created", json!({"repo": "/src/app"})),
            ];
            let (page, fake, mut vcx) = page(cx, events);
            let store = page.read_with(&vcx, |p, _| p.store.clone());
            let set = |vcx: &mut VisualTestContext, state: TaskState| {
                store.update(vcx, |s, cx| {
                    s.tasks.insert(A.into(), task(state));
                    cx.notify();
                });
                settle(vcx);
            };
            let (one, two) = (format!("journal-turn-{A}#1"), format!("journal-turn-{A}#2"));
            set(&mut vcx, TaskState::Running);
            assert!(label_of(&mut vcx, &one).contains("Premier · Running"), "{}", label_of(&mut vcx, &one));
            set(&mut vcx, TaskState::Idle);
            assert!(label_of(&mut vcx, &one).contains("Premier · No end recorded"));
            // Le tour 2 commence ; sa relecture est retenue.
            fake.hold_after(0);
            fake.0.lock().unwrap().insert(0, ev(20, Some(2), "turn.started", json!({"consigne": "Second"})));
            let calls = fake.calls();
            set(&mut vcx, TaskState::Running);
            assert_eq!((fake.calls(), fake.waiting()), (calls + 1, 1), "une relecture de la première page");
            assert!(label_of(&mut vcx, &one).contains("Premier · No end recorded"), "pas « En cours » : {}", label_of(&mut vcx, &one));
            assert!(find(&mut vcx, &two).is_none());
            with_language(Language::French, || {
                vcx.update(|w, cx| w.render_frame(cx));
                assert!(label_of(&mut vcx, &one).contains("Premier · Fin non écrite"), "{}", label_of(&mut vcx, &one));
            });
            fake.release(&mut vcx);
            assert!(label_of(&mut vcx, &two).contains("Second · Running"), "{}", label_of(&mut vcx, &two));
            assert!(label_of(&mut vcx, &one).contains("Premier · No end recorded"));
        }

        /// Un tour `turn` de `n` événements (Kernel) à partir de `from`, le plus récent d'abord.
        fn long_turn(turn: i64, from: i64, n: usize) -> Vec<JournalEvent> {
            let t = Some(turn);
            let mut events = vec![ev(from, t, "turn.started", json!({"consigne": "Gros tour\nsuite"}))];
            let mut seq = from + 1;
            let mut call = 0;
            while events.len() < n - 1 {
                call += 1;
                let id = format!("c{call}");
                for (kind, payload) in [
                    ("tool.requested", json!({"toolId": id, "name": "run_code", "input": {"code": "print(1)"}})),
                    ("permission.decided", json!({"by": "policy", "decision": {"decision": "allow"}})),
                    ("kernel.exec", json!({"toolId": id, "code": "print(1)"})),
                    ("kernel.output", json!({"toolId": id, "text": "1\n"})),
                    ("kernel.result", json!({"toolId": id, "outcome": {"status": "ok"}})),
                    ("engine.codex.usage", json!({"tokenUsage": {}})),
                    ("engine.message", json!({"text": "Étape faite."})),
                ] {
                    if events.len() < n - 1 {
                        events.push(ev(seq, t, kind, payload));
                        seq += 1;
                    }
                }
            }
            events.push(ev(seq, t, "turn.finished", json!({"executed": call, "denied": 0})));
            events.reverse();
            events
        }

        /// Un tour de 2 000 événements, et la création de la session : 2 001 événements.
        fn two_thousand() -> Vec<JournalEvent> {
            let mut events = long_turn(1, 2, 2000);
            events.push(ev(1, None, "task.created", json!({"repo": "/src/app"})));
            events
        }

        // JRN-A02 · point 4 · un tour de 2 000 événements : pendant la lecture, sa ligne dit qu'il
        // est en lecture et « Plus ancien » est inactif ; à la fin de la même lecture, sa consigne
        // et sa durée. Déplié, il ne construit qu'une tranche bornée, puis « Afficher la suite ».
        // Temps de regroupement et de rendu mesurés.
        #[gpui_kit::test]
        fn tour_de_deux_mille_evenements(cx: &mut TestAppContext) {
            let events = two_thousand();
            assert_eq!(events.len(), 2001);
            let store = fresh(cx);
            let fake = Fake(Arc::new(Mutex::new(events.clone())), Gate::default());
            fake.hold_after(1);
            cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(fake.clone()))));
            store.update(cx, |s, _| s.connected = true);
            let (page, vcx) = cx.add_window_view(JournalPage::new);
            let mut vcx = vcx.clone();
            // Assez haute pour cliquer « Afficher la suite » sous 100 lignes sans défiler.
            vcx.simulate_resize(gpui_kit::size(px(1280.0), px(12000.0)));
            settle(&mut vcx);
            let id = format!("journal-turn-{A}#1");
            assert_eq!(fake.waiting(), 1, "la deuxième page est demandée");
            let name = label_of(&mut vcx, &id);
            assert!(name.contains("Reading the start of the turn… · Done"), "{name}");
            // « Plus ancien » est là, mais sans effet pendant la lecture : aucune lecture de plus.
            assert!(vcx.update(|w, cx| {
                w.render_frame(cx);
                w.try_find("journal-older").is_some()
            }));
            let calls = fake.calls();
            vcx.update(|w, cx| w.click("journal-older", cx));
            settle(&mut vcx);
            assert_eq!((fake.calls(), fake.waiting()), (calls, 1), "« Plus ancien » inactif pendant la lecture");
            assert!(!page.read_with(&vcx, |p, cx| p.journal.read(cx).older));
            fake.release(&mut vcx);
            let name = label_of(&mut vcx, &id);
            assert!(name.contains("Gros tour · Done · 3 min 19 s"), "{name}");
            // Mesures : regroupement seul, puis un rendu complet avec regroupement.
            let journal = page.read_with(&vcx, |p, _| p.journal.clone());
            let read = journal.read_with(&vcx, |j, _| j.events.clone().unwrap());
            assert_eq!(read.len(), 2000, "4 pages de 500 : le tour entier, pas encore la création de la session");
            let at = std::time::Instant::now();
            let items = journal_items(&read, JournalView::Turns, &Grouping { headers: true, complete: true, day_of: &local_day, working: &|_| false });
            let grouping = at.elapsed();
            assert_eq!(items.len(), 2, "un en-tête, le tour");
            page.update(&mut vcx, |p, _| p.grouped = None);
            let at = std::time::Instant::now();
            vcx.update(|w, cx| {
                w.refresh();
                w.render_frame(cx);
            });
            let first = at.elapsed();
            let at = std::time::Instant::now();
            vcx.update(|w, cx| {
                w.refresh();
                w.render_frame(cx);
            });
            let cached = at.elapsed();
            // Déplier : une tranche d'étapes, puis la suite (571 étapes, 1 429 événements techniques).
            let keys: Vec<String> = read.iter().map(|e| format!("journal-event-{}", event_key(e))).collect();
            let at = std::time::Instant::now();
            click(&mut vcx, &id);
            let open = at.elapsed();
            assert_eq!(drawn(&mut vcx, &keys), TURN_SLICE, "50 étapes");
            let more = format!("journal-more-{A}#1:steps");
            assert_eq!(label_of(&mut vcx, &more), "Show more (521 left)");
            assert_eq!(find(&mut vcx, &more).and_then(|m| m.role()), Some(gpui_kit::Role::Button));
            click(&mut vcx, &more);
            assert_eq!(drawn(&mut vcx, &keys), 2 * TURN_SLICE);
            assert_eq!(label_of(&mut vcx, &more), "Show more (471 left)");
            click(&mut vcx, &format!("journal-technical-{A}#1"));
            assert_eq!(drawn(&mut vcx, &keys), 3 * TURN_SLICE);
            assert_eq!(label_of(&mut vcx, &format!("journal-more-{A}#1:technical")), "Show more (1379 left)");
            with_language(Language::French, || {
                vcx.update(|w, cx| w.render_frame(cx));
                assert_eq!(label_of(&mut vcx, &more), "Afficher la suite (471 restants)");
            });
            // « Tous les événements » : 2 000 lignes au premier rendu (mesuré, non borné).
            page.update(&mut vcx, |p, cx| p.set_view(JournalView::All, cx));
            let at = std::time::Instant::now();
            vcx.update(|w, cx| {
                w.refresh();
                w.render_frame(cx);
            });
            let all_first = at.elapsed();
            let at = std::time::Instant::now();
            vcx.update(|w, cx| {
                w.refresh();
                w.render_frame(cx);
            });
            let all_next = at.elapsed();
            assert!(vcx.update(|w, _| w.try_find(SharedString::from(keys.last().unwrap().clone())).is_none()), "la dernière ligne est virtualisée");
            page.update(&mut vcx, |p, cx| p.set_view(JournalView::Turns, cx));
            settle(&mut vcx);
            // Un seul geste pour la suite : « Plus ancien » lit la création, puis la fin est prouvée.
            click(&mut vcx, "journal-older");
            assert_eq!(journal.read_with(&vcx, |j, _| (j.events.as_ref().map(Vec::len), j.more)), (Some(2001), false));
            assert!(find(&mut vcx, &format!("journal-event-{}", event_key(&events[2000]))).is_some(), "la création de la session");
            eprintln!(
                "JRN-A02 mesure (profil dev, non optimisé) · 2 000 événements lus : regroupement {grouping:?} ; rendu avec regroupement {first:?} ; rendu en cache {cached:?} ; dépliage (clic et rendus) {open:?} ; « Tous les événements » premier rendu {all_first:?}, rendu suivant {all_next:?}"
            );
        }

        // JRN-A02 · point 5 · pendant une relecture, les lignes montrées restent jusqu'à la réponse
        // complète, avec leur focus : ici un tour que seule la dernière page d'appoint contient.
        #[gpui_kit::test]
        fn relecture_garde_lignes_et_focus(cx: &mut TestAppContext) {
            // 1 900 événements d'un tour 3, puis les 15 du journal de recette : 4 pages de 500.
            let mut events = long_turn(3, 100, 1900);
            events.extend(journal());
            let (page, fake, mut vcx) = page(cx, events);
            let id = format!("journal-turn-{A}#2");
            click(&mut vcx, &id);
            assert_eq!(find(&mut vcx, &id).and_then(|t| t.focused()), Some(true));
            let name = label_of(&mut vcx, &id);
            fake.hold_after(1);
            let journal = page.read_with(&vcx, |p, _| p.journal.clone());
            journal.update(&mut vcx, |j, cx| j.reload(cx).detach());
            settle(&mut vcx);
            assert_eq!(fake.waiting(), 1, "la relecture attend sa deuxième page");
            let row = find(&mut vcx, &id).expect("la ligne reste pendant la relecture");
            assert_eq!((row.focused(), row.expanded(), row.label().map(str::to_string)), (Some(true), Some(true), Some(name.clone())));
            fake.release(&mut vcx);
            let row = find(&mut vcx, &id).expect("toujours là");
            assert_eq!((row.focused(), row.expanded()), (Some(true), Some(true)));
        }

        // Colonne étroite et texte à 200 % : l'heure et l'état restent entiers, dans la ligne.
        #[gpui_kit::test]
        fn colonne_etroite_texte_200(cx: &mut TestAppContext) {
            let (_page, _fake, mut vcx) = page(cx, journal());
            for lang in [Language::English, Language::French] {
                with_language(lang, || {
                    let natural = |vcx: &mut VisualTestContext| {
                        let k = format!("{A}#2");
                        (find(vcx, &format!("journal-time-{k}")).unwrap().bounds(), find(vcx, &format!("journal-state-{k}")).unwrap().bounds())
                    };
                    let set_size = |vcx: &mut VisualTestContext, size: u8| {
                        vcx.update(|_, cx| cx.global_mut::<inser_ui::appearance::InserTheme>().appearance.font_size = size);
                        vcx.simulate_resize(gpui_kit::size(px(1280.0), px(4000.0)));
                        settle(vcx);
                    };
                    set_size(&mut vcx, inser_ui::appearance::FONT_SIZE_DEFAULT);
                    let (time, state) = natural(&mut vcx);
                    let normal = state.size.width;
                    assert!(state.origin.y < time.bottom() && state.bottom() > time.origin.y, "{lang:?} : une seule ligne en largeur normale {time:?} {state:?}");
                    // 26 px : deux fois la taille par défaut (13 px), au-delà du réglage de l'app (17 px).
                    set_size(&mut vcx, 2 * inser_ui::appearance::FONT_SIZE_DEFAULT);
                    let (time_w, state_w) = { let (t, s) = natural(&mut vcx); (t.size.width, s.size.width) };
                    assert!(state_w > normal * 1.8, "{lang:?} : le texte est bien à 200 % ({normal:?} → {state_w:?})");
                    assert!(time_w > px(92.0), "{lang:?} : l'heure grandit au-delà de sa largeur minimale");
                    for width in [480.0, 360.0, 300.0, 268.0] {
                        vcx.simulate_resize(gpui_kit::size(px(width), px(4000.0)));
                        settle(&mut vcx);
                        let row = find(&mut vcx, &format!("journal-turn-{A}#2")).unwrap().bounds();
                        let (time, state) = natural(&mut vcx);
                        assert!(time.size.width >= time_w && state.size.width >= state_w, "{lang:?} {width} : heure et état entiers");
                        assert!(time.right() <= row.right() && state.right() <= row.right() + px(0.5), "{lang:?} {width} : dans la ligne {row:?} {state:?}");
                        assert!(time.size.height < px(2.0 * 26.0 * 1.6), "{lang:?} {width} : l'heure sur une ligne");
                    }
                });
            }
        }
    }

    #[test]
    fn textes_du_journal() {
        assert_eq!(event_count(1), "1 event");
        assert_eq!(event_count(100), "100 events");
        assert_eq!(journal_empty(true), "No events for this session.");
        assert_eq!(journal_empty(false), "The log is empty.");
    }

    #[test]
    fn lignes_loin_de_l_ecran() {
        assert!(!far_from_view(0.0, 50.0, 800.0));
        assert!(!far_from_view(-700.0, -650.0, 800.0));
        assert!(far_from_view(-900.0, -850.0, 800.0));
        assert!(!far_from_view(1500.0, 1550.0, 800.0));
        assert!(far_from_view(1700.0, 1750.0, 800.0));
    }

    #[test]
    fn charge_en_texte() {
        // Le balisage reste du texte : la charge est rendue telle quelle, indentée.
        let e = event(json!({ "text": "<b>gras</b>", "truncated": "4096" }));
        assert!(truncated(&e));
        let text = payload_text(&e);
        assert!(text.contains("\"<b>gras</b>\""), "{text}");
        assert!(text.contains("\n  "), "{text}");
        assert!(!truncated(&event(json!({ "truncated": true }))));
    }

    // US90 · le nom d'un client MCP journalisé garde ses marques de direction dans la charge :
    // elles sont échappées visiblement à l'affichage (la même fonction que le fil), jamais
    // retirées ; l'indentation du JSON reste.
    #[test]
    fn charge_echappe_les_caracteres_ambigus() {
        let e = event(json!({ "clientName": "A\u{202E}B", "other": "A\u{200B}B" }));
        let text = payload_text(&e);
        assert!(!text.contains('\u{202E}') && !text.contains('\u{200B}'), "{text}");
        assert!(text.contains("\"A\\u202EB\""), "{text}");
        assert!(text.contains("\"A\\u200BB\""), "{text}");
        assert_ne!(payload_text(&event(json!({ "clientName": "AB" }))), payload_text(&event(json!({ "clientName": "A\u{202E}B" }))));
        assert!(text.contains("\n  "), "{text}");
        let started = JournalEvent { kind: "turn.started".into(), ..event(json!({ "consigne": "A\u{202E}B" })) };
        assert_eq!(summary_text(&started), "A\\u{202E}B");
        // Revue RU90C-R02 : le texte montré reste du JSON valide, égal à la charge, et une
        // séquence tapée à la main ne se lit pas comme la marque.
        let mixed = json!({ "a": "x\u{A0}y\u{E0061}\u{202E}", "b": "\\u{202E}", "c": "C:\\Users" });
        assert_eq!(serde_json::from_str::<serde_json::Value>(&payload_text(&event(mixed.clone()))).unwrap(), mixed);
        let typed = JournalEvent { kind: "turn.started".into(), ..event(json!({ "consigne": "A\\u{202E}B" })) };
        assert_eq!(summary_text(&typed), "A\\\\u{202E}B");
        let path = JournalEvent { kind: "turn.started".into(), ..event(json!({ "consigne": "C:\\Users" })) };
        assert_eq!(summary_text(&path), "C:\\Users", "un chemin se lit tel quel");
        // Revue RU90C-R03 : barres réelles et séquences tapées, toutes distinctes.
        let shown: std::collections::BTreeSet<String> = ["\u{202E}", "\\\u{202E}", "\\\\\u{202E}", "\\u{202E}", "\\\\u{202E}", "\\\\\\u{202E}"]
            .map(|raw| summary_text(&JournalEvent { kind: "turn.started".into(), ..event(json!({ "consigne": raw })) }))
            .into();
        assert_eq!(shown.len(), 6, "{shown:?}");
    }
}
