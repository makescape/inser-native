//! La mise à jour du harness, à la manière de Daiza (`machine-update.tsx`, `update-screen.tsx`) :
//! la pastille au pied de la barre latérale (une version prête, ou qui se télécharge) et son
//! panneau (version, notes, « Redémarrer pour mettre à jour »), puis l'écran de mise à jour sur
//! le panneau central, de l'appui jusqu'au nouveau harness. L'état est celui du modèle global
//! [`HarnessUpdateModel`] ; ces vues ne font que le montrer.

use inser_ui::control::{Control, ControlStyle as _};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::{ObservedElement, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, Bounds, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, anchored, canvas, deferred, div, point, px, relative,
};
use inser_agents::harness::update::{
    HarnessUpdateModel, Outcome, Phase, Pill, listed_notes, percent, pill, published, restart_label, running_sentence,
};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, Tone};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

/// Largeur de la barre de l'écran (px).
const BAR: f32 = 240.0;
/// Largeur du panneau de la pastille (px).
const PANEL: f32 = 300.0;

/// L'écran de mise à jour est-il montré (à la place du panneau central) ?
pub fn screen_shown(cx: &mut App) -> bool {
    HarnessUpdateModel::global(cx).read(cx).screen.is_some()
}

/// Une barre de progression déterminée : `value` de 0 à 1 sur `width` px.
pub(crate) fn bar(id: &'static str, value: f32, width: f32, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .id(id)
        .role(gpui_kit::Role::ProgressIndicator)
        .aria_label(tr("Update progress", "Progression de la mise à jour"))
        .aria_value(tr_format!("{}%", "{} %", (value.clamp(0.0, 1.0) * 100.0).round()))
        .flex_none()
        .h(px(4.0))
        .w(px(width))
        .overflow_hidden()
        .rounded_full()
        .bg(t.hairline)
        .child(div().h_full().w(relative(value.clamp(0.0, 1.0))).rounded_full().bg(t.fg_muted))
        .into_any_element()
}

/// Les notes d'une version dans le panneau d'une pastille : six au plus, puis « et N autres » ;
/// `prefix` nomme les éléments (`<prefix>-notes`, `<prefix>-note`).
pub(crate) fn notes_list(prefix: &'static str, notes: &[String], cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let (shown, rest) = listed_notes(notes);
    if shown.is_empty() {
        return div()
            .text_role(typography::DESCRIPTION, cx)
            .text_color(t.fg_muted)
            .child(tr("No notes for this release.", "Aucune note pour cette version."))
            .into_any_element();
    }
    div()
        .id(SharedString::from(format!("{prefix}-notes")))
        .role(gpui_kit::Role::List)
        .aria_label(tr("Release notes", "Notes de la version"))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_role(typography::DESCRIPTION, cx)
        .text_color(t.fg_soft)
        .children(shown.iter().enumerate().map(|(i, note)| {
            div()
                .id(gpui_kit::ElementId::NamedInteger(SharedString::from(format!("{prefix}-note")), i as u64))
                .role(gpui_kit::Role::ListItem)
                .aria_label(SharedString::from(note.clone()))
                .flex()
                .min_w_0()
                .gap(px(6.0))
                .child(div().flex_none().text_color(t.fg_faint).child("·"))
                .child(div().min_w_0().truncate().child(note.clone()))
        }))
        .when_some(rest, |d, rest| d.child(div().text_color(t.fg_muted).child(rest)))
        .into_any_element()
}

/// Le bleu d'une mise à jour prête, celui de Grok Bot : une information, pas un avertissement.
/// Le même dans chaque thème, et sans lien avec l'accent choisi.
const UPDATE: u32 = 0x1680f3;
const UPDATE_HOVER: u32 = 0x126fd4;

/// Le côté du bouton de mise à jour, au pied de la barre latérale.
pub(crate) const BUTTON: f32 = 28.0;

