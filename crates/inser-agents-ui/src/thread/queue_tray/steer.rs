//! Barre de guidage (US01, FR-001), posée en tête du plateau de la file : pendant un tour, le texte
//! du brouillon peut « Guider ce tour », « Mettre en file » ou « Envoyer maintenant et
//! interrompre ». Le guidage vise le tour affiché, texte seul ; son indisponibilité est dite en
//! clair, le texte reste au brouillon. Une consigne sans réponse reste « à vérifier » : le journal
//! se consulte, puis l'utilisateur décide. Chaque commande est un bouton focalisable au clavier.

use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::harness::TaskState;
use inser_agents::store::{AgentsStore, SteerIntent, SteerJournal, SteerNotice, SteerOffer, SteerOutcome, SteerPhase};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _};

/// Ce que le compositeur fait du brouillon pour la barre : le mettre en file, ou l'envoyer
/// maintenant en interrompant le tour (ses chemins habituels, modèle et mode compris).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerChoice {
    Guide,
    Queue,
    Interrupt,
}

/// Branché par le compositeur ([`super::QueueTray::composer_actions`]).
pub type ComposerActions = Rc<dyn Fn(ComposerChoice, &mut Window, &mut App)>;

/// Une commande de la barre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarAction {
    Guide,
    Queue,
    Interrupt,
    ReadJournal,
    MarkReceived,
    KeepText,
    Dismiss,
}

impl BarAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Guide => tr("Guide this turn", "Guider ce tour"),
            Self::Queue => tr("Queue", "Mettre en file"),
            Self::Interrupt => tr("Send now and interrupt", "Envoyer maintenant et interrompre"),
            Self::ReadJournal => tr("Check the log", "Consulter le journal"),
            Self::MarkReceived => tr("It was received", "Elle a été reçue"),
            Self::KeepText => tr("Not received, keep my text", "Pas reçue, garder mon texte"),
            Self::Dismiss => tr("Dismiss", "Masquer"),
        }
    }

    /// Identifiant stable de l'élément (tests et captures).
    pub fn element_id(self) -> &'static str {
        match self {
            Self::Guide => "steer-guide",
            Self::Queue => "steer-queue",
            Self::Interrupt => "steer-interrupt",
            Self::ReadJournal => "steer-journal",
            Self::MarkReceived => "steer-received",
            Self::KeepText => "steer-keep",
            Self::Dismiss => "steer-dismiss",
        }
    }

    fn icon(self) -> Option<Lucide> {
        match self {
            Self::Guide => Some(Lucide::CornerDownRight),
            Self::Interrupt => Some(Lucide::CornerDownLeft),
            Self::ReadJournal => Some(Lucide::RefreshCw),
            Self::Dismiss => Some(Lucide::X),
            _ => None,
        }
    }
}

/// Ton de la barre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarTone {
    Neutral,
    Warning,
}

/// Ce que montre la barre (pur).
#[derive(Debug, Clone, PartialEq)]
pub struct BarModel {
    /// Le tour que vise « Guider ce tour », tel qu'affiché.
    pub turn: Option<u32>,
    pub headline: String,
    /// Motif d'indisponibilité, raison de la vérification ou dernier résultat.
    pub detail: Option<String>,
    pub tone: BarTone,
    /// Les commandes, et si elles sont actives.
    pub actions: Vec<(BarAction, bool)>,
    /// Le journal relu, une ligne par événement.
    pub journal: Option<Result<Vec<String>, String>>,
}

/// Ce que lit la barre.
#[derive(Debug, Clone, PartialEq)]
pub struct BarInput {
    pub state: TaskState,
    pub text: String,
    pub files: usize,
    pub offer: SteerOffer,
    pub intent: Option<SteerIntent>,
    pub journal: Option<SteerJournal>,
    pub notice: Option<SteerNotice>,
    /// Le compositeur a branché « Mettre en file » et « Envoyer maintenant et interrompre ».
    pub composer: bool,
}

