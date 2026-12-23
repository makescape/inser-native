//! Le mode de l'application (Agents / Editor), tenu par la coquille (`inser-app`) et lu par les
//! fonctionnalités (ex. : ne sonder le journal d'une mission qu'en mode Agents).
//! Observer avec `cx.observe_global::<AppMode>(..)`.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, FocusHandle, Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_core::i18n::tr;

use crate::actions::{SwitchToAgents, SwitchToEditor};
use crate::control::Control;
use crate::primitives::{Lucide, focus_ring, holds_press, tooltip};
use crate::typography::{self, Typography as _};
use crate::TokensExt;

/// Le mode courant. Absent (exemples autonomes) : on considère le mode Agents actif.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppMode {
    pub editor: bool,
}

impl Global for AppMode {}

impl AppMode {
    /// À appeler par la coquille au démarrage et à chaque changement de mode.
    pub fn set_agents(cx: &mut App, agents: bool) {
        if cx.try_global::<AppMode>().map(|m| m.editor) != Some(!agents) {
            cx.set_global(AppMode { editor: !agents });
        }
    }

    /// Vrai en mode Agents (et quand la coquille ne l'a pas posé).
    pub fn is_agents(cx: &App) -> bool {
        cx.try_global::<AppMode>().is_none_or(|m| !m.editor)
    }
}

/// Les deux onglets partagent un seul arrêt de Tab, celui du mode choisi. Le même focus passe
/// d'une barre latérale à l'autre, ou aux icônes de la barre de titre lorsque la colonne se replie.
pub fn tabs(focus: &FocusHandle, width: Option<f32>, cx: &App) -> impl IntoElement + use<> {
    let t = *cx.tokens();
    let agents = AppMode::is_agents(cx);
    let compact = width.is_none();
    // Studio les garde dans la barre de titre, à la mesure de ses boutons de 24 px.
    let small = compact && crate::appearance::studio(cx);
    let icons = width.is_none_or(|w| px(w) >= typography::scaled(170., cx));
    let select = {
        let focus = focus.clone();
        move |to_agents: bool, w: &mut Window, cx: &mut App| {
            if to_agents == agents {
                return;
            }
            // Cible de cette fenêtre, même si le champ qui avait le focus a disparu entre-temps.
            if to_agents {
                focus.dispatch_action(&SwitchToAgents, w, cx);
            } else {
                focus.dispatch_action(&SwitchToEditor, w, cx);
            }
        }
    };
    let tab = |to_agents: bool, id: &'static str, label: &'static str, icon: Lucide, hint: &'static str| {
        let selected = agents == to_agents;
        let select = select.clone();
        div()
            .id(id)
            .test_support()
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(selected)
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .rounded(px(Control::MD.radius))
            .text_role(typography::TAB, cx)
            .cursor_pointer()
            .when(selected, |d| {
                d.track_focus(focus)
                    .tab_index(0)
                    .bg(t.raised)
                    .text_color(t.fg)
                    .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
            })
            .when(!selected, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
            .when(icons, |d| d.child(Icon::new(icon).with_size(px(14.))))
            .when(!compact, |d| d.child(div().min_w_0().truncate().child(label)))
            .tooltip(move |w, cx| tooltip(if selected { label.into() } else { crate::keys::in_text(hint) }, w, cx))
            .on_click(move |_, w, cx| select(to_agents, w, cx))
            .map(holds_press)
    };
    let agents_tab = tab(true, "mode-agents", "Agents", Lucide::Sparkles,
        tr("Switch to Agents (Ctrl+Shift+A)", "Passer en mode Agents (Ctrl+Maj+A)"));
    let editor_tab = tab(false, "mode-editor", "Editor", Lucide::SquareCode,
        tr("Switch to Editor (Ctrl+Shift+A)", "Passer en mode Editor (Ctrl+Maj+A)"));
    div()
        .id("mode-tabs")
        .test_support()
        .role(Role::TabList)
        .aria_label("Mode")
        .flex()
        .flex_none()
        .items_center()
        .h(px(if small { Control::LG.size } else { Control::XL.size }))
        .when(compact, |d| d.w(px(if small { 56. } else { 64. })))
        .when(!compact, |d| d.w_full())
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(Control::XL.radius))
        .bg(if small { t.fills().field } else if agents || compact { t.panel } else { t.chrome })
        .on_key_down(move |e: &KeyDownEvent, w, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let target = match e.keystroke.key.as_str() {
                "left" | "right" => !agents,
                "home" => true,
                "end" => false,
                _ => return,
            };
            cx.stop_propagation();
            select(target, w, cx);
        })
        .child(agents_tab)
        .child(editor_tab)
}
