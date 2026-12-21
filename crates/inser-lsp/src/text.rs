//! Conversions pures entre l'éditeur (octets dans un `Rope`) et le LSP (lignes et
//! colonnes UTF-16) : positions, changements incrémentaux, éditions de texte, snippets.
//!
//! L'éditeur de gpui-component lit ses propres `Position` en caractères (pas en UTF-16) :
//! ce qui lui est rendu passe par `editor_position`.

use gpui_kit::component::input::{InputEdit, Rope, RopeExt};
use lsp_types::{Position, Range, TextDocumentContentChangeEvent, TextEdit};

/// Ligne `row` sans son retour à la ligne (ni `\r`).
fn line_text(rope: &Rope, row: usize) -> String {
    let mut line = rope.slice_line(row).to_string();
    if line.ends_with('\r') {
        line.pop();
    }
    line
}

/// Décalage en octets de la colonne UTF-16 `col` dans `line`, bornée à la ligne.
fn utf16_col_to_byte(line: &str, col: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in line.char_indices() {
        if units >= col {
            return byte;
        }
        units += ch.len_utf16();
    }
    line.len()
}

/// Ramène `offset` sur une limite de caractère, vers le début.
fn floor_boundary(rope: &Rope, offset: usize) -> usize {
    let mut offset = offset.min(rope.len());
    while offset > 0 && !rope.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Position LSP → décalage en octets dans `rope`, bornée au document.
pub fn to_offset(rope: &Rope, pos: Position) -> usize {
    let row = pos.line as usize;
    if row >= rope.lines_len() {
        return rope.len();
    }
    let line = line_text(rope, row);
    rope.line_start_offset(row) + utf16_col_to_byte(&line, pos.character as usize)
}

/// Décalage en octets → position LSP (UTF-16).
pub fn to_position(rope: &Rope, offset: usize) -> Position {
    let offset = floor_boundary(rope, offset);
    let point = rope.offset_to_point(offset);
    let line = rope.slice_line(point.row).to_string();
    let col = point.column.min(line.len());
    Position::new(point.row as u32, line[..col].encode_utf16().count() as u32)
}

pub fn to_range(rope: &Rope, from: usize, to: usize) -> Range {
    Range::new(to_position(rope, from), to_position(rope, to))
}

/// Décalage en octets → position de l'éditeur (colonnes en caractères).
pub fn editor_position(rope: &Rope, offset: usize) -> Position {
    let offset = floor_boundary(rope, offset);
    let point = rope.offset_to_point(offset);
    let line = rope.slice_line(point.row).to_string();
    let col = point.column.min(line.len());
    Position::new(point.row as u32, line[..col].chars().count() as u32)
}

/// Position LSP → position de l'éditeur, pour le même texte.
pub fn lsp_to_editor(rope: &Rope, pos: Position) -> Position {
    editor_position(rope, to_offset(rope, pos))
}

pub fn lsp_range_to_editor(rope: &Rope, range: Range) -> Range {
    Range::new(lsp_to_editor(rope, range.start), lsp_to_editor(rope, range.end))
}

/// Modifications de l'éditeur (chacune suivie du texte qui en résulte), appliquées à
/// `base`, en événements LSP incrémentaux. Le serveur les applique l'une après l'autre :
/// chaque plage se lit dans le texte laissé par la précédente.
pub fn content_changes(base: &Rope, edits: &[(InputEdit, Rope)]) -> Vec<TextDocumentContentChangeEvent> {
    let mut before = base;
    let mut out = Vec::with_capacity(edits.len());
    for (edit, after) in edits {
        let end = edit.new_end_byte.min(after.len());
        let start = edit.start_byte.min(end);
        out.push(TextDocumentContentChangeEvent {
            range: Some(to_range(before, edit.start_byte, edit.old_end_byte)),
            range_length: None,
            text: after.slice(start..end).to_string(),
        });
        before = after;
    }
    out
}

/// Reporte un décalage du texte d'avant `edit` sur celui d'après. `after` : à une
/// insertion au même point, le décalage passe après le texte inséré.
pub fn map_offset(offset: usize, edit: &InputEdit, after: bool) -> usize {
    if offset < edit.start_byte {
        offset
    } else if offset == edit.start_byte && edit.start_byte == edit.old_end_byte {
        if after { edit.new_end_byte } else { offset }
    } else if offset >= edit.old_end_byte {
        offset - edit.old_end_byte + edit.new_end_byte
    } else if after {
        edit.new_end_byte
    } else {
        edit.start_byte
    }
}

/// Plage d'octets ordonnée de deux positions LSP, bornée au document.
fn edit_bounds(rope: &Rope, range: &Range) -> (usize, usize) {
    let from = to_offset(rope, range.start);
    (from, from.max(to_offset(rope, range.end)))
}

/// Éditions LSP (toutes relatives à `rope`) en éditions de l'éditeur : positions en
/// caractères, de la fin vers le début (à position égale, la dernière d'abord), pour
/// qu'appliquées l'une après l'autre elles restent valides.
pub fn edits_to_editor(rope: &Rope, edits: &[TextEdit]) -> Vec<TextEdit> {
    let mut resolved: Vec<(usize, usize, usize, &TextEdit)> =
        edits.iter().enumerate().map(|(i, e)| { let (f, t) = edit_bounds(rope, &e.range); (f, t, i, e) }).collect();
    resolved.sort_by(|a, b| b.0.cmp(&a.0).then(b.2.cmp(&a.2)));
    resolved
        .into_iter()
        .map(|(from, to, _, e)| TextEdit {
            range: Range::new(editor_position(rope, from), editor_position(rope, to)),
            new_text: e.new_text.clone(),
        })
        .collect()
}

/// Applique des éditions LSP à un texte brut (fichier non ouvert). Les fins de ligne
/// `\r\n`, `\r` et `\n` comptent chacune pour une ligne.
pub fn apply_edits_to_text(text: &str, edits: &[TextEdit]) -> String {
    let bytes = text.as_bytes();
    let mut starts = vec![0usize];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                starts.push(i + 2);
                i += 1;
            }
            b'\r' | b'\n' => starts.push(i + 1),
            _ => {}
        }
        i += 1;
    }
    let line_end = |line: usize| {
        if line + 1 >= starts.len() {
            return text.len();
        }
        let mut end = starts[line + 1];
        if end > 0 && bytes[end - 1] == b'\n' {
            end -= 1;
        }
        if end > 0 && bytes[end - 1] == b'\r' {
            end -= 1;
        }
        end
    };
    let offset = |pos: &Position| {
        let line = pos.line as usize;
        if line >= starts.len() {
            return text.len();
        }
        let start = starts[line];
        start + utf16_col_to_byte(&text[start..line_end(line)], pos.character as usize)
    };
    let mut resolved: Vec<(usize, usize, &str, usize)> = edits
        .iter()
        .enumerate()
        .map(|(index, e)| (offset(&e.range.start), offset(&e.range.end), e.new_text.as_str(), index))
        .collect();
    // De la fin vers le début ; à position égale, l'ordre de la liste est gardé.
    resolved.sort_by(|a, b| b.0.cmp(&a.0).then(b.3.cmp(&a.3)));
    let mut out = text.to_string();
    for (from, to, new_text, _) in resolved {
        out.replace_range(from..from.max(to), new_text);
    }
    out
}

