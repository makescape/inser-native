//! Un onglet Terminal de la colonne de droite (`review/TaskTerminal.tsx`, lot 4, AC-4.2) : le
//! dossier où tourne le shell, puis le terminal lui-même, gardé quand l'onglet ou la session
//! change.
//!
//! Choix : le `TerminalView` d'inser-terminal lance et possède son propre PTY ; ici le PTY
//! appartient au store `TaskTerminals` d'inser-agents (privé à la session, fermé avant
//! suppression, archivage ou restauration). La vue reprend donc les pièces d'inser-terminal —
//! l'émulateur VT (`emulator::Emulator`), les couleurs (`colors`) et le clavier (`keys`) — et
//! dessine la grille elle-même, nourrie par `TaskTerminalsEvent::Output`. Les émulateurs vivent
//! dans un registre global ([`Screens`]) : l'historique reste quand l'onglet est remonté.
//! Souris comme dans inser-terminal (xterm.js) : sélection (simple, mot, ligne), copie par
//! Ctrl+Maj+C ou Ctrl+C s'il y a une sélection, signalement au programme qui le demande (Maj garde
//! la sélection) ; curseur clignotant quand le terminal a le focus.

/// US20 : le panneau des actions de projet de la session (définitions, accords, étapes).
pub mod project_actions_panel;
pub(super) mod find;
mod find_rows;
mod selection;

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use alacritty_terminal::index::Side;
use alacritty_terminal::term::TermMode;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, FontStyle, FontWeight, Global, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Rgba, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, StrikethroughStyle, Styled, Subscription, Task, TestSupportExt as _, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, font, outline, point, px, size,
};
use inser_agents::review::terminals::{LocalTerminal, TaskTerminals, TaskTerminalsEvent, TermView};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_terminal::colors::{self, Palette};
use inser_terminal::emulator::{Emulator, SelectKind, ViewPoint};
use inser_terminal::keys::{self, Mods};
use inser_ui::appearance::FONT_MONO;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _, size};


/// Hauteur de ligne du terminal d'Agent Orchestrator (xterm.js `lineHeight: 1.35`).
const LINE_HEIGHT: f32 = inser_ui::typography::TERMINAL_LINE_HEIGHT;
/// Marges de la grille (`px-2 pt-1.5` de l'hôte).
const PAD_TOP: f32 = 6.0;
const PAD_LEFT: f32 = 8.0;
/// Le PTY est redimensionné après une courte pause (anti-rebond de 50 ms).
const RESIZE_DELAY: Duration = Duration::from_millis(50);
/// Demi-période du clignotement du curseur (xterm.js : `cursorBlink: true`).
const BLINK: Duration = Duration::from_millis(530);
/// Hauteur maximale du panneau des actions de projet au-dessus du terminal (il défile au-delà).
const PROJECT_ACTIONS_MAX_H: f32 = 320.0;

// Drapeaux d'une cellule (`alacritty_terminal::term::cell::Flags`, 0.26).
const INVERSE: u16 = 1;
const BOLD: u16 = 1 << 1;
const ITALIC: u16 = 1 << 2;
const UNDERLINE: u16 = 1 << 3;
const WIDE_CHAR: u16 = 1 << 5;
const WIDE_CHAR_SPACER: u16 = 1 << 6;
const DIM: u16 = 1 << 7;
const HIDDEN: u16 = 1 << 8;
const STRIKEOUT: u16 = 1 << 9;
const ALL_UNDERLINES: u16 = UNDERLINE | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14);

/// Colonnes et lignes qui tiennent dans `width` × `height` px, pour une cellule donnée.
pub fn grid_size(width: f32, height: f32, cell_w: f32, cell_h: f32) -> (u16, u16) {
    if cell_w <= 0.0 || cell_h <= 0.0 {
        return (2, 1);
    }
    let cols = ((width - PAD_LEFT) / cell_w).floor().max(2.0) as u16;
    let rows = ((height - PAD_TOP) / cell_h).floor().max(1.0) as u16;
    (cols, rows)
}

/// La ligne d'état de l'onglet (dossier, shell, fin) ; `None` : en recherche du dossier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Resolving,
    Error(String),
    Folder { folder: String, shell: Option<String>, exit: Option<String> },
}

