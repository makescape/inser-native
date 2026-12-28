//! Validation des reçus avant tout effet sur le brouillon.

use super::*;

#[gpui_kit::test]
fn dev_ins_193_rendre_la_citation_et_sa_consigne_sans_convertir_le_texte_libre(cx: &mut gpui_kit::TestAppContext) {
    use crate::compose::excerpts::{ExcerptSet, Piece, compose_checked, digest};
    use crate::compose::references::{MessageSnapshot, quote, quote_instruction, reference_block};
    use crate::compose::references::sent::{Receipt, quote_key_digest};
    use crate::compose::storage::{LocalStore, set_local_store};
    use crate::persist::{Storage, set_storage};
    use crate::store::TaskLog;
    use gpui_kit::AppContext as _;
    use serde_json::json;

    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, cx| {
            let id = "desk-cerise";
            let status: HarnessStatus = serde_json::from_value(json!({
                "version":"orcharness-bash dev", "rpcProtocol":4, "available":true,
                "dataDir":"profil-synthetique", "composerProtocol":1, "idempotencyProtocol":1
            })).unwrap();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.bash = true;
            s.rpc_protocol = Some(4);
            s.learn_steering_profile(Some(&status));
            s.learn_quote_link(Some(&status));
            s.tasks.insert(id.into(), serde_json::from_value(json!({
                "taskId":id, "repo":"/exemple", "engine":"claude-bash", "state":"idle"
            })).unwrap());
            let profile = s.draft_profile();
            let source = MessageSnapshot {
                task: id.into(), seq: 3, project: Some("/exemple".into()), place: "exemple".into(),
                origin: "/exemple".into(), title: "Test".into(), author: "assistant".into(),
                text: "CERISE et CERISE".into(), archived: false,
            };
            let mut reference = quote(&source, Some(10..16), &profile, Some("/exemple"), false).unwrap();
            reference.id = "r1".into();
            let instruction = "PAPAYE\n\n```\nÉté";
            reference.set_instruction(&quote_instruction(instruction).unwrap()).unwrap();
            let free = format!("Texte libre\n\n{}", reference_block(&reference));
            let mut set = ExcerptSet::new(&profile, id);
            set.pieces.push(Piece::Reference(reference));
            let body = compose_checked(&free, &set.pieces, |_| Ok(())).unwrap();
            let row = |seq, turn, role, text: &str| Entry {
                v: 1, seq, ts_ms: seq, turn: Some(turn), role, message: None,
                content: vec![Block::text(text)], origin: None,
            };
            let entries = vec![row(3, 2, Role::Assistant, &source.text), row(4, 4, Role::User, &body)];
            let key = quote_key_digest(true, "envoi");
            let scope = format!("inser.agents.quotes.1.{}", digest(&format!("{profile}\0{id}")));
            let receipt = Receipt::record(&scope, key.clone(), &body, &set, |_| &entries).unwrap();
            storage(cx).set_private_durable(&scope, &[receipt]).unwrap();
            let start: JournalEvent = serde_json::from_value(json!({
                "taskId":id, "seq":42, "turn":4, "tsMs":421, "kind":"turn.started",
                "payload":{"consigne":body, "idempotencyKeyDigest":key}
            })).unwrap();
            s.read_bash_quotes(id, &entries, &[start], cx);
            assert!(s.sent_quotes(id).unwrap().entry(&entries[1]).is_some());
            s.logs.insert(id.into(), TaskLog { loaded: true, entries, delta: None });
            let drafts = DraftsStore::global(cx);
            drafts.update(cx, |d, cx| d.set_draft(id, Draft::text("ORCHIDÉE"), cx));
            let mut step = Step::new(id, StepCall::Undo { turn: 4, target: 4, files: TurnFiles::Keep, guides: vec![] }, Some(4));
            step.piece_token = s.rewind_piece_token(id, 4, &step.key);
            let token = step.piece_token.as_deref().unwrap();
            assert!(s.returned_cards(id, 3, &step.key, token, &body, cx).is_none());
            assert!(s.returned_cards(id, 4, "autre", token, &body, cx).is_none());
            assert!(s.returned_cards(id, 4, &step.key, token, &free, cx).is_none());
            let summary = s.preview_cards(id, 4, &body).unwrap().summary(&body);
            assert!(summary.starts_with(&free));
            assert_eq!(summary.matches("Quote from thread").count(), 1);
            assert!(summary.ends_with(instruction));
            let saved = json!([step]);
            assert!(!saved.to_string().contains("PAPAYE"));
            let step = read_steps(&saved).pop().unwrap();
            s.logs.get_mut(id).unwrap().entries.pop();
            s.rt.sent_quotes.clear();
            let undone = TurnHistoryReceipt { prompt: body, ..turn4() };
            assert!(s.undone(&step, vec![undone.clone()], None, vec![], cx));
            assert!(s.undone(&step, vec![undone.clone()], None, vec![], cx));
            let d = drafts.read(cx);
            assert_eq!(d.draft(id).text, format!("{free}\n\nORCHIDÉE"));
            let references = d.excerpt_set(id).unwrap().references().collect::<Vec<_>>();
            assert_eq!(references.len(), 1);
            assert_eq!(references[0].range, Some((10, 16)));
            assert_eq!(references[0].instruction(), instruction);
            drafts.update(cx, |d, cx| {
                d.reset(cx);
                d.load(cx);
            });
            let saved = drafts.read(cx).returned_message(id).unwrap();
            assert!(returned_prefix(saved, "Autre message").is_none());
            let prefix = returned_prefix(saved, &undone.prompt).unwrap();
            assert_eq!(prefix, free);
            assert!(take_message(id, &prefix, &[], cx));
            assert_eq!(drafts.read(cx).draft(id).text, "ORCHIDÉE");
            assert!(drafts.read(cx).excerpt_set(id).unwrap().pieces.is_empty());
            let unproven = Step::new(id, step.call.clone(), Some(4));
            assert!(s.undone(&unproven, vec![undone.clone()], None, vec![], cx));
            assert!(s.rewind_mut(id).review_text());
            assert_eq!(drafts.read(cx).draft(id).text, format!("{}\n\nORCHIDÉE", undone.prompt));
            assert!(drafts.read(cx).excerpt_set(id).unwrap().pieces.is_empty());
        });
    });
}