/// Le bouton d'une mise à jour, à droite de la roue crantée : rond, l'icône seule. Prête : bleu, le
/// nuage en blanc. En cours : neutre, une roue qui tourne. Ce qu'il en est se lit au survol.
/// `bounds` reçoit sa place (un panneau s'ancre dessus). Le clic est à poser par l'appelant.
pub(crate) fn round_button(
    id: &'static str,
    pill: &Pill,
    open: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    cx: &App,
) -> ObservedElement<gpui_kit::Stateful<gpui_kit::Div>> {
    let t = *cx.tokens();
    let name = match &pill.detail {
        Some(detail) => format!("{} {detail}", pill.label),
        None => pill.label.clone(),
    };
    let hint = name.clone();
    let icon = Icon::new(if pill.ready { Lucide::CloudDownload } else { Lucide::LoaderCircle }).with_size(px(16.0));
    div()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(name)
        .aria_expanded(open)
        .relative()
        .size(px(BUTTON))
        .rounded_full()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        // Le clic ne prend pas le clavier : fenêtre fermée, le brouillon garde son curseur.
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, _| window.prevent_default())
        .when(!open, |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(hint.clone(), w, cx)))
        .map(|d| {
            if pill.ready {
                d.text_color(gpui_kit::white())
                    .bg(gpui_kit::rgb(if open { UPDATE_HOVER } else { UPDATE }))
                    .hover(|s| s.bg(gpui_kit::rgb(UPDATE_HOVER)))
                    .child(icon)
            } else {
                d.text_color(t.fg_muted)
                    .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    .child(inser_ui::primitives::spin(icon, std::time::Duration::from_millis(1500)))
            }
        })
        .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0())
}

/// Le panneau d'une pastille, ancré au-dessus d'elle (`at` : sa place).
pub(crate) fn popup(at: Bounds<Pixels>, panel: AnyElement) -> impl IntoElement {
    deferred(
        anchored()
            .position(point(at.origin.x, at.origin.y))
            .offset(point(px(0.0), px(-6.0)))
            .anchor(Anchor::BottomLeft)
            .snap_to_window_with_margin(px(8.0))
            .child(panel),
    )
    .with_priority(1)
}

/// Ce que le bouton du harness montre. Rien pendant un écran de mise à jour, ni quand Inser a la
/// sienne : son redémarrage prend aussi le harness, un seul bouton suffit.
pub(crate) fn shown(cx: &mut App) -> Option<Pill> {
    if screen_shown(cx) || crate::app_update::screen_shown(cx) || crate::app_update::shown(cx).is_some() {
        return None;
    }
    HarnessUpdateModel::global(cx).read(cx).status.as_ref().and_then(pill)
}

/// La pastille de la barre latérale et son panneau.
pub struct UpdatePill {
    model: Entity<HarnessUpdateModel>,
    store: Entity<AgentsStore>,
    open: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    _observe: [Subscription; 2],
}