fn journal_lines(journal: &SteerJournal) -> Option<Result<Vec<String>, String>> {
    match journal {
        SteerJournal::Reading => None,
        SteerJournal::Failed(e) => Some(Err(e.clone())),
        SteerJournal::Read(lines) if lines.is_empty() => Some(Ok(vec![tr(
            "No event for this session. Nothing proves the instruction was received.",
            "Aucun événement pour cette session. Rien ne prouve que la consigne a été reçue.",
        ).into()])),
        SteerJournal::Read(lines) => Some(Ok(lines
            .iter()
            .map(|l| match l.turn {
                Some(turn) => tr_format!("#{} · turn {turn} · {}", "n° {} · tour {turn} · {}", l.seq, l.kind),
                None => tr_format!("#{} · {}", "n° {} · {}", l.seq, l.kind),
            })
            .collect())),
    }
}

/// La barre de la session, ou rien (pas de tour, pas de texte, rien en attente).
pub fn bar_model(input: &BarInput) -> Option<BarModel> {
    let notice = input.notice.as_ref().map(|n| n.text.clone());
    let notice_tone = match input.notice.as_ref().map(|n| n.outcome) {
        Some(SteerOutcome::Received) | None => BarTone::Neutral,
        Some(_) => BarTone::Warning,
    };
    if let Some(intent) = &input.intent {
        let turn = intent.turn;
        return Some(match intent.phase {
            SteerPhase::Sending => BarModel {
                turn: Some(turn),
                headline: tr_format!("Sending the instruction to turn {turn}…", "Envoi de la consigne au tour {turn}…"),
                detail: None,
                tone: BarTone::Neutral,
                actions: vec![],
                journal: None,
            },
            SteerPhase::Unverified => {
                let read = matches!(input.journal, Some(SteerJournal::Read(_)));
                let reading = matches!(input.journal, Some(SteerJournal::Reading));
                let why = intent.reason.clone().unwrap_or_default();
                BarModel {
                    turn: Some(turn),
                    headline: tr_format!("Instruction for turn {turn}: to verify", "Consigne du tour {turn} : à vérifier"),
                    detail: Some(tr_format!(
                        "{why} Nothing will be resent automatically. Check the log, then decide.",
                        "{why} Rien ne sera renvoyé seul. Consulte le journal, puis décide."
                    ).trim().to_string()),
                    tone: BarTone::Warning,
                    actions: vec![
                        (BarAction::ReadJournal, !reading),
                        (BarAction::MarkReceived, read),
                        (BarAction::KeepText, read),
                    ],
                    journal: input.journal.as_ref().and_then(journal_lines),
                }
            }
        });
    }
    let running = input.state == TaskState::Running;
    let has_text = !input.text.trim().is_empty();
    // Un harness sans guidage (ou pas encore relu) garde le plateau et le compositeur d'avant.
    if !running || (!has_text && input.files == 0) || input.offer == SteerOffer::Absent {
        return notice.map(|text| BarModel {
            turn: None,
            headline: text,
            detail: None,
            tone: notice_tone,
            actions: vec![(BarAction::Dismiss, true)],
            journal: None,
        });
    }
    let turn = match &input.offer {
        SteerOffer::Ready { turn } => Some(*turn),
        _ => None,
    };
    let files_reason = (input.files > 0).then(|| tr(
        "Guidance takes text only: remove the attachments, or queue the message.",
        "Le guidage n’accepte que du texte : retire les pièces jointes, ou mets le message en file.",
    ).to_string());
    let unavailable = match &input.offer {
        SteerOffer::Unavailable(reason) => Some(reason.clone()),
        _ => None,
    };
    let guide = turn.is_some() && files_reason.is_none() && has_text;
    let mut actions = vec![(BarAction::Guide, guide)];
    if input.composer {
        actions.push((BarAction::Queue, true));
        actions.push((BarAction::Interrupt, true));
    }
    if notice.is_some() {
        actions.push((BarAction::Dismiss, true));
    }
    let hint = (!input.composer).then(|| tr(
        "Enter queues the text. To interrupt, queue it, then choose “Send now”.",
        "Entrée met le texte en file. Pour interrompre, mets-le en file puis choisis « Envoyer maintenant ».",
    ).to_string());
    let detail = [notice, unavailable.clone(), files_reason.clone(), hint].into_iter().flatten().collect::<Vec<_>>().join(" ");
    Some(BarModel {
        turn,
        headline: match turn {
            Some(turn) => tr_format!("During turn {turn}", "Pendant le tour {turn}"),
            None => tr("During this turn", "Pendant ce tour").to_string(),
        },
        detail: (!detail.is_empty()).then_some(detail),
        tone: if unavailable.is_some() || files_reason.is_some() || notice_tone == BarTone::Warning { BarTone::Warning } else { BarTone::Neutral },
        actions,
        journal: None,
    })
}

