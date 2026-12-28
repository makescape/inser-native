//! La sélection du terminal Agents appartient à son fil, même détaché. La proposition
//! reprend le circuit de confirmation commun, sans basculer dans la fenêtre de l'éditeur.

use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use gpui_kit::Point;
use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_terminal::view::selection::terminal_selection;
use inser_ui::actions::{AddSelectionToMessage, AddToMessage, SelectionSource};
use inser_ui::workspace::LOCAL_MACHINE;

use super::*;
use crate::thread::excerpt_inbox::{ExcerptInbox, receive_selection};
use crate::widgets::menu::{MenuAlign, MenuItem, MenuKey, MenuPopup, MenuSide, MenuState, step_index};

#[derive(PartialEq)]
struct Selected {
    columns: (usize, usize),
    message: AddSelectionToMessage,
}

pub(super) struct SelectionMenu {
    at: Point<Pixels>,
    state: MenuState,
    epoch: u64,
    selected: Option<Selected>,
    _blur: Subscription,
}

/// Alacritty conserve le texte SGR 8 dans la grille et dans selection_to_string.
/// Contrôler les cellules avant toute extraction, y compris au bord d'un caractère large.
fn hidden_selection(emulator: &Emulator) -> bool {
    let Some(range) = emulator.term().renderable_content().selection else { return false };
    let grid = emulator.term().grid();
    let cols = emulator.size().cols;
    (range.start.line.0..=range.end.line.0).any(|line| {
        let row = &grid[Line(line)];
        let mut start = if line == range.start.line.0 { range.start.column.0 } else { 0 };
        let end = if line == range.end.line.0 { range.end.column.0 } else { cols - 1 };
        if start >= cols || end >= cols {
            return true;
        }
        if row[Column(start)].flags.contains(Flags::WIDE_CHAR_SPACER) {
            start = start.saturating_sub(1);
        }
        // Le dernier emplacement peut représenter un glyphe large reporté à la ligne suivante.
        (start..=end).any(|col| row[Column(col)].flags.contains(Flags::HIDDEN))
            || (row[Column(end)].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
                && line + 1 < emulator.size().rows as i32
                && grid[Line(line + 1)][Column(0)].flags.contains(Flags::HIDDEN))
    })
}

fn hidden_notice(cx: &mut App) {
    toast(cx, tr("Select only visible terminal text.", "Sélectionne uniquement du texte visible dans le terminal."), Tone::Info, ToastOptions::default());
}

impl TaskTerminal {
    /// Une action locale doit viser le même onglet et la même connexion, même sans sélection.
    pub(super) fn terminal_epoch(&self, cx: &mut App) -> Option<u64> {
        let task = self.task_id.as_ref();
        let tabs = ReviewTabs::global(cx);
        let agents = AgentsStore::try_global(cx)?;
        let store = agents.read(cx);
        let terminals = self.terminals.read(cx);
        let screens = self.screens.read(cx);
        if !store.session_connected(task) || !terminals.can_interact(self.id, task, cx) || !store.can_move_session(task)
            || store.released_copy(task).is_some()
            || !(store.is_detached(task) || store.shown_panes().get(store.active_pane()).is_some_and(|id| id == task))
            || !matches!(active_tab(&tabs.read(cx).tabs(task)), ReviewTab::Terminal { id } if *id == self.id)
            || !terminals.terminals_of(task).contains(&self.id)
            || screens.profiles.get(&self.id)? != &store.draft_profile()
        {
            return None;
        }
        matches!(terminals.views.get(&self.id)?, TermView::Running { .. } | TermView::Exited { .. }).then_some(store.epoch)
    }

    fn hidden_selection(&self, cx: &App) -> bool {
        self.screens.read(cx).emulators.get(&self.id).is_some_and(hidden_selection)
    }

