//! Teintes et icônes partagées par la liste des sessions, le board et les volets (`status.tsx`).

use std::time::Duration;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, Rgba, Styled, Task, px,
};
use inser_agents::derive::{Column, DisplayState};
use inser_agents::harness::{Block, PermissionMode, Role};
use inser_agents::settings::journal_turns::{TurnState, state_label};
use inser_agents::store::TaskLog;
use inser_agents::thread::notices::user_stop_error;
use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR;
use inser_core::i18n::tr;
use inser_ui::{Tokens, TokensExt};

/// Libellé et teinte d'un état d'affichage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusMeta {
    pub label: &'static str,
    pub color: Rgba,
}

/// Le libellé d'un état (`STATUS[state].label`).
pub fn status_label(state: DisplayState) -> &'static str {
    match state {
        DisplayState::Working => tr("In progress", "En cours"),
        DisplayState::Needs => tr("Waiting for your response", "Attend ta réponse"),
        DisplayState::Idle => tr("Done", "Terminé"),
        DisplayState::Failed => tr("Failed", "Échec"),
        // Le moteur est arrêté ; un message le relance. Rien n'est clos pour autant.
        DisplayState::Closed => tr("Inactive", "En veille"),
    }
}

/// L'ambre signale une décision. Le rouge signale un échec.
pub fn status_color(state: DisplayState, t: &Tokens) -> Rgba {
    match state {
        DisplayState::Working => t.diag_info,
        DisplayState::Needs => t.diag_warning,
        DisplayState::Idle => t.git_added,
        DisplayState::Failed => t.diag_error,
        DisplayState::Closed => t.fg_faint,
    }
}

/// `STATUS[state]`.
pub fn status(state: DisplayState, cx: &App) -> StatusMeta {
    session_status(state, None, cx.tokens())
}

/// Au repos, seul l’avis final du fil courant précise l’issue du tour.
/// Remonter plus loin risquerait de réafficher un échec après une reprise.
pub fn session_status(state: DisplayState, log: Option<&TaskLog>, t: &Tokens) -> StatusMeta {
    if state == DisplayState::Idle
        && let Some(last) = log.and_then(|log| log.entries.last())
        && last.role == Role::System
        && let [Block::Notice { kind, text }] = last.content.as_slice()
    {
        let end = match kind.as_str() {
            "turn.failed" if text == SCHEDULED_TIME_LIMIT_ERROR => Some(TurnState::TimeLimit),
            "turn.failed" if user_stop_error(text) => Some(TurnState::Stopped),
            "turn.failed" => Some(TurnState::Failed),
            "turn.interrupted" => Some(TurnState::Interrupted),
            _ => None,
        };
        if let Some(end) = end {
            let color = match end {
                TurnState::Failed => t.diag_error,
                TurnState::TimeLimit => t.diag_warning,
                _ => t.fg_faint,
            };
            return StatusMeta { label: state_label(end), color };
        }
    }
    StatusMeta { label: status_label(state), color: status_color(state, t) }
}

/// Libellés des colonnes du Board (un tour fini est « Terminé » : la tâche attend une consigne).
pub fn column_label(column: Column) -> &'static str {
    status_label(column)
}

/// Teinte de la pastille d'un moteur ; un moteur inconnu reçoit une teinte neutre.
pub fn agent_color_of(engine: &str, t: &Tokens) -> Rgba {
    match engine {
        "claude" => t.agent_claude,
        "codex" => t.agent_codex,
        "opencode" => t.agent_opencode,
        _ => t.fg_faint,
    }
}

/// `agentBg(engine)`.
pub fn agent_color(engine: &str, cx: &App) -> Rgba {
    agent_color_of(engine, cx.tokens())
}

/// Noms des modes du harness, communs aux deux langues et personnalisables via `modeNames`.
/// La description du mode est traduite par le compositeur.
pub fn mode_label(mode: PermissionMode) -> &'static str {
    mode.label()
}

pub const MODES: [PermissionMode; 3] = inser_agents::defaults::PERMISSION_MODES;

// Icônes d'état (14 px), dessinées comme l'original (viewBox 24).
const WORKING: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.2" stroke-dasharray="2.2 3.2" stroke-linecap="round"><circle cx="12" cy="12" r="8"/></svg>"##;
const NEEDS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2"><circle cx="12" cy="12" r="9"/><path d="M12 7v6M12 16.5v.5"/></svg>"##;
const FAILED: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2"><circle cx="12" cy="12" r="9"/><path d="M9 9l6 6M15 9l-6 6"/></svg>"##;
const IDLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2"><circle cx="12" cy="12" r="9"/><path d="M8 12.5l2.7 2.7L16 9.8"/></svg>"##;
const CLOSED: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2"><circle cx="12" cy="12" r="8"/></svg>"##;

