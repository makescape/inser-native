//! Une réponse, telle qu'on la lirait à quelqu'un : une phrase par ligne, sans balises. Mêmes
//! règles que T3 Code : un fichier se dit par son nom, une adresse par son site, une touche par le
//! sien, et un schéma ou une image se taisent.
use std::ops::Range;

use inser_core::i18n::is_fr;
use markdown::mdast::Node;
use markdown::{ParseOptions, to_mdast};

/// Une adresse plus longue se dit par son site.
const SHORT_ADDRESS: usize = 32;

/// Un mot à dire, et d'où il vient dans la réponse, en octets : c'est là qu'il se surligne. Un
/// fichier dit par son nom désigne tout son chemin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word { pub at: Range<usize>, pub source: Range<usize>, pub block: usize }

/// Ce qu'on dit d'une réponse. Vide : rien ne se lit (que du code, une image…).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spoken { pub text: String, pub words: Vec<Word>, /** Les paragraphes, titres et lignes lus. */ pub blocks: Vec<Range<usize>> }

impl Spoken {
    /// Le mot dit à cette place du texte, et son paragraphe.
    pub fn mark(&self, at: usize) -> Option<(Range<usize>, Range<usize>)> {
        let word = &self.words[self.words.partition_point(|w| w.at.start <= at).checked_sub(1)?];
        Some((word.source.clone(), self.blocks[word.block].clone()))
    }
}

pub fn spoken(reply: &str, skip_code: bool) -> Spoken {
    // Sans extension MDX, l'analyse n'échoue pas ; le texte brut reste un repli honnête.
    let Ok(tree) = to_mdast(reply, &ParseOptions::gfm()) else { return Spoken { text: reply.to_owned(), ..Default::default() } };
    let mut said = Saying { reply, out: Spoken::default() };
    said.block(&tree, skip_code);
    said.out
}

/// Un bout de texte à dire et sa source.
struct Run { text: String, source: Range<usize> }

struct Saying<'a> { reply: &'a str, out: Spoken }

fn place(node: &Node) -> Range<usize> { node.position().map_or(0..0, |p| p.start.offset..p.end.offset) }

fn blank(c: char) -> bool { matches!(c, ' ' | '\t' | '\n' | '\r') }

impl Saying<'_> {
    fn block(&mut self, node: &Node, skip_code: bool) {
        match node {
            Node::Paragraph(_) | Node::Heading(_) => { let runs = self.inline(node, false); self.say(runs, place(node)) }
            Node::Table(table) => for row in &table.children {
                let mut runs: Vec<Run> = Vec::new();
                for cell in row.children().into_iter().flatten() {
                    let cell = self.inline(cell, false);
                    if cell.iter().all(|r| r.text.chars().all(blank)) { continue }
                    if let Some(last) = runs.iter_mut().rev().find(|r| !r.text.chars().all(blank)) { last.text = format!("{}, ", last.text.trim_end_matches(blank)) }
                    runs.extend(cell);
                }
                self.say(runs, place(row));
            },
            Node::Code(code) => if !skip_code && !code.lang.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("mermaid")) {
                let runs = self.words_of(&code.value, place(node), str::to_owned);
                self.say(runs, place(node));
            },
            Node::Html(_) | Node::Definition(_) => {}
            _ => for child in node.children().into_iter().flatten() { self.block(child, skip_code) },
        }
    }

    /// Chaque mot de `value` et sa place dans la source ; un mot écrit autrement, comme `&eacute;`,
    /// désigne tout le nœud. `change` : ce qui se dit à sa place.
    fn words_of(&self, value: &str, within: Range<usize>, change: impl Fn(&str) -> String) -> Vec<Run> {
        let mut runs = Vec::new();
        let mut from = within.start;
        for part in value.split_inclusive(blank) {
            let word = part.trim_end_matches(blank);
            let source = match self.reply.get(from..within.end).and_then(|rest| rest.find(word)).filter(|_| !word.is_empty()) {
                Some(skip) => { from += skip + word.len(); from - word.len()..from }
                None => within.clone(),
            };
            runs.push(Run { text: change(word) + &part[word.len()..], source });
        }
        runs
    }

    /// Chaque ligne devient une phrase : sans point final, la voix enchaînerait un titre et la suite.
    fn say(&mut self, runs: Vec<Run>, block: Range<usize>) {
        let mut line: Vec<(String, Range<usize>)> = Vec::new();
        let mut open = false;
        let mut lines = Vec::new();
        for run in runs {
            for c in run.text.chars() {
                if c == '\n' { lines.push(std::mem::take(&mut line)); }
                if blank(c) { open = false; continue }
                match line.last_mut().filter(|_| open) {
                    // Deux bouts collés font un mot : « **cor**rigé ».
                    Some((word, source)) => { word.push(c); *source = source.start.min(run.source.start)..source.end.max(run.source.end) }
                    None => line.push((c.to_string(), run.source.clone())),
                }
                open = true;
            }
        }
        lines.push(line);
        let index = self.out.blocks.len();
        let before = self.out.words.len();
        for mut line in lines {
            if !line.iter().any(|(w, _)| w.chars().any(char::is_alphanumeric)) { continue }
            let closing = ['"', '\'', '”', '’', ')', ']', '»', ' ', '\u{a0}', '\u{202f}'];
            let closed = line.iter().rev().map(|(w, _)| w.trim_end_matches(closing)).find(|w| !w.is_empty()).is_some_and(|w| w.ends_with(['.', '!', '?', '…', ':', ';', '。', '！', '？']));
            if !closed && let Some((last, _)) = line.last_mut() { last.push('.') }
            if !self.out.text.is_empty() { self.out.text.push('\n') }
            for (i, (word, source)) in line.into_iter().enumerate() {
                if i > 0 { self.out.text.push(' ') }
                let from = self.out.text.len();
                self.out.text.push_str(&word);
                self.out.words.push(Word { at: from..self.out.text.len(), source, block: index });
            }
        }
        if self.out.words.len() > before { self.out.blocks.push(block) }
    }

    fn inline(&self, node: &Node, linked: bool) -> Vec<Run> {
        let whole = |text: String| vec![Run { text, source: place(node) }];
        match node {
            Node::Break(_) => whole("\n".into()),
            Node::Html(html) if html.value.trim_start().to_lowercase().starts_with("<br") => whole("\n".into()),
            Node::Html(_) | Node::Image(_) | Node::ImageReference(_) | Node::FootnoteReference(_) => Vec::new(),
            // Un retour à la ligne dans un paragraphe n'est qu'une espace.
            Node::Text(text) => self.words_of(&text.value.replace('\n', " "), place(node), |w| if linked { keys(w) } else { prose(w) }),
            Node::InlineCode(code) => match file(&code.value).filter(|_| !linked) {
                Some(name) => whole(name),
                None => self.words_of(&code.value, place(node), keys),
            },
            Node::Link(link) => {
                let label = self.children(node, true);
                let shown: String = label.iter().map(|r| r.text.as_str()).collect();
                let bare = link.url.strip_prefix("https://").or_else(|| link.url.strip_prefix("http://"));
                let source = || match (label.first(), label.last()) { (Some(first), Some(last)) => first.source.start..last.source.end, _ => place(node) };
                match bare {
                    Some(rest) if shown == link.url || shown == rest => vec![Run { text: address(rest), source: source() }],
                    _ => match file(&shown).filter(|_| bare.is_none()) { Some(name) => vec![Run { text: name, source: source() }], None => label },
                }
            }
            _ => self.children(node, linked),
        }
    }

    fn children(&self, node: &Node, linked: bool) -> Vec<Run> { node.children().into_iter().flatten().flat_map(|c| self.inline(c, linked)).collect() }
}