#[gpui_kit::test]
fn dev_ins_193_retablir_ne_retire_que_les_cartes_intactes_meme_apres_relance(cx: &mut gpui_kit::TestAppContext) {
    use crate::compose::attachments::draft_file;
    use crate::compose::excerpts::{DraftScope, ExcerptSet, Piece, compose_checked, digest};
    use crate::compose::notes::{NoteSide, ReviewNote, shown::Compared};
    use crate::compose::storage::{LocalStore, StoreName, set_local_store};

    cx.update(|cx| {
        let disk = LocalStore::memory();
        set_local_store(cx, disk.clone());
        let drafts = DraftsStore::global(cx);
        let note = |id: &str, comment: &str| Piece::Note(ReviewNote {
            checkout: None,
            id: id.into(), note_format: 2, repo: "/dossier".into(), path: "f.txt".into(),
            old_path: None, old_path_unknown: false, side: NoteSide::After, first_line: 3, last_line: 3, base: String::new(),
            head: String::new(), excerpt: "exemple".into(), masked: 0, digest: digest("exemple"),
            comment: comment.into(), detached: false, compared: Some(Compared::Turn { turn: 2 }), unchanged: false,
        });
        for id in ["vide", "occupé", "retouché", "erreur"] {
            let scope = DraftScope { task: id.into(), profile: "kernel".into() };
            let mut original = ExcerptSet::new("kernel", id);
            let mut before = Draft::default();
            if id != "vide" {
                original.pieces.push(note("avant", "Ma remarque"));
                disk.put(StoreName::Drafts, &format!("{id}#extraits"), &original.to_value()).unwrap();
                before = Draft { text: "Ma suite".into(), files: vec![draft_file("avant.txt", b"avant")] };
            }
            drafts.update(cx, |d, cx| {
                d.reset(cx);
                d.load(cx);
                d.set_draft(id, before.clone(), cx);
                assert!(d.flush(id, cx));
            });
            let free = if id == "vide" { "" } else { "Texte rendu" };
            let pieces = vec![note("a", "Revoir\n\ncette ligne"), note("b", "Encore")];
            let prompt = compose_checked(free, &pieces, |_| Ok(())).unwrap();
            let put = |cx: &mut App| {
                let returned = ReturnedMessage {
                    profile: scope.profile.clone(), turn: 3, operation: format!("op-{id}"), inserted: false,
                    prefix_len: 0, guides: vec![], added: false, files: vec![], cards: None,
                };
                let cards = Restored { text_len: free.len(), pieces: pieces.clone() };
                put_with_cards(id, &prompt, returned, Some(cards), &mut Attachments::None, cx)
            };
            if id == "erreur" {
                disk.set_failing_put(StoreName::Drafts, id, Some("interrompu"));
                assert!(!put(cx).saved);
                disk.set_failing_put(StoreName::Drafts, id, None);
                drafts.update(cx, |d, cx| { d.reset(cx); d.load(cx); });
            }
            assert!(put(cx).saved);
            drafts.update(cx, |d, cx| {
                d.reset(cx);
                d.load(cx);
                assert_eq!(d.excerpt_set(id).unwrap().pieces.len(), original.pieces.len() + 2);
                let (version, to_read) = d.shown_notes(id).unwrap();
                assert_eq!(to_read.len(), original.pieces.len() + 2);
                if id == "occupé" {
                    let unavailable = to_read.iter().map(|n| (n.id.clone(), Err("Relevé absent".into()))).collect();
                    let rejected = d.apply_reading(&scope, version, unavailable, cx).unwrap_err();
                    assert!(rejected.message().contains("Relevé absent"));
                    assert!(d.outgoing(id, &scope.profile, "vérification", cx).is_err());
                    assert!(d.shown_notes(id).is_some());
                }
                if id == "retouché" {
                    let first = d.excerpt_set(id).unwrap().pieces[0].id().unwrap().to_owned();
                    d.edit_note(&scope, d.excerpts_version(id), &first, "Modifié", cx).unwrap();
                    d.edit_note(&scope, d.excerpts_version(id), &first, "Revoir\n\ncette ligne", cx).unwrap();
                    d.reset(cx);
                    d.load(cx);
                }
            });
            let saved = drafts.read(cx).returned_message(id).unwrap();
            let prefix = returned_prefix(saved, &prompt).unwrap_or_default();
            assert_eq!(prefix, free);
            assert!(take_message(id, &prefix, &[], cx));
            drafts.update(cx, |d, cx| { d.reset(cx); d.load(cx); });
            let d = drafts.read(cx);
            assert_eq!(d.draft(id), before);
            let notes = d.excerpt_set(id).into_iter().flat_map(ExcerptSet::notes).map(|n| n.comment.as_str()).collect::<Vec<_>>();
            match id {
                "vide" => assert!(notes.is_empty()),
                "retouché" => assert_eq!(notes, ["Revoir\n\ncette ligne", "Ma remarque"]),
                _ => assert_eq!(notes, ["Ma remarque"]),
            }
        }
    });
}

