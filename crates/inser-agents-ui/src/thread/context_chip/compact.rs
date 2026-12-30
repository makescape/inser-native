//! Le panneau « Contexte de la session » ouvert depuis la jauge (US03, T015) : la mesure
//! actuelle et sa nature (mesurée, estimée, indisponible), ce que le moteur peut résumer, puis
//! l'accord explicite (« Annuler » a le focus), l'état en cours, le résultat daté et la
//! différence seulement mesurable. Aucun bouton n'envoie de message ni n'interrompt un tour.
//!
//! [`panel_view`] est pur (testé en anglais et en français) ; [`CompactDialog`] le dessine.

use std::rc::Rc;

use gpui_kit::base::{Button, FocusTrapElement as _, TestSupportExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px,
};
use inser_agents::store::AgentsStore;
use inser_agents::store::compact::{CompactAttempt, CompactOffer, CompactPhase};
use inser_agents::thread::context_usage::{
    CapacitySource, ContextChange, ContextSample, ObservedContext, format_tokens, usage_detail, usage_percent,
};
use inser_agents::zone::{Zone, to_local};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{dialog, dialog_title, focus_ring_bordered, focus_ring_on_fill};
use inser_ui::typography::{self, Typography as _};
use inser_ui::{InserTheme, TokensExt};

use super::Reading;

/// Ce qu'un bouton du panneau demande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelAction {
    /// Accord explicite : la demande part.
    Confirm,
    /// Ferme sans rien demander.
    Cancel,
    /// Relit le journal d'une réduction à l'effet inconnu ; rien n'est renvoyé.
    Recheck,
    /// Efface le résultat affiché.
    Dismiss,
}

/// Ce que montre le panneau.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelView {
    pub title: String,
    pub current: String,
    pub explain: String,
    /// Raison, progression ou issue.
    pub status: Option<String>,
    pub danger: bool,
    pub before: Option<String>,
    pub after: Option<String>,
    /// La différence : chiffrée seulement entre deux mesures comparables.
    pub change: Option<String>,
    pub actions: Vec<(PanelAction, String)>,
    /// Les notes reçues par la session, et leur tour ; `None` sans mémoire.
    pub notes: Option<Vec<String>>,
}

fn clock(zone: &dyn Zone, ms: i64) -> String {
    to_local(zone, ms).format("%H:%M").to_string()
}

fn nature(source: Option<CapacitySource>, total: Option<u64>) -> &'static str {
    match (source, total) {
        (Some(CapacitySource::Estimated), _) => tr("estimated capacity", "capacité estimée"),
        (_, None) => tr("capacity unknown", "capacité inconnue"),
        _ => tr("measured by the engine", "mesurée par le moteur"),
    }
}

fn percent_of(used: u64, total: Option<u64>, source: Option<CapacitySource>) -> Option<String> {
    let p = usage_percent(inser_agents::thread::context_usage::ContextUsage { used, total })?;
    let approx = if source == Some(CapacitySource::Estimated) { "≈ " } else { "" };
    Some(format!("{approx}{}", tr_format!("{p}%", "{p} %")))
}

/// « Now: 90% · 900 / 1,000 tokens · measured by the engine · 14:02 ».
fn current_line(reading: Option<(Reading, Option<i64>)>, zone: &dyn Zone) -> String {
    let Some(((observed, source), at)) = reading else {
        return tr("Now: no measurement yet.", "Maintenant : aucune mesure pour l’instant.").into();
    };
    match observed {
        ObservedContext::Usage(usage) => {
            let mut parts: Vec<String> = percent_of(usage.used, usage.total, source).into_iter().collect();
            parts.push(usage_detail(usage));
            parts.push(nature(source, usage.total).into());
            if let Some(at) = at {
                parts.push(clock(zone, at));
            }
            tr_format!("Now: {}", "Maintenant : {}", parts.join(" · "))
        }
        ObservedContext::Truncated => tr(
            "Now: unavailable, the latest reading was truncated.",
            "Maintenant : indisponible, le dernier relevé est tronqué.",
        ).into(),
        ObservedContext::Compacted => tr(
            "Now: unavailable, no measurement since the last reduction.",
            "Maintenant : indisponible, aucune mesure depuis la dernière réduction.",
        ).into(),
    }
}

