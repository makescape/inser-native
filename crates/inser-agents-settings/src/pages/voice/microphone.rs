//! L'essai du micro : dix secondes, puis on les réécoute. Le son reste dans le programme
//! d'écoute, n'est jamais écrit, et s'oublie en fermant l'essai.
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Bounds, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Render, SharedString, Styled as _, Subscription, Window,
    canvas, div, px, relative,
};
use inser_agents_ui::thread::dictation::{Trial, Voice, failure_text};
use inser_agents_ui::widgets::settings_ui::{Button, row_icon_button};
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

const LONGEST: f32 = 10.;

pub struct MicrophoneTrial { voice: Entity<Voice>, bar: Rc<Cell<Bounds<Pixels>>>, _subscriptions: [Subscription; 2] }

fn clock(seconds: f32) -> String { format!("{}:{:02}", seconds as u32 / 60, seconds as u32 % 60) }

impl MicrophoneTrial {
    pub fn new(voice: Entity<Voice>, cx: &mut Context<Self>) -> Self {
        let levels = voice.read(cx).levels();
        // Le niveau arrive vingt fois par seconde : lui seul fait avancer le chronomètre.
        let subscriptions = [cx.observe(&voice, |_, _, cx| cx.notify()), cx.observe(&levels, |this, _, cx| {
            if matches!(this.voice.read(cx).trial(), Some(Trial::Recording { .. })) { cx.notify() }
        })];
        Self { voice, bar: Rc::default(), _subscriptions: subscriptions }
    }
}

impl Render for MicrophoneTrial {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let voice = self.voice.clone();
        let v = voice.read(cx);
        let trial = v.trial().cloned();
        let act = |f: fn(&mut Voice, &mut Context<Voice>)| {
            let voice = voice.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| voice.update(cx, f)
        };
        let button = match &trial {
            Some(Trial::Opening | Trial::Recording { .. }) => Button::new("voice-trial-stop").icon(Lucide::Square).label(tr("Stop", "Arrêter"))
                .disabled(matches!(trial, Some(Trial::Opening))).on_click(act(|v, _| v.stop_trial())),
            Some(Trial::Ready { .. }) => Button::new("voice-trial-start").icon(Lucide::RotateCcw).label(tr("Record again", "Recommencer")).on_click(act(|v, cx| v.start_trial(cx))),
            _ => Button::new("voice-trial-start").icon(Lucide::Mic).label(tr("Record", "Enregistrer")).disabled(v.busy()).on_click(act(|v, cx| v.start_trial(cx))),
        };
        let muted = |text: SharedString| div().flex_1().min_w_0().text_color(t.fg_muted).child(text).into_any_element();
        let shown: Option<Vec<AnyElement>> = trial.map(|trial| match trial {
            Trial::Opening => vec![muted(tr("Opening the microphone…", "Ouverture du micro…").into())],
            Trial::Recording { since } => {
                let elapsed = cx.background_executor().now().duration_since(since).as_secs_f32().min(LONGEST);
                vec![
                    div().flex_none().size(px(6.0)).rounded_full().bg(t.diag_error).into_any_element(),
                    div().flex_1().child(v.levels()).into_any_element(),
                    div().flex_none().text_color(t.fg_muted).child(format!("{} / {}", clock(elapsed), clock(LONGEST))).into_any_element(),
                ]
            }
            Trial::Ready { seconds, at, playing } => {
                let (seek, bar, toggle) = (voice.clone(), self.bar.clone(), voice.clone());
                let measured = self.bar.clone();
                vec![
                    row_icon_button("voice-trial-play", if playing { Lucide::Pause } else { Lucide::Play },
                        if playing { tr("Pause", "Pause") } else { tr("Play the recording", "Écouter l'enregistrement") }, false,
                        move |_, _, cx| toggle.update(cx, |v, cx| v.play_trial((!playing).then_some(at), cx)), cx),
                    div().id("voice-trial-position").flex_1().h(px(16.0)).relative().flex().items_center().cursor_pointer()
                        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                            let bounds = bar.get();
                            if bounds.size.width <= px(0.0) { return }
                            let part = ((e.position.x - bounds.left()) / bounds.size.width).clamp(0., 1.);
                            seek.update(cx, |v, cx| v.play_trial(Some(part * seconds), cx));
                        })
                        .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().inset_0())
                        .child(div().w_full().h(px(4.0)).rounded_full().bg(t.hairline).child(div().h_full().rounded_full().bg(t.fg_muted).w(relative((at / seconds.max(0.1)).clamp(0., 1.)))))
                        .into_any_element(),
                    div().flex_none().text_color(t.fg_muted).child(format!("{} / {}", clock(at), clock(seconds))).into_any_element(),
                ]
            }
            Trial::Failed(why, detail) => {
                let text: SharedString = if detail.is_empty() { failure_text(why).into() } else { format!("{} ({detail})", failure_text(why)).into() };
                vec![div().flex_1().min_w_0().text_color(t.diag_warning).child(text).into_any_element()]
            }
        });
        div().px(px(14.0)).py(px(12.0))
            .child(div().flex().items_center().gap(px(24.0))
                .child(div().flex_1().min_w_0()
                    .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(tr("Test the microphone", "Essayer le micro")))
                    .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted)
                        .child(tr("Record ten seconds and listen back. The sound stays on this computer and is never written to disk.", "Enregistre dix secondes et réécoute-les. Le son reste sur cet ordinateur et n'est jamais écrit sur le disque."))))
                .child(button))
            .when_some(shown, |d, shown| d.child(div().id("voice-trial").mt(px(10.0)).flex().items_center().gap(px(10.0)).min_h(px(36.0)).pl(px(12.0)).pr(px(6.0)).rounded(px(8.0)).bg(t.fills().field)
                .text_role(typography::DESCRIPTION, cx)
                .children(shown)
                .child(row_icon_button("voice-trial-close", Lucide::X, tr("Close and forget the recording", "Fermer et oublier l'enregistrement"), false, act(|v, cx| v.close_trial(cx)), cx))))
    }
}