/// Le nom accessible de la zone de saisie : celui du terminal de l'éditeur, suivi du rang
/// affiché de l'onglet quand la session a plusieurs terminaux (« Terminal 2 »).
pub fn input_label(rank: Option<usize>) -> String {
    match rank {
        Some(n) => tr_format!("Terminal {n} input", "Saisie du terminal {n}"),
        None => tr("Terminal input", "Saisie du terminal").into(),
    }
}

/// Ce que dit l'en-tête d'un terminal selon sa vue.
pub fn status_of(view: Option<&TermView>) -> Status {
    match view {
        None | Some(TermView::Resolving) => Status::Resolving,
        Some(TermView::Error { error }) => Status::Error(error.clone()),
        Some(TermView::Running { folder, shell }) => Status::Folder { folder: folder.clone(), shell: shell.clone(), exit: None },
        Some(TermView::Exited { folder, code }) => Status::Folder {
            folder: folder.clone(),
            shell: None,
            exit: Some(match code {
                Some(c) => tr_format!("finished (exit code {c})", "terminé (code {c})"),
                None => tr("finished", "terminé").into(),
            }),
        },
    }
}

/// Les émulateurs des terminaux du mode Agents, par id, nourris par `TaskTerminals`.
pub struct Screens {
    emulators: HashMap<u64, Emulator>,
    /// La grille survit aux changements d'onglet et de fenêtre. Son profil la suit.
    profiles: HashMap<u64, String>,
    terminals: Entity<TaskTerminals>,
    _sub: Subscription,
}

struct ScreensGlobal(Entity<Screens>);
impl Global for ScreensGlobal {}

impl Screens {
    pub fn global(cx: &mut App) -> Entity<Screens> {
        if let Some(g) = cx.try_global::<ScreensGlobal>() {
            return g.0.clone();
        }
        let terminals = TaskTerminals::global(cx);
        let screens = cx.new(|cx| Screens {
            emulators: HashMap::new(),
            profiles: HashMap::new(),
            terminals: terminals.clone(),
            _sub: cx.subscribe(&terminals, |this: &mut Screens, _, ev: &TaskTerminalsEvent, cx| this.on_event(ev, cx)),
        });
        cx.set_global(ScreensGlobal(screens.clone()));
        screens
    }

    fn emulator(&mut self, id: u64) -> &mut Emulator {
        self.emulators.entry(id).or_insert_with(|| Emulator::new(80, 24))
    }

    fn on_event(&mut self, ev: &TaskTerminalsEvent, cx: &mut Context<Self>) {
        match ev {
            TaskTerminalsEvent::Output { id, data } => {
                let replies = self.emulator(*id).feed(data.as_bytes());
                for reply in replies {
                    let id = *id;
                    self.terminals.update(cx, |t, cx| t.write(id, reply, cx));
                }
            }
            TaskTerminalsEvent::Notice { id, text, error } => {
                // La fin du processus est atténuée. Un refus de lancement reste dans l'en-tête.
                let line = if *error { format!("\x1b[31m{text}\x1b[0m\r\n") } else { format!("\r\n\x1b[2m{text}\x1b[0m\r\n") };
                self.emulator(*id).feed(line.as_bytes());
            }
            TaskTerminalsEvent::View { id } => {
                // Fermé : son émulateur part avec lui.
                if !self.terminals.read(cx).views.contains_key(id) {
                    self.emulators.remove(id);
                    self.profiles.remove(id);
                }
            }
        }
        cx.notify();
    }
}

/// Mesures d'une cellule, à la taille du texte du terminal.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CellMetrics {
    width: Pixels,
    height: Pixels,
    font_size: Pixels,
}

struct CellPaint {
    col: usize,
    text: String,
    fg: Rgba,
    bg: Option<Rgba>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    wide: bool,
    selected: bool,
}

impl CellPaint {
    fn same_style(&self, other: &CellPaint) -> bool {
        self.fg == other.fg && self.bold == other.bold && self.italic == other.italic && self.underline == other.underline && self.strike == other.strike
    }
}

struct Frame {
    rows: Vec<Vec<CellPaint>>,
    cursor: Option<(usize, usize)>,
    focused: bool,
    palette: Palette,
    cols: usize,
}

