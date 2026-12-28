//! La reprise native côté store, contre un hôte scripté qui tient son propre registre : aucune
//! conversation réelle, aucun moteur.

use std::sync::Arc;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use inser_core::backend::imports::HistoryProvider;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::common::*;
use crate::compose::storage::{StoreName, local_store};
use crate::harness::mock::{MockHarness, Override};
use crate::harness::native_import::{CHECK_METHOD, NativeImportRefusal};
use crate::persist::imports::{HostResumeContract, NativeRefusal, NativeResume, ThreadEntry, native_resume};
use crate::store::*;

const ID: &str = "0198c0de-0000-7000-8000-00000000000a";
const PROJECT: &str = "C:/Projets/inser";
const LOST: &str = "orcharness did not respond to harness_start";

/// Ce que l'hôte retient, et ce qu'il doit répondre ensuite.
#[derive(Default)]
struct Host {
    adopted: Option<(String, Value)>,
    turns: usize,
    /// Réponses à perdre, une fois l'effet produit.
    lose: usize,
    refuse: Option<&'static str>,
}

fn thread(provider: HistoryProvider) -> ThreadEntry {
    ThreadEntry {
        key: "k".into(),
        provider,
        conversation_id: ID.into(),
        revision: "a".repeat(64),
        account: None,
        origin: Some(PROJECT.into()),
        destination: PROJECT.into(),
        title: "Le filtre".into(),
        messages: 2,
        skipped: 0,
        imported_at: 0,
        updated_at: 0,
        revisions: 1,
    }
}

fn over(mock: &MockHarness, method: &str, f: impl Fn(Value, &MockHarness) -> crate::harness::HarnessFuture<Value> + Send + Sync + 'static) {
    let f: Override = Arc::new(f);
    mock.set_override(method, Some(f));
}

async fn connect(cx: &mut TestAppContext, bash: bool, announced: bool) -> (Entity<AgentsStore>, MockHarness, Arc<Mutex<Host>>) {
    let store = fresh(cx);
    let mock = cx.update(crate::harness::harness_client).mock().cloned().unwrap();
    let host = Arc::new(Mutex::new(Host::default()));
    over(&mock, "harness_status", move |_, _| {
        let version = if bash { "orcharness-bash 0.1.5" } else { "orcharness 0.1.5" };
        let mut status = json!({"available": true, "rpcProtocol": 4, "version": version, "dataDir": "/profil"});
        if announced {
            status["nativeImportProtocol"] = json!(1);
            status["nativeImportProviders"] = json!([
                {"provider": "claude", "resumable": true},
                {"provider": "codex", "resumable": bash, "refused": if bash { Value::Null } else { json!({"code": "engine_unsupported", "reason": "r"}) }},
            ]);
        }
        Box::pin(async move { Ok(status) })
    });
    if bash {
        over(&mock, "harness_engines", |_, _| {
            let row = |id: &str, provider: &str| json!({"id": id, "name": id, "provider": provider, "logo": provider, "enabled": true});
            let rows = json!([row("claude-bash", "claude"), row("codex", "chatgpt")]);
            Box::pin(async move { Ok(rows) })
        });
    }
    over(&mock, CHECK_METHOD, |_, _| {
        Box::pin(async { Ok(json!({"status": "ready", "origin": PROJECT, "accountBinding": "b".repeat(64), "sourceBytes": 10})) })
    });
    let kept = host.clone();
    over(&mock, "harness_start", move |params, mock| {
        let refused = |code: &str, task: Option<&Value>| json!({"nativeImportRefused": {"code": code, "reason": "r", "taskId": task}});
        let mut host = kept.lock();
        if params["nativeImport"].is_null() {
            return mock.real_call("harness_start", params);
        }
        let answer = if let Some(code) = host.refuse {
            refused(code, None)
        } else {
            let key = params["idempotencyKey"].as_str().unwrap().to_owned();
            match &host.adopted {
                Some((held, view)) if *held == key => view.clone(),
                Some((_, view)) => refused("already_adopted", Some(&view["taskId"])),
                None => {
                    let view = json!({"taskId": params["taskId"], "repo": params["repo"], "engine": params["engine"], "account": null,
                        "instance": params["engine"], "state": "running", "error": null});
                    host.turns += 1;
                    host.adopted = Some((key, view.clone()));
                    view
                }
            }
        };
        let lost = host.lose > 0;
        host.lose = host.lose.saturating_sub(1);
        Box::pin(async move { if lost { Err(LOST.into()) } else { Ok(answer) } })
    });
    link(&store, cx).await;
    (store, mock, host)
}

