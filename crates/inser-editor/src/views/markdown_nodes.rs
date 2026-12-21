//! Aperçu Markdown (features/preview/parse.ts, MarkdownNodes.tsx) : le Markdown devient un
//! arbre simple, puis des éléments GPUI. Rien n'est interprété comme HTML (le HTML du fichier
//! est montré tel quel, en texte), aucune image n'est chargée (une pastille « Image non
//! affichée » la remplace), aucun lien n'est suivi sans passer par `classify_link`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Bounds, FontStyle, Pixels, Point, TextLayout, canvas, FontWeight, HighlightStyle, Hsla, InteractiveElement, InteractiveText, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, StrikethroughStyle, Styled, StyledText, UnderlineStyle,
    Window, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Leading, Typography as _};
use inser_ui::primitives::Lucide;
use markdown::mdast::{AlignKind, Node};

use super::common::icon;
use crate::links::LinkTarget;

// --- Arbre ---------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String),
    Strong(Vec<Inline>),
    Em(Vec<Inline>),
    Del(Vec<Inline>),
    Code(String),
    /// `href` brut (échappements et entités résolus) : à classer avant usage.
    Link { href: String, title: Option<String>, children: Vec<Inline> },
    /// Jamais chargée : l'aperçu montre le texte alternatif et le chemin.
    Image { alt: String, src: String },
    Break,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    /// `None` : pas une case à cocher.
    pub checked: Option<bool>,
    pub children: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// `anchor` : ancre à la GitHub, unique dans le document.
    Heading { level: u8, anchor: String, children: Vec<Inline> },
    Paragraph(Vec<Inline>),
    Code { lang: String, text: String },
    Quote(Vec<Block>),
    List { ordered: bool, start: u32, tight: bool, items: Vec<ListItem> },
    Table { align: Vec<Align>, head: Vec<Vec<Inline>>, rows: Vec<Vec<Vec<Inline>>> },
    Rule,
    /// HTML brut (bloc ou commentaire), affiché tel quel comme texte.
    Html(String),
}

/// Au-delà, le contenu est rendu en texte brut : un arbre profond (`>>>>…`) ne doit pas
/// épuiser la pile du rendu.
const MAX_BLOCK_DEPTH: usize = 48;
const MAX_INLINE_DEPTH: usize = 24;
/// Au-delà, le bloc de code reste en texte simple : colorer coûte plus que lire.
pub const MAX_HIGHLIGHT: usize = 200_000;

struct Ctx<'a> {
    text: &'a str,
    refs: HashMap<String, (String, Option<String>)>,
    anchors: std::collections::HashSet<String>,
}

impl Ctx<'_> {
    fn source(&self, node: &Node) -> String {
        node.position().and_then(|p| self.text.get(p.start.offset..p.end.offset)).unwrap_or_default().to_string()
    }
}

/// Le Markdown de l'aperçu en blocs (GFM : tableaux, barré, listes de tâches, liens nus).
pub fn parse_preview(source: &str) -> Vec<Block> {
    let text = source.replace("\r\n", "\n").replace('\r', "\n");
    let Ok(root) = markdown::to_mdast(&text, &markdown::ParseOptions::gfm()) else {
        return vec![Block::Paragraph(vec![Inline::Text(text)])];
    };
    let mut ctx = Ctx { text: &text, refs: HashMap::new(), anchors: Default::default() };
    collect_definitions(&root, &mut ctx, 0);
    blocks(&mut ctx, root.children().map(Vec::as_slice).unwrap_or(&[]), 0)
}

fn collect_definitions(node: &Node, ctx: &mut Ctx, depth: usize) {
    if depth > MAX_BLOCK_DEPTH {
        return;
    }
    if let Node::Definition(d) = node {
        ctx.refs.entry(d.identifier.to_lowercase()).or_insert_with(|| (d.url.clone(), d.title.clone()));
        return;
    }
    for child in node.children().map(Vec::as_slice).unwrap_or(&[]) {
        collect_definitions(child, ctx, depth + 1);
    }
}

fn blocks(ctx: &mut Ctx, nodes: &[Node], depth: usize) -> Vec<Block> {
    nodes.iter().filter_map(|n| to_block(ctx, n, depth)).collect()
}

