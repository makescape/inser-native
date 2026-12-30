//! Markdown du fil (`thread/ChatMarkdown.tsx`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié — voir
//! THIRD_PARTY_NOTICES.md de l'app d'origine. Rendu de components/ChatMarkdown.tsx et
//! chat/MarkdownCodeBlock.tsx (cadre, en-tête de langue, boutons « Retour à la ligne » et
//! « Copier »), typographie de `.chat-markdown` (thread.css).
//!
//! Moteur : le `TextView` Markdown de gpui-kit (sélection, analyse incrémentale pendant le flux).
//! Aucun HTML actif : pas d'image chargée dans le texte (à sa place, une icône et son texte
//! alternatif ; celles du dossier de la session se montrent sous la réponse, `thread::images`), le HTML brut reste du texte ; un lien http(s)/mailto copie son
//! adresse (« Adresse copiée » 1,2 s) ; un lien vers un fichier (`a.rs:42`, `#L12-L20`, file:///, chemin
//! Windows : `review::links`) ouvre son aperçu dans l'onglet Fichiers de la session.

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use gpui_kit::base::{TestSupportExt as _, TextSelection};
use gpui_kit::base::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin, RangeHighlight,
    TextView, TextViewMotion, TextViewState, TextViewStyle,
};
use gpui_kit::component::text::markdown_ast;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyView, App, AppContext as _, Context, ElementId, Entity, HighlightStyle, ImageSource, InteractiveElement,
    InputEvent as _, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Render, RenderOnce, SharedString, StatefulInteractiveElement, StyleRefinement, Styled,
    Subscription, Window, div, px, relative, rems,
};
use inser_agents::review::links::file_link;
use inser_agents::review::open::open_file_link;
use inser_agents::thread::find::match_ranges;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use super::copy::{CopyState, use_copy};
use crate::syntax::highlight_tag;
use crate::thread::reading::{SpokenMark, reading};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

/// Un saut de ligne simple devient un retour à la ligne visible, comme dans les apps de chat
/// (une réponse « un par ligne » ne se fond pas en un paragraphe) : deux espaces en fin de ligne,
/// le saut dur de CommonMark. Jamais dans un bloc de code clôturé, ni avant une ligne qui ouvre
/// son propre bloc (liste, citation, titre, tableau, filet, soulignement de titre), ni sur une
/// ligne de tableau. Le texte rendu (recherche, copie) ne change pas.
pub fn hard_breaks(text: &str) -> String {
    with_breaks(text, |_| {})
}

fn with_breaks(text: &str, mut inserted: impl FnMut(usize)) -> String {
    fn fence(line: &str) -> Option<&str> {
        let t = line.trim_start();
        (line.len() - t.len() <= 3).then_some(())?;
        ["```", "~~~"].into_iter().find(|f| t.starts_with(f))
    }
    fn opens_block(line: &str) -> bool {
        let t = line.trim_start();
        if t.is_empty() || fence(line).is_some() || t.starts_with(['>', '#', '|']) {
            return true;
        }
        // Filet ou soulignement de titre : uniquement - = * _ (et des espaces).
        let rule: String = t.chars().filter(|c| !c.is_whitespace()).collect();
        if !rule.is_empty() && rule.chars().all(|c| matches!(c, '-' | '=' | '*' | '_')) {
            return true;
        }
        let bullet = t.starts_with(['-', '*', '+']) && t[1..].starts_with([' ', '\t']);
        let digits = t.chars().take_while(char::is_ascii_digit).count();
        let ordered = digits > 0 && t[digits..].starts_with(['.', ')']) && t[digits + 1..].starts_with([' ', '\t']);
        bullet || ordered
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len() + lines.len() * 2);
    let mut open: Option<&str> = None;
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        match (open, fence(line)) {
            (None, Some(f)) => open = Some(f),
            (Some(f), Some(g)) if g == f => open = None,
            (None, None) => {
                let next = lines.get(i + 1).copied().unwrap_or("");
                let plain = !line.trim().is_empty() && !line.trim_start().starts_with('|') && !line.ends_with("  ") && !line.ends_with('\\');
                if plain && !opens_block(next) && !line.trim_start().starts_with('#') {
                    inserted(out.len());
                    out.push_str("  ");
                }
            }
            _ => {}
        }
        if i + 1 < lines.len() {
            out.push('\n');
        }
    }
    out
}

/// Variante du Markdown : réponse, message de l'utilisateur, raisonnement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Variant {
    #[default]
    Assistant,
    User,
    Reasoning,
}

/// Contrôles, espaces et caractères invisibles ou bidirectionnels : ils déguisent une adresse.
fn deceptive(c: char) -> bool {
    matches!(c as u32,
        0x0000..=0x001f | 0x007f..=0x009f | 0x00ad | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x2064 | 0xfeff)
}

/// Adresse copiable d'un lien : http(s) ou mailto, rien d'autre.
pub fn copyable_url(href: &str) -> Option<&str> {
    if href.is_empty() || href.chars().any(deceptive) || href.starts_with(char::is_whitespace) || href.ends_with(char::is_whitespace) {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = lower.strip_prefix(scheme) {
            // Un hôte d'au moins un caractère, sans espace ni / ? # \.
            let host = rest.chars().next()?;
            if host.is_whitespace() || matches!(host, '/' | '?' | '#' | '\\') {
                return None;
            }
            return Some(href);
        }
    }
    if lower.starts_with("mailto:") && href.len() > "mailto:".len() {
        return Some(href);
    }
    None
}

/// Ce que fait un lien du fil.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    /// Copier l'adresse.
    Copy(String),
    /// Ouvrir l'aperçu d'un fichier de la session.
    Open(inser_agents::review::links::FileTarget),
    /// Lien non suivi.
    Inert,
}