async fn link(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(store, cx, |s, cx| s.connect(cx));
    settle(store, cx);
    t.await;
    settle(store, cx);
    act(store, cx, |s, _| {
        if !s.is_bash() {
            s.harness_methods.get_or_insert_default().insert(CHECK_METHOD.into());
        }
    });
}

async fn checked(store: &Entity<AgentsStore>, cx: &mut TestAppContext, provider: HistoryProvider) -> Result<HostResumeContract, String> {
    let check = act(store, cx, |s, cx| s.check_native_import(&thread(provider), None, cx));
    settle(store, cx);
    check.await
}

/// Le brouillon lié au fil, comme après « Reprendre la conversation ».
async fn drafted(store: &Entity<AgentsStore>, cx: &mut TestAppContext, provider: HistoryProvider) -> DraftSlot {
    let contract = checked(store, cx, provider).await.unwrap();
    let (slot, project) = act(store, cx, |s, cx| s.continue_import(&thread(provider), &contract, cx)).unwrap();
    assert_eq!(project, PROJECT);
    slot
}

async fn send(store: &Entity<AgentsStore>, cx: &mut TestAppContext, slot: DraftSlot, change: impl FnOnce(&mut NewTask)) -> (String, StartOutcome) {
    let (id, start) = act(store, cx, |s, cx| {
        let link = s.continuation(slot).cloned();
        let mut task = NewTask {
            repo: Some(PROJECT.into()),
            engine: match link.as_ref().map(|l| l.provider) {
                Some(HistoryProvider::Claude) if s.is_bash() => "claude-bash".into(),
                Some(provider) => provider.key().into(),
                None => "claude".into(),
            },
            placement: Some(Placement::Folder),
            mode: Some(PermissionMode::Auto),
            consigne: "Et ensuite ?".into(),
            continuation: link,
            ..Default::default()
        };
        change(&mut task);
        s.begin_draft_start(task, slot, None, cx)
    });
    settle(store, cx);
    let outcome = start.await;
    settle(store, cx);
    (id, outcome)
}

#[gpui_kit::test]
async fn l_accord_de_l_hote_ouvre_un_brouillon_dont_le_message_reprend_la_conversation(cx: &mut TestAppContext) {
    for (bash, provider) in [(false, HistoryProvider::Claude), (true, HistoryProvider::Claude), (true, HistoryProvider::Codex)] {
        let (store, mock, host) = connect(cx, bash, true).await;
        mock.clear_calls();
        let slot = drafted(&store, cx, provider).await;
        let asked = &mock.calls_to(CHECK_METHOD)[0];
        assert_eq!((&asked["repo"], &asked["nativeImport"]["externalId"]), (&json!(PROJECT), &json!(ID)));
        assert!(asked["nativeImport"].get("accountBinding").is_none());
        assert!(mock.calls_to("harness_start").is_empty(), "vérifier et ouvrir le brouillon n’envoie rien");

        let (id, outcome) = send(&store, cx, slot, |_| {}).await;
        assert!(matches!(outcome, StartOutcome::Admitted { task, current: true } if task == id));
        let starts = mock.calls_to("harness_start");
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["nativeImport"], json!({
            "provider": provider.key(), "externalId": ID, "revision": "a".repeat(64), "accountBinding": "b".repeat(64)
        }));
        assert_eq!(starts[0]["idempotencyKey"], json!(format!("native-import:{id}")));
        assert!(starts[0].get("workers").is_none() && starts[0].get("goal").is_none());
        assert_eq!(host.lock().turns, 1);
        assert!(!read(&store, cx, |s| s.has_continuation(slot)), "le brouillon est libéré");
    }
}