fn to_block(ctx: &mut Ctx, node: &Node, depth: usize) -> Option<Block> {
    if depth >= MAX_BLOCK_DEPTH {
        return Some(Block::Paragraph(vec![Inline::Text(ctx.source(node))]));
    }
    Some(match node {
        Node::Paragraph(p) => Block::Paragraph(inlines(ctx, &p.children, 0)),
        Node::Heading(h) => {
            let children = inlines(ctx, &h.children, 0);
            let anchor = anchor_for(ctx, &plain_text(&children));
            Block::Heading { level: h.depth.clamp(1, 6), anchor, children }
        }
        Node::Blockquote(q) => Block::Quote(blocks(ctx, &q.children, depth + 1)),
        Node::List(l) => {
            let items = l
                .children
                .iter()
                .filter_map(|item| match item {
                    Node::ListItem(i) => Some(ListItem { checked: i.checked, children: blocks(ctx, &i.children, depth + 1) }),
                    _ => None,
                })
                .collect();
            Block::List { ordered: l.ordered, start: l.start.unwrap_or(1).min(999_999_999), tight: !l.spread, items }
        }
        Node::Code(c) => {
            let lang = c.lang.as_deref().unwrap_or("").split(|ch: char| ch.is_whitespace() || ch == '{').next().unwrap_or("");
            Block::Code { lang: lang.to_string(), text: c.value.clone() }
        }
        Node::ThematicBreak(_) => Block::Rule,
        Node::Table(t) => {
            let mut rows = t.children.iter().filter_map(|r| match r {
                Node::TableRow(r) => Some(
                    r.children
                        .iter()
                        .map(|c| match c {
                            Node::TableCell(c) => inlines(ctx, &c.children, 0),
                            other => vec![Inline::Text(ctx.source(other))],
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            });
            let head = rows.next().unwrap_or_default();
            let width = head.len();
            let rows = rows
                .map(|mut r| {
                    r.truncate(width);
                    r.resize(width, Vec::new());
                    r
                })
                .collect();
            let mut align: Vec<Align> = t
                .align
                .iter()
                .map(|a| match a {
                    AlignKind::Left => Align::Left,
                    AlignKind::Right => Align::Right,
                    AlignKind::Center => Align::Center,
                    AlignKind::None => Align::None,
                })
                .collect();
            align.resize(width, Align::None);
            Block::Table { align, head, rows }
        }
        Node::Html(h) => Block::Html(h.value.trim_end_matches('\n').to_string()),
        Node::Definition(_) => return None,
        // Tout le reste (notes de bas de page, mathématiques…) : le texte tel qu'écrit.
        other => Block::Paragraph(vec![Inline::Text(ctx.source(other))]),
    })
}

fn push_text(out: &mut Vec<Inline>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Inline::Text(last)) = out.last_mut() {
        last.push_str(text);
    } else {
        out.push(Inline::Text(text.to_string()));
    }
}

fn inlines(ctx: &mut Ctx, nodes: &[Node], depth: usize) -> Vec<Inline> {
    let mut out = Vec::new();
    for node in nodes {
        if depth >= MAX_INLINE_DEPTH {
            let s = ctx.source(node);
            push_text(&mut out, &s);
            continue;
        }
        match node {
            // Saut de ligne simple : une espace, comme dans un navigateur.
            Node::Text(t) => push_text(&mut out, &soft_breaks(&t.value)),
            Node::Strong(s) => out.push(Inline::Strong(inlines(ctx, &s.children, depth + 1))),
            Node::Emphasis(e) => out.push(Inline::Em(inlines(ctx, &e.children, depth + 1))),
            Node::Delete(d) => out.push(Inline::Del(inlines(ctx, &d.children, depth + 1))),
            Node::InlineCode(c) => out.push(Inline::Code(c.value.replace('\n', " "))),
            Node::Break(_) => out.push(Inline::Break),
            Node::Link(l) => {
                let children = inlines(ctx, &l.children, depth + 1);
                out.push(Inline::Link { href: l.url.clone(), title: l.title.clone(), children })
            }
            Node::LinkReference(r) => {
                let children = inlines(ctx, &r.children, depth + 1);
                match ctx.refs.get(&r.identifier.to_lowercase()).cloned() {
                    Some((href, title)) => out.push(Inline::Link { href, title, children }),
                    None => {
                        let s = ctx.source(node);
                        push_text(&mut out, &s);
                    }
                }
            }
            Node::Image(i) => out.push(Inline::Image { alt: i.alt.clone(), src: i.url.clone() }),
            Node::ImageReference(r) => match ctx.refs.get(&r.identifier.to_lowercase()).cloned() {
                Some((src, _)) => out.push(Inline::Image { alt: r.alt.clone(), src }),
                None => {
                    let s = ctx.source(node);
                    push_text(&mut out, &s);
                }
            },
            // HTML en ligne : du texte, rien d'autre.
            Node::Html(h) => push_text(&mut out, &h.value),
            other => {
                let s = ctx.source(other);
                push_text(&mut out, &s);
            }
        }
    }
    // Fin de bloc : pas d'espace final.
    if let Some(Inline::Text(last)) = out.last_mut() {
        let trimmed = last.trim_end().len();
        last.truncate(trimmed);
        if last.is_empty() {
            out.pop();
        }
    }
    out
}

fn soft_breaks(text: &str) -> String {
    if !text.contains('\n') {
        return text.to_string();
    }
    text.split('\n').map(str::trim).collect::<Vec<_>>().join(" ")
}

/// Texte seul (ancre d'un titre, texte alternatif).
pub fn plain_text(items: &[Inline]) -> String {
    let mut out = String::new();
    for item in items {
        match item {
            Inline::Text(t) | Inline::Code(t) => out.push_str(t),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::Break => out.push(' '),
            Inline::Strong(c) | Inline::Em(c) | Inline::Del(c) | Inline::Link { children: c, .. } => out.push_str(&plain_text(c)),
        }
    }
    out
}

/// Ancre d'un titre selon GitHub : minuscules, ponctuation retirée, espaces en tirets ; un
/// doublon reçoit `-1`, `-2`…
pub fn github_slug(title: &str) -> String {
    title
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' ') || is_mark(*c))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// Marques combinantes (accents décomposés) : gardées comme le fait GitHub.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff | 0xfe20..=0xfe2f)
}

