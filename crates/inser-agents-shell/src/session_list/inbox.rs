//! La liste des sessions comme dans T3 Code (Studio) : les sessions en vue en cartes de trois
//! lignes, puis, au bas de la barre, « En cours », « Reportées » et « Classées » qui se replient.
//! Les mesures, les couleurs et les textes sont ceux relevés dans T3 Code 0.1.17 (MIT, voir
//! `THIRD_PARTY_NOTICES.md`) ; les règles vivent dans [`inser_agents::inbox`].
//!
//! Au survol, « Reporter » et « Classer » prennent la place de l'état, et la fiche de la session
//! s'ouvre à droite. GPUI ne recompose pas une ligne au survol : la ligne survolée est donc tenue
//! par la liste ([`Hover`]).

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui_kit::base::ObservedElement;
use gpui_kit::{Anchor, Div, HighlightStyle, Rgba, Stateful, anchored, deferred};
use inser_agents::inbox::{
    Facts, PROJECT_COLORS, RowStatus, SETTLED_PAGE, SETTLED_SHOWN, Shelf, project_color, project_initials, recedes, shelves, wake_label, working_time,
};
use inser_agents::search::{Excerpt, ThreadVersion, matches, session_fields, session_texts};
use inser_agents::store::HarnessLink;
use inser_ui::typography::{Leading, TextRole};

use super::*;

/// Le délai de la fiche au survol, et celui où passer à une autre ligne la rouvre aussitôt.
const DETAILS_AFTER: Duration = Duration::from_millis(600);
const DETAILS_AGAIN: Duration = Duration::from_millis(300);

/// Hauteur d'une ligne rangée et d'un en-tête de section.
const SLIM: f32 = 36.0;
const HEADER: f32 = 32.0;
/// Marge du contenu d'une ligne, et rayon de son fond.
const INSET: f32 = 10.0;
const RADIUS: f32 = 6.0;

const TITLE: TextRole = typography::THREAD_TITLE;
const META: TextRole = typography::THREAD_META;

/// Les couleurs de la liste, posées sur le châssis.
#[derive(Clone, Copy)]
struct Look {
    title: Rgba,
    /// Un titre lu.
    soft: Rgba,
    meta: Rgba,
    muted: Rgba,
    hover: Rgba,
    open: Rgba,
    picked: Rgba,
    /// Le filet de la session ouverte.
    edge: Rgba,
    dark: bool,
}

impl Look {
    fn new(cx: &App) -> Self {
        let t = cx.tokens();
        let dark = inser_ui::appearance::InserTheme::get(cx).resolved.is_dark();
        // En clair, une ligne se détache en blanc sur le châssis ; en sombre, par un voile clair.
        let fill = |dark_part: f32, light_part: f32| if dark { t.veil(dark_part) } else { Rgba { r: 1.0, g: 1.0, b: 1.0, a: light_part } };
        Self {
            title: t.fg,
            soft: t.veil(0.75),
            meta: t.fg_faint,
            muted: t.fg_muted,
            hover: fill(0.08, 0.4),
            open: fill(0.11, 1.0),
            picked: fill(0.07, 0.7),
            edge: if dark { t.veil(0.0) } else { t.hairline },
            dark,
        }
    }

    fn status(&self, status: RowStatus) -> Rgba {
        let (dark, light) = match status {
            RowStatus::Working | RowStatus::Woke => (0x51a2ff, 0x1447e6),
            RowStatus::Approval => (0xffba00, 0xbb4d00),
            RowStatus::Input => (0xa3b3ff, 0x4f39f6),
            RowStatus::Failed => (0xff6467, 0xc10007),
            RowStatus::Done => (0x00d492, 0x007a55),
        };
        gpui_kit::rgb(if self.dark { dark } else { light })
    }
}

/// Le fond d'une ligne survolée de la barre latérale de Studio.
pub(crate) fn row_hover(cx: &App) -> Rgba {
    Look::new(cx).hover
}

/// Les icônes pleines de T3 Code : une silhouette Lucide dont le signe est découpé.
macro_rules! filled {
    ($shape:literal, $glyph:literal, $accent:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="black"><mask id="m"><rect width="24" height="24" fill="white"/><path d=""#,
            $glyph,
            r#"" fill="none" stroke="black" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/></mask><g stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><g mask="url(#m)">"#,
            $shape,
            r#"</g><path d=""#,
            $accent,
            r#"" fill="none"/></g></svg>"#
        )
    };
}

