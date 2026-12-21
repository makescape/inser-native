//! US18 · T089 · le rendu de la pile.
//!
//! Dans la fiche : une seule ligne, à la manière de « Préparer une correction… ». Ouverte, la
//! pile se pose dans une surface centrée sur la fenêtre, comme la correction : sans voile
//! opaque, le fil reste lisible derrière. Trois bandes :
//! - l'en-tête, fixe : ce que montre l'étape, la PR, l'âge de la lecture, les outils ;
//! - le corps, qui défile seul : la chaîne se lit de haut en bas le long d'un rail, de la
//!   branche de base à la dernière couche (trait plein : lien confirmé ; tirets : lien déduit ;
//!   pas de trait : lien incertain), une rangée par couche sur une même grille (numéro,
//!   branche et base, état) ; ou l'aperçu d'une opération ;
//! - le pied, fixe : ce que fera l'action, puis une seule action, à droite.
//!
//! Le rouge ne sert qu'à l'état qui bloque, une fois. La surface tient le clavier (focus
//! piégé, Échap et clic dehors la referment sans rien perdre) et le rend à sa fermeture ;
//! aucune touche, aucun clic n'atteint le fil ou la fiche derrière elle.

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::{MouseButton, anchored, deferred, point};

use super::*;

/// Largeur de la surface ; dans une fenêtre étroite, elle garde `EDGE` de chaque côté.
const WIDTH: f32 = 640.0;
const EDGE: f32 = 16.0;
/// Le haut de la surface reste fixe quand son contenu change de hauteur.
const TOP_RATIO: f32 = 0.12;
const TOP_MAX: f32 = 96.0;
/// Le fil reste lisible derrière la surface (le voile de la correction).
const VEIL: f32 = 0.35;
/// La colonne du rail et celle des numéros : la grille des rangées.
const RAIL: f32 = 20.0;
const NUMBER: f32 = 46.0;
const FIGURE: f32 = 76.0;

/// Ce qu'une action de la pile déclenche.
pub type OnStackAction = Rc<dyn Fn(StackUiAction, &mut App)>;

/// La place de la surface dans une fenêtre : largeur, haut, hauteur maximale. Elle tient
/// toujours dans la fenêtre ; son corps défile quand la pile est plus longue.
pub fn surface_frame(width: f32, height: f32) -> (f32, f32, f32) {
    let top = (height * TOP_RATIO).clamp(EDGE, TOP_MAX);
    (WIDTH.min((width - 2.0 * EDGE).max(0.0)), top, (height - top - EDGE).max(0.0))
}

/// Ce que la fiche garde de la surface d'un rendu à l'autre : le clavier (le sien, et celui à
/// rendre à la fermeture) et la carte montrée.
#[derive(Default)]
pub(super) struct SurfaceState {
    focus: Option<FocusHandle>,
    previous: Option<FocusHandle>,
    /// La carte montrée au dernier rendu, et son étape.
    shown: Option<(StackKey, u64)>,
    /// La surface montrait un aperçu.
    preview: bool,
}

struct Sheet {
    key: StackKey,
    step: u64,
    lines: Vec<StackLine>,
}

fn surface_of(cx: &App, entity: gpui_kit::EntityId) -> Option<&SurfaceState> {
    cx.has_global::<StackCards>().then(|| cx.global::<StackCards>().surfaces.get(&entity)).flatten()
}

impl SessionPanelView {
    /// La surface de la pile est montrée : la fiche temporaire ne se ferme pas sous elle.
    pub(in crate::session_panel) fn pr_stack_surface_open(&self, cx: &Context<Self>) -> bool {
        surface_of(cx, cx.entity_id()).is_some_and(|s| s.shown.is_some())
    }

    /// Le clavier est dans la surface (SP-A03 : il appartient à la fiche, comme celui des autres
    /// surfaces).
    pub(crate) fn pr_stack_surface_holds_focus(&self, window: &Window, cx: &Context<Self>) -> bool {
        surface_of(cx, cx.entity_id()).and_then(|s| s.focus.as_ref()).is_some_and(|focus| focus.contains_focused(window, cx))
    }

