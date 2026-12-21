//! La mise à jour d'inser lui-même, avec les mêmes pièces que celle du harness
//! (`harness_update.rs`) : la pastille au pied de la barre latérale (au-dessus de celle du
//! harness) et son panneau (version, date, notes, « Redémarrer inser »), puis l'écran bref
//! « Redémarrage d'inser… » sur le panneau central avant la fermeture. L'état est celui du modèle
//! global [`AppUpdateModel`] ; ces vues ne font que le montrer. Build de développement : le
//! panneau liste les commits de l'upstream à récupérer et propose « Mettre à jour (git pull) »,
//! sans écran de redémarrage (`make dev` relance inser).

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::app_update::{
    AppUpdateModel, Phase, SourceUpdate, commits, dirty_note, percent, pill, pulled_sentence, sources_caption,
};
use inser_agents::harness::update::{published, running_sentence};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, Tone};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use crate::harness_update::{bar, notes_list, pill_button, popup};

/// Largeur du panneau de la pastille (px), comme celui du harness.
const PANEL: f32 = 300.0;

/// L'écran du redémarrage d'inser est-il montré (à la place du panneau central) ?
pub fn screen_shown(cx: &mut App) -> bool {
    AppUpdateModel::global(cx).read(cx).screen.is_some()
}

/// La pastille « Mise à jour d'inser » et son panneau.
pub struct AppUpdatePill {
    model: Entity<AppUpdateModel>,
    store: Entity<AgentsStore>,
    open: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    _observe: [Subscription; 2],
}

impl AppUpdatePill {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = AppUpdateModel::global(cx);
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

    /// Build de développement : les commits de l'upstream à récupérer, et « Mettre à jour (git
    /// pull) ». Le panneau reste ouvert pendant le `git pull` : il en dit l'issue.
    fn sources_panel(&self, sources: SourceUpdate, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let m = self.model.read(cx);
        let phase = m.status.phase.clone();
        let (pulling, error) = (m.pulling || phase == Phase::Installing, m.check_error.clone());
        // Un `git pull` relance inser par make dev : les agents qui tournent s'arrêtent.
        let running = self.store.read(cx).running_turns();
        let title = match (&phase, &sources.pulled) {
            (Phase::Idle, Some(_)) => tr("Inser sources are up to date", "Sources d'Inser à jour").to_owned(),
            _ => tr_format!("Inser update · {}", "Mise à jour d'Inser · {}", commits(sources.behind)),
        };
        let pulled = match (&phase, &sources.pulled) {
            (Phase::Idle, Some(sha)) => Some(pulled_sentence(sha)),
            _ => None,
        };
        let ready = phase == Phase::Ready && !sources.dirty && !pulling;
        let caption = |text: String| div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(text);
        inser_ui::primitives::floating(cx)
            .id("app-update-panel")
            .role(gpui_kit::Role::Dialog)
            .aria_label(tr_format!("Update Inser via Git · {title}", "Mise à jour d'Inser par git : {title}"))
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
                    .child(caption(sources_caption(&sources))),
            )
            .when_some(pulled.clone(), |d, sentence| {
                d.child(div().id("app-update-pulled").role(gpui_kit::Role::Status).aria_label(SharedString::from(sentence.clone())).child(caption(sentence)))
            })
            .when(pulled.is_none(), |d| d.child(notes_list("app-update", &sources.notes, cx)))
            .when(pulled.is_none(), |d| {
                d.child(div().h(px(1.0)).bg(t.divider))
                    .when_some(running_sentence(running), |d, sentence| {
                        d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(sentence))
                    })
                    .when(sources.dirty && error.is_none(), |d| {
                        d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(dirty_note()))
                    })
                    .when_some(error, |d, error| {
                        d.child(
                            div()
                                .id("app-update-pull-error")
                                .role(gpui_kit::Role::Status)
                                .aria_label(SharedString::from(error.clone()))
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.diag_error)
                                .child(error),
                        )
                    })
                    .child(
                        div().flex().child(
                            Button::new("app-update-pull")
                                .tone(if running > 0 { Tone::Warn } else { Tone::Raised })
                                .icon(if pulling { Lucide::LoaderCircle } else { Lucide::GitPullRequestArrow })
                                .label(if pulling { "git pull…" } else { tr("Update (git pull)", "Mettre à jour (git pull)") })
                                .disabled(!ready)
                                .on_click(|_, _, cx| AppUpdateModel::pull(cx)),
                        ),
                    )
            })
            .into_any_element()
    }

    fn panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let status = self.model.read(cx).status.clone();
        if let Some(sources) = status.sources.clone() {
            return self.sources_panel(sources, cx);
        }
        // Redémarrer inser arrête aussi le harness, et ses agents avec lui.
        let running = self.store.read(cx).running_turns();
        let release = status.release.clone();
        let title = release.as_ref().map_or_else(|| "Inser".to_owned(), |r| format!("Inser {}", r.version));
        let date = release.as_ref().and_then(|r| r.published_at.as_deref()).and_then(published);
        let notes = release.as_ref().map(|r| r.notes.clone()).unwrap_or_default();
        let downloading = match status.phase {
            Phase::Downloading { received, total } => Some(percent(received, total)),
            _ => None,
        };
        let ready = status.phase == Phase::Ready;
        let caption = |text: String| div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(text);
        inser_ui::primitives::floating(cx)
            .id("app-update-panel")
            .role(gpui_kit::Role::Dialog)
            .aria_label(tr_format!("Inser update · {title}", "Mise à jour d'Inser : {title}"))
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
                        .child(bar("app-update-panel-bar", at as f32 / 100.0, PANEL - 24.0, cx)),
                )
            })
            .child(notes_list("app-update", &notes, cx))
            .child(div().h(px(1.0)).bg(t.divider))
            .when_some(running_sentence(running), |d, sentence| {
                d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(sentence))
            })
            .child(
                div().flex().child(
                    Button::new("app-update-restart")
                        .tone(if running > 0 { Tone::Warn } else { Tone::Raised })
                        .icon(Lucide::RotateCw)
                        .label(tr("Restart Inser", "Redémarrer Inser"))
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open = false;
                            cx.notify();
                            AppUpdateModel::start(cx);
                        })),
                ),
            )
            .into_any_element()
    }
}

