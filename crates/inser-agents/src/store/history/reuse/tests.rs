use super::*;
use crate::compose::attachments::draft_file;
use crate::compose::drafts::Draft;
use crate::compose::queue::{NewMessage, enqueue, uncertain};
use crate::compose::storage::{LocalStore, set_local_store};
use crate::persist::{Storage, set_storage};
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use serde_json::json;

const ID: &str = "desk-feuilles";
const PREVIOUS: &str = "BROUILLON EXISTANT";
const WITH_FILE: &str = "BOULEAU\n\nTOKEN=essai123456\n\nFiles attached by the user, in the task folder:\n- .orcharness-attachments/lot/feuille.txt\n";

fn status(folder: &str) -> HarnessStatus {
    serde_json::from_value(json!({
        "version":"orcharness-bash dev", "rpcProtocol":4, "available":true, "dataDir":folder
    })).unwrap()
}

fn setup(cx: &mut App) -> (Entity<AgentsStore>, Entity<DraftsStore>) {
    set_storage(cx, Storage::memory());
    set_local_store(cx, LocalStore::memory());
    let store = cx.new(|_| AgentsStore::empty());
    AgentsStore::set_global(cx, store.clone());
    store.update(cx, |s, cx| {
        s.connected = true;
        s.link = HarnessLink::Ready;
        s.bash = true;
        s.rpc_protocol = Some(4);
        s.learn_steering_profile(Some(&status("profil-isole")));
        s.load_queue(cx);
        s.panes = vec![ID.into()];
        s.tasks.insert(ID.into(), serde_json::from_value(json!({
            "taskId":ID, "repo":"/exemple", "engine":"codex-bash", "state":"idle"
        })).unwrap());
        let entry = |seq, turn, role, text: &str| Entry {
            v: 1, seq, ts_ms: seq + 10, turn: Some(turn), role, message: None,
            content: vec![Block::text(text)], origin: None,
        };
        let log = s.logs.entry(ID.into()).or_default();
        log.loaded = true;
        log.entries = vec![
            entry(1, 1, Role::User, "HOUX"), entry(2, 1, Role::Assistant, "Un."),
            entry(3, 3, Role::User, WITH_FILE), entry(4, 3, Role::User, "Consigne."),
            entry(5, 3, Role::Assistant, "Trois."),
        ];
    });
    let drafts = DraftsStore::global(cx);
    drafts.update(cx, |d, cx| {
        d.load(cx);
        d.set_draft(ID, Draft { text: PREVIOUS.into(), files: vec![draft_file("avant.txt", b"texte")] }, cx);
        assert!(d.flush(ID, cx));
    });
    (store, drafts)
}

fn row(seq: i64, text: &str) -> UserRow {
    UserRow { id: format!("{seq}:0"), ts: seq + 10, text: text.into(), quoted: None, origin: None }
}

#[gpui_kit::test]
fn dev_ins_239_confirmer_une_seule_fois_sans_piece_secret_ni_envoi(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let (store, drafts) = setup(cx);
        store.update(cx, |s, cx| {
            let entries = s.entries_of(ID).to_vec();
            let original = drafts.read(cx).draft(ID);
            s.preview_text_reuse(ID, &row(1, "HOUX"), cx);
            let first = s.text_reuse(ID).unwrap().ticket;
            s.preview_text_reuse(ID, &row(3, WITH_FILE), cx);
            let shown = s.text_reuse(ID).unwrap().clone();
            assert!(shown.attachments && shown.masked && shown.turn == 3);
            assert_eq!(shown.text, "BOULEAU\n\nTOKEN=***");
            s.finish_text_reuse(ID, first, true, cx);
            assert_eq!(drafts.read(cx).draft(ID), original);
            s.finish_text_reuse(ID, shown.ticket, true, cx);
            s.finish_text_reuse(ID, shown.ticket, true, cx);
            assert!(s.text_reuse(ID).is_none());
            let expected = Draft { text: format!("{}\n\n{PREVIOUS}", shown.text), files: original.files };
            assert_eq!(drafts.read(cx).draft(ID), expected);
            drafts.update(cx, |d, cx| { d.reset(cx); d.load(cx); });
            assert_eq!(drafts.read(cx).draft(ID), expected);
            s.preview_text_reuse(ID, &row(3, WITH_FILE), cx);
            assert!(s.text_reuse_warning(ID, drafts.read(cx)).is_some());
            s.finish_text_reuse(ID, s.text_reuse(ID).unwrap().ticket, false, cx);
            assert_eq!(s.entries_of(ID), entries);
            assert_eq!(drafts.read(cx).draft(ID), expected);
            assert!(s.queues.is_empty() && s.echoes.is_empty() && !s.fresh_context_armed(ID));
        });
    });
}