    /// SP-A03 : une opération de la pile de cette fiche est en cours.
    pub(in crate::session_panel) fn pr_stack_busy(&self, cx: &Context<Self>) -> bool {
        let entity = cx.entity_id();
        cx.try_global::<StackCards>().is_some_and(|g| g.cards.iter().any(|(k, c)| k.entity == entity && c.view.busy))
    }

    /// Referme la surface si elle est montrée (Échap arrivé à la fiche) ; rien n'est perdu.
    pub(in crate::session_panel) fn close_pr_stack_surface(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((key, step)) = surface_of(cx, cx.entity_id()).and_then(|s| s.shown.clone()) else { return false };
        self.pr_stack_action(&key, step, StackUiAction::Close, cx);
        true
    }

    /// La ligne « Pile » sous une PR active de la section « Pull request » : la seule que la
    /// fiche porte. Ouverte, la pile se lit dans la surface.
    pub(crate) fn pr_stack_rows(&mut self, index: usize, active: &ActiveLink, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((key, step, lines)) = self.pr_stack_lines(index, active, cx) else { return Vec::new() };
        let Some(entry) = lines.into_iter().find(|l| l.slot == StackSlot::Entry) else { return Vec::new() };
        let me = cx.entity().downgrade();
        let on_action: OnStackAction = Rc::new(move |action, cx| {
            let _ = me.update(cx, |view, cx| view.pr_stack_action(&key, step, action, cx));
        });
        vec![render_stack_entry(entry, on_action, cx)]
    }

    /// Les lignes de la pile ouverte de cette fiche, si sa PR est toujours liée et lue.
    fn pr_stack_sheet(&mut self, cx: &mut Context<Self>) -> Option<Sheet> {
        let entity = cx.entity_id();
        let open = cx.global::<StackCards>().cards.iter().find(|(k, c)| k.entity == entity && c.view.open).map(|(k, _)| k.pr.clone())?;
        let actives = self.card.as_ref()?.link.resolution().active;
        let (index, active) = actives.iter().enumerate().find(|(_, a)| a.pr.key() == open)?;
        let (key, step, lines) = self.pr_stack_lines(index, active, cx)?;
        lines.iter().any(|l| l.slot == StackSlot::Title).then_some(Sheet { key, step, lines })
    }

    /// La surface centrée sur la fenêtre, si la pile est ouverte ; sinon rend le clavier à qui
    /// l'avait. À appeler après le contenu de la fiche, dans le même rendu.
    pub(in crate::session_panel) fn pr_stack_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entity = cx.entity_id();
        if !cx.has_global::<StackCards>() {
            return None;
        }
        let sheet = self.pr_stack_sheet(cx);
        let (was_shown, focus) = {
            let state = cx.default_global::<StackCards>().surfaces.entry(entity).or_default();
            (state.shown.take(), state.focus.clone())
        };
        let Some(sheet) = sheet else {
            if was_shown.is_some() {
                let previous = cx.default_global::<StackCards>().surfaces.get_mut(&entity).and_then(|s| s.previous.take());
                // Le clavier ne revient que s'il était resté dans la surface (ou nulle part).
                if focus.as_ref().is_some_and(|focus| focus.contains_focused(window, cx)) || window.focused(cx).is_none() {
                    match previous.filter(|previous| previous.is_rendered(window)) {
                        Some(previous) => window.focus(&previous, cx),
                        None => window.focus(&self.focus, cx),
                    }
                }
            }
            return None;
        };
        let focus = focus.unwrap_or_else(|| cx.focus_handle());
        let preview = sheet.lines.iter().any(|l| l.slot == StackSlot::Move);
        let focused = window.focused(cx);
        let lost = focused.is_none();
        let state = cx.default_global::<StackCards>().surfaces.entry(entity).or_default();
        state.focus = Some(focus.clone());
        state.shown = Some((sheet.key.clone(), sheet.step));
        let stepped = std::mem::replace(&mut state.preview, preview) != preview;
        if was_shown.is_none() {
            state.previous = focused;
        }
        // À l'ouverture, au passage de la liste à l'aperçu, ou quand le bouton qui tenait le
        // clavier a disparu : la surface le reprend.
        if was_shown.is_none() || stepped || lost {
            window.focus(&focus, cx);
        }
        let me = cx.entity().downgrade();
        let (key, step) = (sheet.key, sheet.step);
        let on_action: OnStackAction = Rc::new(move |action, cx| {
            let _ = me.update(cx, |view, cx| view.pr_stack_action(&key, step, action, cx));
        });
        render_stack_surface(sheet.lines, &focus, on_action, window, cx)
    }
}