    /// Une copie refusée consomme aussi Ctrl+C, pour ne pas interrompre le programme.
    pub(super) fn copy(&mut self, clear: bool, cx: &mut Context<Self>) -> bool {
        if !self.screens.read(cx).emulators.get(&self.id).is_some_and(Emulator::has_selection) {
            return false;
        }
        if self.terminal_epoch(cx).is_none() {
            return true;
        }
        if self.hidden_selection(cx) {
            hidden_notice(cx);
            return true;
        }
        if let Some(text) = self.screens.read(cx).emulators[&self.id].selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            if clear {
                self.forget_match();
                self.with_emulator(cx, |e| e.clear_selection());
            }
        }
        true
    }

    fn selected(&self, cx: &App) -> Option<Selected> {
        let task = self.task_id.as_ref();
        let folder = match self.terminals.read(cx).views.get(&self.id)? {
            TermView::Running { folder, .. } | TermView::Exited { folder, .. } => folder,
            _ => return None,
        };
        let emulator = self.screens.read(cx).emulators.get(&self.id)?;
        if hidden_selection(emulator) {
            return None;
        }
        let (first_line, last_line, text) = terminal_selection(emulator)?;
        let range = emulator.term().renderable_content().selection?;
        Some(Selected {
            // Deux occurrences identiques sur la même ligne restent deux sélections.
            columns: (range.start.column.0, range.end.column.0),
            message: AddSelectionToMessage {
                source: SelectionSource::Terminal {
                    machine: LOCAL_MACHINE.into(),
                    root: None,
                    remote: None,
                    cwd: Some(folder.clone()),
                    // Le titre piloté par le shell peut contenir du texte hors sélection.
                    title: None,
                    command: None,
                },
                first_line,
                last_line,
                columns: None,
                text,
                target: Some(task.to_owned()),
            },
        })
    }

    fn propose(&mut self, selected: Selected, cx: &mut Context<Self>) {
        if ExcerptInbox::try_global(cx).is_some_and(|inbox| inbox.read(cx).pending.is_some()) {
            toast(cx, tr("Finish or cancel the pending selection first.", "Termine ou annule la sélection en attente."), Tone::Info, ToastOptions::default());
            return;
        }
        receive_selection(&selected.message, cx);
        self.forget_match();
        self.with_emulator(cx, |e| e.clear_selection());
    }

    pub(super) fn add_to_message(&mut self, _: &AddToMessage, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.focus.is_focused(window) && self.terminal_epoch(cx).is_some() {
            if let Some(selected) = self.selected(cx) {
                self.propose(selected, cx);
            } else if self.hidden_selection(cx) {
                hidden_notice(cx);
            }
        }
    }

    pub(super) fn open_selection_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Les rapports de cette grille couvrent le bouton gauche et la molette.
        // Le clic droit est toujours local, même en mode souris.
        let Some(epoch) = self.terminal_epoch(cx) else { return };
        let selected = self.selected(cx);
        cx.stop_propagation();
        window.prevent_default();
        self.focus(window, cx);
        let mut state = MenuState::new(cx);
        state.open(Some(if selected.is_some() { 0 } else { 2 }), window, cx);
        let blur = cx.on_blur(&state.focus, window, |this, _, cx| {
            this.selection_menu = None;
            cx.notify();
        });
        self.selection_menu = Some(SelectionMenu { at: e.position, state, epoch, selected, _blur: blur });
        cx.notify();
    }

    fn finish_selection(&mut self, item: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut menu) = self.selection_menu.take() else { return };
        menu.state.close(None, window, cx);
        cx.notify();
        let Some(item) = item else { return };
        if self.terminal_epoch(cx) != Some(menu.epoch) || (item < 2 && self.selected(cx) != menu.selected) {
            toast(cx, tr("Select the terminal text again.", "Sélectionne à nouveau le texte du terminal."), Tone::Info, ToastOptions::default());
            return;
        }
        match item {
            0 => if let Some(selected) = menu.selected { self.propose(selected, cx); },
            1 if menu.selected.is_some() => { self.copy(false, cx); }
            2 => self.open_find(window, cx),
            3 => {
                self.forget_match();
                self.with_emulator(cx, Emulator::select_all);
            }
            4 => self.with_emulator(cx, Emulator::scroll_to_bottom),
            _ => {}
        }
    }

    pub(super) fn selection_popup(&self, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        let menu = self.selection_menu.as_ref()?;
        let grid = self.bounds.get()?;
        let (keys, close) = (cx.weak_entity(), cx.weak_entity());
        let selected = menu.selected.is_some();
        let enabled = [selected, selected, true, true, true];
        let items = [
            ("task-terminal-add", tr("Add to message", "Ajouter au message"), tr("Ctrl+Shift+I", "Ctrl+Maj+I")),
            ("task-terminal-copy", tr("Copy", "Copier"), "Ctrl+C"),
            ("task-terminal-find", tr("Find in terminal", "Rechercher dans le terminal"), if cfg!(target_os = "macos") { "Ctrl+F" } else { "Ctrl+Shift+F" }),
            ("task-terminal-select-all", tr("Select all", "Tout sélectionner"), ""),
            ("task-terminal-latest", tr("Jump to latest", "Aller à la dernière ligne"), ""),
        ];
        let popup = MenuPopup::localized("task-terminal-selection", "Terminal", "Terminal")
            .side(MenuSide::Bottom)
            .align(MenuAlign::Start)
            .width(typography::scaled(284.0, cx))
            .track_focus(&menu.state.focus)
            .active_index(menu.state.active)
            .on_close(move |w, cx| {
                let _ = close.update(cx, |this, cx| this.finish_selection(None, w, cx));
            })
            .on_key(move |key, w, cx| {
                let _ = keys.update(cx, |this, cx| {
                    let Some(menu) = this.selection_menu.as_mut() else { return };
                    match key {
                        MenuKey::Step(step) => {
                            menu.state.active = step_index(&enabled, menu.state.active, step);
                            cx.notify();
                        }
                        MenuKey::Close => this.finish_selection(None, w, cx),
                        MenuKey::Activate => {
                            let active = menu.state.active;
                            this.finish_selection(active, w, cx);
                        }
                    }
                });
            })
            // Un clic dans le menu ne doit pas commencer une nouvelle sélection dessous.
            .child(div().occlude().flex().flex_col().children(items.into_iter().enumerate().map(|(index, (id, name, key))| {
                MenuItem::new(id)
                    .name(name)
                    .disabled(!enabled[index])
                    .active(menu.state.active == Some(index))
                    .child(div().min_w_0().flex_1().truncate().child(name))
                    .child(div().flex_none().text_color(cx.tokens().fg_muted).child(inser_ui::keys::label(key)))
                    .on_select(cx.listener(move |this, _, w, cx| this.finish_selection(Some(index), w, cx)))
            })));
        // La grille touche le bord inférieur du panneau, quelle que soit la hauteur de son en-tête.
        // Le menu reste hors du contexte clavier Terminal pour ne rien envoyer au PTY.
        Some(div().absolute().size_0().left(menu.at.x - grid.origin.x).bottom(grid.bottom() - menu.at.y).child(popup))
    }
}