fn input_for(id: &str, composer: bool, cx: &mut App) -> Option<BarInput> {
    let (store, drafts) = (AgentsStore::global(cx), DraftsStore::global(cx));
    let draft = drafts.read(cx).draft(id);
    let s = store.read(cx);
    let task = s.tasks.get(id)?;
    Some(BarInput {
        state: task.state,
        text: draft.text,
        files: draft.files.len(),
        offer: s.steer_offer(id),
        intent: s.steering.intents.get(id).cloned(),
        journal: s.steer_journal(id).cloned(),
        notice: s.steer_notice(id).cloned(),
        composer,
    })
}

fn act(id: String, action: BarAction, turn: Option<u32>, attempt: Option<&str>, composer: Option<ComposerActions>, window: &mut Window, cx: &mut App) {
    let store = AgentsStore::global(cx);
    if matches!(action, BarAction::ReadJournal | BarAction::MarkReceived | BarAction::KeepText)
        && store.read(cx).steering.intents.get(&id).is_none_or(|i| attempt != Some(i.attempt.as_str()))
    {
        return;
    }
    match action {
        BarAction::Guide => {
            if let Some(f) = composer {
                return f(ComposerChoice::Guide, window, cx);
            }
            let Some(turn) = turn else { return };
            let draft = DraftsStore::global(cx).read(cx).draft(&id);
            // Refusé : le store le dit dans la barre ; le texte reste.
            let _ = store.update(cx, |s, cx| s.steer_turn(&id, turn, &draft.text, draft.files.len(), cx));
        }
        BarAction::Queue | BarAction::Interrupt => {
            if let Some(f) = composer {
                f(if action == BarAction::Queue { ComposerChoice::Queue } else { ComposerChoice::Interrupt }, window, cx);
            }
        }
        BarAction::ReadJournal => store.update(cx, |s, cx| s.read_steer_journal(&id, cx)).detach(),
        BarAction::MarkReceived | BarAction::KeepText => {
            if let Err(e) = store.update(cx, |s, cx| s.resolve_steer(&id, action == BarAction::MarkReceived, cx)) {
                inser_agents::toasts::toast(cx, e, inser_agents::toasts::Tone::Error, Default::default());
            }
        }
        BarAction::Dismiss => store.update(cx, |s, cx| s.dismiss_steer_notice(&id, cx)),
    }
}

