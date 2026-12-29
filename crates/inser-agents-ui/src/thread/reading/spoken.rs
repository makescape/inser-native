//! Une réponse, telle qu'on la lirait à quelqu'un : une phrase par ligne, sans balises. Mêmes
//! règles que T3 Code : un fichier se dit par son nom, une adresse par son site, une touche par le
//! sien, et un schéma ou une image se taisent.
use inser_core::i18n::is_fr;
use markdown::mdast::Node;
use markdown::{ParseOptions, to_mdast};

/// Une adresse plus longue se dit par son site.
const SHORT_ADDRESS: usize = 32;

/// Le texte à dire. Vide : rien ne se lit (que du code, une image…).
pub fn spoken(reply: &str, skip_code: bool) -> String {
    // Sans extension MDX, l'analyse n'échoue pas ; le texte brut reste un repli honnête.
    let Ok(tree) = to_mdast(reply, &ParseOptions::gfm()) else { return reply.to_owned() };
    let mut out = Vec::new();
    block(&tree, skip_code, &mut out);
    out.join("\n")
}

fn block(node: &Node, skip_code: bool, out: &mut Vec<String>) {
    match node {
        Node::Paragraph(_) | Node::Heading(_) => say(&inline(node, false), out),
        Node::Table(table) => for row in &table.children {
            let cells: Vec<String> = row.children().into_iter().flatten().map(|c| tidy(&inline(c, false))).filter(|c| !c.is_empty()).collect();
            say(&cells.join(", "), out);
        },
        Node::Code(code) => if !skip_code && !code.lang.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("mermaid")) { say(&code.value, out) },
        Node::Html(_) | Node::Definition(_) => {}
        _ => for child in node.children().into_iter().flatten() { block(child, skip_code, out) },
    }
}

/// Chaque ligne devient une phrase : sans point final, la voix enchaînerait un titre et la suite.
fn say(text: &str, out: &mut Vec<String>) {
    for line in text.lines().map(tidy).filter(|l| l.chars().any(char::is_alphanumeric)) {
        let end = line.trim_end_matches(['"', '\'', '”', '’', ')', ']', '»', ' ', '\u{a0}', '\u{202f}']);
        let closed = end.ends_with(['.', '!', '?', '…', ':', ';', '。', '！', '？']);
        out.push(if closed { line } else { line + "." });
    }
}

fn tidy(text: &str) -> String { text.split([' ', '\t', '\n', '\r']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ") }

fn inline(node: &Node, linked: bool) -> String {
    match node {
        Node::Break(_) => "\n".into(),
        Node::Html(html) if html.value.trim_start().to_lowercase().starts_with("<br") => "\n".into(),
        Node::Html(_) | Node::Image(_) | Node::ImageReference(_) | Node::FootnoteReference(_) => String::new(),
        // Un retour à la ligne dans un paragraphe n'est qu'une espace.
        Node::Text(text) if linked => keys(&text.value.replace('\n', " ")),
        Node::Text(text) => prose(&text.value.replace('\n', " ")),
        Node::InlineCode(code) => file(&code.value).filter(|_| !linked).unwrap_or_else(|| keys(&code.value)),
        Node::Link(link) => {
            let label = children(node, true);
            let bare = link.url.strip_prefix("https://").or_else(|| link.url.strip_prefix("http://"));
            match bare {
                Some(rest) if label == link.url || label == rest => address(rest),
                _ => file(&label).filter(|_| bare.is_none()).unwrap_or(label),
            }
        }
        _ => children(node, linked),
    }
}

fn children(node: &Node, linked: bool) -> String { node.children().into_iter().flatten().map(|c| inline(c, linked)).collect() }

fn address(rest: &str) -> String {
    let rest = rest.strip_prefix("www.").unwrap_or(rest).trim_end_matches('/');
    if rest.len() <= SHORT_ADDRESS && !rest.contains(['?', '#', '%']) { return rest.to_owned() }
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_owned()
}

/// Dans une phrase, seul un chemin absolu est sûrement un fichier : « et/ou » n'en est pas un.
fn prose(text: &str) -> String {
    let words = text.split(' ').map(|word| {
        let path = word.trim_end_matches(['.', ',', ';', ':', ')', '!', '?']);
        let absolute = path.starts_with("~/") || (path.starts_with('/') && path.matches('/').count() > 1);
        match file(path).filter(|_| absolute) {
            Some(name) => name + &word[path.len()..],
            None => word.to_owned(),
        }
    });
    keys(&words.collect::<Vec<_>>().join(" "))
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
        assert_eq!(spoken(reply, true), "Le correctif.\nJ'ai corrigé main.rs, line 42 et la page, voir exemple.fr.\npremier point.\nsecond !\nimbriqué.\nNom, Âge.\nAda, 36.\nTape Shift Command D puis Option Right , et → non.");
        assert!(spoken(reply, false).contains("\nfn main() {}.\n"));
        assert_eq!(spoken("```mermaid\ngraph TD\n```\n---\n![x](y)", false), "", "rien à dire");
        assert_eq!(spoken("", true), "");
    }

    #[test]
    fn dev_ins_309_seul_un_fichier_se_dit_par_son_nom() {
        for (path, said) in [
            ("src/a.rs", Some("a.rs")), ("/tmp/x/notes.md:3-9", Some("notes.md, lines 3 to 9")), ("C:\\app\\b.cs", Some("b.cs")),
            ("a.rs", None), ("et/ou", None), ("1.5/2.5", None), ("cargo test a/b.rs", None), ("https://a.fr/b.html", None), ("dossier/", None), ("a/b.rs:tests", Some("b.rs")),
        ] { assert_eq!(file(path).as_deref(), said, "{path}") }
        assert_eq!(spoken("Lis /Users/moi/projet/main.rs, et/ou ~/notes.txt.", true), "Lis main.rs, et/ou notes.txt.");
        assert_eq!(spoken("Va sur https://exemple.fr/doc.", true), "Va sur exemple.fr/doc.");
    }
}
