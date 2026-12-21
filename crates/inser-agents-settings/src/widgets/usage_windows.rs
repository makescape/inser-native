//! Les fenêtres de quota d'un compte (`UsageWindows.tsx`, `AccountView.windows`, lu par
//! `harness_account`) : libellé, pourcentage et remise à zéro. Partagée par le détail d'un compteur
//! (UsageMeters) et la page « Forfait et usage », qui lisent le même emplacement `usage[key]`.

use gpui_kit::{AnyElement, App, IntoElement, ParentElement as _, Rgba, Styled as _, div, px};
use inser_agents::harness::UsageWindow;
use inser_agents::usage::{UsageLevel, clock_label, expired, percent, until_label, usage_level, used_now, window_label};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::typography::{self, Typography as _};
use inser_ui::{Tokens, TokensExt as _};

/// Couleur du pourcentage : neutre, avertissement dès 75 %, erreur dès 90 %.
pub fn level_color(level: UsageLevel, t: &Tokens) -> Rgba {
    match level {
        UsageLevel::Ok => t.fg_muted,
        UsageLevel::Warn => t.diag_warning,
        UsageLevel::Over => t.diag_error,
    }
}

/// Une fenêtre de quota en texte : (libellé, pourcentage ou « — », ligne de remise à zéro).
pub fn window_texts(w: &UsageWindow, now: i64) -> (String, String, String) {
    let used = used_now(w, now);
    let reset = match w.resets_at_ms {
        None => tr("Unknown reset time", "Heure de remise à zéro inconnue").to_string(),
        Some(at) if expired(w, now) => tr_format!("Reset at {}, pending refresh", "Remise à zéro à {}, pas encore relue", clock_label(at, now)),
        Some(at) => tr_format!("Resets {} ({})", "Remise à zéro {} ({})", until_label(at, now), clock_label(at, now)),
    };
    (window_label(w), used.map_or_else(|| "—".to_string(), percent), reset)
}

/// La liste des fenêtres ; `None` sans fenêtre.
pub fn usage_windows(windows: &[UsageWindow], now: i64, cx: &App) -> Option<AnyElement> {
    if windows.is_empty() {
        return None;
    }
    let t = *cx.tokens();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(windows.iter().map(|w| {
                let (label, pct, reset) = window_texts(w, now);
                let color = used_now(w, now).map_or(t.fg_faint, |u| level_color(usage_level(u), &t));
                div()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(12.0))
                            .child(div().text_color(t.fg).child(label))
                            .child(div().tabular_nums().text_color(color).child(pct)),
                    )
                    .child(div().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(reset))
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
    fn remise_a_zero() {
        let now = 1_800_000_000_000;
        assert_eq!(window_texts(&window(Some(40.0), None), now).2, "Unknown reset time");
        let (_, pct, reset) = window_texts(&window(Some(40.0), Some(now - 60_000)), now);
        assert!(reset.contains("pending refresh"), "{reset}");
        // Fenêtre expirée : l'usage n'est plus connu.
        assert_eq!(pct, "—");
        let (_, pct, reset) = window_texts(&window(Some(40.0), Some(now + 3_600_000)), now);
        assert!(reset.starts_with("Resets "), "{reset}");
        assert_ne!(pct, "—");
    }
}