/// L'entrée et, ouverte, la surface : ce que la fiche pose, pour une fixture sans fiche.
pub fn render_stack_lines(mut lines: Vec<StackLine>, focus: &FocusHandle, on_action: OnStackAction, window: &Window, cx: &App) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if let Some(at) = lines.iter().position(|l| l.slot == StackSlot::Entry) {
        out.push(render_stack_entry(lines.remove(at), on_action.clone(), cx));
    }
    out.extend(render_stack_surface(lines, focus, on_action, window, cx));
    out
}

/// L'unique ligne de la fiche : ce qu'est la pile, son état en un mot. Sans action (la
/// surface est ouverte), elle reste à sa place, marquée, inerte.
pub fn render_stack_entry(l: StackLine, on_action: OnStackAction, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = l.label.clone().into();
    let text: SharedString = l.text().to_string().into();
    let status: Option<SharedString> = l.detail.clone().map(Into::into);
    let tint = match l.tone {
        StackTone::Stop => t.danger,
        StackTone::Warn => t.diag_warning,
        _ => t.fg_muted,
    };
    let enabled = l.action.is_some();
    let action = l.action;
    gpui_kit::base::Button::new(SharedString::from(l.id))
        .disabled(!enabled)
        .tab_stop(enabled)
        .focusable(enabled)
        .accessibility_label(label)
        .focus_visible(move |d| d.bg(t.panel).shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_h(px(28.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .text_role(typography::META, cx)
        .when(enabled, |d| d.text_color(t.fg_soft).cursor_pointer().hover(move |d| d.bg(t.chrome_hover).text_color(t.fg)))
        .when(!enabled, |d| d.bg(t.chrome_hover).text_color(t.fg))
        .on_click(move |_, _, cx| {
            if let Some(action) = action {
                on_action(action, cx);
            }
        })
        .child(Icon::new(Lucide::Layers).with_size(px(13.0)))
        .child(div().min_w_0().flex_1().truncate().child(text))
        .children(status.map(|status| div().flex_none().text_role(typography::CAPTION, cx).text_color(tint).child(status)))
        .into_any_element()
}

/// La surface centrée sur la fenêtre et son voile. `None` : rien à montrer (pile repliée).
pub fn render_stack_surface(lines: Vec<StackLine>, focus: &FocusHandle, on_action: OnStackAction, window: &Window, cx: &App) -> Option<AnyElement> {
    let t = *cx.tokens();
    let viewport = window.viewport_size();
    let (width, top, max_height) = surface_frame(f32::from(viewport.width), f32::from(viewport.height));

    // Trois bandes : l'en-tête, le corps, le pied.
    let (mut title, mut metas, mut tools, mut body, mut notes, mut quiet, mut primary) = (None, Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), None);
    for l in lines {
        match l.slot {
            StackSlot::Entry => {}
            StackSlot::Title => title = Some(l),
            StackSlot::Meta => metas.push(l),
            StackSlot::Tool => tools.push(l),
            StackSlot::FootNote => notes.push(l),
            StackSlot::Quiet => quiet.push(l),
            StackSlot::Primary => primary = Some(l),
            _ => body.push(l),
        }
    }
    let title = title?;
    let name: SharedString = title.label.clone().into();
    let stem = title.id.trim_end_matches("-title").to_string();
    let tools: Vec<AnyElement> = tools.into_iter().map(|l| stack_tool(l, on_action.clone(), cx)).collect();
    let tools_width = 8.0 + 26.0 * tools.len() as f32;
    let empty = body.is_empty();
    let body = body_rows(body, cx);
    let foot = stack_foot(notes, quiet, primary, on_action.clone(), cx);
    let (escape, outside) = (on_action.clone(), on_action);

    let surface = floating(cx)
        .id(SharedString::from(format!("{stem}-section")))
        .role(gpui_kit::Role::Dialog)
        .aria_label(name)
        .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
        .test_support()
        // Les raccourcis du mode Agents ne s'appliquent pas sous une superposition.
        .key_context("AgentsOverlay")
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .capture_key_down(move |e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                cx.stop_propagation();
                escape(StackUiAction::Close, cx);
            }
        })
        // Aucune touche n'atteint le fil ni la fiche derrière la surface.
        .on_key_down(|_, _, cx| cx.stop_propagation())
        .relative()
        .w(px(width))
        .max_h(px(max_height))
        .flex()
        .flex_col()
        .overflow_hidden()
        .border_1()
        .border_color(t.hairline)
        .rounded(px(inser_ui::metrics::PANEL_RADIUS))
        .text_role(typography::MENU_ITEM, cx)
        .text_color(t.fg)
        .child(stack_header(title, metas, tools_width, cx))
        .when(!empty, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{stem}-body")))
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(t.hairline)
                    .flex()
                    .flex_col()
                    .px(px(8.0))
                    .py(px(8.0))
                    .children(body),
            )
        })
        .children(foot)
        // Les outils viennent en dernier dans l'ordre du clavier : Tab commence par l'action.
        .child(div().absolute().top(px(12.0)).right(px(12.0)).flex().items_center().gap(px(2.0)).children(tools))
        .focus_trap("agents-sp-stack-trap", focus);

    Some(
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .id(SharedString::from(format!("{stem}-backdrop")))
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_start()
                    .justify_center()
                    .pt(px(top))
                    .bg(t.thread.opacity(VEIL))
                    // Le clic dehors est absorbé : il referme la surface, sans rien perdre, et
                    // n'atteint ni le fil ni la fiche.
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        outside(StackUiAction::Close, cx);
                    })
                    .child(surface),
            ),
        )
        .with_priority(2)
        .into_any_element(),
    )
}