impl UpdatePill {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = HarnessUpdateModel::global(cx);
        let store = AgentsStore::global(cx);
        let observe = [cx.observe(&model, |_, _, cx| cx.notify()), cx.observe(&store, |_, _, cx| cx.notify())];
        Self { model, store, open: false, bounds: Rc::default(), focus: cx.focus_handle(), _observe: observe }
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let m = self.model.read(cx);
        let status = m.status.clone().unwrap_or_default();
        let running = self.store.read(cx).running_turns();
        let release = status.release.clone();
        let title = release.as_ref().map_or_else(|| "Harness".to_owned(), |r| {
            format!("{} {}", inser_agents::harness::update::package_label(&r.build), r.version)
        });
        let date = release.as_ref().and_then(|r| r.published_at.as_deref()).and_then(published);
        let notes = release.as_ref().map(|r| r.notes.clone()).unwrap_or_default();
        let downloading = match status.phase {
            Phase::Downloading { received, total } => Some(percent(received, total)),
            _ => None,
        };
        let label = restart_label(running);
        let caption = |text: String| div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(text);
        inser_ui::primitives::floating(cx)
            .id("harness-update-panel")
            .role(gpui_kit::Role::Dialog)
            .aria_label(tr_format!("Harness update · {title}", "Mise à jour du harness : {title}"))
            .track_focus(&self.focus)
            .occlude()
            .w(px(PANEL))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .text_role(typography::BODY, cx)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.open = false;
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.open = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .child(div().text_role(typography::LABEL, cx).font_weight(gpui_kit::FontWeight::MEDIUM).text_color(t.fg).child(title))
                    .when_some(date, |d, date| d.child(caption(date))),
            )
            .when_some(downloading, |d, at| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(caption(tr_format!("Downloading… {at}%", "Téléchargement… {at} %")))
                        .child(bar("harness-update-panel-bar", at as f32 / 100.0, PANEL - 24.0, cx)),
                )
            })
            .child(notes_list("harness-update", &notes, cx))
            .child(div().h(px(1.0)).bg(t.divider))
            .when_some(running_sentence(running), |d, sentence| {
                d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(sentence))
            })
            .child(
                div().flex().child(
                    Button::new("harness-update-restart")
                        .tone(if running > 0 { Tone::Warn } else { Tone::Raised })
                        .icon(Lucide::RotateCw)
                        .label(label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open = false;
                            cx.notify();
                            HarnessUpdateModel::start(cx);
                        })),
                ),
            )
            .into_any_element()
    }
}

impl Render for UpdatePill {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = shown(cx);
        let Some(pill) = shown else {
            self.open = false;
            return div().into_any_element();
        };
        let open = self.open;
        let popup = open.then(|| popup(self.bounds.get(), self.panel(cx)));
        div()
            .flex_none()
            .child(
                round_button("harness-update-pill", &pill, open, self.bounds.clone(), cx)
                    .on_click(cx.listener(move |this, _, window, cx| this.set_open(!open, window, cx))),
            )
            .children(popup)
            .into_any_element()
    }
}

/// L'écran de mise à jour, sur le panneau central du mode Agents.
pub struct UpdateScreen {
    model: Entity<HarnessUpdateModel>,
    excerpt: ScrollHandle,
    /// L'écran dont l'extrait a été descendu en bas (l'erreur est à la fin du journal).
    scrolled: Option<u64>,
    _observe: Subscription,
}

impl UpdateScreen {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = HarnessUpdateModel::global(cx);
        let observe = cx.observe(&model, |_, _, cx| cx.notify());
        Self { model, excerpt: ScrollHandle::new(), scrolled: None, _observe: observe }
    }
}

/// Bouton cerclé `hairline` de 32 px (ou plein `raised` pour l'action principale).
fn action(id: &'static str, label: &'static str, primary: bool, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let t = *cx.tokens();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .h(px(32.0))
        .flex()
        .items_center()
        .rounded(px(8.0))
        .px(px(12.0))
        .text_role(typography::BUTTON, cx)
        .text_color(t.fg)
        .cursor_pointer()
        .when(primary, |d| d.bg(t.raised))
        .when(!primary, |d| d.border_1().border_color(t.hairline))
        .hover(move |s| s.bg(t.chrome_hover))
        .child(label)
}

