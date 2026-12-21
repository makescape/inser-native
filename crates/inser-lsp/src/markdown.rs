//! Markdown des serveurs de langage (survol, documentation de complétion), lu en blocs
//! sans jamais interpréter de HTML : un éventuel `<script>` reste du texte visible.
//! Les blocs sont réécrits en Markdown sûr pour le rendu de l'éditeur.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Span {
    Text(String),
    Code(String),
    Strong(String),
    Em(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Code { language: String, text: String },
    Paragraph(Vec<Span>),
    Heading(Vec<Span>),
    List(Vec<Vec<Span>>),
    Rule,
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn find(chars: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || from > chars.len() {
        return None;
    }
    (from..=chars.len().saturating_sub(needle.len())).find(|&i| chars[i..].starts_with(needle))
}

fn collect(chars: &[char]) -> String {
    chars.iter().collect()
}

/// Lien `[texte](cible "titre")` au début de `chars` : son texte et sa longueur.
fn link_at(chars: &[char]) -> Option<(String, usize)> {
    let close = chars.iter().position(|&c| c == ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut i = close + 2;
    while chars.get(i).is_some_and(|&c| c != ')' && !c.is_whitespace()) {
        i += 1;
    }
    if chars.get(i).is_some_and(|c| c.is_whitespace()) {
        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        if chars.get(i) != Some(&'"') {
            return None;
        }
        i += 1;
        while chars.get(i).is_some_and(|&c| c != '"') {
            i += 1;
        }
        chars.get(i)?;
        i += 1;
    }
    (chars.get(i) == Some(&')')).then(|| (collect(&chars[1..close]), i + 1))
}

/// Éléments en ligne : `code`, **gras**, *italique* / _italique_, liens réduits à leur texte.
pub fn parse_inline(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, spans: &mut Vec<Span>| {
        if !plain.is_empty() {
            spans.push(Span::Text(std::mem::take(plain)));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\\' && next.is_some_and(|n| "\\`*_[]()#+-.!<>|~{}".contains(n)) {
            plain.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' {
            let ticks = chars[i..].iter().take_while(|&&t| t == '`').count();
            if let Some(end) = find(&chars, &chars[i..i + ticks], i + ticks) {
                flush(&mut plain, &mut spans);
                let raw = collect(&chars[i + ticks..end]);
                let code = if raw.trim().is_empty() { raw } else { raw.trim().to_string() };
                spans.push(Span::Code(code));
                i = end + ticks;
                continue;
            }
        }
        if (c == '*' || c == '_') && next == Some(c)
            && let Some(end) = find(&chars, &[c, c], i + 2).filter(|&e| e > i + 2) {
                flush(&mut plain, &mut spans);
                spans.push(Span::Strong(collect(&chars[i + 2..end])));
                i = end + 2;
                continue;
            }
        let after_word = i > 0 && is_word(chars[i - 1]);
        if (c == '*' || (c == '_' && !after_word))
            && let Some(end) = find(&chars, &[c], i + 1)
                && end > i + 1 && chars[i + 1] != ' ' {
                    flush(&mut plain, &mut spans);
                    spans.push(Span::Em(collect(&chars[i + 1..end])));
                    i = end + 1;
                    continue;
                }
        if c == '['
            && let Some((label, len)) = link_at(&chars[i..]) {
                plain += &label;
                i += len;
                continue;
            }
        plain.push(c);
        i += 1;
    }
    flush(&mut plain, &mut spans);
    spans
}

/// Ouverture de bloc de code : marqueur (```` ``` ```` ou `~~~`) et langage.
fn fence(line: &str) -> Option<(String, String)> {
    let rest = line.trim_start();
    let mark = rest.chars().next().filter(|&c| c == '`' || c == '~')?;
    let count = rest.chars().take_while(|&c| c == mark).count();
    if count < 3 {
        return None;
    }
    let marker: String = std::iter::repeat_n(mark, count).collect();
    let after = rest[count..].trim_start();
    let language: String =
        after.chars().take_while(|&c| is_word(c) || "+#.-".contains(c)).collect();
    Some((marker, language))
}

/// Filet : au moins trois `-`, `*` ou `_` identiques, espaces permis.
fn is_rule(line: &str) -> bool {
    let compact: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3 && matches!(compact[0], '-' | '*' | '_') && compact.iter().all(|&c| c == compact[0])
}

fn heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    rest.starts_with(char::is_whitespace).then(|| rest.trim_start())
}

fn list_item(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let after = if rest.starts_with(['-', '*', '+']) {
        &rest[1..]
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || !rest[digits..].starts_with(['.', ')']) {
            return None;
        }
        &rest[digits + 1..]
    };
    after.starts_with(char::is_whitespace).then(|| after.trim_start())
}

pub fn parse_markdown(source: &str) -> Vec<Block> {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut blocks = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut list: Option<Vec<String>> = None;
    fn flush(blocks: &mut Vec<Block>, paragraph: &mut Vec<String>, list: &mut Option<Vec<String>>) {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(parse_inline(&paragraph.join(" "))));
            paragraph.clear();
        }
        if let Some(items) = list.take() {
            blocks.push(Block::List(items.iter().map(|i| parse_inline(i)).collect()));
        }
    }
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some((marker, language)) = fence(line) {
            flush(&mut blocks, &mut paragraph, &mut list);
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(&marker) {
                body.push(lines[i]);
                i += 1;
            }
            blocks.push(Block::Code { language, text: body.join("\n") });
            i += 1;
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut blocks, &mut paragraph, &mut list);
        } else if is_rule(line) {
            flush(&mut blocks, &mut paragraph, &mut list);
            blocks.push(Block::Rule);
        } else if let Some(title) = heading(line) {
            flush(&mut blocks, &mut paragraph, &mut list);
            blocks.push(Block::Heading(parse_inline(title)));
        } else if let Some(item) = list_item(line) {
            if !paragraph.is_empty() {
                blocks.push(Block::Paragraph(parse_inline(&paragraph.join(" "))));
                paragraph.clear();
            }
            list.get_or_insert_with(Vec::new).push(item.to_string());
        } else if list.is_some() && line.starts_with("  ") && !line.trim_start().is_empty() {
            if let Some(last) = list.as_mut().and_then(|l| l.last_mut()) {
                last.push(' ');
                last.push_str(line.trim());
            }
        } else {
            if list.is_some() {
                flush(&mut blocks, &mut paragraph, &mut list);
            }
            paragraph.push(line.trim().to_string());
        }
        i += 1;
    }
    flush(&mut blocks, &mut paragraph, &mut list);
    blocks
}

