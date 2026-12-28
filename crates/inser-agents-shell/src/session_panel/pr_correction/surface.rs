//! US14 · T073 · le rendu de « Préparer une correction ».
//!
//! Dans la fiche : une entrée discrète et le suivi d'une demande partie, en lignes simples.
//! La préparation, elle, s'ouvre dans une surface centrée sur la fenêtre, à la manière de la
//! palette : étroite, sans voile opaque, le fil reste lisible derrière. Elle tient en trois
//! bandes :
//! - l'en-tête : ce que fait l'étape, la PR et la révision en discret, les outils ;
//! - le corps : à l'étape du choix, une ligne par élément (coche, picto d'état, nom ou court
//!   aperçu, provenance), les contrôles puis les retours ; à la relecture, le champ de
//!   l'intention et les sources repliées ; PR déplacée, les deux révisions ;
//! - le pied : la destination en petit sélecteur, puis une seule action, à droite.
//!
//! Un seul accent : la coche. L'action principale est un aplat neutre, jamais la couleur
//! d'accent. La surface tient le clavier (focus piégé, Échap et clic dehors la referment sans
//! rien perdre) et le rend à sa fermeture ; aucune touche n'atteint le fil derrière elle.

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::input::Textarea;
use gpui_kit::{MouseButton, anchored, deferred, point};

use inser_agents_ui::widgets::modal_focus::ModalFocus;

use super::*;

/// Largeur de la surface ; dans une fenêtre étroite, elle garde `EDGE` de chaque côté.
const WIDTH: f32 = 560.0;
const EDGE: f32 = 16.0;
/// Le haut de la surface reste fixe quand son contenu change de hauteur.
const TOP_RATIO: f32 = 0.22;
const TOP_MAX: f32 = 188.0;
/// Le fil reste lisible derrière la surface (le voile de la palette).
const VEIL: f32 = 0.35;

/// Ce que la fiche garde de la surface d'un rendu à l'autre : les lignes à y poser, et le
/// clavier (le sien, et celui à rendre à la fermeture).
#[derive(Default)]
pub(in crate::session_panel) struct Surface {
    /// Posées par [`SessionPanelView::correction_rows`], prises par
    /// [`SessionPanelView::correction_surface`] dans le même rendu.
    lines: Option<(usize, Vec<FixLine>)>,
    keys: Option<ModalFocus>,
    previous: Option<FocusHandle>,
    /// La PR dont la surface est montrée.
    shown: Option<usize>,
}

impl Surface {
    pub(in crate::session_panel) fn clear(&mut self) {
        self.lines = None;
    }

    /// La surface a été dessinée au dernier rendu.
    pub(in crate::session_panel) fn shown(&self) -> bool {
        self.shown.is_some()
    }

    /// Le clavier est dans la surface.
    pub(in crate::session_panel) fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        self.keys.as_ref().is_some_and(|keys| keys.card().contains_focused(window, cx))
    }
}

/// La nature d'une ligne de choix, d'après l'identifiant stable de son élément.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Check,
    Thread,
    Comment,
}

fn item_kind(l: &FixLine) -> ItemKind {
    match &l.action {
        Some(FixAction::Toggle(id)) if id.starts_with("check:") => ItemKind::Check,
        Some(FixAction::Toggle(id)) if id.starts_with("thread:") => ItemKind::Thread,
        _ => ItemKind::Comment,
    }
}

fn is_log(l: &FixLine) -> bool {
    matches!(l.role, FixRole::CheckBox(_)) && l.id.ends_with("-log")
}

impl SessionPanelView {
    /// La surface de préparation est montrée : la fiche temporaire ne se ferme pas sous elle.
    pub(in crate::session_panel) fn correction_surface_open(&self) -> bool {
        self.card.as_ref().is_some_and(|c| c.link.correction_surface.shown())
    }

