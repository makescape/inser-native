//! Vue de l'aperçu de relais (T020) : textes FR/EN, relecture d'un aperçu changé, annulation,
//! nouveau fil à résumé relu et borné. Fixture rendable : [`fixture`].

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext, div};
use inser_agents::harness::mock::MockHarness;
use inser_agents::harness::PermissionMode;
use inser_agents::store::{
    AffectedMessage, AgentsStore, ComposedMessage, MessageFate, Omission, PreparedContext, RelayKind, RelayPreview, RelaySide,
    SUMMARY_MAX_BYTES, ThreadSummary, TurnChoice, mask_account,
};
use inser_core::i18n::{Language, with_language};

use super::*;

fn side(engine: &str, name: &str, account: Option<&str>) -> RelaySide {
    RelaySide { engine: engine.into(), engine_name: name.into(), account: account.map(str::to_string), account_label: account.map(str::to_string) }
}

/// AC-04.1 : deux messages en file, quota de A épuisé, relais proposé vers « personal ».
fn quota_preview() -> RelayPreview {
    let queued = |id: &str, text: &str| AffectedMessage { id: id.into(), excerpt: text.into(), attachments: 0, fate: MessageFate::Paused };
    RelayPreview {
        task_id: "a".into(),
        kind: RelayKind::Quota,
        from: side("claude", "Claude Code", Some("CLI sign-in")),
        to: side("claude", "Claude Code", Some("personal")),
        folder: "/r".into(),
        mode: Some(PermissionMode::Auto),
        limit: Some("Weekly quota used up on CLI sign-in.".into()),
        prepared: Some(PreparedContext { text: "A".into(), attachments: 1, resend: true }),
        queue: vec![queued("b", "B"), queued("c", "C")],
        omissions: vec![Omission::QueuedNotSent(2), Omission::EngineMemoryUnknown],
        summary: ThreadSummary { text: String::new(), omissions: vec![], max_bytes: SUMMARY_MAX_BYTES },
        blocked: None,
        offered: true,
        fingerprint: 1,
    }
}

// FR-004 : source, destination, dossier, mode, contenu préparé, file ordonnée, omissions et
// mémoire inconnue, dans les deux langues.
#[test]
fn textes_fr_en_d_un_relais_de_quota() {
    let p = quota_preview();
    with_language(Language::English, || {
        let l = preview_lines(&p);
        assert_eq!(l.title, "Preview the relay");
        assert_eq!(l.limit.as_deref(), Some("Weekly quota used up on CLI sign-in."));
        assert_eq!(l.from, "From: Claude Code · CLI sign-in");
        assert_eq!(l.to, "To: Claude Code · personal");
        assert_eq!(l.folder, "Folder: /r");
        assert_eq!(l.mode, "Mode: Auto");
        assert_eq!(l.prepared.as_deref(), Some("Prepared by Inser (resend of the refused message): “A” · attachments: 1"));
        assert_eq!(l.queue, ["1. B — Stays paused until “Resume”", "2. C — Stays paused until “Resume”"]);
        assert!(l.omissions[0].starts_with("Queued messages not sent with the relay: 2."));
        assert!(l.omissions[1].starts_with("Engine memory unknown."));
        assert_eq!(l.confirm.as_deref(), Some("Continue on Claude Code · personal"));
        assert_eq!(summary_count(12, SUMMARY_MAX_BYTES), "12 / 8192 bytes");
    });
    with_language(Language::French, || {
        let l = preview_lines(&p);
        assert_eq!(l.title, "Aperçu du relais");
        assert_eq!(l.from, "Depuis : Claude Code · CLI sign-in");
        assert_eq!(l.to, "Vers : Claude Code · personal");
        assert_eq!(l.folder, "Dossier : /r");
        assert_eq!(l.prepared.as_deref(), Some("Préparé par Inser (renvoi du message refusé) : « A » · pièces jointes : 1"));
        assert_eq!(l.queue[0], "1. B — Reste en pause jusqu’à « Reprendre »");
        assert!(l.omissions[1].starts_with("Mémoire du moteur inconnue."));
        assert_eq!(l.confirm.as_deref(), Some("Continuer sur Claude Code · personal"));
        assert_eq!(summary_count(12, SUMMARY_MAX_BYTES), "12 / 8192 octets");
    });
    // Un changement manuel se confirme aussi (US51) ; sans protocole annoncé, rien n'est offert.
    let manual = RelayPreview { kind: RelayKind::Manual, ..p.clone() };
    assert_eq!(with_language(Language::English, || preview_lines(&manual).confirm).as_deref(), Some("Continue on Claude Code · personal"));
    assert_eq!(preview_lines(&RelayPreview { offered: false, ..manual }).confirm, None);
    assert_eq!(preview_lines(&RelayPreview { offered: false, ..p }).confirm, None);
    assert_eq!(mask_account("jane.doe@example.org"), "j•••@example.org");
    assert_eq!(mask_account("personal"), "personal");
}

#[test]
fn textes_fr_en_des_destinations_deja_confirmees_sans_relais_propose() {
    let mut p = RelayPreview { kind: RelayKind::Manual, offered: false, prepared: None, limit: None, ..quota_preview() };
    p.omissions = vec![Omission::EngineMemoryUnknown];
    p.queue[0].fate = MessageFate::Confirmed;
    p.queue[1].fate = MessageFate::NeedsValidation;
    let en = with_language(Language::English, || preview_lines(&p));
    let fr = with_language(Language::French, || preview_lines(&p));
    assert_eq!(en.queue, ["1. B — Already confirmed for this destination", "2. C — Confirmed for another destination: waits for a new confirmation"]);
    assert_eq!(fr.queue, ["1. B — Déjà confirmé pour cette destination", "2. C — Confirmé pour une autre destination : attend une nouvelle validation"]);
    assert_eq!((en.confirm, fr.confirm), (None, None));
}

struct Root(Entity<RelayPreviewView>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// Fixture rendable : la session « a » de Claude Code (dossier `/r`) tourne, « B » et « C »
/// attendent en file, trois échanges au fil ; Codex est choisi pour le prochain message. Le
/// harness annonce le changement de moteur mais pas l'admission par clé : la confirmation n'est
/// pas offerte (le choix au compositeur vaut accord, règle d'avant US51). Le harness simulé
/// compte les appels. Rend la fenêtre, le store, le harness, la vue et le nombre
/// de fermetures.
fn fixture(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness, Entity<RelayPreviewView>, Rc<Cell<usize>>) {
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::mock::MockOptions;
    use inser_agents::harness::{Block, Entry, HarnessClient, Role, set_harness_client};
    use inser_agents::model_choice::ModelChoice;
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::HarnessLink;
    let mock = MockHarness::new(MockOptions::instant());
    let closed = Rc::new(Cell::new(0));
    let (window, store, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            let engine = |id: &str, name: &str, provider: &str| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "name": name, "logo": id, "provider": provider, "providerName": provider,
                    "accounts": false, "isolation": "kernel"
                }))
                .expect("moteur")
            };
            s.engines = vec![engine("claude", "Claude Code", "claude"), engine("codex", "Codex", "chatgpt")];
            let task = serde_json::from_value(serde_json::json!({"taskId": "a", "repo": "/r", "engine": "claude", "state": "running"})).expect("session");
            s.tasks.insert("a".into(), task);
            s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.engine_switch_protocol = Some(1);
            let log = s.logs.entry("a".into()).or_default();
            log.loaded = true;
            for (seq, role, text) in [(1, Role::User, "Ajoute un test."), (2, Role::Assistant, "Test ajouté."), (3, Role::User, "Merci.")] {
                log.entries.push(Entry { v: 1, seq, ts_ms: seq, turn: Some(seq), role, message: None, content: vec![Block::text(text)], origin: None });
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store.update(cx, |s, cx| {
            for text in ["B", "C"] {
                assert!(s.queue_message("a", ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
            }
            s.choose_engine("a", "codex", None, ModelChoice::default(), cx);
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(gpui_kit::px(720.0), gpui_kit::px(640.0)) })),
            ..Default::default()
        };
        let closes = closed.clone();
        let mut view = None;
        let (window, _) = gpui_kit::open_window(options, cx, |w, cx| {
            let preview = cx.new(|cx| RelayPreviewView::new("a", move |_, _| closes.set(closes.get() + 1), w, cx));
            view = Some(preview.clone());
            cx.new(|_| Root(preview))
        })
        .unwrap();
        (window, store, view.expect("vue"))
    });
    (window, store, mock, view, closed)
}

// AC-04.1 / AC-04.3 côté vue : la destination effective de la file est lue ; un message qui
// rejoint la file invalide l'écran (actions désactivées) jusqu'à la relecture ; annuler ne
// transmet rien.
#[gpui_kit::test]
fn rendu_apercu_relecture_puis_annulation(cx: &mut TestAppContext) {
    let (window, store, mock, view, closed) = fixture(cx);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview").label(), Some("Preview the engine change"));
        assert_eq!(w.find("relay-preview-from").label(), Some("From: Claude Code"));
        assert_eq!(w.find("relay-preview-to").label(), Some("To: Codex"));
        assert_eq!(w.find("relay-preview-folder").label(), Some("Folder: /r"));
        assert_eq!(w.find("relay-preview-mode").label(), Some("Mode: Auto"));
        assert_eq!(w.find("relay-preview-queue-0").label(), Some("1. B — May be sent to the new destination"));
        assert_eq!(w.find("relay-preview-queue-1").label(), Some("2. C — May be sent to the new destination"));
        assert!(w.try_find("relay-preview-cancel-pause").is_none());
        assert!(w.find("relay-preview-omission-0").label().unwrap().starts_with("Engine memory unknown."));
        assert!(w.try_find("relay-preview-confirm").is_none(), "le choix au compositeur vaut accord");
        assert!(w.try_find("relay-preview-stale").is_none());
    })
    .unwrap();
    // Un message rejoint la file pendant la lecture.
    store.update(cx, |s, cx| {
        assert!(s.queue_message("a", ComposedMessage { text: "D".into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-stale").label(), Some("This preview changed. Review it again before confirming."));
        assert_eq!(w.find("relay-preview-new-thread").disabled(), Some(true));
        assert!(w.try_find("relay-preview-queue-2").is_none(), "l'écran lu reste affiché tel quel");
        w.click("relay-preview-reread", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-stale").is_none());
        assert_eq!(w.find("relay-preview-queue-2").label(), Some("3. D — May be sent to the new destination"));
        assert_ne!(w.find("relay-preview-new-thread").disabled(), Some(true));
        w.click("relay-preview-cancel", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(closed.get(), 1);
    assert!(view.read_with(cx, |v, _| !v.is_stale()));
    for method in ["harness_send", "harness_start", "harness_resume"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }
    assert!(store.read_with(cx, |s, _| s.tasks["a"].engine == "claude" && s.tasks.len() == 1));
}

// AC-04.2 côté vue : le résumé préparé par Inser est éditable, borné, ses omissions sont dites ;
// seul le texte relu part, par le départ normal, sur la destination de l'aperçu.
#[gpui_kit::test]
fn rendu_nouveau_fil_resume_relu_et_borne(cx: &mut TestAppContext) {
    let (window, store, mock, view, closed) = fixture(cx);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("relay-preview-new-thread", cx);
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview").label(), Some("New thread with a summary"));
        assert_eq!(w.find("relay-summary-dest").label(), Some("Starts on: Codex"));
        assert!(w.find("relay-summary-scope").label().unwrap().starts_with("The new thread receives only this text."));
        let prepared = view.read(cx).summary.read(cx).value().to_string();
        assert!(prepared.contains("— You: Ajoute un test.") && prepared.contains("— Agent: Test ajouté."), "{prepared}");
        assert_eq!(w.find("relay-summary-count").label(), Some(summary_count(prepared.len(), SUMMARY_MAX_BYTES).as_str()));
        assert!(w.find("relay-summary-omission-0").label().unwrap().starts_with("The new thread works in its own folder."));
        // Trop long : le départ est désactivé, rien ne part.
        let summary = view.read(cx).summary.clone();
        summary.update(cx, |s, cx| s.set_value("z".repeat(SUMMARY_MAX_BYTES + 1), w, cx));
        w.render_frame(cx);
        assert_eq!(w.find("relay-summary-start").disabled(), Some(true));
        w.click("relay-summary-start", cx);
        summary.update(cx, |s, cx| s.set_value("Reprendre le test, sur Codex.", w, cx));
        w.render_frame(cx);
        assert_ne!(w.find("relay-summary-start").disabled(), Some(true));
        w.click("relay-summary-start", cx);
    })
    .unwrap();
    assert_eq!(closed.get(), 1);
    // Le nouveau fil part de cette frame (vue provisoire et écho), sur Codex, avec le seul texte relu.
    store.read_with(cx, |s, _| {
        let new = s.tasks.values().find(|t| t.task_id != "a").expect("nouveau fil");
        assert_eq!(new.engine, "codex");
        assert_eq!(s.echoes[&new.task_id].text, "Reprendre le test, sur Codex.");
        assert_eq!(s.tasks["a"].engine, "claude");
        assert_eq!(s.queues["a"].items.len(), 2, "la file d'origine reste");
    });
    cx.run_until_parked();
    assert!(mock.calls_to("harness_send").is_empty());
    assert!(mock.calls_to("harness_start").iter().all(|c| c["consigne"] == "Reprendre le test, sur Codex."));
}

/// Le store connecté au harness simulé, comme un Kernel 0.6.1 ou 0.6.8 (changement de moteur et
/// admission par clé annoncés) : la session « a » de Claude Code (dossier `/r`, mode Auto) sur
/// « CLI sign-in », dans l'état `state` ; « personal » et Codex connectés, avec du quota ;
/// `harness_send` accepte tout. Comptes fictifs, aucun réseau.
async fn connected(cx: &mut TestAppContext, state: &str) -> (Entity<AgentsStore>, MockHarness) {
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::mock::MockOptions;
    use inser_agents::harness::{HarnessClient, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    let mock = MockHarness::new(MockOptions::instant());
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        crate::init(cx);
    });
    let store = started(cx, &mock, state).await;
    (store, mock)
}

/// Un store neuf sur le stockage et le harness en place (un redémarrage d'Inser) : connecté, les
/// comptes et la session « a » dans l'état `state` (voir [`connected`]).
async fn started(cx: &mut TestAppContext, mock: &MockHarness, state: &str) -> Entity<AgentsStore> {
    use std::sync::Arc;

    use inser_agents::harness::mock::Override;
    use inser_agents::harness::{AccountView, UsageWindow};
    use inser_agents::store::{HarnessLink, TaskLog};
    use inser_agents::usage::UsageSlot;
    let store = cx.update(|cx| {
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            (s.link_retry_ms, s.setup_poll_ms, s.liveness_ms) = (0, 1, None);
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.link == HarnessLink::Ready));
    store.update(cx, |s, cx| s.load_meters(true, cx)).await;
    cx.run_until_parked();
    let accepted: Override = Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }));
    mock.set_override("harness_send", Some(accepted));
    store.update(cx, |s, _| {
        let accounts = s.meter_accounts.get_mut("claude").expect("comptes");
        let mut cli = accounts[0].clone();
        (cli.account.id, cli.account.label, cli.duplicate_of) = ("cli".into(), Some("CLI sign-in".into()), None);
        let mut own = cli.clone();
        (own.account.id, own.account.label) = ("perso".into(), Some("personal".into()));
        *accounts = vec![cli, own];
        let main = s.usage.values().find_map(|u| u.view.clone()).expect("un compte lu");
        let windows = vec![UsageWindow { id: "w".into(), limit: "seven_day".into(), minutes: Some(10080), used: Some(20.0), resets_at_ms: None }];
        for key in ["claude|a:cli", "claude|a:perso", "chatgpt|a:"] {
            let view = AccountView { connected: true, error: None, windows: windows.clone(), ..main.clone() };
            s.usage.insert(key.into(), UsageSlot { view: Some(view), ..Default::default() });
        }
        let task = serde_json::from_value(serde_json::json!({"taskId": "a", "repo": "/r", "engine": "claude", "account": "cli", "state": state})).expect("session");
        s.tasks.insert("a".into(), task);
        s.logs.insert("a".into(), TaskLog { loaded: true, ..Default::default() });
        s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
    });
    assert!(store.read_with(cx, |s, _| s.idempotency_offered() && s.engine_switch_offered()), "annonces du harness simulé");
    store
}

