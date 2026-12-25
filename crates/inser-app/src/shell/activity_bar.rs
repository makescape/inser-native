//! Barre d'activités du mode Editor (`activitybarPart.ts`, disposition « Modern UI ») : une vue
//! latérale par icône, les réglages en bas. Le clic sur la vue déjà ouverte replie le panneau
//! (`workbench.activityBar.iconClickBehavior: toggle`).

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::vscode::{self, Codicon};
use inser_ui::workspace::WorkspaceHandle;

use super::Shell;
use crate::slots::SidebarView;

/// Une case de 36 px : fond de 32 px au survol et quand elle est choisie, icône de 24 px.
struct Item {
    id: &'static str,
    icon: Codicon,
    label: &'static str,
    shortcut: &'static str,
    selected: bool,
    badge: usize,
}

fn item(
    item: Item,
    cx: &mut Context<Shell>,
    on_click: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> AnyElement {
    let Item { id, icon, label, shortcut, selected, badge } = item;
    let t = *cx.tokens();
    let w = *cx.workbench();
    let tip = if shortcut.is_empty() { label.to_string() } else { format!("{label} ({})", inser_ui::keys::label(shortcut)) };
    let tip = SharedString::from(tip);
    let fill = div().absolute().top(px(2.0)).left(px(2.0)).size(px(32.0)).rounded(px(vscode::RADIUS_SMALL));
    div()
        .id(id)
        .role(gpui_kit::Role::Tab)
        .aria_label(label)
        .aria_selected(selected)
        .group(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(vscode::ACTIVITY))
        .rounded(px(vscode::RADIUS_SMALL))
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
        .map(|d| if selected { d.text_color(w.selected_fg) } else { d.text_color(t.fg_muted).hover(move |s| s.text_color(t.fg)) })
        .child(if selected { fill.bg(w.selected) } else { fill.group_hover(id, move |s| s.bg(t.chrome_hover)) })
        .child(div().relative().child(Icon::from(icon).with_size(px(24.0))))
        .children(vscode::activity_badge(badge, cx))
        .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
        .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
        .test_support()
        .into_any_element()
}

/// `joined` : le panneau latéral est ouvert, sa carte prolonge celle de la barre.
pub fn render(shell: &Shell, joined: bool, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let shown = shell.sidebar_open && !shell.settings_open;
    let changes = inser_workbench::git::GitHandle::try_get(cx).map_or(0, |git| git.read(cx).changed_count);
    let unsaved = WorkspaceHandle::get(cx).read(cx).dirty.len();
    let views = [
        ("sb-files", Codicon::Files, tr("Explorer", "Explorateur"), "Ctrl+Maj+E", SidebarView::Files, unsaved),
        ("sb-search", Codicon::Search, tr("Search", "Recherche"), "Ctrl+Maj+F", SidebarView::Search, 0),
        ("sb-git", Codicon::SourceControl, tr("Source Control", "Contrôle de code source"), "Ctrl+Maj+G", SidebarView::Git, changes),
        ("sb-remote", Codicon::RemoteExplorer, tr("Remote Explorer", "Explorateur distant"), "", SidebarView::Remote, 0),
    ];
    let mut list = Vec::with_capacity(views.len());
    for (id, icon, label, shortcut, view, badge) in views {
        let selected = shown && shell.sidebar_view == view;
        list.push(item(Item { id, icon, label, shortcut, selected, badge }, cx, move |this, window, cx| this.pick_view(view, window, cx)));
    }
    let settings = item(
        Item {
            id: "st-settings",
            icon: Codicon::SettingsGear,
            label: tr("Settings", "Réglages"),
            shortcut: "Ctrl+,",
            selected: shell.settings_open,
            badge: 0,
        },
        cx,
        |this, window, cx| this.toggle_settings(window, cx),
    );
    let w = *cx.workbench();
    div()
        .id("activity-bar")
        .role(gpui_kit::Role::TabList)
        .aria_label(tr("Activity bar", "Barre d'activités"))
        .flex()
        .flex_none()
        .flex_col()
        .items_center()
        .justify_between()
        .w(px(vscode::ACTIVITY_BAR))
        .h_full()
        .py(px(3.0))
        .bg(cx.tokens().chrome)
        .border_1()
        .border_color(w.surface_border)
        .rounded_l(px(vscode::RADIUS))
        .when(!joined, |d| d.rounded_r(px(vscode::RADIUS)))
        .child(div().flex().flex_col().gap(px(vscode::ACTIVITY_GAP)).children(list))
        .child(settings)
}