    /// Referme la surface si elle est montrée (Échap arrivé à la fiche) ; rien n'est perdu.
    pub(in crate::session_panel) fn close_correction_surface(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pr_index) = self.card.as_ref().and_then(|c| c.link.correction_surface.shown) else { return false };
        self.fix_action(pr_index, FixAction::Close, cx);
        true
    }

    /// Les lignes « Correction » sous une PR active de la section « Pull request » : l'entrée
    /// et le suivi d'une demande partie. Ce qui se prépare est confié à la surface.
    pub(in crate::session_panel) fn correction_rows(&mut self, pr_index: usize, readable: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut lines = self.fix_view_lines(pr_index, readable, cx);
        let open = lines.split_off(lines.iter().position(|l| l.role == FixRole::Heading).unwrap_or(lines.len()));
        let rows = lines
            .into_iter()
            .map(|l| if l.role == FixRole::Button { self.fix_entry(pr_index, l, cx) } else { fix_note(l, cx) })
            .collect();
        if !open.is_empty()
            && let Some(card) = &mut self.card
            && card.link.correction_surface.lines.is_none()
        {
            card.link.correction_surface.lines = Some((pr_index, open));
        }
        rows
    }

    /// La surface centrée sur la fenêtre, si une correction est ouverte ; sinon rend le clavier
    /// à qui l'avait. À appeler après le contenu de la fiche, dans le même rendu.
    pub(in crate::session_panel) fn correction_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel_focus = self.focus.clone();
        let card = self.card.as_mut()?;
        let step_changed = std::mem::take(&mut card.link.correction.focus);
        let reading = card.link.correction.reading();
        let state = &mut card.link.correction_surface;
        let Some((pr_index, lines)) = state.lines.take() else {
            if state.shown.take().is_some() {
                let previous = state.previous.take();
                // Le clavier ne revient que s'il était resté dans la surface (ou nulle part).
                if state.holds_focus(window, cx) || window.focused(cx).is_none() {
                    match previous.filter(|previous| previous.is_rendered(window)) {
                        Some(previous) => window.focus(&previous, cx),
                        None => window.focus(&panel_focus, cx),
                    }
                }
            }
            return None;
        };
        if state.shown.replace(pr_index).is_none() {
            state.previous = window.focused(cx);
            state.keys = None;
        }
        let keys = state.keys.get_or_insert_with(|| ModalFocus::new(window, cx));
        let focus = keys.card().clone();
        if step_changed {
            window.focus(&focus, cx);
        }
        // Chaque étape mène à son action ; cocher un élément ou écrire l'intention n'en est pas une.
        let heading = lines.iter().find(|l| l.role == FixRole::Heading).map(|l| l.text().to_string());
        keys.show((heading, reading), window, cx);
        let main = keys.main().clone();
        let editor = card.link.correction.editor.as_ref().map(|(_, input, _)| input.clone());

        let t = *cx.tokens();
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        let top = (height * TOP_RATIO).clamp(EDGE, TOP_MAX);

        // Trois bandes : l'en-tête, le corps, le pied.
        let (mut heading, mut pr, mut tools, mut body, mut foot) = (None, None, Vec::new(), Vec::new(), Vec::new());
        for l in lines {
            match l.role {
                FixRole::Heading => heading = Some(l),
                FixRole::Tool => tools.push(l),
                FixRole::Label if l.id.ends_with("-pr") => pr = Some(l),
                FixRole::Radio(_) | FixRole::Primary | FixRole::Quiet => foot.push(l),
                FixRole::Label if l.id.ends_with("-draft-note") => foot.push(l),
                _ => body.push(l),
            }
        }
        let heading = heading?;
        let name: SharedString = heading.label.clone().into();
        let back = tools.iter().position(|l| l.id.ends_with("-back")).map(|at| tools.remove(at));
        let back = back.map(|l| self.fix_tool(pr_index, l, cx));
        let tools: Vec<AnyElement> = tools.into_iter().map(|l| self.fix_tool(pr_index, l, cx)).collect();
        let tools_width = 8.0 + 26.0 * tools.len() as f32;
        use gpui_kit::Focusable as _;
        let text_focus = editor.as_ref().map(|input| input.focus_handle(cx));
        let body = self.fix_body(pr_index, body, editor, cx);
        let foot = self.fix_foot(pr_index, foot, &main, cx);
        let outside = cx.entity().downgrade();

        let surface = floating(cx)
            .id(SharedString::from(format!("agents-sp-fix-{pr_index}-section")))
            .role(gpui_kit::Role::Dialog)
            .aria_label(name)
            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            .test_support()
            // Les raccourcis du mode Agents ne s'appliquent pas sous une superposition.
            .key_context("AgentsOverlay")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.fix_action(pr_index, FixAction::Close, cx);
                }
            }))
            // GPUI ne remet les caractères au champ qu'après la propagation de la touche.
            // Le contexte AgentsOverlay masque les raccourcis du fil pendant la saisie.
            .on_key_down(move |_, window, cx| {
                if !text_focus.as_ref().is_some_and(|input| input.is_focused(window)) {
                    cx.stop_propagation();
                }
            })
            .relative()
            .w(px(WIDTH.min((width - 2.0 * EDGE).max(0.0))))
            .max_h(px((height - top - EDGE).max(0.0)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .border_color(t.hairline)
            .rounded(px(inser_ui::metrics::PANEL_RADIUS))
            .text_role(typography::MENU_ITEM, cx)
            .text_color(t.fg)
            .child(fix_header(heading, pr, back, tools_width, cx))
            .child(
                div()
                    .id(SharedString::from(format!("agents-sp-fix-{pr_index}-body")))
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
            .children(foot)
            // Les outils viennent en dernier dans l'ordre du clavier : Tab commence par le contenu.
            .child(div().absolute().top(px(12.0)).right(px(12.0)).flex().items_center().gap(px(2.0)).children(tools))
            .focus_trap("agents-sp-fix-trap", &focus);

        Some(
            deferred(
                anchored().position(point(px(0.0), px(0.0))).child(
                    div()
                        .id(SharedString::from(format!("agents-sp-fix-{pr_index}-backdrop")))
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .flex()
                        .items_start()
                        .justify_center()
                        .pt(px(top))
                        .bg(t.thread.opacity(VEIL))
                        // Le clic dehors est absorbé : il referme la surface, sans rien perdre,
                        // et n'atteint ni le fil ni la fiche.
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            outside.update(cx, |this, cx| this.fix_action(pr_index, FixAction::Close, cx)).ok();
                        })
                        .child(surface),
                ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// Le corps : les lignes de l'étape, dans l'ordre. Une ligne de choix porte sur sa rangée
    /// l'action de son journal ; un filet sépare les contrôles des retours.
    fn fix_body(&mut self, pr_index: usize, lines: Vec<FixLine>, editor: Option<Entity<TextareaState>>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut out = Vec::new();
        let mut previous = None;
        let mut lines = lines.into_iter().peekable();
        while let Some(l) = lines.next() {
            match l.role {
                FixRole::CheckBox(on) => {
                    let kind = item_kind(&l);
                    if previous.is_some_and(|before| before == ItemKind::Check) && kind != ItemKind::Check {
                        out.push(div().flex_none().h(px(1.0)).mx(px(8.0)).my(px(6.0)).bg(t.divider).into_any_element());
                    }
                    previous = Some(kind);
                    let log = lines.next_if(is_log);
                    out.push(self.fix_item(pr_index, l, on, kind, log, cx));
                }
                FixRole::Editor => out.extend(editor.clone().map(|input| {
                    div()
                        .id(SharedString::from(l.id.clone()))
                        .flex_none()
                        .mx(px(8.0))
                        .mt(px(8.0))
                        .mb(px(4.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(t.fills().field)
                        .border_1()
                        .border_color(t.hairline)
                        .text_color(t.fg)
                        .child(inser_ui::field::flush_textarea(
                            Textarea::new(&input).appearance(false).aria_label(SharedString::from(l.label.clone())),
                            typography::INPUT,
                            cx,
                        ))
                        .into_any_element()
                })),
                FixRole::Disclosure(open) => out.push(self.fix_disclosure(pr_index, l, open, cx)),
                FixRole::Quote => out.push(fix_quote(l, cx)),
                _ => out.push(fix_text(l, cx)),
            }
        }
        out
    }

    /// Le pied : la destination (ou ce que fera l'action) à gauche, l'abandon et l'action à
    /// droite. Étroit, l'action passe à la ligne et reste à droite.
    fn fix_foot(&mut self, pr_index: usize, lines: Vec<FixLine>, main: &FocusHandle, cx: &mut Context<Self>) -> Option<AnyElement> {
        if lines.is_empty() {
            return None;
        }
        let t = *cx.tokens();
        let (mut options, mut note, mut quiet, mut primary) = (Vec::new(), None, None, None);
        for l in lines {
            match l.role {
                FixRole::Radio(_) => options.push(l),
                FixRole::Primary => primary = Some(l),
                FixRole::Quiet => quiet = Some(l),
                _ => note = Some(l),
            }
        }
        let has_destination = !options.is_empty();
        let lead = if has_destination {
            self.fix_destination(pr_index, options, cx)
        } else {
            match note {
                Some(l) => {
                    let label: SharedString = l.label.into();
                    div()
                        .id(SharedString::from(l.id))
                        .role(gpui_kit::Role::Label)
                        .test_support()
                        .aria_label(label.clone())
                        .text_role(typography::CAPTION, cx)
                        .text_color(t.fg_muted)
                        .child(label)
                        .into_any_element()
                }
                None => div().into_any_element(),
            }
        };
        let quiet = quiet.map(|l| self.fix_quiet(pr_index, l, cx));
        let primary = primary.map(|l| self.fix_primary(pr_index, l, main, cx));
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
                .child(div().flex_1().min_w(px(if has_destination { 258.0 } else { 150.0 })).child(lead))
                .child(div().flex_none().flex().items_center().gap(px(4.0)).children(quiet).children(primary))
                .into_any_element(),
        )
    }

    /// Même sur la même PR, un ancien bouton ne confirme pas une nouvelle lecture.
    fn fix_rendered(&self, pr_index: usize, cx: &App) -> Option<(CorrectionKey, u64, u64)> {
        let card = self.card.as_ref()?;
        let (_, key) = self.fix_key_now(pr_index, cx)?;
        Some((key, card.epoch, card.link.correction.serial))
    }

    pub(super) fn fix_click(&self, pr_index: usize, action: Option<FixAction>, cx: &mut Context<Self>)
        -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static + use<>
    {
        let me = cx.entity().downgrade();
        let expected = self.fix_rendered(pr_index, cx);
        move |_, _, cx| {
            if let Some(action) = action.clone() {
                me.update(cx, |this, cx| {
                    if this.fix_rendered(pr_index, cx) == expected {
                        this.fix_action(pr_index, action, cx);
                    }
                })
                .ok();
            }
        }
    }

    /// Un outil de l'en-tête : icône, nom accessible, infobulle.
    fn fix_tool(&mut self, pr_index: usize, l: FixLine, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        let expected = self.fix_rendered(pr_index, cx);
        let (lucide, size) = if l.id.ends_with("-close") {
            (Lucide::X, 13.0)
        } else if l.id.ends_with("-back") {
            (Lucide::ArrowLeft, 14.0)
        } else {
            (Lucide::RefreshCw, 13.0)
        };
        let action = l.action;
        small(
            l.id.into(),
            lucide,
            size,
            l.label.into(),
            move |_, cx| {
                if let Some(action) = action.clone() {
                    me.update(cx, |this, cx| {
                        if this.fix_rendered(pr_index, cx) == expected {
                            this.fix_action(pr_index, action, cx);
                        }
                    })
                    .ok();
                }
            },
            cx,
        )
    }

    /// Une ligne d'action de la fiche : l'entrée de la correction, le suivi, le rapprochement.
    /// Sans action (la surface est ouverte), l'entrée reste à sa place, marquée, inerte.
    fn fix_entry(&mut self, pr_index: usize, l: FixLine, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = l.label.clone().into();
        let lucide = if l.id.ends_with("-open") { Lucide::Wrench } else { Lucide::RefreshCw };
        let enabled = l.action.is_some();
        gpui_kit::base::Button::new(SharedString::from(l.id))
            .disabled(!enabled)
            .tab_stop(enabled)
            .focusable(enabled)
            .accessibility_label(label.clone())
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
            .on_click(self.fix_click(pr_index, l.action, cx))
            .child(Icon::new(lucide).with_size(px(13.0)))
            .child(div().min_w_0().flex_1().child(label))
            .into_any_element()
    }

    /// Une ligne de choix, sur 30 px : la coche, le picto de sa nature, puis un contrôle par
    /// son nom (« requis » en discret) ou un retour par son aperçu (emplacement et auteur à
    /// droite). Le journal d'un contrôle coché se retire ou se rejoint sur la même rangée.
    fn fix_item(&mut self, pr_index: usize, l: FixLine, on: bool, kind: ItemKind, log: Option<FixLine>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = l.label.clone().into();
        let text: SharedString = l.text().to_string().into();
        let aside: Option<SharedString> = l.detail.clone().map(Into::into);
        let (glyph, tint) = match kind {
            ItemKind::Check => (Lucide::CircleX, t.danger),
            ItemKind::Thread => (Lucide::MessagesSquare, t.fg_muted),
            ItemKind::Comment => (Lucide::MessageCircle, t.fg_muted),
        };
        let check = kind == ItemKind::Check;
        let choice = gpui_kit::base::Button::new(SharedString::from(l.id.clone()))
            .accessibility_label(label)
            .role(gpui_kit::Role::CheckBox)
            .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
            .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring(t.fg_soft)]))
            .flex_1()
            // Étroite, la rangée garde le nom lisible : l'action du journal passe dessous, à droite.
            .min_w(px(146.0))
            .min_h(px(36.0))
            .flex()
            .items_center()
            .justify_start()
            .gap(px(9.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |d| d.bg(t.chrome_hover))
            .on_click(self.fix_click(pr_index, l.action, cx))
            .child(fix_mark(on, cx))
            .child(div().flex_none().text_color(tint).child(Icon::new(glyph).with_size(px(14.0))))
            .child(
                div()
                    .min_w_0()
                    .when(!check, |d| d.flex_1())
                    .truncate()
                    .text_color(if on { t.fg } else { t.fg_soft })
                    .child(text),
            )
            .children(aside.map(|aside| {
                div()
                    .when(check, |d| d.flex_none())
                    .when(!check, |d| d.min_w_0().max_w(px(200.0)).truncate())
                    .text_role(typography::CAPTION, cx)
                    .text_color(t.fg_muted)
                    .child(aside)
            }));
        let log = log.map(|log| {
            let kept = log.role == FixRole::CheckBox(true);
            let state: SharedString = log.text().to_string().into();
            let act: SharedString = log.detail.clone().unwrap_or_default().into();
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pl(px(8.0))
                .pr(px(8.0))
                .text_role(typography::CAPTION, cx)
                .when(kept, |d| d.child(div().text_color(t.fg_muted).child(state)))
                .child(
                    gpui_kit::base::Button::new(SharedString::from(log.id.clone()))
                        .accessibility_label(SharedString::from(log.label.clone()))
                        .role(gpui_kit::Role::CheckBox)
                        .aria_toggled(if kept { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                        .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring_bordered(t.fg_soft)]))
                        .flex_none()
                        .h(px(22.0))
                        .flex()
                        .items_center()
                        .px(px(7.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(t.hairline)
                        .text_color(t.fg_soft)
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                        .on_click(self.fix_click(pr_index, log.action, cx))
                        .child(act),
                )
        });
        div().flex_none().flex().flex_wrap().items_center().justify_end().gap_x(px(4.0)).child(choice).children(log).into_any_element()
    }

    /// La destination : un petit sélecteur à deux segments, un seul choisi.
    fn fix_destination(&mut self, pr_index: usize, options: Vec<FixLine>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let caption = tr("Send to", "Destination");
        let segments: Vec<AnyElement> = options
            .into_iter()
            .map(|l| {
                let on = l.role == FixRole::Radio(true);
                let text: SharedString = l.text().to_string().into();
                let tip: SharedString = l.label.clone().into();
                gpui_kit::base::Button::new(SharedString::from(l.id))
                    .accessibility_label(tip.clone())
                    .role(gpui_kit::Role::RadioButton)
                    .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring(t.fg_soft)]))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .flex_none()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .text_role(typography::BUTTON_SM, cx)
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
                    .when(!on, |d| d.text_color(t.fg_muted).hover(move |d| d.text_color(t.fg)))
                    .on_click(self.fix_click(pr_index, l.action, cx))
                    .child(text)
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(caption))
            .child(
                div()
                    .id(SharedString::from(format!("agents-sp-fix-{pr_index}-destination")))
                    .role(gpui_kit::Role::RadioGroup)
                    .aria_label(caption)
                    .flex_none()
                    .flex()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(t.fills().field)
                    .children(segments),
            )
            .into_any_element()
    }

    /// L'action de l'étape : courte, à droite, en aplat neutre (jamais la couleur d'accent). Le
    /// nombre d'éléments choisis l'accompagne en chiffres. Sans action (rien de choisi,
    /// vérification en cours), elle reste lisible et ne répond pas.
    fn fix_primary(&mut self, pr_index: usize, l: FixLine, main: &FocusHandle, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = l.label.clone().into();
        let visible: SharedString = l.text().to_string().into();
        let count: Option<SharedString> = l.detail.clone().map(Into::into);
        let enabled = l.action.is_some();
        gpui_kit::base::Button::new(SharedString::from(l.id))
            .disabled(!enabled)
            .tab_stop(enabled)
            .focusable(enabled)
            .when(enabled, |b| b.track_focus(main))
            .accessibility_label(label)
            .focus_visible(move |d| d.bg(t.fg).shadow(inser_ui::primitives::focus_ring_on_fill(t.accent, t.raised)))
            .flex_none()
            .h(px(30.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .rounded(px(6.0))
            .text_role(typography::BUTTON_PRIMARY, cx)
            .when(enabled, |d| d.bg(t.fg).text_color(t.raised).cursor_pointer().hover(move |d| d.opacity(0.88)))
            .when(!enabled, |d| d.bg(t.fills().field).text_color(t.fg_muted))
            .on_click(self.fix_click(pr_index, l.action, cx))
            .child(visible)
            .children(count.map(|count| div().text_role(typography::BUTTON_SM.tabular(), cx).opacity(0.8).child(format!("({count})"))))
            .into_any_element()
    }

    /// Une action secondaire du pied, en texte.
    fn fix_quiet(&mut self, pr_index: usize, l: FixLine, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = l.label.clone().into();
        gpui_kit::base::Button::new(SharedString::from(l.id))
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
            .cursor_pointer()
            .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
            .on_click(self.fix_click(pr_index, l.action, cx))
            .child(label)
            .into_any_element()
    }

    /// Le pli des sources : citations, liens et référence.
    fn fix_disclosure(&mut self, pr_index: usize, l: FixLine, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = l.label.clone().into();
        div()
            .flex_none()
            .flex()
            .px(px(4.0))
            .child(
                gpui_kit::base::Button::new(SharedString::from(l.id))
                    .accessibility_label(label.clone())
                    .aria_expanded(open)
                    .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring(t.fg_soft)]))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(26.0))
                    .px(px(4.0))
                    .rounded(px(5.0))
                    .text_role(typography::META, cx)
                    .text_color(t.fg_soft)
                    .cursor_pointer()
                    .hover(move |d| d.text_color(t.fg))
                    .on_click(self.fix_click(pr_index, l.action, cx))
                    .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0)))
                    .child(label),
            )
            .into_any_element()
    }
}