#[test]
fn dev_ins_236_la_variante_garde_le_numero_du_message_apres_la_reponse_et_la_coupure() {
    use crate::compose::excerpts::digest;
    use serde_json::json;

    let call: StepCall = serde_json::from_value(json!({
        "kind":"shared","forkId":"desk-child","anchor":8,"top":11,
        "scope":{"created":20,"createdMs":33,"identity":"4-8-12",
                 "repo":digest("/dossier/prive"),"account":digest("cli")},
        "responseDigest":digest("Huit"),
        "edit":{"turn":10,"seq":88,"digest":digest("Dix")},
    })).unwrap();
    let step = Step::new("desk-source", call, Some(3));
    let saved = json!([step]);
    assert_eq!(step.original_turn(), Some(10), "le tour 9 a été annulé");
    assert_eq!(saved[0]["call"]["edit"]["seq"], 88);
    assert_eq!(read_steps(&saved), std::slice::from_ref(&step));
    assert!(!saved.to_string().contains("Dix"));
}

#[test]
fn dev_ins_189_bash_la_relecture_lie_le_dossier_la_creation_et_la_reponse_sans_garder_le_texte() {
    use crate::compose::excerpts::digest;
    use serde_json::json;

    let turn = "Texte privé à ne pas conserver";
    let repo = "/dossier/prive";
    let account = "identifiant-local";
    let call: StepCall = serde_json::from_value(json!({
        "kind":"shared","forkId":"desk-child","anchor":2,"top":4,
        "scope":{"created":20,"createdMs":33,"identity":"4-8-12",
                 "repo":digest(repo),"account":digest(account)},
        "responseDigest":digest(turn),
    })).unwrap();
    let step = Step::new("desk-source", call, Some(3));
    let saved = json!([step]);
    for private in [turn, repo, account] {
        assert!(!saved.to_string().contains(private));
    }
    assert_eq!(read_steps(&saved), std::slice::from_ref(&step));
    assert_eq!(step.original_turn(), None);
    let receipt = json!({
        "taskId":"desk-child", "source":"desk-source", "anchorTurn":2, "sourceRevision":3,
        "sourceCreated":20, "sourceCreatedMs":33, "sourceTop":4, "created":29, "createdMs":132,
        "engine":"claude-bash", "account":account, "repo":repo, "conversationHistoryRevision":0,
        "files":"shared", "conversation":"recap",
    });
    let accepts = |json: Value| serde_json::from_value(json).is_ok_and(|r| step.accepts(&Answer::Shared(r)));
    assert!(accepts(receipt.clone()));
    for (field, foreign) in [
        ("taskId", json!("desk-source")), ("source", json!("desk-other")),
        ("anchorTurn", json!(1)), ("sourceRevision", json!(4)), ("sourceTop", json!(6)),
        ("sourceCreated", json!(21)), ("sourceCreatedMs", json!(32)), ("created", json!(20)),
        ("createdMs", json!(0)), ("engine", json!("codex")), ("repo", json!("/other")),
        ("account", json!("other")), ("conversationHistoryRevision", json!(1)),
        ("conversation", json!("native")), ("files", json!("keep")), ("files", Value::Null),
    ] {
        let mut wrong = receipt.clone();
        wrong[field] = foreign;
        assert!(!accepts(wrong), "{field}");
    }
    assert!(!step.accepts(&Answer::Edited(turn4())));
}

