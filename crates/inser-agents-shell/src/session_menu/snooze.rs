//! Report à une date et une heure locales depuis la carte ou un menu de session.

use gpui_kit::base::{Button as Control, Calendar, CalendarEvent, CalendarItemKind, CalendarState, Date, FocusTrapElement as _, Matcher, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Render, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div, px,
};
use inser_agents::inbox::{SnoozeUnit, custom_snooze, snooze_calendar_date, snooze_date_format, snooze_default};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_agents_ui::widgets::settings_ui::{Button, Tone};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::primitives::{dialog, dialog_description, dialog_title};
use inser_ui::typography::{self, Typography as _};

use crate::dialogs::Dialogs;
use crate::session_list::SessionList;

pub(crate) struct SnoozeDialog {
    ids: Vec<String>,
    list: Option<WeakEntity<SessionList>>,
    store: Entity<AgentsStore>,
    epoch: u64,
    date: Entity<InputState>,
    time: Entity<InputState>,
    calendar: Entity<CalendarState>,
    show_calendar: bool,
    duration: bool,
    amount: Entity<InputState>,
    unit: SnoozeUnit,
    keys: ModalFocus,
    _subscriptions: Vec<Subscription>,
}

impl SnoozeDialog {
    pub(crate) fn new(ids: Vec<String>, list: Option<WeakEntity<SessionList>>, epoch: u64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let keys = ModalFocus::new(window, cx);
        let (day, hour) = snooze_default();
        let mut subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        let mut input = |value: String| {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(value, window, cx);
                state
            });
            subscriptions.push(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.confirm(cx),
                _ => {}
            }));
            input
        };
        let (date, time, amount) = (input(day), input(hour), input("2".into()));
        let calendar = cx.new(|cx| CalendarState::new(window, cx));
        subscriptions.push(cx.observe(&calendar, |_, _, cx| cx.notify()));
        subscriptions.push(cx.subscribe_in(&calendar, window, |this, _, event: &CalendarEvent, window, cx| {
            let CalendarEvent::Selected(selected) = event;
            if let Some(value) = selected.format(snooze_date_format()) {
                this.date.update(cx, |input, cx| input.set_value(value, window, cx));
                this.show_calendar = false;
                Self::focus_input(&this.time, window, cx);
                cx.notify();
            }
        }));
        Self::focus_input(&date, window, cx);
        Self {
            ids, list, store, epoch, date, time, keys, calendar, amount, unit: SnoozeUnit::Hours, duration: false,
            show_calendar: false, _subscriptions: subscriptions,
        }
    }

    fn focus_input(date: &Entity<InputState>, window: &mut Window, cx: &mut App) {
        date.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    fn mode(&mut self, duration: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.duration = duration;
        self.show_calendar = false;
        Self::focus_input(if duration { &self.amount } else { &self.date }, window, cx);
        cx.notify();
    }

    fn step(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.amount.read(cx).value().trim().parse::<i64>().unwrap_or(0);
        self.amount.update(cx, |i, cx| i.set_value(n.saturating_add(delta).max(1).to_string(), window, cx));
        cx.notify();
    }

    fn toggle_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_calendar = !self.show_calendar;
        if self.show_calendar {
            let day = snooze_calendar_date(&self.date.read(cx).value());
            self.calendar.update(cx, |calendar, cx| {
                let today = calendar.today();
                let selected = day.parse().unwrap_or(today);
                calendar.set_disabled_matcher(Matcher::Custom(Box::new(move |d| *d < today)), window, cx);
                calendar.set_date(Date::Single(Some(selected.max(today))), window, cx);
                window.focus(&calendar.focus_handle, cx);
            });
        } else {
            Self::focus_input(&self.date, window, cx);
        }
        cx.notify();
    }

    fn target(&self, cx: &App) -> Result<(Vec<String>, i64), &'static str> {
        let now = inser_agents::now_ms();
        let until = if self.duration {
            self.unit.until(&self.amount.read(cx).value(), now)?
        } else {
            custom_snooze(&self.date.read(cx).value(), &self.time.read(cx).value(), now)?
        };
        // Une session a pu disparaître ou demander une réponse depuis l'ouverture du menu.
        let s = self.store.read(cx);
        if s.epoch != self.epoch {
            return Err(tr("The session list was reloaded. Open Snooze again.", "La liste des sessions a été rechargée. Rouvre le menu Reporter."));
        }
        let ids: Vec<_> = self.ids.iter()
            .filter(|id| s.can_move_session(id) && !s.waiting(id))
            .cloned()
            .collect();
        if ids.is_empty() {
            return Err(tr("No session can be snoozed now.", "Aucune session ne peut être reportée pour le moment."));
        }
        Ok((ids, until))
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Ok((ids, until)) = self.target(cx) else {
            cx.notify();
            return;
        };
        if let Some(list) = self.list.as_ref().and_then(WeakEntity::upgrade) {
            list.update(cx, |list, cx| list.park(&ids, Some(until), cx));
        } else {
            self.store.update(cx, |s, cx| s.snooze_sessions(&ids, until, cx));
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        Dialogs::global(cx).update(cx, |dialogs, cx| dialogs.close(cx));
    }
}