/// Le sort d'un lien : `task` = la session du fil (sans elle, un lien de fichier reste inerte).
pub fn link_action(href: &str, task: Option<&str>) -> LinkAction {
    if let Some(url) = copyable_url(href) {
        return LinkAction::Copy(url.to_string());
    }
    if task.is_some()
        && let Some(target) = file_link(href)
    {
        return LinkAction::Open(target);
    }
    LinkAction::Inert
}

/// Titre (info-bulle) d'un lien.
pub fn link_title(href: &str, task: Option<&str>) -> String {
    match link_action(href, task) {
        LinkAction::Copy(url) => tr_format!("{url} (copy link)", "{url} (copier l'adresse)"),
        LinkAction::Open(target) => match target.line {
            Some(line) => tr_format!("Preview {} at line {line}", "Ouvrir {}, ligne {line} dans l'aperçu", target.path),
            None => tr_format!("Preview {}", "Ouvrir {} dans l'aperçu", target.path),
        },
        LinkAction::Inert => tr_format!("Link not followed: {href}", "Lien non suivi : {href}"),
    }
}

/// Données d'un bloc de code (nœud personnalisé du Markdown).
struct CodeData {
    lang: SharedString,
    text: SharedString,
    offset: usize,
}

const CODE_NODE: &str = "th-code";

/// Les extensions du fil : les blocs de code passent par notre cadre (en-tête, retour à la
/// ligne, copie). Une seule instance : le texte n'est pas réanalysé à chaque image.
fn extensions() -> MarkdownExtensions {
    static EXT: OnceLock<MarkdownExtensions> = OnceLock::new();
    EXT.get_or_init(|| {
        MarkdownExtensions::default()
            .raw_html(false)
            .block_parser(|node, ctx| match node {
                markdown_ast::Node::Code(code) => {
                    let offset = code.position.as_ref().map(|p| p.start.offset).unwrap_or(0) + ctx.offset();
                    Some(
                        MarkdownNode::new(
                            CODE_NODE,
                            CodeData {
                                lang: code.lang.clone().unwrap_or_default().into(),
                                text: code.value.clone().into(),
                                offset,
                            },
                        )
                        .text(code.value.clone()),
                    )
                }
                _ => None,
            })
            .block_renderer(CODE_NODE, |node, window, cx| match node.data::<CodeData>() {
                Some(data) => code_block(&data.lang, &data.text, data.offset, window, cx).into_any_element(),
                None => div().into_any_element(),
            })
            .plugin(ImagePlaceholder)
    })
    .clone()
}

/// Une image du Markdown, jamais chargée (`.th-image`) : icône et texte alternatif (ou « Image »)
/// dans un cadre fin.
struct ImagePlaceholder;

/// Le texte alternatif d'une image, et sa place dans la source (identifiant de l'élément).
struct ImageData {
    alt: SharedString,
    offset: usize,
}

const IMAGE_NODE: &str = "th-image";

impl MarkdownPlugin for ImagePlaceholder {
    fn name(&self) -> &str {
        IMAGE_NODE
    }

    fn parse(&self, node: &markdown_ast::Node, ctx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let (alt, position) = match node {
            markdown_ast::Node::Image(image) => (image.alt.clone(), image.position.as_ref()),
            markdown_ast::Node::ImageReference(image) => (image.alt.clone(), image.position.as_ref()),
            _ => return None,
        };
        let alt = if alt.trim().is_empty() { "Image".to_string() } else { alt };
        let offset = position.map(|p| p.start.offset).unwrap_or(0) + ctx.offset();
        Some(MarkdownNode::new(IMAGE_NODE, ImageData { alt: alt.clone().into(), offset }).text(alt))
    }

    fn render_inline(&self, node: &MarkdownNode, _: &InlineRenderContext, _window: &mut Window, cx: &mut App) -> Option<InlineElement> {
        let data = node.data::<ImageData>()?;
        Some(InlineElement::new(image_placeholder(&data.alt, data.offset, cx)))
    }
}