fn frame_of(emulator: &Emulator, palette: &Palette, focused: bool, blink_on: bool) -> Frame {
    let term = emulator.term();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let overrides = content.colors;
    let selection = content.selection;
    let grid = emulator.size();
    let mut rows: Vec<Vec<CellPaint>> = (0..grid.rows).map(|_| Vec::new()).collect();
    for indexed in content.display_iter {
        let row = indexed.point.line.0 + offset;
        if row < 0 || row as usize >= grid.rows {
            continue;
        }
        let cell = indexed.cell;
        let flags = cell.flags.bits();
        if flags & WIDE_CHAR_SPACER != 0 {
            continue;
        }
        let fg_color = if flags & BOLD != 0 { colors::brighten_bold(cell.fg) } else { cell.fg };
        let mut fg = colors::resolve(fg_color, palette, overrides);
        let mut bg = colors::resolve(cell.bg, palette, overrides);
        if flags & INVERSE != 0 {
            std::mem::swap(&mut fg, &mut bg);
        }
        if flags & DIM != 0 {
            fg = colors::dim(fg, bg);
        }
        // SGR 8 : une couleur de fond ne suffit pas quand la sélection ou le curseur la remplace.
        let mut text = String::new();
        if flags & HIDDEN != 0 {
            text.push(' ');
        } else {
            text.push(if cell.c == '\0' { ' ' } else { cell.c });
            if let Some(zero) = cell.zerowidth() {
                text.extend(zero.iter());
            }
        }
        rows[row as usize].push(CellPaint {
            col: indexed.point.column.0,
            text,
            fg,
            bg: (bg != palette.background).then_some(bg),
            bold: flags & BOLD != 0,
            italic: flags & ITALIC != 0,
            underline: flags & ALL_UNDERLINES != 0,
            strike: flags & STRIKEOUT != 0,
            wide: flags & WIDE_CHAR != 0,
            selected: selection.is_some_and(|s| s.contains(indexed.point)),
        });
    }
    let cursor_row = content.cursor.point.line.0 + offset;
    let shown = emulator.mode().contains(TermMode::SHOW_CURSOR) && (!focused || blink_on);
    let cursor = (shown && cursor_row >= 0 && (cursor_row as usize) < grid.rows).then_some((cursor_row as usize, content.cursor.point.column.0));
    // Bloc plein : le caractère sous le curseur prend la couleur `cursor_text`.
    if focused
        && let Some((r, c)) = cursor
        && let Some(cell) = rows[r].iter_mut().find(|p| p.col == c)
    {
        cell.fg = palette.cursor_text;
    }
    Frame { rows, cursor, focused, palette: *palette, cols: grid.cols }
}

fn hsla(c: Rgba) -> Hsla {
    c.into()
}

fn paint_frame(frame: Frame, bounds: Bounds<Pixels>, cell: CellMetrics, window: &mut Window, cx: &mut App) {
    let origin = bounds.origin + point(px(PAD_LEFT), px(PAD_TOP));
    let cell_bounds = |row: usize, col: usize, cols: usize| {
        Bounds::new(origin + point(cell.width * col as f32, cell.height * row as f32), size(cell.width * cols as f32, cell.height))
    };
    let selection = if frame.focused { frame.palette.selection } else { frame.palette.selection_inactive };
    // Fonds et sélection, par cellule (les plages contiguës se recouvrent sans jour).
    for (row, cells) in frame.rows.iter().enumerate() {
        for c in cells {
            if let Some(bg) = if c.selected { Some(selection) } else { c.bg } {
                window.paint_quad(fill(cell_bounds(row, c.col, if c.wide { 2 } else { 1 }), hsla(bg)));
            }
        }
    }
    if let Some((row, col)) = frame.cursor {
        let b = cell_bounds(row, col.min(frame.cols.saturating_sub(1)), 1);
        let color = hsla(frame.palette.cursor);
        if frame.focused {
            window.paint_quad(fill(b, color));
        } else {
            window.paint_quad(outline(b, color, gpui_kit::BorderStyle::Solid));
        }
    }
    // Texte, par segments de même style ; un caractère large a son propre segment.
    for (row, list) in frame.rows.iter().enumerate() {
        let mut i = 0;
        while i < list.len() {
            let first = &list[i];
            let mut j = i + 1;
            if !first.wide {
                while j < list.len() && !list[j].wide && list[j].col == list[j - 1].col + 1 && list[j].same_style(first) {
                    j += 1;
                }
            }
            let text: String = list[i..j].iter().map(|c| c.text.as_str()).collect();
            if !text.trim().is_empty() || first.underline || first.strike {
                let color = hsla(first.fg);
                let mut f = font(FONT_MONO);
                if first.bold {
                    f.weight = FontWeight::BOLD;
                }
                if first.italic {
                    f.style = FontStyle::Italic;
                }
                let run = TextRun {
                    len: text.len(),
                    font: f,
                    color,
                    background_color: None,
                    underline: first.underline.then_some(UnderlineStyle { thickness: px(1.0), color: Some(color), wavy: false }),
                    strikethrough: first.strike.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(color) }),
                };
                let width = if first.wide { cell.width * 2.0 } else { cell.width };
                let line = window.text_system().shape_line(SharedString::from(text), cell.font_size, &[run], Some(width));
                let at = origin + point(cell.width * first.col as f32, cell.height * row as f32);
                let _ = line.paint(at, cell.height, TextAlign::Left, None, window, cx);
            }
            i = j;
        }
    }
}