/// Fixture rendable, portée quota (AC-04.1) : la session « a » de Claude Code (dossier `/r`,
/// mode Auto) tourne sur « CLI sign-in » ; « A » est parti, « B » et « C » attendent en file, puis
/// le tour est refusé faute de quota hebdomadaire (refus simulé, chemin réel du store). Le relais
/// est proposé vers « personal ». Deux comptes fictifs, harness simulé, aucun réseau. La limite
/// annoncée est écrite dans `language`, celle de l'application au moment du refus.
async fn quota_fixture(cx: &mut TestAppContext, language: Language) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness, Entity<RelayPreviewView>, Rc<Cell<usize>>) {
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
    use inser_agents::harness::TaskState;
    let (store, mock) = connected(cx, "idle").await;
    let message = |text: &str| ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    // « A » part ; le tour tourne, « B » et « C » attendent ; il finit refusé faute de quota.
    store.update(cx, |s, cx| assert!(s.queue_message("a", message("A"), cx)));
    cx.run_until_parked();
    store.update(cx, |s, cx| {
        s.tasks.get_mut("a").unwrap().state = TaskState::Running;
        for text in ["B", "C"] {
            assert!(s.queue_message("a", message(text), cx));
        }
        s.tasks.get_mut("a").unwrap().state = TaskState::Idle;
        s.echoes.clear();
        assert!(with_language(language, || s.simulate_quota_refusal("a", "seven_day", cx)), "un relais proposé");
    });
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_send").len(), 1);
    let closed = Rc::new(Cell::new(0));
    let closes = closed.clone();
    let (window, view) = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(gpui_kit::px(720.0), gpui_kit::px(640.0)) })),
            ..Default::default()
        };
        let mut view = None;
        let (window, _) = gpui_kit::open_window(options, cx, |w, cx| {
            let preview = cx.new(|cx| RelayPreviewView::new("a", move |_, _| closes.set(closes.get() + 1), w, cx));
            view = Some(preview.clone());
            cx.new(|_| Root(preview))
        })
        .unwrap();
        (window, view.expect("vue"))
    });
    (window, store, mock, view, closed)
}

fn sent_to(mock: &MockHarness) -> Vec<(String, Option<String>, Option<String>)> {
    let field = |p: &serde_json::Value, name: &str| p.get(name).and_then(serde_json::Value::as_str).map(str::to_string);
    mock.calls_to("harness_send").iter().map(|p| (field(p, "consigne").unwrap_or_default(), field(p, "engine"), field(p, "account"))).collect()
}

// AC-04.1 et AC-04.3, portée quota, à l'écran : la limite, les deux messages en pause dans
// l'ordre, le texte préparé et la mémoire inconnue sont lus ; annuler ne transmet rien et A reste
// courant ; un compte choisi dans une autre fenêtre invalide l'écran ; seule la confirmation
// relue fait partir le relais, une fois, vers la destination affichée.
#[gpui_kit::test]
async fn rendu_relais_de_quota_annulation_puis_confirmation_relue(cx: &mut TestAppContext) {
    use inser_agents::model_choice::ModelChoice;
    let (window, store, mock, view, closed) = quota_fixture(cx, Language::English).await;
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview").label(), Some("Preview the relay"));
        assert!(w.find("relay-preview-limit").label().unwrap().starts_with("Weekly quota used up on CLI sign-in."));
        assert_eq!(w.find("relay-preview-from").label(), Some("From: Claude Code · CLI sign-in"));
        assert_eq!(w.find("relay-preview-to").label(), Some("To: Claude Code · personal"));
        assert_eq!(w.find("relay-preview-folder").label(), Some("Folder: /r"));
        assert_eq!(w.find("relay-preview-mode").label(), Some("Mode: Auto"));
        assert_eq!(w.find("relay-preview-prepared").label(), Some("Prepared by Inser (resend of the refused message): “A” · attachments: 0"));
        assert_eq!(w.find("relay-preview-queue-0").label(), Some("1. B — Stays paused until “Resume”"));
        assert_eq!(w.find("relay-preview-queue-1").label(), Some("2. C — Stays paused until “Resume”"));
        assert!(w.try_find("relay-preview-cancel-pause").is_none());
        assert!(w.find("relay-preview-omission-0").label().unwrap().starts_with("Queued messages not sent with the relay: 2."));
        assert!(w.find("relay-preview-omission-1").label().unwrap().starts_with("Engine memory unknown."));
        assert_eq!(w.find("relay-preview-confirm").label(), Some("Continue on Claude Code · personal"));
        assert_ne!(w.find("relay-preview-confirm").disabled(), Some(true));
        w.click("relay-preview-cancel", cx);
    })
    .unwrap();
    cx.run_until_parked();
    // Annuler : rien vers B, A reste courant, la proposition reste.
    assert_eq!(closed.get(), 1);
    assert_eq!(sent_to(&mock), [("A".to_string(), None, None)]);
    store.read_with(cx, |s, _| {
        assert_eq!(s.tasks["a"].account.as_deref(), Some("cli"));
        assert!(s.pending_engine("a").is_none() && s.quota_offers.contains_key("a"));
    });
    // La seconde fenêtre choisit Codex : l'écran lu est invalidé, rien ne part.
    store.update(cx, |s, cx| s.choose_engine("a", "codex", None, ModelChoice::default(), cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-stale").label(), Some("This preview changed. Review it again before confirming."));
        assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
        w.click("relay-preview-confirm", cx);
        w.click("relay-preview-reread", cx);
        w.render_frame(cx);
        assert!(w.find("relay-preview-blocked").label().unwrap().starts_with("Another destination is selected"));
        assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
    })
    .unwrap();
    assert_eq!(sent_to(&mock).len(), 1);
    // Retour au compte de la session : relu, puis confirmé ; le relais part une fois vers « perso ».
    store.update(cx, |s, cx| s.choose_engine("a", "claude", Some("cli"), ModelChoice::default(), cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-stale").is_some(), "l'écran bloqué lu reste à relire");
        w.click("relay-preview-reread", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-blocked").is_none());
        w.click("relay-preview-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(closed.get(), 2);
    assert_eq!(sent_to(&mock)[1..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
    // Le compte affiché ne change qu'à la preuve du harness ; la file reste en pause.
    store.read_with(cx, |s, _| {
        assert_eq!(s.tasks["a"].account.as_deref(), Some("cli"));
        assert_eq!(s.queues["a"].items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B", "C"]);
    });
    assert!(view.read_with(cx, |v, _| v.shown().is_some_and(|p| p.kind == RelayKind::Quota)));
}

// La portée quota en français.
#[gpui_kit::test]
async fn rendu_relais_de_quota_en_francais(cx: &mut TestAppContext) {
    let (window, _store, mock, _view, _closed) = quota_fixture(cx, Language::French).await;
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("relay-preview").label(), Some("Aperçu du relais"));
            assert!(w.find("relay-preview-limit").label().unwrap().starts_with("Quota hebdomadaire épuisé sur CLI sign-in."));
            assert_eq!(w.find("relay-preview-to").label(), Some("Vers : Claude Code · personal"));
            assert_eq!(w.find("relay-preview-queue-1").label(), Some("2. C — Reste en pause jusqu’à « Reprendre »"));
            assert!(w.try_find("relay-preview-cancel-pause").is_none());
            assert!(w.find("relay-preview-omission-1").label().unwrap().starts_with("Mémoire du moteur inconnue."));
            assert_eq!(w.find("relay-preview-confirm").label(), Some("Continuer sur Claude Code · personal"));
            assert_eq!(w.find("relay-preview-new-thread").label(), Some("Nouveau fil avec un résumé…"));
        });
    })
    .unwrap();
    assert_eq!(mock.calls_to("harness_send").len(), 1);
}

// Les deux langues à l'écran.
#[gpui_kit::test]
fn rendu_en_francais(cx: &mut TestAppContext) {
    let (window, _store, _mock, _view, _closed) = fixture(cx);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("relay-preview").label(), Some("Aperçu du changement de moteur"));
            assert_eq!(w.find("relay-preview-to").label(), Some("Vers : Codex"));
            assert_eq!(w.find("relay-preview-queue-0").label(), Some("1. B — Peut partir vers la nouvelle destination"));
            assert!(w.try_find("relay-preview-cancel-pause").is_none());
            assert!(w.find("relay-preview-omission-0").label().unwrap().starts_with("Mémoire du moteur inconnue."));
            assert_eq!(w.find("relay-preview-cancel").label(), Some("Annuler"));
        });
    })
    .unwrap();
}

// Raccord coordinateur (I28-C01) : dans le compositeur, « Continuer sur … » ouvre l'aperçu à la
// place de l'offre ; rien n'est accepté ni envoyé avant la confirmation de l'aperçu.
#[gpui_kit::test]
async fn le_compositeur_ouvre_l_apercu_au_lieu_d_accepter(cx: &mut TestAppContext) {
    let (_preview_window, store, mock, _view, _closed) = quota_fixture(cx, Language::English).await;
    let sent = mock.calls_to("harness_send").len();
    let (window, _composer) = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::thread::composer::Composer::new("a", w, cx))).unwrap()
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview").is_none(), "l'offre seule avant le clic");
        w.click("quota-offer-accept", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview").is_some(), "l'aperçu s'ouvre dans le compositeur");
        assert!(w.try_find("quota-offer").is_none(), "l'aperçu remplace l'offre");
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_send").len(), sent, "rien ne part au clic");
    assert!(store.read_with(cx, |s, _| s.quota_offers.contains_key("a")), "l'offre n'est pas acceptée d'office");
}

/// Le compositeur de la session « a », seul dans une fenêtre 720×640 (fixture rendable du
/// raccord 2 : à ouvrir après [`fixture`] ou [`quota_fixture`]).
fn composer_window(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<crate::thread::composer::Composer>) {
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
    cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(gpui_kit::px(720.0), gpui_kit::px(640.0)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::thread::composer::Composer::new("a", w, cx))).unwrap()
    })
}

/// Un second geste d'ouverture arrivé avant la prochaine image (double clic, raccourci) : il
/// atteint `open_relay_preview` alors que l'aperçu est déjà ouvert.
fn open_again(cx: &mut TestAppContext, window: AnyWindowHandle, composer: &Entity<crate::thread::composer::Composer>) {
    cx.update_window(window, |_, w, cx| composer.update(cx, |c, cx| c.open_relay_preview(w, cx))).unwrap();
    cx.run_until_parked();
}

/// Compte les aperçus créés à partir de maintenant.
fn count_previews(cx: &mut TestAppContext) -> (Rc<Cell<usize>>, gpui_kit::Subscription) {
    let created = Rc::new(Cell::new(0));
    let count = created.clone();
    let subscription = cx.update(|cx| cx.observe_new::<RelayPreviewView>(move |_, _, _| count.set(count.get() + 1)));
    (created, subscription)
}

// Raccord 2 (US04, changement manuel) : Codex choisi au compositeur, « B » et « C » en file.
// « Preview » à côté de la puce moteur ouvre l'aperçu, une seule fois même sur un double clic ;
// un message ajouté l'invalide (AC-04.3) ; la fermeture n'a aucun effet : rien ne part, le moteur
// courant et le choix restent ; sans file, plus de puce.
#[gpui_kit::test]
fn le_compositeur_ouvre_l_apercu_d_un_changement_manuel(cx: &mut TestAppContext) {
    let (_preview_window, store, mock, _view, _closed) = fixture(cx);
    let (created, _observe) = count_previews(cx);
    let (window, composer) = composer_window(cx);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("composer-relay-preview").label(), Some("Preview"));
        assert!(w.try_find("relay-preview").is_none(), "rien d'ouvert avant le geste");
        w.click("composer-relay-preview", cx);
    })
    .unwrap();
    cx.run_until_parked();
    // Un second geste avant la prochaine image : toujours un seul aperçu.
    open_again(cx, window, &composer);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview").label(), Some("Preview the engine change"));
        assert_eq!(w.find("relay-preview-from").label(), Some("From: Claude Code"));
        assert_eq!(w.find("relay-preview-to").label(), Some("To: Codex"));
        assert_eq!(w.find("relay-preview-queue-0").label(), Some("1. B — May be sent to the new destination"));
        assert_eq!(w.find("relay-preview-queue-1").label(), Some("2. C — May be sent to the new destination"));
        assert!(w.try_find("relay-preview-cancel-pause").is_none());
        assert!(w.find("relay-preview-omission-0").label().unwrap().starts_with("Engine memory unknown."));
        assert!(w.try_find("relay-preview-confirm").is_none(), "le choix au compositeur vaut accord");
        assert!(w.try_find("composer-relay-preview").is_none(), "pas de seconde ouverture tant que l'aperçu est là");
    })
    .unwrap();
    assert_eq!(created.get(), 1, "un seul aperçu ouvert");
    // AC-04.3 : un message rejoint la file pendant la lecture.
    store.update(cx, |s, cx| {
        assert!(s.queue_message("a", ComposedMessage { text: "D".into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-stale").label(), Some("This preview changed. Review it again before confirming."));
        w.click("relay-preview-reread", cx);
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-queue-2").label(), Some("3. D — May be sent to the new destination"));
        w.click("relay-preview-cancel", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview").is_none(), "fermé");
        assert_eq!(w.find("composer-relay-preview").label(), Some("Preview"), "rouvrable");
    })
    .unwrap();
    cx.run_until_parked();
    for method in ["harness_send", "harness_start", "harness_resume"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }
    store.read_with(cx, |s, _| {
        assert_eq!(s.tasks["a"].engine, "claude");
        assert_eq!(s.pending_engine("a").map(|c| c.engine.as_str()), Some("codex"), "le choix reste");
        assert_eq!(s.queues["a"].items.len(), 3);
    });
    // Sans message en file, rien ne changerait de destinataire dans la file : plus de puce.
    store.update(cx, |s, cx| {
        s.queues.remove("a");
        cx.notify();
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("composer-relay-preview").is_none());
    })
    .unwrap();
    assert_eq!(created.get(), 1);
}

// Raccord 2 en français.
#[gpui_kit::test]
fn le_compositeur_ouvre_l_apercu_d_un_changement_manuel_en_francais(cx: &mut TestAppContext) {
    let (_preview_window, _store, mock, _view, _closed) = fixture(cx);
    let (window, _composer) = composer_window(cx);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("composer-relay-preview").label(), Some("Aperçu"));
            w.click("composer-relay-preview", cx);
            w.render_frame(cx);
            assert_eq!(w.find("relay-preview").label(), Some("Aperçu du changement de moteur"));
            assert_eq!(w.find("relay-preview-to").label(), Some("Vers : Codex"));
            assert_eq!(w.find("relay-preview-queue-1").label(), Some("2. C — Peut partir vers la nouvelle destination"));
            assert!(w.find("relay-preview-omission-0").label().unwrap().starts_with("Mémoire du moteur inconnue."));
            w.click("relay-preview-cancel", cx);
            w.render_frame(cx);
            assert!(w.try_find("relay-preview").is_none());
        });
    })
    .unwrap();
    assert!(mock.calls_to("harness_send").is_empty());
}

// Portée quota : l'offre a priorité, la puce manuelle n'apparaît pas même avec un moteur choisi ;
// « Continuer sur … » suivi d'un second geste avant la prochaine image n'ouvre qu'un aperçu et
// n'envoie rien.
#[gpui_kit::test]
async fn apres_quota_pas_de_puce_manuelle_et_une_seule_ouverture(cx: &mut TestAppContext) {
    use inser_agents::model_choice::ModelChoice;
    let (_preview_window, store, mock, _view, _closed) = quota_fixture(cx, Language::English).await;
    let sent = mock.calls_to("harness_send").len();
    let (created, _observe) = count_previews(cx);
    let (window, composer) = composer_window(cx);
    store.update(cx, |s, cx| s.choose_engine("a", "codex", None, ModelChoice::default(), cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("composer-relay-preview").is_none(), "l'offre de quota passe d'abord");
        w.click("quota-offer-accept", cx);
    })
    .unwrap();
    cx.run_until_parked();
    open_again(cx, window, &composer);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview").label(), Some("Preview the relay"));
    })
    .unwrap();
    assert_eq!(created.get(), 1, "un seul aperçu ouvert");
    assert_eq!(mock.calls_to("harness_send").len(), sent, "rien ne part au clic");
}

// Recette I28-A04 : pendant un tour, l'aperçu invalidé dit pourquoi les actions sont grisées
// (l'agent travaille), sans relâcher l'empreinte ; à la fin du tour, il se relit seul.
fn tour_en_cours_puis_relecture_automatique(cx: &mut TestAppContext, language: Language, working: &str, ended: &str) {
    use inser_agents::harness::TaskState;
    let (window, store, mock, view, _closed) = fixture(cx);
    cx.run_until_parked();
    let first = view.read_with(cx, |v, _| v.shown().map(|p| p.fingerprint));
    store.update(cx, |s, cx| {
        assert!(s.queue_message("a", ComposedMessage { text: "D".into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            assert!(w.try_find("relay-preview-stale").is_some(), "l'invalidation reste");
            assert_eq!(w.find("relay-preview-working").label(), Some(working));
            assert_eq!(w.find("relay-preview-new-thread").disabled(), Some(true), "l'empreinte garde");
            assert!(w.try_find("relay-preview-queue-2").is_none());
        });
    })
    .unwrap();
    assert!(view.read_with(cx, |v, _| v.is_stale() && v.shown().map(|p| p.fingerprint) == first));
    // Fin du tour : l'aperçu se relit seul et le dit.
    store.update(cx, |s, cx| {
        s.tasks.get_mut("a").unwrap().state = TaskState::Idle;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            assert!(w.try_find("relay-preview-stale").is_none());
            assert!(w.try_find("relay-preview-working").is_none());
            assert_eq!(w.find("relay-preview-notice").label(), Some(ended));
            assert!(w.find("relay-preview-queue-2").label().unwrap().starts_with("3. D"));
            assert_ne!(w.find("relay-preview-new-thread").disabled(), Some(true));
        });
    })
    .unwrap();
    let current = store.read_with(cx, |s, _| s.relay_preview("a").map(|p| p.fingerprint));
    assert_eq!(view.read_with(cx, |v, _| v.shown().map(|p| p.fingerprint)), current);
    for method in ["harness_send", "harness_start", "harness_resume"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }
}