/// Le cadre d'une image non affichée.
fn image_placeholder(alt: &SharedString, offset: usize, cx: &App) -> impl IntoElement {
    let th = ThreadTheme::get(cx);
    let description = alt.clone();
    div()
        .id(ElementId::Name(format!("th-image-{offset}-{alt}").into()))
        // Un objet en ligne est mesuré sans contrainte de largeur. La puce
        // doit tenir même dans une bulle à 80 % du plus petit volet.
        .max_w(px(144.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .border_1()
        .border_color(th.border)
        .rounded(px(6.0))
        .px(th.rem(0.375))
        .text_size(typography::scaled(typography::size::XS, cx))
        .line_height(relative(typography::leading::SNUG))
        .text_color(th.muted_fg)
        .tooltip(move |w, cx| {
            let help = tr("Shown below if the file is in the session folder", "Montrée dessous si le fichier est dans le dossier de la session");
            let tip = if description == "Image" { help.to_string() } else { format!("{help}\n{description}") };
            inser_ui::primitives::tooltip(tip, w, cx)
        })
        .child(Icon::new(Lucide::Image).with_size(th.rem(0.75)))
        .child(div().min_w_0().truncate().child(alt.clone()))
        .test_support()
}

/// Bloc de code : cadre, langue, retour à la ligne (actif par défaut, comme T3) et copie.
fn code_block(lang: &SharedString, text: &SharedString, offset: usize, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let th = ThreadTheme::get(cx);
    let language: SharedString = if lang.is_empty() { "text".into() } else { lang.clone() };
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        text.hash(&mut h);
        offset.hash(&mut h);
        h.finish()
    };
    let wrapped_state = window.use_keyed_state(ElementId::Name(format!("th-code-wrap-{key}").into()), cx, |_, _| true);
    let copy = use_copy(ElementId::Name(format!("th-code-copy-{key}").into()), window, cx);
    let wrapped = *wrapped_state.read(cx);
    let copied = copy.read(cx).copied();
    let wrap_label: SharedString = if wrapped { tr("Disable word wrap", "Désactiver le retour à la ligne").into() } else { tr("Wrap lines", "Retour à la ligne").into() };
    let copy_label: SharedString = if copied { tr("Copied", "Copié").into() } else { tr("Copy code", "Copier le code").into() };
    let highlights = highlight_tag(lang, text, cx);
    // Le code se sélectionne et se copie (Ctrl+C) comme le reste du message.
    let styled = gpui_kit::base::SelectableText::new(ElementId::Name(format!("th-code-text-{key}").into()), text.clone())
        .highlights(highlights.iter().cloned())
        .selection_color(alpha(th.primary, 0.4).into());
    let code_text = text.clone();
    let icon_button = |id: &'static str, icon: Lucide, label: SharedString, pressed: bool| {
        div()
            .id(id)
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .flex()
            .items_center()
            .justify_center()
            .size(th.rem(1.5))
            .rounded(px(8.0))
            .text_color(if pressed { th.foreground } else { th.muted_fg })
            .when(pressed, |d| d.bg(th.secondary))
            .cursor_pointer()
            .hover(move |s| s.bg(th.accent).text_color(th.foreground))
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
            .child(Icon::new(icon).with_size(th.rem(0.75)))
    };
    div()
        .id(ElementId::Name(format!("th-code-{key}").into()))
        .w_full()
        .my(th.rem(0.65))
        .overflow_hidden()
        .rounded(px(8.0))
        .bg(alpha(th.input, 0.32))
        // Un clic dans le code reste au code : il ne déplace pas la lecture à voix haute.
        .on_mouse_move(|_, window, _| window.prevent_default())
        .on_mouse_up(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .pt(th.rem(0.375))
                .pr(th.rem(0.375))
                .pl(th.rem(0.75))
                .text_color(alpha(th.foreground, 0.72))
                // Langue en police d'interface (13 / 20 px), comme l'en-tête d'Orchestrator.
                .child(div().min_w_0().truncate().text_role(typography::CODE_BLOCK_HEADER, cx).child(language))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(icon_button("wrap", Lucide::TextWrap, wrap_label, wrapped).on_click(move |_, _, cx| {
                            wrapped_state.update(cx, |w, cx| {
                                *w = !*w;
                                cx.notify();
                            })
                        }))
                        .child(
                            icon_button("copy", if copied { Lucide::Check } else { Lucide::Copy }, copy_label, false)
                                .on_click(move |_, _, cx| copy.update(cx, |c, cx| c.copy(&code_text, cx))),
                        ),
                ),
        )
        .child(
            div()
                .id("pre")
                .px(th.rem(0.9))
                .py(th.rem(0.8))
                .text_role(typography::CODE_BLOCK, cx)
                .text_color(th.foreground)
                .when(!wrapped, |d| d.overflow_x_scroll().whitespace_nowrap())
                .child(styled)
                .test_support(),
        )
}

/// Les fragments reçus rythment déjà la lecture. Un fondu mot à mot laisse
/// plusieurs lignes invisibles alors qu'elles occupent déjà de la place.
pub fn stream_motion() -> TextViewMotion {
    TextViewMotion::default()
        .with_stream_fade(std::time::Duration::ZERO)
        .with_stream_fade_stagger(std::time::Duration::ZERO)
}

/// Le style du `TextView` pour une variante (`.chat-markdown`).
pub fn markdown_style(th: &ThreadTheme, variant: Variant) -> TextViewStyle {
    let fg = match variant {
        Variant::Assistant => th.markdown_fg(),
        Variant::User => th.message_fg,
        Variant::Reasoning => th.foreground,
    };
    let code_fg = if variant == Variant::User { th.message_fg } else { th.foreground };
    let heading_fg = th.foreground;
    let muted = th.muted_fg;
    let scale = th.scale;
    let th_copy = *th;
    TextViewStyle::default()
        .with_foreground(fg.into())
        .with_muted_foreground(th.muted_fg.into())
        .with_link(th.info_fg.into())
        .with_selection(alpha(th.primary, 0.4).into())
        .with_code_background(th.muted.into())
        .with_border(th.border.into())
        .with_paragraph_gap(rems(8.0 / typography::size::BODY))
        .with_heading(move |level| {
            let role = typography::markdown_heading(level);
            let mut s = StyleRefinement::default().th_role(role, &th_copy).text_color(if level == 6 { muted } else { heading_fg });
            s.margin.top = Some(px(20.0 * scale).into());
            s
        })
        .with_inline_code(HighlightStyle { background_color: Some(alpha(code_fg, 0.10).into()), color: Some(code_fg.into()), ..Default::default() })
        // Code en ligne : mono 13 px (et non 0,875 fois le corps, le défaut du `TextView`).
        .with_inline_code_style(StyleRefinement::default().th_role(typography::CODE_INLINE, th).rounded(px(4.0)))
        .with_blockquote_style(StyleRefinement::default().border_color(alpha(fg, 0.35)).text_color(fg))
        // Tableaux 13 px, en-têtes medium.
        .with_table(StyleRefinement::default().th_role(typography::CHAT_TABLE, th))
        .with_table_head(StyleRefinement::default().th_role(typography::CHAT_TABLE_HEADER, th))
        .with_dark(!th.light)
}

/// Le Markdown d'un message du fil. `task` : la session du fil (ses liens de fichiers s'ouvrent
/// dans sa colonne ; sans elle, ils restent inertes).
#[derive(IntoElement)]
pub struct ChatMarkdown {
    id: ElementId,
    text: SharedString,
    variant: Variant,
    streaming: bool,
    task: Option<SharedString>,
    find: Option<FindMark>,
    read: Option<ReadAloudIn>,
    prepared: Option<Entity<MarkdownState>>,
}

