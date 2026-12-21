//! Émulateur VT d'un terminal : `alacritty_terminal` (comme Zed) nourri par la sortie du
//! PTY d'inser-core. Sans GPUI : testable seul.

use std::sync::{Arc, Mutex};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Config, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{Processor, Rgb};

/// Historique gardé (xterm.js : `scrollback: 5000`).
pub const SCROLLBACK: usize = 5000;

/// Événements de l'émulateur, relevés après chaque écriture.
#[derive(Clone, Default)]
pub struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}

/// Taille d'une grille en cellules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Cellule de la zone visible : ligne (0 en haut de l'écran) et colonne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewPoint {
    pub row: usize,
    pub col: usize,
}

/// Type de sélection à la souris : simple, mot (double clic), ligne (triple clic).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectKind {
    Simple,
    Word,
    Line,
}

pub struct Emulator {
    term: Term<Listener>,
    parser: Processor,
    events: Listener,
    /// Couleurs rendues aux requêtes OSC 10/11/12 et OSC 4 (premier plan, fond, ANSI).
    pub colors: Option<ReplyColors>,
    /// Taille de la cellule en pixels (réponses aux requêtes de taille).
    pub cell_px: (u16, u16),
    title: Option<String>,
}

/// Couleurs de base, pour répondre aux programmes qui les demandent.
#[derive(Clone, Copy, Debug)]
pub struct ReplyColors {
    pub ansi: [Rgb; 16],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
}

impl Emulator {
    pub fn new(cols: usize, rows: usize) -> Self {
        let events = Listener::default();
        let config = Config { scrolling_history: SCROLLBACK, ..Config::default() };
        let size = GridSize { cols: cols.max(2), rows: rows.max(1) };
        Self {
            term: Term::new(config, &size, events.clone()),
            parser: Processor::new(),
            events,
            colors: None,
            cell_px: (8, 16),
            title: None,
        }
    }

    pub fn term(&self) -> &Term<Listener> {
        &self.term
    }