/// Contenu de survol ou de documentation LSP (`MarkupContent`, `MarkedString`, liste) en blocs.
pub fn content_blocks(content: &Value) -> Vec<Block> {
    match content {
        Value::Array(items) => items.iter().flat_map(content_blocks).collect(),
        Value::String(text) => parse_markdown(text),
        Value::Object(map) => {
            let value = map.get("value").and_then(Value::as_str).unwrap_or("");
            if let Some(kind) = map.get("kind").and_then(Value::as_str) {
                if kind == "markdown" {
                    return parse_markdown(value);
                }
                return if value.trim().is_empty() {
                    vec![]
                } else {
                    vec![Block::Paragraph(vec![Span::Text(value.to_string())])]
                };
            }
            let language = map.get("language").and_then(Value::as_str).unwrap_or("");
            if value.trim().is_empty() {
                vec![]
            } else {
                vec![Block::Code { language: language.to_string(), text: value.to_string() }]
            }
        }
        _ => vec![],
    }
}

/// Texte échappé pour le Markdown : rien n'y est interprété.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]()#+-.!<>|~{}&".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn code_span(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let ticks = "`".repeat(longest + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{ticks} {text} {ticks}")
    } else {
        format!("{ticks}{text}{ticks}")
    }
}

fn spans_markdown(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|s| match s {
            Span::Text(t) => escape(t),
            Span::Code(t) => code_span(t),
            Span::Strong(t) => format!("**{}**", escape(t)),
            Span::Em(t) => format!("*{}*", escape(t)),
        })
        .collect()
}