/// Le bouton de citation relit la sélection de cette vue, jamais celle d'une autre réponse.
pub(crate) struct MarkdownSelection {
    state: Entity<MarkdownState>,
    source: SharedString,
}

impl MarkdownSelection {
    pub(crate) fn selected(&self, window: &mut Window, cx: &mut App) -> Option<(&str, Range<usize>)> {
        let selected = TextSelection::selected_text(window, cx);
        let state = self.state.read(cx);
        let view = state.view.read(cx);
        let range = view.selected_source_range()?;
        // Une sélection traversant plusieurs vues ne peut pas se citer comme une seule rangée.
        if selected.trim().is_empty() || selected != view.selected_text() {
            return None;
        }
        let mut original = range.clone();
        let styled = with_breaks(&self.source, |at| {
            // GPUI donne des bornes dans le Markdown reçu, avec les deux espaces du saut dur.
            original.start -= range.start.saturating_sub(at).min(2);
            original.end -= range.end.saturating_sub(at).min(2);
        });
        if styled != state.text.as_str() || self.source.get(original.clone())?.trim().is_empty() {
            return None;
        }
        Some((&self.source, original))
    }
}

/// L'occurrence de la recherche du fil à surligner dans ce Markdown : la recherche, son rang dans
/// le bloc (la dernière s'il y en a moins à l'écran : le rendu peut en montrer moins que la
/// source), et le numéro de la demande (une nouvelle demande la ramène à l'écran).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindMark {
    pub query: SharedString,
    pub ordinal: usize,
    pub serial: u64,
}

/// La réponse dont ce Markdown est un morceau, et l'octet où il y commence : pendant qu'elle se lit
/// à voix haute, le mot dit s'y surligne.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadAloudIn {
    pub task: SharedString,
    pub row: SharedString,
    pub from: usize,
}

impl ChatMarkdown {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), variant: Variant::Assistant, streaming: false, task: None, find: None, read: None, prepared: None }
    }

    pub fn read_aloud(mut self, read: Option<ReadAloudIn>) -> Self {
        self.read = read;
        self
    }

    /// Surligne une occurrence de la recherche (Ctrl+F) et l'amène à l'écran.
    pub fn find(mut self, mark: Option<FindMark>) -> Self {
        self.find = mark;
        self
    }

    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    /// Affiche chaque fragment du flux à son contraste final dès sa réception.
    pub fn streaming(mut self, streaming: bool) -> Self {
        self.streaming = streaming;
        self
    }

    /// La session dont le fil s'affiche (`ChatTaskContext`).
    pub fn task(mut self, task: Option<impl Into<SharedString>>) -> Self {
        self.task = task.map(Into::into);
        self
    }
}

/// Info-bulle d'un lien : « Adresse copiée » le temps de l'état copié.
struct LinkTip {
    tip: SharedString,
    copy: Option<Entity<CopyState>>,
    _observe: Option<Subscription>,
}

impl Render for LinkTip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let copied = self.copy.as_ref().is_some_and(|c| c.read(cx).copied());
        inser_ui::primitives::tooltip(if copied { SharedString::from(tr("Link copied", "Adresse copiée")) } else { self.tip.clone() }, window, cx)
    }
}

/// L'état du Markdown gardé entre deux images : le `TextViewState` (texte, sélection),
/// l'occurrence de la recherche et le mot lu à voix haute, surlignés.
struct MarkdownState {
    view: Entity<TextViewState>,
    text: SharedString,
    mark: Option<FindMark>,
    applied: Option<FindMark>,
    color: gpui_kit::Hsla,
    /// Le texte avant ses sauts durs, celui que la lecture connaît.
    source: SharedString,
    read: Option<ReadAloudIn>,
    /// Le mot surligné, et la place de l'occurrence de la recherche sous lui.
    said: Option<SpokenMark>,
    found: Option<Range<usize>>,
    /// Le fond du paragraphe lu, puis celui du mot.
    said_colors: (gpui_kit::Hsla, gpui_kit::Hsla),
    /// Le pointeur est sur un mot d'où la lecture peut reprendre.
    over_word: bool,
    /// Les appuis reçus pendant la lecture : un nouveau garde sa sélection.
    presses: usize,
    _observe: Subscription,
    _reading: Option<Subscription>,
}

/// `range` de `source`, dans le texte qui porte en plus les deux espaces de chaque saut dur.
fn with_breaks_range(source: &str, range: Range<usize>) -> Range<usize> {
    let (mut added, mut out) = (0, range.clone());
    with_breaks(source, |at| {
        let place = at - added;
        added += 2;
        if place < range.start { out.start += 2 }
        if place < range.end { out.end += 2 }
    });
    out
}

/// La place `at` de ce texte, dans `source` sans les deux espaces de chaque saut dur.
fn without_breaks(source: &str, at: usize) -> usize {
    let mut before = 0;
    with_breaks(source, |inserted| if inserted < at { before += (at - inserted).min(2) });
    at - before
}

impl MarkdownState {
    /// La lecture reprend au mot choisi dans la réponse.
    fn read_from_selection(&self, cx: &mut App) {
        let Some((read, chosen)) = self.read.clone().zip(self.view.read(cx).selected_source_range()) else { return };
        let at = read.from + without_breaks(&self.source, chosen.start);
        if let Some(reading) = reading(cx) { reading.update(cx, |r, cx| { r.read_from(&read.task, &read.row, at, cx); }) }
    }

    fn hover_word(&mut self, over: bool, cx: &mut Context<Self>) {
        if self.over_word != over {
            self.over_word = over;
            cx.notify();
        }
    }

