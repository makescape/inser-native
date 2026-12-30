//! L'interrupteur d'une fonction gardée derrière un drapeau du Kernel (mémoire, extensions). Le
//! Kernel ne lit ses drapeaux qu'à son démarrage : la ligne dit ce qui est demandé et ce qui vaut
//! déjà, et propose de redémarrer quand inser peut le faire lui-même.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div, px};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, group, row, toggle_named};
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::flags::Restart;
use super::providers::{inline_panel, said};

/// Ce qui change d'une fonction à l'autre.
#[derive(Clone, Copy)]
pub(super) struct Feature {
    /// Préfixe des identifiants (`memory` : `memory-toggle`, `memory-restart`…).
    pub id: &'static str,
    pub flag: &'static str,
    pub label: fn() -> &'static str,
    /// La phrase sous le libellé quand la fonction vaut ce qui est demandé.
    pub state: fn(bool) -> &'static str,
    /// Le harness qui tourne a la fonction allumée.
    pub enabled: fn(&AgentsStore) -> bool,
    /// À relire une fois le harness redémarré.
    pub reload: fn(&mut AgentsStore, &mut Context<AgentsStore>),
}

pub(super) struct FlagSwitch {
    store: Entity<AgentsStore>,
    feature: Feature,
    restarting: bool,
    _subscription: Subscription,
}

impl FlagSwitch {
    pub(super) fn new(feature: Feature, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.load_flags(false, cx)).detach();
        let _subscription = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, feature, restarting: false, _subscription }
    }

    fn restart_kind(&self, cx: &gpui_kit::App) -> Restart {
        Restart::for_link(self.store.read(cx), AgentsStore::is_real_harness(cx) && cx.try_global::<inser_ui::core::CoreHandle>().is_some())
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.restarting || self.restart_kind(cx) != Restart::Bound {
            return;
        }
        self.restarting = true;
        cx.notify();
        let task = self.store.update(cx, |s, cx| s.restart_harness(cx));
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.restarting = false;
                let reload = this.feature.reload;
                this.store.update(cx, |s, cx| {
                    s.load_flags(true, cx).detach();
                    reload(s, cx);
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for FlagSwitch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let Feature { id, flag, label, state, enabled, .. } = self.feature;
        let s = self.store.read(cx);
        let (enabled, saving) = (enabled(s), s.flags.saving.is_some());
        let view = s.flags.flags.as_ref().and_then(|list| list.iter().find(|f| f.name == flag));
        let next = view.map_or(enabled, |f| f.next);
        let settable = view.is_some_and(|f| f.settable) && !saving && !self.restarting;
        let line = match (enabled, next) {
            (_, on) if on == enabled => state(on),
            (_, true) => tr("Turned on. Restart the harness to apply it.", "Demandé. Relance le harness pour l’appliquer."),
            _ => tr("Turned off. Restart the harness to apply it.", "Éteint au prochain démarrage. Relance le harness pour l’appliquer."),
        };
        let this = cx.entity().downgrade();
        let toggle = toggle_named(gpui_kit::SharedString::from(format!("{id}-toggle")), label(), next, !settable, None, move |on, _, cx| {
            let _ = this.update(cx, |this, cx| this.store.update(cx, |s, cx| s.set_flag(flag, Some(on), cx)).detach());
        }, cx);
        let mut rows = vec![
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(label()))
                        .child(said(format!("{id}-switch-state"), line, t.fg_muted, cx)),
                )
                .child(toggle)
                .into_any_element(),
        ];
        if enabled != next {
            let restart = self.restart_kind(cx);
            rows.push(
                inline_panel(cx)
                    .mt(px(12.0))
                    .child(said(format!("{id}-restart-guidance"), restart.guidance(), t.fg_muted, cx))
                    .when(restart == Restart::Bound, |d| {
                        d.child(
                            div().flex().justify_end().child(
                                Button::new(gpui_kit::SharedString::from(format!("{id}-restart")))
                                    .tone(Tone::Raised)
                                    .label(if self.restarting { tr("Restarting…", "Redémarrage…") } else { tr("Restart harness", "Redémarrer le harness") })
                                    .disabled(self.restarting)
                                    .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                            ),
                        )
                    })
                    .into_any_element(),
            );
        }
        group(rows, cx)
    }
}
