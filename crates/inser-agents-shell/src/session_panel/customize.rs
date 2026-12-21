//! Les préférences sont communes aux sessions, le mode de personnalisation reste local à la fiche.

use inser_agents::review::panel::SectionEdit;

use super::*;

impl SessionPanelView {
    pub(super) fn set_customizing(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            card.customizing = open;
            cx.notify();
        }
    }

    pub(super) fn customize(&self, cx: &App) -> Vec<AnyElement> {
        let sections = self.panel.read(cx).sections.clone();
        let items = sections.read(cx).items();
        let t = *cx.tokens();
        let mut rows = vec![note(tr("For all sessions", "Pour toutes les sessions"), t.fg_muted, cx)];
        for (i, &(section, shown)) in items.iter().enumerate() {
            let name = section.label();
            let switch = sections.clone();
            let toggle = div()
                .id(SharedString::from(format!("agents-sp-toggle-{section:?}")))
                .test_support()
                .role(gpui_kit::Role::CheckBox)
                .aria_label(name)
                .aria_toggled(if shown { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                .flex()
                .min_w_0()
                .flex_1()
                .items_center()
                .gap(px(8.))
                .px(px(6.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |d| d.bg(t.chrome_hover))
                .on_click(move |_, _, cx| switch.update(cx, |p, cx| p.edit(SectionEdit::Toggle(section), cx)))
                .child(
                    div()
                        .size(px(14.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(t.fg_faint)
                        .when(shown, |d| {
                            d.bg(t.accent).border_color(t.accent).text_color(t.on_accent).child(Icon::new(Lucide::Check).with_size(px(11.)))
                        }),
                )
                .child(div().min_w_0().truncate().text_color(t.fg_soft).child(name));
            let arrow = |up| {
                let (lucide, label, action) = if up {
                    (Lucide::ChevronUp, tr_format!("Move {name} up", "Monter {name}"), SectionEdit::Up(section))
                } else {
                    (Lucide::ChevronDown, tr_format!("Move {name} down", "Descendre {name}"), SectionEdit::Down(section))
                };
                let prefs = sections.clone();
                small(
                    format!("agents-sp-move-{section:?}-{up}").into(),
                    lucide,
                    14.,
                    label.into(),
                    move |_, cx| prefs.update(cx, |p, cx| p.edit(action, cx)),
                    cx,
                )
            };
            let empty = || div().flex_none().size(px(24.)).into_any_element();
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .child(toggle)
                    .child(if i == 0 { empty() } else { arrow(true) })
                    .child(if i + 1 == items.len() { empty() } else { arrow(false) })
                    .into_any_element(),
            );
        }
        let reset = row(
            "agents-sp-reset",
            Lucide::RotateCcw,
            tr("Restore defaults", "Rétablir les valeurs par défaut"),
            None,
            None,
            Some(Box::new(move |_, cx| sections.update(cx, |p, cx| p.edit(SectionEdit::Reset, cx)))),
            cx,
        );
        vec![
            div()
                .mx(px(10.))
                .flex()
                .flex_none()
                .flex_col()
                .border_t_1()
                .border_color(t.hairline)
                .pt(px(8.))
                .children(rows)
                .child(div().mt(px(6.)).pt(px(6.)).border_t_1().border_color(t.hairline).child(reset))
                .into_any_element(),
        ]
    }
}