    fn new(text: &SharedString, cx: &mut Context<Self>) -> Self {
        let view = cx.new(|cx| TextViewState::markdown(text.as_str(), cx));
        // L'analyse finit plus tard : la surbrillance attend le texte rendu.
        let observe = cx.observe(&view, |this, _, cx| this.apply(cx));
        Self {
            view, text: text.clone(), mark: None, applied: None, color: gpui_kit::Hsla::default(), source: SharedString::default(), read: None, said: None, found: None,
            said_colors: Default::default(), over_word: false, presses: 0, _observe: observe, _reading: None,
        }
    }

    /// Suit la lecture à voix haute : à chaque mot, seule cette vue se redessine.
    fn follow_reading(&mut self, source: &SharedString, read: Option<ReadAloudIn>, colors: (gpui_kit::Hsla, gpui_kit::Hsla), cx: &mut Context<Self>) {
        self.said_colors = colors;
        if self.read == read && self.source == *source { return }
        (self.source, self.read) = (source.clone(), read);
        if self.read.is_some() && self._reading.is_none() { self._reading = reading(cx).map(|r| cx.observe(&r, |this, _, cx| this.apply(cx))) }
        self.apply(cx);
    }

    /// Le mot dit et son paragraphe, dans `text`. Rien quand ce morceau n'est pas celui qui se lit.
    fn said_here(&self, cx: &App) -> Option<SpokenMark> {
        let read = self.read.as_ref()?;
        let mark = reading(cx)?.read(cx).mark(&read.task, &read.row)?;
        let here = |r: Range<usize>| Some(r.start.max(read.from) - read.from..r.end.min(read.from + self.source.len()).checked_sub(read.from)?).filter(|r| r.start < r.end);
        let word = with_breaks_range(&self.source, here(mark.word)?);
        Some(SpokenMark { word, block: with_breaks_range(&self.source, here(mark.block)?), follows: mark.follows })
    }

    fn sync(&mut self, text: &SharedString, mark: Option<FindMark>, color: gpui_kit::Hsla, cx: &mut Context<Self>) {
        if self.text != *text {
            self.text = text.clone();
            self.view.update(cx, |v, cx| v.set_text(text.as_str(), cx));
        }
        self.color = color;
        if self.mark != mark {
            self.mark = mark;
            self.apply(cx);
        }
    }

    /// Surligne l'occurrence et le mot lu (ou retire la surbrillance), et montre ce qui vient de changer.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let said = self.said_here(cx);
        if self.mark == self.applied && said == self.said {
            return;
        }
        let rendered = self.view.read(cx).rendered_text();
        let mut reveal = None;
        if self.mark != self.applied {
            self.found = match &self.mark {
                None => None,
                Some(mark) => {
                    let ranges = match_ranges(rendered.as_str(), &mark.query);
                    // Rien encore (texte pas encore analysé) : on réessaie à la prochaine notification.
                    let Some(&(from, to)) = ranges.get(mark.ordinal.min(ranges.len().saturating_sub(1))) else { return };
                    reveal = Some(from..to);
                    Some(from..to)
                }
            };
            self.applied = self.mark.clone();
        }
        let mut highlights = Vec::new();
        if let Some(said) = &said {
            let Some(word) = rendered.range_for_source(said.word.clone()) else { return };
            // Un titre de tableau ou une puce peut ne rien rendre de plus que le mot.
            let block = rendered.range_for_source(said.block.clone()).unwrap_or(word.clone());
            highlights.extend([RangeHighlight::new(block, self.said_colors.0), RangeHighlight::new(word.clone(), self.said_colors.1)]);
            if said.follows && reveal.is_none() { reveal = Some(word) }
        }
        // La recherche se voit par-dessus la lecture.
        highlights.extend(self.found.clone().map(|found| RangeHighlight::new(found, self.color)));
        self.said = said;
        self.view.update(cx, |v, cx| {
            if highlights.is_empty() { v.clear_range_highlights(cx) } else { let _ = v.set_range_highlights(highlights, cx); }
            if let Some(range) = reveal { let _ = v.reveal_range(range, cx); }
        });
    }
}

/// Un clic sur un mot de la réponse qui se lit : la lecture reprend là, comme chez T3 Code. Un lien,
/// un bouton, du code et du texte sélectionné gardent leur clic.
fn read_from_click(state: &Entity<MarkdownState>, event: &MouseUpEvent, window: &mut Window, cx: &mut App) {
    let plain = event.click_count == 1 && !event.modifiers.modified() && !window.default_prevented();
    if !plain || TextSelection::has_selection(window, cx) || !TextSelection::is_selectable_at(event.position, window, cx) { return }
    let (state, position) = (state.clone(), event.position);
    window.defer(cx, move |window, cx| {
        // La bibliothèque ne nomme le mot sous le pointeur que pour un double-clic.
        let (button, click_count) = (MouseButton::Left, 2);
        window.dispatch_event(MouseDownEvent { button, position, click_count, ..Default::default() }.to_platform_input(), cx);
        window.dispatch_event(MouseUpEvent { button, position, click_count, ..Default::default() }.to_platform_input(), cx);
        let presses = state.read(cx).presses;
        // Ce mot n'est reporté dans le texte qu'une fois l'image suivante dessinée.
        window.on_next_frame(move |window, _| window.on_next_frame(move |window, cx| {
            state.update(cx, |s, cx| s.read_from_selection(cx));
            if state.read(cx).presses == presses { TextSelection::clear(window, cx) }
        }));
    });
}

