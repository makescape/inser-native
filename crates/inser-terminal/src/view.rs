//! Un terminal : son émulateur, son shell (PTY d'inser-core) et sa grille dessinée en GPUI
//! (features/terminal/sessions.ts). Il garde son historique et son shell quand on change
//! d'onglet ou qu'on masque le panneau.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::index::Side;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, FontStyle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Rgba,
    ScrollEvent, SharedString, StatefulInteractiveElement, StrikethroughStyle, Styled, Task, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, font, outline, point, px, size,
};
use inser_core::commands::TerminalEvent;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_MONO;
use inser_ui::workspace::FolderId;

use crate::colors::{self, Palette};
use crate::emulator::{Emulator, ReplyColors, SelectKind, ViewPoint};
use crate::input::{self, Input};
use crate::keys::{self, Mods};

pub mod selection;

/// Hauteur de ligne du terminal d'Agent Orchestrator (xterm.js `lineHeight: 1.35`).
const LINE_HEIGHT: f32 = inser_ui::typography::TERMINAL_LINE_HEIGHT;
/// Marges du terminal (CSS `.xterm { padding: 4px 0 0 12px }`).
const PAD_TOP: f32 = 4.0;
const PAD_LEFT: f32 = 12.0;
/// Le PTY est redimensionné après une courte pause (comme `resizeTimer`).
const RESIZE_DELAY: Duration = Duration::from_millis(50);
/// Clignotement du curseur (xterm.js : `cursorBlink: true`).
const BLINK: Duration = Duration::from_millis(530);

/// Où lancer le shell : la machine de la racine et le dossier de départ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnTarget {
    pub machine: String,
    /// Dossier de départ, sur `machine` ; `None` : dossier personnel.
    pub cwd: Option<String>,
    pub folder_id: Option<FolderId>,
}

/// Ce que le panneau doit savoir d'un terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalViewEvent {
    /// Le shell est lancé : son nom (`pwsh`, `bash`…).
    Started { shell: String },
    /// Le shell s'est arrêté ou n'a pas pu partir (`None` : code inconnu).
    Exited { code: Option<i32> },
    /// Le shell relancé (dossier reconnecté).
    Restarted,
    /// Sortie normale (`exit`) : l'onglet se ferme, comme dans VS Code.
    CloseRequested,
}

/// Message local au terminal. Le flux du processus est transmis sans traduction.
fn exit_message(code: Option<i32>) -> String {
    let detail = code.map(|c| tr_format!(", exit code {c}", ", code {c}")).unwrap_or_default();
    tr_format!(
        "\r\n\x1b[2m[Process exited{detail}]\x1b[0m\r\n",
        "\r\n\x1b[2m[Processus terminé{detail}]\x1b[0m\r\n"
    )
}

/// Mesures d'une cellule, à la taille du texte du terminal.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CellMetrics {
    width: Pixels,
    height: Pixels,
    font_size: Pixels,
}

/// Géométrie de la grille au dernier affichage (coordonnées de la fenêtre).
#[derive(Clone, Copy, Debug)]
struct Geometry {
    bounds: Bounds<Pixels>,
    cell: CellMetrics,
}

#[derive(Default)]
struct Shell {
    /// Identifiant côté backend, une fois le shell lancé.
    id: Option<u32>,
    /// Incrémenté à chaque shell lancé ou arrêté : les messages d'un ancien shell sont ignorés.
    generation: u64,
    spawning: bool,
    exited: bool,
    /// Arrêté parce que sa racine est hors ligne ou introuvable : à rouvrir quand elle reviendra.
    suspended: bool,
    disposed: bool,
}