fn address(rest: &str) -> String {
    let rest = rest.strip_prefix("www.").unwrap_or(rest).trim_end_matches('/');
    if rest.len() <= SHORT_ADDRESS && !rest.contains(['?', '#', '%']) { return rest.to_owned() }
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_owned()
}

/// Un mot d'une phrase : seul un chemin absolu y est sûrement un fichier. « et/ou » n'en est pas un.
fn prose(word: &str) -> String {
    let path = word.trim_end_matches(['.', ',', ';', ':', ')', '!', '?']);
    let absolute = path.starts_with("~/") || (path.starts_with('/') && path.matches('/').count() > 1);
    match file(path).filter(|_| absolute) {
        Some(name) => keys(&(name + &word[path.len()..])),
        None => keys(word),
    }
}

/// `src/app/main.rs:42` se dit « main.rs, ligne 42 ». Rien si ce n'est pas un fichier.
fn file(path: &str) -> Option<String> {
    if path.contains(char::is_whitespace) || path.contains("://") { return None }
    let name = path.rsplit(['/', '\\']).next()?;
    let mut parts = name.split(':');
    let name = parts.next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    let known = extension.len() <= 10 && extension.starts_with(|c: char| c.is_ascii_alphabetic()) && extension.chars().all(|c| c.is_ascii_alphanumeric());
    if !known || name.len() == path.len() || (stem.is_empty() && name.len() < 2) { return None }
    let line = parts.next().unwrap_or_default();
    let range: Vec<&str> = line.split('-').collect();
    let number = |s: &&str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let fr = is_fr();
    Some(match &range[..] {
        [one] if number(one) => format!("{name}, {} {one}", if fr { "ligne" } else { "line" }),
        [from, to] if number(from) && number(to) => if fr { format!("{name}, lignes {from} à {to}") } else { format!("{name}, lines {from} to {to}") },
        _ => name.to_owned(),
    })
}