/// La coche d'une ligne : 14 px, la seule touche d'accent de la surface.
fn fix_mark(on: bool, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .size(px(14.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .border_1()
        .when(!on, |d| d.border_color(t.fg_faint))
        .when(on, |d| {
            d.bg(t.fg).border_color(t.fg).text_color(t.raised).child(Icon::new(Lucide::Check).with_size(px(11.0)))
        })
        .into_any_element()
}

/// L'en-tête : le retour s'il y en a un, ce que fait l'étape, puis la PR et la révision en
/// discret. `tools_width` : la place des outils posés par-dessus, à droite.
fn fix_header(l: FixLine, pr: Option<FixLine>, back: Option<AnyElement>, tools_width: f32, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let text: SharedString = l.text().to_string().into();
    let head: Option<SharedString> = l.detail.clone().map(Into::into);
    let lead = if back.is_some() { 8.0 } else { 16.0 };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(50.0))
        .pl(px(lead))
        .pr(px(tools_width + 8.0))
        .children(back)
        .child(
            div()
                .id(SharedString::from(l.id))
                .role(gpui_kit::Role::Heading)
                .test_support()
                .aria_label(SharedString::from(l.label))
                .flex_none()
                .text_role(typography::DIALOG_TITLE, cx)
                .text_color(t.fg)
                .child(text),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(6.0))
                .pt(px(1.0))
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg_muted)
                .children(pr.map(|pr| {
                    let label: SharedString = pr.label.into();
                    div()
                        .id(SharedString::from(pr.id))
                        .role(gpui_kit::Role::Label)
                        .test_support()
                        .aria_label(label.clone())
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().flex_none().child(Icon::new(Lucide::GitPullRequest).with_size(px(12.0))))
                        .child(div().min_w_0().truncate().child(label))
                }))
                .children(head.map(|head| div().flex_none().text_role(typography::CAPTION.tabular(), cx).child(head))),
        )
        .into_any_element()
}

