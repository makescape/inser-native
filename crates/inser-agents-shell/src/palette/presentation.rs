//! Présentation commune aux pages de la palette.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText, div, px,
};
use inser_agents::derive::{ago, last_activity, shown_project, shown_title};
use inser_agents::palette::{PaletteAction, PalettePage, SWITCH_SHORTCUT, SessionStatus};
use inser_agents::thread::find::match_ranges;
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::keys::label;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use super::PaletteDialog;

pub(super) fn header(dialog: &PaletteDialog, cx: &Context<PaletteDialog>) -> AnyElement {
    let t = *cx.tokens();
    let left = if dialog.page == PalettePage::Home {
        div().flex().size(px(22.)).items_center().justify_center()
            .child(Icon::new(Lucide::Search).with_size(px(16.)).text_color(t.fg_muted))
            .into_any_element()
    } else {
        let entity = cx.entity();
        div().id("agents-palette-back")
            .role(gpui_kit::Role::Button)
            .aria_label(tr("Back", "Retour"))
            .flex().size(px(22.)).items_center().justify_center()
            .rounded(px(5.)).cursor_pointer().hover(move |d| d.bg(t.chrome_hover))
            .child(Icon::new(Lucide::ArrowLeft).with_size(px(16.)).text_color(t.fg_soft))
            .on_click(move |_, w, cx| entity.update(cx, |p, cx| p.go(PalettePage::Home, String::new(), w, cx)))
            .test_support().into_any_element()
    };
    div().h(px(44.)).flex().flex_none().items_center().gap(px(8.)).px(px(12.))
        .child(left)
        .child(div().flex_1().min_w_0().child(inser_ui::field::bare_input(&dialog.input, typography::INPUT, cx)))
        .into_any_element()
}

fn keycap(key: String, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div().flex().flex_none().items_center().justify_center()
        .min_w(px(18.)).h(px(18.)).px(px(4.)).rounded(px(4.))
        .bg(t.panel_hover).border_1().border_color(t.hairline)
        .text_role(typography::KBD, cx).text_color(t.fg_muted).child(key).into_any_element()
}

fn hint(key: &str, description: &'static str, cx: &App) -> AnyElement {
    div().flex().flex_none().items_center().gap(px(5.))
        .child(keycap(label(key), cx)).child(description).into_any_element()
}

pub(super) fn footer(page: PalettePage, width: f32, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let wide = width >= f32::from(typography::scaled(560., cx));
    let medium = width >= f32::from(typography::scaled(395., cx));
    let mut bar = div().id("agents-palette-footer").flex().flex_none().items_center().gap(px(16.))
        .px(px(14.)).h(px(33.)).border_t_1().border_color(t.hairline).overflow_hidden()
        .text_role(typography::CAPTION, cx).text_color(t.fg_muted).whitespace_nowrap()
        .child(hint("↵", tr("Open", "Ouvrir"), cx));
    bar = match page {
        PalettePage::Home => bar
            .when(wide, |d| d.child(hint(SWITCH_SHORTCUT, tr("Switch session", "Changer de session"), cx)))
            .when(medium, |d| d.child(hint(">", tr("Commands only", "Commandes seules"), cx))),
        PalettePage::Sessions => bar
            .when(medium, |d| d.child(hint("#", tr("All sessions", "Toutes les sessions"), cx)))
            .when(wide, |d| d.child(hint("Ctrl+N", tr("New session", "Nouvelle session"), cx))),
        _ => bar.when(medium, |d| d.child(hint("←", tr("Back", "Retour"), cx))),
    };
    let last = if page == PalettePage::Sessions {
        hint(SWITCH_SHORTCUT, tr("Next", "Suivante"), cx)
    } else {
        hint(tr("esc", "éch."), tr("Close", "Fermer"), cx)
    };
    bar.child(div().flex_1()).child(last).into_any_element()
}

/// Le repli peut changer la longueur d’un mot (œ, accents combinés). Les plages de
/// surbrillance sont en octets du texte original et ne doivent pas se chevaucher.
fn marked(text: &str, query: &str, cx: &App) -> StyledText {
    let mut ranges: Vec<_> = query.split_whitespace().flat_map(|term| match_ranges(text, term)).collect();
    ranges.sort_unstable();
    let mut merged = Vec::<std::ops::Range<usize>>::new();
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut() && last.end >= start {
            last.end = last.end.max(end);
        } else {
            merged.push(start..end);
        }
    }
    let style = HighlightStyle { color: Some(cx.tokens().fg.into()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    StyledText::new(SharedString::from(text.to_string())).with_highlights(merged.into_iter().map(|range| (range, style)))
}

fn section(dialog: &PaletteDialog, i: usize, text: &str) -> &'static str {
    let row = &dialog.rows[dialog.found[i]];
    match dialog.page {
        PalettePage::Home if row.action == PaletteAction::Navigate(PalettePage::Sessions)
            && ((i == 0 && dialog.query.trim().trim_start_matches('#').is_empty()) || (i > 0 && dialog.rows[dialog.found[i - 1]].session.is_some())) => "Sessions",
        PalettePage::Sessions if text.is_empty() => row.status.map_or(row.group, SessionStatus::group),
        PalettePage::Recent => tr("Recently viewed", "Consultées récemment"),
        _ => row.group,
    }
}