fn sample_line(label_en: &'static str, label_fr: &'static str, sample: &ContextSample, zone: &dyn Zone) -> String {
    let usage = sample.usage;
    let mut parts: Vec<String> = percent_of(usage.used, usage.total, sample.source).into_iter().collect();
    parts.push(usage_detail(usage));
    parts.push(nature(sample.source, usage.total).into());
    parts.push(clock(zone, sample.at_ms));
    let label = tr(label_en, label_fr);
    format!("{label}{}", parts.join(" · "))
}

fn change_line(change: ContextChange) -> String {
    match change {
        ContextChange::Freed(1) => tr("1 token freed.", "1 jeton libéré.").into(),
        ContextChange::Freed(n) => {
            let n = format_tokens(n);
            tr_format!("{n} tokens freed.", "{n} jetons libérés.")
        }
        ContextChange::Grew(_) | ContextChange::Unchanged => {
            tr("No decrease measured.", "Aucune baisse mesurée.").into()
        }
        ContextChange::NotComparable(_) => tr(
            "The two measurements aren’t comparable (engine, kind or window differ): no difference is shown.",
            "Les deux mesures ne sont pas comparables (moteur, nature ou fenêtre différents) : aucune différence n’est affichée.",
        ).into(),
        ContextChange::Unknown => tr(
            "Difference unknown: a measurement is missing.",
            "Différence inconnue : une mesure manque.",
        ).into(),
    }
}

fn label(action: PanelAction) -> String {
    match action {
        PanelAction::Confirm => tr("Reduce context", "Réduire le contexte"),
        PanelAction::Cancel => tr("Cancel", "Annuler"),
        PanelAction::Recheck => tr("Check the log", "Consulter le journal"),
        PanelAction::Dismiss => tr("Clear result", "Effacer le résultat"),
    }
    .into()
}