/// La barre de guidage de `id` ; `None` : rien à montrer.
pub fn steer_bar(id: &str, composer: Option<ComposerActions>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    // La vue du fil n'observe pas les brouillons : la barre suit la frappe d'elle-même.
    let drafts = DraftsStore::global(cx);
    window.use_keyed_state(SharedString::from(format!("steer-drafts-{id}")), cx, move |_, cx| {
        cx.observe(&drafts, |_, _, cx| cx.notify())
    });
    let input = input_for(id, composer.is_some(), cx)?;
    let queued = input.intent.as_ref().is_some_and(|i| i.queued_id.is_some());
    let model = bar_model(&input)?;
    let th = ThreadTheme::get(cx);
    let tone = match model.tone {
        BarTone::Neutral => th.muted_fg,
        BarTone::Warning => th.warning_fg,
    };
    let turn = model.turn;
    let buttons = model.actions.iter().map(|&(action, enabled)| {
        let id = id.to_string();
        let attempt = input.intent.as_ref().map(|intent| intent.attempt.clone());
        let composer = composer.clone();
        let primary = action == BarAction::Guide;
        let (hover, fg) = (th.accent, th.foreground);
        let label: SharedString = match (action, turn) {
            (BarAction::Guide, Some(turn)) => tr_format!("Guide turn {turn}", "Guider le tour {turn}").into(),
            (BarAction::KeepText, _) if queued => tr("Not received, keep in queue", "Pas reçue, garder en file").into(),
            _ => action.label().into(),
        };
        Button::new(action.element_id())
            .accessibility_label(label.clone())
            .when(!enabled, |b| b.aria_description(model.detail.clone().unwrap_or_default()))
            .disabled(!enabled)
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .whitespace_nowrap()
            .map(|b| if primary { b.bg(th.secondary).text_color(th.foreground) } else { b.text_color(th.muted_fg) })
            .when(!enabled, |b| b.opacity(0.5))
            .when(enabled, |b| b.cursor_pointer().hover(move |s| s.bg(hover).text_color(fg)))
            .when_some(action.icon(), |b, icon| b.child(Icon::new(icon).with_size(th.rem(0.75))))
            .when(action != BarAction::Dismiss, |b| b.child(label.clone()))
            .when(enabled, |b| b.on_click(move |_, window, cx| act(id.clone(), action, turn, attempt.as_deref(), composer.clone(), window, cx)))
            .into_any_element()
    });
    let journal = model.journal.clone();
    Some(
        div()
            .id(SharedString::from(format!("steer-{id}")))
            .mb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .px(px(8.0))
            .py(px(6.0))
            .th_role(typography::QUEUE_ITEM, &th)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("steer-headline")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(model.headline.clone())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(th.foreground)
                            .child(model.headline.clone())
                            .test_support(),
                    )
                    .children(buttons),
            )
            .when_some(model.detail.clone(), |d, detail| {
                d.child(
                    div()
                        .id("steer-detail")
                        .role(gpui_kit::Role::Label)
                        .aria_label(SharedString::from(detail.clone()))
                        .text_color(tone)
                        .child(detail)
                        .test_support(),
                )
            })
            .when_some(journal, |d, journal| {
                let (lines, failed) = match journal {
                    Ok(lines) => (lines, false),
                    Err(e) => (vec![e], true),
                };
                d.child(
                    div()
                        .id("steer-log")
                        .role(gpui_kit::Role::List)
                        .aria_label(tr("Harness log", "Journal du harness"))
                        .flex()
                        .flex_col()
                        .max_h(th.rem(7.0))
                        .overflow_y_scroll()
                        .text_color(if failed { th.warning_fg } else { th.muted_fg })
                        .children(lines.into_iter().map(|line| div().child(line)))
                        .test_support(),
                )
            })
            .test_support()
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::AppContext as _;
    use inser_agents::store::{SteerJournalLine, SteerOutcome};
    use inser_core::i18n::{Language, with_language};

    fn input() -> BarInput {
        BarInput {
            state: TaskState::Running,
            text: "garde l’API publique".into(),
            files: 0,
            offer: SteerOffer::Ready { turn: 7 },
            intent: None,
            journal: None,
            notice: None,
            composer: true,
        }
    }

    fn intent(phase: SteerPhase) -> SteerIntent {
        SteerIntent {
            attempt: "steer-1".into(),
            queued_id: None,
            task_id: "desk-abc".into(),
            profile: "/p".into(),
            engine: "codex".into(),
            turn: 7,
            text: "garde l’API publique".into(),
            at: 1,
            phase,
            reason: Some("La réponse s’est perdue.".into()),
        }
    }

    fn actions(m: &BarModel) -> Vec<(BarAction, bool)> {
        m.actions.clone()
    }

    /// Fixture rendable : le fil « a » de Codex, tour 7 en cours, brouillon « garde l’API
    /// publique », guidage annoncé pour `engines`. Le harness simulé répond `reply` à
    /// `harness_steer` et compte les appels.
    fn rendered(
        cx: &mut gpui_kit::TestAppContext,
        engines: &[&str],
        reply: serde_json::Value,
    ) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<AgentsStore>, inser_agents::harness::mock::MockHarness) {
        use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions, size};
        use inser_agents::compose::drafts::Draft;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{Block, Entry, HarnessClient, PermissionMode, Role, SessionProtocols, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::HarnessLink;
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_steer", Some(std::sync::Arc::new(move |_, _| {
            let reply = reply.clone();
            Box::pin(async move { Ok(reply) })
        })));
        let engines: Vec<String> = engines.iter().map(|e| e.to_string()).collect();
        let (window, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                let task = serde_json::from_value(serde_json::json!({
                    "taskId": "a", "repo": "/r", "engine": "codex", "state": "running"
                })).expect("session");
                s.tasks.insert("a".into(), task);
                s.models.insert("codex".into(), vec![]);
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.rpc_protocol = Some(4);
                s.harness_methods = Some(["harness_steer".to_string()].into());
                s.session_protocols = SessionProtocols { steer_protocol: Some(1), steering_engines: engines, ..Default::default() };
                let log = s.logs.entry("a".into()).or_default();
                log.loaded = true;
                log.entries.push(Entry { v: 1, seq: 1, ts_ms: 1, turn: Some(7), role: Role::User, message: None, content: vec![Block::text("Tour 7.")], origin: None });
                s
            });
            AgentsStore::set_global(cx, store.clone());
            DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", Draft::text("garde l’API publique"), cx));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
                ..Default::default()
            };
            let (window, _) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::thread::view::ThreadView::new("a", w, cx))).unwrap();
            (window, store)
        });
        (window, store, mock)
    }

    // Rendu : la barre montre le tour visé ; un clic sur « Guider le tour 7 » envoie une seule
    // consigne, sans arrêt ni départ ; l'accusé vide le brouillon et se dit dans la barre.
    #[gpui_kit::test]
    fn rendu_guider_le_tour_7(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let (window, store, mock) = rendered(cx, &["codex", "claude"], serde_json::json!({"status": "steered"}));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("steer-headline").label(), Some("During turn 7"));
            assert_eq!(w.find("steer-guide").label(), Some("Guide turn 7"));
            assert_eq!(w.find("steer-queue").label(), Some("Queue"));
            assert_eq!(w.find("steer-interrupt").label(), Some("Send now and interrupt"));
            w.click("steer-guide", cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_steer"), [serde_json::json!({"taskId": "a", "expectedTurn": 7, "text": "garde l’API publique"})]);
        for method in ["harness_send", "harness_stop", "harness_interrupt"] {
            assert!(mock.calls_to(method).is_empty(), "{method}");
        }
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "");
            assert!(w.find("steer-headline").label().unwrap().contains("Turn 7 received"));
            assert!(w.try_find("steer-guide").is_none());
            w.click("steer-dismiss", cx);
        }).unwrap();
        cx.run_until_parked();
        assert!(store.read_with(cx, |s, _| s.steer_notice("a").is_none()));
    }

    // Rendu : moteur absent de la liste, « Guider » est inactif, le motif est lisible et un clic
    // n'envoie rien ; le texte reste.
    #[gpui_kit::test]
    fn rendu_moteur_non_pilotable(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let (window, _store, mock) = rendered(cx, &["claude"], serde_json::json!({"status": "steered"}));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("steer-headline").label(), Some("During this turn"));
            assert!(w.find("steer-detail").label().unwrap().contains("can’t take guidance"));
            w.click("steer-guide", cx);
        }).unwrap();
        cx.run_until_parked();
        assert!(mock.calls_to("harness_steer").is_empty());
        cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "garde l’API publique"));
    }

    // FR-001 : trois actions distinctes pendant un tour pilotable, le tour visé affiché.
    #[test]
    fn trois_actions_distinctes_sur_un_tour_pilotable() {
        let m = bar_model(&input()).unwrap();
        assert_eq!(m.turn, Some(7));
        assert_eq!(m.headline, "During turn 7");
        assert_eq!(actions(&m), [(BarAction::Guide, true), (BarAction::Queue, true), (BarAction::Interrupt, true)]);
        assert_eq!(m.detail, None);
        with_language(Language::French, || {
            let m = bar_model(&input()).unwrap();
            assert_eq!(m.headline, "Pendant le tour 7");
            let labels: Vec<_> = m.actions.iter().map(|(a, _)| a.label()).collect();
            assert_eq!(labels, ["Guider ce tour", "Mettre en file", "Envoyer maintenant et interrompre"]);
        });
    }

    // AC-01.2 : indisponible, le motif est dit, « Guider » est inactif, la file reste offerte.
    #[test]
    fn indisponible_le_motif_est_dit_et_la_file_reste() {
        let m = bar_model(&BarInput { offer: SteerOffer::Unavailable("Ce moteur ne peut pas être guidé.".into()), ..input() }).unwrap();
        assert_eq!(m.turn, None);
        assert_eq!(actions(&m), [(BarAction::Guide, false), (BarAction::Queue, true), (BarAction::Interrupt, true)]);
        assert!(m.detail.unwrap().contains("Ce moteur ne peut pas être guidé."));
        assert_eq!(m.tone, BarTone::Warning);
        // Pièces jointes : texte seul.
        let files = bar_model(&BarInput { files: 1, ..input() }).unwrap();
        assert_eq!(files.actions[0], (BarAction::Guide, false));
        assert!(files.detail.unwrap().contains("text only"));
        // Sans les actions du compositeur, la barre dit comment mettre en file ou interrompre.
        let alone = bar_model(&BarInput { composer: false, ..input() }).unwrap();
        assert_eq!(actions(&alone), [(BarAction::Guide, true)]);
        assert!(alone.detail.unwrap().contains("Send now"));
    }

    // Rien pendant un tour sans texte, ni hors tour, ni sous un harness sans guidage (le dernier
    // résultat seul reste lisible).
    #[test]
    fn rien_sans_tour_ni_texte() {
        assert_eq!(bar_model(&BarInput { text: "  ".into(), ..input() }), None);
        assert_eq!(bar_model(&BarInput { offer: SteerOffer::Absent, ..input() }), None);
        assert_eq!(bar_model(&BarInput { state: TaskState::Idle, ..input() }), None);
        let notice = SteerNotice { outcome: SteerOutcome::Received, text: "Le tour 7 a reçu la consigne.".into() };
        let m = bar_model(&BarInput { state: TaskState::Idle, notice: Some(notice), ..input() }).unwrap();
        assert_eq!(actions(&m), [(BarAction::Dismiss, true)]);
    }

    // AC-01.3 : à vérifier, aucune décision avant le journal, aucune nouvelle consigne.
    #[test]
    fn a_verifier_le_journal_avant_toute_decision() {
        let m = bar_model(&BarInput { intent: Some(intent(SteerPhase::Unverified)), ..input() }).unwrap();
        assert_eq!(actions(&m), [(BarAction::ReadJournal, true), (BarAction::MarkReceived, false), (BarAction::KeepText, false)]);
        assert!(m.detail.unwrap().contains("Nothing will be resent automatically"));
        let read = SteerJournal::Read(vec![SteerJournalLine { seq: 42, ts_ms: 0, turn: Some(7), kind: "turn.started".into() }]);
        let m = bar_model(&BarInput { intent: Some(intent(SteerPhase::Unverified)), journal: Some(read), ..input() }).unwrap();
        assert_eq!(actions(&m), [(BarAction::ReadJournal, true), (BarAction::MarkReceived, true), (BarAction::KeepText, true)]);
        assert_eq!(m.journal, Some(Ok(vec!["#42 · turn 7 · turn.started".to_string()])));
        let sending = bar_model(&BarInput { intent: Some(intent(SteerPhase::Sending)), ..input() }).unwrap();
        assert!(sending.actions.is_empty(), "aucun double envoi pendant l'appel");
        with_language(Language::French, || {
            let m = bar_model(&BarInput { intent: Some(intent(SteerPhase::Unverified)), ..input() }).unwrap();
            assert_eq!(m.headline, "Consigne du tour 7 : à vérifier");
            assert_eq!(BarAction::ReadJournal.label(), "Consulter le journal");
        });
    }
}