#[gpui_kit::test]
fn pendant_un_tour_la_raison_est_dite_puis_relecture_a_la_fin(cx: &mut TestAppContext) {
    tour_en_cours_puis_relecture_automatique(
        cx,
        Language::English,
        "The agent is working. The preview will update when the turn ends.",
        "Preview updated.",
    );
}

#[gpui_kit::test]
fn pendant_un_tour_la_raison_est_dite_puis_relecture_a_la_fin_en_francais(cx: &mut TestAppContext) {
    tour_en_cours_puis_relecture_automatique(
        cx,
        Language::French,
        "L’agent travaille. L’aperçu sera actualisé à la fin du tour.",
        "Aperçu actualisé.",
    );
}

// ---------- US51 · relais confirmé dans le fil existant ----------

/// US51, changement manuel : `connected` avec « a » en plein tour, « B » et « C » écrits pendant
/// lui, Codex choisi au compositeur ; le compositeur de « a » dans une fenêtre, aperçu fermé.
async fn manual_fixture(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness) {
    use inser_agents::model_choice::ModelChoice;
    let (store, mock) = connected(cx, "running").await;
    store.update(cx, |s, cx| {
        for text in ["B", "C"] {
            assert!(s.queue_message("a", ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
        }
        // Codex choisi au menu des moteurs : sans compte nommé, comme le compositeur.
        s.choose_engine("a", "codex", None, ModelChoice::default(), cx);
    });
    cx.run_until_parked();
    let (window, _composer) = composer_window(cx);
    cx.run_until_parked();
    (window, store, mock)
}

/// Le tour de « a » finit, par le chemin réel du store (la file avance), l'application en
/// `language` : l'aperçu relu à la fin du tour est écrit dans cette langue.
fn end_of_turn(store: &Entity<AgentsStore>, cx: &mut TestAppContext, language: Language) {
    with_language(language, || {
        assert!(store.update(cx, |s, cx| s.simulate_turn_end("a", None, cx)), "un tour en cours");
        cx.run_until_parked();
    });
}

/// Les textes en file, la suspension et la pause de relais de « a ».
fn queue_texts(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> (Vec<String>, Option<inser_agents::compose::queue::Hold>, bool) {
    store.read_with(cx, |s, _| {
        let q = &s.queues["a"];
        (q.items.iter().map(|m| m.text.clone()).collect(), q.hold, q.relay_pause.is_some())
    })
}

fn bc() -> Vec<String> {
    vec!["B".to_string(), "C".to_string()]
}

fn cancel_pause(language: Language) -> &'static str {
    match language {
        Language::English => "“Cancel” lifts only the pause set by this preview. Queued messages may then be sent.",
        Language::French => "« Annuler » ne lève que la pause de cet aperçu. Les messages en file peuvent alors partir.",
    }
}

fn check_cancel_pause(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language, expected: Option<&str>) {
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-cancel").is_some());
        assert_eq!(w.try_find("relay-preview-cancel-pause").as_ref().and_then(|line| line.label()), expected);
    })).unwrap();
}

/// Les textes attendus à l'écran pour AC-51.2, dans une langue.
struct Ac512 {
    language: Language,
    working: &'static str,
    wait: &'static str,
    prepared: &'static str,
    queued: [&'static str; 2],
    if_confirmed: &'static str,
    confirm: &'static str,
    ended: &'static str,
    sent: &'static str,
}

// AC-51.2 et correction 1, à l'écran : l'aperçu ouvert pendant le tour dit que l'agent travaille,
// même frais ; « Confirmer » est grisé avec sa raison ; la fin du tour (chemin réel) ne fait rien
// partir ; l'aperçu se relit seul et se confirme sans être rouvert ; un seul envoi vers Codex, la
// file reste en pause dans l'ordre.
async fn ac_51_2_a_l_ecran(cx: &mut TestAppContext, t: Ac512) {
    let (window, store, mock) = manual_fixture(cx).await;
    cx.update_window(window, |_, w, cx| with_language(t.language, || w.click("composer-relay-preview", cx))).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        with_language(t.language, || {
            w.render_frame(cx);
            assert!(w.try_find("relay-preview-stale").is_none(), "aperçu frais");
            assert_eq!(w.find("relay-preview-working").label(), Some(t.working));
            assert_eq!(w.find("relay-preview-blocked").label(), Some(t.wait));
            assert_eq!(w.find("relay-preview-prepared").label(), Some(t.prepared));
            assert_eq!(w.find("relay-preview-queue-0").label(), Some(t.queued[0]));
            assert_eq!(w.find("relay-preview-queue-1").label(), Some(t.queued[1]));
            assert_eq!(w.find("relay-preview-omission-0").label(), Some(t.if_confirmed));
            assert_eq!(w.find("relay-preview-cancel-pause").label(), Some(cancel_pause(t.language)));
            assert!(w.find("relay-preview-confirm").label().unwrap().starts_with(t.confirm));
            assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
            w.click("relay-preview-confirm", cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert!(sent_to(&mock).is_empty(), "rien ne part pendant le tour");
    end_of_turn(&store, cx, t.language);
    assert!(sent_to(&mock).is_empty(), "aucun message en file ne part vers Codex avant le clic");
    cx.update_window(window, |_, w, cx| {
        with_language(t.language, || {
            w.render_frame(cx);
            assert!(w.try_find("relay-preview-working").is_none());
            assert!(w.try_find("relay-preview-blocked").is_none());
            assert_eq!(w.find("relay-preview-notice").label(), Some(t.ended));
            assert_eq!(w.find("relay-preview-omission-0").label(), Some(t.if_confirmed));
            assert_eq!(w.find("relay-preview-cancel-pause").label(), Some(cancel_pause(t.language)));
            assert_ne!(w.find("relay-preview-confirm").disabled(), Some(true));
            w.click("relay-preview-confirm", cx);
            w.render_frame(cx);
            assert!(w.try_find("relay-preview").is_none(), "l'aperçu se ferme");
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(sent_to(&mock), [(t.sent.to_string(), Some("codex".to_string()), Some("default".to_string()))]);
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
}

#[gpui_kit::test]
async fn ac_51_2_manuel_pendant_un_tour_puis_confirmation_sans_rouvrir(cx: &mut TestAppContext) {
    ac_51_2_a_l_ecran(cx, Ac512 {
        language: Language::English,
        working: "The agent is working. The preview will update when the turn ends.",
        wait: "Wait for the current turn to end.",
        prepared: "Prepared by Inser (request to continue): “Continue where you left off.” · attachments: 0",
        queued: ["1. B — Queued", "2. C — Queued"],
        if_confirmed: "If you confirm, queued messages (2) stay paused until you choose “Resume”.",
        confirm: "Continue on Codex",
        ended: "Preview updated.",
        sent: "Continue where you left off.",
    })
    .await;
}

#[gpui_kit::test]
async fn ac_51_2_manuel_pendant_un_tour_puis_confirmation_sans_rouvrir_en_francais(cx: &mut TestAppContext) {
    ac_51_2_a_l_ecran(cx, Ac512 {
        language: Language::French,
        working: "L’agent travaille. L’aperçu sera actualisé à la fin du tour.",
        wait: "Attends la fin du tour en cours.",
        prepared: "Préparé par Inser (demande de poursuite) : « Continue là où tu t’es arrêté. » · pièces jointes : 0",
        queued: ["1. B — En file", "2. C — En file"],
        if_confirmed: "Si tu confirmes, les messages en file (2) restent en pause jusqu’à « Reprendre ».",
        confirm: "Continuer sur Codex",
        ended: "Aperçu actualisé.",
        sent: "Continue là où tu t’es arrêté.",
    })
    .await;
}

// Après la fin du tour, les deux conséquences se lisent au clavier dans le fil court.
fn apercu_bas(cx: &mut TestAppContext, language: Language) -> AnyWindowHandle {
    cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = 17));
    let (window, _thread) = thread_window(cx);
    cx.simulate_window_resize(window, gpui_kit::size(px(720.), px(480.)));
    cx.run_until_parked();
    click(cx, window, language, "composer-relay-preview");
    window
}

fn lire_et_annuler(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language, mock: &MockHarness, lines: &[&'static str]) {
    let before = sent_to(mock);
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-body").focused(), Some(true));
        let body = w.find("relay-preview-body").bounds();
        for &id in lines {
            for _ in 0..40 {
                if w.find(id).bounds().bottom() <= body.bottom() + px(1.) { break; }
                w.press("down", cx);
                w.render_frame(cx);
            }
            let row = w.find(id).bounds();
            assert!(w.find(id).visible() && row.top() >= body.top() && row.bottom() <= body.bottom() + px(1.)
                && row.left() >= body.left() && row.right() <= body.right(), "{language:?} {id} {row:?} dans {body:?}");
        }
        for _ in 0..5 {
            w.press("tab", cx);
            if w.find("relay-preview-cancel").focused() == Some(true) { break; }
        }
        assert_eq!(w.find("relay-preview-cancel").focused(), Some(true));
        assert!(w.find("relay-preview-cancel").visible());
        assert_eq!(sent_to(mock), before, "aucun départ pendant la lecture");
        for method in ["harness_start", "harness_resume"] {
            assert!(mock.calls_to(method).is_empty(), "{method} avant Annuler");
        }
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview").is_none());
    })).unwrap();
    cx.run_until_parked();
}

// Annuler rend la main à la file : B puis C, sans demande de poursuite.
async fn annuler_apres_le_tour(cx: &mut TestAppContext, language: Language) {
    let (_, store, mock) = manual_fixture(cx).await;
    let window = apercu_bas(cx, language);
    end_of_turn(&store, cx, language);
    assert!(sent_to(&mock).is_empty());
    check_cancel_pause(cx, window, language, Some(cancel_pause(language)));
    lire_et_annuler(cx, window, language, &mock, &["relay-preview-cancel-pause", "relay-preview-omission-0"]);
    assert_eq!(sent_to(&mock), [("B".to_string(), Some("codex".to_string()), None)]);
    fin_de_b_puis_c(cx, &store, &mock, language);
}

fn fin_de_b_puis_c(cx: &mut TestAppContext, store: &Entity<AgentsStore>, mock: &MockHarness, language: Language) {
    // Le double accepte B sans publier de tour. Simuler sa lecture puis sa fin.
    store.update(cx, |s, _| {
        s.echoes.clear();
        s.tasks.get_mut("a").unwrap().state = TaskState::Running;
    });
    end_of_turn(store, cx, language);
    assert_eq!(sent_to(mock).into_iter().map(|(text, _, _)| text).collect::<Vec<_>>(), bc());
}

#[gpui_kit::test]
async fn annuler_l_apercu_manuel_rend_la_file_a_son_comportement(cx: &mut TestAppContext) {
    annuler_apres_le_tour(cx, Language::English).await;
}

#[gpui_kit::test]
async fn annuler_l_apercu_manuel_rend_la_file_a_son_comportement_en_francais(cx: &mut TestAppContext) {
    annuler_apres_le_tour(cx, Language::French).await;
}

// Le choix initial retire la proposition, sans toucher à la pause déjà posée.
async fn retour_au_moteur_initial(cx: &mut TestAppContext, language: Language) {
    let (_, store, mock) = manual_fixture(cx).await;
    let window = apercu_bas(cx, language);
    click(cx, window, language, "engine-chip");
    click(cx, window, language, "engine-claude-cli");
    assert!(store.read_with(cx, |s, _| s.pending_engine("a").is_none()));
    check_cancel_pause(cx, window, language, Some(cancel_pause(language)));
    end_of_turn(&store, cx, language);
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
    assert!(sent_to(&mock).is_empty());
    check_cancel_pause(cx, window, language, Some(cancel_pause(language)));
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-gone").label(), Some(tr("No relay to confirm.", "Aucun relais à confirmer.")));
        assert!(w.try_find("relay-preview-confirm").is_none());
        assert!(w.try_find("relay-preview-notice").is_none());
    })).unwrap();
    lire_et_annuler(cx, window, language, &mock, &["relay-preview-gone", "relay-preview-cancel-pause"]);
    assert_eq!(sent_to(&mock), [("B".to_string(), None, None)]);
    fin_de_b_puis_c(cx, &store, &mock, language);
}

#[gpui_kit::test]
async fn pause_apres_relecture_sans_moteur_en(cx: &mut TestAppContext) {
    retour_au_moteur_initial(cx, Language::English).await;
}

#[gpui_kit::test]
async fn pause_apres_relecture_sans_moteur_fr(cx: &mut TestAppContext) {
    retour_au_moteur_initial(cx, Language::French).await;
}

// A tourne avec B en attente. C rejoint la file pendant la lecture. Seul l’arrêt de A
// distingue les deux parcours, y compris après le retrait de l’offre.
async fn file_avec_ajout(cx: &mut TestAppContext, language: Language, stop: bool) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness) {
    use inser_agents::compose::queue::Hold;
    use inser_agents::model_choice::ModelChoice;
    let (store, mock) = connected(cx, "idle").await;
    let message = |text: &str| ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    store.update(cx, |s, cx| assert!(s.queue_message("a", message("A"), cx)));
    cx.run_until_parked();
    assert_eq!(sent_to(&mock), [("A".into(), None, None)]);
    store.update(cx, |s, cx| {
        s.echoes.clear();
        s.tasks.get_mut("a").unwrap().state = TaskState::Running;
        assert!(s.queue_message("a", message("B"), cx));
    });
    if stop {
        mock.set_override("harness_stop", Some(std::sync::Arc::new(|_, _| Box::pin(async { Ok(serde_json::json!(true)) }))));
        store.update(cx, |s, cx| s.stop("a", cx)).await;
        failed_turn(&store, cx, language, "turn stopped before its end: stopped by the user");
    }
    assert_eq!(mock.calls_to("harness_stop").len(), usize::from(stop));
    let hold = stop.then_some(Hold::Stopped);
    assert_eq!(queue_texts(&store, cx), (vec!["B".into()], hold, false));
    store.update(cx, |s, cx| s.choose_engine("a", "codex", None, ModelChoice::default(), cx));
    let window = apercu_bas(cx, language);
    assert_eq!(queue_texts(&store, cx), (vec!["B".into()], hold, true));
    if stop {
        check_cancel_pause(cx, window, language, Some(with_language(language, || tr(
            "“Cancel” lifts only this preview’s pause. Messages queued before the stop stay paused.",
            "« Annuler » ne lève que la pause de cet aperçu. Les messages en file avant l’arrêt restent en pause.",
        ))));
    }
    store.update(cx, |s, cx| assert!(s.queue_message("a", message("C"), cx)));
    cx.run_until_parked();
    assert_eq!(queue_texts(&store, cx), (bc(), hold, true));
    (window, store, mock)
}

async fn ajout_pendant_apercu(cx: &mut TestAppContext, language: Language, stop: bool) {
    use inser_agents::compose::queue::Hold;
    let (window, store, mock) = file_avec_ajout(cx, language, stop).await;
    let hold = stop.then_some(Hold::Stopped);
    let a = ("A".to_string(), None, None);
    click(cx, window, language, "engine-chip");
    click(cx, window, language, "engine-claude-cli");
    if stop {
        click(cx, window, language, "relay-preview-reread");
    } else {
        end_of_turn(&store, cx, language);
    }
    assert_eq!(queue_texts(&store, cx), (bc(), hold, true));
    assert_eq!(sent_to(&mock), [("A".into(), None, None)]);
    let notice = cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-confirm").is_none());
        w.find("relay-preview-cancel-pause").label().unwrap().to_string()
    })).unwrap();
    lire_et_annuler(cx, window, language, &mock, &["relay-preview-gone", "relay-preview-cancel-pause"]);
    let b = ("B".to_string(), None, None);
    let c = ("C".to_string(), None, None);
    let first = if stop { c.clone() } else { b.clone() };
    assert_eq!(sent_to(&mock), [a.clone(), first.clone()]);
    // Le double accepte le départ sans publier le tour. Vérifier la file après sa fin.
    store.update(cx, |s, _| {
        s.echoes.clear();
        s.tasks.get_mut("a").unwrap().state = TaskState::Running;
    });
    end_of_turn(&store, cx, language);
    if stop {
        assert_eq!(sent_to(&mock), [a.clone(), first]);
        assert_eq!(queue_texts(&store, cx), (vec!["B".into()], hold, false));
        click(cx, window, language, "queue-resume");
        assert_eq!(sent_to(&mock), [a, c, b]);
        assert_eq!(notice, with_language(language, || tr(
            "“Cancel” lifts only this preview’s pause. Messages added since the stop may be sent without “Resume”. Earlier messages stay paused.",
            "« Annuler » ne lève que la pause de cet aperçu. Les messages ajoutés depuis l’arrêt peuvent partir sans « Reprendre ». Les précédents restent en pause.",
        )));
    } else {
        assert_eq!(sent_to(&mock), [a, b, c]);
        assert_eq!(notice, cancel_pause(language));
    }
}

#[gpui_kit::test]
async fn ajout_pendant_apercu_apres_arret_en(cx: &mut TestAppContext) {
    ajout_pendant_apercu(cx, Language::English, true).await;
}

