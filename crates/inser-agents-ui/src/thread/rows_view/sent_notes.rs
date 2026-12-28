//! Les remarques de revue d'un message envoyé, comme dans T3 Code : une puce chacune sous le texte
//! (« calculs.py L21 »), et au clic la fiche qui montre son chemin, sa portée, le commentaire et l'extrait.
//!
//! Le message gardé et reçu par l'agent est inchangé : voir `compose::notes::sent`. « Copier le message »
//! le rend en entier. Une occurrence de la recherche dans une remarque ouvre sa fiche sur place, dans le
//! message, sans prendre le focus à la barre de recherche.

use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Div, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseDownEvent, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div, pattern_slash, point, px, relative,
};
use inser_agents::compose::notes::NoteSide;
use inser_agents::compose::notes::sent::SentNote;
use inser_agents::thread::find::{match_ranges, note_key};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::tokens::mix;
use inser_ui::typography::{self, size};

use super::{FindEnv, RowEnv, find_text};
use crate::review::code_lines::path_language;
use crate::syntax::highlight;
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::menu::{MenuState, TriggerBounds, menu_surface, trigger_layer};

/// La fiche (rem), sa marge à la fenêtre et son écart à la puce (px).
const WIDTH_REM: f32 = 24.0;
const MARGIN: f32 = 8.0;
const GAP: f32 = 4.0;
/// Une ligne de l'extrait et sa barre (px, à l'échelle du texte pour la ligne).
const LINE: f32 = 20.0;
const BAR: f32 = 4.0;

/// Une puce garde son focus, sa place et le défilement de sa fiche d'une image à l'autre.
struct Chip {
    button: FocusHandle,
    scroll: ScrollHandle,
    bounds: TriggerBounds,
}

/// Les puces du message `row`, dans l'ordre d'envoi. `spaced` : un texte les précède.
pub fn sent_notes(row: &str, notes: &[SentNote], spaced: bool, env: &RowEnv, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if notes.is_empty() {
        return None;
    }
    // Celle où tombe la recherche se lit dans le message, en entier.
    let found = notes.iter().enumerate().find_map(|(i, note)| Some((i, note, env.find_for(&note_key(i, row))?)));
    let shown = found.as_ref().map(|(i, ..)| *i);
    let chips: Vec<AnyElement> = notes.iter().enumerate().map(|(i, note)| chip(row, i, note, shown == Some(i), env, window, cx)).collect();
    let card = found.map(|(i, note, find)| div().w_full().max_w(env.th.rem(WIDTH_REM)).child(card(&format!("{row}-{i}"), note, Some(find), &env.th, cx)));
    Some(
        div()
            .when(spaced, |d| d.mt(px(8.0)))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(chips))
            .children(card)
            .into_any_element(),
    )
}