const DONE: &str = filled!(r#"<circle cx="12" cy="12" r="10"/>"#, "m7.5 12 3 3 6-6", "");
const ALERT: &str = filled!(r#"<circle cx="12" cy="12" r="10"/>"#, "M12 7v5.5M12 16.5h.01", "");
const HELP: &str = filled!(r#"<circle cx="12" cy="12" r="10"/>"#, "M9.1 9a3 3 0 0 1 5.82 1c0 2-2.91 3-2.91 3M12 17h.01", "");
const SHIELD: &str = filled!(
    r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#,
    "M12 8v4M12 16h.01",
    ""
);
const ALARM: &str = filled!(r#"<circle cx="12" cy="13" r="8"/>"#, "M12 9.5V13l2.25 2", "M5 3 2 6m20 0-3-3");

fn status_glyph(status: RowStatus) -> Icon {
    let filled = match status {
        RowStatus::Working => return Icon::new(Lucide::CircleDashed).with_size(px(14.0)),
        RowStatus::Approval => SHIELD,
        RowStatus::Input => HELP,
        RowStatus::Failed => ALERT,
        RowStatus::Woke => ALARM,
        RowStatus::Done => DONE,
    };
    Icon::default().data(filled.as_bytes()).with_size(px(14.0))
}

/// La ligne survolée, et la fiche qu'elle ouvre.
#[derive(Default)]
pub(super) struct Hover {
    row: Option<String>,
    /// La session dont la fiche est ouverte.
    details: Option<String>,
    /// Sa branche, une fois lue.
    branch: Option<String>,
    closed: Option<Instant>,
    _wait: Option<Task<()>>,
}

/// Une section du bas de la liste.
pub(super) struct Fold {
    shelf: Shelf,
    count: usize,
    open: bool,
    pub shown: Vec<String>,
    /// Ce que « Afficher plus » ajouterait encore.
    hidden: usize,
}

/// L'extrait d'une session, pour la recherche et la révision du fil qui l'ont donné.
type KnownExcerpt = (String, ThreadVersion, Option<Excerpt>);

/// Le champ de recherche, tenu par la barre latérale : la liste montre ce qu'il trouve.
#[derive(Default)]
pub(super) struct Searching {
    focused: bool,
    /// Le résultat qu'ouvre Entrée.
    at: usize,
    excerpts: RefCell<HashMap<String, KnownExcerpt>>,
    texts: RefCell<HashMap<String, (ThreadVersion, String)>>,
}

/// La liste telle qu'elle se montre.
#[derive(Default)]
pub(super) struct Inbox {
    /// Les dernières recherches, quand le champ vide a le focus.
    pub recent: Option<Vec<String>>,
    /// Une recherche : ses résultats, à plat.
    pub found: Option<Vec<String>>,
    /// Les cartes en vue, les épinglées d'abord.
    pub cards: Vec<String>,
    pub folds: Vec<Fold>,
}

impl Inbox {
    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.found.iter().flatten().chain(&self.cards).chain(self.folds.iter().flat_map(|f| &f.shown))
    }

    pub fn is_empty(&self) -> bool {
        self.recent.is_none() && self.ids().next().is_none() && self.folds.iter().all(|f| f.count == 0)
    }
}

/// L'index de la ligne est relu à chaque mouvement et au relâchement.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InboxDrop {
    Settle,
    Place { row: Option<usize>, insertion: usize, after: bool, pinned: bool, change_pin: bool },
}

const SETTLE_TARGET: &str = "agents-shelf-settled";

/// Le menu « Reporter » d'une ligne.
pub(super) struct SnoozeMenu {
    id: String,
    pub at: Point<Pixels>,
    pub menu: Entity<Menu>,
    _dismiss: Subscription,
}

/// Une ligne prête à dessiner.
struct Row {
    card: Card,
    shelf: Shelf,
    status: Option<RowStatus>,
    recedes: bool,
    hovered: bool,
    /// Le résultat qu'ouvrirait Entrée.
    lit: bool,
    /// Sa section la montre sur une ligne.
    slim: bool,
    /// Ce que dit la place de l'état quand il n'y en a pas : l'âge, ou l'heure du réveil.
    since: Option<i64>,
    until: Option<i64>,
    started: Option<i64>,
}

impl SessionList {
    /// Ce que montre la liste. Une recherche ouvre tout, à plat.
    pub(super) fn inbox(&self, cx: &App) -> Inbox {
        let ids = self.listed_ids(cx);
        let s = self.store.read(cx);
        if !words(&s.session_query).is_empty() {
            // Les sessions trouvées par leur nom, puis celles dont la conversation en parle.
            let (named, told): (Vec<String>, Vec<String>) = ids.into_iter().partition(|id| self.named(s, id));
            return Inbox { found: Some(named.into_iter().chain(told).collect()), ..Default::default() };
        }
        if self.searching.focused && !s.recent_searches.is_empty() {
            return Inbox { recent: Some(s.recent_searches.clone()), ..Default::default() };
        }
        let now = inser_agents::now_ms();
        let states = s.display_states();
        let facts = |id: &str| -> Facts<'_> {
            s.inbox_facts(id, states.get(id).copied().unwrap_or(DisplayState::Closed), s.pr_mark(id, cx).map(|pr| pr.state))
        };
        // Une session à l'écran, dans un volet ou dans sa fenêtre, ne se cache jamais.
        let on_screen = |id: &String| s.is_detached(id) || (s.view == View::Sessions && s.shown_panes().contains(id));
        let mut out = Inbox::default();
        let mut placed = shelves(&ids, facts, |id| s.coordinator_in(id), |id| s.working_since(id), now);
        // « Classées » reste au bas de la liste même vide : on y dépose une session.
        if !placed.is_empty() && placed.last().is_some_and(|(shelf, _)| *shelf != Shelf::Settled) {
            placed.push((Shelf::Settled, vec![]));
        }
        for (shelf, ids) in placed {
            if !Shelf::TITLED.contains(&shelf) {
                out.cards.extend(ids);
                continue;
            }
            let open = s.open_shelves.contains(&shelf);
            let limit = match (open, shelf) {
                (false, _) => 0,
                (true, Shelf::Settled) => SETTLED_SHOWN + self.more.get(shelf.key()).copied().unwrap_or_default(),
                _ => usize::MAX,
            };
            let shown: Vec<String> = ids.iter().enumerate().filter(|(i, id)| *i < limit || on_screen(id)).map(|(_, id)| id.clone()).collect();
            let hidden = if open { ids.len() - shown.len() } else { 0 };
            out.folds.push(Fold { shelf, count: ids.len(), open, shown, hidden });
        }
        out
    }

    fn row(&self, card: Card, now: i64, slim: Option<bool>, cx: &App) -> Row {
        let s = self.store.read(cx);
        let facts = s.inbox_facts(&card.id, card.state, card.pr.map(|pr| pr.state));
        let (shelf, status) = (facts.shelf(now), facts.status(now));
        let slim = slim.unwrap_or(matches!(shelf, Shelf::Snoozed | Shelf::Settled));
        Row {
            recedes: recedes(status, card.selected, card.chosen),
            hovered: self.hover.row.as_ref() == Some(&card.id) || self.snooze_menu.as_ref().is_some_and(|m| m.id == card.id),
            since: facts.settled(now).filter(|_| shelf == Shelf::Settled).or(card.since),
            until: facts.entry.and_then(|e| e.snoozed).filter(|_| shelf == Shelf::Snoozed),
            started: (status == Some(RowStatus::Working)).then(|| s.working_since(&card.id)).flatten(),
            lit: false,
            shelf,
            status,
            slim,
            card,
        }
    }

    // ---------- recherche ----------

    pub(super) fn search_fields(&self, s: &AgentsStore, task: &inser_agents::harness::TaskView) -> Vec<String> {
        let id = &task.task_id;
        let version = ThreadVersion::read(s, id);
        let mut texts = self.searching.texts.borrow_mut();
        if texts.get(id).is_none_or(|(v, _)| *v != version) {
            let body = version.text(s, id);
            texts.insert(id.clone(), (version, body));
        }
        session_fields(task, &s.title_of(id), texts[id].1.clone())
    }

    /// La recherche en cours se lit dans le titre de `id`, son projet ou son dossier.
    fn named(&self, s: &AgentsStore, id: &str) -> bool {
        let Some(task) = s.tasks.get(id) else { return false };
        matches(&s.session_query, &session_texts(task, &s.title_of(id), None))
    }

    /// Le passage qui a fait trouver `id`, relu seulement quand la recherche ou le fil change.
    pub(super) fn excerpt(&self, id: &str, cx: &App) -> Option<Excerpt> {
        let s = self.store.read(cx);
        if s.session_query.trim().is_empty() || self.named(s, id) {
            return None;
        }
        let (query, revision) = (&s.session_query, ThreadVersion::read(s, id));
        let mut known = self.searching.excerpts.borrow_mut();
        if let Some((_, _, found)) = known.get(id).filter(|(q, r, _)| q == query && *r == revision) {
            return found.clone();
        }
        let found = revision.excerpt(query, id, s.entries_of(id));
        known.insert(id.to_owned(), (query.clone(), revision, found.clone()));
        found
    }

    /// Le champ a le focus, ou non : vide, il montre les dernières recherches.
    pub(crate) fn search_focus(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.searching.focused != on {
            self.searching.focused = on;
            self.searching.at = 0;
            cx.notify();
        }
    }

    /// Le champ vide montre l'historique à la place de la liste.
    pub(crate) fn recalls(&self, cx: &App) -> bool {
        self.boxed(cx) && self.inbox(cx).recent.is_some()
    }

    /// Une nouvelle recherche part de son premier résultat.
    pub(crate) fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.searching.at = 0;
        self.searching.excerpts.borrow_mut().clear();
        if self.store.read(cx).session_query.trim().is_empty() {
            self.searching.texts.borrow_mut().clear();
        }
        cx.notify();
    }

    /// ↓ et ↑ dans le champ passent d'un résultat à l'autre. `false` : il n'y en a pas.
    pub(crate) fn search_step(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let inbox = self.inbox(cx);
        let count = inbox.found.as_ref().or(inbox.recent.as_ref()).map_or(0, Vec::len);
        if count == 0 {
            return false;
        }
        self.searching.at = (self.searching.at.min(count - 1) + if down { 1 } else { count - 1 }) % count;
        if let Some(id) = inbox.found.as_ref().and_then(|found| found.get(self.searching.at)) {
            self.reveal(id);
        }
        cx.notify();
        true
    }

    /// Entrée dans le champ : ouvre le résultat choisi, ou reprend la recherche choisie.
    pub(crate) fn search_enter(&mut self, cx: &mut Context<Self>) {
        let inbox = self.inbox(cx);
        if let Some(query) = inbox.recent.as_ref().and_then(|recent| recent.get(self.searching.at)) {
            self.store.update(cx, |s, cx| s.set_session_query(query.clone(), cx));
            return self.search_changed(cx);
        }
        self.store.update(cx, |s, cx| s.remember_search(false, cx));
        if let Some(id) = inbox.found.as_ref().and_then(|found| found.get(self.searching.at)) {
            self.open(id, false, cx);
        }
    }

    /// Un résultat : le titre et l'âge, puis le passage trouvé dans la conversation.
    fn found_row(&self, row: Row, index: usize, now: i64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, look) = (*cx.tokens(), Look::new(cx));
        let (id, settled) = (row.card.id.clone(), row.shelf == Shelf::Settled);
        let bright = row.lit || row.hovered || row.card.selected;
        let since = last_activity(&id, self.store.read(cx).logs.get(&id).map(|l| l.entries.as_slice()));
        let excerpt = self.excerpt(&id, cx).map(|found| {
            let (who, color) = if found.user { (tr("You:", "Vous :"), RowStatus::Woke) } else { (tr("Agent:", "Agent :"), RowStatus::Done) };
            let text = format!("{who} {}", found.text);
            let shift = who.len() + 1;
            let strong = |m: std::ops::Range<usize>| (m.start + shift..m.end + shift, HighlightStyle { color: Some(t.fg.into()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() });
            let marks = std::iter::once((0..who.len(), HighlightStyle { color: Some(look.status(color).into()), ..Default::default() })).chain(found.marks.into_iter().map(strong));
            div().min_w_0().truncate().text_role(META, cx).text_color(look.muted).child(gpui_kit::StyledText::new(text).with_highlights(marks.collect::<Vec<_>>()))
        });
        let title = match self.renaming.as_ref().filter(|r| r.id == id).map(|r| r.input.clone()) {
            Some(input) => rename_field(&input, window, cx),
            None => div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_role(TITLE.weight(if settled { FontWeight::NORMAL } else { FontWeight::MEDIUM }), cx)
                .text_color(if settled && !bright { look.meta } else { look.title })
                .child(row.card.title.clone())
                .into_any_element(),
        };
        self.row_surface(&row, window, cx)
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.searching.at != index {
                    this.searching.at = index;
                    cx.notify();
                }
            }))
            .min_h(typography::scaled(SLIM, cx))
            .items_center()
            .gap(px(10.0))
            .px(px(INSET - 1.0))
            .py(px(3.0))
            .child(sleeping(settled && !bright, &row.card, cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(10.0))
                            .child(title)
                            .child(div().flex_none().min_w(px(32.0)).text_right().text_role(META.tabular(), cx).text_color(t.veil(0.35)).child(ago(since, now))),
                    )
                    .children(excerpt),
            )
            .into_any_element()
    }

    /// Les dernières recherches, puis de quoi les oublier.
    fn recent_rows(&self, recent: &[String], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let look = Look::new(cx);
        let mut rows: Vec<AnyElement> = recent
            .iter()
            .enumerate()
            .map(|(i, query)| {
                let (lit, chosen) = (self.searching.at == i, query.clone());
                div()
                    .id(SharedString::from(format!("agents-recent-search-{i}")))
                    .test_support()
                    .role(gpui_kit::Role::Button)
                    .aria_label(SharedString::from(query.clone()))
                    .h(typography::scaled(HEADER, cx))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .rounded(px(RADIUS))
                    .text_role(TITLE, cx)
                    .text_color(if lit { look.title } else { look.muted })
                    .when(lit, |d| d.bg(look.open))
                    .cursor_pointer()
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.searching.at != i {
                            this.searching.at = i;
                            cx.notify();
                        }
                    }))
                    // Le champ garde le focus : sans lui, l'historique se refermerait sous le clic.
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| s.set_session_query(chosen.clone(), cx));
                        this.search_changed(cx);
                    }))
                    .child(div().min_w_0().flex_1().truncate().child(query.clone()))
                    .child(Icon::new(Lucide::ArrowUpLeft).with_size(px(14.0)).when(!lit, |icon| icon.opacity(0.6)))
                    .into_any_element()
            })
            .collect();
        let label = tr("Clear search history", "Effacer l'historique");
        rows.push(
            div()
                .id("agents-recent-clear")
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(label)
                .mt(px(8.0))
                .ml(px(2.0))
                .px(px(6.0))
                .h(px(24.0))
                .flex()
                .flex_none()
                .self_start()
                .items_center()
                .rounded(px(RADIUS))
                .text_role(META, cx)
                .text_color(look.meta)
                .cursor_pointer()
                .hover(move |d| d.bg(look.hover).text_color(look.title))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.remember_search(true, cx))))
                .child(label)
                .into_any_element(),
        );
        rows
    }

    // ---------- survol ----------

    fn hover_row(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if !on {
            if self.hover.row.as_deref() == Some(id) {
                let shown = self.hover.details.is_some();
                self.hover = Hover { closed: shown.then(Instant::now), ..Default::default() };
                cx.notify();
            }
            return;
        }
        let again = self.hover.details.is_some() || self.hover.closed.is_some_and(|at| at.elapsed() < DETAILS_AGAIN);
        let folder = self.store.read(cx).tasks.get(id).filter(|t| !is_loose(&t.task_id, &t.repo)).map(|t| std::path::PathBuf::from(&t.repo));
        let row = id.to_owned();
        let wait = cx.spawn(async move |this, cx| {
            if !again {
                cx.background_executor().timer(DETAILS_AFTER).await;
            }
            let branch = match folder {
                Some(folder) => cx.background_spawn(async move { inser_agents::machine::branch(&folder) }).await,
                None => None,
            };
            let _ = this.update(cx, |this, cx| {
                if this.hover.row.as_ref() == Some(&row) {
                    this.hover.details = Some(row);
                    this.hover.branch = branch;
                    cx.notify();
                }
            });
        });
        self.hover = Hover { row: Some(id.to_owned()), details: None, branch: None, closed: self.hover.closed, _wait: Some(wait) };
        cx.notify();
    }

    fn close_details(&mut self) {
        self.hover.details = None;
        self.hover._wait = None;
    }

    // ---------- classer, reporter ----------

    /// Classe ou reporte `ids`, puis passe à la session suivante si celle à l'écran est partie.
    pub(crate) fn park(&mut self, ids: &[String], until: Option<i64>, cx: &mut Context<Self>) {
        let (_, active) = self.panes(cx);
        let next = active.filter(|open| ids.contains(open)).map(|open| {
            let cards = self.inbox(cx).cards;
            let at = cards.iter().position(|id| *id == open).unwrap_or(0);
            let left = |id: &&String| !ids.contains(id);
            cards[at..].iter().find(left).or_else(|| cards[..at].iter().rev().find(left)).cloned()
        });
        let moved = self.store.update(cx, |s, cx| match until {
            Some(until) => s.snooze_sessions(ids, until, cx),
            None => s.settle_sessions(ids, cx),
        });
        if moved > 0 && self.snooze_return.as_ref().is_some_and(|(_, id)| ids.contains(id)) {
            // Report confirmé : la liste passe normalement à la carte suivante.
            self.snooze_return = None;
        }
        self.close_details();
        match next {
            Some(Some(next)) if moved > 0 => self.open(&next, false, cx),
            Some(None) if moved > 0 => self.store.update(cx, |s, cx| s.new_session_here(cx)),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn snooze_card(&self, epoch: u64, id: &str, cx: &App) -> bool {
        let s = self.store.read(cx);
        self.focused.as_deref() == Some(id) && s.epoch == epoch && s.can_move_session(id)
            && self.boxed(cx) && self.inbox(cx).ids().any(|key| key == id)
    }

    fn open_snooze_menu(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.snooze_menu.take().is_some_and(|open| open.id == id) {
            cx.notify();
            return;
        }
        let epoch = self.store.read(cx).epoch;
        // La cible clavier suit le bouton, sans ouvrir la session ni changer la sélection.
        self.focused = Some(id.to_owned());
        let weak = cx.entity().downgrade();
        let target = id.to_owned();
        let run: RunAction = Rc::new(move |action, window, cx| {
            weak.update(cx, |this, cx| {
                let valid = this.snooze_card(epoch, &target, cx);
                let custom = matches!(action, MenuAction::CustomSnooze);
                // Menu::pick vient de rendre le clavier. Ne pas laisser le dialogue
                // mémoriser la liste avant d'avoir revérifié sa cible au retour.
                if (custom || !valid) && this.focus.is_focused(window) {
                    window.blur(cx);
                }
                if !valid {
                    return;
                }
                this.run(action, vec![target.clone()], window, cx);
                if custom && this.deleting {
                    this.snooze_return = Some((epoch, target.clone()));
                }
            }).ok();
        });
        let items = menu_items(&inser_agents::session_list::snooze_entries(), &run);
        let menu = cx.new(|cx| Menu::new(tr("Snooze", "Reporter"), items, window, cx));
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, _, cx| {
            this.snooze_menu = None;
            this.hover = Hover::default();
            cx.notify();
        });
        let row = self.bounds.borrow().get(id).copied().unwrap_or_default();
        self.close_details();
        self.snooze_menu = Some(SnoozeMenu { id: id.to_owned(), at: point(row.right() - px(93.0), row.top() + px(30.0)), menu, _dismiss: dismiss });
        cx.notify();
    }

    /// Seules les cartes de Studio peuvent viser la liste. Une poignée de volet ou
    /// l'onglet d'une autre fenêtre garde son propre geste.
    pub(crate) fn inbox_target(&self, id: &str, at: Point<Pixels>, cx: &App) -> Option<InboxDrop> {
        let s = self.store.read(cx);
        if !self.boxed(cx) || self.renaming.is_some() || !self.selection.picked.is_empty()
            || !self.scroll.bounds().contains(&at) || !s.can_move_session(id) || s.coordinator_in(id).is_some()
            || !words(&s.session_query).is_empty() || (self.searching.focused && !s.recent_searches.is_empty())
        {
            return None;
        }
        let bounds = self.bounds.borrow();
        let settle = bounds.get(SETTLE_TARGET).is_some_and(|b| b.contains(&at));
        if !settle && !bounds.values().any(|b| b.contains(&at)) { return None; }
        let inbox = self.inbox(cx);
        let cards = &inbox.cards;
        if settle {
            let busy = |task: &str| s.waiting(task) || s.tasks.get(task).is_some_and(|t| matches!(
                t.state, inser_agents::harness::TaskState::Starting | inser_agents::harness::TaskState::Running
            ));
            let visible = cards.iter().any(|key| key == id)
                || inbox.folds.iter().any(|fold| fold.shelf == Shelf::Snoozed && fold.shown.iter().any(|key| key == id));
            let blocked = busy(id) || s.tasks.keys().any(|key| s.coordinator_in(key).as_deref() == Some(id) && busy(key));
            return (visible && !blocked).then_some(InboxDrop::Settle);
        }
        let source = cards.iter().position(|key| key == id)?;
        let over = cards.iter().position(|key| bounds.get(key).is_some_and(|b| b.contains(&at)))?;
        let pinned = |key: &str| s.catalog.get(key).is_some_and(|e| e.pinned);
        let parent = |key: &str| s.coordinator_in(key).unwrap_or_else(|| key.to_owned());
        let root = parent(&cards[over]);
        let start = cards.iter().position(|key| key == &root)?;
        let end = start + cards[start..].iter().take_while(|key| parent(key) == root).count();
        let first = bounds.get(&root)?;
        let last = bounds.get(&cards[end - 1])?;
        let pin = pinned(&root);
        // Une courte bande aux extrémités permet de rejoindre une section encore vide.
        if start == 0 && !pin && at.y < first.top() + px(12.) {
            return Some(InboxDrop::Place { row: None, insertion: 0, after: false, pinned: true, change_pin: true });
        }
        if end == cards.len() && pin && at.y > last.bottom() - px(12.) {
            return Some(InboxDrop::Place { row: None, insertion: end, after: true, pinned: false, change_pin: true });
        }
        let after = at.y >= (first.top() + last.bottom()) * 0.5;
        let insertion = if after { end } else { start };
        let change_pin = pin != pinned(id);
        let source_end = source + cards[source..].iter().take_while(|key| parent(key) == id).count();
        if !change_pin && (source..=source_end).contains(&insertion) { return None; }
        Some(InboxDrop::Place { row: Some(start), insertion, after, pinned: pin, change_pin })
    }

    pub(crate) fn drop_inbox_card(&mut self, id: &str, target: InboxDrop, cx: &mut Context<Self>) {
        self.hover = Hover::default();
        match target {
            InboxDrop::Settle => self.park(&[id.to_owned()], None, cx),
            InboxDrop::Place { row, after, pinned, .. } => {
                let cards = self.inbox(cx).cards;
                let anchor = row.and_then(|i| cards.get(i)).map(|key| (key.as_str(), after));
                if self.store.update(cx, |s, cx| s.move_inbox_card(id, &cards, anchor, pinned, cx)) {
                    self.focused = Some(id.to_owned());
                    cx.notify();
                }
            }
        }
    }

    // ---------- rendu ----------

    /// Les lignes de la liste, dans l'ordre de l'écran.
    pub(super) fn inbox_rows(&mut self, inbox: &Inbox, cards: Vec<Card>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = inser_agents::now_ms();
        if let Some(recent) = &inbox.recent {
            return self.recent_rows(recent, cx);
        }
        if inbox.found.is_some() {
            let at = self.searching.at.min(cards.len().saturating_sub(1));
            return cards
                .into_iter()
                .enumerate()
                .map(|(i, card)| {
                    let row = Row { lit: i == at, ..self.row(card, now, Some(true), cx) };
                    self.found_row(row, i, now, window, cx)
                })
                .collect();
        }
        let mut cards: HashMap<String, Card> = cards.into_iter().map(|card| (card.id.clone(), card)).collect();
        let mut rendered = vec![];
        let mut working = false;
        let mut push = |this: &Self, id: &String, slim: Option<bool>, window: &mut Window, cx: &mut Context<Self>, rendered: &mut Vec<AnyElement>| {
            let Some(card) = cards.remove(id) else { return };
            let row = this.row(card, now, slim, cx);
            working |= row.status == Some(RowStatus::Working);
            rendered.push(if row.slim { this.slim_row(row, now, window, cx) } else { this.card_row(row, now, window, cx) });
        };
        let target = crate::session_windows::inbox_preview(window, cx);
        for id in &inbox.cards {
            push(self, id, Some(false), window, cx, &mut rendered);
        }
        if let Some(InboxDrop::Place { insertion, pinned, change_pin, .. }) = target {
            let label = match (pinned, change_pin) {
                (true, true) => tr("Pin", "Épingler"),
                (false, true) => tr("Unpin", "Désépingler"),
                _ => tr("Move here", "Déplacer ici"),
            };
            let t = *cx.tokens();
            let line = div().relative().flex_none().h(px(0.)).child(
                div().id("agents-inbox-insert").test_support().role(gpui_kit::Role::Status).aria_label(label)
                    .absolute().left(px(4.)).right(px(4.)).top(px(-1.)).h(px(2.)).bg(t.accent)
                    .child(div().absolute().right(px(4.)).top(px(-10.)).rounded(px(5.)).bg(t.raised).px(px(6.))
                        .text_role(META, cx).text_color(t.accent).child(label)),
            );
            rendered.insert(insertion.min(rendered.len()), line.into_any_element());
        }
        // Les sections tiennent au bas de la barre tant que la liste ne la remplit pas.
        rendered.push(div().flex_1().into_any_element());
        for fold in &inbox.folds {
            rendered.push(self.fold_header(fold, target == Some(InboxDrop::Settle), cx));
            for id in &fold.shown {
                push(self, id, Some(fold.shelf != Shelf::Working), window, cx, &mut rendered);
            }
            if fold.hidden > 0 {
                rendered.push(self.show_more(fold, cx));
            }
        }
        self.arm_clock(working, now, cx);
        rendered
    }

    /// Redessine à la seconde pendant qu'une durée court, sinon au prochain réveil.
    fn arm_clock(&mut self, working: bool, now: i64, cx: &mut Context<Self>) {
        let wake = self.store.read(cx).next_wake(now).map(|at| Duration::from_millis((at - now).clamp(1, 60_000) as u64));
        let wait = if working { Some(Duration::from_secs(1)) } else { wake };
        self.clock = wait.map(|wait| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }

    /// Ce que toutes les lignes partagent : le fond, le clic, le menu, le survol, le glisser.
    fn row_surface(&self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> ObservedElement<Stateful<Div>> {
        let look = Look::new(cx);
        let (id, title): (String, SharedString) = (row.card.id.clone(), row.card.title.clone().into());
        let (click_id, menu_id, hover_id, bounds_id) = (id.clone(), id.clone(), id.clone(), id.clone());
        let bounds = self.bounds.clone();
        let renaming = self.renaming.as_ref().is_some_and(|r| r.id == id);
        let tone = card_tone(row.card.chosen, row.card.selected, row.card.pane, row.card.menu_open);
        div()
            .id(SharedString::from(format!("agents-session-card-{id}")))
            .when(self.renaming.is_none() && self.selection.picked.is_empty(), |el| {
                crate::session_windows::drag::inbox_card(el, id.clone(), title.clone(), window, cx.weak_entity())
            })
            .test_support()
            .when(!renaming, |d| d.role(gpui_kit::Role::Button).cursor_pointer())
            .aria_label(title)
            .aria_description(self.spoken(row))
            .aria_selected(row.card.selected)
            .relative()
            .flex()
            .flex_none()
            .rounded(px(RADIUS))
            .border_1()
            .border_color(match tone {
                _ if row.card.current => cx.tokens().accent_line,
                CardTone::Selected => look.edge,
                _ if row.lit => look.edge,
                _ => Rgba { a: 0.0, ..look.edge },
            })
            .map(|d| match tone {
                CardTone::Selected => d.bg(look.open),
                _ if row.lit => d.bg(look.open),
                CardTone::Chosen | CardTone::Pane => d.bg(look.picked),
                CardTone::MenuOpen => d.bg(look.hover),
                CardTone::Plain if row.hovered => d.bg(look.hover),
                CardTone::Plain => d.hover(move |s| s.bg(look.hover)),
            })
            .on_hover(cx.listener(move |this, on: &bool, _, cx| this.hover_row(&hover_id, *on, cx)))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if this.renaming.as_ref().is_some_and(|r| r.id == click_id) {
                    return;
                }
                this.close_details();
                this.store.update(cx, |s, cx| s.remember_search(false, cx));
                if e.click_count() == 2 {
                    return this.start_rename(&click_id, window, cx);
                }
                let m = e.modifiers();
                let mods = Mods { ctrl: m.control || m.platform, shift: m.shift, alt: m.alt };
                this.pick(&click_id, mods, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.close_details();
                    this.open_menu(&menu_id, e.position, window, cx);
                }),
            )
            // Le filet compris : la fiche et les menus se posent contre la ligne.
            .child(canvas(move |b, _, _| bounds.borrow_mut().insert(bounds_id, b), |_, _, _, _| {}).absolute().inset(px(-1.0)))
    }

    /// Ce qu'un lecteur d'écran dit de la ligne après son titre.
    fn spoken(&self, row: &Row) -> String {
        let mut parts = vec![project_line(&row.card.project, row.card.coordinator.as_deref())];
        if row.card.crew.is_none() {
            parts.push(row.card.engine.clone());
        }
        parts.extend(row.status.map(|status| status.label().to_owned()));
        parts.extend(row.card.pinned.then(|| tr("Pinned", "Épinglée").to_owned()));
        parts.extend(row.card.crew.as_ref().map(|crew| crew.spoken()));
        parts.extend(row.card.detached.then(|| tr("Session open in another window", "Session ouverte dans une autre fenêtre").to_owned()));
        parts.extend(row.card.mission.then(|| mission_badge::spoken().to_owned()));
        parts.extend(row.card.pr.map(|pr| pr.spoken()));
        parts.join(" · ")
    }

    /// Une session en vue : son projet et son état, son titre, puis sa machine et ses moteurs.
    fn card_row(&self, row: Row, now: i64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::new(cx);
        let heights = [20.0, 16.0].map(|height| typography::scaled(height, cx));
        let line = move |height: Pixels| div().flex().flex_none().items_center().min_w_0().h(height).gap(px(6.0));
        let id = row.card.id.clone();
        let title = self.title(&row, window, cx);
        let faded = row.status == Some(RowStatus::Working) && row.recedes && !row.hovered;
        let machine = inser_agents::machine::name();
        self.row_surface(&row, window, cx)
            // Le filet d'un pixel est compris dans ces marges.
            .flex_col()
            .px(px(INSET - 1.0))
            .py(px(7.0))
            .my(px(2.0))
            .when(row.card.coordinator.is_some(), |d| d.ml(px(20.0)))
            .when(faded, |d| d.opacity(0.7))
            .child(
                line(heights[0])
                    .child(project_mark(&row.card, 16.0, cx))
                    .when(row.card.pinned, |d| d.child(self.unpin(&row, cx)))
                    .child(div().min_w_0().flex_1().truncate().text_role(META, cx).text_color(look.meta).child(project_line(&row.card.project, row.card.coordinator.as_deref())))
                    .child(self.corner(&row, now, cx)),
            )
            .child(line(heights[0]).mt(px(4.0)).child(title))
            .child(
                line(heights[1])
                    .mt(px(2.0))
                    .text_role(META, cx)
                    .text_color(look.meta)
                    .when_some(machine, |d, name| {
                        d.child(Icon::new(inser_agents::machine::icon()).with_size(px(14.0)).text_color(look.muted)).child(div().min_w_0().flex_1().truncate().child(name))
                    })
                    .when(machine.is_none(), |d| d.child(div().flex_1()))
                    .when(row.card.mission, |d| d.child(mission_badge::badge(&id, cx)))
                    .when(row.card.detached, |d| d.child(Icon::new(Lucide::ExternalLink).with_size(px(12.0))))
                    .when_some(row.card.pane.filter(|_| row.card.split), |d, pane| d.child(pane_number(pane, cx)))
                    .children(row.card.crew.as_ref().and_then(|stack| crew::running(&id, stack, cx)))
                    .children(row.card.pr.map(|pr| pr_badge(&id, pr, cx)))
                    .child(crew::logos(&id, &row.card.engine, row.card.crew.as_ref(), cx)),
            )
            .into_any_element()
    }

    /// Une session rangée, ou un résultat de recherche : une ligne.
    fn slim_row(&self, row: Row, now: i64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let title = self.title(&row, window, cx);
        // L'icône d'une session classée s'éteint, sauf sous le pointeur ou à l'écran.
        let asleep = matches!(row.shelf, Shelf::Settled | Shelf::Snoozed) && !row.hovered && !row.card.selected;
        self.row_surface(&row, window, cx)
            .h(typography::scaled(SLIM, cx))
            .items_center()
            .gap(px(10.0))
            .px(px(INSET - 1.0))
            .when(row.card.coordinator.is_some(), |d| d.ml(px(20.0)))
            .child(sleeping(asleep, &row.card, cx))
            .child(title)
            .when(row.card.pinned, |d| d.child(self.unpin(&row, cx)))
            .child(self.corner(&row, now, cx))
            .into_any_element()
    }

    fn title(&self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(input) = self.renaming.as_ref().filter(|r| r.id == row.card.id).map(|r| r.input.clone()) {
            return rename_field(&input, window, cx);
        }
        let look = Look::new(cx);
        let bright = row.hovered || !row.recedes;
        let settled = row.slim && row.shelf == Shelf::Settled;
        let color = match () {
            _ if bright => look.title,
            _ if row.slim => look.meta,
            _ => look.soft,
        };
        // Une ligne classée ne prend jamais de graisse : elle est derrière nous.
        let weight = if row.recedes || settled { FontWeight::NORMAL } else { FontWeight::MEDIUM };
        div().min_w_0().flex_1().truncate().text_role(TITLE.weight(weight), cx).text_color(color).child(row.card.title.clone()).into_any_element()
    }

    /// Le coin droit d'une ligne : son état ou son âge ; sous le pointeur, ses commandes.
    fn corner(&self, row: &Row, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::new(cx);
        let slot = div().flex().flex_none().items_center().justify_end().h_full().text_role(META.tabular(), cx).text_color(look.meta);
        let (id, busy) = (row.card.id.clone(), matches!(row.card.state, DisplayState::Working | DisplayState::Needs));
        if row.hovered && self.renaming.is_none() {
            let target = id.clone();
            match row.shelf {
                Shelf::Settled => {
                    let label = tr("Un-settle session", "Remettre la session en vue");
                    return slot
                        .child(corner_button(format!("agents-session-unsettle-{id}"), Lucide::Undo2, 14.0, label, None, cx).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| s.unsettle_sessions(std::slice::from_ref(&target), cx));
                        })))
                        .into_any_element();
                }
                Shelf::Snoozed => {
                    let label = tr("Wake session now", "Réveiller la session maintenant");
                    return slot
                        .child(corner_button(format!("agents-session-wake-{id}"), Lucide::AlarmClockOff, 12.0, label, None, cx).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| s.wake_sessions(std::slice::from_ref(&target), cx));
                        })))
                        .into_any_element();
                }
                _ if row.card.state != DisplayState::Needs => {
                    let snoozed = id.clone();
                    let snooze = corner_button(format!("agents-session-snooze-{id}"), Lucide::Clock, 12.0, tr("Snooze session", "Reporter la session"), None, cx)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_snooze_menu(&snoozed, window, cx);
                        }));
                    let settle = (!busy).then(|| {
                        let word = (!row.slim).then(|| tr("Settle", "Classer"));
                        corner_button(format!("agents-session-settle-{id}"), Lucide::Check, 14.0, tr("Settle session", "Classer la session"), word, cx).mr(px(-4.0)).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.park(std::slice::from_ref(&target), None, cx);
                            }),
                        )
                    });
                    return slot.child(snooze).children(settle).into_any_element();
                }
                _ => {}
            }
        }
        let Some(status) = row.status else {
            return match row.until {
                // L'horloge distingue d'un coup d'œil un réveil d'un âge.
                Some(until) => slot
                    .gap(px(4.0))
                    .text_color(look.status(RowStatus::Woke))
                    .child(Icon::new(Lucide::AlarmClock).with_size(px(12.0)))
                    .child(wake_label(until, now))
                    .into_any_element(),
                None => slot.child(ago(row.since, now)).into_any_element(),
            };
        };
        slot.gap(px(4.0))
            .font_weight(typography::rendered_weight(inser_ui::appearance::FONT_SANS, FontWeight::MEDIUM))
            .text_color(look.status(status))
            .child(match status {
                // Au rythme du sablier de T3 Code : un tour par seconde.
                RowStatus::Working => inser_ui::primitives::spin(status_glyph(status), Duration::from_secs(1)).into_any_element(),
                _ => status_glyph(status).into_any_element(),
            })
            .child(status.label())
            .children(row.started.map(|at| div().child(working_time(now - at))))
            .into_any_element()
    }

    /// L'épingle d'une session, qui la retire.
    fn unpin(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::new(cx);
        let id = row.card.id.clone();
        let label = tr("Unpin session", "Désépingler la session");
        div()
            .id(SharedString::from(format!("agents-session-unpin-{id}")))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .flex_none()
            .cursor_pointer()
            .text_color(look.muted)
            .hover(move |d| d.text_color(look.title))
            .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Unpin session", "Désépingler la session"), w, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.store.update(cx, |s, cx| s.pin_session(&id, false, cx));
            }))
            .child(Icon::new(Lucide::Pin).with_size(px(12.0)))
            .into_any_element()
    }

    /// L'en-tête d'une section : son nom, son compte, et un chevron qui la replie.
    fn fold_header(&self, fold: &Fold, settling: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::new(cx);
        let (shelf, label, count) = (fold.shelf, fold.shelf.label(), fold.count);
        let bounds = self.bounds.clone();
        div()
            .id(SharedString::from(format!("agents-shelf-{}", shelf.key())))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(tr_format!("{label}: {count}", "{label} : {count}"))
            .aria_expanded(fold.open)
            .when(shelf == Shelf::Settled, |d| d.relative()
                .child(canvas(move |b, _, _| bounds.borrow_mut().insert(SETTLE_TARGET.into(), b), |_, _, _, _| {}).absolute().inset_0())
                .when(settling, |d| d.bg(cx.tokens().accent.opacity(0.14))))
            .mx(px(2.0))
            .h(typography::scaled(HEADER, cx))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .rounded(px(RADIUS))
            .text_role(META.weight(FontWeight::MEDIUM), cx)
            .text_color(look.muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |s, cx| s.toggle_shelf(shelf, cx))))
            .child(div().min_w_0().flex_1().truncate().child(if shelf == Shelf::Settled && settling { tr("Settle here", "Classer ici") } else { label }))
            .child(div().text_role(META.tabular(), cx).child(count.to_string()))
            .child(Icon::new(if fold.open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0)))
            .into_any_element()
    }

    fn show_more(&self, fold: &Fold, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::new(cx);
        let n = fold.hidden.min(SETTLED_PAGE);
        let label: SharedString = tr_format!("Show {n} more", "Afficher {n} de plus").into();
        let key = fold.shelf.key();
        div()
            .id(SharedString::from(format!("agents-shelf-more-{key}")))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .h(typography::scaled(SLIM, cx))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .px(px(INSET))
            .rounded(px(RADIUS))
            .text_role(TITLE.weight(FontWeight::NORMAL), cx)
            .text_color(look.muted)
            .cursor_pointer()
            .hover(move |d| d.bg(look.hover).text_color(look.title))
            .on_click(cx.listener(move |this, _, _, cx| {
                *this.more.entry(key.to_owned()).or_default() += SETTLED_PAGE;
                cx.notify();
            }))
            .child(Icon::new(Lucide::ChevronDown).with_size(px(16.0)))
            .child(label)
            .into_any_element()
    }

    /// La fiche de la session survolée, posée à droite de sa ligne.
    pub(super) fn details(&self, cx: &App) -> Option<AnyElement> {
        let id = self.hover.details.as_ref().filter(|_| self.menu.is_none() && self.snooze_menu.is_none() && self.renaming.is_none())?;
        let row = self.bounds.borrow().get(id).copied()?;
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let task = s.tasks.get(id)?;
        let loose = is_loose(&task.task_id, &task.repo);
        let project = if loose { tr("No project", "Sans projet").to_owned() } else { shown_project(&repo_name(&project_folder(&task.repo))) };
        let line = |icon: AnyElement, text: SharedString| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(16.0))
                .text_role(META, cx)
                .text_color(t.veil(0.75))
                .child(div().flex().flex_none().size(px(12.0)).items_center().justify_center().text_color(t.fg_muted).child(icon))
                .child(div().min_w_0().truncate().child(text))
        };
        let glyph = |icon: Lucide| Icon::new(icon).with_size(px(12.0)).into_any_element();
        let mut lines = vec![line(if loose { glyph(Lucide::SquareDashed) } else { monogram_tile(&project, 12.0, cx) }, project.into())];
        lines.extend(inser_agents::machine::name().map(|name| line(glyph(inser_agents::machine::icon()), name.into())));
        lines.extend(self.hover.branch.clone().map(|branch| line(glyph(Lucide::GitBranch), branch.into())));
        let model = model_line(s, id, &task.engine);
        let stack = crew::stack_of(&self.crews, s, id, &task.engine);
        let icon = inser_agents_ui::widgets::provider_icon::provider_icon(&task.engine, 12.0, t.fg_muted, cx);
        if let Some(stack) = &stack {
            lines.push(line(icon, stack.main_text().into()));
            if model != inser_agents::thread::notices::engine_name(&task.engine) {
                lines.push(line(glyph(Lucide::Bot), model.clone().into()));
            }
            lines.extend(stack.children_text().map(|text| line(glyph(Lucide::Bot), text.into())));
            lines.extend(stack.previous_text().map(|text| line(glyph(Lucide::ArrowLeftRight), text.into())));
        } else {
            lines.push(line(icon, model.clone().into()));
        }
        lines.extend(task.error.clone().filter(|_| task.state == inser_agents::harness::TaskState::Failed).map(|error| line(glyph(Lucide::CircleAlert), error.into())));
        Some(
            deferred(
                anchored().anchor(Anchor::TopLeft).position(point(row.right() + px(4.0), row.top())).snap_to_window_with_margin(px(8.0)).child(
                    inser_ui::primitives::floating(cx)
                        .id("agents-session-details")
                        .test_support()
                        .role(gpui_kit::Role::Tooltip)
                        .aria_label(SharedString::from(model))
                        .when_some(stack, |d, stack| d.aria_description(SharedString::from(stack.spoken())))
                        .max_w(px(320.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .p(px(12.0))
                        .child(div().text_role(META.weight(FontWeight::MEDIUM), cx).text_color(t.fg).pb(px(2.0)).child(shown_title(&s.title_of(id))))
                        .children(lines),
                ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// La liste vide, centrée : ce qu'elle attend, et le premier pas.
    pub(super) fn inbox_empty(&self, menu: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::new(cx);
        let s = self.store.read(cx);
        // Tant que le harness n'a pas répondu, rien ne dit que la liste est vide.
        if matches!(s.link, HarnessLink::Connecting { .. }) {
            return div().id(SESSION_LIST_ID).children(menu).into_any_element();
        }
        let groups = crate::sidebar::groups_of(s);
        let (searching, filter) = (!words(&s.session_query).is_empty(), s.project_filter.clone());
        let (text, action): (String, Option<(&str, &str)>) = if searching {
            (tr("No sessions found", "Aucune session trouvée").into(), None)
        } else if groups.is_empty() && s.listed_tasks().is_empty() {
            (tr("No projects yet", "Aucun projet pour l'instant").into(), Some(("agents-list-add-project", tr("Add project", "Ajouter un projet"))))
        } else if !filter.is_empty() {
            let name = groups.iter().find(|g| filter.len() == 1 && g.key == filter[0]).map(|g| shown_project(&g.name));
            let text = name.map_or_else(
                || tr("No sessions in these projects yet", "Aucune session dans ces projets").to_owned(),
                |name| tr_format!("No sessions in {name} yet", "Aucune session dans {name}"),
            );
            (text, Some(("agents-list-all-projects", tr("Show all projects", "Montrer tous les projets"))))
        } else {
            (tr("No sessions yet", "Aucune session pour l'instant").into(), None)
        };
        let store = self.store.clone();
        div()
            .id(SESSION_LIST_ID)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(24.0))
            .text_role(META, cx)
            .text_color(look.meta)
            .child(div().id("agents-list-empty").test_support().role(gpui_kit::Role::Heading).aria_label(SharedString::from(text.clone())).text_center().child(text))
            .children(action.map(|(id, label)| {
                div()
                    .id(id)
                    .test_support()
                    .role(gpui_kit::Role::Button)
                    .aria_label(label)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(cx.tokens().hairline)
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_role(META.size(11.0).weight(FontWeight::MEDIUM), cx)
                    .text_color(look.muted)
                    .cursor_pointer()
                    .hover(move |d| d.bg(look.hover).text_color(look.title))
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| if s.project_filter.is_empty() { s.set_adding_project(true, cx) } else { s.toggle_project_filter(None, cx) });
                    })
                    .child(label)
            }))
            .children(menu)
            .into_any_element()
    }
}

