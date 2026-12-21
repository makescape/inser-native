//! Les fenêtres de quota d'un compte (`AccountView.windows` lu par `harness_account`) telles que
//! les montre la carte d'un compteur (`UsageMeters`) : nom, barre, pourcentage et
//! réinitialisation ; et les teintes d'un niveau de consommation.

use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, Rgba, SharedString,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use inser_agents::harness::UsageWindow;
use inser_agents::usage::{UsageLevel, expired, percent, reset_label, short_window_label, usage_level, used_now};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::typography::{self, Typography as _};
use inser_ui::{Tokens, TokensExt};

/// Couleur du pourcentage dans le panneau de session : neutre, avertissement dès 75 %, erreur
/// dès 90 %.
pub fn level_text(level: UsageLevel, t: &Tokens) -> Rgba {
    match level {
        UsageLevel::Ok => t.fg_muted,
        UsageLevel::Warn => t.diag_warning,
        UsageLevel::Over => t.diag_error,
    }
}

/// Couleur d'une jauge (anneau, barre, chiffre de la carte) : vert, puis les mêmes seuils.
pub fn level_color(level: UsageLevel, t: &Tokens) -> Rgba {
    match level {
        UsageLevel::Ok => t.git_added,
        UsageLevel::Warn => t.diag_warning,
        UsageLevel::Over => t.diag_error,
    }
}

/// La ligne de réinitialisation d'une fenêtre.
pub fn reset_text(w: &UsageWindow, now: i64) -> String {
    match w.resets_at_ms {
        None => tr("Reset time unknown", "Heure de réinitialisation inconnue").into(),
        Some(at) if expired(w, now) => tr_format!("Reset {}, waiting for a new reading", "Réinitialisée {}, pas encore relue", reset_label(at, now)),
        Some(at) => tr_format!("Resets {}", "Réinitialisation {}", reset_label(at, now)),
    }
}

/// Le pourcentage affiché d'une fenêtre (« — » si inconnu).
pub fn used_text(w: &UsageWindow, now: i64) -> String {
    used_now(w, now).map_or_else(|| "—".into(), percent)
}

/// Largeurs des colonnes du nom et du pourcentage, et l'écart entre colonnes.
const NAME: f32 = 56.0;
const FIGURE: f32 = 44.0;
const GAP: f32 = 8.0;

/// La liste des fenêtres ; rien sans fenêtre.
pub fn usage_windows(windows: &[UsageWindow], now: i64, cx: &App) -> Option<AnyElement> {
    if windows.is_empty() {
        return None;
    }
    let t = *cx.tokens();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(windows.iter().enumerate().map(|(i, w)| {
                let used = used_now(w, now);
                let color = used.map_or(t.fg_faint, |u| level_color(usage_level(u), &t));
                let part = (used.unwrap_or(0.0).min(100.0) / 100.0) as f32;
                let name = short_window_label(w);
                let label: SharedString = tr_format!("{name} · {}, {}", "{name} : {}, {}", used_text(w, now), reset_text(w, now)).into();
                div()
                    .id(("usage-window", i))
                    .role(gpui_kit::Role::Label)
                    .aria_label(label)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(GAP))
                            .child(div().w(px(NAME)).flex_none().truncate().text_color(t.fg_muted).child(name))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(t.hairline)
                                    .child(div().h_full().w(relative(part)).rounded_full().bg(color)),
                            )
                            .child(
                                div()
                                    .w(px(FIGURE))
                                    .flex_none()
                                    .flex()
                                    .justify_end()
                                    .tabular_nums()
                                    .text_color(color)
                                    .child(used_text(w, now)),
                            ),
                    )
                    .child(div().pl(px(NAME + GAP)).text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(reset_text(w, now)))
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(used: Option<f64>, resets: Option<i64>) -> UsageWindow {
        UsageWindow { id: "w".into(), limit: "five_hour".into(), minutes: Some(300), used, resets_at_ms: resets }
    }

    #[test]
    fn reinitialisation_inconnue_passee_ou_a_venir() {
        let now = 1_800_000_000_000;
        assert_eq!(reset_text(&window(Some(10.0), None), now), "Reset time unknown");
        assert!(reset_text(&window(Some(10.0), Some(now - 60_000)), now).ends_with(", waiting for a new reading"));
        assert!(reset_text(&window(Some(10.0), Some(now + 3_600_000)), now).starts_with("Resets "));
    }

    #[test]
    fn pourcentage_ou_tiret() {
        let now = 1_800_000_000_000;
        assert_eq!(used_text(&window(None, None), now), "—");
        assert_eq!(used_text(&window(Some(42.0), Some(now + 60_000)), now), percent(42.0));
    }
}