/// `inline` : sa fiche est déjà dans le message.
fn chip(row: &str, i: usize, note: &SentNote, inline: bool, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    let th = env.th;
    let key = |part: &str| ElementId::Name(format!("sent-note-{part}-{row}-{i}").into());
    let menu = window.use_keyed_state(key("menu"), cx, |_, cx| MenuState::new(cx));
    let state = window.use_keyed_state(key("state"), cx, |_, cx| Chip {
        button: cx.focus_handle().tab_stop(true), scroll: ScrollHandle::new(), bounds: TriggerBounds::default(),
    });
    let (button, scroll, bounds) = {
        let state = state.read(cx);
        (state.button.clone(), state.scroll.clone(), state.bounds.clone())
    };
    let open = menu.read(cx).open && !inline;
    let label = note.label();
    let accent = th.review_note();
    // Les mesures de T3 Code, en em de la puce : elle-même à 0,86 fois le texte du message.
    let em = size::TRANSCRIPT * 0.86;
    let toggle = menu.clone();
    let trigger = Button::new(key("chip"))
        .accessibility_label(tr_format!("Review comment, {label}. Show details", "Commentaire de revue, {label}. Afficher les détails"))
        .aria_description(note.comment.clone())
        .aria_expanded(open || inline)
        .track_focus(&button)
        .focus_visible(move |d| d.shadow(vec![focus_ring(th.ring)]))
        .flex()
        .min_w_0()
        .max_w_full()
        .items_center()
        .h(th.text(em * 1.41))
        .gap(th.text(em * 0.33))
        .px(th.text(em * 0.5))
        .rounded(th.text(em * 0.5))
        .border_1()
        .border_color(alpha(accent, if open { 0.48 } else { 0.34 }))
        .bg(alpha(accent, if open { 0.17 } else { 0.11 }))
        .hover(move |s| s.bg(alpha(accent, 0.17)).border_color(alpha(accent, 0.48)))
        .cursor_pointer()
        .text_size(th.text(em))
        // Assez haute pour les jambages, que la coupe du texte rognerait.
        .line_height(relative(1.25))
        .font_weight(FontWeight::MEDIUM)
        .text_color(mix(accent, 0.22, th.message_fg))
        .on_click(move |_, w, cx| toggle.update(cx, |m, cx| m.toggle_popup(None, w, cx)))
        .child(Icon::new(Lucide::MessageCircle).with_size(th.text(em * 1.17)).flex_none())
        .child(div().min_w_0().truncate().child(label.clone()));
    div()
        .relative()
        .flex()
        .min_w_0()
        .max_w_full()
        .child(trigger)
        .child(trigger_layer(bounds.clone()))
        .when(open, |d| {
            let focus = menu.read(cx).focus.clone();
            let viewport = window.viewport_size();
            let place = bounds.get();
            // Au-dessus, comme dans T3 Code ; dessous quand la puce est dans la moitié haute.
            let below = place.center().y < viewport.height / 2.0;
            let room = if below { viewport.height - place.bottom() } else { place.top() } - px(MARGIN + GAP);
            let (corner, gap) = if below { (Anchor::TopCenter, GAP) } else { (Anchor::BottomCenter, -GAP) };
            let (by_key, by_click) = (menu.clone(), menu.clone());
            let wheel = scroll.clone();
            let popup = menu_surface(&th)
                .id("sent-note")
                .role(gpui_kit::Role::Dialog)
                .aria_label(tr_format!("Review comment, {label}", "Commentaire de revue, {label}"))
                .occlude()
                .key_context("AgentsOverlay AgentsMenu")
                .track_focus(&focus)
                .w(th.rem(WIDTH_REM).min(viewport.width - px(2.0 * MARGIN)))
                .on_key_down(move |e: &KeyDownEvent, w, cx| {
                    let page = wheel.bounds().size.height * 0.9;
                    let by = match e.keystroke.key.as_str() {
                        "escape" => {
                            by_key.update(cx, |m, cx| {
                                m.close(Some(&button), w, cx);
                                cx.notify();
                            });
                            return cx.stop_propagation();
                        }
                        "down" => px(LINE),
                        "up" => px(-LINE),
                        "pagedown" => page,
                        "pageup" => -page,
                        _ => return,
                    };
                    let (at, end) = (wheel.offset(), wheel.max_offset().y);
                    wheel.set_offset(point(at.x, (at.y - by).clamp(-end, px(0.0))));
                    w.refresh();
                    cx.stop_propagation();
                })
                .on_mouse_down_out(move |e: &MouseDownEvent, w, cx| {
                    // Un appui sur la puce la refermera lui-même.
                    if !bounds.get().contains(&e.position) {
                        by_click.update(cx, |m, cx| {
                            m.close(None, w, cx);
                            cx.notify();
                        });
                    }
                })
                .child(
                    div().id("sent-note-scroll").max_h(room.max(px(120.0))).overflow_y_scroll().track_scroll(&scroll).px(px(12.0)).py(px(8.0))
                        .child(card(&format!("{row}-{i}"), note, None, &th, cx)),
                )
                .test_support();
            let at = div().absolute().left(relative(0.5)).size_0().map(|d| if below { d.bottom_0() } else { d.top_0() });
            d.child(at.child(deferred(anchored().anchor(corner).offset(point(px(0.0), px(gap))).snap_to_window_with_margin(px(MARGIN)).child(popup)).with_priority(2)))
        })
        .into_any_element()
}

