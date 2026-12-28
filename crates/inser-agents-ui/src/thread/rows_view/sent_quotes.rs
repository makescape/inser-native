//! Une citation admise est lue comme du texte littéral, consigne comprise.

use super::*;
use inser_agents::thread::find::quote_key;
use crate::thread::{excerpt_inbox::current_profile, references::open_sent_source};

pub(super) fn cards(row: &UserRow, env: &RowEnv, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
    let Some(message) = &row.quoted else { return Vec::new() };
    let th = env.th;
    message.quotes.iter().enumerate().map(|(i, quote)| {
        let id = |part: &str| ElementId::Name(format!("sent-quote-{part}{}-{i}", row.id).into());
        let find = |part: &str| env.find_for(&quote_key(i, part, &row.id));
        let label = quote.label();
        let mut open = tr("Open source", "Ouvrir la source").to_string();
        if !quote.title.is_empty() {
            open.push_str(&format!(" · {}", quote.title));
        }
        let (task, seq, profile, version) = (quote.task.clone(), quote.seq, current_profile(cx), quote.version.clone());
        let focus = window.use_keyed_state(id("focus-"), cx, |_, cx| cx.focus_handle().tab_stop(true));
        let source = Button::new(id("source-"))
            .accessibility_label(open.clone())
            .track_focus(focus.read(cx))
            .focus_visible(move |d| d.shadow(vec![focus_ring(th.ring)]))
            .flex().flex_none().items_center().justify_center().size(th.rem(1.5))
            .rounded(px(6.0)).cursor_pointer().hover(move |d| d.bg(th.accent).text_color(th.foreground))
            .tooltip(move |w, cx| tooltip(open.clone(), w, cx))
            .child(Icon::new(Lucide::ExternalLink).with_size(th.rem(0.875)))
            .on_click(move |_, _, cx| open_sent_source(&task, seq, &profile, &version, cx));
        let tall = tall_message(&quote.text) || quote.instruction.as_deref().is_some_and(tall_message);
        let state = window.use_keyed_state(id("expanded-"), cx, |_, _| false);
        let expanded = *state.read(cx) || find("text").is_some() || find("instruction").is_some();
        let literal = |part: &str, text: &str| {
            div().id(id(&format!("{part}-"))).role(gpui_kit::Role::Label).aria_label(text.to_owned())
                .min_w_0().when(!expanded && tall_message(text), |d| d.max_h(th.rem(6.0)).overflow_hidden())
                .child(find_text(id(&format!("value-{part}-")), text.to_owned(), &[], find(part), &th))
                .test_support()
        };
        div().id(id("")).role(gpui_kit::Role::Group).aria_label(label.clone())
            .mt(px(6.0)).flex().flex_col().min_w_0().gap(px(4.0)).border_l(px(2.0))
            .border_color(alpha(th.primary, 0.55)).pl(px(8.0)).text_size(th.text(size::TRANSCRIPT * 0.9))
            .child(div().flex().min_w_0().items_center().gap(px(6.0)).text_color(th.muted_fg)
                .child(div().min_w_0().child(find_text(id("title-"), label, &[], find("title"), &th)))
                .child(source))
            .child(literal("text", &quote.text))
            .when_some(quote.instruction.as_deref(), |d, instruction| {
                d.child(div().text_color(th.muted_fg).child(tr("Instruction", "Consigne")))
                    .child(literal("instruction", instruction))
            })
            .when(tall && find("text").is_none() && find("instruction").is_none(), |d| {
                let more = if expanded { tr("Show less", "Afficher moins") } else { tr("Show full quote", "Afficher toute la citation") };
                d.child(div().flex().justify_end().child(
                    th_button(&th, id("more-"), BtnKind::GhostMuted).aria_label(more).aria_expanded(expanded)
                        .child(more).on_click(move |_, _, cx| state.update(cx, |open, cx| {
                            *open = !*open;
                            cx.notify();
                        })),
                ))
            })
            .test_support()
            .into_any_element()
    }).collect()
}