#[gpui_kit::test]
fn dev_ins_239_refuser_guide_origine_mcp_piece_seule_et_retour_certifie(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let (store, _) = setup(cx);
        store.update(cx, |s, _| {
            assert_eq!(s.reusable_turn(ID, &row(1, "HOUX")), Some(1));
            assert_eq!(s.reusable_turn(ID, &row(4, "Consigne.")), None);
            assert_eq!(s.reusable_turn(ID, &row(2, "Un.")), None);
            let original = s.logs[ID].entries[0].clone();
            for entry in [
                Entry { origin: MessageOrigin::new("éditeur", "abc"), ..original.clone() },
                Entry { role: Role::System, ..original.clone() },
                Entry { content: vec![Block::Plan { text:"HOUX".into() }], ..original.clone() },
                Entry { ts_ms: 99, ..original.clone() },
            ] {
                s.logs.get_mut(ID).unwrap().entries[0] = entry;
                assert_eq!(s.reusable_turn(ID, &row(1, "HOUX")), None);
            }
            let only = "Look at the files attached by the user, in the task folder:\n- .orcharness-attachments/a.txt";
            s.logs.get_mut(ID).unwrap().entries[0] = Entry { content: vec![Block::text(only)], ..original.clone() };
            assert_eq!(s.reusable_turn(ID, &row(1, only)), None);
            s.logs.get_mut(ID).unwrap().entries[0] = original;
            s.bash = false;
            assert_eq!(s.reusable_turn(ID, &row(1, "HOUX")), None);
            s.bash = true;
            s.tasks.get_mut(ID).unwrap().engine = "claude-bash".into();
            s.session_protocols = serde_json::from_value(json!({
                "conversationHistoryProtocol":1,
                "conversationHistoryEngines":[{"engine":"claude-bash","conversation":"recap"}]
            })).unwrap();
            assert_eq!(s.reusable_turn(ID, &row(1, "HOUX")), Some(1));
            s.declare_conversation_revision(ID, 0);
            assert!(s.rewind_offered_for(ID));
            assert_eq!(s.reusable_turn(ID, &row(1, "HOUX")), None);
        });
    });
}

#[gpui_kit::test]
fn dev_ins_239_fil_profil_ou_brouillon_change_et_envoi_incertain(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let (store, drafts) = setup(cx);
        store.update(cx, |s, cx| {
            let first = row(1, "HOUX");
            let show = |s: &mut AgentsStore, cx: &mut Context<AgentsStore>| {
                s.preview_text_reuse(ID, &first, cx);
                s.text_reuse(ID).unwrap().ticket
            };
            let old = show(s, cx);
            s.learn_steering_profile(Some(&status("autre-profil")));
            assert!(s.text_reuse(ID).is_none());
            s.finish_text_reuse(ID, old, true, cx);
            s.learn_steering_profile(Some(&status("profil-isole")));
            let old = show(s, cx);
            s.logs.get_mut(ID).unwrap().entries[0].content = vec![Block::text("AUTRE")];
            s.finish_text_reuse(ID, old, true, cx);
            assert_eq!(drafts.read(cx).draft(ID).text, PREVIOUS);
            s.logs.get_mut(ID).unwrap().entries[0].content = vec![Block::text("HOUX")];
            let old = show(s, cx);
            drafts.update(cx, |d, cx| d.set_draft(ID, Draft::text("Ailleurs"), cx));
            assert!(s.text_reuse_warning(ID, drafts.read(cx)).is_some());
            s.finish_text_reuse(ID, old, true, cx);
            assert_eq!(drafts.read(cx).draft(ID).text, "Ailleurs");
            let old = show(s, cx);
            let queue = enqueue(&Default::default(), NewMessage {
                bash:true, id:"envoi".into(), task_id:ID.into(), text:"En cours".into(), files:vec![],
                mode:None, model:None, effort:None, fast:None, engine:None, after_stop:false,
                confirmed_to:None, origin:None, attended:true,
            }, false);
            let queue = uncertain(&queue, "envoi", "À vérifier");
            s.queues.insert(ID.into(), queue.clone());
            s.finish_text_reuse(ID, old, true, cx);
            assert_eq!(drafts.read(cx).draft(ID).text, "Ailleurs");
            assert_eq!(s.queues[ID], queue);
            s.queues.clear();
            drafts.update(cx, |d, _| d.mark_correction(ID, "envoi"));
            assert!(s.text_reuse_blocker(ID, drafts.read(cx)).is_some());
            s.turn_edits_lost();
            assert!(s.text_reuse(ID).is_none());
        });
    });
}
