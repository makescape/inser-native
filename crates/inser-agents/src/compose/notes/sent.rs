//! Les remarques d'un message envoyé, relues dans son texte : le fil les montre en puces, comme T3 Code.
//!
//! L'agent reçoit toujours le même texte ([`note_block`]) et c'est lui qui est gardé : rien d'autre ne
//! dit qu'un message portait des remarques. Un bloc n'est donc reconnu que s'il est exactement ce
//! qu'Inser écrit : relu puis récrit, il redonne le même texte. Le message doit finir par des pièces
//! jointes au brouillon, sans rien entre elles. Tout le reste (bloc coupé, cité dans un bloc de code,
//! suivi d'un autre paragraphe, écrit à la main) demeure dans le texte : rien n'est caché.

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::shown::Compared;
use super::{COMMENT_SUFFIX, NoteSide, QUOTE_FORMAT, QUOTE_HEADER, ReviewNote, SESSION_FORMAT, note_block, range_label, valid_relative_path};
use crate::compose::excerpts::MASK;

/// Une remarque envoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentNote {
    pub path: String,
    /// Chemin avant un renommage.
    pub old_path: Option<String>,
    pub old_path_unknown: bool,
    pub side: NoteSide,
    pub first: u32,
    pub last: u32,
    /// Des lignes que le diff ne changeait pas. Une remarque aux deux bornes de la session ne le dit pas.
    pub unchanged: bool,
    pub compared: Compared,
    pub excerpt: String,
    pub comment: String,
}

impl SentNote {
    /// Le nom de la puce : « calculs.py L21–24 (avant) ».
    pub fn label(&self) -> String {
        let path = match self.side {
            NoteSide::Before => crate::review::code_lines::path_before(&self.path, self.old_path.as_deref(), self.old_path_unknown),
            NoteSide::After => &self.path,
        };
        let name = path.rsplit('/').next().unwrap_or(path);
        let lines = if self.first == self.last { format!("L{}", self.first) } else { format!("L{}–{}", self.first, self.last) };
        match self.side {
            NoteSide::After => format!("{name} {lines}"),
            NoteSide::Before => tr_format!("{name} {lines} (before)", "{name} {lines} (avant)"),
        }
    }

    /// Le chemin entier, avec celui d'avant s'il a changé.
    pub fn full_path(&self) -> String {
        super::display_path(&self.path, self.old_path.as_deref(), self.old_path_unknown)
    }

    /// Ce que comparait le diff, et la plage : « Non commité · ligne 21 (après) ».
    pub fn place(&self) -> String {
        let place = format!("{} · {}", self.compared.label(), range_label(self.first, self.last, self.side));
        if self.unchanged { format!("{place} · {}", tr("not changed by this diff", "hors des changements")) } else { place }
    }

    /// Ses textes, dans l'ordre où sa fiche les montre.
    pub fn texts(&self) -> [String; 3] {
        [self.full_path(), self.comment.clone(), self.excerpt.clone()]
    }
}

const HEADER: &str = "Review note on ";
/// L'en-tête des autres pièces d'un brouillon, avant leur texte clôturé.
const OTHERS: [&str; 5] = ["Excerpt from ", "Terminal output", "Quote from thread ", "Message from thread ", "Pull request "];
/// La seule pièce sans texte clôturé.
const LINK: &str = "Pull request link, not read by Inser: ";

/// Une pièce au début d'un texte.
enum Read {
    Note(Box<SentNote>),
    Other,
}