fn anchor_for(ctx: &mut Ctx, title: &str) -> String {
    let base = github_slug(title);
    let mut anchor = base.clone();
    let mut n = 1;
    while ctx.anchors.contains(&anchor) {
        anchor = format!("{base}-{n}");
        n += 1;
    }
    ctx.anchors.insert(anchor.clone());
    anchor
}

/// Index du bloc de premier niveau qui contient le titre `anchor` (exact, puis en
/// minuscules).
pub fn anchor_block(blocks: &[Block], anchor: &str) -> Option<usize> {
    fn has(b: &Block, a: &str) -> bool {
        match b {
            Block::Heading { anchor, .. } => anchor == a,
            Block::Quote(c) => c.iter().any(|b| has(b, a)),
            Block::List { items, .. } => items.iter().any(|i| i.children.iter().any(|b| has(b, a))),
            _ => false,
        }
    }
    let lower = anchor.to_lowercase();
    blocks.iter().position(|b| has(b, anchor)).or_else(|| blocks.iter().position(|b| has(b, &lower)))
}

// --- Rendu ---------------------------------------------------------------------------------

/// Action d'un lien activé.
pub type Activate = std::rc::Rc<dyn Fn(LinkTarget, &mut Window, &mut App)>;
/// Coloration d'un bloc de code : plages et styles.
pub type CodeHighlights = Vec<(Range<usize>, HighlightStyle)>;

/// Ce que le rendu demande à son hôte : classer un lien, puis agir.
pub struct RenderCx<'a> {
    pub resolve: &'a dyn Fn(&str) -> LinkTarget,
    pub activate: Activate,
    /// Coloration d'un bloc de code (langage, texte), en cache chez l'hôte.
    pub highlight: &'a dyn Fn(&str, &str) -> CodeHighlights,
    /// Préfixe des identifiants d'éléments (deux aperçus ne se mêlent pas).
    pub id: SharedString,
    /// Textes affichés, dans l'ordre du document (sélection, liens au clavier) ; vidé à
    /// chaque rendu.
    pub reg: Rc<RefCell<TextRegistry>>,
    /// Sélection courante, ordonnée (début, fin), en (texte, octet).
    pub selected: Option<((usize, usize), (usize, usize))>,
    /// Lien qui a le focus clavier (index dans `reg.links`).
    pub focused_link: Option<usize>,
    pub selection_color: Hsla,
    pub focus_color: Hsla,
}

/// Un texte affiché : sa mise en page (après le rendu) et son bloc de premier niveau.
pub struct SegInfo {
    pub text: String,
    pub layout: TextLayout,
    /// Posé à la mise en page de l'image courante : sans lui, `layout` n'est pas mesuré.
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub block: usize,
}

/// Un lien affiché, dans l'ordre du document.
pub struct LinkInfo {
    pub seg: usize,
    pub range: Range<usize>,
    pub target: LinkTarget,
    pub block: usize,
}

#[derive(Default)]
pub struct TextRegistry {
    pub segs: Vec<SegInfo>,
    pub links: Vec<LinkInfo>,
}