/// Un texte nommé pour l'accessibilité : identifiant, rôle et nom de la ligne.
macro_rules! named {
    ($l:expr) => {
        div()
            .id(SharedString::from($l.id.clone()))
            .role(match $l.role {
                StackRole::Status => gpui_kit::Role::Status,
                StackRole::Heading => gpui_kit::Role::Heading,
                _ => gpui_kit::Role::Label,
            })
            .test_support()
            .aria_label(SharedString::from($l.label.clone()))
    };
}

/// L'en-tête : ce que montre l'étape, puis la PR et la lecture en discret. `tools_width` :
/// la place des outils posés par-dessus, à droite.
fn stack_header(title: StackLine, metas: Vec<StackLine>, tools_width: f32, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let text: SharedString = title.text().to_string().into();
    let metas: Vec<AnyElement> = metas
        .into_iter()
        .map(|l| {
            let text: SharedString = l.text().to_string().into();
            let pr = l.id.ends_with("-pr");
            let busy = l.id.ends_with("-busy");
            let tint = if l.tone == StackTone::Warn { t.diag_warning } else { t.fg_muted };
            named!(l)
                .when(pr, |d| d.min_w_0())
                .when(!pr, |d| d.flex_none())
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_color(tint)
                .when(pr, |d| d.child(div().flex_none().child(Icon::new(Lucide::GitPullRequest).with_size(px(12.0)))))
                .when(busy, |d| d.child(crate::ui::spinning("agents-sp-stack-spin", Lucide::RefreshCw, 11.0)))
                .child(div().min_w_0().truncate().when(l.id.ends_with("-head"), |d| d.text_role(typography::CAPTION.tabular(), cx)).child(text))
                .into_any_element()
        })
        .collect();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(50.0))
        .pl(px(16.0))
        .pr(px(tools_width + 8.0))
        .child(named!(title).flex_none().text_role(typography::DIALOG_TITLE, cx).text_color(t.fg).child(text))
        .child(div().min_w_0().flex_1().flex().items_center().gap(px(10.0)).pt(px(1.0)).text_role(typography::CAPTION, cx).children(metas))
        .into_any_element()
}

