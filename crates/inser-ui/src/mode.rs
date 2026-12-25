//! Le mode de l'application (Agents / Editor). Chaque mode a sa fenêtre (`inser-app`, `windows`) ;
//! les fonctionnalités lisent ici laquelle est devant et si celle des agents est ouverte (ex. : ne
//! sonder le journal d'une mission que si elle peut se voir).
//! Observer avec `cx.observe_global::<AppMode>(..)`.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, FocusHandle, Global, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};
use inser_core::i18n::tr;

use crate::TokensExt;
use crate::actions::{OpenInIde, SwitchToAgents};
use crate::appearance::Surface;
use crate::control::Control;
use crate::primitives::{Lucide, focus_ring, holds_press, tooltip};
use crate::typography::{self, Typography as _};

/// Le mode courant. Absent (exemples autonomes) : on considère le mode Agents actif.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppMode {
    /// La fenêtre Editor est devant, ou l'était en dernier.
    pub editor: bool,
    /// La fenêtre Agents est ouverte, devant ou non.
    agents_open: bool,
}

impl Global for AppMode {}

impl AppMode {
    /// La fenêtre qui passe devant. Celle des agents est alors forcément ouverte ; l'éditeur devant
    /// ne dit rien d'elle, voir [`AppMode::set_agents_open`].
    pub fn set_agents(cx: &mut App, agents: bool) {
        let now = cx.try_global::<AppMode>().copied();
        let next = AppMode { editor: !agents, agents_open: agents || now.is_some_and(|m| m.agents_open) };
        if now != Some(next) {
            cx.set_global(next);
            crate::appearance::paint_surface(if agents { Surface::Agents } else { Surface::Editor }, cx);
        }
    }

    /// La fenêtre Agents s'ouvre ou se ferme.
    pub fn set_agents_open(cx: &mut App, open: bool) {
        let now = cx.try_global::<AppMode>().copied().unwrap_or_default();
        if now.agents_open != open || !cx.has_global::<AppMode>() {
            cx.set_global(AppMode { agents_open: open, ..now });
        }
    }

    /// Vrai si la fenêtre Agents est devant (et quand la coquille ne l'a pas posé).
    pub fn is_agents(cx: &App) -> bool {
        cx.try_global::<AppMode>().is_none_or(|m| !m.editor)
    }

    /// Vrai si la fenêtre Agents est ouverte, même derrière l'éditeur : ce qu'elle montre reste à jour.
    pub fn agents_open(cx: &App) -> bool {
        cx.try_global::<AppMode>().is_none_or(|m| m.agents_open)
    }
}

/// L'icône de l'IDE.
pub const IDE_ICON: Lucide = Lucide::SquareCode;

/// Le nom du bouton qui ouvre l'IDE, et son infobulle.
pub fn open_in_ide_label() -> &'static str {
    tr("Open in IDE", "Ouvrir dans l’IDE")
}

/// Largeur du bouton vers l'autre fenêtre : icône et nom, à la taille de texte de référence, ou
/// l'icône seule.
const NAMED: f32 = 78.0;
const ICON: f32 = Control::MD.size;

/// Ce que prend [`switch`] dans `room` px : l'icône et le nom, ou l'icône faute de place.
pub fn switch_width(room: f32, cx: &App) -> f32 {
    let named = f32::from(typography::scaled(NAMED, cx));
    if named <= room { named } else { ICON }
}

/// Le bouton de barre de titre qui ouvre l'autre fenêtre, ou la ramène devant : Agents depuis l'IDE,
/// et l'IDE depuis Agents quand sa barre latérale, qui porte ce bouton, ne le montre pas.
pub fn switch(to_agents: bool, focus: &FocusHandle, room: f32, cx: &App) -> impl IntoElement + use<> {
    let t = *cx.tokens();
    let (id, name, icon, label) = if to_agents {
        ("mode-agents", "Agents", Lucide::Sparkles, tr("Show Agents", "Afficher Agents"))
    } else {
        ("mode-editor", "IDE", IDE_ICON, open_in_ide_label())
    };
    let tip = if to_agents {
        SharedString::from(crate::keys::in_text(tr("Show Agents (Ctrl+Shift+A)", "Afficher Agents (Ctrl+Maj+A)")))
    } else {
        label.into()
    };
    let width = switch_width(room, cx);
    holds_press(
        div()
            .id(id)
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .track_focus(focus)
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .w(px(width))
            .h(px(Control::MD.size))
            .rounded(px(Control::MD.radius))
            .text_role(typography::TAB, cx)
            .text_color(t.fg_muted)
            .cursor_pointer()
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
            .child(Icon::new(icon).with_size(px(14.)))
            .when(width > ICON, |d| d.child(name))
            .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
            .on_click(move |_, w, cx| {
                let action: Box<dyn gpui_kit::Action> = if to_agents { Box::new(SwitchToAgents) } else { Box::new(OpenInIde) };
                w.dispatch_action(action, cx);
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn la_fenetre_agents_reste_ouverte_derriere_l_editeur(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            // Sans coquille : le mode Agents, visible.
            assert!(AppMode::is_agents(cx) && AppMode::agents_open(cx));
            AppMode::set_agents(cx, false);
            assert!(!AppMode::is_agents(cx) && !AppMode::agents_open(cx));
            AppMode::set_agents(cx, true);
            AppMode::set_agents(cx, false);
            assert!(!AppMode::is_agents(cx) && AppMode::agents_open(cx));
            AppMode::set_agents_open(cx, false);
            assert!(!AppMode::agents_open(cx));
        });
    }
}