/// L'icône du projet d'une session ; sans projet, un carré pointillé.
fn project_mark(card: &Card, size: f32, cx: &App) -> AnyElement {
    if card.loose {
        return Icon::new(Lucide::SquareDashed).with_size(px(size)).text_color(cx.tokens().fg_faint).into_any_element();
    }
    monogram_tile(&card.project, size, cx)
}

/// L'icône du projet au bout d'une ligne ; `asleep` : en gris et pâle, la session est rangée.
fn sleeping(asleep: bool, card: &Card, cx: &App) -> AnyElement {
    if !asleep || card.loose {
        return div().flex_none().when(asleep, |d| d.opacity(0.4)).child(project_mark(card, 16.0, cx)).into_any_element();
    }
    div().flex_none().opacity(0.4).child(tile(&card.project, 16.0, cx.tokens().fg_muted, cx)).into_any_element()
}

/// L'icône d'un projet : ses initiales, dans sa couleur, sur un voile de cette couleur.
pub(crate) fn monogram_tile(name: &str, size: f32, cx: &App) -> AnyElement {
    let (dark, light) = PROJECT_COLORS[project_color(name)];
    tile(name, size, gpui_kit::rgb(if Look::new(cx).dark { dark } else { light }), cx)
}

fn tile(name: &str, size: f32, color: Rgba, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .size(px(size))
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(size / 4.0))
        .bg(Rgba { a: 0.14, ..color })
        .text_color(color)
        .text_role(typography::BODY.mono().weight(FontWeight::BOLD).leading(Leading::Inherit), cx)
        .text_size(px(size * 0.5625))
        .line_height(px(size))
        .child(project_initials(name))
        .into_any_element()
}