    pub fn size(&self) -> GridSize {
        GridSize { cols: self.term.columns(), rows: self.term.screen_lines() }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Écrit la sortie du shell ; rend les réponses à renvoyer au shell (requêtes d'état).
    pub fn feed(&mut self, data: &[u8]) -> Vec<String> {
        self.parser.advance(&mut self.term, data);
        let events = match self.events.0.lock() {
            Ok(mut events) => std::mem::take(&mut *events),
            Err(_) => Vec::new(),
        };
        let mut replies = Vec::new();
        for event in events {
            match event {
                Event::PtyWrite(text) => replies.push(text),
                Event::Title(title) => self.title = Some(title),
                Event::ResetTitle => self.title = None,
                Event::ColorRequest(index, format) => {
                    if let Some(color) = self.reply_color(index) {
                        replies.push(format(color));
                    }
                }
                Event::TextAreaSizeRequest(format) => {
                    let size = self.size();
                    replies.push(format(WindowSize {
                        num_lines: size.rows as u16,
                        num_cols: size.cols as u16,
                        cell_width: self.cell_px.0,
                        cell_height: self.cell_px.1,
                    }));
                }
                _ => {}
            }
        }
        replies
    }

    fn reply_color(&self, index: usize) -> Option<Rgb> {
        if let Some(c) = self.term.colors()[index] {
            return Some(c);
        }
        let colors = self.colors?;
        Some(match index {
            0..=15 => colors.ansi[index],
            16..=255 => crate::colors::indexed_256(index as u8)?,
            256 => colors.foreground,
            257 => colors.background,
            258 => colors.cursor,
            _ => return None,
        })
    }

    /// Nouvelle taille ; `true` si elle a changé.
    pub fn resize(&mut self, cols: usize, rows: usize) -> bool {
        let size = GridSize { cols: cols.max(2), rows: rows.max(1) };
        if size == self.size() {
            return false;
        }
        self.term.resize(size);
        true
    }

    /// Fait défiler l'historique : positif vers le haut (lignes anciennes).
    pub fn scroll(&mut self, lines: i32) {
        if lines != 0 {
            self.term.scroll_display(Scroll::Delta(lines));
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        if self.display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
        }
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    fn point(&self, at: ViewPoint) -> Point {
        let size = self.size();
        let at = Point::new(at.row.min(size.rows - 1), Column(at.col.min(size.cols - 1)));
        viewport_to_point(self.display_offset(), at)
    }

    pub fn start_selection(&mut self, kind: SelectKind, at: ViewPoint, side: Side) {
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        let point = self.point(at);
        self.term.selection = Some(Selection::new(ty, point, side));
    }

    pub fn update_selection(&mut self, at: ViewPoint, side: Side) {
        let point = self.point(at);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, side);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn select_all(&mut self) {
        let size = self.size();
        let start = Point::new(Line(-(self.history_size() as i32)), Column(0));
        let end = Point::new(Line(size.rows as i32 - 1), Column(size.cols - 1));
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        self.term.selection = Some(selection);
    }

    /// Texte sélectionné, s'il y en a (une sélection vide n'en est pas une).
    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// Lignes visibles, espaces de fin retirés (tests, accessibilité).
    pub fn visible_lines(&self) -> Vec<String> {
        let size = self.size();
        let offset = self.display_offset() as i32;
        (0..size.rows as i32)
            .map(|row| {
                let line = Line(row - offset);
                let text = self.term.bounds_to_string(Point::new(line, Column(0)), Point::new(line, Column(size.cols - 1)));
                text.trim_end_matches(['\n', ' ']).to_string()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_et_retours_a_la_ligne() {
        let mut e = Emulator::new(20, 4);
        e.feed(b"bonjour\r\nmonde");
        let lines = e.visible_lines();
        assert_eq!(lines[0], "bonjour");
        assert_eq!(lines[1], "monde");
    }

    #[test]
    fn sequences_de_couleur_et_effacement() {
        let mut e = Emulator::new(20, 3);
        e.feed(b"\x1b[31mrouge\x1b[0m ok");
        assert_eq!(e.visible_lines()[0], "rouge ok");
        e.feed(b"\x1b[2J\x1b[H");
        assert_eq!(e.visible_lines()[0], "");
    }

    #[test]
    fn historique_et_defilement() {
        let mut e = Emulator::new(10, 2);
        for i in 0..6 {
            e.feed(format!("l{i}\r\n").as_bytes());
        }
        assert!(e.history_size() >= 4);
        assert_eq!(e.display_offset(), 0);
        e.scroll(2);
        assert_eq!(e.display_offset(), 2);
        e.scroll_to_bottom();
        assert_eq!(e.display_offset(), 0);
    }

    #[test]
    fn selection_et_copie() {
        let mut e = Emulator::new(20, 3);
        e.feed(b"echo bonjour");
        e.start_selection(SelectKind::Simple, ViewPoint { row: 0, col: 5 }, Side::Left);
        e.update_selection(ViewPoint { row: 0, col: 11 }, Side::Right);
        assert_eq!(e.selection_text().as_deref(), Some("bonjour"));
        e.start_selection(SelectKind::Word, ViewPoint { row: 0, col: 1 }, Side::Left);
        assert_eq!(e.selection_text().as_deref(), Some("echo"));
        e.clear_selection();
        assert!(!e.has_selection());
    }

    #[test]
    fn reponse_a_la_requete_de_position_du_curseur() {
        let mut e = Emulator::new(20, 3);
        let replies = e.feed(b"ab\x1b[6n");
        assert_eq!(replies, vec!["\x1b[1;3R".to_string()]);
    }

    #[test]
    fn redimensionnement() {
        let mut e = Emulator::new(20, 3);
        assert!(!e.resize(20, 3));
        assert!(e.resize(40, 10));
        assert_eq!(e.size(), GridSize { cols: 40, rows: 10 });
    }

    #[test]
    fn modes_demandes_par_le_programme() {
        let mut e = Emulator::new(20, 3);
        e.feed(b"\x1b[?1h\x1b[?2004h");
        assert!(e.mode().contains(TermMode::APP_CURSOR));
        assert!(e.mode().contains(TermMode::BRACKETED_PASTE));
        e.feed(b"\x1b[?1049h");
        assert!(e.mode().contains(TermMode::ALT_SCREEN));
    }
}
