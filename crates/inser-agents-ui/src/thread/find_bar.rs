//! Recherche dans le fil (`thread/FindBar.tsx`, AC-3.5), ouverte par Ctrl+F en mode Agents : un
//! champ en haut à droite du fil, le compteur (« 2 sur 7 », « Aucun résultat »), précédent et
//! suivant (Maj+Entrée, Entrée), Échap ferme. La chronologie fournit ses lignes
//! ([`FindBar::set_rows`]) et écoute [`FindEvent`] : elle ouvre ce qu'il faut (`FindTarget::open`)
//! et surligne l'occurrence `ordinal` de `query` dans le bloc `key` (`thread::find::match_ranges`).

use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, BoxShadow, Context, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, actions, div, point, px,
};
use inser_agents::thread::find::{FindBlock, counter, find_blocks, hit_at, locate, needle_of, step, total};
use inser_agents::thread::rows::Row;
use inser_core::i18n::tr;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _, size};

use super::queue_tray::th_icon_button;
use crate::theme::ThreadTheme;

actions!(agents_find, [FindNext, FindPrevious, FindClose]);

/// Contexte clavier de la barre.
pub const KEY_CONTEXT: &str = "AgentsFindBar";
const TOP_PX: f32 = 8.0;
const HEIGHT_REM: f32 = 2.0;

/// Entrée, Maj+Entrée, Échap dans le champ de recherche.
pub fn init(cx: &mut App) {
    let ctx = Some("AgentsFindBar > Input");
    cx.bind_keys([
        KeyBinding::new("enter", FindNext, ctx),
        KeyBinding::new("shift-enter", FindPrevious, ctx),
        KeyBinding::new("escape", FindClose, ctx),
    ]);
}

/// L'occurrence à montrer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindTarget {
    /// La recherche (telle que saisie ; repliée par `match_ranges`).
    pub query: String,
    /// Le bloc qui l'affiche (`user:…`, `text:…`, `reasoning:…`, `head:…`, `input:…`, `output:…`…).
    pub key: String,
    /// Son rang dans le bloc.
    pub ordinal: usize,
    /// Les replis, groupes et étapes à ouvrir pour la montrer.
    pub open: Vec<String>,
}

/// Ce que la barre demande au fil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindEvent {
    /// Montrer cette occurrence (`None` : plus rien à montrer, retirer la surbrillance).
    Reveal(Option<FindTarget>),
    /// La barre se ferme (Échap, croix).
    Closed,
}

pub(super) struct FindPosition {
    query: String,
    shown: Option<(String, String, usize)>,
    selection: std::ops::Range<usize>,
    reversed: bool,
}

/// La barre de recherche.
pub struct FindBar {
    input: Entity<InputState>,
    rows: Rc<Vec<Row>>,
    turning: bool,
    blocks: Vec<FindBlock>,
    query: String,
    index: usize,
    /// L'occurrence montrée : gardée quand le fil change, tant qu'elle existe.
    shown: Option<(String, String, usize)>,
    /// Le fil est large (`.th-gutter` : 3 rem de marge au lieu de 0,75).
    wide: bool,
    _subscription: Subscription,
}

impl EventEmitter<FindEvent> for FindBar {}

impl FindBar {
    pub(super) fn bottom(cx: &App) -> f32 {
        TOP_PX + f32::from(ThreadTheme::get(cx).rem(HEIGHT_REM))
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::at(None, window, cx)
    }

    pub(super) fn position(&self, cx: &App) -> FindPosition {
        let input = self.input.read(cx);
        FindPosition {
            query: self.query.clone(),
            shown: self.shown.clone(),
            selection: input.selected_range(),
            reversed: input.is_selection_reversed(),
        }
    }