/// Le panneau de `task_id` : `reading` est la mesure de la jauge et son heure.
pub fn panel_view(store: &AgentsStore, task_id: &str, reading: Option<(Reading, Option<i64>)>, zone: &dyn Zone) -> PanelView {
    let mut view = PanelView {
        title: tr("Session context", "Contexte de la session").into(),
        current: current_line(reading, zone),
        explain: tr(
            "Reducing asks the engine to summarize the earlier turns of this session so the next ones have more room. Your draft, the messages you can read in this thread and the session files stay as they are. No message is sent and no turn is interrupted.",
            "Réduire demande au moteur de résumer les tours précédents de cette session pour laisser plus de place aux suivants. Ton brouillon, les messages consultables du fil et les fichiers de la session restent tels quels. Aucun message ne part et aucun tour n’est interrompu.",
        ).into(),
        status: None,
        danger: false,
        before: None,
        after: None,
        change: None,
        notes: None,
        actions: vec![],
    };
    let restricted = store.compaction_restriction(task_id);
    if restricted.is_some() {
        view.explain = tr(
            "This limit only affects manual reduction. Your conversation and session files are unchanged.",
            "Cette limite concerne la réduction manuelle. Le fil et les fichiers de la session restent inchangés.",
        ).into();
    }
    let attempt: Option<&CompactAttempt> = store.compaction(task_id);
    if let Some(a) = attempt {
        if let Some(before) = &a.before {
            view.before = Some(sample_line("Before: ", "Avant : ", before, zone));
        } else if !matches!(a.phase, CompactPhase::Preparing) {
            view.before = Some(tr("Before: no measurement available.", "Avant : aucune mesure disponible.").into());
        }
    }
    let push = |view: &mut PanelView, action: PanelAction| view.actions.push((action, label(action)));
    match attempt.map(|a| &a.phase) {
        Some(CompactPhase::Preparing | CompactPhase::Sending | CompactPhase::Reading) => {
            view.status = Some(tr(
                "Reducing… Queued messages wait until it ends; nothing is interrupted.",
                "Réduction en cours… Les messages en file attendent sa fin ; rien n’est interrompu.",
            ).into());
            push(&mut view, PanelAction::Cancel);
        }
        Some(CompactPhase::Unverified { reason, checked }) => {
            view.status = Some(reason.clone());
            view.danger = true;
            push(&mut view, PanelAction::Recheck);
            if *checked {
                push(&mut view, PanelAction::Dismiss);
            }
            push(&mut view, PanelAction::Cancel);
        }
        Some(CompactPhase::Done(report)) => {
            view.status = Some(tr("Context reduced.", "Contexte réduit.").into());
            let no_immediate = report.after.is_none() && (report.later_turn_at.is_some()
                || !report.log_read || report.mark.is_none() || matches!(reading, Some(((ObservedContext::Usage(_), _), _))));
            view.after = Some(match (&report.after, report.later_turn_at) {
                (Some(after), _) => sample_line("After: ", "Après : ", after, zone),
                (_, Some(at)) => {
                    let time = clock(zone, at);
                    tr_format!(
                        "After: the {time} measurement already includes another turn.",
                        "Après : la mesure de {time} inclut déjà un autre tour."
                    )
                }
                _ if no_immediate => tr(
                    "After: no verified measurement immediately after the reduction.",
                    "Après : aucune mesure immédiate vérifiable.",
                ).into(),
                _ => tr("After: no new measurement yet.", "Après : aucune nouvelle mesure pour l’instant.").into(),
            });
            view.change = Some(if no_immediate {
                tr("The effect of the reduction can’t be isolated.", "Impossible d’isoler le gain de la réduction.").into()
            } else {
                change_line(report.change)
            });
            push(&mut view, PanelAction::Dismiss);
            push(&mut view, PanelAction::Cancel);
        }
        Some(CompactPhase::Failed(reason)) => {
            let reason = restricted.unwrap_or(reason);
            view.status = Some(tr_format!("{reason} Your draft is unchanged.", "{reason} Ton brouillon est inchangé."));
            view.danger = true;
            push(&mut view, PanelAction::Dismiss);
            push(&mut view, PanelAction::Cancel);
        }
        None => match store.compaction_offer(task_id) {
            CompactOffer::Ready => {
                push(&mut view, PanelAction::Cancel);
                push(&mut view, PanelAction::Confirm);
            }
            CompactOffer::Busy => push(&mut view, PanelAction::Cancel),
            CompactOffer::Unavailable(reason) => {
                view.status = Some(reason);
                push(&mut view, PanelAction::Cancel);
            }
        },
    }
    // Le libellé « Annuler » ne vaut qu'avant une demande ; ensuite, il ferme.
    if !view.actions.iter().any(|(a, _)| *a == PanelAction::Confirm) {
        for (action, text) in &mut view.actions {
            if *action == PanelAction::Cancel {
                *text = tr("Close", "Fermer").into();
            }
        }
    }
    view
}

type Handler = Rc<dyn Fn(PanelAction, &mut Window, &mut App)>;

/// Le dialogue, posé au-dessus de la fenêtre.
#[derive(IntoElement)]
pub struct CompactDialog {
    id: ElementId,
    view: PanelView,
    on_action: Handler,
}

impl CompactDialog {
    pub fn new(id: impl Into<ElementId>, view: PanelView, on_action: impl Fn(PanelAction, &mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), view, on_action: Rc::new(on_action) }
    }
}

