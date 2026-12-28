//! Recherche dans la sortie du terminal de la session. Le champ est frère de la grille :
//! ni ses frappes ni sa taille ne sont transmises au shell.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AnyElement, KeyBinding, actions};
use inser_agents::review::tabs::ReviewTabs;
use inser_agents::thread::find::{counter, step};
use inser_ui::primitives::Lucide;

use super::*;
use super::find_rows::{Hit, Matches};
use crate::review::ui::{header_bar, icon_button};

actions!(agents_terminal_find, [FindInTerminal, NextMatch, PreviousMatch, CloseFind]);

pub(in crate::review) fn init(cx: &mut App) {
    // Ctrl+F seul appartient au shell. Sur Mac, binding traduit Ctrl en Cmd.
    let keys = if cfg!(target_os = "macos") { "ctrl-f" } else { "ctrl-shift-f" };
    let open = inser_ui::keys::binding(keys, FindInTerminal, Some("AgentsTaskTerminal"), cx);
    let input = Some("AgentsTerminalFind > Input");
    cx.bind_keys([
        open,
        KeyBinding::new("enter", NextMatch, input),
        KeyBinding::new("shift-enter", PreviousMatch, input),
        KeyBinding::new("escape", CloseFind, Some("AgentsTerminalFind")),
    ]);
}