    pub(super) fn at(position: Option<FindPosition>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in thread", "Rechercher dans le fil")));
        let (query, shown) = match position {
            Some(p) => {
                input.update(cx, |s, cx| {
                    s.set_value(p.query.clone(), window, cx);
                    s.set_selected_range_with_direction(p.selection, p.reversed, cx);
                });
                (p.query, p.shown)
            }
            None => (String::new(), None),
        };
        let subscription = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.query = input.read(cx).value().to_string();
                this.refresh(cx);
            }
        });
        Self {
            input,
            rows: Rc::default(),
            turning: false,
            blocks: vec![],
            query,
            index: 0,
            shown,
            wide: false,
            _subscription: subscription,
        }
    }

    /// Les lignes du fil (à chaque changement) ; `turning` : un tour est en cours.
    pub fn set_rows(&mut self, rows: Vec<Row>, turning: bool, cx: &mut Context<Self>) {
        self.set_shared_rows(Rc::new(rows), turning, cx);
    }

    pub(super) fn set_shared_rows(&mut self, rows: Rc<Vec<Row>>, turning: bool, cx: &mut Context<Self>) {
        if self.turning == turning && Rc::ptr_eq(&self.rows, &rows) {
            return;
        }
        self.rows = rows;
        self.turning = turning;
        self.refresh(cx);
    }

    pub(super) fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    pub fn input_focus_handle(&self, cx: &App) -> gpui_kit::FocusHandle {
        self.input.focus_handle(cx)
    }

    pub(super) fn resume_input(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// À chaque Ctrl+F : le champ reprend le focus, son texte choisi.
    pub fn focus_input(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
    }

    pub fn set_wide(&mut self, wide: bool, cx: &mut Context<Self>) {
        if self.wide != wide {
            self.wide = wide;
            cx.notify();
        }
    }

    /// Pose la recherche (exemples, rappel d'une recherche) comme si elle avait été saisie.
    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Après un défilement manuel, rouvrir le même extrait doit retrouver son occurrence.
        if self.query == query {
            return self.go(self.index, cx);
        }
        self.input.update(cx, |s, cx| s.set_value(query.to_string(), window, cx));
        self.query = query.to_string();
        self.refresh(cx);
    }

    /// La liste a déjà choisi un bloc. Ne pas ouvrir la première occurrence
    /// homonyme pendant la mise à jour du champ.
    pub(super) fn set_passage(&mut self, passage: &inser_agents::search::Passage, window: &mut Window, cx: &mut Context<Self>) {
        let blocks = find_blocks(&self.rows, &passage.query, self.turning);
        let Some(index) = locate(&blocks, &passage.key, 0) else { return };
        if self.query != passage.query {
            self.input.update(cx, |s, cx| s.set_value(passage.query.clone(), window, cx));
            self.query.clone_from(&passage.query);
        }
        self.blocks = blocks;
        self.go(index, cx);
    }

    /// Occurrence suivante (1) ou précédente (-1), comme Entrée et Maj+Entrée.
    pub fn step(&mut self, direction: i8, cx: &mut Context<Self>) {
        self.next(direction, cx);
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Nombre total d'occurrences.
    pub fn count(&self) -> usize {
        total(&self.blocks)
    }

    fn go(&mut self, index: usize, cx: &mut Context<Self>) {
        self.index = index;
        let target = hit_at(&self.blocks, index).map(|hit| FindTarget {
            query: self.query.clone(),
            key: hit.block.key.clone(),
            ordinal: hit.ordinal,
            open: hit.block.open.clone(),
        });
        self.shown = target.as_ref().map(|t| (t.query.clone(), t.key.clone(), t.ordinal));
        cx.emit(FindEvent::Reveal(target));
        cx.notify();
    }

    /// Une autre recherche, ou un fil qui a bougé : l'occurrence montrée reste si elle existe encore.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.blocks = find_blocks(&self.rows, &self.query, self.turning);
        let kept = self
            .shown
            .as_ref()
            .filter(|(q, _, _)| *q == self.query)
            .and_then(|(_, key, ordinal)| locate(&self.blocks, key, *ordinal));
        match kept {
            Some(i) => {
                self.index = i;
                cx.notify();
            }
            None => self.go(0, cx),
        }
    }

    fn next(&mut self, direction: i8, cx: &mut Context<Self>) {
        let count = self.count();
        if count > 0 {
            self.go(step(self.index, count, direction), cx);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(FindEvent::Closed);
    }
}

impl Render for FindBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let count = self.count();
        let searching = !needle_of(&self.query).is_empty();
        let disabled = count == 0;
        let arrow = |id: &'static str, icon: Lucide, label: &'static str, direction: i8, cx: &mut Context<Self>| {
            th_icon_button(id, icon, label, &th)
                .when(disabled, |d| d.opacity(0.5))
                .when(!disabled, |d| d.on_click(cx.listener(move |this, _, _, cx| this.next(direction, cx))))
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(TOP_PX))
            .flex()
            .justify_end()
            .px(if self.wide { th.rem(3.0) } else { px(12.0) })
            .child(
                div()
                    .id("find-bar")
                    .test_support()
                    .w_full()
                    .max_w(th.rem(17.5))
                    .min_w_0()
                    .key_context(KEY_CONTEXT)
                    .on_action(cx.listener(|this, _: &FindNext, _, cx| this.next(1, cx)))
                    .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.next(-1, cx)))
                    .on_action(cx.listener(|this, _: &FindClose, _, cx| this.close(cx)))
                    .flex()
                    .h(th.rem(HEIGHT_REM))
                    .items_center()
                    .gap(px(4.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(th.border)
                    .bg(th.card)
                    .pl(px(8.0))
                    .pr(px(4.0))
                    .text_size(th.text(size::XS))
                    .shadow(vec![BoxShadow {
                        color: th.shadow_soft.into(),
                        offset: point(px(0.0), px(10.0)),
                        blur_radius: px(15.0),
                        spread_radius: px(-3.0),
                        inset: false,
                    }])
                    .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::Search).with_size(th.rem(0.875))))
                    .child(div().flex_1().min_w_0().text_color(th.foreground).child(inser_ui::field::bare_input(&self.input, typography::INPUT.size(size::XS), cx)))
                    .child({
                        let shown = SharedString::from(if searching { counter(self.index, count) } else { String::new() });
                        div()
                            .id("find-count")
                            .test_support()
                            .role(gpui_kit::Role::Label)
                            .aria_label(shown.clone())
                            .when(searching, |d| d.min_w(th.rem(2.5)))
                            .flex()
                            .justify_end()
                            .whitespace_nowrap()
                            .tabular_nums()
                            .text_color(if count > 0 { th.muted_fg } else { th.warning_fg })
                            .child(shown)
                    })
                    .child(arrow("find-prev", Lucide::ChevronUp, tr("Previous result (Shift+Enter)", "Résultat précédent (Maj+Entrée)"), -1, cx))
                    .child(arrow("find-next", Lucide::ChevronDown, tr("Next result (Enter)", "Résultat suivant (Entrée)"), 1, cx))
                    .child(
                        th_icon_button("find-close", Lucide::X, tr("Close search (Esc)", "Fermer la recherche (Échap)"), &th)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            )
    }
}