#[gpui_kit::test]
async fn sans_annonce_aucun_champ_nouveau_ne_part(cx: &mut TestAppContext) {
    let (store, mock, _) = connect(cx, false, false).await;
    mock.clear_calls();
    assert_eq!(read(&store, cx, |s| s.native_import_offer(HistoryProvider::Claude)), Err(NativeRefusal::NoHostContract));
    assert!(checked(&store, cx, HistoryProvider::Claude).await.is_err());
    let forged = HostResumeContract::ready(HistoryProvider::Claude, "b".repeat(64));
    assert!(act(&store, cx, |s, cx| s.continue_import(&thread(HistoryProvider::Claude), &forged, cx)).is_err());
    assert!(mock.calls_to(CHECK_METHOD).is_empty());

    // L'hôte perd son annonce entre l'accord et l'envoi : rien ne part, le lien reste.
    let (store, mock, _) = connect(cx, false, true).await;
    let slot = drafted(&store, cx, HistoryProvider::Claude).await;
    act(&store, cx, |s, _| s.session_protocols.native_import_protocol = None);
    let (_, outcome) = send(&store, cx, slot, |_| {}).await;
    assert!(matches!(outcome, StartOutcome::Refused));
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(read(&store, cx, |s| s.has_continuation(slot)));
}

#[gpui_kit::test]
async fn un_fournisseur_refuse_par_l_hote_garde_l_archive_et_son_motif(cx: &mut TestAppContext) {
    let (store, mock, _) = connect(cx, false, true).await;
    mock.clear_calls();
    let contract = checked(&store, cx, HistoryProvider::Codex).await.unwrap();
    let entry = thread(HistoryProvider::Codex);
    let refusal = NativeRefusal::Host(NativeImportRefusal::EngineUnsupported);
    assert_eq!(native_resume(&entry, Some(&contract)), NativeResume::Unavailable(refusal));
    assert!(act(&store, cx, |s, cx| s.continue_import(&entry, &contract, cx)).is_err());
    assert!(mock.calls_to(CHECK_METHOD).is_empty(), "le refus est annoncé : rien à demander");
}

#[gpui_kit::test]
async fn un_refus_garde_le_brouillon_lie_et_ne_demarre_rien_a_la_place(cx: &mut TestAppContext) {
    let (store, mock, host) = connect(cx, false, true).await;
    let slot = drafted(&store, cx, HistoryProvider::Claude).await;
    for (code, words) in [
        ("other_account", "another account"),
        ("other_project", "another project"),
        ("source_changed", "changed since the import"),
        ("not_found", "no longer in the CLI history"),
        ("engine_unsupported", "can’t continue"),
    ] {
        host.lock().refuse = Some(code);
        mock.clear_calls();
        let (id, outcome) = send(&store, cx, slot, |_| {}).await;
        assert!(matches!(outcome, StartOutcome::Refused), "{code}");
        assert_eq!(mock.calls_to("harness_start").len(), 1, "aucun second départ sans la conversation");
        let error = last_error(cx).unwrap();
        assert!(error.contains(words) && error.contains("Your draft is kept"), "{error}");
        assert!(read(&store, cx, |s| s.has_continuation(slot) && !s.tasks.contains_key(&id)));
    }
    assert_eq!(host.lock().turns, 0);
}

#[gpui_kit::test]
async fn une_reponse_perdue_se_redemande_sous_la_meme_cle_sans_second_tour(cx: &mut TestAppContext) {
    let (store, mock, host) = connect(cx, false, true).await;
    let slot = drafted(&store, cx, HistoryProvider::Claude).await;
    host.lock().lose = 1;
    let (_, outcome) = send(&store, cx, slot, |_| {}).await;
    assert!(matches!(outcome, StartOutcome::Admitted { current: true, .. }));
    let starts = mock.calls_to("harness_start");
    assert_eq!((starts.len(), starts[0] == starts[1], host.lock().turns), (2, true, 1));
}