fn calendar_label(kind: CalendarItemKind, value: i32) -> gpui_kit::SharedString {
    let months = [
        tr("January", "Janvier"), tr("February", "Février"), tr("March", "Mars"), tr("April", "Avril"),
        tr("May", "Mai"), tr("June", "Juin"), tr("July", "Juillet"), tr("August", "Août"),
        tr("September", "Septembre"), tr("October", "Octobre"), tr("November", "Novembre"), tr("December", "Décembre"),
    ];
    let days = [tr("Su", "Di"), tr("Mo", "Lu"), tr("Tu", "Ma"), tr("We", "Me"), tr("Th", "Je"), tr("Fr", "Ve"), tr("Sa", "Sa")];
    match kind {
        CalendarItemKind::Previous => "‹".into(),
        CalendarItemKind::Next => "›".into(),
        CalendarItemKind::Weekday => days[value as usize].into(),
        CalendarItemKind::Month | CalendarItemKind::MonthToggle => months[(value - 1) as usize].into(),
        _ => value.to_string().into(),
    }
}

fn calendar(state: &Entity<CalendarState>) -> Calendar {
    Calendar::new("agents-snooze-picker", state)
        .label(calendar_label)
        .item(|item, state, _, cx| {
            let t = *cx.tokens();
            let cells = matches!(state.kind(), CalendarItemKind::Day | CalendarItemKind::Weekday | CalendarItemKind::Next | CalendarItemKind::Previous);
            item.flex().items_center().justify_center().rounded(px(6.)).h(px(30.))
                .when(cells, |item| item.w(px(40.)))
                .when(!cells, |item| item.px(px(5.)))
                .when(state.is_muted(), |item| item.text_color(t.fg_muted))
                .when(state.is_disabled() && state.kind() == CalendarItemKind::Day, |item| item.opacity(0.42))
                .when(!state.is_disabled(), |item| item.cursor_pointer().hover(move |d| d.bg(t.chrome_hover)))
                .when(state.is_today(), |item| item.border_1().border_color(t.accent_line))
                .when(state.is_active(), |item| item.bg(t.accent.opacity(0.18)).text_color(t.accent))
                .when(state.kind() == CalendarItemKind::Previous, |item| item.aria_label(tr("Previous", "Précédent")))
                .when(state.kind() == CalendarItemKind::Next, |item| item.aria_label(tr("Next", "Suivant")))
                .into_any_element()
        })
}