/// La fiche : chemin, portée et plage, commentaire, extrait. `find` : l'occurrence cherchée, comptée dans
/// cet ordre ([`SentNote::texts`]).
fn card(id: &str, note: &SentNote, find: Option<Rc<FindEnv>>, th: &ThreadTheme, cx: &App) -> Div {
    let [path, comment, excerpt] = note.texts();
    let mut left = find.as_ref().map(|f| f.mark.ordinal);
    // L'occurrence tombe dans le premier texte qui en a encore assez.
    let mut part = |text: &str| {
        let (find, at) = (find.as_ref()?, left?);
        let here = match_ranges(text, &find.mark.query).len();
        left = at.checked_sub(here);
        let mut mark = find.mark.clone();
        mark.ordinal = at;
        (at < here).then(|| Rc::new(FindEnv { key: find.key.clone(), mark, pending: find.pending.clone() }))
    };
    let (in_path, in_comment, in_excerpt) = (part(&path), part(&comment), part(&excerpt));
    let text = |part: &'static str, text: String, find, d: Div| {
        let id = ElementId::Name(format!("sent-note-{part}-text-{id}").into());
        d.id(SharedString::from(format!("sent-note-{part}"))).role(gpui_kit::Role::Label).aria_label(text.clone()).child(find_text(id, text, &[], find, th)).test_support()
    };
    let place = note.place();
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(th.border)
        .bg(alpha(th.background, 0.7))
        .p(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(text("path", path, in_path, div().th_role(typography::META.weight(typography::BUTTON_PRIMARY.weight), th).text_color(th.message_fg)))
                .child(
                    div().id("sent-note-place").role(gpui_kit::Role::Label).aria_label(place.clone())
                        .th_role(typography::CAPTION, th).text_color(th.muted_fg).child(place).test_support(),
                ),
        )
        .child(text("comment", comment, in_comment, div().th_role(typography::ROW_TITLE, th).text_color(th.message_fg)))
        .child(excerpt_block(id, note, excerpt, in_excerpt, th, cx))
}

/// L'extrait, coloré, avec ses numéros et la teinte de son côté : ajouté pour « après », retiré pour
/// « avant », aucune pour des lignes que le diff ne changeait pas.
fn excerpt_block(id: &str, note: &SentNote, excerpt: String, find: Option<Rc<FindEnv>>, th: &ThreadTheme, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let (fill, number, bar) = match note.side {
        _ if note.unchanged => (None, th.muted_fg, None),
        NoteSide::After => (Some(t.diff_inserted), t.git_added, Some(t.git_added.into())),
        NoteSide::Before => (Some(t.diff_deleted), t.git_deleted, Some(pattern_slash(t.git_deleted, 1.5, 1.5))),
    };
    let lines = excerpt.split('\n').count();
    // Une valeur masquée sur plusieurs lignes en a retiré : les numéros ne diraient plus vrai.
    let numbers = (lines == (note.last - note.first) as usize + 1).then(|| (note.first..=note.last).map(|n| n.to_string()).collect::<Vec<_>>().join("\n"));
    let styles = path_language(&note.path).map(|lang| highlight(lang, &excerpt, cx));
    let label = excerpt.clone();
    div()
        .id("sent-note-excerpt")
        .role(gpui_kit::Role::Group)
        .aria_label(label)
        .flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(6.0))
        .bg(fill.unwrap_or(th.code_background))
        .th_role(typography::CODE_BLOCK, th)
        .line_height(th.text(LINE))
        .child(div().flex_none().w(px(BAR)).when_some(bar, |d, bar: gpui_kit::Background| d.bg(bar)))
        .children(numbers.map(|numbers| div().flex_none().pl(px(8.0)).text_right().text_color(number).child(numbers)))
        .child(
            div()
                .id(ElementId::Name(format!("sent-note-code-{id}").into()))
                .flex_1()
                .min_w_0()
                .overflow_x_scroll()
                .px(px(10.0))
                .whitespace_nowrap()
                .text_color(t.fg)
                .child(find_text(
                    ElementId::Name(format!("sent-note-excerpt-text-{id}").into()), excerpt, styles.as_ref().map_or(&[][..], |s| s.as_slice()), find, th,
                )),
        )
        .test_support()
        .into_any_element()
}

#[cfg(test)]
mod tests;
