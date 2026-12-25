//! Panneau du bas : la bande d'onglets reliés de VS Code (Problèmes et son compteur, Références
//! après une recherche, Terminal), les actions de la vue, agrandir et masquer.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::vscode::{self, Codicon};

use super::Shell;
use crate::slots::BottomView;

/// Un onglet de vue ; `first` : au bord de la carte.
fn view_tab(
    shell: &Shell,
    view: BottomView,
    label: &'static str,
    tip: &'static str,
    badge: usize,
    first: bool,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let t = *cx.tokens();
    let w = *cx.workbench();
    let selected = shell.bottom_view == view;
    // Le raccourci de l'info-bulle suit la plateforme (« Ctrl+` », « ⌃` »).
    let tip = SharedString::from(inser_ui::keys::in_text(tip));
    div()
        .id(view.key())
        .role(gpui_kit::Role::Tab)
        .aria_label(label)
        .aria_selected(selected)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h_full()
        .px(px(16.0))
        .text_role(typography::TAB, cx)
        .cursor_pointer()
        .map(|d| {
            if selected {
                d.text_color(w.selected_fg).child(vscode::tab_cap(t.chrome, first, cx))
            } else {
                d.text_color(t.fg_muted).hover(move |s| s.text_color(t.fg))
            }
        })
        .child(div().relative().flex().items_center().gap(px(6.0)).child(label).when(badge > 0, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(18.0))
                    .h(px(18.0))
                    .px(px(5.0))
                    .rounded_full()
                    .bg(w.badge)
                    .text_size(px(10.0))
                    .text_color(w.badge_fg)
                    .child(badge.to_string()),
            )
        }))
        .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
        .on_click(cx.listener(move |this, _, window, cx| match view {
            BottomView::Terminal => this.show_terminal(window, cx),
            _ => this.show_bottom(view, cx),
        }))
        .into_any_element()
}

/// Les vues offertes, dans l'ordre de VS Code : « Références » seulement après une recherche (ou
/// affichée), le terminal en dernier.
fn shown_views(view: BottomView, has_references: bool) -> Vec<BottomView> {
    let mut views = vec![BottomView::Problems];
    if has_references || view == BottomView::References {
        views.push(BottomView::References);
    }
    views.push(BottomView::Terminal);
    views
}

pub fn render(shell: &Shell, _window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    use inser_lsp::{ProblemsView, ReferencesView};
    let t = *cx.tokens();
    let view = shell.bottom_view;
    let (errors, warnings) = ProblemsView::counts(cx);
    let has_references = ReferencesView::has_results(cx);
    let views = shown_views(view, has_references);
    let mut tabs = Vec::with_capacity(views.len());
    for (ix, tab) in views.iter().enumerate() {
        let (label, tip, badge) = match tab {
            BottomView::Terminal => ("Terminal", "Terminal (Ctrl+`)", 0),
            BottomView::Problems => (ProblemsView::tab_label(), ProblemsView::tab_tooltip(), errors + warnings),
            BottomView::References => (ReferencesView::tab_label(), ReferencesView::tab_tooltip(), 0),
        };
        tabs.push(view_tab(shell, *tab, label, tip, badge, ix == 0, cx));
    }
    let title = if view == BottomView::References { ReferencesView::title(cx) } else { None };
    let maximized = shell.bottom_maximized;

    let header = vscode::tab_strip(cx)
        // Liste d'onglets : atteinte par Tab ; ←/→ changent de vue, Entrée ou Espace l'ouvrent.
        .child(
            div()
                .id("bottom-views")
                .role(gpui_kit::Role::TabList)
                .aria_label(tr("Bottom panel views", "Vues du panneau du bas"))
                .track_focus(&shell.bottom_tabs_focus)
                .tab_index(0)
                .flex()
                .flex_none()
                .h_full()
                .items_center()
                .rounded_t(px(vscode::INNER_RADIUS))
                .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                .on_key_down(cx.listener(move |this, e: &gpui_kit::KeyDownEvent, window, cx| {
                    let current = views.iter().position(|v| *v == this.bottom_view).unwrap_or(0);
                    let n = views.len();
                    match e.keystroke.key.as_str() {
                        "left" | "right" => {
                            let step = if e.keystroke.key == "left" { n - 1 } else { 1 };
                            let next = views[(current + step) % n];
                            this.show_bottom(next, cx);
                            window.focus(&this.bottom_tabs_focus, cx);
                        }
                        "enter" | "space" => match this.bottom_view {
                            BottomView::Terminal => this.show_terminal(window, cx),
                            v => this.show_bottom(v, cx),
                        },
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .children(tabs),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .px(px(12.0))
                .text_size(typography::scaled(typography::size::XS, cx))
                .text_color(t.fg_muted)
                .children(title.map(SharedString::from)),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .pr(px(4.0))
                .when(view == BottomView::Terminal, |d| d.child(shell.slots.terminal_tabs.clone()))
                .when(view == BottomView::References && has_references, |d| {
                    d.child(
                        vscode::action("bt-clear-references", Codicon::ClearAll, ReferencesView::clear_label())
                            .focusable()
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(inser_lsp::ClearReferences), cx)),
                    )
                })
                .when(view != BottomView::Problems, |d| d.child(div().flex_none().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(t.hairline)))
                .child(
                    vscode::action(
                        "bt-maximize",
                        if maximized { Codicon::ScreenNormal } else { Codicon::ScreenFull },
                        if maximized { tr("Restore panel size", "Rétablir la taille du panneau") } else { tr("Maximize panel", "Agrandir le panneau") },
                    )
                    .focusable()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_bottom_maximized(cx))),
                )
                .child(
                    vscode::action("bt-hide", Codicon::Close, tr("Hide panel", "Masquer le panneau"))
                        .shortcut("Ctrl+J")
                        .focusable()
                        .on_click(cx.listener(|this, _, window, cx| this.hide_bottom(true, window, cx))),
                ),
        );

    vscode::card(t.chrome, cx)
        .size_full()
        .child(header)
        .child(div().flex_1().min_h_0().child(shell.slots.bottom(view)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_terminal_ferme_la_bande() {
        assert_eq!(shown_views(BottomView::Terminal, false), [BottomView::Problems, BottomView::Terminal]);
        assert_eq!(shown_views(BottomView::References, false), [BottomView::Problems, BottomView::References, BottomView::Terminal]);
        assert_eq!(shown_views(BottomView::Problems, true).len(), 3);
    }
}