#[test]
fn dev_ins_189_bash_n_annonce_que_la_reponse_finale_visible_d_une_session_eligible() {
    use crate::store::{TaskLog, TaskMeta};
    use serde_json::json;

    let mut store = AgentsStore::empty();
    let id = "desk-source";
    store.bash = true;
    store.connected = true;
    store.link = HarnessLink::Ready;
    store.rpc_protocol = Some(4);
    let status: HarnessStatus = serde_json::from_value(json!({
        "rpcProtocol":4, "version":"orcharness-bash dev", "available":true,
        "conversationHistoryProtocol":1,
        "conversationHistoryEngines":[{"engine":"claude-bash","conversation":"recap"}],
        "verifiedSessionFolderProtocol":1, "conversationForkProtocol":1
    })).unwrap();
    store.session_protocols = SessionProtocols::from_status(&status);
    store.tasks.insert(id.into(), TaskView {
        task_id: id.into(), engine: "claude-bash".into(), instance: "claude-bash".into(),
        repo: "/dossier/local".into(), state: TaskState::Closed, account: None,
        isolation: Some(Isolation::Bash), error: None,
    });
    let entry = |seq, role, content| Entry {
        v: 1, seq, ts_ms: 10, turn: Some(4), role, message: None, content: vec![content], origin: None,
    };
    let log = TaskLog {
        entries: vec![
            entry(1, Role::User, Block::text("Message.")),
            entry(2, Role::Assistant, Block::text("Réponse.")),
        ], loaded: true, delta: None,
    };
    store.logs.insert(id.into(), log.clone());
    let answer = |store: &AgentsStore| store.response_in(id, "2:0", 10, "Réponse.").map(|(turn, _)| turn);
    assert_eq!(answer(&store), None);
    store.declare_conversation_revision(id, 0);
    assert_eq!(answer(&store), Some(4));
    assert!(!store.branch_offered(), "le message utilisateur ne doit pas proposer une copie");
    for missing in [None, Some(0), Some(2)] {
        store.session_protocols.conversation_fork_protocol = missing;
        assert_eq!(answer(&store), None);
        assert!(store.rewind_offered_for(id));
    }
    store.session_protocols.conversation_fork_protocol = Some(1);
    store.session_protocols.verified_session_folder_protocol = None;
    assert_eq!(answer(&store), None);
    store.session_protocols.verified_session_folder_protocol = Some(1);
    store.meta.insert(id.into(), TaskMeta { placement: Some(Placement::Worktree), ..Default::default() });
    assert_eq!(answer(&store), None);
    store.meta.clear();
    for reason in ["turn.interrupted", "turn.failed", "conversation.forked"] {
        let mut end = entry(3, Role::System, Block::Notice { kind: reason.into(), text: "1".into() });
        if reason == "conversation.forked" {
            end.turn = Some(0);
        }
        let mut changed = log.clone();
        changed.entries.push(end);
        store.logs.insert(id.into(), changed);
        assert_eq!(answer(&store), None);
    }
    store.logs.insert(id.into(), log);
    store.rpc_protocol = Some(3);
    assert_eq!(answer(&store), None);
    store.rpc_protocol = Some(4);
    assert_eq!(answer(&store), Some(4));
    store.connected = false;
    assert_eq!(answer(&store), None);
}