#[gpui_kit::test]
async fn deux_reponses_perdues_gardent_le_lien_puis_nomment_la_session(cx: &mut TestAppContext) {
    let (store, _, host) = connect(cx, false, true).await;
    let slot = drafted(&store, cx, HistoryProvider::Claude).await;
    host.lock().lose = 2;
    let (first, outcome) = send(&store, cx, slot, |_| {}).await;
    assert!(matches!(outcome, StartOutcome::Uncertain { .. }));
    assert!(read(&store, cx, |s| s.has_continuation(slot)));
    // Le renvoi porte une autre clé : l'hôte rend la session qui a déjà pris la conversation.
    let (_, outcome) = send(&store, cx, slot, |_| {}).await;
    assert!(matches!(outcome, StartOutcome::Refused));
    let error = last_error(cx).unwrap();
    assert!(error.contains("already continues this conversation"), "{error}");
    let held = host.lock().adopted.as_ref().unwrap().1["taskId"].clone();
    assert_eq!((held, host.lock().turns), (json!(first), 1));
}

#[gpui_kit::test]
async fn le_lien_survit_a_une_relance_et_s_annule(cx: &mut TestAppContext) {
    let (store, _, _) = connect(cx, false, true).await;
    let slot = drafted(&store, cx, HistoryProvider::Claude).await;
    let before = read(&store, cx, |s| s.continuation(slot).cloned());
    // Le même fil redemandé retrouve son brouillon.
    assert_eq!(drafted(&store, cx, HistoryProvider::Claude).await, slot);

    let again = cx.update(|cx| {
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    link(&again, cx).await;
    assert_eq!(read(&again, cx, |s| s.continuation(slot).cloned()), before);
    act(&again, cx, |s, cx| s.cancel_continuation(slot, cx)).unwrap();
    assert!(cx.update(|cx| local_store(cx).read(StoreName::Continuations).unwrap().entries.is_empty()));
}

#[gpui_kit::test]
async fn un_brouillon_lie_ne_part_que_dans_sa_conversation(cx: &mut TestAppContext) {
    let (store, mock, host) = connect(cx, false, true).await;
    let slot = drafted(&store, cx, HistoryProvider::Claude).await;
    mock.clear_calls();
    let changes: [fn(&mut NewTask); 4] = [
        |task| task.continuation = None,
        |task| task.engine = "codex".into(),
        |task| task.repo = Some("C:/Projets/autre".into()),
        |task| task.external = true,
    ];
    for change in changes {
        assert!(matches!(send(&store, cx, slot, change).await.1, StartOutcome::Refused));
    }
    assert!(mock.calls_to("harness_start").is_empty());
    // Une nouvelle session ordinaire ne prend jamais ce volet.
    assert_ne!(act(&store, cx, |s, cx| s.free_draft(cx)), Some(slot));
    assert!(read(&store, cx, |s| s.reserved_draft_slots()).contains(&slot));
    assert_eq!(host.lock().turns, 0);
}

#[gpui_kit::test]
async fn un_lien_illisible_bloque_l_envoi_jusqu_a_son_annulation(cx: &mut TestAppContext) {
    let (store, mock, _) = connect(cx, false, true).await;
    let slot = DraftSlot::Second;
    cx.update(|cx| local_store(cx).put(StoreName::Continuations, slot.key(), &json!({"provider": "claude"}))).unwrap();
    act(&store, cx, |s, cx| {
        s.continuations = Default::default();
        s.load_continuations(cx);
    });
    assert!(read(&store, cx, |s| s.has_continuation(slot) && s.continuation(slot).is_none()));
    assert!(matches!(send(&store, cx, slot, |_| {}).await.1, StartOutcome::Refused));
    assert!(mock.calls_to("harness_start").is_empty());
    act(&store, cx, |s, cx| s.cancel_continuation(slot, cx)).unwrap();
    assert!(matches!(send(&store, cx, slot, |_| {}).await.1, StartOutcome::Admitted { .. }));
}
