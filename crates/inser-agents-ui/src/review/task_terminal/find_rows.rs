//! Recherche sur les lignes visuelles de l'écran actif et de son historique.
//! L'index ne retient ni texte ni copie des occurrences, seulement un cumul par ligne.

use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use inser_agents::search::fold_chars;
use inser_agents::thread::find::{match_ranges, needle_of};

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Hit {
    line: i32,
    start: usize,
    end: usize,
}

impl Hit {
    pub(super) fn visible_row(self, emulator: &Emulator) -> Option<usize> {
        let row = self.line + emulator.display_offset() as i32;
        (row >= 0 && row < emulator.size().rows as i32).then_some(row as usize)
    }

    pub(super) fn reveal(self, emulator: &mut Emulator) {
        if self.visible_row(emulator).is_none() {
            let center = emulator.size().rows as i32 / 2;
            let target = (center - self.line).clamp(0, emulator.history_size() as i32);
            emulator.scroll(target - emulator.display_offset() as i32);
        }
    }

    pub(super) fn select(self, emulator: &mut Emulator) {
        if let Some(row) = self.visible_row(emulator) {
            emulator.start_selection(SelectKind::Simple, ViewPoint { row, col: self.start }, Side::Left);
            emulator.update_selection(ViewPoint { row, col: self.end }, Side::Right);
        }
    }

    pub(super) fn paint(self, emulator: &Emulator, frame: &mut Frame) {
        if let Some(row) = self.visible_row(emulator) {
            for cell in &mut frame.rows[row] {
                if (self.start..=self.end).contains(&cell.col) {
                    cell.selected = true;
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Matches {
    lines: Vec<(i32, usize)>,
}

impl Matches {
    pub(super) fn count(&self) -> usize {
        self.lines.last().map_or(0, |(_, count)| *count)
    }

    pub(super) fn scan(&mut self, emulator: &Emulator, query: &str) {
        self.lines.clear();
        let needle = needle_of(query);
        if needle.is_empty() || needle.contains('\0') {
            return;
        }
        let mut text = String::new();
        for line in -(emulator.history_size() as i32)..emulator.size().rows as i32 {
            read_line(emulator, line, &mut text, None);
            let count = if text.is_ascii() {
                text.make_ascii_lowercase();
                text.matches(&needle).count()
            } else {
                fold_chars(&text).matches(&needle).count()
            };
            if count > 0 {
                self.lines.push((line, self.count() + count));
            }
        }
    }

    pub(super) fn at(&self, emulator: &Emulator, query: &str, index: usize) -> Option<Hit> {
        let i = self.lines.partition_point(|(_, count)| *count <= index);
        let (line, _) = *self.lines.get(i)?;
        if line < -(emulator.history_size() as i32) || line >= emulator.size().rows as i32 {
            return None;
        }
        let nth = if i == 0 { index } else { index - self.lines[i - 1].1 };
        let mut text = String::new();
        let mut columns = Vec::new();
        read_line(emulator, line, &mut text, Some(&mut columns));
        let (start, end) = *match_ranges(&text, query).get(nth)?;
        Some(Hit { line, start: columns[start], end: columns[end - 1] })
    }
}

/// Le texte accessible suit le même masquage que la grille et sa recherche.
pub(super) fn visible_lines(emulator: &Emulator) -> Vec<String> {
    let first = -(emulator.display_offset() as i32);
    let mut text = String::new();
    (first..first + emulator.size().rows as i32).map(|line| {
        read_line(emulator, line, &mut text, None);
        text.trim_end_matches([' ', '\0']).replace('\0', " ")
    }).collect()
}

/// Les plages du moteur sont en octets UTF-8. Sur la seule ligne du résultat actif, rapporter
/// chaque octet à sa cellule de base, marques combinantes et glyphes de deux colonnes compris.
fn read_line(emulator: &Emulator, line: i32, text: &mut String, mut columns: Option<&mut Vec<usize>>) {
    let row = &emulator.term().grid()[Line(line)];
    text.clear();
    for col in 0..emulator.size().cols {
        let cell = &row[Column(col)];
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        if cell.flags.contains(Flags::HIDDEN) {
            // Séparateur impossible à chercher. Deux fragments visibles ne doivent pas se joindre.
            text.push('\0');
            if cell.flags.contains(Flags::WIDE_CHAR) {
                text.push('\0');
            }
        } else {
            text.push(if cell.c == '\0' { ' ' } else { cell.c });
            if let Some(zero) = cell.zerowidth() {
                text.extend(zero);
            }
        }
        if let Some(map) = &mut columns {
            map.resize(text.len(), col);
        }
    }
}