impl Render for SnoozeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = tr("Custom snooze", "Report personnalisé");
        let t = *cx.tokens();
        let error = self.target(cx).err();
        let input = |id: &'static str, label: &'static str, state: &Entity<InputState>| {
            div().flex().flex_col().flex_1().min_w_0().gap(px(6.0))
                .child(dialog_description(label, cx))
                .child(
                    div().id(id).test_support().h(px(30.0)).flex().items_center()
                        .rounded(px(6.0)).border_1().border_color(t.hairline).px(px(10.0)).bg(t.fills().field)
                        .child(inser_ui::field::bare_input(state, typography::INPUT, cx).aria_label(label).w_full()),
                )
        };
        let control = |id: &'static str, text: &'static str, on: bool| {
            Control::new(id).accessibility_label(text).selected(on).h(px(30.)).rounded(px(6.)).px(px(8.))
                .flex().items_center().justify_center().cursor_pointer()
                .text_role(typography::BUTTON_SM, cx).text_color(if on { t.accent } else { t.fg_soft })
                .when(on, |b| b.bg(t.accent.opacity(0.12))).hover(move |s| s.bg(t.chrome_hover)).child(text)
        };
        let mode = div().flex().gap(px(6.))
            .child(control("agents-snooze-mode-date", tr("Date and time", "Date et heure"), !self.duration)
                .on_click(cx.listener(|this, _, w, cx| this.mode(false, w, cx))))
            .child(control("agents-snooze-mode-duration", tr("Duration", "Durée"), self.duration)
                .on_click(cx.listener(|this, _, w, cx| this.mode(true, w, cx))));
        let fields = if self.duration {
            let units = [
                ("agents-snooze-minutes", SnoozeUnit::Minutes, tr("Minutes", "Minutes")),
                ("agents-snooze-hours", SnoozeUnit::Hours, tr("Hours", "Heures")),
                ("agents-snooze-days", SnoozeUnit::Days, tr("Days", "Jours")),
            ];
            div().flex().flex_col().gap(px(8.))
                .child(div().flex().items_end().gap(px(8.))
                    .child(control("agents-snooze-less", "−", false).accessibility_label(tr("Decrease duration", "Réduire la durée"))
                        .on_click(cx.listener(|this, _, w, cx| this.step(-1, w, cx))))
                    .child(input("agents-snooze-amount", tr("Snooze for", "Reporter de"), &self.amount))
                    .child(control("agents-snooze-more", "+", false).accessibility_label(tr("Increase duration", "Augmenter la durée"))
                        .on_click(cx.listener(|this, _, w, cx| this.step(1, w, cx)))))
                .child(div().flex().gap(px(6.)).children(units.into_iter().map(|(id, unit, label)| {
                    control(id, label, self.unit == unit).on_click(cx.listener(move |this, _, _, cx| {
                        this.unit = unit;
                        cx.notify();
                    }))
                })))
        } else {
            div().flex().items_end().gap(px(8.))
                .child(input("agents-snooze-date", tr("Date (YYYY-MM-DD)", "Date (JJ/MM/AAAA)"), &self.date))
                .child(input("agents-snooze-time", tr("Local time (HH:MM)", "Heure locale (HH:MM)"), &self.time))
                .child(control("agents-snooze-calendar", tr("Calendar", "Calendrier"), self.show_calendar)
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_calendar(w, cx))))
        };
        let buttons = div().flex().justify_end().gap(px(8.0))
            .child(Button::new("agents-snooze-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler"))
                .track_focus(self.keys.close()).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
            .child(Button::new("agents-snooze-submit").label(tr("Snooze", "Reporter")).disabled(error.is_some())
                .track_focus(self.keys.main()).on_click(cx.listener(|this, _, _, cx| this.confirm(cx))));
        let body = div().id("agents-snooze-body").min_h_0().overflow_y_scroll().flex().flex_col().p(px(18.0)).gap(px(14.0))
            .child(mode).child(fields)
            .when(self.show_calendar, |d| d.child(div().flex().justify_center().child(calendar(&self.calendar))))
            .children(error.map(|message| div().id("agents-snooze-error").test_support().role(gpui_kit::Role::Alert)
                .aria_label(message).text_color(t.diag_error).child(message)))
            .child(buttons);
        crate::view::beside_nav(div(), 420.0, window, cx)
            .id("agents-snooze-overlay").key_context("AgentsOverlay")
            .absolute().inset_0().flex().items_center().justify_center().occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .child(
                dialog(dialog_title(title, cx), body, cx)
                    .id("agents-snooze-dialog").test_support().role(gpui_kit::Role::Dialog).aria_label(title)
                    .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
                    .w(px(420.0)).max_w_full().max_h(window.viewport_size().height - px(32.)).mx(px(16.0)).text_role(typography::BODY, cx)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" {
                            cx.stop_propagation();
                            if this.show_calendar {
                                this.toggle_calendar(window, cx);
                            } else {
                                this.close(cx);
                            }
                        }
                    }))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            if this.keys.close().is_focused(window) {
                                this.close(cx);
                            } else if this.keys.main().is_focused(window) {
                                this.confirm(cx);
                            }
                        }
                    }))
                    .focus_trap("agents-snooze-dialog", self.keys.card()),
            )
    }
}