impl Render for UpdateScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let m = self.model.read(cx);
        let Some(screen) = m.screen.clone() else { return div().into_any_element() };
        let release = m.status.as_ref().and_then(|s| s.release.clone());
        let title = screen.title();
        let sentence = screen.sentence(release.as_ref());
        let (icon, color) = match &screen.outcome {
            Outcome::Running => (Lucide::CircleArrowUp, t.fg_muted),
            Outcome::Done => (Lucide::CircleCheck, t.git_added),
            Outcome::Failed { .. } => (Lucide::CircleAlert, t.diag_error),
        };
        let failure = match &screen.outcome {
            Outcome::Failed { tail, .. } => Some(tail.clone().filter(|t| !t.trim().is_empty())),
            _ => None,
        };
        if failure.as_ref().is_some_and(Option::is_some) && self.scrolled != Some(screen.id) {
            self.scrolled = Some(screen.id);
            self.excerpt.scroll_to_bottom();
        }
        let body = div()
            .id("harness-update-screen")
            .role(gpui_kit::Role::Group)
            .aria_label(title)
            .w_full()
            .max_w(px(420.0))
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .child(div().text_color(color).child(Icon::new(icon).with_size(px(28.0))))
            .child(
                div()
                    .id("harness-update-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(title)
                    .mt(px(16.0))
                    .text_role(typography::DIALOG_TITLE, cx)
                    .text_color(t.fg)
                    .child(title),
            )
            .child(
                div()
                    .id("harness-update-sentence")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(sentence.clone()))
                    .mt(px(6.0))
                    .text_role(typography::DIALOG_DESCRIPTION, cx)
                    .text_color(t.fg_muted)
                    .child(sentence),
            );
        let body = match failure {
            Some(tail) => body
                .when_some(tail, |d, tail| {
                    d.child(
                        div()
                            .id("harness-update-excerpt")
                            .mt(px(16.0))
                            .w_full()
                            .max_h(px(160.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.excerpt)
                            .rounded(px(6.0))
                            .bg(t.fills().field)
                            .px(px(10.0))
                            .py(px(8.0))
                            .text_left()
                            .text_role(typography::CODE_BLOCK, cx)
                            .text_color(t.fg_soft)
                            .child(inser_ui::text::selectable_text("harness-update-excerpt-text", &tail)),
                    )
                })
                .when(screen.first, |d| d.child(inser_agents_ui::widgets::no_harness::official_package_link(cx)))
                .child(
                    div()
                        .mt(px(16.0))
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.0))
                        .child(action("harness-update-close", tr("Close", "Fermer"), false, cx).on_click(|_, _, cx| HarnessUpdateModel::close(cx)))
                        .when(screen.first, |d| d.child(
                            action("harness-update-install", inser_agents_ui::widgets::no_harness::install_action(), false, cx)
                                .on_click(|_, _, cx| {
                                    HarnessUpdateModel::close(cx);
                                    crate::harness_diagnostic::install_package_from_dialog(cx);
                                }),
                        ))
                        .child(action("harness-update-retry", tr("Retry", "Réessayer"), true, cx).on_click(|_, _, cx| HarnessUpdateModel::retry(cx))),
                ),
            None => body
                .child(div().mt(px(20.0)).child(bar("harness-update-bar", screen.bar(), BAR, cx)))
                .child(
                    div()
                        .id("harness-update-step")
                        .role(gpui_kit::Role::Status)
                        .aria_label(SharedString::from(screen.step_line()))
                        .mt(px(10.0))
                        .text_role(typography::META, cx)
                        .font_features(typography::tabular())
                        .text_color(t.fg_muted)
                        .child(screen.step_line()),
                )
                .when(screen.can_background(), |d| {
                    d.child(
                        div()
                            .id("harness-update-background")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("Continue in background", "Continuer en arrière-plan"))
                            .mt(px(12.0))
                            .control(Control::LG, (28.0, 6.0), cx)
                            .flex()
                            .items_center()
                            .px(px(10.0))
                            .text_role(typography::BUTTON_SM, cx)
                            .text_color(t.fg_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                            .on_click(|_, _, cx| HarnessUpdateModel::background(cx))
                            .child(tr("Continue in background", "Continuer en arrière-plan")),
                    )
                }),
        };
        let panel = div()
            .id("harness-update-panel-central")
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .justify_center()
            .overflow_y_scroll()
            .rounded(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel)
            .p(px(24.0))
            .child(body);
        if screen.leaving {
            panel
                .with_animation(("harness-update-leave", screen.id as usize), Animation::new(Duration::from_millis(300)), |d, at| {
                    d.opacity(1.0 - at)
                })
                .into_any_element()
        } else {
            panel.into_any_element()
        }
    }
}
