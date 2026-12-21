//! Panneau du bas (features/terminal/TerminalPanel.tsx) : un seul en-tête de 36 px avec les
//! vues (Terminal, Problèmes et son compteur, Références après une recherche), un filet, puis
//! la bande des terminaux (ou le titre des références) et « Masquer le panneau ».

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::primitives::{IconButton, Lucide, count_badge, panel, panel_header};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};

use super::Shell;
use crate::slots::BottomView;

/// Onglet de vue (`h-6`, `px-2`, rayon 6 px) : choisi en `fg`, sinon `fg-muted` qui s'éclaire au survol.
fn view_tab(
    shell: &Shell,
    view: BottomView,
    label: &'static str,
    tip: &'static str,
    badge: Option<usize>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let t = *cx.tokens();
    let selected = shell.bottom_view == view;
    // Le raccourci de l'info-bulle suit la plateforme (« Ctrl+` », « ⌃` »).
    let tip = SharedString::from(inser_ui::keys::in_text(tip));
    div()
        .id(view.key())
        .role(gpui_kit::Role::Tab)
        .aria_label(label)
        .aria_selected(selected)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .text_role(typography::TAB, cx)
        .cursor_pointer()
        .map(|d| if selected { d.text_color(t.fg) } else { d.text_color(t.fg_muted).hover(move |s| s.bg(t.panel_hover).text_color(t.fg)) })
        .child(label)
        .when_some(badge.filter(|n| *n > 0), |d, n| d.child(count_badge(n, cx)))
        .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
        .on_click(cx.listener(move |this, _, window, cx| match view {
            BottomView::Terminal => this.show_terminal(window, cx),
            _ => this.show_bottom(view, window, cx),
        }))
        .into_any_element()
}

/// Les vues offertes : « Références » seulement après une recherche (ou affichée).
fn shown_views(view: BottomView, has_references: bool) -> Vec<BottomView> {
    let mut views = vec![BottomView::Terminal, BottomView::Problems];
    if has_references || view == BottomView::References {
        views.push(BottomView::References);
    }
    views
}

pub fn render(shell: &Shell, _window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = *cx.tokens();
    let view = shell.bottom_view;
    use inser_lsp::{ProblemsView, ReferencesView};
    let (errors, warnings) = ProblemsView::counts(cx);
    let has_references = ReferencesView::has_results(cx);
    let references = if view == BottomView::References { ReferencesView::title(cx) } else { None };
    let is_terminal = view == BottomView::Terminal;

    let views = shown_views(view, has_references);
    let mut tabs = vec![
        view_tab(shell, BottomView::Terminal, "Terminal", "Terminal (Ctrl+`)", None, cx),
        view_tab(shell, BottomView::Problems, ProblemsView::tab_label(), ProblemsView::tab_tooltip(), Some(errors + warnings), cx),
    ];
    if views.contains(&BottomView::References) {
        tabs.push(view_tab(shell, BottomView::References, ReferencesView::tab_label(), ReferencesView::tab_tooltip(), None, cx));
    }

    let header = panel_header(cx)
        .gap(px(8.0))
        .pl(px(6.0))
        .pr(px(4.0))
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
                .items_center()
                .gap(px(2.0))
                .rounded(px(6.0))
                .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                .on_key_down(cx.listener(move |this, e: &gpui_kit::KeyDownEvent, window, cx| {
                    let current = views.iter().position(|v| *v == this.bottom_view).unwrap_or(0);
                    let n = views.len();
                    match e.keystroke.key.as_str() {
                        "left" | "right" => {
                            let step = if e.keystroke.key == "left" { n - 1 } else { 1 };
                            let next = views[(current + step) % n];
                            this.show_bottom(next, window, cx);
                            window.focus(&this.bottom_tabs_focus, cx);
                        }
                        "enter" | "space" => match this.bottom_view {
                            BottomView::Terminal => this.show_terminal(window, cx),
                            v => this.show_bottom(v, window, cx),
                        },
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .children(tabs),
        )
        .child(div().flex_none().w(px(1.0)).h(px(16.0)).bg(t.hairline))
        .map(|d| {
            if is_terminal {
                d.child(div().flex().flex_1().min_w_0().child(shell.slots.terminal_tabs.clone()))
            } else {
                let title = if view == BottomView::References { references.clone() } else { None };
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .text_color(t.fg_muted)
                        .children(title.map(SharedString::from)),
                )
            }
        })
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.0))
                .when(view == BottomView::References && has_references, |d| {
                    d.child(
                        IconButton::new("bt-clear-references", Lucide::Trash, ReferencesView::clear_label())
                            .icon_size(14.0)
                            .focusable()
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(inser_lsp::ClearReferences), cx)),
                    )
                })
                .child(
                    IconButton::new("bt-hide", Lucide::ChevronDown, tr("Hide panel", "Masquer le panneau"))
                        .shortcut("Ctrl+J")
                        .focusable()
                        .on_click(cx.listener(|this, _, window, cx| this.hide_bottom(true, window, cx))),
                ),
        );

    panel(cx)
        .size_full()
        .child(header)
        .child(div().flex_1().min_h_0().child(shell.slots.bottom(view)))
        .into_any_element()
}