/// Un texte du suivi, dans la fiche, à la marge de ses autres lignes.
fn fix_note(l: FixLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let role = if l.role == FixRole::Status { gpui_kit::Role::Status } else { gpui_kit::Role::Label };
    let label: SharedString = l.label.clone().into();
    let color = if l.alarming { t.danger } else if l.id.ends_with("-stage") { t.fg } else { t.fg_soft };
    div()
        .id(SharedString::from(l.id))
        .role(role)
        .test_support()
        .aria_label(label.clone())
        .min_w_0()
        .px(px(6.0))
        .py(px(2.0))
        .text_role(typography::CAPTION, cx)
        .text_color(color)
        .child(label)
        .into_any_element()
}

/// Un texte du corps de la surface. L'état périmé se lit en deux temps (ce qui s'est passé,
/// les deux révisions) ; la consigne gardée se relit sur deux lignes au plus ; le reste est
/// une note discrète, en rouge si elle bloque.
fn fix_text(l: FixLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let role = if l.role == FixRole::Status { gpui_kit::Role::Status } else { gpui_kit::Role::Label };
    let label: SharedString = l.label.clone().into();
    let base = div().id(SharedString::from(l.id.clone())).role(role).test_support().aria_label(label.clone()).flex_none().min_w_0().px(px(12.0));
    if l.id.ends_with("-stale") {
        let text: SharedString = l.text().to_string().into();
        return base
            .pt(px(10.0))
            .flex()
            .gap(px(10.0))
            // La seule touche de jaune : le signe que la PR a bougé.
            .child(div().flex_none().pt(px(3.0)).text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(14.0))))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_role(typography::BUTTON_PRIMARY, cx).text_color(t.fg).child(text))
                    .children(l.detail.map(|d| div().text_role(typography::META.tabular(), cx).text_color(t.fg_soft).child(SharedString::from(d)))),
            )
            .into_any_element();
    }
    if l.id.ends_with("-stale-note") {
        return base.pl(px(36.0)).pt(px(6.0)).pb(px(10.0)).text_role(typography::META, cx).text_color(t.fg_soft).child(label).into_any_element();
    }
    if l.id.ends_with("-reading") {
        return base
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(30.0))
            .text_role(typography::META, cx)
            .text_color(t.fg_muted)
            .child(crate::ui::spinning("agents-sp-fix-spin", Lucide::RefreshCw, 12.0))
            .child(label)
            .into_any_element();
    }
    if l.id.ends_with("-none") {
        return base.py(px(14.0)).text_role(typography::META, cx).text_color(t.fg_muted).child(label).into_any_element();
    }
    if l.id.ends_with("-intent") {
        // En lecture continue ; le texte exact reste le nom accessible et le champ de la relecture.
        let flowing: SharedString = l.text().lines().map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ").into();
        return base
            .mt(px(4.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .border_t_1()
            .border_color(t.divider)
            .text_role(typography::META, cx)
            .text_color(t.fg_soft)
            .line_clamp(2)
            .text_ellipsis()
            .child(flowing)
            .into_any_element();
    }
    let color = if l.alarming { t.danger } else if l.role == FixRole::Status { t.fg_soft } else { t.fg_muted };
    base.py(px(4.0)).text_role(typography::CAPTION, cx).text_color(color).child(label).into_any_element()
}

/// Les sources exactes de la demande, ligne à ligne : les citations de GitHub en retrait, le
/// long d'un filet, comme du texte cité.
fn fix_quote(l: FixLine, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let rows: Vec<AnyElement> = l
        .label
        .lines()
        .map(|row| match row.strip_prefix('>') {
            Some(quoted) => div()
                .pl(px(8.0))
                .border_l_1()
                .border_color(t.line)
                .text_color(t.fg_soft)
                .child(SharedString::from(quoted.trim_start().to_string()))
                .into_any_element(),
            None if row.trim().is_empty() => div().h(px(6.0)).into_any_element(),
            None => div().text_color(t.fg).child(SharedString::from(row.to_string())).into_any_element(),
        })
        .collect();
    div()
        .id(SharedString::from(l.id))
        .role(gpui_kit::Role::Label)
        .test_support()
        .aria_label(SharedString::from(l.label.clone()))
        .flex_none()
        .mx(px(8.0))
        .my(px(2.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .bg(t.fills().field)
        .max_h(px(220.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .min_w_0()
        .text_role(typography::CAPTION, cx)
        .children(rows)
        .into_any_element()
}