// --- Snippets ----------------------------------------------------------------------

/// Lecteur de snippet LSP (`$1`, `${2:nom}`, `${3|a,b|}`, `$TM_…`).
struct Snippet {
    s: Vec<char>,
    i: usize,
}

fn escape_literal(text: &str) -> String {
    text.replace('{', "\\{").replace('}', "\\}")
}

fn has_brace(text: &str) -> bool {
    text.contains(['{', '}'])
}

fn is_var_start(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

impl Snippet {
    fn at(&self, i: usize) -> Option<char> {
        self.s.get(i).copied()
    }

    fn read_int(&mut self) -> String {
        let start = self.i;
        while self.at(self.i).is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.s[start..self.i].iter().collect()
    }

    fn read_var(&mut self) {
        while self.at(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            self.i += 1;
        }
    }

    /// Lit jusqu'à `}` (non échappé), en aplatissant ce qui est imbriqué ; texte brut.
    fn read_nested(&mut self) -> String {
        let mut text = String::new();
        while self.i < self.s.len() && self.s[self.i] != '}' {
            text += &self.construct(true);
        }
        self.i += 1;
        text
    }

    /// Un élément ; `raw` : rendu en texte brut (dans un champ).
    fn construct(&mut self, raw: bool) -> String {
        let c = self.s[self.i];
        if c == '\\' && self.at(self.i + 1).is_some_and(|n| "$}\\,|".contains(n)) {
            self.i += 2;
            let ch = self.s[self.i - 1].to_string();
            return if raw { ch } else { escape_literal(&ch) };
        }
        if c != '$' {
            self.i += 1;
            let ch = c.to_string();
            return if raw { ch } else { escape_literal(&ch) };
        }
        let next = self.at(self.i + 1);
        if next.is_some_and(|n| n.is_ascii_digit()) {
            self.i += 1;
            let n = self.read_int();
            return if raw { String::new() } else { format!("${{{n}}}") };
        }
        if is_var_start(next) {
            self.i += 1;
            self.read_var();
            return String::new();
        }
        if next != Some('{') {
            self.i += 1;
            return "$".into();
        }
        let save = self.i;
        self.i += 2;
        if self.at(self.i).is_some_and(|c| c.is_ascii_digit()) {
            let n = self.read_int();
            match self.at(self.i) {
                Some('}') => {
                    self.i += 1;
                    return if raw { String::new() } else { format!("${{{n}}}") };
                }
                Some(':') => {
                    self.i += 1;
                    let text = self.read_nested();
                    if raw {
                        return text;
                    }
                    // Un nom de champ ne peut pas contenir d'accolades.
                    return if has_brace(&text) {
                        format!("{}${{{n}}}", escape_literal(&text))
                    } else {
                        format!("${{{n}:{text}}}")
                    };
                }
                Some('|') => {
                    self.i += 1;
                    let rest: String = self.s[self.i..].iter().collect();
                    if let Some(end) = rest.find("|}") {
                        let choices = &rest[..end];
                        let first = first_choice(choices);
                        self.i += rest[..end].chars().count() + 2;
                        if raw {
                            return first;
                        }
                        return if has_brace(&first) {
                            format!("{}${{{n}}}", escape_literal(&first))
                        } else {
                            format!("${{{n}:{first}}}")
                        };
                    }
                }
                _ => {}
            }
        } else if is_var_start(self.at(self.i)) {
            self.read_var();
            match self.at(self.i) {
                Some('}') => {
                    self.i += 1;
                    return String::new();
                }
                Some(':') => {
                    self.i += 1;
                    let text = self.read_nested();
                    return if raw { text } else { escape_literal(&text) };
                }
                Some('/') => {
                    // Transformation : ignorée, la variable vaut vide.
                    let mut depth = 1;
                    while self.i < self.s.len() && depth > 0 {
                        match self.s[self.i] {
                            '\\' => self.i += 1,
                            '{' => depth += 1,
                            '}' => depth -= 1,
                            _ => {}
                        }
                        self.i += 1;
                    }
                    return String::new();
                }
                _ => {}
            }
        }
        // Forme inconnue : texte littéral.
        self.i = save + 1;
        "$".into()
    }
}

/// Premier choix d'une liste `a,b\,c` (virgules échappées gardées), échappements retirés.
fn first_choice(choices: &str) -> String {
    let mut out = String::new();
    let mut chars = choices.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            ',' => break,
            _ => out.push(c),
        }
    }
    out
}