pub(super) fn render_row(dialog: &PaletteDialog, i: usize, cx: &Context<PaletteDialog>) -> AnyElement {
    let t = *cx.tokens();
    let entity = cx.entity();
    let row = &dialog.rows[dialog.found[i]];
    let (_, query) = dialog.page.parse(&dialog.query);
    let name = section(dialog, i, query);
    let head = (i == 0 || section(dialog, i - 1, query) != name).then(|| {
        div().id(ElementId::NamedInteger("agents-palette-group".into(), i as u64))
            .role(gpui_kit::Role::Heading).aria_label(name)
            .h(px(24.)).flex().items_center().px(px(15.))
            .text_role(typography::MENU_GROUP_LABEL, cx).text_color(t.fg_muted).child(name)
    });
    let selected = i == dialog.selected;
    let selected_bg = if inser_ui::appearance::studio(cx) { t.selection } else { inser_ui::tokens::mix(t.fg, 0.07, t.selection) };
    let muted = if selected { t.fg_soft } else { t.fg_muted };
    let current = row.status == Some(SessionStatus::Current);
    let marker = match row.status {
        Some(SessionStatus::Waiting) => Some(t.diag_warning),
        Some(SessionStatus::Failed) => Some(t.diag_error),
        Some(SessionStatus::Unread) => Some(t.git_added),
        Some(SessionStatus::Running) => Some(t.accent),
        _ => None,
    };
    let hover = entity.clone();
    let action = row.action.clone();
    let stamp = row.session.as_ref().map(|id| {
        let s = dialog.store.read(cx);
        match row.status {
            Some(SessionStatus::Waiting) => tr("Waiting", "En attente").to_owned(),
            Some(SessionStatus::Current | SessionStatus::Archived | SessionStatus::Failed) =>
                row.status.map_or("", SessionStatus::label).to_owned(),
            _ => ago(last_activity(id, s.logs.get(id).map(|log| log.entries.as_slice())), inser_agents::now_ms()),
        }
    });
    // L'index et le classement restent sur le texte brut de la session.
    let session = row.session.is_some() || super::attention::is_attention(&row.key);
    let shown = if session { shown_title(&row.label) } else { row.label.clone() };
    let hint = row.hint.as_ref().map(|h| if session { shown_project(h) } else { h.clone() });
    let mut description = hint.clone().unwrap_or_default();
    if let Some(status) = row.status {
        description.push_str(" · ");
        description.push_str(status.label());
    }
    let excerpt = row.session.as_ref().and_then(|id| dialog.threads.excerpts.get(id)).map(|hit| {
        let by = if hit.user { tr("You:", "Vous :") } else { tr("Agent:", "Agent :") };
        let line = format!("{by} {}", hit.text);
        if !description.is_empty() {
            description.push_str(" · ");
        }
        description.push_str(&line);
        div().id(ElementId::NamedInteger("agents-palette-excerpt".into(), i as u64))
            .role(gpui_kit::Role::Label).aria_label(line.clone())
            .w_full().truncate().text_role(typography::CAPTION, cx).text_color(muted)
            .child(marked(&line, query, cx)).test_support()
    });
    let line = div().id(ElementId::NamedInteger("agents-palette-row".into(), i as u64))
        .role(gpui_kit::Role::Button).aria_label(shown.clone())
        .when(!description.is_empty(), |d| d.aria_description(description))
        .aria_selected(selected)
        .mx(px(7.)).control(Control::XL, (31., 6.), cx)
        .when(excerpt.is_some(), |d| d.h(typography::scaled(49., cx)))
        .flex().items_center().gap(px(10.)).px(px(8.))
        .text_color(if current { t.fg_muted } else { t.fg_soft })
        .cursor_pointer()
        .when(selected, |d| d.bg(selected_bg).text_color(t.fg))
        .on_mouse_move(move |_, _, cx| hover.update(cx, |p, cx| {
            if p.selected != i {
                p.selected = i;
                cx.notify();
            }
        }))
        .on_click(move |_, window, cx| entity.update(cx, |p, cx| p.run(action.clone(), window, cx)))
        .child(
            div().size(px(16.)).flex().flex_none().relative().items_center().justify_center()
                .text_color(muted).child(PaletteDialog::row_icon(row, cx))
                .when_some(marker, |d, color| d.child(
                    div().absolute().bottom(px(-2.)).right(px(-2.)).size(px(8.)).rounded_full()
                        .bg(color).border_1().border_color(if selected { selected_bg } else { t.raised })
                )),
        )
        .child(
            div().min_w_0().flex_1().flex().flex_col().overflow_hidden()
                .child(div().min_w_0().flex().items_center().gap(px(9.)).overflow_hidden()
                    .child(div().min_w_0().truncate()
                        .when(marker.is_some(), |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(marked(&shown, query, cx)))
                    .when(row.session.is_some() || matches!(row.action, PaletteAction::OpenFile { .. }), |d| {
                        d.when_some(hint.as_ref(), |d, hint| d.child(
                            div().min_w_0().max_w(gpui_kit::relative(0.5)).truncate()
                                .text_role(typography::CAPTION, cx).text_color(muted)
                                .child(marked(hint, query, cx)),
                        ))
                    }))
                .children(excerpt),
        )
        .when_some(stamp, |d, text| d.child(
            div().flex_none().text_role(typography::CAPTION.tabular(), cx)
                .text_color(if row.status == Some(SessionStatus::Waiting) { t.diag_warning } else { muted })
                .child(text),
        ))
        .when(row.session.is_none() && !matches!(row.action, PaletteAction::OpenFile { .. }), |d| {
            if let Some(hint) = &hint {
                if matches!(row.action, PaletteAction::OpenSettings(_)) {
                    d.child(div().text_role(typography::CAPTION, cx).text_color(muted).child(hint.clone()))
                } else {
                    d.child(keycap(hint.clone(), cx))
                }
            } else if matches!(row.action, PaletteAction::Navigate(_)) {
                d.child(Icon::new(Lucide::ChevronRight).with_size(px(14.)).text_color(t.fg_muted))
            } else {
                d
            }
        })
        .test_support();
    div().children(head).child(line).into_any_element()
}
