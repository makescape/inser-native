//! Les fenêtres de quota d'un compte (`AccountView.windows` lu par `harness_account`) telles que
//! les montre la carte d'un compteur (`UsageMeters`) : nom, reprise et pourcentage sur une ligne,
//! puis la barre ; et les teintes d'un niveau de consommation.

use gpui_kit::{App, Div, ParentElement, Rgba, SharedString, Styled, div, px, relative};
use inser_agents::harness::UsageWindow;
use inser_agents::usage::{UsageLevel, expired, percent, reset_label, usage_level, used_now};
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

/// La même en deux mots, à côté du pourcentage ; [`reset_text`] reste dans le nom accessible.
fn reset_short(w: &UsageWindow, now: i64) -> Option<String> {
    match w.resets_at_ms {
        Some(at) if !expired(w, now) => Some(tr_format!("resets {}", "reprise {}", reset_label(at, now))),
        Some(_) => Some(tr("to be read again", "à relire").into()),
        None => None,
    }
}

/// Le pourcentage affiché d'une fenêtre (« — » si inconnu).
pub fn used_text(w: &UsageWindow, now: i64) -> String {
    used_now(w, now).map_or_else(|| "—".into(), percent)
}

/// Une fenêtre dite à voix haute : « Semaine : 81 %, Réinitialisation jeu. 11:00 ».
pub fn window_spoken(name: &str, w: &UsageWindow, now: i64) -> String {
    tr_format!("{name} · {}, {}", "{name} : {}, {}", used_text(w, now), reset_text(w, now))
}

/// Une fenêtre de quota : son nom, sa reprise et sa part consommée sur une ligne, au-dessus d'une
/// barre de toute la largeur. La barre seule porte la couleur tant que rien n'alerte.
pub fn usage_row(name: SharedString, w: &UsageWindow, now: i64, cx: &App) -> Div {
    let t = *cx.tokens();
    let used = used_now(w, now);
    let level = used.map(usage_level);
    let part = (used.unwrap_or(0.0).min(100.0) / 100.0) as f32;
    let figure = match level {
        Some(level @ (UsageLevel::Warn | UsageLevel::Over)) => level_color(level, &t),
        Some(UsageLevel::Ok) => t.fg,
        None => t.fg_muted,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .child(div().min_w_0().flex_1().truncate().text_color(t.fg_soft).child(name))
                .children(reset_short(w, now).map(|text| div().flex_none().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(text)))
                .child(div().flex_none().min_w(px(28.0)).flex().justify_end().tabular_nums().text_color(figure).child(used_text(w, now))),
        )
        .child(
            div()
                .h(px(3.0))
                .rounded_full()
                .bg(t.hairline)
                .child(div().h_full().w(relative(part)).rounded_full().bg(level.map_or(t.fg_faint, |level| level_color(level, &t)))),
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
    fn reprise_en_deux_mots() {
        use inser_core::i18n::{Language, with_language};
        let now = 1_800_000_000_000;
        let ahead = window(Some(10.0), Some(now + 3_600_000));
        assert!(reset_short(&ahead, now).unwrap().starts_with("resets "));
        with_language(Language::French, || assert!(reset_short(&ahead, now).unwrap().starts_with("reprise ")));
        assert_eq!(reset_short(&window(Some(10.0), Some(now - 60_000)), now).as_deref(), Some("to be read again"));
        assert_eq!(reset_short(&window(Some(10.0), None), now), None);
        assert!(window_spoken("Week", &ahead, now).starts_with(&format!("Week · {}, Resets ", percent(10.0))));
    }

    #[test]
    fn pourcentage_ou_tiret() {
        let now = 1_800_000_000_000;
        assert_eq!(used_text(&window(None, None), now), "—");
        assert_eq!(used_text(&window(Some(42.0), Some(now + 60_000)), now), percent(42.0));
    }
}