pub struct TaskTerminal {
    task_id: SharedString,
    id: u64,
    /// Rang affiché de l'onglet parmi les terminaux de la session (« Terminal 2 ») ; `None` :
    /// seul terminal. Il nomme la zone de saisie, pas l'identifiant global `id`.
    rank: Option<usize>,
    focus: FocusHandle,
    terminals: Entity<TaskTerminals>,
    screens: Entity<Screens>,
    /// Taille de la grille au dernier affichage, et celle demandée au PTY.
    grid: Rc<Cell<Option<(u16, u16)>>>,
    /// Rectangle de la grille au dernier affichage (cellule sous la souris).
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    sent: Option<(u16, u16)>,
    resize_task: Option<Task<()>>,
    blink_task: Option<Task<()>>,
    blink_on: bool,
    selecting: bool,
    selection_menu: Option<selection::SelectionMenu>,
    find: Option<find::Search>,
    scroll_accum: f32,
    /// US20 : les actions de projet de la session, en tête de l'onglet quand la copie en définit.
    actions: Option<Entity<project_actions_panel::ProjectActionsPanel>>,
    _subs: Vec<Subscription>,
}

impl Focusable for TaskTerminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TaskTerminal {
    /// Le terminal `id` (onglet Terminal de `ReviewTabs`) de la session.
    pub fn new(task_id: impl Into<SharedString>, id: u64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id: SharedString = task_id.into();
        let terminals = TaskTerminals::global(cx);
        let screens = Screens::global(cx);
        let focus = cx.focus_handle();
        // Le terminal Bash est manuel. Même monter ce panneau lirait les scripts du projet.
        let actions = (!LocalTerminal::bash(cx)).then(|| {
            let task = task_id.clone();
            // US53 : Échap dans le panneau des actions rend le focus à ce terminal.
            let back = focus.clone();
            cx.new(|cx| {
                let mut panel = project_actions_panel::ProjectActionsPanel::new(task, cx);
                panel.return_focus_to(back);
                panel
            })
        });
        let mut subs = vec![
            cx.on_release(|this, cx| this.discard_find(cx)),
            cx.observe(&terminals, |_, _, cx| cx.notify()),
            cx.observe(&screens, |_, _, cx| cx.notify()),
            cx.on_focus(&focus, window, |this: &mut Self, _, cx| this.start_blink(cx)),
            cx.on_blur(&focus, window, |this: &mut Self, _, cx| {
                this.blink_task = None;
                this.blink_on = true;
                cx.notify();
            }),
        ];
        if let Some(panel) = &actions {
            let store = panel.read(cx).actions().clone();
            subs.push(cx.observe(&store, |_, _, cx| cx.notify()));
        }
        // Le terminal a le focus à l'ouverture de l'onglet.
        window.focus(&focus, cx);
        Self {
            task_id,
            id,
            rank: None,
            focus,
            terminals,
            screens,
            grid: Rc::new(Cell::new(None)),
            bounds: Rc::new(Cell::new(None)),
            sent: None,
            resize_task: None,
            blink_task: None,
            blink_on: true,
            selecting: false,
            selection_menu: None,
            find: None,
            scroll_accum: 0.0,
            actions,
            _subs: subs,
        }
    }