#[gpui_kit::test]
async fn dev_ins_189_bash_relecture_exclusive_et_controle_du_dossier_de_la_nouvelle_conversation(_cx: &mut gpui_kit::TestAppContext) {
    use crate::compose::excerpts::digest;
    use crate::harness::mock::{MockHarness, MockOptions};
    use serde_json::json;
    use std::sync::Arc;

    let mock = MockHarness::new(MockOptions::instant());
    let client = HarnessClient::new(mock.clone());
    let call: StepCall = serde_json::from_value(json!({
        "kind":"shared","forkId":"desk-child","anchor":2,"top":4,
        "scope":{"created":20,"createdMs":33,"identity":"4-8-12",
                 "repo":digest("/test/source"),"account":digest("cli")},
        "responseDigest":digest("Réponse exacte."),
    })).unwrap();
    let step = Step::new("desk-source", call, Some(3));
    mock.set_override(CONVERSATION_FORK_RECEIPT_METHOD, Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({
            "status":"done","taskId":"desk-child", "source":"desk-source", "anchorTurn":2, "sourceRevision":3,
            "sourceCreated":20, "sourceCreatedMs":33, "sourceTop":4, "created":29, "createdMs":132,
            "engine":"claude-bash", "account":"cli", "repo":"/test/source", "conversationHistoryRevision":0,
            "files":"shared", "conversation":"recap",
        }))
    }))));
    for identity in ["voisin", "4-8-12"] {
        mock.set_override("harness_session_folder", Some(Arc::new(move |_, _| Box::pin(async move {
            Ok(json!({"taskId":"desk-child","created":29,"createdMs":132,"origin":"/test/source",
                      "folder":"/test/source","identity":identity}))
        }))));
        let answer = step.read(&client).await;
        if identity == "voisin" {
            assert!(answer.is_err());
        } else {
            assert!(matches!(answer, Ok(Kept::Known(Answer::Shared(_)))));
        }
    }
    for status in ["retired", "none"] {
        mock.set_override(CONVERSATION_FORK_RECEIPT_METHOD, Some(Arc::new(move |_, _| Box::pin(async move {
            Ok(json!({"status":status}))
        }))));
        assert!(matches!(step.read(&client).await, Ok(Kept::Nothing)));
    }
    assert!(mock.calls_to(FORK_CONVERSATION_METHOD).is_empty());
    assert!(mock.calls_to(FORK_METHOD).is_empty());
    assert_eq!(mock.calls_to("harness_session_folder").len(), 2);
    for params in mock.calls_to(CONVERSATION_FORK_RECEIPT_METHOD) {
        assert_eq!(params, json!({"taskId":"desk-source","forkId":"desk-child","idempotencyKey":step.key}));
    }
    mock.set_override(FORK_CONVERSATION_METHOD, Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"status":"refused","code":"top_changed","reason":"changed","top":6}))
    }))));
    assert!(matches!(step.send(&client, false).await, Ok(Answer::Refused(_))));
    assert_eq!(mock.calls_to(FORK_CONVERSATION_METHOD), [json!({
        "taskId":"desk-source","forkId":"desk-child","anchorTurn":2,"expectedTurn":4,
        "expectedRevision":3,"files":"shared","idempotencyKey":step.key,
        "expectedCreated":20,"expectedCreatedMs":33,"expectedFolderIdentity":"4-8-12",
        "responseDigest":digest("Réponse exacte."),
    })]);
}