/// Le texte d'un message sans ses remarques, et les remarques dans l'ordre. Sans aucune reconnue, le texte
/// entier. Les fichiers joints que le harness ajoute à la fin sont à retirer avant.
pub fn split_notes(message: &str) -> (String, Vec<SentNote>) {
    let whole = || (message.to_string(), Vec::new());
    if !message.contains(HEADER) && !message.contains(QUOTE_HEADER) {
        return whole();
    }
    // Si le texte saisi finit par un saut de ligne, les séparateurs possibles se chevauchent.
    let starts = std::iter::once(0).chain(message.match_indices('\n').filter_map(|(at, _)| message[..at].ends_with('\n').then_some(at + 1)));
    for start in starts {
        let Some(pieces) = pieces(&message[start..]) else { continue };
        if !pieces.iter().any(|(_, read)| matches!(read, Read::Note(_))) || in_code(&message[..start]) {
            return whole();
        }
        let mut kept: Vec<&str> = Vec::new();
        kept.extend(message[..start].strip_suffix("\n\n").filter(|text| !text.is_empty()));
        let mut notes = Vec::new();
        for (block, read) in pieces {
            match read {
                Read::Note(note) => notes.push(*note),
                Read::Other => kept.push(block),
            }
        }
        return (kept.join("\n\n"), notes);
    }
    whole()
}

/// `text` découpé en pièces, s'il n'est fait que d'elles.
fn pieces(mut text: &str) -> Option<Vec<(&str, Read)>> {
    let mut out = Vec::new();
    loop {
        let (len, read) = piece(text)?;
        out.push((&text[..len], read));
        if len == text.len() {
            return Some(out);
        }
        text = text[len..].strip_prefix("\n\n")?;
    }
}

/// La pièce qui ouvre `text`, et sa longueur.
fn piece(text: &str) -> Option<(usize, Read)> {
    let paragraph = |from: usize| text[from..].find("\n\n").map_or(text.len(), |at| from + at);
    if text.starts_with(LINK) {
        let end = paragraph(0);
        return (!text[..end].contains('\n')).then_some((end, Read::Other));
    }
    let quote = text.starts_with(QUOTE_HEADER);
    let note = quote || text.starts_with(HEADER);
    if !note && !OTHERS.iter().any(|header| text.starts_with(header)) {
        return None;
    }
    let (header, body) = text.split_once(":\n").filter(|(header, _)| !header.contains('\n'))?;
    // Le texte cité n'a jamais autant d'accents graves de suite que sa clôture.
    let fence = body.split('\n').next().filter(|line| line.len() >= 3 && line.bytes().all(|b| b == b'`'))?;
    let from = header.len() + 2 + fence.len() + 1;
    let closing = text.get(from..)?.match_indices(&format!("\n{fence}")).map(|(at, found)| (from + at, from + at + found.len()))
        .find(|(_, end)| matches!(text.as_bytes().get(*end), None | Some(b'\n')))?;
    if !note {
        let end = closing.1;
        return (text.len() == end || text[end..].starts_with("\n\n")).then_some((end, Read::Other));
    }
    let (header, end, comment) = if quote {
        (header.strip_prefix(QUOTE_HEADER)?, closing.1, "")
    } else {
        let header = header.strip_prefix(HEADER)?;
        let start = closing.1 + 1;
        let (header, end) = if let Some(sized) = header.strip_suffix(COMMENT_SUFFIX) {
            let (origin, bytes) = sized.rsplit_once(", ")?;
            (origin, start.checked_add(bytes.parse::<usize>().ok()?)?)
        } else {
            (header, paragraph(start.min(text.len())))
        };
        let comment = text.get(start..end)?.trim();
        if comment.is_empty() { return None }
        (header, end, comment)
    };
    let read = read_note(header, &text[from..closing.0], comment)?;
    // La preuve : récrite, c'est le même texte au caractère près.
    (note_block(&read.written()) == text[..end]).then(|| (end, Read::Note(Box::new(read.0))))
}

/// Une remarque relue, avec les deux bornes que son en-tête nomme.
struct Parsed(SentNote, [String; 2]);