/// « GPT-6 Codex · Effort moyen » : le modèle de la session, son moteur à défaut.
fn model_line(s: &AgentsStore, id: &str, engine: &str) -> String {
    // Le compositeur peut avoir préparé un autre moteur pour le prochain envoi.
    let choice = s.meta.get(id).map(|meta| meta.choice_for(engine)).unwrap_or_default();
    let name = choice.model.as_ref().map(|model| {
        let known = s.models.get(engine).and_then(|models| inser_agents::model_choice::selected_model(models, model));
        known.map_or_else(|| model.clone(), |m| m.name.clone())
    });
    let name = name.unwrap_or_else(|| inser_agents::thread::notices::engine_name(engine).to_string());
    match choice.effort {
        Some(effort) => tr_format!("{name} · {} effort", "{name} · effort {}", inser_agents::model_choice::effort_label(&effort)),
        None => name,
    }
}

/// Le numéro du volet qui montre la session, quand il y en a plusieurs.
fn pane_number(pane: usize, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .flex_none()
        .rounded(px(4.0))
        .border_1()
        .border_color(t.hairline)
        .px(px(4.0))
        .text_role(typography::MICRO.mono(), cx)
        .text_color(t.fg_muted)
        .child((pane + 1).to_string())
        .into_any_element()
}

/// La dernière PR connue d'une session : son icône teintée par son état, et son numéro.
fn pr_badge(id: &str, pr: PrMark, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .child(pr_glyph(id, pr, cx))
        .child(div().text_role(META.tabular(), cx).child(format!("#{}", pr.number)))
        .into_any_element()
}

/// Une commande du coin droit, visible sous le pointeur ; `word` : son nom écrit à côté.
fn corner_button(id: String, icon: Lucide, size: f32, label: &'static str, word: Option<&'static str>, cx: &App) -> ObservedElement<Stateful<Div>> {
    let look = Look::new(cx);
    div()
        .id(SharedString::from(id))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .h(px(20.0))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .text_role(META, cx)
        .text_color(look.muted)
        .cursor_pointer()
        .hover(move |d| d.text_color(look.title))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
        // L'appui ne commence ni un glisser ni une sélection de la ligne.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(Icon::new(icon).with_size(px(size)))
        .children(word)
}