/// Un outil de l'en-tête : icône, nom accessible, infobulle.
fn stack_tool(l: StackLine, on_action: OnStackAction, cx: &App) -> AnyElement {
    let (lucide, size) = if l.id.ends_with("-close") { (Lucide::X, 13.0) } else { (Lucide::RefreshCw, 13.0) };
    let action = l.action;
    small(
        l.id.into(),
        lucide,
        size,
        l.label.into(),
        move |_, cx| {
            if let Some(action) = action {
                on_action(action, cx);
            }
        },
        cx,
    )
}

/// Le corps, dans l'ordre des lignes. Chaque couche connaît le lien de la suivante : le rail
/// se prolonge sous elle du même trait.
fn body_rows(lines: Vec<StackLine>, cx: &App) -> Vec<AnyElement> {
    let links: Vec<Option<LinkMark>> = lines.iter().map(|l| l.layer.as_ref().map(|c| c.link)).collect();
    lines
        .into_iter()
        .enumerate()
        .map(|(at, l)| {
            let next = links.get(at + 1).copied().flatten();
            match l.slot {
                StackSlot::Notice | StackSlot::Limit => stack_notice(l, cx),
                StackSlot::Trunk => trunk_row(l, next, cx),
                StackSlot::Layer => layer_row(l, next, cx),
                StackSlot::AsideTitle => aside_title(l, cx),
                StackSlot::Aside => aside_row(l, cx),
                StackSlot::Move => move_row(l, cx),
                StackSlot::Columns | StackSlot::Figure => figure_row(l, cx),
                StackSlot::Files => files_block(l, cx),
                _ => stack_note(l, cx),
            }
        })
        .collect()
}

/// Un avis ou une limite : un picto qui porte la couleur, le texte en clair.
fn stack_notice(l: StackLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let (glyph, tint) = match l.tone {
        StackTone::Stop => (Lucide::CircleAlert, t.danger),
        StackTone::Warn => (Lucide::TriangleAlert, t.diag_warning),
        StackTone::Plain => (Lucide::Check, t.fg_soft),
        StackTone::Quiet => (Lucide::Info, t.fg_muted),
    };
    let text: SharedString = l.text().to_string().into();
    let detail: Option<SharedString> = l.detail.clone().map(Into::into);
    named!(l)
        .flex_none()
        .flex()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(6.0))
        .child(div().flex_none().pt(px(2.0)).text_color(tint).child(Icon::new(glyph).with_size(px(14.0))))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().text_role(typography::META, cx).text_color(t.fg).child(text))
                .children(detail.map(|detail| div().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_soft).child(detail))),
        )
        .into_any_element()
}