impl Render for AppUpdatePill {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let shown = if m.screen.is_some() { None } else { pill(&m.status) };
        let Some(pill) = shown else {
            self.open = false;
            return div().into_any_element();
        };
        let open = self.open;
        let popup = open.then(|| popup(self.bounds.get(), self.panel(cx)));
        div()
            .pt(px(4.0))
            .child(
                pill_button("app-update-pill", &pill, open, self.bounds.clone(), cx)
                    .on_click(cx.listener(move |this, _, window, cx| this.set_open(!open, window, cx))),
            )
            .children(popup)
            .into_any_element()
    }
}

/// L'écran du redémarrage d'inser, sur le panneau central du mode Agents.
pub struct AppUpdateScreen {
    model: Entity<AppUpdateModel>,
    _observe: Subscription,
}

impl AppUpdateScreen {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = AppUpdateModel::global(cx);
        let observe = cx.observe(&model, |_, _, cx| cx.notify());
        Self { model, _observe: observe }
    }
}

impl Render for AppUpdateScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let m = self.model.read(cx);
        let Some(screen) = m.screen.clone() else { return div().into_any_element() };
        let title = screen.title();
        let sentence = screen.sentence(m.status.release.as_ref());
        let failed = screen.error.is_some();
        let (icon, color) = if failed { (Lucide::CircleAlert, t.diag_error) } else { (Lucide::RotateCw, t.fg_muted) };
        let body = div()
            .id("app-update-screen")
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
                    .id("app-update-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(title)
                    .mt(px(16.0))
                    .text_role(typography::DIALOG_TITLE, cx)
                    .text_color(t.fg)
                    .child(title),
            )
            .child(
                div()
                    .id("app-update-sentence")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(sentence.clone()))
                    .mt(px(6.0))
                    .text_role(typography::DIALOG_DESCRIPTION, cx)
                    .text_color(t.fg_muted)
                    .child(sentence),
            )
            .when(failed, |d| {
                d.child(
                    div().mt(px(16.0)).child(
                        div()
                            .id("app-update-close")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("Close", "Fermer"))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .rounded(px(8.0))
                            .px(px(12.0))
                            .text_role(typography::BUTTON, cx)
                            .text_color(t.fg)
                            .cursor_pointer()
                            .bg(t.raised)
                            .hover(move |s| s.bg(t.chrome_hover))
                            .on_click(|_, _, cx| AppUpdateModel::close(cx))
                            .child(tr("Close", "Fermer")),
                    ),
                )
            })
            .when(!failed, |d| {
                d.child(
                    div()
                        .id("app-update-step")
                        .role(gpui_kit::Role::Status)
                        .aria_label(tr("Closing Inser", "Fermeture d'Inser"))
                        .mt(px(20.0))
                        .text_role(typography::META, cx)
                        .text_color(t.fg_muted)
                        .child(tr("Closing Inser", "Fermeture d'Inser")),
                )
            });
        div()
            .id("app-update-panel-central")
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
            .child(body)
            .into_any_element()
    }
}