pub struct TerminalView {
    focus: FocusHandle,
    emulator: Emulator,
    target: SpawnTarget,
    shell: Shell,
    /// Saisie : en attente du lancement, puis à l'écrivain unique du shell.
    input: Input,
    geometry: Rc<Cell<Option<Geometry>>>,
    resize_task: Option<Task<()>>,
    reader_task: Option<Task<()>>,
    blink_task: Option<Task<()>>,
    blink_on: bool,
    selecting: bool,
    scroll_accum: f32,
    /// Dernier affichage (le panneau sait ainsi s'il est visible).
    painted: Rc<Cell<Option<Instant>>>,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    /// Un terminal dont le shell partira à son premier affichage (une fois sa taille connue).
    pub fn new(target: SpawnTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |this: &mut Self, _, cx| this.start_blink(cx)).detach();
        cx.on_blur(&focus, window, |this: &mut Self, _, cx| {
            this.blink_task = None;
            this.blink_on = true;
            cx.notify();
        })
        .detach();
        // Aucun shell ne survit à son onglet.
        cx.on_release(|this: &mut Self, cx| this.kill(cx)).detach();
        // Taille de police réglée (Réglages → Terminal) : colonnes et lignes recalculées.
        let settings = inser_ui::settings::SettingsHandle::get(cx);
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        Self {
            focus,
            emulator: Emulator::new(80, 24),
            target,
            shell: Shell::default(),
            input: Input::default(),
            geometry: Rc::new(Cell::new(None)),
            resize_task: None,
            reader_task: None,
            blink_task: None,
            blink_on: true,
            selecting: false,
            scroll_accum: 0.0,
            painted: Rc::new(Cell::new(None)),
        }
    }

    pub fn target(&self) -> &SpawnTarget {
        &self.target
    }

    pub fn set_folder_id(&mut self, folder_id: Option<FolderId>) {
        self.target.folder_id = folder_id;
    }

    pub fn is_exited(&self) -> bool {
        self.shell.exited
    }

    pub fn is_suspended(&self) -> bool {
        self.shell.suspended
    }

    /// Dernier affichage, s'il y en a eu un.
    pub fn last_painted(&self) -> Option<Instant> {
        self.painted.get()
    }

    /// Texte visible (tests, exemples).
    pub fn visible_text(&self) -> Vec<String> {
        self.emulator.visible_lines()
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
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

    // --- Shell -----------------------------------------------------------------------------

    /// Envoie des données au shell, dans l'ordre (en file tant qu'il n'est pas lancé).
    pub fn send(&mut self, data: String, _cx: &mut Context<Self>) {
        if self.shell.exited || self.shell.disposed || data.is_empty() {
            return;
        }
        // Écrivain arrêté sur une erreur : elle est affichée, la frappe est abandonnée.
        let _ = self.input.push(data);
    }

    /// Shell `id` lancé : un seul écrivain lui transmet la saisie, frappe après frappe ; une
    /// écriture refusée est affichée dans le terminal.
    fn start_writer(&mut self, id: u32, generation: u64, cx: &mut Context<Self>) {
        let rx = self.input.attach(generation);
        let written = inser_ui::core::run(cx, move |c| async move {
            input::write_all(rx, |data| {
                let c = c.clone();
                async move { inser_core::commands::terminal_write(&c.app, id, data).await }
            })
            .await
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = written.await {
                let _ = this.update(cx, |this, cx| this.write_failed(generation, e.to_string(), cx));
            }
        })
        .detach();
    }

    /// L'écrivain du shell `generation` s'est arrêté sur une erreur.
    fn write_failed(&mut self, generation: u64, error: String, cx: &mut Context<Self>) {
        // Shell arrêté ou remplacé entre-temps : l'erreur ne concerne plus ce terminal.
        if self.shell.disposed || self.shell.generation != generation || !self.input.is_current(generation) {
            return;
        }
        self.write_local(
            &tr_format!(
                "\r\n\x1b[31mUnable to send input to the shell: {error}\x1b[0m\r\n",
                "\r\n\x1b[31mImpossible d'envoyer la saisie au shell : {error}\x1b[0m\r\n"
            ),
            cx,
        );
    }

    /// Saisie de l'utilisateur : la vue revient en bas, la sélection s'efface.
    fn input(&mut self, data: String, cx: &mut Context<Self>) {
        self.emulator.scroll_to_bottom();
        self.emulator.clear_selection();
        self.reset_blink(cx);
        self.send(data, cx);
        cx.notify();
    }

    fn spawn(&mut self, cx: &mut Context<Self>) {
        self.shell.spawning = true;
        self.shell.generation += 1;
        let generation = self.shell.generation;
        let size = self.emulator.size();
        let (sink, mut rx) = inser_ui::core::sink_channel::<TerminalEvent>();
        let machine = self.target.machine.clone();
        let cwd = self.target.cwd.clone().map(Into::into);
        let spawned = inser_ui::core::run(cx, move |c| async move {
            inser_core::commands::terminal_spawn(&c.app, machine, cwd, size.cols as u16, size.rows as u16, sink).await
        });
        // Les sorties arrivent par lots : une seule mise à jour par lot.
        self.reader_task = Some(cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(next) = rx.try_recv() {
                    batch.push(next);
                }
                if this.update(cx, |this, cx| this.on_events(generation, batch, cx)).is_err() {
                    break;
                }
            }
        }));
        cx.spawn(async move |this, cx| {
            let result = spawned.await;
            let _ = this.update(cx, |this, cx| this.spawned(generation, result, cx));
        })
        .detach();
    }

    fn spawned(&mut self, generation: u64, result: inser_core::backend::Result<inser_core::commands::TerminalInfo>, cx: &mut Context<Self>) {
        self.shell.spawning = false;
        let stale = self.shell.disposed || self.shell.generation != generation;
        match result {
            Ok(info) if stale => {
                kill_backend(info.id, cx);
                // Arrêté puis remonté pendant le lancement : un shell neuf part.
                self.respawn_if_wanted(cx);
            }
            Ok(info) => {
                self.shell.id = Some(info.id);
                cx.emit(TerminalViewEvent::Started { shell: info.shell });
                // La taille a pu changer pendant le lancement.
                self.resize_backend(cx);
                // Frappes reçues pendant le lancement : en tête, dans l'ordre.
                self.start_writer(info.id, generation, cx);
            }
            Err(_) if stale => self.respawn_if_wanted(cx),
            Err(e) => {
                self.shell.exited = true;
                self.input.detach();
                self.write_local(&tr_format!("\x1b[31mUnable to start shell: {e}\x1b[0m\r\n", "\x1b[31mImpossible de lancer le shell : {e}\x1b[0m\r\n"), cx);
                cx.emit(TerminalViewEvent::Exited { code: None });
            }
        }
    }

    fn respawn_if_wanted(&mut self, cx: &mut Context<Self>) {
        if !self.shell.disposed && !self.shell.exited && self.shell.id.is_none() && self.geometry.get().is_some() {
            self.spawn(cx);
        }
    }

    fn on_events(&mut self, generation: u64, events: Vec<TerminalEvent>, cx: &mut Context<Self>) {
        if self.shell.disposed || self.shell.generation != generation {
            return;
        }
        let mut replies = Vec::new();
        for event in events {
            match event {
                TerminalEvent::Output { data } => replies.extend(self.emulator.feed(data.as_bytes())),
                TerminalEvent::Exit { code } => {
                    self.shell.exited = true;
                    self.shell.id = None;
                    self.input.detach();
                    if code == Some(0) {
                        cx.emit(TerminalViewEvent::CloseRequested);
                        return;
                    }
                    self.emulator.feed(exit_message(code).as_bytes());
                    cx.emit(TerminalViewEvent::Exited { code });
                }
            }
        }
        for reply in replies {
            self.send(reply, cx);
        }
        cx.notify();
    }

    /// Écrit dans le terminal sans passer par le shell (messages d'inser).
    fn write_local(&mut self, text: &str, cx: &mut Context<Self>) {
        self.emulator.feed(text.as_bytes());
        cx.notify();
    }

    fn resize_backend(&mut self, cx: &mut Context<Self>) {
        let (Some(id), false) = (self.shell.id, self.shell.exited) else {
            return;
        };
        let size = self.emulator.size();
        let resize = inser_ui::core::run(cx, move |c| async move {
            inser_core::commands::terminal_resize(&c.app, id, size.cols as u16, size.rows as u16).await
        });
        cx.background_executor().spawn(async move {
            let _ = resize.await;
        }).detach();
    }

    /// Tue le shell (fermeture de l'onglet).
    pub fn kill(&mut self, cx: &mut App) {
        if self.shell.disposed {
            return;
        }
        self.shell.disposed = true;
        self.input.detach();
        self.resize_task = None;
        self.reader_task = None;
        if let (Some(id), false) = (self.shell.id.take(), self.shell.exited) {
            kill_backend(id, cx);
        }
    }

    /// Arrête le shell sans fermer l'onglet : sa racine n'est plus montée (`missing` : introuvable).
    pub fn suspend(&mut self, missing: bool, cx: &mut Context<Self>) {
        if self.shell.disposed || self.shell.exited {
            return;
        }
        self.shell.exited = true;
        self.shell.suspended = true;
        self.shell.generation += 1;
        self.input.detach();
        self.reader_task = None;
        if let Some(id) = self.shell.id.take() {
            kill_backend(id, cx);
        }
        let why = if missing { tr("folder not found", "dossier introuvable") } else { tr("folder offline", "dossier hors ligne") };
        self.write_local(&tr_format!("\r\n\x1b[2m[Terminal stopped: {why}]\x1b[0m\r\n", "\r\n\x1b[2m[Terminal arrêté : {why}]\x1b[0m\r\n"), cx);
        cx.emit(TerminalViewEvent::Exited { code: None });
    }

    /// Racine remontée (reconnexion) : un shell neuf dans le même onglet.
    pub fn resume(&mut self, machine: String, cx: &mut Context<Self>) {
        if !self.shell.suspended || self.shell.disposed {
            return;
        }
        self.shell.suspended = false;
        self.shell.exited = false;
        self.shell.id = None;
        self.target.machine = machine;
        self.write_local(tr("\x1b[2m[Folder reconnected. New shell started.]\x1b[0m\r\n", "\x1b[2m[Dossier reconnecté : nouveau shell]\x1b[0m\r\n"), cx);
        cx.emit(TerminalViewEvent::Restarted);
        if self.geometry.get().is_some() && !self.shell.spawning {
            self.spawn(cx);
        }
    }

    /// Taille connue au dessin : colonnes et lignes recalculées, shell lancé la première fois.
    fn on_layout(&mut self, geometry: Geometry, cx: &mut Context<Self>) {
        let first = self.geometry.get().is_none();
        self.geometry.set(Some(geometry));
        let cell = geometry.cell;
        let width = (geometry.bounds.size.width - px(PAD_LEFT)).max(px(0.0));
        let height = (geometry.bounds.size.height - px(PAD_TOP)).max(px(0.0));
        let cols = (width / cell.width).floor() as usize;
        let rows = (height / cell.height).floor() as usize;
        if cols == 0 || rows == 0 {
            // Mesure impossible pendant une transition : la suivante corrigera.
            return;
        }
        self.emulator.cell_px = (f32::from(cell.width).round() as u16, f32::from(cell.height).round() as u16);
        if self.emulator.resize(cols, rows) {
            self.resize_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RESIZE_DELAY).await;
                let _ = this.update(cx, |this, cx| this.resize_backend(cx));
            }));
            cx.notify();
        }
        if first && self.shell.id.is_none() && !self.shell.spawning && !self.shell.exited {
            self.spawn(cx);
        }
    }

    // --- Clavier, presse-papiers ------------------------------------------------------------

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        match self.emulator.selection_text() {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    /// « Ajouter au message » : seule la sélection rendue part ; sans sélection, rien.
    fn add_to_message(&mut self, _: &inser_ui::actions::AddToMessage, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(message) = selection::selection_message(&self.emulator, &self.target, cx) {
            window.dispatch_action(Box::new(message), cx);
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let bracketed = self.emulator.mode().contains(TermMode::BRACKETED_PASTE);
        self.input(keys::paste_text(&text, bracketed), cx);
    }

    /// Raccourcis propres au terminal, puis touches spéciales ; le texte ordinaire passe par
    /// la saisie de texte (`EntityInputHandler`).
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        let ctrl = m.control || m.platform;
        let key = k.key.as_str();
        if ctrl && m.shift && key == "c" {
            self.copy(cx);
            cx.stop_propagation();
            return;
        }
        // Ctrl+C copie s'il y a une sélection, sinon interrompt (envoyé au shell).
        if ctrl && !m.shift && !m.alt && key == "c" && self.emulator.has_selection() {
            self.copy(cx);
            self.emulator.clear_selection();
            cx.notify();
            cx.stop_propagation();
            return;
        }
        // Ctrl+V, Ctrl+Maj+V : collage (encadré si le shell le demande).
        if ctrl && !m.alt && key == "v" {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
        // Maj+PgPréc / PgSuiv : défilement de l'historique.
        if m.shift && !ctrl && !m.alt && (key == "pageup" || key == "pagedown") {
            let rows = self.emulator.size().rows as i32;
            self.emulator.scroll(if key == "pageup" { rows } else { -rows });
            cx.notify();
            cx.stop_propagation();
            return;
        }
        let mods = Mods { ctrl: m.control, alt: m.alt, shift: m.shift };
        let app_cursor = self.emulator.mode().contains(TermMode::APP_CURSOR);
        if let Some(seq) = keys::to_esc(key, k.key_char.as_deref(), mods, app_cursor) {
            self.input(seq, cx);
            cx.stop_propagation();
        }
    }

    // --- Souris -----------------------------------------------------------------------------

    /// Cellule sous `position` (fenêtre), et le côté de la cellule.
    fn cell_at(&self, position: gpui_kit::Point<Pixels>) -> Option<(ViewPoint, Side)> {
        let g = self.geometry.get()?;
        let size = self.emulator.size();
        let x = f32::from(position.x - g.bounds.origin.x - px(PAD_LEFT)).max(0.0);
        let y = f32::from(position.y - g.bounds.origin.y - px(PAD_TOP)).max(0.0);
        let w = f32::from(g.cell.width);
        let col = ((x / w) as usize).min(size.cols - 1);
        let row = ((y / f32::from(g.cell.height)) as usize).min(size.rows - 1);
        let side = if x - col as f32 * w > w / 2.0 { Side::Right } else { Side::Left };
        Some((ViewPoint { row, col }, side))
    }

    fn mouse_mode(&self, modifiers: gpui_kit::Modifiers) -> bool {
        // Maj garde la sélection d'inser, comme dans xterm.js.
        self.emulator.mode().intersects(TermMode::MOUSE_MODE) && !modifiers.shift
    }

    fn report_mouse(&mut self, button: u8, at: ViewPoint, pressed: bool, cx: &mut Context<Self>) {
        let sgr = self.emulator.mode().contains(TermMode::SGR_MOUSE);
        let seq = mouse_report(button, at, pressed, sgr);
        if let Some(seq) = seq {
            self.send(seq, cx);
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((at, side)) = self.cell_at(event.position) else {
            return;
        };
        if self.mouse_mode(event.modifiers) {
            self.report_mouse(0, at, true, cx);
            return;
        }
        let kind = match event.click_count {
            2 => SelectKind::Word,
            n if n >= 3 => SelectKind::Line,
            _ => SelectKind::Simple,
        };
        self.emulator.start_selection(kind, at, side);
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some((at, side)) = self.cell_at(event.position) {
            self.emulator.update_selection(at, side);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.mouse_mode(event.modifiers) {
            if let Some((at, _)) = self.cell_at(event.position) {
                self.report_mouse(0, at, false, cx);
            }
            return;
        }
        self.selecting = false;
        if !self.emulator.has_selection() {
            self.emulator.clear_selection();
        }
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.geometry.get() else {
            return;
        };
        let delta = event.delta.pixel_delta(g.cell.height);
        self.scroll_accum += f32::from(delta.y) / f32::from(g.cell.height);
        let lines = self.scroll_accum.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_accum -= lines as f32;
        let mode = self.emulator.mode();
        if self.mouse_mode(event.modifiers) {
            if let Some((at, _)) = self.cell_at(event.position) {
                let button = if lines > 0 { 64 } else { 65 };
                for _ in 0..lines.unsigned_abs().min(5) {
                    self.report_mouse(button, at, true, cx);
                }
            }
        } else if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Écran alternatif (less, vim…) : la molette envoie des flèches.
            let app_cursor = mode.contains(TermMode::APP_CURSOR);
            let key = if lines > 0 { "up" } else { "down" };
            let seq = keys::to_esc(key, None, Mods::default(), app_cursor).unwrap_or_default();
            self.send(seq.repeat(lines.unsigned_abs() as usize), cx);
        } else {
            self.emulator.scroll(lines);
            cx.notify();
        }
        cx.stop_propagation();
    }

    // --- Dessin -----------------------------------------------------------------------------

    fn metrics(size: f32, window: &mut Window) -> CellMetrics {
        let font_size = px(size);
        let text = window.text_system();
        let id = text.resolve_font(&font(FONT_MONO));
        let width = text.advance(id, font_size, 'm').map(|s| s.width).unwrap_or(px(size * 0.6));
        CellMetrics { width, height: px((size * LINE_HEIGHT).round()), font_size }
    }

    /// Instantané de la grille visible, prêt à peindre.
    fn frame(&self, palette: &Palette, focused: bool) -> Frame {
        let term = self.emulator.term();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let overrides = content.colors;
        let size = self.emulator.size();
        let selection = content.selection;
        let cursor_point = content.cursor.point;
        let cursor_shape = content.cursor.shape;
        let mut rows: Vec<RowCells> = (0..size.rows).map(|_| RowCells::default()).collect();
        for indexed in content.display_iter {
            let row = indexed.point.line.0 + offset;
            if row < 0 || row as usize >= size.rows {
                continue;
            }
            let cell = indexed.cell;
            let col = indexed.point.column.0;
            let flags = cell.flags;
            if flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg_color = cell.fg;
            if flags.contains(Flags::BOLD) {
                fg_color = colors::brighten_bold(fg_color);
            }
            let mut fg = colors::resolve(fg_color, palette, overrides);
            let mut bg = colors::resolve(cell.bg, palette, overrides);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(Flags::DIM) {
                fg = colors::dim(fg, bg);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let selected = selection.is_some_and(|s| s.contains(indexed.point));
            let mut c = cell.c;
            if c == '\0' {
                c = ' ';
            }
            let mut text = String::new();
            text.push(c);
            if let Some(zero) = cell.zerowidth() {
                text.extend(zero.iter());
            }
            rows[row as usize].cells.push(CellPaint {
                col,
                text,
                fg,
                bg: (bg != palette.background).then_some(bg),
                selected,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                undercurl: flags.contains(Flags::UNDERCURL),
                strike: flags.contains(Flags::STRIKEOUT),
                wide: flags.contains(Flags::WIDE_CHAR),
            });
        }
        let cursor_row = cursor_point.line.0 + offset;
        let cursor = (cursor_shape != CursorShape::Hidden && cursor_row >= 0 && (cursor_row as usize) < size.rows)
            .then_some(CursorPaint {
                row: cursor_row as usize,
                col: cursor_point.column.0,
                shape: cursor_shape,
                focused,
                on: !focused || self.blink_on,
            });
        // Bloc plein : le caractère sous le curseur prend la couleur `cursor_text`.
        if let Some(cursor) = cursor.filter(|c| c.focused && c.on && c.shape == CursorShape::Block)
            && let Some(cell) = rows[cursor.row].cells.iter_mut().find(|c| c.col == cursor.col) {
                cell.fg = palette.cursor_text;
            }
        let history = self.emulator.history_size();
        let scrollbar = (history > 0).then(|| {
            let total = (history + size.rows) as f32;
            let top = (history - content.display_offset) as f32 / total;
            (top, size.rows as f32 / total)
        });
        Frame { rows, cursor, scrollbar, palette: *palette, focused, cols: size.cols }
    }
}

fn kill_backend(id: u32, cx: &mut App) {
    let kill = inser_ui::core::run(cx, move |c| async move { inser_core::commands::terminal_kill(&c.app, id).await });
    cx.background_executor().spawn(async move {
        let _ = kill.await;
    }).detach();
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

#[derive(Default)]
struct RowCells {
    cells: Vec<CellPaint>,
}

struct CellPaint {
    col: usize,
    text: String,
    fg: Rgba,
    bg: Option<Rgba>,
    selected: bool,
    bold: bool,
    italic: bool,
    underline: bool,
    undercurl: bool,
    strike: bool,
    wide: bool,
}

impl CellPaint {
    fn same_style(&self, other: &CellPaint) -> bool {
        self.fg == other.fg
            && self.bold == other.bold
            && self.italic == other.italic
            && self.underline == other.underline
            && self.undercurl == other.undercurl
            && self.strike == other.strike
    }
}

#[derive(Clone, Copy)]
struct CursorPaint {
    row: usize,
    col: usize,
    shape: CursorShape,
    focused: bool,
    on: bool,
}

struct Frame {
    rows: Vec<RowCells>,
    cursor: Option<CursorPaint>,
    /// Ascenseur : haut et hauteur, en fraction de la hauteur.
    scrollbar: Option<(f32, f32)>,
    palette: Palette,
    focused: bool,
    cols: usize,
}

fn hsla(c: Rgba) -> Hsla {
    c.into()
}

/// Peint la grille dans `bounds` (fond déjà peint par le conteneur).
fn paint_frame(frame: Frame, bounds: Bounds<Pixels>, cell: CellMetrics, window: &mut Window, cx: &mut App) {
    let origin = bounds.origin + point(px(PAD_LEFT), px(PAD_TOP));
    let cell_bounds = |row: usize, col: usize, cols: usize| {
        Bounds::new(
            origin + point(cell.width * col as f32, cell.height * row as f32),
            size(cell.width * cols as f32, cell.height),
        )
    };
    let palette = frame.palette;
    let selection = if frame.focused { palette.selection } else { palette.selection_inactive };
    // Fonds et sélection, par plages contiguës.
    for (row, cells) in frame.rows.iter().enumerate() {
        let mut run: Option<(usize, usize, Rgba)> = None;
        let flush = |run: &mut Option<(usize, usize, Rgba)>, window: &mut Window| {
            if let Some((start, end, color)) = run.take() {
                window.paint_quad(fill(cell_bounds(row, start, end - start), hsla(color)));
            }
        };
        for c in &cells.cells {
            let width = if c.wide { 2 } else { 1 };
            let color = if c.selected { Some(selection) } else { c.bg };
            match (color, run.as_mut()) {
                (Some(color), Some((_, end, current))) if *end == c.col && *current == color => *end = c.col + width,
                (Some(color), _) => {
                    flush(&mut run, window);
                    run = Some((c.col, c.col + width, color));
                }
                (None, _) => flush(&mut run, window),
            }
        }
        flush(&mut run, window);
    }
    // Curseur (sous le texte pour le bloc plein).
    if let Some(cursor) = frame.cursor.filter(|c| c.on) {
        let b = cell_bounds(cursor.row, cursor.col.min(frame.cols.saturating_sub(1)), 1);
        let color = hsla(palette.cursor);
        match (cursor.shape, cursor.focused) {
            (CursorShape::Block, true) => window.paint_quad(fill(b, color)),
            (CursorShape::Underline, true) => window.paint_quad(fill(
                Bounds::new(point(b.origin.x, b.origin.y + b.size.height - px(2.0)), size(b.size.width, px(2.0))),
                color,
            )),
            (CursorShape::Beam, true) => window.paint_quad(fill(Bounds::new(b.origin, size(px(2.0), b.size.height)), color)),
            _ => window.paint_quad(outline(b, color, gpui_kit::BorderStyle::Solid)),
        }
    }
    // Texte, par segments de même style ; un caractère large a son propre segment.
    for (row, cells) in frame.rows.iter().enumerate() {
        let mut i = 0;
        let list = &cells.cells;
        while i < list.len() {
            let first = &list[i];
            let mut j = i + 1;
            if !first.wide {
                while j < list.len()
                    && !list[j].wide
                    && list[j].col == list[j - 1].col + 1
                    && list[j].same_style(first)
                {
                    j += 1;
                }
            }
            let text: String = list[i..j].iter().map(|c| c.text.as_str()).collect();
            if !text.trim().is_empty() || first.underline || first.strike {
                paint_text(&text, first, row, cell, origin, window, cx);
            }
            i = j;
        }
    }
    // Ascenseur discret à droite (xterm : `scrollbarSliderBackground` = hairline).
    if let Some((top, height)) = frame.scrollbar {
        let h = bounds.size.height;
        let thumb = Bounds::new(
            point(bounds.origin.x + bounds.size.width - px(8.0), bounds.origin.y + h * top),
            size(px(6.0), (h * height).max(px(16.0))),
        );
        if height < 1.0 {
            window.paint_quad(fill(thumb, hsla(palette.scrollbar)).corner_radii(px(3.0)));
        }
    }
}

fn paint_text(text: &str, style: &CellPaint, row: usize, cell: CellMetrics, origin: gpui_kit::Point<Pixels>, window: &mut Window, cx: &mut App) {
    let color = hsla(style.fg);
    let mut f = font(FONT_MONO);
    if style.bold {
        f.weight = FontWeight::BOLD;
    }
    if style.italic {
        f.style = FontStyle::Italic;
    }
    let run = TextRun {
        len: text.len(),
        font: f,
        color,
        background_color: None,
        underline: style.underline.then_some(UnderlineStyle { thickness: px(1.0), color: Some(color), wavy: style.undercurl }),
        strikethrough: style.strike.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(color) }),
    };
    let width = if style.wide { cell.width * 2.0 } else { cell.width };
    let line = window.text_system().shape_line(SharedString::from(text.to_string()), cell.font_size, &[run], Some(width));
    let at = origin + point(cell.width * style.col as f32, cell.height * row as f32);
    let _ = line.paint(at, cell.height, TextAlign::Left, None, window, cx);
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = *cx.tokens();
        let palette = Palette::from_tokens(&tokens);
        let editor = inser_ui::appearance::surface(cx) == inser_ui::appearance::Surface::Editor;
        let palette = if editor { palette.on(tokens.chrome) } else { palette };
        let to_rgb = |c: Rgba| Rgb { r: (c.r * 255.0) as u8, g: (c.g * 255.0) as u8, b: (c.b * 255.0) as u8 };
        let mut ansi = [Rgb { r: 0, g: 0, b: 0 }; 16];
        for (i, c) in palette.ansi.iter().enumerate() {
            ansi[i] = to_rgb(*c);
        }
        self.emulator.colors = Some(ReplyColors {
            ansi,
            foreground: to_rgb(palette.foreground),
            background: to_rgb(palette.background),
            cursor: to_rgb(palette.cursor),
        });
        let focused = self.focus.is_focused(window);
        let size = inser_ui::settings::SettingsHandle::current(cx).terminal_font_size as f32;
        let cell = Self::metrics(size, window);
        let frame = self.frame(&palette, focused);
        let entity = cx.entity();
        let geometry = self.geometry.clone();
        let painted = self.painted.clone();
        let focus = self.focus.clone();
        let layout_entity = entity.clone();
        div()
            .id("terminal")
            .role(gpui_kit::Role::TextInput)
            .aria_label(tr("Terminal input", "Saisie du terminal"))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .bg(palette.background)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::add_to_message))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = Geometry { bounds, cell };
                        let changed = geometry.get().is_none_or(|g| g.bounds.size != bounds.size || g.cell != cell);
                        if changed {
                            layout_entity.update(cx, |this, cx| this.on_layout(next, cx));
                        } else {
                            geometry.set(Some(next));
                        }
                    },
                    move |bounds, _, window, cx| {
                        painted.set(Some(Instant::now()));
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                        paint_frame(frame, bounds, cell, window, cx);
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for TerminalView {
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
        self.input(text.to_string(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        // Composition IME en cours : le texte arrive à la validation.
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        // La fenêtre de l'IME se pose sur le curseur.
        let g = self.geometry.get()?;
        let cursor = self.emulator.term().grid().cursor.point;
        let row = (cursor.line.0 + self.emulator.display_offset() as i32).max(0) as f32;
        Some(Bounds::new(
            g.bounds.origin + point(px(PAD_LEFT) + g.cell.width * cursor.column.0 as f32, px(PAD_TOP) + g.cell.height * row),
            size(g.cell.width, g.cell.height),
        ))
    }

    fn character_index_for_point(&mut self, _: gpui_kit::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fin_de_processus_localisee_avec_ou_sans_code() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(exit_message(None), "\r\n\x1b[2m[Process exited]\x1b[0m\r\n");
        assert_eq!(exit_message(Some(17)), "\r\n\x1b[2m[Process exited, exit code 17]\x1b[0m\r\n");
        with_language(Language::French, || {
            assert_eq!(exit_message(None), "\r\n\x1b[2m[Processus terminé]\x1b[0m\r\n");
            assert_eq!(exit_message(Some(17)), "\r\n\x1b[2m[Processus terminé, code 17]\x1b[0m\r\n");
        });
    }

    #[test]
    fn signalement_souris_sgr_et_x10() {
        let at = ViewPoint { row: 2, col: 4 };
        assert_eq!(mouse_report(0, at, true, true).as_deref(), Some("\x1b[<0;5;3M"));
        assert_eq!(mouse_report(0, at, false, true).as_deref(), Some("\x1b[<0;5;3m"));
        assert_eq!(mouse_report(64, at, true, true).as_deref(), Some("\x1b[<64;5;3M"));
        assert_eq!(mouse_report(0, at, true, false).as_deref(), Some("\x1b[M %#"));
        assert_eq!(mouse_report(0, ViewPoint { row: 0, col: 300 }, true, false), None);
    }
}