/// Un tronçon du rail. Trait plein : la base ou un lien confirmé ; tirets : un lien déduit ;
/// rien : un lien incertain, ou pas de suite. `height` : fixe, sinon il remplit la rangée.
fn rail_segment(link: Option<LinkMark>, height: Option<f32>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let sized = |d: gpui_kit::Div| match height {
        Some(height) => d.flex_none().h(px(height)),
        None => d.flex_1().min_h(px(4.0)),
    };
    match link {
        Some(LinkMark::Base | LinkMark::Confirmed) => sized(div()).w(px(2.0)).bg(t.fg_faint).into_any_element(),
        Some(LinkMark::Deduced) => sized(div())
            .w(px(2.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .children((0..if height.is_some() { 2 } else { 24 }).map(|_| div().flex_none().w(px(2.0)).h(px(3.0)).bg(t.fg_faint)))
            .into_any_element(),
        Some(LinkMark::Uncertain) | None => sized(div()).into_any_element(),
    }
}

/// La colonne du rail d'une rangée : le lien vers le haut, le nœud, le lien vers la suite.
fn rail(above: Option<LinkMark>, node: AnyElement, below: Option<LinkMark>, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .w(px(RAIL))
        .flex()
        .flex_col()
        .items_center()
        .child(rail_segment(above, Some(9.0), cx))
        .child(div().flex_none().h(px(16.0)).flex().items_center().child(node))
        .child(rail_segment(below, None, cx))
        .into_any_element()
}

/// La branche de base, d'où part la chaîne.
fn trunk_row(l: StackLine, next: Option<LinkMark>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let text: SharedString = l.text().to_string().into();
    let node = div().text_color(t.fg_muted).child(Icon::new(Lucide::GitBranch).with_size(px(13.0))).into_any_element();
    named!(l)
        .flex_none()
        .flex()
        .gap(px(8.0))
        .px(px(8.0))
        .child(rail(None, node, next, cx))
        .child(div().min_w_0().flex_1().pt(px(8.0)).pb(px(6.0)).truncate().text_role(typography::META.mono(), cx).text_color(t.fg_soft).child(text))
        .into_any_element()
}

/// Une couche : le nœud d'état sur le rail, puis sur la grille le numéro, la branche (sa
/// base et son lien dessous), l'état et ce qu'elle attend. La couche active est surlignée.
fn layer_row(l: StackLine, next: Option<LinkMark>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let Some(c) = l.layer.clone() else { return stack_note(l, cx) };
    let (glyph, tint) = match c.state {
        StateMark::Passing => (Lucide::CircleCheck, t.git_added),
        StateMark::Failing => (Lucide::CircleX, t.danger),
        StateMark::Pending => (Lucide::Clock, t.fg_muted),
        StateMark::Unknown => (Lucide::CircleDashed, t.fg_muted),
        StateMark::Merged => (Lucide::Check, t.fg_muted),
        StateMark::Closed => (Lucide::Ban, t.danger),
    };
    let state_color = match c.state {
        StateMark::Failing | StateMark::Closed => t.danger,
        StateMark::Merged => t.fg_muted,
        _ => t.fg_soft,
    };
    let link_color = match c.link {
        LinkMark::Deduced | LinkMark::Uncertain => t.diag_warning,
        _ => t.fg_muted,
    };
    let merged = c.state == StateMark::Merged;
    let node = div().text_color(tint).child(Icon::new(glyph).with_size(px(14.0))).into_any_element();
    named!(l)
        .flex_none()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap_x(px(8.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .when(c.active.is_some(), |d| d.bg(t.fills().selected))
        .child(
            div()
                .flex_1()
                .min_w(px(250.0))
                .flex()
                .gap(px(8.0))
                .child(rail(Some(c.link), node, next, cx))
                .child(div().flex_none().w(px(NUMBER)).pt(px(8.0)).text_role(typography::META.tabular(), cx).text_color(t.fg_muted).child(SharedString::from(c.number)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .pt(px(7.0))
                        .pb(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(div().min_w_0().truncate().text_role(typography::BUTTON.mono(), cx).text_color(if merged { t.fg_muted } else { t.fg }).child(SharedString::from(c.head)))
                                .children(c.active.map(|active| {
                                    div()
                                        .flex_none()
                                        .px(px(6.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(t.hairline)
                                        .text_role(typography::CAPTION, cx)
                                        .text_color(t.fg_soft)
                                        .child(SharedString::from(active))
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_x(px(10.0))
                                .text_role(typography::CAPTION, cx)
                                .child(div().min_w_0().truncate().text_color(t.fg_muted).child(SharedString::from(c.base)))
                                .children(c.link_text.map(|link| div().flex_none().text_color(link_color).child(SharedString::from(link)))),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .max_w(px(250.0))
                .pt(px(8.0))
                .pb(px(8.0))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(1.0))
                .child(div().text_role(typography::META, cx).text_color(state_color).child(SharedString::from(c.state_text)))
                .children(c.hold.map(|hold| div().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(SharedString::from(hold)))),
        )
        .into_any_element()
}

/// Le titre des liens mis à part : le seul signe jaune de la liste, dit une fois.
fn aside_title(l: StackLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let text: SharedString = l.text().to_string().into();
    let detail: Option<SharedString> = l.detail.clone().map(Into::into);
    named!(l)
        .flex_none()
        .mt(px(8.0))
        .mx(px(8.0))
        .pt(px(12.0))
        .pb(px(4.0))
        .border_t_1()
        .border_color(t.divider)
        .flex()
        .gap(px(8.0))
        .child(div().flex_none().w(px(RAIL)).pt(px(2.0)).flex().justify_center().text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(14.0))))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(div().text_role(typography::META, cx).text_color(t.fg).child(text))
                .children(detail.map(|detail| div().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(detail))),
        )
        .into_any_element()
}

/// Une relation à corriger, sur la grille des couches : numéro, branche, raison.
fn aside_row(l: StackLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let number: SharedString = l.text().to_string().into();
    let head: Option<SharedString> = l.values.first().cloned().map(Into::into);
    let reason: Option<SharedString> = l.detail.clone().map(Into::into);
    named!(l)
        .flex_none()
        .flex()
        .flex_wrap()
        .gap_x(px(8.0))
        .pl(px(16.0 + RAIL + 8.0))
        .pr(px(16.0))
        .py(px(4.0))
        .child(div().flex_none().w(px(NUMBER)).text_role(typography::META.tabular(), cx).text_color(t.fg_muted).child(number))
        .children(head.map(|head| div().flex_none().max_w(px(200.0)).truncate().text_role(typography::META.mono(), cx).text_color(t.fg).child(head)))
        .children(reason.map(|reason| div().min_w(px(160.0)).flex_1().text_role(typography::META, cx).text_color(t.fg_soft).child(reason)))
        .into_any_element()
}

/// Une note discrète du corps.
fn stack_note(l: StackLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = l.label.clone().into();
    named!(l).flex_none().min_w_0().px(px(12.0)).py(px(4.0)).text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(label).into_any_element()
}

/// Les branches de l'opération : un mot, une branche, et ce qu'elle devient.
fn move_row(l: StackLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let cells: Vec<AnyElement> = l
        .values
        .chunks(2)
        .flat_map(|pair| {
            let word = pair.first().cloned().unwrap_or_default();
            let branch = pair.get(1).cloned().unwrap_or_default();
            [
                div().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(SharedString::from(word)).into_any_element(),
                div()
                    .min_w_0()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .bg(t.fills().field)
                    .text_role(typography::META.mono(), cx)
                    .text_color(t.fg)
                    .child(div().min_w_0().truncate().child(SharedString::from(branch)))
                    .into_any_element(),
            ]
        })
        .collect();
    named!(l).flex_none().flex().flex_wrap().items_center().gap_x(px(8.0)).gap_y(px(6.0)).px(px(12.0)).pt(px(8.0)).pb(px(12.0)).children(cells).into_any_element()
}

/// Une rangée de la grille du diff : ce qui est compté, avant, après. L'en-tête des colonnes
/// est une rangée sans nom.
fn figure_row(l: StackLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let heading = l.slot == StackSlot::Columns;
    let name: SharedString = if heading { SharedString::default() } else { l.text().to_string().into() };
    let last = l.values.len().saturating_sub(1);
    let cells: Vec<AnyElement> = l
        .values
        .iter()
        .enumerate()
        .map(|(at, value)| {
            div()
                .flex_none()
                .w(px(FIGURE))
                .flex()
                .justify_end()
                .when(heading, |d| d.text_role(typography::CAPTION, cx).text_color(t.fg_muted))
                .when(!heading, |d| d.text_role(typography::META.tabular(), cx).text_color(if at == last { t.fg } else { t.fg_muted }))
                .child(SharedString::from(value.clone()))
                .into_any_element()
        })
        .collect();
    named!(l)
        .flex_none()
        .flex()
        .items_center()
        .mx(px(12.0))
        .min_h(px(if heading { 22.0 } else { 30.0 }))
        .when(!heading, |d| d.border_t_1().border_color(t.divider))
        .child(div().min_w_0().flex_1().truncate().text_role(typography::META, cx).text_color(t.fg_soft).child(name))
        .children(cells)
        .into_any_element()
}

/// Les fichiers qui entrent dans le diff ou en sortent.
fn files_block(l: StackLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let title: SharedString = l.text().to_string().into();
    let more: Option<SharedString> = l.detail.clone().map(Into::into);
    let files: Vec<AnyElement> = l
        .values
        .iter()
        .map(|file| div().min_w_0().truncate().text_role(typography::META.mono(), cx).text_color(t.fg_soft).child(SharedString::from(file.clone())).into_any_element())
        .collect();
    named!(l)
        .flex_none()
        .mx(px(12.0))
        .pt(px(10.0))
        .pb(px(6.0))
        .border_t_1()
        .border_color(t.divider)
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().pb(px(2.0)).text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(title))
        .children(files)
        .children(more.map(|more| div().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_muted).child(more)))
        .into_any_element()
}

/// Le pied : ce que fera l'action (ou la suite attendue) à gauche, l'action secondaire et
/// l'action à droite. Étroit, les actions passent à la ligne et restent à droite.
fn stack_foot(notes: Vec<StackLine>, quiet: Vec<StackLine>, primary: Option<StackLine>, on_action: OnStackAction, cx: &App) -> Option<AnyElement> {
    if notes.is_empty() && quiet.is_empty() && primary.is_none() {
        return None;
    }
    let t = *cx.tokens();
    let notes: Vec<AnyElement> = notes
        .into_iter()
        .map(|l| {
            let label: SharedString = l.label.clone().into();
            let tint = if l.tone == StackTone::Quiet { t.fg_muted } else { t.fg_soft };
            named!(l).min_w_0().text_role(typography::CAPTION, cx).text_color(tint).child(label).into_any_element()
        })
        .collect();
    let quiet: Vec<AnyElement> = quiet.into_iter().map(|l| stack_quiet(l, on_action.clone(), cx)).collect();
    let primary = primary.map(|l| stack_primary(l, on_action, cx));
    Some(
        div()
            .flex_none()
            .border_t_1()
            .border_color(t.hairline)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_x(px(12.0))
            .gap_y(px(8.0))
            .px(px(16.0))
            .py(px(12.0))
            .child(div().flex_1().min_w(px(180.0)).flex().flex_col().gap(px(2.0)).children(notes))
            .child(div().flex_none().flex().items_center().gap(px(4.0)).children(quiet).children(primary))
            .into_any_element(),
    )
}

/// L'action de l'étape : courte, à droite, en aplat neutre (jamais la couleur d'accent).
/// Sans action (échange en cours), elle reste lisible et ne répond pas.
fn stack_primary(l: StackLine, on_action: OnStackAction, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = l.label.clone().into();
    let text: SharedString = l.text().to_string().into();
    let enabled = l.action.is_some();
    let action = l.action;
    gpui_kit::base::Button::new(SharedString::from(l.id))
        .disabled(!enabled)
        .tab_stop(enabled)
        .focusable(enabled)
        .accessibility_label(label)
        .focus_visible(move |d| d.bg(t.fg).shadow(inser_ui::primitives::focus_ring_on_fill(t.accent, t.raised)))
        .flex_none()
        .h(px(30.0))
        .flex()
        .items_center()
        .px(px(12.0))
        .rounded(px(6.0))
        .text_role(typography::BUTTON_PRIMARY, cx)
        .when(enabled, |d| d.bg(t.fg).text_color(t.raised).cursor_pointer().hover(move |d| d.opacity(0.88)))
        .when(!enabled, |d| d.bg(t.fills().field).text_color(t.fg_muted))
        .on_click(move |_, _, cx| {
            if let Some(action) = action {
                on_action(action, cx);
            }
        })
        .child(text)
        .into_any_element()
}

/// Une action secondaire du pied, en texte.
fn stack_quiet(l: StackLine, on_action: OnStackAction, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = l.label.clone().into();
    let enabled = l.action.is_some();
    let action = l.action;
    gpui_kit::base::Button::new(SharedString::from(l.id))
        .disabled(!enabled)
        .tab_stop(enabled)
        .focusable(enabled)
        .accessibility_label(label.clone())
        .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring(t.fg_soft)]))
        .flex_none()
        .h(px(28.0))
        .flex()
        .items_center()
        .px(px(10.0))
        .rounded(px(6.0))
        .text_role(typography::BUTTON, cx)
        .text_color(t.fg_muted)
        .when(enabled, |d| d.cursor_pointer().hover(move |d| d.bg(t.chrome_hover).text_color(t.fg)))
        .on_click(move |_, _, cx| {
            if let Some(action) = action {
                on_action(action, cx);
            }
        })
        .child(label)
        .into_any_element()
}