/// Blocs réécrits en Markdown sûr (le HTML reste du texte).
pub fn to_markdown(blocks: &[Block]) -> String {
    let mut parts = Vec::new();
    for block in blocks {
        match block {
            Block::Code { language, text } => {
                if text.trim().is_empty() {
                    continue;
                }
                let longest = text.lines().map(|l| l.chars().take_while(|&c| c == '`').count()).max().unwrap_or(0);
                let fence = "`".repeat(longest.max(2) + 1);
                parts.push(format!("{fence}{language}\n{text}\n{fence}"));
            }
            Block::Paragraph(spans) => parts.push(spans_markdown(spans)),
            Block::Heading(spans) => parts.push(format!("**{}**", spans_markdown(spans))),
            Block::List(items) => {
                parts.push(items.iter().map(|i| format!("- {}", spans_markdown(i))).collect::<Vec<_>>().join("\n"))
            }
            Block::Rule => parts.push("---".into()),
        }
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(t: &str) -> Span {
        Span::Text(t.into())
    }

    #[test]
    fn blocs_code_titres_listes_paragraphes_filets() {
        let blocks = parse_markdown(
            "```rust\nfn main() {}\n```\n# Titre\nUn *paragraphe*\nsur deux lignes.\n\n- un `x`\n- deux\n  suite\n\n---\nfin",
        );
        assert_eq!(
            blocks,
            vec![
                Block::Code { language: "rust".into(), text: "fn main() {}".into() },
                Block::Heading(vec![text("Titre")]),
                Block::Paragraph(vec![text("Un "), Span::Em("paragraphe".into()), text(" sur deux lignes.")]),
                Block::List(vec![vec![text("un "), Span::Code("x".into())], vec![text("deux suite")]]),
                Block::Rule,
                Block::Paragraph(vec![text("fin")]),
            ]
        );
    }

    #[test]
    fn en_ligne_gras_liens_echappements_identifiants() {
        assert_eq!(
            parse_inline("**gras** et [lien](https://x.y \"t\") \\*pas\\* snake_case_name"),
            vec![Span::Strong("gras".into()), text(" et lien *pas* snake_case_name")]
        );
    }

    #[test]
    fn le_html_reste_du_texte() {
        let source = "<img src=x onerror=\"alert(1)\"> <script>alert(1)</script>";
        assert_eq!(parse_markdown(source), vec![Block::Paragraph(vec![text(source)])]);
        // Réécrit, il est échappé : le rendu ne l'interprète pas.
        assert!(to_markdown(&parse_markdown(source)).starts_with("\\<img"));
    }

    #[test]
    fn formes_de_contenu_lsp() {
        assert_eq!(
            content_blocks(&json!({"kind": "plaintext", "value": "a *b*"})),
            vec![Block::Paragraph(vec![text("a *b*")])]
        );
        assert_eq!(
            content_blocks(&json!([{"language": "ts", "value": "let x: number"}, "doc"])),
            vec![Block::Code { language: "ts".into(), text: "let x: number".into() }, Block::Paragraph(vec![text("doc")])]
        );
        assert_eq!(content_blocks(&Value::Null), vec![]);
        assert_eq!(content_blocks(&json!({"kind": "markdown", "value": ""})), vec![]);
    }

    #[test]
    fn reecriture_en_markdown() {
        let blocks = content_blocks(&json!([{"language": "rust", "value": "fn a()"}, "Un `x` et **y**"]));
        assert_eq!(to_markdown(&blocks), "```rust\nfn a()\n```\n\nUn `x` et **y**");
    }
}