#[gpui_kit::test]
async fn ajout_pendant_apercu_apres_arret_fr(cx: &mut TestAppContext) {
    ajout_pendant_apercu(cx, Language::French, true).await;
}

#[gpui_kit::test]
async fn ajout_pendant_apercu_sans_arret_en(cx: &mut TestAppContext) {
    ajout_pendant_apercu(cx, Language::English, false).await;
}

#[gpui_kit::test]
async fn ajout_pendant_apercu_sans_arret_fr(cx: &mut TestAppContext) {
    ajout_pendant_apercu(cx, Language::French, false).await;
}

// L’autre aperçu ne possède pas la pause. La coupure s’ajoute à l’arrêt et
// l’annulation du premier laisse B et C en place, sans marque de relais.
async fn arret_et_coupure(cx: &mut TestAppContext, language: Language) {
    use inser_agents::compose::queue::Hold;
    let (window, store, mock) = file_avec_ajout(cx, language, true).await;
    let (other, _composer) = composer_window(cx);
    cx.run_until_parked();
    click(cx, other, language, "composer-relay-preview");
    mock.lose_harness();
    cx.run_until_parked();
    click(cx, window, language, "relay-preview-reread");
    check_cancel_pause(cx, other, language, Some(with_language(language, || tr(
        "“Cancel” leaves the queue paused.", "« Annuler » ne lève pas la pause de la file.",
    ))));
    check_cancel_pause(cx, window, language, Some(with_language(language, || tr(
        "“Cancel” lifts only this preview’s pause. After reconnection, messages added since the stop may be sent without “Resume”. Earlier messages stay paused.",
        "« Annuler » ne lève que la pause de cet aperçu. Après reconnexion, les messages ajoutés depuis l’arrêt peuvent partir sans « Reprendre ». Les précédents restent en pause.",
    ))));
    lire_et_annuler(cx, window, language, &mock, &["relay-preview-queue-0", "relay-preview-queue-1", "relay-preview-cancel-pause"]);
    check_cancel_pause(cx, other, language, None);
    click(cx, other, language, "relay-preview-cancel");
    assert_eq!(queue_texts(&store, cx), (bc(), Some(Hold::Stopped), false));
    assert_eq!(sent_to(&mock), [("A".into(), None, None)]);
}

#[gpui_kit::test]
async fn ajout_pendant_apercu_arret_et_coupure_en(cx: &mut TestAppContext) {
    arret_et_coupure(cx, Language::English).await;
}

#[gpui_kit::test]
async fn ajout_pendant_apercu_arret_et_coupure_fr(cx: &mut TestAppContext) {
    arret_et_coupure(cx, Language::French).await;
}

// Le double admet B et conserve sa preuve, mais la réponse se perd. Seule la
// reconnexion au journal permet de lever l’incertitude après « Annuler ».
async fn annuler_avant_reconnexion(cx: &mut TestAppContext, language: Language) {
    use std::sync::Arc;
    use inser_agents::harness::{Block, Placement, Role};
    use inser_agents::model_choice::ModelChoice;
    use inser_agents::store::{HarnessLink, NewTask};
    let (store, mock) = connected(cx, "idle").await;
    let task = NewTask {
        repo: Some("/r".into()), engine: "claude".into(), placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto), consigne: "A".into(), ..Default::default()
    };
    let id = store.update(cx, |s, cx| s.start_task(task, cx)).await.expect("tour A");
    assert!(mock.step());
    cx.run_until_parked();
    store.update(cx, |s, cx| {
        assert_eq!(s.tasks[&id].state, TaskState::Running);
        for text in ["B", "C"] {
            assert!(s.queue_message(&id, ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
        }
        s.choose_engine(&id, "codex", None, ModelChoice::default(), cx);
    });
    let (window, _thread) = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::thread::view::ThreadView::new(id.clone(), w, cx))).unwrap()
    });
    cx.run_until_parked();
    click(cx, window, language, "composer-relay-preview");
    mock.settle();
    cx.run_until_parked();
    let b = store.read_with(cx, |s, _| {
        let q = &s.queues[&id];
        assert_eq!(s.tasks[&id].state, TaskState::Idle);
        assert!(q.relay_pause.is_some() && q.hold.is_none());
        assert_eq!(q.items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B", "C"]);
        q.items[0].id.clone()
    });
    assert!(sent_to(&mock).is_empty());
    mock.set_override("harness_send", Some(Arc::new(|params, m| {
        let sent = m.real_call("harness_send", params);
        Box::pin(async move {
            sent.await?;
            Err("connexion perdue".into())
        })
    })));
    let (release, read) = futures::channel::oneshot::channel::<()>();
    let read = futures::FutureExt::shared(read);
    mock.set_override("harness_journal", Some(Arc::new(move |_, _| {
        let read = read.clone();
        Box::pin(async move {
            read.await.expect("fin de la lecture");
            Err("journal indisponible".into())
        })
    })));
    row_click(cx, window, language, &b, "SendNow");
    mock.set_override("harness_send", None);
    let sends = || sent_to(&mock).into_iter().map(|(text, _, _)| text).collect::<Vec<_>>();
    let checks = || mock.calls_to("harness_journal").iter().filter(|p| p["kind"] == "turn.queued_by_user" && p["taskId"] == id).count();
    assert!(checks() > 0);
    assert_eq!(sends(), ["B"]);
    let pending = cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        w.find("relay-preview-cancel-pause").label().unwrap().to_string()
    })).unwrap();
    release.send(()).unwrap();
    mock.settle();
    cx.run_until_parked();
    check_cancel_pause(cx, window, language, Some(&pending));
    click(cx, window, language, "relay-preview-cancel");
    store.read_with(cx, |s, _| {
        let q = &s.queues[&id];
        assert!(q.relay_pause.is_none() && q.hold.is_none());
        assert_eq!(q.items[0].state, QueueState::Uncertain);
        assert!(q.items[0].check.as_deref().unwrap().contains("journal indisponible"));
        assert_eq!(q.items[1].state, QueueState::Waiting);
    });
    assert_eq!(sends(), ["B"]);
    for readable in [false, true] {
        mock.lose_harness();
        cx.run_until_parked();
        assert!(store.read_with(cx, |s, _| matches!(s.link, HarnessLink::Lost { .. })));
        if readable {
            mock.set_override("harness_journal", None);
        }
        let before = checks();
        store.update(cx, |s, cx| s.connect(cx)).await;
        cx.run_until_parked();
        assert!(store.read_with(cx, |s, _| s.link == HarnessLink::Ready));
        assert!(checks() > before);
        if !readable {
            assert_eq!(sends(), ["B"]);
            assert!(store.read_with(cx, |s, _| s.queues[&id].items[0].state == QueueState::Uncertain));
        }
    }
    mock.settle();
    cx.run_until_parked();
    assert_eq!(sends(), ["B", "C"]);
    assert!(store.read_with(cx, |s, _| !s.queues.contains_key(&id) && s.tasks[&id].state == TaskState::Idle));
    let transcript = mock.transcript_of(&id);
    let messages: Vec<_> = transcript.iter().filter(|e| e.role == Role::User)
        .flat_map(|e| &e.content).filter_map(|b| match b { Block::Text { text } => Some(text.as_str()), _ => None }).collect();
    assert_eq!(messages, ["A", "B", "C"]);
    assert_eq!(mock.calls_to("harness_start").len(), 1);
    assert!(mock.calls_to("harness_resume").is_empty());
    assert_eq!(pending, with_language(language, || tr(
        "“Cancel” lifts only this preview’s pause. If the log confirms the message was received, queued messages may be sent without “Resume”. Check the queue.",
        "« Annuler » ne lève que la pause de cet aperçu. Si le journal confirme la réception du message, les messages en attente peuvent partir sans « Reprendre ». Vérifie la file.",
    )));
}

#[gpui_kit::test]
async fn annuler_avant_reconnexion_en(cx: &mut TestAppContext) {
    annuler_avant_reconnexion(cx, Language::English).await;
}

#[gpui_kit::test]
async fn annuler_avant_reconnexion_fr(cx: &mut TestAppContext) {
    annuler_avant_reconnexion(cx, Language::French).await;
}

// Après l’arrêt, seul C a été ajouté depuis. La vérification de B peut le libérer.
async fn verification_apres_arret(cx: &mut TestAppContext, language: Language) {
    let (window, store, mock) = file_avec_ajout(cx, language, true).await;
    refuse_sends(&mock, "connexion perdue");
    journal_reads(&mock, None);
    let b = &ids_of(&store, cx)[0];
    store.update(cx, |s, cx| s.send_queued_now("a", b, cx));
    cx.run_until_parked();
    assert_eq!(sent_to(&mock).into_iter().map(|(text, _, _)| text).collect::<Vec<_>>(), ["A", "B"]);
    check_cancel_pause(cx, window, language, Some(with_language(language, || tr(
        "“Cancel” lifts only this preview’s pause. If the log confirms receipt, only messages added since the stop may be sent without “Resume”. Check the queue.",
        "« Annuler » ne lève que la pause de cet aperçu. Si le journal confirme la réception, seuls les messages ajoutés depuis l’arrêt peuvent partir sans « Reprendre ». Vérifie la file.",
    ))));
    journal_reads(&mock, Some(serde_json::json!([])));
    store.update(cx, |s, cx| s.check_queued("a", b, cx)).await;
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.queues["a"].items[0].state == QueueState::Absent));
    check_cancel_pause(cx, window, language, Some(with_language(language, || tr(
        "“Cancel” lifts only this preview’s pause. Check the queue before resuming.",
        "« Annuler » ne lève que la pause de cet aperçu. Vérifie la file avant de reprendre.",
    ))));
    click(cx, window, language, "relay-preview-cancel");
    assert_eq!(sent_to(&mock).len(), 2);
}

#[gpui_kit::test]
async fn verification_apres_arret_en(cx: &mut TestAppContext) {
    verification_apres_arret(cx, Language::English).await;
}

#[gpui_kit::test]
async fn verification_apres_arret_fr(cx: &mut TestAppContext) {
    verification_apres_arret(cx, Language::French).await;
}

// « Envoyer maintenant » peut donner la priorité à B malgré l’arrêt.
// L’aperçu ne peut alors plus le décrire comme retenu avec les anciens messages.
async fn priorite_apres_arret(cx: &mut TestAppContext, language: Language) {
    let (window, store, mock) = file_avec_ajout(cx, language, true).await;
    // Une réponse perdue retient la file avant que B ne devienne prioritaire.
    refuse_sends(&mock, "connexion perdue");
    mock.set_override("harness_journal", Some(std::sync::Arc::new(|_, _| Box::pin(async { Err("journal indisponible".into()) }))));
    let ids = ids_of(&store, cx);
    let (b, c) = (&ids[0], &ids[1]);
    store.update(cx, |s, cx| s.send_queued_now("a", c, cx));
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.queues["a"].items.iter().any(|m| &m.id == c && m.state == QueueState::Uncertain)));
    check_cancel_pause(cx, window, language, Some(with_language(language, || tr(
        "“Cancel” lifts only this preview’s pause. Check the queue before resuming.",
        "« Annuler » ne lève que la pause de cet aperçu. Vérifie la file avant de reprendre.",
    ))));
    mock.lose_harness();
    cx.run_until_parked();
    store.update(cx, |s, cx| s.send_queued_now("a", b, cx));
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.queues["a"].urgent.as_ref() == Some(b)));
    check_cancel_pause(cx, window, language, Some(with_language(language, || tr(
        "“Cancel” lifts only this preview’s pause. Some messages may be sent without “Resume”.",
        "« Annuler » ne lève que la pause de cet aperçu. Certains messages peuvent partir sans « Reprendre ».",
    ))));
    assert_eq!(sent_to(&mock).into_iter().map(|(text, _, _)| text).collect::<Vec<_>>(), ["A", "C"]);
}

#[gpui_kit::test]
async fn priorite_apres_arret_en(cx: &mut TestAppContext) {
    priorite_apres_arret(cx, Language::English).await;
}

#[gpui_kit::test]
async fn priorite_apres_arret_fr(cx: &mut TestAppContext) {
    priorite_apres_arret(cx, Language::French).await;
}

// Après le retour au moteur initial, une proposition de quota peut prendre la place
// de l'offre manuelle. La vue a toujours sa marque, contrairement à un aperçu de quota neuf.
async fn quota_dans_l_apercu_manuel(cx: &mut TestAppContext, language: Language) {
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, language, "composer-relay-preview");
    click(cx, window, language, "engine-chip");
    click(cx, window, language, "engine-claude-cli");
    end_of_turn(&store, cx, language);
    with_language(language, || {
        assert!(store.update(cx, |s, cx| s.simulate_quota_refusal("a", "seven_day", cx)));
        cx.run_until_parked();
    });
    click(cx, window, language, "relay-preview-reread");
    check_cancel_pause(cx, window, language, Some(cancel_pause(language)));
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-limit").is_some());
        assert_eq!(w.find("relay-preview-queue-0").label(), Some(tr("1. B — Queued", "1. B — En file")));
        assert!(w.find("relay-preview-omission-0").label().unwrap().starts_with(tr("If you confirm", "Si tu confirmes")));
    })).unwrap();
    assert!(sent_to(&mock).is_empty());
    click(cx, window, language, "relay-preview-cancel");
    assert!(!queue_texts(&store, cx).2);
}

#[gpui_kit::test]
async fn pause_apres_relecture_avec_quota_en(cx: &mut TestAppContext) {
    quota_dans_l_apercu_manuel(cx, Language::English).await;
}

#[gpui_kit::test]
async fn pause_apres_relecture_avec_quota_fr(cx: &mut TestAppContext) {
    quota_dans_l_apercu_manuel(cx, Language::French).await;
}

// La coupure retire les annonces du harness et provoque la relecture.
async fn coupure_dans_l_apercu(cx: &mut TestAppContext, language: Language) {
    let (_, store, mock) = manual_fixture(cx).await;
    let window = apercu_bas(cx, language);
    with_language(language, || {
        mock.lose_harness();
        cx.run_until_parked();
    });
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
    assert!(sent_to(&mock).is_empty());
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-confirm").is_none());
        assert_eq!(w.find("relay-preview-blocked").label(), Some(tr(
            "Reconnect to the harness, then review the preview again.", "Reconnecte le harness, puis relis l’aperçu."
        )));
        assert_eq!(w.find("relay-preview-cancel-pause").label(), Some(tr(
            "“Cancel” lifts only this preview’s pause. Queued messages may be sent after reconnection.",
            "« Annuler » ne lève que la pause de cet aperçu. Les messages en file peuvent partir après reconnexion."
        )));
        assert_eq!(w.find("relay-preview-queue-0").label(), Some(tr("1. B — Paused", "1. B — En pause")));
        assert_eq!(w.find("relay-preview-queue-1").label(), Some(tr("2. C — Paused", "2. C — En pause")));
        assert_eq!(w.find("relay-preview-notice").label(), Some(tr("Preview updated.", "Aperçu actualisé.")));
    })).unwrap();
    lire_et_annuler(cx, window, language, &mock, &["relay-preview-queue-0", "relay-preview-queue-1", "relay-preview-cancel-pause"]);
    assert_eq!(queue_texts(&store, cx), (bc(), None, false));
    assert!(sent_to(&mock).is_empty(), "pas de départ sans liaison");
}

#[gpui_kit::test]
async fn pause_apres_relecture_sans_liaison_en(cx: &mut TestAppContext) {
    coupure_dans_l_apercu(cx, Language::English).await;
}

#[gpui_kit::test]
async fn pause_apres_relecture_sans_liaison_fr(cx: &mut TestAppContext) {
    coupure_dans_l_apercu(cx, Language::French).await;
}

// Harness sans l'annonce d'admission par clé : « Confirmer » n'est pas offert et l'écran dit
// pourquoi, dans les deux langues ; rien ne part.
#[gpui_kit::test]
fn sans_l_annonce_d_idempotence_la_confirmation_est_absente_et_dite(cx: &mut TestAppContext) {
    let (window, _store, mock, _view, _closed) = fixture(cx);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-confirm").is_none());
        assert_eq!(
            w.find("relay-preview-blocked").label(),
            Some("This harness does not announce single admission of messages (idempotencyProtocol). Confirmation is not offered: update the harness.")
        );
    })
    .unwrap();
    // Le même aperçu ouvert dans une application en français.
    let french = cx.update(|cx| {
        with_language(Language::French, || {
            gpui_kit::open_window(Default::default(), cx, |w, cx| {
                let preview = cx.new(|cx| RelayPreviewView::new("a", |_, _| {}, w, cx));
                cx.new(|_| Root(preview))
            })
            .unwrap()
            .0
        })
    });
    cx.update_window(french, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert!(w.try_find("relay-preview-confirm").is_none());
            assert_eq!(
                w.find("relay-preview-blocked").label(),
                Some("Ce harness n’annonce pas l’admission unique des messages (idempotencyProtocol). La confirmation n’est pas offerte : mets à jour le harness.")
            );
        });
    })
    .unwrap();
    assert!(mock.calls_to("harness_send").is_empty());
}

struct TrayRoot;

impl Render for TrayRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(crate::thread::queue_tray::QueueTray::new("a"))
    }
}

/// Le plateau de la file de « a », seul dans une fenêtre : la session à l'écran.
fn tray_window(cx: &mut TestAppContext) -> AnyWindowHandle {
    let (window, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| TrayRoot)).unwrap());
    window
}