    /// U53-E03 · L'onglet de ce terminal est de nouveau montré (la colonne l'appelle) : le
    /// panneau des actions relit ce qui était resté muet faute de journal.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        if !LocalTerminal::bash(cx) && let Some(panel) = &self.actions {
            panel.update(cx, |p, cx| p.shown(cx));
        }
    }

    fn start_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_on = true;
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let alive = this
                    .update(cx, |this, cx| {
                        this.blink_on = !this.blink_on;
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// Le curseur reste allumé pendant la frappe.
    fn reset_blink(&mut self, cx: &mut Context<Self>) {
        if self.blink_task.is_some() {
            self.start_blink(cx);
        }
    }

    fn with_emulator<R>(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Emulator) -> R) -> R {
        let id = self.id;
        self.screens.update(cx, |s, cx| {
            let r = f(s.emulator(id));
            cx.notify();
            r
        })
    }

    fn mode(&self, cx: &App) -> TermMode {
        self.screens.read(cx).emulators.get(&self.id).map(|e| e.mode()).unwrap_or(TermMode::empty())
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Le rang de l'onglet parmi les terminaux de la session, tel que la bande d'onglets
    /// l'affiche (`None` : un seul terminal). Il change quand un autre terminal se ferme.
    pub fn set_rank(&mut self, rank: Option<usize>, cx: &mut Context<Self>) {
        if self.rank != rank {
            self.rank = rank;
            cx.notify();
        }
    }

    /// Saisie de l'utilisateur : la vue revient en bas, la sélection s'efface.
    fn send(&mut self, data: String, cx: &mut Context<Self>) {
        let id = self.id;
        self.forget_match();
        self.with_emulator(cx, |e| {
            e.scroll_to_bottom();
            e.clear_selection();
        });
        self.reset_blink(cx);
        self.terminals.update(cx, |t, cx| t.write(id, data, cx));
    }

    /// Envoi brut au shell (signalement souris : ni défilement, ni sélection touchés).
    fn report(&mut self, data: String, cx: &mut Context<Self>) {
        let id = self.id;
        self.terminals.update(cx, |t, cx| t.write(id, data, cx));
    }

    /// Nouvelle taille de la grille : le shell part à la première ; ensuite, PTY ajusté après 50 ms.
    fn on_grid(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        // Une ancienne vue peut encore recevoir une mesure pendant un changement d'hôte.
        if self.actions.is_none() != LocalTerminal::bash(cx) {
            return;
        }
        let id = self.id;
        let resized = self.screens.update(cx, |s, cx| {
            s.profiles.entry(id).or_insert_with(|| crate::thread::excerpt_inbox::current_profile(cx));
            s.emulator(id).resize(cols as usize, rows as usize)
        });
        if resized {
            self.invalidate_find(cx);
        }
        if self.sent.is_none() {
            self.sent = Some((cols, rows));
            let task = self.task_id.to_string();
            self.terminals.update(cx, |t, cx| t.start(id, &task, cols, rows, cx));
            return;
        }
        if self.sent == Some((cols, rows)) {
            return;
        }
        self.resize_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.actions.is_none() != LocalTerminal::bash(cx) {
                    return;
                }
                this.sent = Some((cols, rows));
                this.terminals.update(cx, |t, cx| t.resize(id, cols, rows, cx));
            });
        }));
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        let ctrl = m.control || m.platform;
        let key = k.key.as_str();
        if key == "escape" && self.find.is_some() {
            self.close_find(window, cx);
            return;
        }
        let mode = self.mode(cx);
        // Copier : Ctrl+Maj+C ; Ctrl+C s'il y a une sélection (sinon interrompt, envoyé au shell).
        if ctrl && m.shift && key == "c" {
            self.copy(false, cx);
            cx.stop_propagation();
            return;
        }
        if ctrl && !m.shift && !m.alt && key == "c" && self.copy(true, cx) {
            cx.stop_propagation();
            return;
        }
        // Coller : Ctrl+V, Ctrl+Maj+V.
        if ctrl && !m.alt && key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                self.send(keys::paste_text(&text, mode.contains(TermMode::BRACKETED_PASTE)), cx);
            }
            cx.stop_propagation();
            return;
        }
        // Maj+PgPréc / PgSuiv : défilement de l'historique.
        if m.shift && !ctrl && !m.alt && (key == "pageup" || key == "pagedown") {
            self.with_emulator(cx, |e| {
                let rows = e.size().rows as i32;
                e.scroll(if key == "pageup" { rows } else { -rows });
            });
            cx.stop_propagation();
            return;
        }
        let mods = Mods { ctrl: m.control, alt: m.alt, shift: m.shift };
        if let Some(seq) = keys::to_esc(key, k.key_char.as_deref(), mods, mode.contains(TermMode::APP_CURSOR)) {
            self.send(seq, cx);
            cx.stop_propagation();
        }
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let line = self.cell(cx).height;
        let delta = e.delta.pixel_delta(line);
        self.scroll_accum += f32::from(delta.y) / f32::from(line);
        let lines = self.scroll_accum.trunc() as i32;
        cx.stop_propagation();
        if lines == 0 {
            return;
        }
        self.scroll_accum -= lines as f32;
        let mode = self.mode(cx);
        if mouse_mode(mode, e.modifiers) {
            if let Some((at, _)) = self.cell_at(e.position, cx) {
                let button = if lines > 0 { 64 } else { 65 };
                for _ in 0..lines.unsigned_abs().min(5) {
                    if let Some(seq) = mouse_report(button, at, true, mode.contains(TermMode::SGR_MOUSE)) {
                        self.report(seq, cx);
                    }
                }
            }
        } else if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Écran alternatif (less, vim…) : la molette envoie des flèches.
            let key = if lines > 0 { "up" } else { "down" };
            let seq = keys::to_esc(key, None, Mods::default(), mode.contains(TermMode::APP_CURSOR)).unwrap_or_default();
            self.report(seq.repeat(lines.unsigned_abs() as usize), cx);
        } else {
            self.with_emulator(cx, |e| e.scroll(lines));
        }
    }

    // --- Souris -----------------------------------------------------------------------------

    /// Cellule sous `position` (fenêtre), et le côté de la cellule.
    fn cell_at(&self, position: gpui_kit::Point<Pixels>, cx: &App) -> Option<(ViewPoint, Side)> {
        let bounds = self.bounds.get()?;
        let cell = self.cell(cx);
        let grid = self.screens.read(cx).emulators.get(&self.id)?.size();
        let x = f32::from(position.x - bounds.origin.x - px(PAD_LEFT)).max(0.0);
        let y = f32::from(position.y - bounds.origin.y - px(PAD_TOP)).max(0.0);
        let w = f32::from(cell.width);
        let col = ((x / w) as usize).min(grid.cols.saturating_sub(1));
        let row = ((y / f32::from(cell.height)) as usize).min(grid.rows.saturating_sub(1));
        let side = if x - col as f32 * w > w / 2.0 { Side::Right } else { Side::Left };
        Some((ViewPoint { row, col }, side))
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        let Some((at, side)) = self.cell_at(e.position, cx) else {
            return;
        };
        let mode = self.mode(cx);
        if mouse_mode(mode, e.modifiers) {
            if let Some(seq) = mouse_report(0, at, true, mode.contains(TermMode::SGR_MOUSE)) {
                self.report(seq, cx);
            }
            return;
        }
        let kind = match e.click_count {
            2 => SelectKind::Word,
            n if n >= 3 => SelectKind::Line,
            _ => SelectKind::Simple,
        };
        self.forget_match();
        self.with_emulator(cx, |em| em.start_selection(kind, at, side));
        self.selecting = true;
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some((at, side)) = self.cell_at(e.position, cx) {
            self.with_emulator(cx, |em| em.update_selection(at, side));
        }
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let mode = self.mode(cx);
        if mouse_mode(mode, e.modifiers) {
            if let Some((at, _)) = self.cell_at(e.position, cx)
                && let Some(seq) = mouse_report(0, at, false, mode.contains(TermMode::SGR_MOUSE))
            {
                self.report(seq, cx);
            }
            return;
        }
        self.selecting = false;
        self.with_emulator(cx, |em| {
            if !em.has_selection() {
                em.clear_selection();
            }
        });
    }

    fn cell(&self, cx: &App) -> CellMetrics {
        let size_px = inser_ui::settings::SettingsHandle::current(cx).terminal_font_size as f32;
        let font_size = px(size_px);
        let text = cx.text_system();
        let id = text.resolve_font(&font(FONT_MONO));
        let width = text.advance(id, font_size, 'm').map(|s| s.width).unwrap_or(px(size_px * 0.6));
        CellMetrics { width, height: px((size_px * LINE_HEIGHT).round()), font_size }
    }
}