#[gpui_kit::test]
fn dev_ins_189_bash_la_reprise_ne_recopie_pas_les_droits_et_necrase_pas_la_suite(cx: &mut gpui_kit::TestAppContext) {
    use crate::compose::storage::{LocalStore, set_local_store};
    use crate::persist::{Storage, set_storage};
    use crate::store::{TaskLog, TaskMeta};
    use gpui_kit::AppContext as _;
    use serde_json::json;

    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, cx| {
            let source = "desk-source";
            let child = "desk-child";
            let account = "cli";
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.bash = true;
            s.rpc_protocol = Some(4);
            s.session_protocols = serde_json::from_value(json!({
                "conversationHistoryProtocol":1,
                "conversationHistoryEngines":[{"engine":"claude-bash","conversation":"recap"}],
                "verifiedSessionFolderProtocol":1, "conversationForkProtocol":1
            })).unwrap();
            s.tasks.insert(source.into(), TaskView {
                task_id: source.into(), engine: "claude-bash".into(), instance: "claude-bash".into(),
                repo: "/test/source".into(), state: TaskState::Closed, account: Some(account.into()),
                isolation: Some(Isolation::Bash), error: None,
            });
            s.meta.insert(source.into(), TaskMeta {
                mode: Some(PermissionMode::Full), fast: Some("fast".into()), ..TaskMeta::default()
            });
            s.panes = vec![source.into()];
            s.logs.insert(child.into(), TaskLog { loaded: true, ..Default::default() });
            let r: ConversationForkReceipt = serde_json::from_value(json!({
                "taskId":child, "source":source, "anchorTurn":2, "sourceRevision":3,
                "sourceCreated":20, "sourceCreatedMs":33, "sourceTop":4, "created":29, "createdMs":132,
                "engine":"claude-bash", "account":account, "repo":"/test/source", "conversationHistoryRevision":0,
                "files":"shared", "conversation":"recap",
            })).unwrap();
            let drafts = DraftsStore::global(cx);
            drafts.update(cx, |d, cx| d.set_draft(source, Draft::text("Message source"), cx));
            s.adopt_shared(r.clone(), false, cx);
            assert_eq!(s.panes, [source]);
            assert_eq!(s.conversation_revision(child), Some(0));
            assert_eq!(s.meta[child].mode, Some(PermissionMode::Plan));
            assert_eq!(s.meta[child].fast, None);
            assert!(drafts.read(cx).draft(child).text.is_empty());
            assert_eq!(s.tasks[child].state, TaskState::Closed);
            s.declare_conversation_revision(child, 4);
            s.meta.get_mut(child).unwrap().mode = Some(PermissionMode::Auto);
            s.catalog = crate::catalog::set_title(&s.catalog, child, Some("Mon titre"));
            drafts.update(cx, |d, cx| d.set_draft(child, Draft::text("Message enfant"), cx));
            s.adopt_shared(r, false, cx);
            assert_eq!(s.tasks.len(), 2);
            assert_eq!(s.conversation_revision(child), Some(4));
            assert_eq!(s.meta[child].mode, Some(PermissionMode::Auto));
            assert_eq!(s.title_of(child), "Mon titre");
            assert_eq!(drafts.read(cx).draft(child).text, "Message enfant");
            assert_eq!(drafts.read(cx).draft(source).text, "Message source");
        });
    });
}

fn turn4() -> TurnHistoryReceipt {
    TurnHistoryReceipt {
        revision: Some(5),
        action: TurnHistoryAction::Undo,
        turn: 4,
        prompt: "Quatre.".into(),
        turns: vec![1, 3],
        files: TurnFilesEffect::Kept,
        changed_files: vec![],
        not_restored: None,
    }
}