/// Icône d'état d'une tâche (14 px). « En cours » tourne (1,6 s par tour).
pub fn status_icon(state: DisplayState, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let (svg, color) = match state {
        DisplayState::Working => (WORKING, t.diag_info),
        DisplayState::Needs => (NEEDS, t.diag_warning),
        DisplayState::Failed => (FAILED, t.diag_error),
        DisplayState::Idle => (IDLE, t.git_added),
        DisplayState::Closed => (CLOSED, t.fg_faint),
    };
    let icon = Icon::default().data(svg.as_bytes()).with_size(px(14.0)).text_color(color).flex_none();
    if state == DisplayState::Working {
        inser_ui::primitives::spin(icon, Duration::from_millis(1600)).into_any_element()
    } else {
        icon.into_any_element()
    }
}

/// Heure courante rafraîchie toutes les `every` ms (anciennetés affichées) : `useNow`.
/// La vue garde la tâche rendue ; la lâcher arrête le rafraîchissement.
pub fn tick_every<V: 'static>(every: Duration, cx: &mut Context<V>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(every).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
}

/// `useNow` : 30 s par défaut.
pub const NOW_EVERY: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duree_regle_uniquement_pour_la_derniere_notice_systeme() {
        use inser_agents::harness::Entry;
        use inser_core::i18n::{Language, with_language};
        let t = Tokens::graphite();
        let mut log = TaskLog::default();
        let mut notice = Entry {
            v: 1, seq: 3, ts_ms: 1, turn: Some(1), role: Role::System, message: None,
            content: vec![Block::Notice { kind: "turn.failed".into(), text: SCHEDULED_TIME_LIMIT_ERROR.into() }], origin: None,
        };
        with_language(Language::French, || {
            log.entries.push(notice.clone());
            let ended = session_status(DisplayState::Idle, Some(&log), &t);
            assert_eq!(ended, StatusMeta { label: "Durée limite atteinte", color: t.diag_warning });
            assert_eq!(session_status(DisplayState::Working, Some(&log), &t), session_status(DisplayState::Working, None, &t));
            notice.role = Role::Assistant;
            log.entries.push(notice);
            assert_eq!(session_status(DisplayState::Idle, Some(&log), &t).label, "Terminé");
        });
    }

    #[test]
    fn un_tour_arrete_ou_en_echec_ne_s_annonce_pas_comme_reussi() {
        use inser_agents::harness::Entry;
        use inser_core::i18n::{Language, with_language};

        let t = Tokens::graphite();
        let mut log = TaskLog::default();
        let notice = |turn, kind: &str, text: &str| Entry {
            v: 1, seq: turn, ts_ms: 0, turn: Some(turn), role: Role::System, message: None,
            content: vec![Block::Notice { kind: kind.into(), text: text.into() }], origin: None,
        };
        let idle = |log: &TaskLog| session_status(DisplayState::Idle, Some(log), &t);
        with_language(Language::French, || {
            assert_eq!(idle(&log).label, "Terminé");
            log.entries.push(notice(1, "turn.failed", "turn stopped before its end: stopped by the user"));
            assert_eq!(idle(&log), StatusMeta { label: "Arrêté", color: t.fg_faint });
            log.entries.push(notice(2, "turn.interrupted", "Bash turn interrupted."));
            assert_eq!(idle(&log), StatusMeta { label: "Interrompu", color: t.fg_faint });
            log.entries.push(notice(3, "turn.failed", "read failed"));
            assert_eq!(idle(&log), StatusMeta { label: "Échec", color: t.diag_error });
            for state in [DisplayState::Needs, DisplayState::Working, DisplayState::Closed, DisplayState::Failed] {
                assert_eq!(session_status(state, Some(&log), &t), session_status(state, None, &t));
            }
        });
        with_language(Language::English, || {
            assert_eq!(idle(&log).label, "Failed");
            let mut answer = notice(4, "turn.failed", "read failed");
            answer.role = Role::Assistant;
            log.entries.push(answer);
            assert_eq!(idle(&log).label, "Done");
            log.entries.last_mut().unwrap().content = vec![Block::text("Finished")];
            assert_eq!(idle(&log).color, t.git_added);
            log.entries.truncate(2);
            assert_eq!(idle(&log).label, "Interrupted");
            log.entries.pop();
            assert_eq!(idle(&log).label, "Stopped");
        });
    }

    #[test]
    fn libelles() {
        assert_eq!(status_label(DisplayState::Needs), "Waiting for your response");
        assert_eq!(column_label(DisplayState::Idle), "Done");
        assert_eq!(mode_label(PermissionMode::Full), "Yolo");
        let t = Tokens::graphite();
        assert_eq!(agent_color_of("inconnu", &t), t.fg_faint);
        assert_eq!(agent_color_of("codex", &t), t.agent_codex);
    }
}