impl TextRegistry {
    /// Position (texte, octet) la plus proche d'un point de la fenêtre.
    pub fn hit(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        let laid: Vec<(usize, Bounds<Pixels>)> =
            self.segs.iter().enumerate().filter_map(|(i, s)| s.bounds.get().map(|b| (i, b))).collect();
        let index = |i: usize| match self.segs[i].layout.index_for_position(pos) {
            Ok(ix) | Err(ix) => ix.min(self.segs[i].text.len()),
        };
        if let Some((i, _)) = laid.iter().find(|(_, b)| b.contains(&pos)) {
            return Some((*i, index(*i)));
        }
        // Même hauteur (à gauche ou à droite d'un texte) : le plus proche horizontalement.
        let same_row = laid
            .iter()
            .filter(|(_, b)| pos.y >= b.top() && pos.y <= b.bottom())
            .min_by(|(_, a), (_, b)| {
                let d = |r: &Bounds<Pixels>| if pos.x < r.left() { r.left() - pos.x } else { pos.x - r.right() };
                d(a).partial_cmp(&d(b)).unwrap_or(std::cmp::Ordering::Equal)
            });
        if let Some((i, _)) = same_row {
            return Some((*i, index(*i)));
        }
        // Entre deux blocs : fin du dernier texte au-dessus, sinon début du premier.
        match laid.iter().rev().find(|(_, b)| b.bottom() < pos.y) {
            Some((i, _)) => Some((*i, self.segs[*i].text.len())),
            None => laid.first().map(|(i, _)| (*i, 0)),
        }
    }

    /// Texte sélectionné : un saut de ligne entre deux textes.
    pub fn selected_text(&self, (start, end): ((usize, usize), (usize, usize))) -> String {
        let mut parts = Vec::new();
        for i in start.0..=end.0.min(self.segs.len().saturating_sub(1)) {
            let Some(seg) = self.segs.get(i) else { break };
            let from = if i == start.0 { start.1 } else { 0 };
            let to = if i == end.0 { end.1 } else { seg.text.len() };
            if let Some(part) = seg.text.get(from.min(to)..to) {
                parts.push(part);
            }
        }
        parts.join("\n")
    }

    /// Dernière position du document.
    pub fn end(&self) -> Option<(usize, usize)> {
        self.segs.len().checked_sub(1).map(|i| (i, self.segs[i].text.len()))
    }
}

/// Ajoute un fond `bg` à `range` dans des styles triés sans chevauchement.
pub fn overlay(styles: &[(Range<usize>, HighlightStyle)], range: Range<usize>, bg: Hsla) -> Vec<(Range<usize>, HighlightStyle)> {
    if range.is_empty() {
        return styles.to_vec();
    }
    let mut cuts: Vec<usize> = styles.iter().flat_map(|(r, _)| [r.start, r.end]).chain([range.start, range.end]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a == b {
            continue;
        }
        let base = styles.iter().find(|(r, _)| r.start <= a && b <= r.end).map(|(_, s)| *s);
        let inside = range.start <= a && b <= range.end;
        match (base, inside) {
            (Some(mut s), true) => {
                s.background_color = Some(bg);
                out.push((a..b, s));
            }
            (Some(s), false) => out.push((a..b, s)),
            (None, true) => out.push((a..b, HighlightStyle { background_color: Some(bg), ..Default::default() })),
            (None, false) => {}
        }
    }
    out
}