/// Snippet LSP en modèle (`${1}`, `${2:nom}`, accolades littérales échappées). Les champs
/// imbriqués sont aplatis en texte, les variables valent leur défaut.
pub fn snippet_to_template(source: &str) -> String {
    let mut p = Snippet { s: source.chars().collect(), i: 0 };
    let mut out = String::new();
    while p.i < p.s.len() {
        out += &p.construct(false);
    }
    out
}

/// Le modèle a-t-il des champs (sinon une insertion simple suffit) ?
pub fn has_fields(template: &str) -> bool {
    let plain = template.replace("\\{", "").replace("\\}", "");
    plain.contains("${") || plain.contains("#{")
}

/// Texte inséré par un modèle : champs remplacés par leur valeur par défaut. L'éditeur
/// n'a pas de mode snippet : le texte est inséré tel quel.
pub fn template_to_plain(template: &str) -> String {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && matches!(chars.get(i + 1), Some('{' | '}')) {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '$' && chars.get(i + 1) == Some(&'{') && chars.get(i + 2).is_some_and(|d| d.is_ascii_digit()) {
            let mut j = i + 2;
            while chars.get(j).is_some_and(|d| d.is_ascii_digit()) {
                j += 1;
            }
            match chars.get(j) {
                Some('}') => {
                    i = j + 1;
                    continue;
                }
                Some(':') => {
                    if let Some(end) = chars[j + 1..].iter().position(|&c| c == '}') {
                        out.extend(&chars[j + 1..j + 1 + end]);
                        i = j + 2 + end;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Texte inséré par un modèle et la plage (octets dans ce texte) du premier champ à
/// remplir : `${1…}` (le plus petit numéro non nul), sinon `${0}`. L'éditeur n'a pas de
/// mode snippet : le curseur va sur ce champ (sa valeur par défaut sélectionnée), les
/// suivants ne sont pas parcourus. `None` : pas de champ, curseur en fin d'insertion.
pub fn template_with_tabstop(template: &str) -> (String, Option<std::ops::Range<usize>>) {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    // (numéro, plage) du champ retenu.
    let mut best: Option<(u32, std::ops::Range<usize>)> = None;
    let keep = |n: u32, range: std::ops::Range<usize>, best: &mut Option<(u32, std::ops::Range<usize>)>| {
        let rank = |n: u32| if n == 0 { u32::MAX } else { n };
        if best.as_ref().is_none_or(|(m, _)| rank(n) < rank(*m)) {
            *best = Some((n, range));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && matches!(chars.get(i + 1), Some('{' | '}')) {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '$' && chars.get(i + 1) == Some(&'{') && chars.get(i + 2).is_some_and(|d| d.is_ascii_digit()) {
            let mut j = i + 2;
            while chars.get(j).is_some_and(|d| d.is_ascii_digit()) {
                j += 1;
            }
            let n: u32 = chars[i + 2..j].iter().collect::<String>().parse().unwrap_or(0);
            match chars.get(j) {
                Some('}') => {
                    keep(n, out.len()..out.len(), &mut best);
                    i = j + 1;
                    continue;
                }
                Some(':') => {
                    if let Some(end) = chars[j + 1..].iter().position(|&c| c == '}') {
                        let start = out.len();
                        out.extend(&chars[j + 1..j + 1 + end]);
                        keep(n, start..out.len(), &mut best);
                        i = j + 2 + end;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(c);
        i += 1;
    }
    let field = best.map(|(_, r)| r).filter(|r| !(r.is_empty() && r.start == out.len()));
    (out, field)
}

/// Texte inséré pour un snippet LSP.
pub fn snippet_to_plain(source: &str) -> String {
    template_to_plain(&snippet_to_template(source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::input::Point;

    fn pos(line: u32, character: u32) -> Position {
        Position::new(line, character)
    }

    fn edit(line: u32, from: u32, to_line: u32, to: u32, text: &str) -> TextEdit {
        TextEdit { range: Range::new(pos(line, from), pos(to_line, to)), new_text: text.into() }
    }

    #[test]
    fn snippet_premier_champ() {
        let (text, field) = template_with_tabstop(&snippet_to_template("format!(\"${1}\")$0"));
        assert_eq!(text, "format!(\"\")");
        assert_eq!(field, Some(9..9));
        let (text, field) = template_with_tabstop(&snippet_to_template("foo(${2:b}, ${1:a})"));
        assert_eq!(text, "foo(b, a)");
        assert_eq!(field, Some(7..8));
        // Seul champ en fin : rien à faire de plus.
        assert_eq!(template_with_tabstop(&snippet_to_template("bar()$0")), ("bar()".into(), None));
        assert_eq!(template_with_tabstop("plain"), ("plain".into(), None));
    }

    /// Applique des changements LSP comme un serveur : l'un après l'autre (colonnes UTF-16).
    fn apply_lsp(text: &str, changes: &[TextDocumentContentChangeEvent]) -> String {
        let mut out = text.to_string();
        for change in changes {
            match change.range {
                None => out = change.text.clone(),
                Some(range) => {
                    let rope = Rope::from(out.as_str());
                    let from = to_offset(&rope, range.start);
                    let to = to_offset(&rope, range.end);
                    out.replace_range(from..to, &change.text);
                }
            }
        }
        out
    }

    /// Applique les éditions comme l'éditeur (`apply_lsp_edits`) : une à une, positions
    /// en caractères lues dans le texte courant.
    fn apply_editor(text: &str, edits: &[TextEdit]) -> String {
        let mut rope = Rope::from(text);
        for e in edits {
            let from = rope.position_to_offset(&e.range.start);
            let to = rope.position_to_offset(&e.range.end);
            rope.replace(from..to, &e.new_text);
        }
        rope.to_string()
    }

    /// Une modification de l'éditeur, telle qu'`InputEditsEvent` la décrit.
    fn input_edit(before: &Rope, from: usize, to: usize, insert: &str) -> (InputEdit, Rope) {
        let mut after = before.clone();
        after.replace(from..to, insert);
        let edit = InputEdit {
            start_byte: from,
            old_end_byte: to,
            new_end_byte: from + insert.len(),
            start_position: Point::new(0, 0),
            old_end_position: Point::new(0, 0),
            new_end_position: Point::new(0, 0),
        };
        (edit, after)
    }

    /// Générateur pseudo-aléatoire reproductible.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 = (self.0.wrapping_mul(1103515245).wrapping_add(12345)) & 0x7fff_ffff;
            self.0 as f64 / 0x7fff_ffff as f64
        }
        fn below(&mut self, n: usize) -> usize {
            ((self.next() * n as f64) as usize).min(n.saturating_sub(1))
        }
    }

    const ALPHABET: &[&str] = &["a", "b", " ", "\n", "é", "😀", "{", "\t"];

    #[test]
    fn positions_utf16_aller_retour() {
        let doc = Rope::from("a😀b\n\nxyz");
        // Après 😀 (deux unités UTF-16, quatre octets).
        assert_eq!(to_offset(&doc, pos(0, 3)), 5);
        assert_eq!(to_position(&doc, 5), pos(0, 3));
        assert_eq!(to_offset(&doc, pos(2, 1)), 9);
        assert_eq!(to_position(&doc, 9), pos(2, 1));
        // L'éditeur compte en caractères.
        assert_eq!(lsp_to_editor(&doc, pos(0, 3)), pos(0, 2));
    }

    #[test]
    fn positions_bornes() {
        let doc = Rope::from("a😀b\n\nxyz");
        assert_eq!(to_offset(&doc, pos(0, 99)), 6);
        assert_eq!(to_offset(&doc, pos(99, 0)), doc.len());
        assert_eq!(to_offset(&Rope::from("ab\r\ncd"), pos(0, 9)), 2);
    }

    #[test]
    fn changements_incrementaux_plusieurs_plages() {
        let base = Rope::from("hello\nworld\nagain");
        let (e1, r1) = input_edit(&base, 0, 0, "A");
        let (e2, r2) = input_edit(&r1, 7, 12, "there\nnew");
        let (e3, r3) = input_edit(&r2, 17, 19, "");
        let edits = vec![(e1, r1), (e2, r2), (e3, r3.clone())];
        assert_eq!(apply_lsp(&base.to_string(), &content_changes(&base, &edits)), r3.to_string());
    }

    #[test]
    fn changements_incrementaux_aleatoires_regroupes() {
        let mut random = Rng(42);
        for _ in 0..300 {
            let text: String = (0..40).map(|_| ALPHABET[random.below(ALPHABET.len())]).collect();
            let base = Rope::from(text.as_str());
            let mut doc = base.clone();
            let mut pending = Vec::new();
            let steps = 1 + random.below(6);
            for _ in 0..steps {
                let len = doc.len();
                let mut from = random.below(len + 1);
                while !doc.is_char_boundary(from) {
                    from -= 1;
                }
                let mut to = (from + random.below(4)).min(len);
                while !doc.is_char_boundary(to) {
                    to += 1;
                }
                let insert = if random.next() < 0.7 { ALPHABET[random.below(ALPHABET.len())] } else { "" };
                let (e, after) = input_edit(&doc, from, to, insert);
                doc = after.clone();
                pending.push((e, after));
            }
            let sent = content_changes(&base, &pending);
            assert_eq!(apply_lsp(&base.to_string(), &sent), doc.to_string());
        }
    }

    #[test]
    fn decalages_reportes_sur_les_frappes() {
        let base = Rope::from("abcdef");
        let (e, _) = input_edit(&base, 2, 4, "XYZ");
        assert_eq!(map_offset(1, &e, true), 1);
        assert_eq!(map_offset(3, &e, false), 2);
        assert_eq!(map_offset(3, &e, true), 5);
        assert_eq!(map_offset(5, &e, true), 6);
        let (ins, _) = input_edit(&base, 2, 2, "--");
        assert_eq!(map_offset(2, &ins, true), 4);
        assert_eq!(map_offset(2, &ins, false), 2);
    }

    #[test]
    fn editions_dans_un_buffer_relatives_au_document_d_origine() {
        let text = "let a = 1;\nuse(a);";
        let edits = vec![edit(1, 4, 1, 5, "total"), edit(0, 4, 0, 5, "total"), edit(0, 0, 0, 0, "// a\n")];
        let rope = Rope::from(text);
        let result = apply_editor(text, &edits_to_editor(&rope, &edits));
        assert_eq!(result, "// a\nlet total = 1;\nuse(total);");
        // Même résultat sur le texte brut (fichier non ouvert).
        assert_eq!(apply_edits_to_text(text, &edits), result);
    }

    #[test]
    fn editions_dans_un_buffer_avec_caracteres_hors_bmp() {
        let text = "😀a = 1";
        let rope = Rope::from(text);
        // `a` est à la colonne UTF-16 2, caractère 1.
        let edits = vec![edit(0, 2, 0, 3, "bb")];
        assert_eq!(apply_editor(text, &edits_to_editor(&rope, &edits)), "😀bb = 1");
        assert_eq!(apply_edits_to_text(text, &edits), "😀bb = 1");
    }

    #[test]
    fn fichier_non_ouvert_crlf_insertions_au_meme_point_bornes() {
        let text = "a\r\nbb\r\nccc";
        let edits = vec![
            edit(1, 0, 1, 0, "1"),
            edit(1, 0, 1, 0, "2"),
            edit(2, 1, 2, 99, "Z"),
            edit(0, 5, 0, 9, "!"),
        ];
        assert_eq!(apply_edits_to_text(text, &edits), "a!\r\n12bb\r\ncZ");
    }

    #[test]
    fn snippets_conversion_vers_le_modele() {
        assert_eq!(snippet_to_template("fn ${1:name}($2) {\n\t$0\n}"), "fn ${1:name}(${2}) \\{\n\t${0}\n\\}");
        assert_eq!(snippet_to_template("${1|let,const|} x"), "${1:let} x");
        assert_eq!(snippet_to_template("log(${1:${2:a}, b})"), "log(${1:a, b})");
        assert_eq!(
            snippet_to_template("\\$1 costs \\} $TM_FILENAME ${TM_SELECTED_TEXT:sel}"),
            "$1 costs \\}  sel"
        );
        // Accolade dans un champ : le texte reste, le champ devient un point d'arrêt.
        assert_eq!(snippet_to_template("${1:a{b\\}c}"), "a\\{b\\}c${1}");
        assert_eq!(snippet_to_template("$ ${x/re/fmt/}end"), "$ end");
        assert!(!has_fields(&snippet_to_template("plain {x}")));
        assert!(has_fields(&snippet_to_template("call($1)")));
    }

    #[test]
    fn snippets_texte_insere() {
        assert_eq!(snippet_to_plain("if (${1:cond}) {\n\t$0\n}"), "if (cond) {\n\t\n}");
        assert_eq!(snippet_to_plain("println!(\"$1\")"), "println!(\"\")");
        assert_eq!(snippet_to_plain("${1:a{b\\}c}"), "a{b}c");
        assert_eq!(snippet_to_plain("${1|let,const|} x"), "let x");
    }
}