impl RenderOnce for CompactDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let scale = InserTheme::get(cx).text_scale();
        // « Annuler » (ou « Fermer ») prend le focus : rien ne part sur un Entrée de trop.
        let focus = window.use_keyed_state(ElementId::Name(format!("{:?}-focus", self.id).into()), cx, |w, cx| {
            let cancel = cx.focus_handle();
            w.focus(&cancel, cx);
            (cx.focus_handle(), cancel)
        });
        let (dialog_focus, cancel_focus) = focus.read(cx).clone();
        let viewport = window.viewport_size();
        let view = self.view;
        let title: SharedString = view.title.clone().into();
        let (on_bg, on_key) = (self.on_action.clone(), self.on_action.clone());
        let line = |id: &'static str, text: String, color| {
            div().id(id).role(gpui_kit::Role::Label).aria_label(SharedString::from(text.clone())).text_color(color).child(text)
        };
        let buttons = view.actions.iter().map(|(action, text)| {
            let (action, text) = (*action, text.clone());
            let run = self.on_action.clone();
            let fallback = cancel_focus.clone();
            let primary = action == PanelAction::Confirm;
            let id: &'static str = match action {
                PanelAction::Confirm => "context-compact-confirm",
                PanelAction::Cancel => "context-compact-cancel",
                PanelAction::Recheck => "context-compact-recheck",
                PanelAction::Dismiss => "context-compact-dismiss",
            };
            Button::new(id)
                .focus_visible(move |d| d.shadow(if primary { focus_ring_on_fill(t.accent, t.chrome) } else { vec![focus_ring_bordered(t.accent)] }))
                .h(px(28.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .px(px(12.0))
                .cursor_pointer()
                .map(|d| {
                    if primary {
                        d.bg(t.fg).text_color(t.chrome).font_weight(typography::BUTTON_PRIMARY.rendered_weight()).hover(move |s| s.bg(t.fg_soft))
                    } else {
                        d.border_1().border_color(t.hairline).text_color(t.fg_soft).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    }
                })
                .when(action == PanelAction::Cancel, |d| d.track_focus(&cancel_focus))
                .accessibility_label(text.clone())
                .child(text)
                .on_click(move |_, w, cx| {
                    // L’action validée disparaît à la prochaine frame. Le focus doit rester
                    // dans la boîte pour que la touche Échap ne parte pas dans le fil.
                    cx.stop_propagation();
                    w.focus(&fallback, cx);
                    run(action, w, cx);
                })
        });
        let body = div()
            .id("context-compact-body")
            .whitespace_normal()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .min_h_0()
            .gap(px(8.0))
            .overflow_y_scroll()
            .px(px(16.0))
            .py(px(12.0))
            .text_role(typography::DIALOG_DESCRIPTION, cx)
            .text_color(t.fg_soft)
            .child(line("context-compact-current", view.current.clone(), t.fg))
            .child(line("context-compact-explain", view.explain.clone(), t.fg_soft))
            .when_some(view.status.clone(), |d, s| {
                d.child(line("context-compact-status", s, if view.danger { t.diag_error } else { t.fg }).test_support())
            })
            .when_some(view.before.clone(), |d, s| d.child(line("context-compact-before", s, t.fg_soft)))
            .when_some(view.after.clone(), |d, s| d.child(line("context-compact-after", s, t.fg_soft)))
            .when_some(view.change.clone(), |d, s| d.child(line("context-compact-change", s, t.fg).test_support()))
            .when_some(view.notes.clone(), |d, notes| {
                // « Reçues » : personne ne sait ce que le modèle en a fait.
                let title = tr("Notes received by this session", "Notes reçues par cette session");
                let empty = notes.is_empty().then(|| tr("None so far.", "Aucune pour l’instant.").to_string());
                let said = notes.into_iter().chain(empty).collect::<Vec<_>>().join("\n");
                d.child(line("context-notes-title", title.into(), t.fg).mt(px(4.0))).child(line("context-notes", said, t.fg_soft).test_support())
            });
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .id(self.id.clone())
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_, w, cx| on_bg(PanelAction::Cancel, w, cx))
                    .child(
                        dialog(
                            dialog_title(title.clone(), cx).id("context-compact-title").role(gpui_kit::Role::Heading).aria_label(title.clone()),
                            div().flex().flex_col().min_h_0().child(body).child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .border_t_1()
                                    .border_color(t.hairline)
                                    .px(px(16.0))
                                    .py(px(10.0))
                                    .text_role(typography::BUTTON, cx)
                                    .children(buttons),
                            ),
                            cx,
                        )
                        .id("context-compact")
                        .whitespace_normal()
                        .role(gpui_kit::Role::Dialog)
                        .aria_label(title)
                        .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
                        .key_context("AgentsOverlay")
                        .track_focus(&dialog_focus)
                        .tab_stop(false)
                        .w(px(448.0 * scale).min(viewport.width - px(32.0)))
                        .max_h(viewport.height - px(64.0))
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_key_down(move |e: &KeyDownEvent, w, cx| {
                            cx.stop_propagation();
                            if e.keystroke.key == "escape" {
                                on_key(PanelAction::Cancel, w, cx);
                            }
                        })
                        .focus_trap("context-compact-trap", &dialog_focus),
                    ),
            ),
        )
        .with_priority(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::store::compact::{CompactAnswer, CompactReport};
    use inser_agents::thread::context_usage::{CompactionMark, ContextUsage};
    use inser_agents::zone::FixedZone;
    use inser_core::i18n::{Language, with_language};

    const T: &str = "desk-1795940000000-aaaaaa";
    const ZONE: FixedZone = FixedZone(0);
    // 14:02 et 14:05 UTC.
    const AT_BEFORE: i64 = 1_795_940_000_000 - (1_795_940_000_000 % 86_400_000) + 14 * 3_600_000 + 2 * 60_000;
    const AT_AFTER: i64 = AT_BEFORE + 3 * 60_000;

    fn sample(used: u64, total: u64, at_ms: i64) -> ContextSample {
        ContextSample {
            task_id: T.into(),
            engine: "claude".into(),
            kind: "engine.claude.context".into(),
            seq: 1,
            at_ms,
            turn: Some(1),
            usage: ContextUsage { used, total: Some(total) },
            source: Some(CapacitySource::Measured),
            model: None,
        }
    }

    fn with_phase(phase: CompactPhase) -> AgentsStore {
        let mut store = AgentsStore::empty();
        store.compaction.attempts.insert(T.into(), CompactAttempt {
            attempt: 1,
            engine: "claude".into(),
            instance: "claude".into(),
            requested_at: AT_BEFORE,
            reference_seq: 1,
            before: Some(sample(900, 1_000, AT_BEFORE)),
            answer: Some(CompactAnswer::Accepted),
            phase,
        });
        store
    }

    fn done(after: Option<ContextSample>, change: ContextChange) -> CompactPhase {
        CompactPhase::Done(Box::new(CompactReport {
            after, later_turn_at: None, change,
            mark: Some(CompactionMark { seq: 2, at_ms: AT_AFTER, turn: Some(1) }), log_read: true,
        }))
    }

    fn actions(view: &PanelView) -> Vec<PanelAction> {
        view.actions.iter().map(|(a, _)| *a).collect()
    }

    // Mesure : avant et après datés à part, 500 libérés ; en anglais puis en français.
    #[test]
    fn difference_mesurable_et_dates_en_anglais_et_en_francais() {
        let store = with_phase(done(Some(sample(400, 1_000, AT_AFTER)), ContextChange::Freed(500)));
        let view = panel_view(&store, T, None, &ZONE);
        assert_eq!(view.before.as_deref(), Some("Before: 90% · 900 / 1,000 tokens · measured by the engine · 14:02"));
        assert_eq!(view.after.as_deref(), Some("After: 40% · 400 / 1,000 tokens · measured by the engine · 14:05"));
        assert_eq!(view.change.as_deref(), Some("500 tokens freed."));
        assert_eq!(change_line(ContextChange::Freed(1)), "1 token freed.");
        assert_eq!(actions(&view), [PanelAction::Dismiss, PanelAction::Cancel]);
        assert_eq!(view.actions[1].1, "Close");
        with_language(Language::French, || {
            let view = panel_view(&store, T, None, &ZONE);
            assert_eq!(view.before.as_deref(), Some("Avant : 90 % · 900 / 1\u{202f}000 jetons · mesurée par le moteur · 14:02"));
            assert_eq!(view.change.as_deref(), Some("500 jetons libérés."));
            assert_eq!(change_line(ContextChange::Freed(1)), "1 jeton libéré.");
            assert_eq!(view.status.as_deref(), Some("Contexte réduit."));
            assert_eq!(view.actions[1].1, "Fermer");
        });
    }

    // Résultat inconnu ou mesures non comparables : aucun chiffre de gain.
    #[test]
    fn resultat_inconnu_ou_non_comparable_sans_chiffre() {
        let unknown = panel_view(&with_phase(done(None, ContextChange::Unknown)), T, None, &ZONE);
        assert!(unknown.after.as_deref().is_some_and(|a| a.starts_with("After: no new measurement")));
        assert_eq!(unknown.change.as_deref(), Some("Difference unknown: a measurement is missing."));
        let other = done(Some(sample(400, 2_000, AT_AFTER)), ContextChange::NotComparable(inser_agents::thread::context_usage::Mismatch::Window));
        let view = panel_view(&with_phase(other), T, None, &ZONE);
        assert!(!view.change.as_deref().unwrap().chars().any(|c| c.is_ascii_digit()), "{:?}", view.change);
    }

    #[test]
    fn dev_ins_177_une_jauge_mesuree_ne_promet_plus_une_mesure_a_venir() {
        let store = with_phase(done(None, ContextChange::Unknown));
        let current = ((ObservedContext::Usage(ContextUsage { used: 13_431, total: Some(1_000_000) }),
            Some(CapacitySource::Measured)), Some(AT_AFTER + 60_000));
        with_language(Language::French, || {
            let view = panel_view(&store, T, Some(current), &ZONE);
            assert!(view.current.contains("13\u{202f}431"));
            let after = view.after.as_deref().unwrap();
            assert!(after.contains("immédiate") && !after.contains("s’affichera"), "{after}");
            assert!(view.change.as_deref().unwrap().contains("isoler"));
            assert_eq!(actions(&view), [PanelAction::Dismiss, PanelAction::Cancel]);
        });
    }

    #[gpui_kit::test]
    fn dev_ins_177_la_jauge_et_le_resultat_suivent_la_meme_lecture_du_tour_suivant(cx: &mut gpui_kit::TestAppContext) {
        use super::super::ContextChip;
        use gpui_kit::AppContext;
        use inser_agents::harness::{HarnessClient, TaskState, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::store::HarnessLink;
        use serde_json::json;
        use std::sync::Arc;

        const BEFORE: i64 = (5 * 60 + 19) * 60_000;
        const MARK: i64 = BEFORE + 60_000;
        const NEXT: i64 = MARK + 60_000;
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async {
            Ok(json!([
                {"taskId":T, "seq":686, "turn":7, "tsMs":NEXT, "kind":"engine.claude.context",
                    "payload":{"model":"haiku", "usedTokens":13431, "maxTokens":1000000}},
                {"taskId":T, "seq":685, "turn":7, "tsMs":NEXT-1000, "kind":"engine.claude.request",
                    "payload":{"model":"haiku", "inputTokens":13201}},
                {"taskId":T, "seq":671, "turn":7, "tsMs":MARK+1000, "kind":"turn.started", "payload":{}},
                {"taskId":T, "seq":669, "turn":null, "tsMs":MARK, "kind":"runtime.compacted", "payload":{}},
                {"taskId":T, "seq":654, "turn":6, "tsMs":BEFORE, "kind":"engine.claude.context",
                    "payload":{"model":"haiku", "usedTokens":14448, "maxTokens":1000000}}
            ]))
        }))));
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| {
                let mut store = with_phase(done(None, ContextChange::Unknown));
                let a = store.compaction.attempts.get_mut(T).unwrap();
                a.reference_seq = 654;
                a.requested_at = BEFORE + 1_000;
                a.before = Some(ContextSample {
                    seq: 654, turn: Some(6), model: Some("haiku".into()), ..sample(14_448, 1_000_000, BEFORE)
                });
                let CompactPhase::Done(report) = &mut a.phase else { unreachable!() };
                report.mark = Some(CompactionMark { seq: 669, at_ms: MARK, turn: None });
                store.compaction.revisions.insert(T.into(), 1);
                store.connected = true;
                store.link = HarnessLink::Ready;
                store.harness_methods = Some(["harness_journal".to_owned()].into());
                store.tasks.insert(T.into(), serde_json::from_value(json!({
                    "taskId":T, "engine":"claude", "instance":"claude", "state":"running", "repo":"repo"
                })).unwrap());
                store
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        let window = cx.add_window(|w, cx| ContextChip::new(T, w, cx));
        cx.run_until_parked();
        assert!(mock.calls_to("harness_journal").is_empty());
        store.update(cx, |s, cx| {
            s.tasks.get_mut(T).unwrap().state = TaskState::Idle;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window.into(), |view, _, cx| {
            let entity = view.downcast::<ContextChip>().unwrap();
            let chip = entity.read(cx);
            let reading = chip.reading.map(|r| (r, chip.reading_at));
            let store = store.read(cx);
            assert_eq!(store.compaction_revision(T), 1);
            with_language(Language::French, || {
                let view = panel_view(store, T, reading, &ZONE);
                assert!(view.before.as_deref().unwrap().contains("14\u{202f}448"));
                assert!(view.current.contains("13\u{202f}431") && view.current.contains("05:21"), "{}", view.current);
                assert_eq!(view.after.as_deref(), Some("Après : la mesure de 05:21 inclut déjà un autre tour."));
                assert_eq!(view.change.as_deref(), Some("Impossible d’isoler le gain de la réduction."));
                assert_eq!(actions(&view), [PanelAction::Dismiss, PanelAction::Cancel]);
            });
            let en = panel_view(store, T, reading, &ZONE);
            assert_eq!(en.after.as_deref(), Some("After: the 05:21 measurement already includes another turn."));
            assert_eq!(en.change.as_deref(), Some("The effect of the reduction can’t be isolated."));
        }).unwrap();
        assert_eq!(mock.calls_to("harness_journal").len(), 1);
        assert!(mock.calls_to("harness_compact").is_empty());
        assert!(mock.calls_to("harness_send").is_empty());
    }

    // En cours : pas d'accord possible, la file attend ; refus : la raison et le brouillon intact ;
    // effet inconnu : consulter le journal, jamais renvoyer.
    #[test]
    fn en_cours_refus_et_effet_inconnu() {
        let busy = panel_view(&with_phase(CompactPhase::Sending), T, None, &ZONE);
        assert_eq!(actions(&busy), [PanelAction::Cancel]);
        assert!(busy.status.as_deref().unwrap().starts_with("Reducing…"));
        let failed = panel_view(&with_phase(CompactPhase::Failed("The reduction was refused: x. Nothing changed.".into())), T, None, &ZONE);
        assert!(failed.danger && failed.status.as_deref().unwrap().ends_with("Your draft is unchanged."));
        let unverified = panel_view(&with_phase(CompactPhase::Unverified { reason: "lost".into(), checked: false }), T, None, &ZONE);
        assert_eq!(actions(&unverified), [PanelAction::Recheck, PanelAction::Cancel]);
        let checked = panel_view(&with_phase(CompactPhase::Unverified { reason: "lost".into(), checked: true }), T, None, &ZONE);
        assert_eq!(actions(&checked), [PanelAction::Recheck, PanelAction::Dismiss, PanelAction::Cancel]);
        for view in [busy, failed, unverified, checked] {
            assert!(!actions(&view).contains(&PanelAction::Confirm));
        }
    }

    // Sans tentative : la raison d'indisponibilité, ou l'accord explicite avec « Annuler ».
    #[test]
    fn indisponible_ou_accord_explicite_et_mesure_actuelle() {
        let store = AgentsStore::empty();
        let view = panel_view(&store, T, None, &ZONE);
        assert_eq!(view.status.as_deref(), Some("Unknown session."));
        assert_eq!(actions(&view), [PanelAction::Cancel]);
        assert_eq!(view.current, "Now: no measurement yet.");
        let measured = ((ObservedContext::Usage(ContextUsage { used: 900, total: Some(1_000) }), Some(CapacitySource::Measured)), Some(AT_BEFORE));
        assert_eq!(current_line(Some(measured), &ZONE), "Now: 90% · 900 / 1,000 tokens · measured by the engine · 14:02");
        let estimated = ((ObservedContext::Usage(ContextUsage { used: 900, total: Some(1_000) }), Some(CapacitySource::Estimated)), None);
        assert_eq!(current_line(Some(estimated), &ZONE), "Now: ≈ 90% · 900 / 1,000 tokens · estimated capacity");
        let unknown = ((ObservedContext::Usage(ContextUsage { used: 900, total: None }), None), None);
        assert_eq!(current_line(Some(unknown), &ZONE), "Now: 900 tokens · capacity unknown");
        assert!(current_line(Some(((ObservedContext::Compacted, None), None)), &ZONE).contains("no measurement since the last reduction"));
        with_language(Language::French, || {
            assert!(current_line(Some(((ObservedContext::Truncated, None), None)), &ZONE).starts_with("Maintenant : indisponible"));
            assert_eq!(panel_view(&store, T, None, &ZONE).actions[0].1, "Fermer");
        });
        assert!(label(PanelAction::Confirm) == "Reduce context" && label(PanelAction::Cancel) == "Cancel");
    }
}