/// Bloc de premier niveau d'un identifiant de rendu (`b.<bloc>.…`).
fn top_block(id: &str) -> usize {
    id.split('.').nth(1).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// Un texte sélectionnable : inscrit au registre, sélection et lien focalisé surlignés,
/// mise en page relevée pour le pointage.
fn selectable(
    text: String,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    mono: Vec<Range<usize>>,
    links: &[(Range<usize>, LinkTarget)],
    id: &str,
    rcx: &RenderCx,
) -> (StyledText, AnyElement) {
    let block = top_block(id);
    let mut reg = rcx.reg.borrow_mut();
    let n = reg.segs.len();
    let mut styles = styles;
    for (range, target) in links {
        let k = reg.links.len();
        if rcx.focused_link == Some(k) {
            styles = overlay(&styles, range.clone(), rcx.focus_color);
        }
        reg.links.push(LinkInfo { seg: n, range: range.clone(), target: target.clone(), block });
    }
    if let Some((start, end)) = rcx.selected
        && start.0 <= n
        && n <= end.0
    {
        let from = if n == start.0 { start.1 } else { 0 };
        let to = if n == end.0 { end.1 } else { text.len() };
        if from < to {
            styles = overlay(&styles, from..to, rcx.selection_color);
        }
    }
    let mono_font = SharedString::from(inser_ui::appearance::FONT_MONO);
    let styled = StyledText::new(text.clone())
        .with_highlights(styles)
        .with_font_family_overrides(mono.into_iter().map(|r| (r, mono_font.clone())));
    let bounds = Rc::new(Cell::new(None));
    reg.segs.push(SegInfo { text, layout: styled.layout().clone(), bounds: bounds.clone(), block });
    // Relevé après la mise en page du texte (frère précédent) : le texte est alors mesuré.
    let probe = canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full().top_0().left_0();
    (styled, probe.into_any_element())
}

/// Texte enrichi en cours de construction : texte, styles (sans chevauchement), polices
/// à chasse fixe, liens.
#[derive(Default)]
struct Rich {
    text: String,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    mono: Vec<Range<usize>>,
    links: Vec<(Range<usize>, LinkTarget, String, Option<String>)>,
}

/// Morceau d'un paragraphe : texte enrichi, ou pastille d'image.
enum Segment {
    Text(Rich),
    Image { alt: String, src: String },
}

#[derive(Clone, Copy, Default)]
struct Marks {
    strong: bool,
    em: bool,
    del: bool,
}

struct Colors {
    link: Hsla,
    link_line: Hsla,
    faint: Hsla,
    muted: Hsla,
    code_bg: Hsla,
}

fn style_of(m: Marks, link: Option<&LinkTarget>, code: bool, c: &Colors) -> HighlightStyle {
    let mut s = HighlightStyle::default();
    if m.strong {
        s.font_weight = Some(FontWeight::SEMIBOLD);
    }
    if m.em {
        s.font_style = Some(FontStyle::Italic);
    }
    if m.del {
        s.strikethrough = Some(StrikethroughStyle { thickness: px(1.0), color: Some(c.muted) });
        s.color = Some(c.muted);
    }
    if code {
        s.background_color = Some(c.code_bg);
    }
    match link {
        Some(LinkTarget::Blocked(_)) => {
            s.color = Some(c.faint);
            s.underline = Some(UnderlineStyle { thickness: px(1.0), color: Some(c.faint), wavy: false });
        }
        Some(_) => {
            s.color = Some(c.link);
            s.underline = Some(UnderlineStyle { thickness: px(1.0), color: Some(c.link_line), wavy: false });
        }
        None => {}
    }
    s
}

fn flatten(
    items: &[Inline],
    marks: Marks,
    link: Option<(&LinkTarget, &str, &Option<String>)>,
    rcx: &RenderCx,
    c: &Colors,
    out: &mut Vec<Segment>,
) {
    fn current(out: &mut Vec<Segment>) -> &mut Rich {
        if !matches!(out.last(), Some(Segment::Text(_))) {
            out.push(Segment::Text(Rich::default()));
        }
        match out.last_mut() {
            Some(Segment::Text(r)) => r,
            _ => unreachable!(),
        }
    }
    let push = |out: &mut Vec<Segment>, text: &str, code: bool| {
        if text.is_empty() {
            return;
        }
        let r = current(out);
        let start = r.text.len();
        r.text.push_str(text);
        let range = start..r.text.len();
        let style = style_of(marks, link.map(|l| l.0), code, c);
        if style != HighlightStyle::default() {
            r.styles.push((range.clone(), style));
        }
        if code {
            r.mono.push(range.clone());
        }
        if let Some((target, href, title)) = link {
            // Liens adjacents du même lien : une seule plage.
            match r.links.last_mut() {
                Some((prev, _, h, _)) if prev.end == range.start && h == href => prev.end = range.end,
                _ => r.links.push((range, target.clone(), href.to_string(), title.clone())),
            }
        }
    };
    for item in items {
        match item {
            Inline::Text(t) => push(out, t, false),
            Inline::Code(t) => push(out, t, true),
            Inline::Break => push(out, "\n", false),
            Inline::Strong(ch) => flatten(ch, Marks { strong: true, ..marks }, link, rcx, c, out),
            Inline::Em(ch) => flatten(ch, Marks { em: true, ..marks }, link, rcx, c, out),
            Inline::Del(ch) => flatten(ch, Marks { del: true, ..marks }, link, rcx, c, out),
            Inline::Link { href, title, children } => {
                if link.is_some() {
                    // Un lien dans un lien : le texte seul.
                    flatten(children, marks, link, rcx, c, out);
                } else {
                    let target = (rcx.resolve)(href);
                    flatten(children, marks, Some((&target, href, title)), rcx, c, out);
                }
            }
            Inline::Image { alt, src } => out.push(Segment::Image { alt: alt.clone(), src: src.clone() }),
        }
    }
}

/// Infobulle d'un lien (titre, puis cible), comme l'original.
pub fn link_hint(target: &LinkTarget, href: &str, title: Option<&str>) -> String {
    let hint = match target {
        LinkTarget::Blocked(reason) => return tr_format!("Blocked link ({reason}): {href}", "Lien bloqué ({reason}) : {href}"),
        LinkTarget::External(url) => tr_format!("{url} (copy link)", "{url} (copier l'adresse)"),
        LinkTarget::Anchor(a) => format!("#{a}"),
        LinkTarget::File { .. } => href.to_string(),
    };
    match title {
        Some(t) if !t.is_empty() => format!("{t}\n{hint}"),
        _ => hint,
    }
}

fn rich_element(rich: Rich, id: SharedString, key: &str, rcx: &RenderCx) -> AnyElement {
    let link_list: Vec<(Range<usize>, LinkTarget)> = rich.links.iter().map(|l| (l.0.clone(), l.1.clone())).collect();
    let (styled, probe) = selectable(rich.text.clone(), rich.styles, rich.mono, &link_list, key, rcx);
    if rich.links.is_empty() {
        return div().relative().child(styled).child(probe).into_any_element();
    }
    let ranges: Vec<Range<usize>> = rich.links.iter().map(|l| l.0.clone()).collect();
    let targets: Vec<LinkTarget> = rich.links.iter().map(|l| l.1.clone()).collect();
    let hints: Vec<(Range<usize>, String)> =
        rich.links.iter().map(|(r, t, h, title)| (r.clone(), link_hint(t, h, title.as_deref()))).collect();
    let activate = rcx.activate.clone();
    let text = InteractiveText::new(gpui_kit::ElementId::Name(id), styled)
        .on_click(ranges, move |ix, window, cx| {
            if let Some(t) = targets.get(ix) {
                activate(t.clone(), window, cx);
            }
        })
        .tooltip(move |ix, window, cx| {
            let hint = hints.iter().find(|(r, _)| r.contains(&ix)).map(|(_, h)| h.clone())?;
            Some(inser_ui::primitives::tooltip(hint, window, cx))
        });
    div().relative().child(text).child(probe).into_any_element()
}

fn image_chip(alt: &str, src: &str, id: SharedString, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let label = if alt.is_empty() { "Image".to_string() } else { alt.to_string() };
    div()
        .id(gpui_kit::ElementId::Name(id))
        .flex()
        .flex_none()
        .max_w_full()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.hairline)
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(t.fg_muted)
        .child(icon(Lucide::Image, 12.0, t.fg_muted))
        .child(div().min_w_0().child(label))
        .when(!src.is_empty(), |d| {
            d.child(div().min_w_0().ml(px(2.0)).font_family(inser_ui::appearance::FONT_MONO).text_color(t.fg_faint).child(src.to_string()))
        })
        .tooltip(|window, cx| inser_ui::primitives::tooltip(tr("Image not displayed", "Image non affichée"), window, cx))
        .into_any_element()
}