impl Parsed {
    /// La fiche dont [`note_block`] écrit le bloc.
    fn written(&self) -> ReviewNote {
        let Self(n, [base, head]) = self;
        ReviewNote {
            checkout: None,
            id: String::new(), note_format: if n.comment.is_empty() { QUOTE_FORMAT } else { SESSION_FORMAT },
            repo: String::new(), path: n.path.clone(), old_path: n.old_path.clone(), old_path_unknown: n.old_path_unknown, side: n.side,
            first_line: n.first, last_line: n.last, base: base.clone(), head: head.clone(), excerpt: n.excerpt.clone(), masked: 0, digest: String::new(),
            comment: n.comment.clone(), detached: false, compared: Some(n.compared.clone()), unchanged: n.unchanged,
        }
    }
}

/// `header` : « src/a.rs, lines 8-9 (after side of the session diff 0000000aaa..1111111bbb) ».
fn read_note(header: &str, excerpt: &str, comment: &str) -> Option<Parsed> {
    // Le chemin peut ressembler à la suite : la plage est la dernière qui se lit.
    let (path, first, last, origin) = header.rmatch_indices(", line").find_map(|(at, found)| {
        let rest = &header[at + found.len()..];
        let (lines, origin) = rest.split_once(" (")?;
        let (first, last) = match lines.strip_prefix("s ") {
            Some(range) => range.split_once('-')?,
            None => lines.strip_prefix(' ').map(|n| (n, n))?,
        };
        Some((&header[..at], first.parse::<u32>().ok()?, last.parse::<u32>().ok()?, origin.strip_suffix(')')?))
    })?;
    let (old_path_unknown, origin) = origin.strip_prefix("previous path unknown, ").map_or((false, origin), |rest| (true, rest));
    let (old_path, path, origin) = if old_path_unknown {
        (None, path.to_string(), origin)
    } else if let Some((bytes, origin)) = origin.split_once("-byte previous path, ").filter(|(s, _)| s.bytes().all(|b| b.is_ascii_digit())) {
        let (old, rest) = path.split_at_checked(bytes.parse().ok()?)?;
        if old.is_empty() {
            (None, path.to_string(), origin)
        } else {
            (Some(old.to_string()), rest.strip_prefix(" → ")?.to_string(), origin)
        }
    } else {
        match path.split_once(" → ") {
            Some((old, new)) if !new.contains(" → ") => (Some(old.to_string()), new.to_string(), origin),
            _ => (None, path.to_string(), origin),
        }
    };
    let (unchanged, origin) = origin.strip_prefix("unchanged lines, ").map_or((false, origin), |rest| (true, rest));
    let (side, compared) = origin.split_once(" side of ")?;
    let side = match side {
        "before" => NoteSide::Before,
        "after" => NoteSide::After,
        _ => return None,
    };
    let (compared, ends) = Compared::read_wire(compared)?;
    // Une ligne par numéro, sauf si une valeur sensible de plusieurs lignes a été masquée.
    let count = last.checked_sub(first)?.checked_add(1)?;
    let right = first > 0
        && valid_relative_path(&path)
        && old_path.as_deref().is_none_or(valid_relative_path)
        && !excerpt.trim().is_empty()
        && (excerpt.split('\n').count() == count as usize || excerpt.contains(MASK));
    let note = SentNote { path, old_path, old_path_unknown, side, first, last, unchanged, compared, excerpt: excerpt.to_string(), comment: comment.to_string() };
    right.then_some(Parsed(note, ends))
}

/// `text` finit-il dans un bloc de code encore ouvert ? Ce qui suit y est cité, pas joint.
fn in_code(text: &str) -> bool {
    let mut open: Option<(char, usize)> = None;
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        let start = line.trim_start_matches(' ');
        if line.len() - start.len() > 3 {
            continue;
        }
        let Some(mark) = start.chars().next().filter(|c| matches!(c, '`' | '~')) else { continue };
        let count = start.chars().take_while(|c| *c == mark).count();
        let rest = &start[count..];
        match open {
            Some((with, least)) if with == mark && count >= least && rest.trim().is_empty() => open = None,
            None if count >= 3 && !(mark == '`' && rest.contains('`')) => open = Some((mark, count)),
            _ => {}
        }
    }
    open.is_some()
}

#[cfg(test)]
mod tests;