// AC-51.3, à l'écran : la réponse d'admission du relais est perdue après le clic. Sa ligne dit sa
// destination et n'offre que « Vérifier » et « Retirer » ; chaque retour sur la session relit le
// journal ; l'admission trouvée retire le relais sans second envoi. Les deux langues.
async fn ac_51_3_a_l_ecran(cx: &mut TestAppContext, language: Language, check: &str, remove: &str, to: &str) {
    use std::sync::Arc;
    use inser_agents::compose::queue::{QueueState, key_digest};
    let (window, store, mock) = manual_fixture(cx).await;
    // L'aperçu ouvert pendant le tour met la file en pause ; le tour finit ; « Confirmer ».
    assert!(store.update(cx, |s, cx| s.pause_for_relay_preview("a", cx)).is_some());
    end_of_turn(&store, cx, language);
    mock.set_override("harness_send", Some(Arc::new(|_, _| Box::pin(async { Err("connexion perdue".to_string()) }))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal indisponible".to_string()) }))));
    let decision = store.update(cx, |s, cx| {
        with_language(language, || {
            let fingerprint = s.relay_preview("a").map(|p| p.fingerprint).unwrap();
            s.confirm_relay_preview("a", fingerprint, cx)
        })
    });
    assert_eq!(decision, inser_agents::store::RelayDecision::Queued);
    cx.run_until_parked();
    let relay = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.confirmed_to.is_some()).map(|m| (m.id.clone(), m.state)));
    let (id, state) = relay.expect("le relais reste en file");
    assert_eq!(state, QueueState::Uncertain);
    assert_eq!(mock.calls_to("harness_send").len(), 1);
    // La session quitte l'écran (le compositeur et son plateau se ferment).
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    // Retour sur la session : le plateau apparaît, relit le journal (encore indisponible).
    let journal_reads = mock.calls_to("harness_journal").len();
    let tray = tray_window(cx);
    cx.update_window(tray, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            let row = w.within(SharedString::from(format!("queued-{id}")));
            assert_eq!(row.find("Check").label(), Some(check));
            assert_eq!(row.find("Remove").label(), Some(remove));
            assert!(row.try_find("Resend").is_none() && row.try_find("Edit").is_none() && row.try_find("SendNow").is_none());
            assert_eq!(row.find("destination").label(), Some(to));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_journal").len(), journal_reads + 1, "relu au retour");
    assert_eq!(store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.id == id).map(|m| m.state)), Some(QueueState::Uncertain));
    cx.update_window(tray, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_journal").len(), journal_reads + 1, "une fois par retour, pas à chaque image");
    cx.update_window(tray, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    // Nouveau retour : l'admission est au journal. Livré, sans second envoi ; B et C en pause.
    let admitted = serde_json::json!([{"seq": 9, "tsMs": 9, "taskId": "a", "kind": "turn.queued_by_user", "payload": {"idempotencyKeyDigest": key_digest(&id)}}]);
    mock.set_override("harness_journal", Some(Arc::new(move |_, _| {
        let admitted = admitted.clone();
        Box::pin(async move { Ok(admitted) })
    })));
    let tray = tray_window(cx);
    cx.update_window(tray, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.queues["a"].items.iter().all(|m| m.id != id)));
    assert_eq!(mock.calls_to("harness_send").len(), 1);
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
}

#[gpui_kit::test]
async fn ac_51_3_reponse_perdue_verifier_ou_retirer_puis_relu_au_retour(cx: &mut TestAppContext) {
    ac_51_3_a_l_ecran(cx, Language::English, "Check harness log", "Remove (may already have been received)", "To Codex · Personal").await;
}

#[gpui_kit::test]
async fn ac_51_3_reponse_perdue_verifier_ou_retirer_puis_relu_au_retour_en_francais(cx: &mut TestAppContext) {
    ac_51_3_a_l_ecran(cx, Language::French, "Vérifier au journal du harness", "Retirer (il a peut-être été reçu)", "Vers Codex · Personal").await;
}

// ---------- Gardes de U51-B02 (revue RU51B-R01), à l'écran ----------

fn ids_of(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Vec<String> {
    store.read_with(cx, |s, _| s.queues.get("a").map(|q| q.items.iter().map(|m| m.id.clone()).collect()).unwrap_or_default())
}

// Masquage : le compte de destination porte une adresse. La ligne du relais la masque comme
// l'aperçu, dans son texte et son nom accessible, dans les deux langues.
async fn masquage_a_l_ecran(cx: &mut TestAppContext, language: Language, to: &str, preview_to: &str) {
    use std::sync::Arc;
    let (window, store, mock) = manual_fixture(cx).await;
    store.update(cx, |s, cx| {
        let codex = s.meter_accounts.get_mut("codex").expect("comptes Codex");
        codex[0].account.label = Some("jane.doe@example.org".into());
        cx.notify();
    });
    cx.update_window(window, |_, w, cx| with_language(language, || w.click("composer-relay-preview", cx))).unwrap();
    cx.run_until_parked();
    end_of_turn(&store, cx, language);
    mock.set_override("harness_send", Some(Arc::new(|_, _| Box::pin(async { Err("connexion perdue".to_string()) }))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal indisponible".to_string()) }))));
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            assert_eq!(w.find("relay-preview-to").label(), Some(preview_to));
            w.click("relay-preview-confirm", cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    let id = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.confirmed_to.is_some()).map(|m| m.id.clone())).expect("relais");
    let tray = tray_window(cx);
    cx.update_window(tray, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            let row = w.within(SharedString::from(format!("queued-{id}")));
            // Le nom accessible et le texte de la ligne sont une seule chaîne (`destination_label`).
            assert_eq!(row.find("destination").label(), Some(to));
        });
    })
    .unwrap();
}

#[gpui_kit::test]
async fn masquage_de_l_adresse_sur_la_ligne_du_relais(cx: &mut TestAppContext) {
    masquage_a_l_ecran(cx, Language::English, "To Codex · j•••@example.org", "To: Codex · j•••@example.org").await;
}

#[gpui_kit::test]
async fn masquage_de_l_adresse_sur_la_ligne_du_relais_en_francais(cx: &mut TestAppContext) {
    masquage_a_l_ecran(cx, Language::French, "Vers Codex · j•••@example.org", "Vers : Codex · j•••@example.org").await;
}

// ---------- U51-B03 · un seul relais, pause visible de la session, à l'écran ----------

/// Les textes d'une langue pour les tests de la pause et du relais unique.
struct Texts {
    language: Language,
    /// L'état de la file en pause.
    paused: &'static str,
    kept: &'static str,
    /// La raison d'un aperçu bloqué par un relais déjà en file.
    moved: &'static str,
    /// L'état de la file suspendue après un échec.
    failed: &'static str,
    /// L'avis d'une confirmation refusée.
    refused: &'static str,
}

const EN: Texts = Texts {
    language: Language::English,
    paused: "Queue paused",
    kept: "Queue paused until “Resume”",
    moved: "A relay is already in the queue. Send it from the queue, or use “Edit” to put its text and attachments back in your draft.",
    failed: "Queue paused after a failure",
    refused: "This confirmation was declined.",
};

const FR: Texts = Texts {
    language: Language::French,
    paused: "File en pause",
    kept: "File en pause jusqu’à « Reprendre »",
    moved: "Un relais est déjà en file. Envoie-le depuis la file, ou « Modifier » remet son texte et ses pièces jointes dans le brouillon.",
    failed: "File suspendue après un échec",
    refused: "Cette confirmation a été refusée.",
};

/// Rend le plateau de « a » dans `language` et lit son état (`None` : pas de plateau).
fn tray_status(cx: &mut TestAppContext, tray: AnyWindowHandle, language: Language) -> (Option<String>, bool) {
    cx.update_window(tray, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            (w.try_find("queue-status").and_then(|e| e.label().map(str::to_string)), w.try_find("queue-resume").is_some())
        })
    })
    .unwrap()
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language, id: &'static str) {
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            w.click(id, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
}

/// La raison affichée d'un aperçu bloqué, et « Continuer sur … » grisé.
fn blocked(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) -> (Option<String>, Option<bool>) {
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            (w.find("relay-preview-blocked").label().map(str::to_string), w.find("relay-preview-confirm").disabled())
        })
    })
    .unwrap()
}

/// Clique `action` sur la ligne du message `id` du plateau.
fn row_click(cx: &mut TestAppContext, tray: AnyWindowHandle, language: Language, id: &str, action: &'static str) {
    cx.update_window(tray, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            w.within(SharedString::from(format!("queued-{id}"))).click(action, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
}

fn draft_text(cx: &mut TestAppContext) -> String {
    cx.update(|cx| inser_agents::compose::drafts::DraftsStore::global(cx).read(cx).draft("a").text)
}

fn refuse_sends(mock: &MockHarness, refusal: &'static str) {
    mock.set_override("harness_send", Some(std::sync::Arc::new(move |_, _| Box::pin(async move { Err(refusal.to_string()) }))));
}

fn accept_sends(mock: &MockHarness) {
    mock.set_override("harness_send", Some(std::sync::Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
}

// Correction 3 : la file vidée pendant le tour (« Modifier » B, « Supprimer » C) : le plateau
// reste, vide, en pause avec « Reprendre ». Le tour fini, file vide et session au repos : la
// pause tombe, le plateau disparaît.
async fn file_videe_puis_repos_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    let ids = ids_of(&store, cx);
    store.update(cx, |s, cx| {
        s.edit_queued("a", &ids[0], cx);
        s.remove_queued("a", &ids[1], cx);
    });
    cx.run_until_parked();
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.paused.to_string()), true));
    end_of_turn(&store, cx, t.language);
    assert_eq!(tray_status(cx, tray, t.language), (None, false));
    check_cancel_pause(cx, window, t.language, None);
    assert!(store.read_with(cx, |s, _| !s.queues.contains_key("a")));
    assert!(sent_to(&mock).is_empty());
}

#[gpui_kit::test]
async fn file_videe_pendant_un_tour_puis_au_repos(cx: &mut TestAppContext) {
    file_videe_puis_repos_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn file_videe_pendant_un_tour_puis_au_repos_en_francais(cx: &mut TestAppContext) {
    file_videe_puis_repos_a_l_ecran(cx, FR).await;
}

// Correction 4 : deux fenêtres sur la session. L'aperçu de la première pose la pause ; la seconde
// confirme. L'« Annuler » périmé de la première ne défait pas cette confirmation : B et C restent
// en pause, le plateau le dit.
async fn annulation_perimee_a_l_ecran(cx: &mut TestAppContext, t: Texts, sent: &str) {
    let (first, store, mock) = manual_fixture(cx).await;
    click(cx, first, t.language, "composer-relay-preview");
    let (second, _composer) = composer_window(cx);
    cx.run_until_parked();
    click(cx, second, t.language, "composer-relay-preview");
    let kept = match t.language {
        Language::English => "“Cancel” leaves the queue paused.",
        Language::French => "« Annuler » ne lève pas la pause de la file.",
    };
    check_cancel_pause(cx, second, t.language, Some(kept));
    end_of_turn(&store, cx, t.language);
    click(cx, second, t.language, "relay-preview-confirm");
    assert_eq!(sent_to(&mock), [(sent.to_string(), Some("codex".to_string()), Some("default".to_string()))]);
    check_cancel_pause(cx, first, t.language, Some(kept));
    cx.update_window(first, |_, w, cx| with_language(t.language, || {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-stale").label(), Some(tr(
            "This preview changed. Review it again before confirming.",
            "Cet aperçu a changé. Relis-le avant de confirmer.",
        )));
        assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
    })).unwrap();
    click(cx, first, t.language, "relay-preview-cancel");
    assert_eq!(sent_to(&mock).len(), 1);
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.kept.to_string()), true));
}

#[gpui_kit::test]
async fn une_annulation_perimee_ne_defait_pas_une_confirmation_faite_ailleurs(cx: &mut TestAppContext) {
    annulation_perimee_a_l_ecran(cx, EN, "Continue where you left off.").await;
}

#[gpui_kit::test]
async fn une_annulation_perimee_ne_defait_pas_une_confirmation_faite_ailleurs_en_francais(cx: &mut TestAppContext) {
    annulation_perimee_a_l_ecran(cx, FR, "Continue là où tu t’es arrêté.").await;
}

// Revue R02 (relais refusé seul) et correction 1 : le harness refuse le relais ; B et C retirés, il
// reste seul. La puce « Aperçu » est là ; l'aperçu dit qu'un relais est déjà en file et ne se
// confirme pas. « Modifier » sur sa ligne rend son texte au brouillon.
async fn relais_refuse_seul_a_l_ecran(cx: &mut TestAppContext, t: Texts, sent: &str) {
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    end_of_turn(&store, cx, t.language);
    refuse_sends(&mock, "le changement de moteur a échoué : résumé impossible");
    click(cx, window, t.language, "relay-preview-confirm");
    let relay = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.confirmed_to.is_some()).map(|m| m.id.clone())).expect("le relais");
    for id in ids_of(&store, cx).into_iter().filter(|id| *id != relay) {
        store.update(cx, |s, cx| s.remove_queued("a", &id, cx));
    }
    cx.run_until_parked();
    assert_eq!(queue_texts(&store, cx).0, [sent.to_string()]);
    click(cx, window, t.language, "composer-relay-preview");
    assert_eq!(blocked(cx, window, t.language), (Some(t.moved.to_string()), Some(true)));
    let tray = tray_window(cx);
    row_click(cx, tray, t.language, &relay, "Edit");
    assert_eq!(draft_text(cx), sent);
    assert_eq!(mock.calls_to("harness_send").len(), 1);
}

#[gpui_kit::test]
async fn un_relais_refuse_seul_se_recupere_par_modifier(cx: &mut TestAppContext) {
    relais_refuse_seul_a_l_ecran(cx, EN, "Continue where you left off.").await;
}

#[gpui_kit::test]
async fn un_relais_refuse_seul_se_recupere_par_modifier_en_francais(cx: &mut TestAppContext) {
    relais_refuse_seul_a_l_ecran(cx, FR, "Continue là où tu t’es arrêté.").await;
}