/// Paragraphe (ou cellule, ou titre) : un texte enrichi, ou une suite qui passe à la ligne
/// quand des images s'y mêlent.
fn render_inlines(items: &[Inline], id: &str, rcx: &RenderCx, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let colors = Colors {
        link: t.syn_function.into(),
        link_line: { let mut h: Hsla = t.syn_function.into(); h.a *= 0.4; h },
        faint: t.fg_faint.into(),
        muted: t.fg_muted.into(),
        code_bg: t.chrome.into(),
    };
    let mut segments = Vec::new();
    flatten(items, Marks::default(), None, rcx, &colors, &mut segments);
    if segments.len() == 1
        && let Some(Segment::Text(_)) = segments.first()
        && let Some(Segment::Text(rich)) = segments.pop()
    {
        return rich_element(rich, SharedString::from(format!("{}-{id}", rcx.id)), id, rcx);
    }
    let mut row = div().flex().flex_wrap().items_center().gap_x(px(4.0));
    for (i, seg) in segments.into_iter().enumerate() {
        let sid = SharedString::from(format!("{}-{id}-{i}", rcx.id));
        row = row.child(match seg {
            Segment::Text(rich) => div().min_w_0().child(rich_element(rich, sid, id, rcx)).into_any_element(),
            Segment::Image { alt, src } => image_chip(&alt, &src, sid, cx),
        });
    }
    row.into_any_element()
}

/// Marges (haut, bas) d'un bloc ; entre deux blocs, la plus grande (comme en CSS).
fn margins(b: &Block) -> (f32, f32) {
    match b {
        Block::Heading { level, .. } => match level {
            1 => (28.0, 12.0),
            2 => (24.0, 12.0),
            3 | 4 => (20.0, 8.0),
            _ => (16.0, 8.0),
        },
        Block::Rule => (20.0, 20.0),
        _ => (12.0, 12.0),
    }
}

/// Blocs empilés, marges fusionnées, sans marge avant le premier ni après le dernier.
pub fn render_blocks(blocks: &[Block], id: &str, rcx: &RenderCx, cx: &App) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let mut prev_bottom: Option<f32> = None;
    for (i, b) in blocks.iter().enumerate() {
        let (top, bottom) = margins(b);
        let gap = prev_bottom.map(|p| p.max(top)).unwrap_or(0.0);
        out.push(div().pt(px(gap)).child(render_block(b, &format!("{id}.{i}"), rcx, 0, cx)).into_any_element());
        prev_bottom = Some(bottom);
    }
    out
}