impl Render for TaskTerminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let palette = Palette::from_tokens(&t);
        let focused = self.focus.is_focused(window);
        let status = status_of(self.terminals.read(cx).views.get(&self.id));
        let failed = matches!(status, Status::Error(_));
        let waiting = matches!(status, Status::Resolving | Status::Folder { shell: None, exit: None, .. });
        let cell = self.cell(cx);
        let id = self.id;
        let blink_on = self.blink_on;
        // La taille vue au dernier affichage, lue avant ce rendu-ci.
        if let Some((cols, rows)) = self.grid.get() {
            self.on_grid(cols, rows, cx);
        }
        let frame = self.screens.update(cx, |s, _| {
            let emulator = s.emulator(id);
            let mut frame = frame_of(emulator, &palette, focused, blink_on);
            self.paint_match(emulator, &mut frame);
            frame
        });
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .border_b_1()
            .border_color(t.divider)
            .px(px(12.0))
            .py(px(6.0))
            .text_size(typography::scaled(size::XS, cx))
            .text_color(t.fg_muted)
            .map(|d| match status {
                Status::Resolving => {
                    let resolving = tr("Finding session folder…", "Recherche du dossier de la session…");
                    d.child(div().id("task-terminal-status").role(gpui_kit::Role::Label).aria_label(resolving).text_color(t.fg_faint).child(resolving).test_support())
                }
                Status::Error(error) => d.child(
                    div()
                        .id("task-terminal-error")
                        .role(gpui_kit::Role::Label)
                        .aria_label(error.clone())
                        .min_w_0()
                        .flex_1()
                        .text_color(t.diag_error)
                        .child(error)
                        .test_support(),
                ),
                Status::Folder { folder, shell, exit } => d
                    .child(
                        div()
                            .id("task-terminal-folder")
                            .role(gpui_kit::Role::Label)
                            .aria_label(folder.clone())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_role(typography::CODE_INLINE, cx)
                            .text_color(t.fg_faint)
                            .tooltip({
                                let folder = SharedString::from(folder.clone());
                                move |w, cx| inser_ui::primitives::tooltip(folder.clone(), w, cx)
                            })
                            .child(folder),
                    )
                    .when_some(shell.filter(|_| exit.is_none()), |d, shell| d.child(div().flex_none().child(shell)))
                    .when_some(exit, |d, exit| {
                        d.child(div().id("task-terminal-exit").role(gpui_kit::Role::Label).aria_label(exit.clone()).flex_none().text_color(t.diag_warning).child(exit))
                    }),
            });
        let grid = self.grid.clone();
        let painted = self.bounds.clone();
        let entity = cx.entity();
        let focus = self.focus.clone();
        let notify = cx.entity();
        // US20 : les actions de projet de la copie, au-dessus du shell qui tourne dans la même
        // copie ; hauteur bornée, défilement propre, le terminal garde le reste.
        let actions = self.actions.as_ref().filter(|p| !LocalTerminal::bash(cx) && p.read(cx).has_content(cx)).map(|panel| {
            div()
                .id("task-terminal-project-actions")
                .flex_none()
                .max_h(px(PROJECT_ACTIONS_MAX_H))
                .overflow_y_scroll()
                .border_b_1()
                .border_color(t.divider)
                .child(panel.clone())
                .test_support()
        });
        let panel = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .children(actions)
            .child(header);
        if failed {
            return panel;
        }
        let grid_view = canvas(
            move |bounds, _, cx| {
                let next = grid_size(f32::from(bounds.size.width), f32::from(bounds.size.height), f32::from(cell.width), f32::from(cell.height));
                if grid.get() != Some(next) {
                    grid.set(Some(next));
                    // Taille changée : un nouveau rendu l'applique.
                    notify.update(cx, |_, cx| cx.notify());
                }
            },
            move |bounds, _, window, cx| {
                if waiting {
                    return;
                }
                painted.set(Some(bounds));
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                paint_frame(frame, bounds, cell, window, cx);
            },
        )
        .size_full();
        if waiting {
            // Le premier rendu mesure la grille pour le PTY. Il ne propose aucune saisie
            // tant que le dossier puis le lancement du shell n'ont pas été confirmés.
            return panel.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" {
                            window.focus_prev(cx);
                            if this.focus.is_focused(window) {
                                window.blur(cx);
                            }
                            cx.stop_propagation();
                        }
                    }))
                    .child(grid_view),
            );
        }
        panel
            .child(self.with_find(
                div()
                    .id(("task-terminal", id))
                    // Rôle et nom du terminal de l'éditeur, avec le rang de l'onglet.
                    .role(gpui_kit::Role::TextInput)
                    .aria_label(input_label(self.rank))
                    .test_support()
                    .key_context(inser_terminal::KEY_CONTEXT)
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(t.panel)
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::open_selection_menu))
                    .on_action(cx.listener(Self::add_to_message))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_scroll(cx.listener(Self::on_scroll))
                    .child(grid_view),
                cx,
            ))
            .children(self.selection_popup(cx))
    }
}