#[test]
fn la_relecture_retrouve_le_meme_protocole_et_la_meme_revision() {
    let call = StepCall::Undo { turn: 4, files: TurnFiles::Keep, target: 3, guides: vec![] };
    let step = Step::new("desk-session", call.clone(), Some(4));
    let json = serde_json::to_value(&step).unwrap();
    assert_eq!(json["revision"], 4);
    assert_eq!(read_steps(&Value::Array(vec![json])), std::slice::from_ref(&step));
    assert!(step.accepts(&Answer::Edited(turn4())));
    for receipt in [
        TurnHistoryReceipt { revision: Some(4), ..turn4() },
        TurnHistoryReceipt { revision: Some(6), ..turn4() },
        TurnHistoryReceipt { revision: None, ..turn4() },
        TurnHistoryReceipt { turn: 5, ..turn4() },
        TurnHistoryReceipt { turns: vec![1, 3, 4], ..turn4() },
        TurnHistoryReceipt { turns: vec![3, 3], ..turn4() },
        TurnHistoryReceipt { turns: vec![0, 3], ..turn4() },
        TurnHistoryReceipt { turns: vec![3, 2], ..turn4() },
        TurnHistoryReceipt { action: TurnHistoryAction::Redo, ..turn4() },
        TurnHistoryReceipt { files: TurnFilesEffect::Restored, ..turn4() },
    ] {
        assert!(!step.accepts(&Answer::Edited(receipt)));
    }
    let kernel = Step::new("desk-session", call, None);
    let json = serde_json::to_value(&kernel).unwrap();
    assert!(json.get("revision").is_none());
    assert_eq!(read_steps(&Value::Array(vec![json])), [kernel]);
}

#[test]
fn un_recu_relu_apres_une_autre_edition_ne_reprend_pas_le_brouillon() {
    let step = Step::new("desk-session", StepCall::Undo {
        turn: 4, files: TurnFiles::Keep, target: 3, guides: vec![],
    }, Some(4));
    let now = TurnHistoryView {
        revision: Some(5), busy: false, turns: vec![1, 3],
        files: vec![TurnFiles::Keep], preview: None,
        undo: Some(TurnRef { turn: 3, prompt: "Trois.".into() }),
        redo: Some(TurnRef { turn: 4, prompt: "Quatre.".into() }),
        receipt: Some(TurnHistoryLookup::Done(turn4())),
    };
    assert!(matches!(step.lookup(now.clone()), Ok(Kept::Known(Answer::Edited(_)))));
    for changed in [
        TurnHistoryView { turns: vec![1, 3, 5], ..now.clone() },
        TurnHistoryView { revision: Some(7), ..now.clone() },
        TurnHistoryView { redo: None, ..now.clone() },
        TurnHistoryView { redo: Some(TurnRef { turn: 6, prompt: "Six.".into() }), ..now.clone() },
        TurnHistoryView { files: vec![], undo: None, redo: None, ..now.clone() },
        TurnHistoryView { busy: true, ..now.clone() },
    ] {
        assert!(!matches!(step.lookup(changed), Ok(Kept::Known(Answer::Edited(_)))));
    }
    let redo = Step::new("desk-session", StepCall::Redo { turn: 4, files: TurnFiles::Keep }, None);
    let restored = TurnHistoryView {
        revision: None, turns: vec![1, 3, 4], undo: now.redo.clone(), redo: None,
        receipt: Some(TurnHistoryLookup::Done(TurnHistoryReceipt {
            action: TurnHistoryAction::Redo, revision: None, turns: vec![1, 3, 4], ..turn4()
        })),
        ..now
    };
    assert!(matches!(redo.lookup(restored.clone()), Ok(Kept::Known(Answer::Edited(_)))));
    assert!(!matches!(redo.lookup(TurnHistoryView { undo: None, ..restored }), Ok(Kept::Known(Answer::Edited(_)))));
}