fn stack(blocks: &[Block], id: &str, rcx: &RenderCx, depth: usize, cx: &App) -> AnyElement {
    let _ = depth;
    div().flex().flex_col().children(render_blocks(blocks, id, rcx, cx)).into_any_element()
}

fn render_block(b: &Block, id: &str, rcx: &RenderCx, depth: usize, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    match b {
        Block::Heading { level, children, .. } => {
            div()
                .text_role(typography::markdown_heading(*level), cx)
                .when(*level == 6, |d| d.text_color(t.fg_muted))
                .when(*level <= 2, |d| d.border_b_1().border_color(t.divider).pb(px(if *level == 1 { 6.0 } else { 4.0 })))
                .child(render_inlines(children, id, rcx, cx))
                .into_any_element()
        }
        Block::Paragraph(items) => div().child(render_inlines(items, id, rcx, cx)).into_any_element(),
        Block::Code { lang, text } => {
            let highlights = (rcx.highlight)(lang, text);
            div()
                .id(gpui_kit::ElementId::Name(format!("{}-{id}-code", rcx.id).into()))
                .max_w_full()
                .overflow_x_scroll()
                .rounded(px(6.0))
                .bg(t.fills().field)
                .px(px(12.0))
                .py(px(10.0))
                .text_role(typography::CODE_BLOCK, cx)
                .text_color(t.fg)
                .child({
                    let (styled, probe) = selectable(text.clone(), highlights, Vec::new(), &[], id, rcx);
                    div().relative().whitespace_nowrap().child(styled).child(probe)
                })
                .into_any_element()
        }
        Block::Quote(children) => div()
            .border_l(px(3.0))
            .border_color(t.hairline)
            .pl(px(14.0))
            .text_color(t.fg_muted)
            .child(stack(children, id, rcx, depth + 1, cx))
            .into_any_element(),
        Block::List { ordered, start, tight, items } => {
            let mut list = div().flex().flex_col();
            for (i, item) in items.iter().enumerate() {
                let marker: AnyElement = match item.checked {
                    Some(checked) => div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .mt(px(5.0))
                        .mr(px(8.0))
                        .size(px(14.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(t.fg_faint)
                        .bg(t.fills().field)
                        .when(checked, |d| d.child(icon(Lucide::Check, 11.0, t.fg)))
                        .into_any_element(),
                    None => {
                        let label = if *ordered {
                            format!("{}.", *start as u64 + i as u64)
                        } else {
                            match depth % 3 {
                                0 => "•".to_string(),
                                1 => "◦".to_string(),
                                _ => "▪".to_string(),
                            }
                        };
                        div().flex_none().w(px(24.0)).pr(px(6.0)).flex().justify_end().text_color(t.fg_muted).child(label).into_any_element()
                    }
                };
                let content = if *tight {
                    // Liste serrée : les paragraphes se suivent sans marge.
                    div()
                        .flex()
                        .flex_col()
                        .children(item.children.iter().enumerate().map(|(j, b)| {
                            let sub = format!("{id}.{i}.{j}");
                            match b {
                                Block::List { .. } => render_block(b, &sub, rcx, depth + 1, cx),
                                _ => render_block(b, &sub, rcx, depth, cx),
                            }
                        }))
                        .into_any_element()
                } else {
                    stack(&item.children, &format!("{id}.{i}"), rcx, depth + 1, cx)
                };
                list = list.child(
                    div()
                        .flex()
                        .when(item.checked.is_some(), |d| d.pl(px(4.0)))
                        .my(px(if *tight { 2.0 } else { 6.0 }))
                        .child(marker)
                        .child(div().flex_1().min_w_0().child(content)),
                );
            }
            list.into_any_element()
        }
        Block::Table { align, head, rows } => {
            let cell = |items: &[Inline], a: Align, header: bool, key: String| {
                div()
                    .flex_1()
                    .min_w(px(48.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_r_1()
                    .border_color(t.hairline)
                    .when(header, |d| d.bg(t.panel_hover).font_weight(typography::CHAT_TABLE_HEADER.rendered_weight()))
                    .map(|d| match a {
                        Align::Center => d.text_center(),
                        Align::Right => d.text_right(),
                        _ => d,
                    })
                    .child(render_inlines(items, &key, rcx, cx))
            };
            let row = |cells: &[Vec<Inline>], header: bool, r: usize| {
                div().flex().border_b_1().border_color(t.hairline).children(
                    cells
                        .iter()
                        .enumerate()
                        .map(|(i, c)| cell(c, align.get(i).copied().unwrap_or(Align::None), header, format!("{id}.{r}.{i}"))),
                )
            };
            div()
                .flex()
                .flex_col()
                .border_t_1()
                .border_l_1()
                .border_color(t.hairline)
                .text_role(typography::CHAT_TABLE.leading(Leading::Relative(typography::leading::NORMAL)), cx)
                .child(row(head, true, 0))
                .children(rows.iter().enumerate().map(|(r, cells)| row(cells, false, r + 1)))
                .into_any_element()
        }
        Block::Rule => div().h(px(1.0)).bg(t.hairline).into_any_element(),
        // HTML du fichier : montré tel quel, jamais interprété.
        Block::Html(text) => div()
            .text_role(typography::CODE_BLOCK, cx)
            .text_color(t.fg_muted)
            .child({
                let (styled, probe) = selectable(text.clone(), Vec::new(), Vec::new(), &[], id, rcx);
                div().relative().child(styled).child(probe)
            })
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Inline {
        Inline::Text(s.into())
    }

    #[test]
    fn html_reste_du_texte() {
        let b = parse_preview("<div onclick=\"x\">a</div>\n\nUn <b>gras</b>.");
        assert_eq!(b[0], Block::Html("<div onclick=\"x\">a</div>".into()));
        assert_eq!(b[1], Block::Paragraph(vec![text("Un <b>gras</b>.")]));
    }

    #[test]
    fn images_jamais_chargees() {
        let b = parse_preview("![logo](img/a.png) et ![](b.png)");
        assert_eq!(
            b[0],
            Block::Paragraph(vec![
                Inline::Image { alt: "logo".into(), src: "img/a.png".into() },
                text(" et "),
                Inline::Image { alt: "".into(), src: "b.png".into() },
            ])
        );
    }

    #[test]
    fn ancres_a_la_github() {
        let b = parse_preview("# Hello, World!\n\n## Hello World\n\n## Hello World\n\n### Été 2024");
        let anchors: Vec<_> = b
            .iter()
            .filter_map(|b| match b {
                Block::Heading { anchor, .. } => Some(anchor.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(anchors, vec!["hello-world", "hello-world-1", "hello-world-2", "été-2024"]);
        assert_eq!(anchor_block(&b, "hello-world-1"), Some(1));
        assert_eq!(anchor_block(&b, "Hello-World-2"), Some(2));
        assert_eq!(anchor_block(&b, "absent"), None);
    }

    #[test]
    fn liens_par_reference_et_listes() {
        let b = parse_preview("[voir][doc]\n\n[doc]: ./a.md \"Titre\"\n\n- [x] fait\n- [ ] à faire\n\n3. trois\n4. quatre");
        assert_eq!(
            b[0],
            Block::Paragraph(vec![Inline::Link { href: "./a.md".into(), title: Some("Titre".into()), children: vec![text("voir")] }])
        );
        let Block::List { ordered: false, tight: true, items, .. } = &b[1] else { panic!("{:?}", b[1]) };
        assert_eq!(items[0].checked, Some(true));
        assert_eq!(items[1].checked, Some(false));
        assert!(matches!(&b[2], Block::List { ordered: true, start: 3, .. }));
    }

    #[test]
    fn sauts_de_ligne_et_tableaux() {
        let b = parse_preview("un\ndeux  \ntrois\n\n| a | b |\n|:-:|--:|\n| 1 |\n");
        assert_eq!(b[0], Block::Paragraph(vec![text("un deux"), Inline::Break, text("trois")]));
        let Block::Table { align, head, rows } = &b[1] else { panic!() };
        assert_eq!(align, &vec![Align::Center, Align::Right]);
        assert_eq!(head.len(), 2);
        assert_eq!(rows[0].len(), 2);
    }

    #[test]
    fn surlignage_de_la_selection() {
        let bold = HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() };
        let bg = gpui_kit::hsla(0.0, 0.0, 0.5, 1.0);
        let out = overlay(&[(2..6, bold)], 4..8, bg);
        assert_eq!(out.len(), 3);
        assert_eq!((out[0].0.clone(), out[0].1.background_color), (2..4, None));
        assert_eq!((out[1].0.clone(), out[1].1.background_color, out[1].1.font_weight), (4..6, Some(bg), Some(FontWeight::BOLD)));
        assert_eq!((out[2].0.clone(), out[2].1.background_color, out[2].1.font_weight), (6..8, Some(bg), None));
        assert_eq!(top_block("b.12.3.0"), 12);
    }

    #[test]
    fn infobulles_des_liens() {
        assert_eq!(link_hint(&LinkTarget::Blocked("schéma".into()), "javascript:x", None), "Blocked link (schéma): javascript:x");
        assert_eq!(link_hint(&LinkTarget::External("https://a.b".into()), "https://a.b", Some("T")), "T\nhttps://a.b (copy link)");
        assert_eq!(link_hint(&LinkTarget::Anchor("x".into()), "#x", None), "#x");
    }
}