// Revue R02 (nouvelle demande perdue) : un relais refusé est en file ; revenu au compte de la
// session, D part (« Envoyer maintenant ») et se heurte au quota. L'aperçu de l'offre dit qu'un
// relais est déjà en file et ne se confirme pas ; l'offre reste. « Modifier » rend le relais au
// brouillon ; relu, l'aperçu renvoie D, pas l'ancienne demande.
async fn nouvelle_demande_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    use inser_agents::model_choice::ModelChoice;
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    end_of_turn(&store, cx, t.language);
    refuse_sends(&mock, "le changement de moteur a échoué : résumé impossible");
    click(cx, window, t.language, "relay-preview-confirm");
    accept_sends(&mock);
    let relay = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.confirmed_to.is_some()).map(|m| m.id.clone())).expect("le relais");
    store.update(cx, |s, cx| {
        s.choose_engine("a", "claude", Some("cli"), ModelChoice::default(), cx);
        for id in s.queues["a"].items.iter().filter(|m| m.id != relay).map(|m| m.id.clone()).collect::<Vec<_>>() {
            s.remove_queued("a", &id, cx);
        }
        assert!(s.queue_message("a", ComposedMessage { text: "D".into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
    });
    cx.run_until_parked();
    let d = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.text == "D").map(|m| m.id.clone())).expect("D en file");
    let tray = tray_window(cx);
    row_click(cx, tray, t.language, &d, "SendNow");
    assert_eq!(sent_to(&mock)[1..], [("D".to_string(), None, None)]);
    store.update(cx, |s, cx| {
        s.echoes.clear();
        assert!(with_language(t.language, || s.simulate_quota_refusal("a", "seven_day", cx)), "un relais proposé pour D");
    });
    cx.run_until_parked();
    click(cx, window, t.language, "quota-offer-accept");
    assert_eq!(blocked(cx, window, t.language), (Some(t.moved.to_string()), Some(true)));
    assert!(store.read_with(cx, |s, _| s.quota_offers.contains_key("a")), "l'offre reste");
    row_click(cx, tray, t.language, &relay, "Edit");
    click(cx, window, t.language, "relay-preview-reread");
    cx.update_window(window, |_, w, cx| {
        with_language(t.language, || {
            w.render_frame(cx);
            assert!(w.find("relay-preview-prepared").label().unwrap().contains("D"));
            w.click("relay-preview-confirm", cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(sent_to(&mock)[2..], [("D".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

#[gpui_kit::test]
async fn un_relais_en_file_ne_perd_pas_la_nouvelle_demande(cx: &mut TestAppContext) {
    nouvelle_demande_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn un_relais_en_file_ne_perd_pas_la_nouvelle_demande_en_francais(cx: &mut TestAppContext) {
    nouvelle_demande_a_l_ecran(cx, FR).await;
}

// Revue R02 (mode) et correction 5 : Plan choisi au compositeur, la session en Auto, le message
// refusé sans mode. L'aperçu de quota montre Plan, et le relais part en Plan.
async fn mode_a_l_ecran(cx: &mut TestAppContext, language: Language, mode: &str) {
    let (window, store, mock, _view, _closed) = quota_fixture(cx, language).await;
    store.update(cx, |s, cx| {
        s.mode_choice.insert("a".into(), PermissionMode::Plan);
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, window, language, "relay-preview-reread");
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            assert_eq!(w.find("relay-preview-mode").label(), Some(mode));
            w.click("relay-preview-confirm", cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    let sends = mock.calls_to("harness_send");
    assert_eq!(sends.last().map(|p| p["permissionMode"].clone()), Some(serde_json::json!("plan")));
}

#[gpui_kit::test]
async fn le_mode_montre_est_le_mode_envoye(cx: &mut TestAppContext) {
    mode_a_l_ecran(cx, Language::English, "Mode: Plan").await;
}

#[gpui_kit::test]
async fn le_mode_montre_est_le_mode_envoye_en_francais(cx: &mut TestAppContext) {
    mode_a_l_ecran(cx, Language::French, "Mode : Plan").await;
}

/// Deux onglets : le fil de « a » (son compositeur) ou un autre, selon `shown`.
struct Tabs {
    composer: Entity<crate::thread::composer::Composer>,
    shown: bool,
}

impl Render for Tabs {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().when(self.shown, |d| d.child(self.composer.clone()))
    }
}

// Revue R02 (résumé modifié perdu au changement d'onglet) : l'aperçu ouvert, page « Nouveau fil »,
// résumé modifié. L'onglet quitté puis repris (le fil n'est plus rendu, puis l'est de nouveau) :
// rien ne s'est fermé, le résumé modifié est là, la pause aussi.
async fn resume_a_l_ecran(cx: &mut TestAppContext, language: Language, title: &str) {
    let (_window, store, _mock) = manual_fixture(cx).await;
    let shown: Rc<std::cell::RefCell<Option<Entity<RelayPreviewView>>>> = Rc::default();
    let keep = shown.clone();
    let _observe = cx.update(|cx| cx.observe_new::<RelayPreviewView>(move |_, _, cx| *keep.borrow_mut() = Some(cx.entity())));
    let (tabs, root) = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, |w, cx| {
            let composer = cx.new(|cx| crate::thread::composer::Composer::new("a", w, cx));
            cx.new(|_| Tabs { composer, shown: true })
        })
        .unwrap()
    });
    click(cx, tabs, language, "composer-relay-preview");
    click(cx, tabs, language, "relay-preview-new-thread");
    let view = shown.borrow().clone().expect("l'aperçu");
    cx.update_window(tabs, |_, w, cx| view.read(cx).summary.clone().update(cx, |s, cx| s.set_value("Résumé modifié", w, cx))).unwrap();
    let toggle = |cx: &mut TestAppContext, on: bool| {
        root.update(cx, |t, cx| {
            t.shown = on;
            cx.notify();
        });
        cx.update_window(tabs, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    };
    toggle(cx, false);
    cx.update_window(tabs, |_, w, _| assert!(w.try_find("relay-preview").is_none(), "l'autre onglet")).unwrap();
    toggle(cx, true);
    cx.update_window(tabs, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            assert_eq!(w.find("relay-preview").label(), Some(title));
        })
    })
    .unwrap();
    assert_eq!(cx.read(|cx| view.read(cx).summary.read(cx).value().to_string()), "Résumé modifié");
    assert!(queue_texts(&store, cx).2, "la pause reste");
}

#[gpui_kit::test]
async fn le_resume_modifie_reste_au_changement_d_onglet(cx: &mut TestAppContext) {
    resume_a_l_ecran(cx, Language::English, "New thread with a summary").await;
}

#[gpui_kit::test]
async fn le_resume_modifie_reste_au_changement_d_onglet_en_francais(cx: &mut TestAppContext) {
    resume_a_l_ecran(cx, Language::French, "Nouveau fil avec un résumé").await;
}

// Revue R02 (« après un échec » affiché à tort) et correction 2 : après le relais, Entrée dans le
// compositeur met D en file, derrière B et C, sans priorité ; rien ne part. B et C, les anciens
// messages en pause, retirés, le plateau dit toujours la pause, pas un échec.
async fn pas_d_echec_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    end_of_turn(&store, cx, t.language);
    click(cx, window, t.language, "relay-preview-confirm");
    assert_eq!(sent_to(&mock).len(), 1);
    // L'écho du relais relu : sans la pause, D partirait tout de suite, devant.
    store.update(cx, |s, _| s.echoes.clear());
    let (other, composer) = composer_window(cx);
    cx.update_window(other, |_, w, cx| {
        with_language(t.language, || {
            w.focus(&gpui_kit::Focusable::focus_handle(&composer, cx), cx);
            w.render_frame(cx);
            w.input("D", cx);
            w.press("enter", cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(sent_to(&mock).len(), 1, "rien ne part pendant la pause");
    assert_eq!(queue_texts(&store, cx), (vec!["B".to_string(), "C".to_string(), "D".to_string()], None, true));
    assert!(store.read_with(cx, |s, _| s.queues["a"].urgent.is_none()), "sans priorité");
    let ids = ids_of(&store, cx);
    store.update(cx, |s, cx| {
        for id in &ids[..2] {
            s.remove_queued("a", id, cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(queue_texts(&store, cx), (vec!["D".to_string()], None, true));
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.kept.to_string()), true));
}

#[gpui_kit::test]
async fn apres_le_relais_la_pause_ne_devient_pas_un_echec(cx: &mut TestAppContext) {
    pas_d_echec_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn apres_le_relais_la_pause_ne_devient_pas_un_echec_en_francais(cx: &mut TestAppContext) {
    pas_d_echec_a_l_ecran(cx, FR).await;
}

// Revue R02 (volet caché) et redémarrage : l'aperçu ouvert, sa vue disparaît sans « Annuler »
// (fenêtre fermée). La pause reste, visible au plateau avec « Reprendre ». Inser redémarre (store
// neuf sur le même stockage) : la pause est relue, la fin du tour ne fait rien partir,
// « Reprendre » la lève et B part.
async fn redemarrage_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    let (window, _store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.paused.to_string()), true));
    cx.update_window(tray, |_, w, _| w.remove_window()).unwrap();
    let store = started(cx, &mock, "running").await;
    cx.run_until_parked();
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.kept.to_string()), true));
    end_of_turn(&store, cx, t.language);
    assert!(sent_to(&mock).is_empty(), "rien ne part sans geste");
    click(cx, tray, t.language, "queue-resume");
    assert_eq!(sent_to(&mock).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["B"]);
    assert!(!queue_texts(&store, cx).2, "« Reprendre » lève la pause");
}

#[gpui_kit::test]
async fn redemarrage_avec_une_pause(cx: &mut TestAppContext) {
    redemarrage_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn redemarrage_avec_une_pause_en_francais(cx: &mut TestAppContext) {
    redemarrage_a_l_ecran(cx, FR).await;
}

// ---------- U51-B04 · liste fermée (revue RU51B-R03), à l'écran ----------

/// Les modes que proposent les modèles de `engine` (catalogue du harness simulé, lu au besoin) ;
/// vide : tous. L'application en `language` : un aperçu ouvert se relit dans cette langue.
async fn engine_modes(store: &Entity<AgentsStore>, cx: &mut TestAppContext, language: Language, engine: &str, modes: &[PermissionMode]) {
    let load = with_language(language, || store.update(cx, |s, cx| s.load_models(engine, false, None, cx)));
    load.await;
    with_language(language, || {
        cx.run_until_parked();
        store.update(cx, |s, cx| {
            for m in s.models.get_mut(engine).expect("le catalogue du moteur") {
                m.modes = modes.to_vec();
            }
            cx.notify();
        });
        cx.run_until_parked();
    });
}

/// L'avis affiché par l'aperçu.
fn notice(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            w.try_find("relay-preview-notice").and_then(|e| e.label().map(str::to_string))
        })
    })
    .unwrap()
}

/// Le tour en cours de « a » finit sur `error`, par le chemin réel du store, l'application en
/// `language`.
fn failed_turn(store: &Entity<AgentsStore>, cx: &mut TestAppContext, language: Language, error: &str) {
    with_language(language, || {
        assert!(store.update(cx, |s, cx| s.simulate_turn_end("a", Some(error), cx)), "un tour en cours");
        cx.run_until_parked();
    });
}

/// Après quota, par le chemin réel : « A » part ; « B » et « C » attendent pendant son tour ; le
/// tour finit en échec (la file est suspendue « échec »), puis son refus de quota est traité. Le
/// compositeur de « a » dans une fenêtre.
async fn failed_quota_fixture(cx: &mut TestAppContext, language: Language) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness) {
    use inser_agents::harness::TaskState;
    let (store, mock) = connected(cx, "idle").await;
    let message = |text: &str| ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    store.update(cx, |s, cx| assert!(s.queue_message("a", message("A"), cx)));
    cx.run_until_parked();
    store.update(cx, |s, cx| {
        s.tasks.get_mut("a").unwrap().state = TaskState::Running;
        s.echoes.clear();
        for text in ["B", "C"] {
            assert!(s.queue_message("a", message(text), cx));
        }
    });
    failed_turn(&store, cx, language, "limite");
    store.update(cx, |s, cx| assert!(with_language(language, || s.simulate_quota_refusal("a", "seven_day", cx)), "un relais proposé"));
    cx.run_until_parked();
    assert_eq!(queue_texts(&store, cx), (bc(), Some(inser_agents::compose::queue::Hold::Failed), false));
    let (window, _composer) = composer_window(cx);
    cx.run_until_parked();
    (window, store, mock)
}

// Point 2, changement manuel : le mode de la session (Auto) cesse d'être offert par Codex pendant
// la lecture. L'aperçu lu est périmé une fois ; relu, il dit lui-même la raison et grise
// « Continuer » (U51-C01) : la confirmation n'atteint plus le dépôt. La pause de l'aperçu garde sa
// marque : le plateau dit la pause, « Annuler » la lève et B part, comme sur `main`.
async fn refus_puis_annuler_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    end_of_turn(&store, cx, t.language);
    engine_modes(&store, cx, t.language, "codex", &[PermissionMode::Plan]).await;
    click(cx, window, t.language, "relay-preview-reread");
    assert_eq!(blocked(cx, window, t.language), (Some(auto_unavailable(t.language).to_string()), Some(true)));
    check_cancel_pause(cx, window, t.language, Some(cancel_pause(t.language)));
    click(cx, window, t.language, "relay-preview-confirm");
    assert_ne!(notice(cx, window, t.language).as_deref(), Some(t.refused), "aucune confirmation tentée");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-stale").is_none(), "relu, l'aperçu ne se dit plus changé");
    })
    .unwrap();
    assert!(sent_to(&mock).is_empty(), "rien n'est parti");
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.paused.to_string()), true));
    engine_modes(&store, cx, t.language, "codex", &[]).await;
    check_cancel_pause(cx, window, t.language, Some(cancel_pause(t.language)));
    click(cx, window, t.language, "relay-preview-cancel");
    assert!(!queue_texts(&store, cx).2, "« Annuler » lève la pause");
    assert_eq!(sent_to(&mock), [("B".to_string(), Some("codex".to_string()), None)]);
}

#[gpui_kit::test]
async fn une_confirmation_refusee_laisse_annuler(cx: &mut TestAppContext) {
    refus_puis_annuler_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn une_confirmation_refusee_laisse_annuler_en_francais(cx: &mut TestAppContext) {
    refus_puis_annuler_a_l_ecran(cx, FR).await;
}

// Point 2, après quota : le compte de destination n'offre pas le mode Auto, la confirmation est
// refusée au dépôt. La suspension « échec » du tour refusé revient, sans pause : le plateau dit
// l'échec, l'offre reste, et « Reprendre » fait partir B.
async fn quota_refuse_puis_reprendre_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    use inser_agents::compose::queue::Hold;
    let (window, store, mock) = failed_quota_fixture(cx, t.language).await;
    click(cx, window, t.language, "quota-offer-accept");
    engine_modes(&store, cx, t.language, "claude", &[PermissionMode::Plan]).await;
    click(cx, window, t.language, "relay-preview-confirm");
    assert_eq!(notice(cx, window, t.language).as_deref(), Some(t.refused), "la confirmation est refusée");
    assert_eq!(sent_to(&mock).len(), 1, "rien n'est parti");
    assert_eq!(queue_texts(&store, cx), (bc(), Some(Hold::Failed), false));
    assert!(store.read_with(cx, |s, _| s.quota_offers.contains_key("a")), "l'offre reste");
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.failed.to_string()), true));
    engine_modes(&store, cx, t.language, "claude", &[]).await;
    click(cx, tray, t.language, "queue-resume");
    assert_eq!(sent_to(&mock)[1].0, "B");
    assert_eq!(queue_texts(&store, cx), (vec!["C".to_string()], None, false));
}

#[gpui_kit::test]
async fn un_relais_de_quota_refuse_laisse_reprendre(cx: &mut TestAppContext) {
    quota_refuse_puis_reprendre_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn un_relais_de_quota_refuse_laisse_reprendre_en_francais(cx: &mut TestAppContext) {
    quota_refuse_puis_reprendre_a_l_ecran(cx, FR).await;
}

// Le moteur reste choisi mais son abonnement n'est plus disponible.
async fn destination_indisponible(cx: &mut TestAppContext, language: Language, reason: &str) {
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, language, "composer-relay-preview");
    store.update(cx, |s, _| s.usage.clear());
    end_of_turn(&store, cx, language);
    let (message, disabled) = blocked(cx, window, language);
    assert!(message.unwrap().contains(reason));
    assert_eq!(disabled, Some(true));
    check_cancel_pause(cx, window, language, Some(cancel_pause(language)));
    click(cx, window, language, "relay-preview-confirm");
    assert!(sent_to(&mock).is_empty());
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
}

#[gpui_kit::test]
async fn destination_indisponible_en(cx: &mut TestAppContext) {
    destination_indisponible(cx, Language::English, "cannot be confirmed here").await;
}

#[gpui_kit::test]
async fn destination_indisponible_fr(cx: &mut TestAppContext) {
    destination_indisponible(cx, Language::French, "ne peut pas être confirmé ici").await;
}

// Une suspension pour échec précède l'ouverture. Annuler ne la lève pas.
async fn annuler_apres_echec(cx: &mut TestAppContext, language: Language, expected: &str) {
    use inser_agents::compose::queue::Hold;
    let (window, store, mock) = manual_fixture(cx).await;
    failed_turn(&store, cx, language, "panne du moteur");
    assert_eq!(queue_texts(&store, cx), (bc(), Some(Hold::Failed), false));
    click(cx, window, language, "composer-relay-preview");
    check_cancel_pause(cx, window, language, Some(expected));
    click(cx, window, language, "relay-preview-cancel");
    assert_eq!(queue_texts(&store, cx), (bc(), Some(Hold::Failed), false));
    assert!(sent_to(&mock).is_empty());
}

#[gpui_kit::test]
async fn annuler_garde_la_suspension_apres_echec(cx: &mut TestAppContext) {
    annuler_apres_echec(cx, Language::English, "“Cancel” lifts only this preview’s pause. The queue stays paused after the failure.").await;
}

#[gpui_kit::test]
async fn annuler_garde_la_suspension_apres_echec_en_francais(cx: &mut TestAppContext) {
    annuler_apres_echec(cx, Language::French, "« Annuler » ne lève que la pause de cet aperçu. La file reste suspendue après l’échec.").await;
}

// Point 3 : l'aperçu manuel ouvert pendant le tour, le tour finit en échec (une panne, pas un
// quota). Le plateau dit l'échec, pas la pause ; la confirmation fait partir le relais seul, et
// l'échec reste, distinct de la pause.
async fn echec_pendant_la_pause_a_l_ecran(cx: &mut TestAppContext, t: Texts, sent: &str) {
    use inser_agents::compose::queue::Hold;
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    failed_turn(&store, cx, t.language, "panne du moteur");
    assert_eq!(queue_texts(&store, cx), (bc(), Some(Hold::Failed), true));
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.failed.to_string()), true));
    click(cx, window, t.language, "relay-preview-confirm");
    assert_eq!(sent_to(&mock), [(sent.to_string(), Some("codex".to_string()), Some("default".to_string()))]);
    assert_eq!(queue_texts(&store, cx), (bc(), Some(Hold::Failed), true));
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.failed.to_string()), true));
}

#[gpui_kit::test]
async fn un_echec_pendant_la_pause_se_montre_et_reste(cx: &mut TestAppContext) {
    echec_pendant_la_pause_a_l_ecran(cx, EN, "Continue where you left off.").await;
}

#[gpui_kit::test]
async fn un_echec_pendant_la_pause_se_montre_et_reste_en_francais(cx: &mut TestAppContext) {
    echec_pendant_la_pause_a_l_ecran(cx, FR, "Continue là où tu t’es arrêté.").await;
}