impl ChatMarkdown {
    /// La rangée et son bouton partagent la même vue. Sans sélection, aucune zone à enregistrer.
    pub(crate) fn quote_selection(&mut self, window: &mut Window, cx: &mut App) -> Option<MarkdownSelection> {
        let state = self.prepare(window, cx);
        self.prepared = Some(state.clone());
        if !TextSelection::has_selection(window, cx) {
            return None;
        }
        state.read(cx).view.read(cx).selected_source_range()?;
        Some(MarkdownSelection { state, source: self.text.clone() })
    }

    fn prepare(&self, window: &mut Window, cx: &mut App) -> Entity<MarkdownState> {
        // Réponse et message : un saut de ligne simple reste visible ; le raisonnement, tel quel.
        let text: SharedString = if self.variant == Variant::Reasoning { self.text.clone() } else { hard_breaks(&self.text).into() };
        let state = window.use_keyed_state(ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "md".into()), cx, |_, cx| MarkdownState::new(&text, cx));
        // Surbrillance de la recherche (`::highlight(th-find)`) : la sélection, plus soutenue.
        let find_color: gpui_kit::Hsla = alpha(ThreadTheme::get(cx).warning, 0.45).into();
        let mark = self.find.clone();
        let blue = ThreadTheme::get(cx).info_fg;
        let said_colors = (alpha(blue, 0.10).into(), alpha(blue, 0.32).into());
        let (source, read) = (self.text.clone(), self.read.clone());
        state.update(cx, |s, cx| {
            s.sync(&text, mark, find_color, cx);
            s.follow_reading(&source, read, said_colors, cx);
        });
        state
    }
}

impl RenderOnce for ChatMarkdown {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let state = self.prepared.take().unwrap_or_else(|| self.prepare(window, cx));
        let task_click = self.task.filter(|_| inser_agents::review::tabs::ReviewTab::Files.offered(cx));
        let task_tip = task_click.clone();
        let task_hook = task_click.clone();
        let fg = match self.variant {
            Variant::Assistant => th.markdown_fg(),
            Variant::User => th.message_fg,
            Variant::Reasoning => th.foreground,
        };
        let view = state.read(cx).view.clone();
        let read_here = state.read(cx).read.as_ref().is_some_and(|r| crate::thread::reading::is_read(&r.task, &r.row, cx));
        let on_word = read_here && state.read(cx).over_word;
        // « Adresse copiée » 1,2 s après un clic sur un lien.
        let copy = use_copy(ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "link-copy".into()), window, cx);
        let copy_tip = copy.clone();
        // L'id porte ceux des boutons des blocs de code : deux Markdown voisins au même bloc ne
        // donnent pas deux nœuds d'accessibilité de même id (GPUI panique en debug).
        div().id(self.id.clone()).w_full().min_w_0().text_role(typography::CHAT_MESSAGE, cx).text_color(fg)
            .when(read_here, |d| {
                let (pressed, hovered) = (state.clone(), state.clone());
                d.relative()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| pressed.update(cx, |s, _| s.presses += 1))
                    .on_mouse_up(MouseButton::Left, move |event, window, cx| read_from_click(&state, event, window, cx))
                    .on_mouse_move(move |event, window, cx| {
                        let over = !window.default_prevented() && TextSelection::is_selectable_at(event.position, window, cx);
                        hovered.update(cx, |s, cx| s.hover_word(over, cx));
                    })
            })
            .child(
            TextView::new(&view)
                .style(markdown_style(&th, self.variant))
                .markdown_extensions(extensions())
                .selectable(true)
                .when(self.streaming, |v| v.motion(stream_motion()))
                // Jamais d'image chargée (les images passent par `ImagePlaceholder`).
                .image_source(|_| ImageSource::Image(Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Svg, EMPTY_SVG.to_vec()))))
                .link(move |link, _| match link_action(&link.url, task_hook.as_deref()) {
                    LinkAction::Inert => None,
                    _ => Some(link.clone()),
                })
                .link_tooltip(move |url, _, cx| {
                    let tip: SharedString = link_title(url, task_tip.as_deref()).into();
                    let copy = matches!(link_action(url, task_tip.as_deref()), LinkAction::Copy(_)).then(|| copy_tip.clone());
                    AnyView::from(cx.new(|cx| {
                        let observe = copy.as_ref().map(|c| cx.observe(c, |_, _, cx| cx.notify()));
                        LinkTip { tip, copy, _observe: observe }
                    }))
                })
                .on_link_click(move |url, _, _, cx| match link_action(url, task_click.as_deref()) {
                    LinkAction::Copy(url) => copy.update(cx, |c, cx| c.copy(&url, cx)),
                    LinkAction::Open(target) => {
                        if let Some(task) = &task_click {
                            open_file_link(task, &target, cx);
                        }
                    }
                    LinkAction::Inert => {}
                }),
        )
            // Par-dessus le texte, dont le curseur de sélection l'emporterait.
            .when(on_word, |d| d.child(div().absolute().inset_0().cursor_pointer()))
    }
}

/// Image vide : remplace toute image du Markdown (jamais chargée).
const EMPTY_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;

#[cfg(test)]
mod hard_break_tests {
    use super::{hard_breaks, with_breaks_range, without_breaks};

    #[test]
    fn dev_ins_309_un_mot_se_retrouve_malgre_les_sauts_durs() {
        let source = "un\ndeux trois\n\nquatre\ncinq";
        let styled = hard_breaks(source);
        for word in ["un", "deux", "trois", "quatre", "cinq", "deux trois", "trois\n\nquatre"] {
            let at = source.find(word).unwrap();
            assert_eq!(&styled[with_breaks_range(source, at..at + word.len())], word, "{styled:?}");
        }
        assert_eq!(&styled[with_breaks_range(source, 0..source.len())], styled);
        for at in 0..source.len() {
            assert_eq!(without_breaks(source, with_breaks_range(source, at..at + 1).start), at, "aller et retour en {at}");
        }
    }