impl EntityInputHandler for TaskTerminal {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.send(text.to_string(), cx);
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, _: &str, _: Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) {
        // Composition IME en cours : le texte arrive à la validation.
    }

    fn bounds_for_range(&mut self, _: Range<usize>, element: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(element)
    }

    fn character_index_for_point(&mut self, _: gpui_kit::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// Le programme veut la souris (Maj garde la sélection, comme dans xterm.js).
fn mouse_mode(mode: TermMode, modifiers: gpui_kit::Modifiers) -> bool {
    mode.intersects(TermMode::MOUSE_MODE) && !modifiers.shift
}

/// Signalement souris au programme (xterm : X10 ou SGR). `button` : 0 gauche, 64/65 molette.
fn mouse_report(button: u8, at: ViewPoint, pressed: bool, sgr: bool) -> Option<String> {
    let (x, y) = (at.col + 1, at.row + 1);
    if sgr {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{button};{x};{y}{end}"));
    }
    let b = if pressed { button } else { 3 };
    if x > 223 || y > 223 {
        return None;
    }
    let bytes = [32 + b, 32 + x as u8, 32 + y as u8];
    Some(format!("\x1b[M{}", bytes.iter().map(|&b| b as char).collect::<String>()))
}

/// Le texte visible d'un terminal (tests, accessibilité).
pub fn visible_text(screens: &Entity<Screens>, id: u64, cx: &App) -> Vec<String> {
    screens.read(cx).emulators.get(&id).map(find_rows::visible_lines).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taille_de_la_grille() {
        assert_eq!(grid_size(808.0, 406.0, 8.0, 20.0), (100, 20));
        assert_eq!(grid_size(0.0, 0.0, 8.0, 20.0), (2, 1));
        assert_eq!(grid_size(100.0, 100.0, 0.0, 20.0), (2, 1));
    }

    #[test]
    fn en_tete() {
        assert_eq!(status_of(None), Status::Resolving);
        assert_eq!(status_of(Some(&TermView::Error { error: "introuvable".into() })), Status::Error("introuvable".into()));
        assert_eq!(
            status_of(Some(&TermView::Exited { folder: "C:/w".into(), code: Some(2) })),
            Status::Folder { folder: "C:/w".into(), shell: None, exit: Some("finished (exit code 2)".into()) }
        );
        assert_eq!(
            status_of(Some(&TermView::Running { folder: "C:/w".into(), shell: Some("pwsh".into()) })),
            Status::Folder { folder: "C:/w".into(), shell: Some("pwsh".into()), exit: None }
        );
    }

    #[test]
    fn signalement_souris() {
        let at = ViewPoint { row: 2, col: 4 };
        assert_eq!(mouse_report(0, at, true, true).as_deref(), Some("\x1b[<0;5;3M"));
        assert_eq!(mouse_report(0, at, false, true).as_deref(), Some("\x1b[<0;5;3m"));
        assert_eq!(mouse_report(0, at, true, false).as_deref(), Some("\x1b[M %#"));
        assert_eq!(mouse_report(0, ViewPoint { row: 0, col: 300 }, true, false), None);
    }

    #[test]
    fn selection_et_copie_de_l_emulateur() {
        let mut e = Emulator::new(20, 4);
        e.feed(b"bonjour monde");
        e.start_selection(SelectKind::Word, ViewPoint { row: 0, col: 1 }, Side::Left);
        assert_eq!(e.selection_text().as_deref(), Some("bonjour"));
    }

    #[test]
    fn bits_des_drapeaux() {
        // Repères de la version 0.26 d'alacritty_terminal.
        assert_eq!(BOLD | ITALIC, 0b110);
        assert_eq!(WIDE_CHAR_SPACER, 64);
        assert_eq!(STRIKEOUT, 512);
    }
}

#[cfg(test)]
mod name_tests;

#[cfg(test)]
mod selection_tests;

#[cfg(test)]
mod find_tests;