// Point 4 : un relais refusé est en file ; revenu au compte de la session, D part et se heurte au
// quota. L'utilisateur suit le conseil de l'aperçu : Codex rechoisi, « Envoyer maintenant » sur la
// ligne du relais. Refusé de nouveau, ce renvoi n'est pas admis : l'offre de D reste avec son
// suivi ; le relais repris par « Modifier », D repart vers le compte proposé.
async fn renvoi_refuse_garde_l_offre_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    use inser_agents::model_choice::ModelChoice;
    const REFUSED: &str = "le changement de moteur a échoué : résumé impossible";
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    end_of_turn(&store, cx, t.language);
    refuse_sends(&mock, REFUSED);
    click(cx, window, t.language, "relay-preview-confirm");
    accept_sends(&mock);
    let relay = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.confirmed_to.is_some()).map(|m| m.id.clone())).expect("le relais");
    store.update(cx, |s, cx| {
        s.choose_engine("a", "claude", Some("cli"), ModelChoice::default(), cx);
        for id in s.queues["a"].items.iter().filter(|m| m.id != relay).map(|m| m.id.clone()).collect::<Vec<_>>() {
            s.remove_queued("a", &id, cx);
        }
        assert!(s.queue_message("a", ComposedMessage { text: "D".into(), files: vec![], mode: None, choice: TurnChoice::default() }, cx));
    });
    cx.run_until_parked();
    let d = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.text == "D").map(|m| m.id.clone())).expect("D en file");
    let tray = tray_window(cx);
    row_click(cx, tray, t.language, &d, "SendNow");
    store.update(cx, |s, cx| {
        s.echoes.clear();
        assert!(with_language(t.language, || s.simulate_quota_refusal("a", "seven_day", cx)), "un relais proposé pour D");
    });
    cx.run_until_parked();
    click(cx, window, t.language, "quota-offer-accept");
    assert_eq!(blocked(cx, window, t.language), (Some(t.moved.to_string()), Some(true)));
    // Le conseil suivi : Codex rechoisi, le relais renvoyé depuis la file, refusé de nouveau.
    refuse_sends(&mock, REFUSED);
    store.update(cx, |s, cx| s.choose_engine("a", "codex", None, ModelChoice::default(), cx));
    cx.run_until_parked();
    row_click(cx, tray, t.language, &relay, "SendNow");
    assert_eq!(mock.calls_to("harness_send").len(), 3, "le relais est renvoyé");
    assert_eq!(store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.id == relay).map(|m| m.state)), Some(inser_agents::compose::queue::QueueState::Waiting));
    assert!(store.read_with(cx, |s, _| s.quota_offers.contains_key("a")), "l'offre de D reste");
    accept_sends(&mock);
    store.update(cx, |s, cx| s.choose_engine("a", "claude", Some("cli"), ModelChoice::default(), cx));
    cx.run_until_parked();
    row_click(cx, tray, t.language, &relay, "Edit");
    click(cx, window, t.language, "relay-preview-reread");
    cx.update_window(window, |_, w, cx| {
        with_language(t.language, || {
            w.render_frame(cx);
            assert!(w.find("relay-preview-prepared").label().unwrap().contains("D"));
            w.click("relay-preview-confirm", cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(sent_to(&mock)[3..], [("D".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

#[gpui_kit::test]
async fn renvoyer_l_ancien_relais_ne_perd_pas_l_offre(cx: &mut TestAppContext) {
    renvoi_refuse_garde_l_offre_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn renvoyer_l_ancien_relais_ne_perd_pas_l_offre_en_francais(cx: &mut TestAppContext) {
    renvoi_refuse_garde_l_offre_a_l_ecran(cx, FR).await;
}

// ---------- U51-B05 · liste fermée (revue RU51B-R04), à l'écran ----------

/// `harness_send` accepte, chaque réponse retenue jusqu'à l'ouverture de la porte rendue.
fn held_sends(mock: &MockHarness) -> futures::channel::oneshot::Sender<()> {
    let (open, gate) = futures::channel::oneshot::channel::<()>();
    let gate = futures::FutureExt::shared(gate);
    mock.set_override("harness_send", Some(std::sync::Arc::new(move |_, _| {
        let gate = gate.clone();
        Box::pin(async move {
            let _ = gate.await;
            Ok(serde_json::Value::Null)
        })
    })));
    open
}

/// Le journal du harness simulé : injoignable (`None`), ou ces événements.
fn journal_reads(mock: &MockHarness, events: Option<serde_json::Value>) {
    mock.set_override("harness_journal", Some(std::sync::Arc::new(move |_, _| {
        let events = events.clone();
        Box::pin(async move { events.ok_or_else(|| "journal indisponible".to_string()) })
    })));
}

/// La raison affichée d'un aperçu bloqué (`None` : aucune), et « Continuer sur … » grisé.
fn preview_block(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) -> (Option<String>, Option<bool>) {
    cx.update_window(window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            (w.try_find("relay-preview-blocked").and_then(|e| e.label().map(str::to_string)), w.find("relay-preview-confirm").disabled())
        })
    })
    .unwrap()
}

// Point 2 : après quota, X part et sa réponse se perd (journal injoignable : incertain, sans
// verdict) ; Y part et il est refusé. L'aperçu de l'offre reste bloqué tant que X attend. « Vérifier »
// au plateau : X est absent du journal. Tous les verdicts connus, ce sont des refus : l'offre revient,
// l'aperçu relu n'est plus bloqué, et la confirmation fait partir le relais de A vers « personal ».
async fn offre_apres_deux_refus_a_l_ecran(cx: &mut TestAppContext, t: Texts, waiting: &str) {
    use inser_agents::compose::queue::QueueState;
    let (window, store, mock) = failed_quota_fixture(cx, t.language).await;
    let message = |text: &str| ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() };
    refuse_sends(&mock, "connexion perdue");
    journal_reads(&mock, None);
    store.update(cx, |s, cx| assert!(s.queue_message("a", message("X"), cx)));
    cx.run_until_parked();
    let x = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.text == "X").map(|m| (m.id.clone(), m.state))).expect("X en file");
    assert_eq!(x.1, QueueState::Uncertain);
    refuse_sends(&mock, "la tâche travaille déjà");
    store.update(cx, |s, cx| assert!(s.queue_message("a", message("Y"), cx)));
    cx.run_until_parked();
    assert_eq!(sent_to(&mock).len(), 3);
    click(cx, window, t.language, "quota-offer-accept");
    assert_eq!(preview_block(cx, window, t.language), (Some(waiting.to_string()), Some(true)), "X attend encore son verdict");
    accept_sends(&mock);
    journal_reads(&mock, Some(serde_json::json!([])));
    let tray = tray_window(cx);
    row_click(cx, tray, t.language, &x.0, "Check");
    assert_eq!(store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.id == x.0).map(|m| m.state)), Some(QueueState::Absent));
    click(cx, window, t.language, "relay-preview-reread");
    let (reason, disabled) = preview_block(cx, window, t.language);
    assert_eq!(reason, None, "tous les verdicts connus : l'offre revient");
    assert_ne!(disabled, Some(true), "« Continuer sur … » actif");
    click(cx, window, t.language, "relay-preview-confirm");
    assert_eq!(sent_to(&mock)[3..], [("A".to_string(), Some("claude".to_string()), Some("perso".to_string()))]);
}

#[gpui_kit::test]
async fn l_offre_revient_au_dernier_refus(cx: &mut TestAppContext) {
    offre_apres_deux_refus_a_l_ecran(cx, EN, "Another message was sent since the refusal or is waiting for its answer. Check the thread, then try again.").await;
}

#[gpui_kit::test]
async fn l_offre_revient_au_dernier_refus_en_francais(cx: &mut TestAppContext) {
    offre_apres_deux_refus_a_l_ecran(cx, FR, "Un autre message est parti depuis le refus ou attend sa réponse. Relis le fil puis réessaie.").await;
}

// Point 3 : l'aperçu manuel confirmé, le relais part ; son tour commence puis échoue avant la
// réponse d'admission. Le plateau dit l'échec pendant le vol, et encore après l'admission ; un
// seul envoi.
async fn echec_avant_admission_a_l_ecran(cx: &mut TestAppContext, t: Texts, sent: &str) {
    use inser_agents::compose::queue::{Hold, QueueState};
    use inser_agents::harness::TaskState;
    let (window, store, mock) = manual_fixture(cx).await;
    click(cx, window, t.language, "composer-relay-preview");
    end_of_turn(&store, cx, t.language);
    let open = held_sends(&mock);
    click(cx, window, t.language, "relay-preview-confirm");
    let relay = store.read_with(cx, |s, _| s.queues["a"].items.iter().find(|m| m.confirmed_to.is_some()).map(|m| m.state));
    assert_eq!(relay, Some(QueueState::Flying), "le relais attend sa réponse");
    // Le tour du relais commence (statut du harness), puis échoue, toujours sans réponse à l'envoi.
    store.update(cx, |s, _| s.tasks.get_mut("a").unwrap().state = TaskState::Running);
    failed_turn(&store, cx, t.language, "panne du moteur");
    let tray = tray_window(cx);
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.failed.to_string()), true), "l'échec se montre pendant le vol");
    assert_eq!(store.read_with(cx, |s, _| s.queues["a"].hold), Some(Hold::Failed));
    let _ = open.send(());
    cx.run_until_parked();
    assert_eq!(sent_to(&mock), [(sent.to_string(), Some("codex".to_string()), Some("default".to_string()))]);
    assert_eq!(queue_texts(&store, cx), (bc(), Some(Hold::Failed), true), "admis, l'échec reste");
    assert_eq!(tray_status(cx, tray, t.language), (Some(t.failed.to_string()), true));
}

#[gpui_kit::test]
async fn un_echec_avant_l_admission_se_montre(cx: &mut TestAppContext) {
    echec_avant_admission_a_l_ecran(cx, EN, "Continue where you left off.").await;
}

#[gpui_kit::test]
async fn un_echec_avant_l_admission_se_montre_en_francais(cx: &mut TestAppContext) {
    echec_avant_admission_a_l_ecran(cx, FR, "Continue là où tu t’es arrêté.").await;
}

// ---------- U51-C01 · relais, messages à corriger, à l'écran ----------

/// La raison d'un mode que la destination n'offre pas : celle du refus au départ, dans la langue.
fn auto_unavailable(language: Language) -> &'static str {
    match language {
        Language::French => "Le mode Auto est indisponible. Choisis un autre mode ou change de modèle.",
        _ => "Auto mode is unavailable. Choose a different mode or model.",
    }
}

// Point 1 (RC51B, défaut 1) : Codex ne propose que Plan, le catalogue est lu avant l'ouverture,
// comme au compositeur. L'aperçu le dit lui-même et grise « Continuer », sans jamais appliquer
// Plan ; le clic ne fait rien partir et ne rend pas « Cet aperçu a changé ». Le mode montré reste
// celui du compositeur (Auto).
async fn mode_non_offert_a_l_ecran(cx: &mut TestAppContext, t: Texts) {
    let (window, store, mock) = manual_fixture(cx).await;
    engine_modes(&store, cx, t.language, "codex", &[PermissionMode::Plan]).await;
    click(cx, window, t.language, "composer-relay-preview");
    end_of_turn(&store, cx, t.language);
    assert_eq!(blocked(cx, window, t.language), (Some(auto_unavailable(t.language).to_string()), Some(true)));
    click(cx, window, t.language, "relay-preview-confirm");
    cx.update_window(window, |_, w, cx| {
        with_language(t.language, || {
            w.render_frame(cx);
            assert!(w.try_find("relay-preview-stale").is_none(), "pas de « Cet aperçu a changé »");
            assert_eq!(w.find("relay-preview-mode").label(), Some(if t.language == Language::French { "Mode : Auto" } else { "Mode: Auto" }));
            assert_eq!(w.find("relay-preview-blocked").label(), Some(auto_unavailable(t.language)));
            assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
        })
    })
    .unwrap();
    assert!(sent_to(&mock).is_empty(), "rien n'est parti");
    assert_eq!(queue_texts(&store, cx), (bc(), None, true), "la file reste en pause, intacte");
}

#[gpui_kit::test]
async fn un_mode_non_offert_se_dit_dans_l_apercu(cx: &mut TestAppContext) {
    mode_non_offert_a_l_ecran(cx, EN).await;
}

#[gpui_kit::test]
async fn un_mode_non_offert_se_dit_dans_l_apercu_en_francais(cx: &mut TestAppContext) {
    mode_non_offert_a_l_ecran(cx, FR).await;
}

/// Le fil de la session « a » (journal et compositeur), seul dans une fenêtre 720×640.
fn thread_window(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<crate::thread::view::ThreadView>) {
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
    cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(gpui_kit::px(720.0), gpui_kit::px(640.0)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::thread::view::ThreadView::new("a", w, cx))).unwrap()
    })
}

/// L'aide lue de la puce du moteur (compositeur) et le motif d'échec de la session affiché par le fil.
fn chip_and_failure(cx: &mut TestAppContext, (composer, thread): (AnyWindowHandle, AnyWindowHandle), language: Language) -> (String, Option<String>) {
    let chip = cx
        .update_window(composer, |_, w, cx| {
            with_language(language, || {
                w.render_frame(cx);
                w.find("engine-chip").label().map(str::to_string).expect("la puce du moteur")
            })
        })
        .unwrap();
    let failure = cx
        .update_window(thread, |_, w, cx| {
            with_language(language, || {
                w.render_frame(cx);
                w.try_find("task-error-message").and_then(|e| e.label().map(str::to_string))
            })
        })
        .unwrap();
    (chip, failure)
}

/// Les textes des points 2 et 3 dans une langue.
struct Lost {
    language: Language,
    /// L'aide d'un harness trop ancien, qui reste pour lui seul.
    update: &'static str,
    /// L'aide d'un moteur figé faute de harness joint.
    unreachable: &'static str,
    /// Le motif d'un tour en cours quand la liaison tombe.
    lost: &'static str,
    interrupted: &'static str,
}

const LOST_EN: Lost = Lost {
    language: Language::English,
    update: "Update the harness to switch engines during a session",
    unreachable: "Waiting for the harness: engine switching is unavailable for now",
    lost: "Turn outcome unknown: Lost the connection to the harness during this turn. “Restart” reads the session again.",
    interrupted: "interrupted",
};

const LOST_FR: Lost = Lost {
    language: Language::French,
    update: "Mets à jour le harness pour changer de moteur en cours de session",
    unreachable: "En attente du harness : changement de moteur indisponible pour l’instant",
    lost: "Issue du tour inconnue : Liaison avec le harness perdue pendant ce tour. « Relancer » relit la session.",
    interrupted: "interrompu",
};

/// Le harness s'arrête pendant le tour de « a » (chemin réel, `harnessLost`), le fil et son
/// compositeur à l'écran, l'application en `language`. Rend le store, le double et les fenêtres.
async fn lose_during_turn(cx: &mut TestAppContext, t: &Lost) -> (Entity<AgentsStore>, MockHarness, (AnyWindowHandle, AnyWindowHandle)) {
    let (store, mock) = connected(cx, "running").await;
    let window = (composer_window(cx).0, thread_window(cx).0);
    cx.run_until_parked();
    let (chip, failure) = chip_and_failure(cx, window, t.language);
    assert!(!chip.contains(t.update) && !chip.contains(t.unreachable), "lié : la puce s'ouvre ({chip})");
    assert_eq!(failure, None);
    with_language(t.language, || {
        mock.lose_harness();
        cx.run_until_parked();
    });
    (store, mock, window)
}

// Point 2 (RC51B, défaut 2) : harness arrêté, liaison coupée. Sous le compositeur, plus de « Mets à
// jour le harness » : il n'est pas ancien, il est arrêté. Contre-épreuve : reconnecté à un harness
// qui n'annonce pas le changement de moteur, l'aide « Mets à jour le harness » revient.
async fn harness_arrete_a_l_ecran(cx: &mut TestAppContext, t: Lost) {
    let (store, mock, window) = lose_during_turn(cx, &t).await;
    let (chip, _) = chip_and_failure(cx, window, t.language);
    assert!(chip.ends_with(t.unreachable), "harness arrêté : {chip}");
    assert!(!chip.contains(t.update), "harness arrêté, pas ancien : {chip}");
    mock.set_engine_switch(false);
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.engine_switch_protocol == Some(0)), "harness relu, trop ancien");
    // La session de la fixture n'existe pas dans le double : remise comme à l'ouverture.
    store.update(cx, |s, cx| {
        let task = serde_json::from_value(serde_json::json!({"taskId": "a", "repo": "/r", "engine": "claude", "account": "cli", "state": "idle"})).expect("session");
        s.tasks.insert("a".into(), task);
        cx.notify();
    });
    cx.run_until_parked();
    let (chip, _) = chip_and_failure(cx, window, t.language);
    assert!(chip.ends_with(t.update), "harness trop ancien : {chip}");
}

#[gpui_kit::test]
async fn harness_arrete_pas_de_mise_a_jour_demandee(cx: &mut TestAppContext) {
    harness_arrete_a_l_ecran(cx, LOST_EN).await;
}

#[gpui_kit::test]
async fn harness_arrete_pas_de_mise_a_jour_demandee_en_francais(cx: &mut TestAppContext) {
    harness_arrete_a_l_ecran(cx, LOST_FR).await;
}

// Point 3 (RC51B, défaut 3) : la liaison tombe pendant un tour. Le tour n'est pas dit « interrompu »
// (il a pu finir avant la coupure sans que la fin soit reçue) : son issue est inconnue, le journal
// relu à « Relancer » la dira.
async fn tour_pendant_la_coupure_a_l_ecran(cx: &mut TestAppContext, t: Lost) {
    let (_store, _mock, window) = lose_during_turn(cx, &t).await;
    let (_, failure) = chip_and_failure(cx, window, t.language);
    let failure = failure.expect("le tour en cours n'est plus montré en cours");
    assert!(!failure.contains(t.interrupted), "{failure}");
    assert_eq!(failure, t.lost);
}