    /// T02 : « un par ligne » reste une ligne par ligne ; code, listes et tableaux intacts.
    #[test]
    fn un_saut_simple_reste_visible() {
        assert_eq!(hard_breaks("un\ndeux\ntrois"), "un  \ndeux  \ntrois");
        assert_eq!(hard_breaks("para\n\nautre"), "para\n\nautre");
        assert_eq!(hard_breaks("```\nlet a = 1;\nlet b = 2;\n```\nfin"), "```\nlet a = 1;\nlet b = 2;\n```\nfin");
        assert_eq!(hard_breaks("Liste :\n- a\n- b\n1. c"), "Liste :\n- a\n- b\n1. c");
        assert_eq!(hard_breaks("| a | b |\n|---|---|\n| 1 | 2 |"), "| a | b |\n|---|---|\n| 1 | 2 |");
        assert_eq!(hard_breaks("Titre\n====="), "Titre\n=====");
        assert_eq!(hard_breaks("# Titre\nsuite"), "# Titre\nsuite");
        assert_eq!(hard_breaks("déjà  \ncassé\\\nfin"), "déjà  \ncassé\\\nfin");
        assert_eq!(hard_breaks("- item\n  suite de l'item"), "- item  \n  suite de l'item");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_flux_est_lisible_des_le_premier_rendu() {
        let motion = stream_motion();
        assert!(motion.stream_fade().is_zero());
        assert!(motion.stream_fade_stagger().is_zero());
    }

    #[test]
    fn adresses_copiables() {
        assert_eq!(copyable_url("https://example.com/a"), Some("https://example.com/a"));
        assert_eq!(copyable_url("HTTP://x"), Some("HTTP://x"));
        assert_eq!(copyable_url("mailto:a@b.c"), Some("mailto:a@b.c"));
        assert_eq!(copyable_url("mailto:"), None);
        assert_eq!(copyable_url("javascript:alert(1)"), None);
        assert_eq!(copyable_url("https:///chemin"), None);
        assert_eq!(copyable_url(" https://x"), None);
        assert_eq!(copyable_url("https://x\u{202e}y"), None);
        assert_eq!(copyable_url("ftp://x"), None);
        assert_eq!(copyable_url(""), None);
    }

    #[test]
    fn liens_de_fichier_seulement_dans_une_session() {
        assert_eq!(link_action("https://a.b", None), LinkAction::Copy("https://a.b".into()));
        assert_eq!(link_action("src/a.rs:42", None), LinkAction::Inert);
        match link_action("src/a.rs:42", Some("t1")) {
            LinkAction::Open(t) => {
                assert_eq!(t.path, "src/a.rs");
                assert_eq!(t.line, Some(42));
            }
            other => panic!("{other:?}"),
        }
        assert!(link_title("https://a.b", None).ends_with("(copy link)"));
        assert!(link_title("zzz:", None).starts_with("Link not followed"));
    }

    /// Le mot lu à voix haute se surligne dans sa réponse, et la recherche reste par-dessus.
    #[gpui_kit::test]
    fn dev_ins_309_le_mot_lu_se_surligne(cx: &mut gpui_kit::TestAppContext) {
        use crate::thread::reading::{Said, tests::Room};
        use crate::thread::dictation::{self, settings::Reader};
        const REPLY: &str = "Intro.\n\nLe correctif\nest **prêt**.";
        let room = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            Room::new(cx)
        });
        cx.update(|cx| dictation::voice(cx).unwrap().update(cx, |v, cx| v.edit(|s| s.read_aloud.with = Reader::System, cx)));
        cx.run_until_parked();
        let r = cx.read(|cx| reading(cx).unwrap());
        // Le second morceau d'une réponse coupée par une image.
        let from = REPLY.find("Le").unwrap();
        let text: SharedString = hard_breaks(&REPLY[from..]).into();
        let (state, cx) = cx.add_window_view(|_, cx| MarkdownState::new(&text, cx));
        let window = cx.update(|w, _| w.window_handle());
        cx.run_until_parked();
        let shown = |cx: &mut gpui_kit::VisualTestContext| state.read_with(cx, |s, cx| {
            let rendered = s.view.read(cx).rendered_text();
            s.said.as_ref().map(|m| [&m.word, &m.block].map(|r| rendered.as_str()[rendered.range_for_source(r.clone()).unwrap()].to_owned()))
        });
        let read = |row: &str| Some(ReadAloudIn { task: "fil".into(), row: row.to_owned().into(), from });
        state.update(cx, |s, cx| s.follow_reading(&REPLY[from..].into(), read("1"), Default::default(), cx));
        r.update(cx, |r, cx| assert!(r.toggle("fil", "1", REPLY, window, cx)));
        cx.run_until_parked();
        assert_eq!(shown(cx), None, "le premier morceau se lit encore");
        for (word, at) in [("correctif", 10), ("prêt.", 24)] {
            room.hears(Said::Word { run: 1, at }, cx);
            assert_eq!(shown(cx).map(|s| s[0].clone()).as_deref(), Some(word));
        }
        assert!(shown(cx).unwrap()[1].starts_with("Le correctif") && shown(cx).unwrap()[1].contains("prêt"));
        let mark = FindMark { query: "correctif".into(), ordinal: 0, serial: 1 };
        state.update(cx, |s, cx| s.sync(&text, Some(mark), Default::default(), cx));
        assert!(state.read_with(cx, |s, _| s.found.is_some() && s.said.is_some()));
        // Un mot double-cliqué : la lecture reprend là, dans ce morceau.
        state.update(cx, |s, cx| s.view.update(cx, |v, cx| v.select_all(cx)));
        state.update(cx, |s, cx| s.read_from_selection(cx));
        cx.run_until_parked();
        assert!(room.last().contains("Le correctif") && !room.last().contains("Intro"), "{}", room.last());
        assert!(r.update(cx, |r, cx| r.read_from("fil", "1", REPLY.find("prêt").unwrap(), cx)));
        assert!(room.last().contains("prêt") && !room.last().contains("correctif"), "{}", room.last());
        assert!(!r.update(cx, |r, cx| r.read_from("fil", "2", 0, cx)), "une autre réponse ne se lit pas");
        r.update(cx, |r, cx| r.stop(cx));
        cx.run_until_parked();
        assert_eq!(shown(cx), None);
        assert!(state.read_with(cx, |s, _| s.found.is_some()), "la recherche reste");
    }

    const SAID: &str = "Un [lien](https://exemple.test) utile.\n\n- **alpha** `bravo` charlie delta echo\n\n```rust\nlet golf = 1;\n```\n\nfin";

    struct Reply;
    impl Render for Reply {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let read = ReadAloudIn { task: "fil".into(), row: "1".into(), from: 0 };
            // La couche que la fenêtre de l'application pose : elle connaît la sélection.
            div().size_full().child(gpui_kit::base::TextSelectionLayer).child(ChatMarkdown::new("reponse", SAID).read_aloud(Some(read)))
        }
    }

    type Screen = gpui_kit::VisualTestContext;
    type At = gpui_kit::Point<gpui_kit::Pixels>;

    fn press(at: At, count: usize, modifiers: gpui_kit::Modifiers, cx: &mut Screen) {
        cx.simulate_event(gpui_kit::MouseMoveEvent { position: at, modifiers, pressed_button: None });
        for click_count in 1..=count {
            cx.simulate_event(MouseDownEvent { position: at, modifiers, button: MouseButton::Left, click_count, first_mouse: false });
            cx.simulate_event(MouseUpEvent { position: at, modifiers, button: MouseButton::Left, click_count });
        }
        frames(cx);
    }

    fn frames(cx: &mut Screen) {
        for _ in 0..3 { cx.update(|w, cx| w.simulate_next_frame(cx)); cx.run_until_parked(); }
    }

    fn chosen(cx: &mut Screen) -> String { cx.update(|w, cx| TextSelection::selected_text(w, cx)).trim().to_owned() }

    /// Où ce mot est affiché : là où un double-clic le choisit.
    fn place(word: &str, cx: &mut Screen) -> At {
        for (y, x) in (6..260).step_by(9).flat_map(|y| (6..330).step_by(9).map(move |x| (y, x))) {
            let at = gpui_kit::point(px(x as f32), px(y as f32));
            press(at, 2, Default::default(), cx);
            if chosen(cx) == word { return at }
        }
        panic!("{word} n'est pas affiché");
    }

    /// Un clic sur un mot de la réponse lue y reprend la lecture, comme chez T3 Code. Le code, un
    /// lien, du texte qu'on sélectionne et un clic avec une touche ne la déplacent pas.
    #[gpui_kit::test]
    fn dev_ins_309_un_clic_reprend_la_lecture_a_ce_mot(cx: &mut gpui_kit::TestAppContext) {
        use crate::thread::reading::tests::Room;
        use crate::thread::dictation::{self, settings::Reader};
        let room = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            Room::new(cx)
        });
        cx.update(|cx| dictation::voice(cx).unwrap().update(cx, |v, cx| v.edit(|s| s.read_aloud.with = Reader::System, cx)));
        let r = cx.read(|cx| reading(cx).unwrap());
        let (_, cx) = cx.add_window_view(|_, _| Reply);
        let window = cx.update(|w, _| w.window_handle());
        cx.run_until_parked();
        let [link, alpha, charlie, delta, golf] = ["lien", "alpha", "charlie", "delta", "golf"].map(|word| place(word, cx));
        press(delta, 1, Default::default(), cx);
        assert_eq!(room.last(), "", "rien ne se lit");

        r.update(cx, |r, cx| assert!(r.toggle("fil", "1", SAID, window, cx)));
        cx.run_until_parked();
        let whole = room.last();
        assert!(whole.contains("alpha"), "{whole}");
        press(golf, 1, Default::default(), cx);
        press(link, 1, Default::default(), cx);
        press(delta, 1, gpui_kit::Modifiers { platform: true, ..Default::default() }, cx);
        cx.simulate_event(MouseDownEvent { position: alpha, button: MouseButton::Left, click_count: 1, ..Default::default() });
        cx.simulate_event(gpui_kit::MouseMoveEvent { position: charlie, pressed_button: Some(MouseButton::Left), ..Default::default() });
        cx.simulate_event(MouseUpEvent { position: charlie, button: MouseButton::Left, click_count: 1, ..Default::default() });
        frames(cx);
        assert!(chosen(cx).contains("bravo"), "le texte choisi le reste : {}", chosen(cx));
        assert_eq!(room.last(), whole, "aucun de ces clics ne déplace la lecture");

        press(delta, 1, Default::default(), cx);
        assert!(room.last().contains("delta echo") && !room.last().contains("charlie"), "{}", room.last());
        assert_eq!(chosen(cx), "", "le mot n'est pas resté sélectionné");
        r.update(cx, |r, cx| r.pause(cx));
        press(charlie, 1, Default::default(), cx);
        assert!(room.last().contains("charlie delta") && !room.last().contains("bravo"), "{}", room.last());
        assert_eq!(r.read_with(cx, |r, _| r.state("fil", "1")), Some(false), "la pause est levée");
        press(delta, 2, Default::default(), cx);
        assert_eq!(chosen(cx), "delta", "un double-clic sélectionne toujours");
    }
}

#[cfg(test)]
impl Render for MarkdownState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { TextView::new(&self.view) }
}