pub(super) struct Search {
    input: Entity<InputState>,
    epoch: u64,
    matches: Matches,
    index: usize,
    current: Option<Hit>,
    owns_selection: bool,
    refresh: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

enum Update {
    Query,
    Navigate(i8),
    Output,
}

impl TaskTerminal {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.check_find(cx);
        let Some(epoch) = self.terminal_epoch(cx) else { return };
        let find = self.find.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in terminal", "Rechercher dans le terminal")));
            let tabs = ReviewTabs::global(cx);
            let store = AgentsStore::global(cx);
            let subs = vec![
                cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) && this.find.as_ref().is_some_and(|s| s.input == input) {
                        this.update_find(Update::Query, cx);
                    }
                }),
                cx.observe(&tabs, |this, _, cx| this.check_find(cx)),
                cx.observe(&store, |this, _, cx| this.check_find(cx)),
                cx.subscribe(&self.terminals, |this, _, event: &TaskTerminalsEvent, cx| match event {
                    TaskTerminalsEvent::Output { id, .. } | TaskTerminalsEvent::Notice { id, .. } if *id == this.id => this.invalidate_find(cx),
                    TaskTerminalsEvent::View { id } if *id == this.id => this.check_find(cx),
                    _ => {}
                }),
            ];
            Search { input, epoch, matches: Matches::default(), index: 0, current: None, owns_selection: false, refresh: None, _subs: subs }
        });
        find.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn check_find(&mut self, cx: &mut Context<Self>) {
        if let Some(find) = &self.find && Some(find.epoch) != self.terminal_epoch(cx) {
            self.discard_find(cx);
            cx.notify();
        }
    }

    /// Une sélection manuelle reste celle de l'utilisateur, même à la fermeture de la recherche.
    pub(super) fn forget_match(&mut self) {
        if let Some(find) = &mut self.find {
            find.owns_selection = false;
            find.current = None;
        }
    }

    fn clear_match(&mut self, cx: &mut App) {
        if self.find.as_ref().is_some_and(|find| find.owns_selection) {
            self.screens.update(cx, |screens, cx| {
                if let Some(emulator) = screens.emulators.get_mut(&self.id) {
                    emulator.clear_selection();
                    cx.notify();
                }
            });
        }
        self.forget_match();
    }

    pub(super) fn discard_find(&mut self, cx: &mut App) {
        self.clear_match(cx);
        self.find = None;
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.discard_find(cx);
        self.focus(window, cx);
        cx.notify();
    }

    /// Les coordonnées d'historique changent à chaque sortie. Regrouper les rafales, mais
    /// relire immédiatement la grille si l'utilisateur navigue avant la fin du délai.
    pub(super) fn invalidate_find(&mut self, cx: &mut Context<Self>) {
        if self.find.is_none() {
            return;
        }
        self.clear_match(cx);
        let Some(find) = &mut self.find else { return };
        if find.refresh.is_none() {
            find.refresh = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let _ = this.update(cx, |this, cx| this.update_find(Update::Output, cx));
            }));
            cx.notify();
        }
    }

    fn update_find(&mut self, update: Update, cx: &mut Context<Self>) {
        self.check_find(cx);
        self.clear_match(cx);
        let Some(find) = &mut self.find else { return };
        let stale = find.refresh.take().is_some();
        let query = find.input.read(cx).value();
        self.screens.update(cx, |screens, cx| {
            let Some(emulator) = screens.emulators.get_mut(&self.id) else { return };
            if stale || matches!(update, Update::Query) {
                find.matches.scan(emulator, &query);
            }
            let count = find.matches.count();
            let last = count.saturating_sub(1);
            find.index = match update {
                Update::Query => last,
                Update::Navigate(delta) => step(find.index.min(last), count, delta),
                Update::Output => find.index.min(last),
            };
            find.current = find.matches.at(emulator, &query, find.index);
            if let Some(hit) = find.current && !matches!(update, Update::Output) {
                hit.reveal(emulator);
                if !emulator.has_selection() {
                    hit.select(emulator);
                    find.owns_selection = true;
                }
                cx.notify();
            }
        });
        cx.notify();
    }

    fn navigate(&mut self, delta: i8, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.update_find(Update::Navigate(delta), cx);
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    pub(super) fn paint_match(&self, emulator: &Emulator, frame: &mut Frame) {
        if let Some(hit) = self.find.as_ref().and_then(|s| s.current) {
            hit.paint(emulator, frame);
        }
    }

    fn find_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let emulator = self.screens.read(cx).emulators.get(&self.id)?;
        let at_top = find.current.and_then(|hit| hit.visible_row(emulator)).is_some_and(|row| row < 3);
        let count = if find.input.read(cx).value().trim().is_empty() {
            String::new()
        } else if find.refresh.is_some() {
            "…".into()
        } else {
            counter(find.index, find.matches.count())
        };
        let empty = find.refresh.is_none() && find.matches.count() == 0;
        let arrow = |id: &'static str, icon, label: &'static str, delta| {
            icon_button(id, icon, label, empty, cx.listener(move |this, _, w, cx| this.navigate(delta, w, cx)), cx)
        };
        Some(header_bar(cx)
            .id("terminal-find")
            .test_support()
            .key_context("AgentsTerminalFind")
            .on_action(cx.listener(|this, _: &NextMatch, w, cx| this.navigate(1, w, cx)))
            .on_action(cx.listener(|this, _: &PreviousMatch, w, cx| this.navigate(-1, w, cx)))
            .on_action(cx.listener(|this, _: &CloseFind, w, cx| this.close_find(w, cx)))
            .absolute().right_0().w_full().max_w(px(400.)).min_w_0()
            .map(|d| if at_top { d.bottom_0() } else { d.top_0() })
            .occlude().bg(cx.tokens().panel).border_1().border_color(cx.tokens().divider)
            .rounded(px(6.)).shadow_md().px(px(6.)).py(px(4.)).gap(px(2.))
            .child(div().min_w_0().flex_1().text_color(cx.tokens().fg)
                .child(inser_ui::field::bare_input(&find.input, typography::INPUT.size(size::XS), cx)))
            .child(div().id("terminal-find-count").test_support().role(gpui_kit::Role::Label)
                .aria_label(count.clone()).whitespace_nowrap().tabular_nums().child(count))
            .child(arrow("terminal-find-previous", Lucide::ChevronUp, tr("Previous result (Shift+Enter)", "Résultat précédent (Maj+Entrée)"), -1))
            .child(arrow("terminal-find-next", Lucide::ChevronDown, tr("Next result (Enter)", "Résultat suivant (Entrée)"), 1))
            .child(icon_button("terminal-find-close", Lucide::X, tr("Close search (Esc)", "Fermer la recherche (Échap)"),
                false, cx.listener(|this, _, w, cx| this.close_find(w, cx)), cx))
            .into_any_element())
    }

    pub(super) fn with_find(&self, grid: impl IntoElement, cx: &Context<Self>) -> impl IntoElement {
        div()
            .relative().flex().flex_col().flex_1().min_h_0().min_w_0()
            .key_context("AgentsTaskTerminal")
            .on_action(cx.listener(|this, _: &FindInTerminal, w, cx| this.open_find(w, cx)))
            .child(grid)
            .children(self.find_bar(cx))
    }
}