#[gpui_kit::test]
async fn liaison_coupee_le_tour_n_est_pas_dit_interrompu(cx: &mut TestAppContext) {
    tour_pendant_la_coupure_a_l_ecran(cx, LOST_EN).await;
}

#[gpui_kit::test]
async fn liaison_coupee_le_tour_n_est_pas_dit_interrompu_en_francais(cx: &mut TestAppContext) {
    tour_pendant_la_coupure_a_l_ecran(cx, LOST_FR).await;
}

/// Le vrai fil, deux messages en attente. Les plus petites surfaces réservent aussi
/// de la hauteur pour le châssis et les onglets des fenêtres principale et détachée.
async fn relay_in_short_thread(cx: &mut TestAppContext, language: Language) {
    use gpui_kit::{ScrollDelta, point, size};
    use inser_ui::appearance::{FONT_SIZE_DEFAULT, FONT_SIZE_MAX};
    use inser_ui::tokens::Template;

    let (_, store, mock) = manual_fixture(cx).await;
    engine_modes(&store, cx, language, "codex", &[PermissionMode::Plan]).await;
    let (window, thread) = thread_window(cx);
    cx.run_until_parked();
    click(cx, window, language, "composer-relay-preview");
    // Annuler au clavier pendant le tour ne change ni le choix ni les messages.
    cx.simulate_window_resize(window, size(px(500.), px(380.)));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-body").focused(), Some(true));
        for _ in 0..5 {
            w.press("tab", cx);
            if w.find("relay-preview-cancel").focused() == Some(true) { break; }
        }
        assert_eq!(w.find("relay-preview-cancel").focused(), Some(true));
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview").is_none());
    })).unwrap();
    cx.run_until_parked();
    assert!(sent_to(&mock).is_empty());
    assert_eq!(queue_texts(&store, cx), (bc(), None, false));
    click(cx, window, language, "composer-relay-preview");
    end_of_turn(&store, cx, language);
    assert_eq!(blocked(cx, window, language), (Some(auto_unavailable(language).to_string()), Some(true)));
    for (template, font) in Template::ALL.into_iter().flat_map(|t| [(t, FONT_SIZE_DEFAULT), (t, FONT_SIZE_MAX)]) {
        cx.update(|cx| inser_ui::appearance::set(cx, |a| {
            a.template = template;
            a.font_size = font;
        }));
        for (width, height) in [(900., 900.), (720., 700.), (720., 600.), (720., 480.), (500., 420.), (400., 380.), (334., 330.)] {
            cx.simulate_window_resize(window, size(px(width), px(height)));
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| with_language(language, || {
                w.render_frame(cx);
                let body = w.find("relay-preview-body").bounds();
                let tray = w.find("relay-tray").bounds();
                assert!(tray.top() >= px(0.) && tray.size.height > px(0.) && tray.bottom() <= body.top());
                assert!(body.size.height >= px(30.), "{language:?} {template:?} {width}×{height}, {font} px : {body:?}");
                assert!(w.find("relay-preview-cancel").bounds().right() <= w.find("relay-preview-confirm").bounds().left());
                let mut bottom = body.bottom();
                for id in ["relay-preview-cancel", "relay-preview-confirm", "composer-field", "composer-mode"] {
                    let b = w.find(id).bounds();
                    assert!(b.top() >= bottom && b.bottom() <= px(height) && b.left() >= px(0.) && b.right() <= px(width)
                        && b.size.height > px(0.) && b.size.width > px(0.), "{language:?} {template:?} {width}×{height}, {font} px : {id} {b:?}");
                    if id != "relay-preview-cancel" {
                        bottom = b.bottom();
                    }
                }
                w.click("composer-mode", cx);
                assert!(w.try_find(("mode", 1usize)).is_some(), "le menu s'ouvre");
                w.press("escape", cx);
                w.render_frame(cx);
            })).unwrap();
        }
    }
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        w.click("composer-field", cx);
        w.input("Brouillon\nà garder", cx);
        w.render_frame(cx);
        let mode = w.find("composer-mode").bounds();
        let queue = w.find("queue-a").bounds();
        w.scroll("relay-tray", ScrollDelta::Pixels(point(px(0.), px(-600.))), cx);
        w.render_frame(cx);
        assert!(w.find("queue-a").bounds().top() < queue.top(), "le plateau défile");
        assert_eq!(w.find("composer-mode").bounds(), mode);
        let top = w.find("relay-preview-blocked").bounds().top();
        w.scroll("relay-preview-body", ScrollDelta::Pixels(point(px(0.), px(-1500.))), cx);
        w.render_frame(cx);
        let body = w.find("relay-preview-body").bounds();
        let reason = w.find("relay-preview-blocked").bounds();
        assert!(reason.top() < top && reason.bottom() <= body.bottom() + px(1.), "{reason:?} dans {body:?}");
        assert_eq!(w.find("composer-mode").bounds(), mode);
        w.click("relay-preview-confirm", cx);
        w.click("composer-mode", cx);
        w.press("enter", cx);
    })).unwrap();
    cx.run_until_parked();
    assert!(sent_to(&mock).is_empty());
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert!(w.try_find("relay-preview-stale").is_some());
        assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
        w.click("relay-preview-reread", cx);
        w.render_frame(cx);
        assert_ne!(w.find("relay-preview-confirm").disabled(), Some(true));
        assert_eq!(w.find("relay-preview-body").focused(), Some(true));
        let top = w.find("relay-preview-mode").bounds().top();
        w.press("pagedown", cx);
        w.render_frame(cx);
        assert!(w.find("relay-preview-mode").bounds().top() < top);
        let input = gpui_kit::Focusable::focus_handle(thread.read(cx).composer(), cx);
        for _ in 0..40 {
            w.press("tab", cx);
            w.render_frame(cx);
            if input.is_focused(w) { break; }
        }
        assert!(input.is_focused(w), "le compositeur est joignable au clavier");
        for target in ["composer-mode", "relay-preview-cancel", "relay-preview-confirm"] {
            for _ in 0..40 {
                w.press("tab", cx);
                w.render_frame(cx);
                if w.find(target).focused() == Some(true) { break; }
            }
            assert_eq!(w.find(target).focused(), Some(true), "clavier : {target}");
            if target == "composer-mode" {
                w.press("enter", cx);
                assert!(w.try_find(("mode", 1usize)).is_some());
                w.press("escape", cx);
            }
        }
        w.press("enter", cx);
    })).unwrap();
    cx.run_until_parked();
    assert_eq!(draft_text(cx), "Brouillon\nà garder");
    let text = with_language(language, || tr("Continue where you left off.", "Continue là où tu t’es arrêté."));
    assert_eq!(sent_to(&mock), [(text.to_string(), Some("codex".into()), Some("default".into()))]);
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
}

#[gpui_kit::test]
async fn uix_a02_relay_short_en(cx: &mut TestAppContext) {
    relay_in_short_thread(cx, Language::English).await;
}

#[gpui_kit::test]
async fn uix_a02_relay_short_fr(cx: &mut TestAppContext) {
    relay_in_short_thread(cx, Language::French).await;
}

/// Surface restante d'un volet de 300 points après l'en-tête et les filets.
async fn stacked_relay(cx: &mut TestAppContext, language: Language, template: inser_ui::tokens::Template) {
    use gpui_kit::{Focusable as _, ScrollDelta, point, size};
    use inser_ui::tokens::Template;

    let (_, store, mock) = manual_fixture(cx).await;
    engine_modes(&store, cx, language, "codex", &[PermissionMode::Plan]).await;
    cx.update(|cx| inser_ui::appearance::set(cx, |a| {
        a.template = template;
        a.font_size = 17;
    }));
    let (window, thread) = thread_window(cx);
    let room = size(px(706.), px(260.));
    let composer = thread.read_with(cx, |t, _| t.composer().clone());
    let visible = |w: &Window, id: &str| {
        let item = w.find(id.to_string());
        let b = item.bounds();
        let top = w.find("thread-timeline").bounds().bottom();
        assert!(item.visible() && b.top() >= top && b.bottom() <= room.height && b.size.height > px(0.),
            "{language:?} {template:?} {id} {b:?} hors de {top:?}..260");
    };
    cx.run_until_parked();
    const DRAFT: &str = "Déjà là\nà garder";
    cx.update_window(window, |_, w, cx| {
        w.click("composer-field", cx);
        w.input(DRAFT, cx);
    }).unwrap();
    cx.simulate_window_resize(window, room);
    composer.update(cx, |c, cx| {
        c.set_pane(Some(room), cx);
        c.set_gauge_in_header(template == Template::Studio, cx);
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        w.scroll("queue-fold", ScrollDelta::Pixels(point(px(0.), px(-600.))), cx);
        w.hover("composer-relay-preview", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview").is_none());
    })).unwrap();
    assert_eq!(draft_text(cx), DRAFT);
    assert_eq!(queue_texts(&store, cx), (bc(), None, false));
    assert!(sent_to(&mock).is_empty());
    click(cx, window, language, "composer-relay-preview");
    assert_eq!(queue_texts(&store, cx), (bc(), None, true));
    cx.update_window(window, |_, w, cx| with_language(language, || {
        w.render_frame(cx);
        assert!(w.try_find("composer-mode-notice").is_some());
        let body = w.find("relay-preview-body").bounds();
        assert!(body.size.height >= px(48.), "{language:?} {template:?} {body:?}");
        visible(w, "relay-preview-body");
        assert_eq!(w.find("relay-preview-body").focused(), Some(true));
        let reading = w.focused(cx).unwrap();
        let start = w.find("relay-preview-from").bounds();
        w.scroll("relay-preview-body", ScrollDelta::Pixels(point(px(0.), px(-40.))), cx);
        w.render_frame(cx);
        assert_eq!(w.find("relay-preview-body").bounds(), body, "seul le contenu défile");
        assert!(w.find("relay-preview-from").bounds().top() < start.top());
        for _ in 0..30 {
            w.press("pagedown", cx);
            if w.find("relay-preview-blocked").bounds().bottom() <= body.bottom() + px(1.) { break; }
        }
        let end = w.find("relay-preview-blocked").bounds();
        assert!(end.bottom() <= body.bottom() + px(1.) && end.bottom() > body.top(), "{end:?} dans {body:?}");
        w.press("tab", cx);
        w.render_frame(cx);
        let new_thread = w.find("relay-preview-new-thread");
        assert_eq!(new_thread.focused(), Some(true));
        assert!(new_thread.visible() && new_thread.bounds().top() >= body.top() && new_thread.bounds().bottom() <= body.bottom(),
            "commande au clavier après lecture : {:?} dans {body:?}", new_thread.bounds());
        w.press("shift-tab", cx);
        w.scroll("relay-preview-body", ScrollDelta::Pixels(point(px(0.), px(-1500.))), cx);
        w.render_frame(cx);
        visible(w, "relay-preview-confirm");
        w.hover("relay-preview-confirm", cx);
        assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
        // Sans clic, le focus reste dans l'aperçu alors que le formulaire défile.
        let to_mode = |w: &mut Window, cx: &mut App| {
            w.scroll("relay-preview-body", ScrollDelta::Pixels(point(px(0.), px(-600.))), cx);
            w.render_frame(cx);
            w.hover("composer-mode", cx);
            w.render_frame(cx);
            visible(w, "composer-mode");
            assert!(w.find("relay-preview-body").bounds().top() < body.top());
        };
        to_mode(w, cx);
        assert!(reading.is_focused(w));
        w.press("tab", cx);
        w.render_frame(cx);
        let target = w.find("relay-preview-new-thread");
        assert_eq!(target.focused(), Some(true));
        visible(w, "relay-preview-new-thread");
        let area = w.find("relay-preview-body").bounds();
        assert!(target.bounds().top() >= area.top() && target.bounds().bottom() <= area.bottom());
        w.scroll("relay-preview-body", ScrollDelta::Pixels(point(px(0.), px(-1500.))), cx);
        w.render_frame(cx);
        to_mode(w, cx);
        assert_eq!(w.find("relay-preview-new-thread").focused(), Some(true));
        w.press("shift-tab", cx);
        w.render_frame(cx);
        assert!(reading.is_focused(w));
        visible(w, "relay-preview-body");
        to_mode(w, cx);
        w.click("composer-mode", cx);
        assert!(w.try_find(("mode", 1usize)).is_some());
        w.press("escape", cx);
        for _ in 0..40 {
            w.press("tab", cx);
            if w.find("relay-preview-cancel").focused() == Some(true) { break; }
        }
        visible(w, "relay-preview-cancel");
        assert_eq!(w.find("relay-preview-cancel").focused(), Some(true));
        w.hover("relay-preview-cancel", cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("relay-preview").is_none());
        assert!(composer.focus_handle(cx).is_focused(w));
        visible(w, "composer-field");
    })).unwrap();
    cx.run_until_parked();
    assert_eq!(queue_texts(&store, cx), (bc(), None, false));
    assert_eq!(draft_text(cx), DRAFT);
    assert!(sent_to(&mock).is_empty());

    // L'utilisateur vide son brouillon, puis revient sur la file. Une troisième
    // ligne force le défilement intérieur, en plus de celui du plateau.
    cx.update_window(window, |_, w, cx| {
        for _ in DRAFT.chars() { w.press("backspace", cx); }
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(draft_text(cx), "");
    for count in [2, 3] {
        if count == 3 {
            store.update(cx, |s, cx| {
                assert!(s.queue_message("a", ComposedMessage { text: "A".into(), files: vec![], mode: Some(PermissionMode::Plan), choice: TurnChoice::default() }, cx));
                let id = s.queues["a"].items.last().unwrap().id.clone();
                s.move_queued("a", &id, cx);
                s.move_queued("a", &id, cx);
            });
            cx.run_until_parked();
        }
        click(cx, window, language, "composer-relay-preview");
        cx.update_window(window, |_, w, cx| with_language(language, || {
            let input = composer.focus_handle(cx);
            for _ in 0..40 {
                w.press("tab", cx);
                if input.is_focused(w) { break; }
            }
            assert!(input.is_focused(w));
            visible(w, "composer-field");
            let field = w.find("composer-field").bounds();
            let header = w.find("queue-fold").bounds();
            let check = |w: &Window, cx: &App, text: &str| {
                let queue = &store.read(cx).queues["a"];
                let id = &queue.items.iter().find(|m| m.text == text).unwrap().id;
                assert_eq!(composer.read(cx).queue_selected.read(cx).as_ref(), Some(id));
                let row = w.find(format!("queued-{id}")).bounds();
                for zone in ["queue-items", "relay-tray"] {
                    let b = w.find(zone).bounds();
                    assert!(row.top() >= b.top() && row.bottom() <= b.bottom(),
                        "{language:?} {template:?} {text} {row:?} hors de {zone} {b:?}");
                }
                visible(w, &format!("queued-{id}"));
                assert!(input.is_focused(w));
            };
            w.press("up", cx);
            w.render_frame(cx);
            check(w, cx, "C");
            if count == 2 {
                w.press("down", cx);
                w.render_frame(cx);
                assert_eq!(w.find("queue-fold").bounds(), header);
                assert_eq!(w.find("composer-field").bounds(), field);
                assert!(input.is_focused(w));
                for _ in 0..40 {
                    w.press("tab", cx);
                    if w.find("composer-mode").focused() == Some(true) { break; }
                }
                assert_eq!(w.find("composer-mode").focused(), Some(true));
                visible(w, "composer-mode");
                for _ in 0..40 {
                    w.press("tab", cx);
                    if w.find("relay-preview-cancel").focused() == Some(true) { break; }
                }
                visible(w, "relay-preview-cancel");
                w.click("relay-preview-cancel", cx);
                w.render_frame(cx);
                assert!(w.try_find("relay-preview").is_none());
            } else {
                for (key, text) in [("up", "B"), ("up", "A"), ("down", "B"), ("down", "C")] {
                    w.press(key, cx);
                    w.render_frame(cx);
                    check(w, cx, text);
                }
                w.press("right", cx);
                w.render_frame(cx);
                assert!(input.is_focused(w));
                visible(w, "composer-field");
            }
        })).unwrap();
        cx.run_until_parked();
        assert!(sent_to(&mock).is_empty());
    }
    assert_eq!(draft_text(cx), "C");
    assert_eq!(queue_texts(&store, cx), (vec!["A".into(), "B".into()], None, true));
}

#[gpui_kit::test]
async fn uix_a03_volets_en(cx: &mut TestAppContext) {
    stacked_relay(cx, Language::English, inser_ui::tokens::Template::Classic).await;
}

#[gpui_kit::test]
async fn uix_a03_volets_fr(cx: &mut TestAppContext) {
    stacked_relay(cx, Language::French, inser_ui::tokens::Template::Classic).await;
}

#[gpui_kit::test]
async fn uix_a03_volets_studio_en(cx: &mut TestAppContext) {
    stacked_relay(cx, Language::English, inser_ui::tokens::Template::Studio).await;
}

#[gpui_kit::test]
async fn uix_a03_volets_studio_fr(cx: &mut TestAppContext) {
    stacked_relay(cx, Language::French, inser_ui::tokens::Template::Studio).await;
}