/// Les touches d'un raccourci, par leur nom sur un Mac. Une flèche n'en est une qu'après une autre.
fn keys(text: &str) -> String {
    let fr = is_fr();
    let mut out = String::with_capacity(text.len());
    let mut after = false;
    for c in text.chars() {
        let name = match c {
            '⌘' => "Command",
            '⌥' => "Option",
            '⇧' => if fr { "Majuscule" } else { "Shift" },
            '⌃' => if fr { "Contrôle" } else { "Control" },
            '⎋' => if fr { "Échap" } else { "Escape" },
            '⏎' | '↵' => if fr { "Entrée" } else { "Return" },
            '⌫' => if fr { "Effacer" } else { "Delete" },
            '⇥' => if fr { "Tabulation" } else { "Tab" },
            '↑' if after => if fr { "Haut" } else { "Up" },
            '↓' if after => if fr { "Bas" } else { "Down" },
            '←' if after => if fr { "Gauche" } else { "Left" },
            '→' if after => if fr { "Droite" } else { "Right" },
            _ => {
                out.push(c);
                after = false;
                continue;
            }
        };
        if !out.is_empty() && !out.ends_with(' ') { out.push(' ') }
        out.push_str(name);
        out.push(' ');
        after = matches!(c, '⌘' | '⌥' | '⇧' | '⌃');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_309_une_reponse_se_dit_sans_ses_balises() {
        let reply = "## Le correctif\n\nJ'ai **corrigé** `crates/app/src/main.rs:42` et\n[la page](https://exemple.fr/a), voir https://www.exemple.fr/un/chemin/tres/long/qui/ne/se/dit/pas?x=1\n\n\
- premier point\n- second !\n  1. imbriqué\n\n```rust\nfn main() {}\n```\n\n![une image](x.png)\n\n| Nom | Âge |\n|---|---|\n| Ada | 36 |\n\n> Tape ⇧⌘D puis ⌥→, et → non.\n\n<div>caché</div>\n";
        assert_eq!(spoken(reply, true).text, "Le correctif.\nJ'ai corrigé main.rs, line 42 et la page, voir exemple.fr.\npremier point.\nsecond !\nimbriqué.\nNom, Âge.\nAda, 36.\nTape Shift Command D puis Option Right , et → non.");
        assert!(spoken(reply, false).text.contains("\nfn main() {}.\n"));
        assert_eq!(spoken("```mermaid\ngraph TD\n```\n---\n![x](y)", false).text, "", "rien à dire");
        assert_eq!(spoken("", true), Spoken::default());
    }

    #[test]
    fn dev_ins_309_seul_un_fichier_se_dit_par_son_nom() {
        for (path, said) in [
            ("src/a.rs", Some("a.rs")), ("/tmp/x/notes.md:3-9", Some("notes.md, lines 3 to 9")), ("C:\\app\\b.cs", Some("b.cs")),
            ("a.rs", None), ("et/ou", None), ("1.5/2.5", None), ("cargo test a/b.rs", None), ("https://a.fr/b.html", None), ("dossier/", None), ("a/b.rs:tests", Some("b.rs")),
        ] { assert_eq!(file(path).as_deref(), said, "{path}") }
        assert_eq!(spoken("Lis /Users/moi/projet/main.rs, et/ou ~/notes.txt.", true).text, "Lis main.rs, et/ou notes.txt.");
        assert_eq!(spoken("Va sur https://exemple.fr/doc.", true).text, "Va sur exemple.fr/doc.");
    }

    #[test]
    fn dev_ins_309_chaque_mot_sait_d_ou_il_vient() {
        let reply = "## Le **cor**rectif\n\nVoir `src/app/main.rs:42` et [la page](https://exemple.fr/a) &amp; *fin*\n\n```\ncode\n```\n\n- un point\n- deux\n\n| A | B b |\n|---|---|\n| c | d |\n";
        let said = spoken(reply, true);
        let pairs: Vec<(&str, &str)> = said.words.iter().map(|w| (&said.text[w.at.clone()], &reply[w.source.clone()])).collect();
        assert_eq!(pairs, [
            ("Le", "Le"), ("correctif.", "cor**rectif"),
            ("Voir", "Voir"), ("main.rs,", "`src/app/main.rs:42`"), ("line", "`src/app/main.rs:42`"), ("42", "`src/app/main.rs:42`"), ("et", "et"), ("la", "la"), ("page", "page"), ("&", "&"), ("fin.", "fin"),
            ("un", "un"), ("point.", "point"), ("deux.", "deux"), ("A,", "A"), ("B", "B"), ("b.", "b"), ("c,", "c"), ("d.", "d"),
        ]);
        let (word, block) = said.mark(said.text.find("point").unwrap() + 2).unwrap();
        assert_eq!((&reply[word], &reply[block]), ("point", "un point"));
        assert!(said.mark(0).is_some() && Spoken::default().mark(0).is_none());
        // Le texte et ses mots disent la même chose, quel que soit le contenu.
        for reply in [reply, "É\u{301}té 🐈 `é` <br> _x_ \\* a\u{a0}!", "1. a\n   b\n\n> c **d", "[x]: y\n\n![i](j) \u{200b}"] {
            let said = spoken(reply, false);
            for w in &said.words { assert!(!said.text[w.at.clone()].is_empty() && reply.get(w.source.clone()).is_some(), "{w:?}") }
            assert_eq!(said.words.iter().map(|w| &said.text[w.at.clone()]).collect::<Vec<_>>(), said.text.split([' ', '\n']).filter(|w| !w.is_empty()).collect::<Vec<_>>());
        }
    }
}