#[test]
fn une_coupure_avant_le_deuxieme_envoi_conserve_la_cle_du_dernier_succes() {
    let undo = |turn, revision| Step::new("desk-session", StepCall::Undo {
        turn, files: TurnFiles::Keep, target: 2, guides: vec![format!("Note {turn}")],
    }, revision);
    let mut previous = undo(4, Some(4));
    previous.attachment_count = 2;
    let noted = serde_json::to_value(undo(3, Some(5)).after(previous.clone())).unwrap();
    let restarted = read_steps(&Value::Array(vec![noted]));
    assert_eq!(restarted.len(), 1);
    let saved = serde_json::to_value(&restarted[0]).unwrap();
    assert_eq!(saved["previous"]["key"], previous.key);
    assert_eq!(saved["previous"]["attachmentCount"], 2);
    assert_eq!(saved["previous"]["call"]["guides"][0], "Note 4");
    assert_eq!(restarted[0].previous_undo(), Some(&previous));
    let next = undo(2, Some(6)).after(restarted[0].clone());
    assert!(next.previous_undo().unwrap().previous.is_none());
    let mut other = previous.clone();
    other.task_id = "desk-other".into();
    assert!(undo(3, Some(5)).after(other).previous_undo().is_none());
    assert!(undo(3, Some(6)).after(previous).previous_undo().is_none());
}

#[gpui_kit::test]
fn une_panne_du_disque_entre_deux_annulations_ne_libere_pas_la_file(cx: &mut gpui_kit::TestAppContext) {
    use crate::compose::storage::{LocalStore, StoreName, set_local_store};
    use crate::persist::{Storage, set_storage};
    use gpui_kit::AppContext;

    cx.update(|cx| {
        let id = "desk-panne";
        let notes = Storage::memory();
        let drafts = LocalStore::memory();
        set_storage(cx, notes.clone());
        set_local_store(cx, drafts.clone());
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, cx| {
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.session_protocols.turn_history_protocol = Some(1);
            s.harness_methods = Some([UNDO_METHOD, REDO_METHOD, HISTORY_METHOD].map(str::to_owned).into_iter().collect());
            let undo = |turn| Step::new(id, StepCall::Undo {
                turn, files: TurnFiles::Keep, target: 2, guides: vec![],
            }, None);
            let first = undo(4);
            s.keep_step(id, Some(&first), cx).unwrap();
            let next = undo(3).after(first.clone());
            s.rewind_mut(id).outcome = Some(Outcome::Undone {
                receipts: vec![TurnHistoryReceipt { revision: None, ..turn4() }],
                stop: None, guides: vec![],
            });
            notes.set_failing(Some("disque plein"));
            drafts.set_failing_put(StoreName::Drafts, id, Some("disque plein"));
            assert!(s.keep_step(id, Some(&next), cx).is_err());
            s.not_sent(&next, 1, Stop::Failed("disque plein".into()), cx);
            assert!(matches!(s.rewind(id).unwrap().phase, RewindPhase::Unconfirmed { .. }));
            assert!(s.turn_edit_busy(id));
            notes.set_failing(None);
            drafts.set_failing_put(StoreName::Drafts, id, None);
            assert_eq!(s.steps(cx), vec![first]);
        });
    });
}

#[test]
fn un_retablissement_doit_replacer_le_message_en_dernier() {
    let step = Step::new("desk-session", StepCall::Redo { turn: 4, files: TurnFiles::Keep }, Some(4));
    let receipt = TurnHistoryReceipt { action: TurnHistoryAction::Redo, ..turn4() };
    assert!(!step.accepts(&Answer::Edited(receipt.clone())));
    assert!(step.accepts(&Answer::Edited(TurnHistoryReceipt { turns: vec![1, 3, 4], ..receipt })));
}

#[test]
fn une_autre_session_ou_une_autre_ancre_ne_recoit_aucun_brouillon() {
    let step = Step::new("desk-source", StepCall::Branch {
        fork_id: "desk-fork".into(), target: 4, anchor: 3, files: VariantFiles::Keep,
        untracked: vec![], text: "Quatre.".into(), guides: vec![],
    }, None);
    let correct = VariantReceipt {
        source: "desk-source".into(), task_id: "desk-fork".into(), anchor_turn: 3, left_out: vec![],
        repo: "projet".into(), worktree: true, folder: None,
    };
    assert!(step.accepts(&Answer::Branched(correct.clone())));
    for wrong in [
        VariantReceipt { source: "desk-voisin".into(), ..correct.clone() },
        VariantReceipt { task_id: "desk-source".into(), ..correct.clone() },
        VariantReceipt { anchor_turn: 4, ..correct },
    ] {
        assert!(!step.accepts(&Answer::Branched(wrong)));
    }
    assert!(!step.accepts(&Answer::Edited(turn4())));
}
