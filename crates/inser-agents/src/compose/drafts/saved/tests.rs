use super::*;
use crate::compose::attachments::draft_file;
use crate::compose::excerpts::Origin;
use crate::compose::references::{MessageSnapshot, quote, quote_instruction};
use crate::compose::storage::set_local_store;
use crate::harness::{DiffKind, FileChange, FileStatus, HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use crate::persist::set_storage;
use gpui_kit::TestAppContext;
use serde_json::json;

const ID: &str = "desk-1795940000000-aaaaaa";

#[test]
fn dev_ins_223_s55_seuls_les_debuts_identiques_avec_une_suite_ou_des_cartes_necessitent_une_lecture() {
    let prefix = "é".repeat(24);
    let list = SavedDrafts {
        scope: DraftScope { profile:"p".into(), task:ID.into() },
        entries: vec![
            summary(1, &Draft::text(format!("{prefix}A")), false, 0),
            summary(2, &Draft::text(format!("{prefix}B")), false, 0),
            summary(3, &Draft::text("court"), false, 0),
            summary(4, &Draft::text("court"), false, 0),
            summary(5, &Draft::text("note"), false, 1),
            summary(6, &Draft::text("note"), false, 2),
            summary(7, &Draft::text("seul"), false, 1),
            summary(8, &Draft::text("texte long mais sans autre début semblable"), false, 0),
        ],
    };
    assert_eq!(list.similar_rows(), HashSet::from([1, 2, 5, 6]));
}

#[test]
fn dev_ins_223_s48_les_points_de_suspension_indiquent_une_vraie_coupure() {
    for n in [24, 25, 40] {
        let text = "é".repeat(n);
        assert_eq!(ends(&text), (text.clone(), None, n));
        assert_eq!(fragment(&text), text);
    }
    let first = "é".repeat(24);
    let last = "🫐".repeat(16);
    let long = format!("{first}x{last}");
    assert_eq!(ends(&long), (first.clone(), Some(last.clone()), 41));
    assert_eq!(fragment(&long), format!("{first} … {last}"));
    assert_eq!(fragment("MENTHE\nTOKEN=abcdefghijklmnopqrstuvwxyz1234567890\nFIN"), "MENTHE TOKEN=*** FIN");
}

async fn setup(cx: &mut TestAppContext) -> (Entity<DraftsStore>, DraftScope) {
    let store = cx.update(|cx| {
        set_local_store(cx, LocalStore::memory());
        set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
        let s = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, s.clone());
        s
    });
    let connected = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    connected.await;
    let scope = store.update(cx, |s, _| {
        s.tasks.insert(ID.into(), serde_json::from_value(json!({
            "taskId":ID, "engine":"claude", "state":"idle", "repo":"/test"
        })).unwrap());
        s.saved_draft_scope(ID).unwrap()
    });
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.load(cx));
    (drafts, scope)
}

fn change(d: &mut DraftsStore, scope: &DraftScope, action: DraftAction, cx: &mut Context<DraftsStore>) -> Result<(), String> {
    let list = SavedDrafts::read(scope, cx)?;
    d.change_saved_drafts(&list, d.draft_stamp(ID), action, cx)
}

#[gpui_kit::test]
async fn dev_ins_223_conserve_les_fichiers_citations_et_notes_de_diff_a_travers_deux_relances(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    drafts.update(cx, |d, cx| {
        let start = Draft { text: "MÛRE\nTOKEN=abcdef123456".into(), files: vec![draft_file("été.txt", b"fruits")] };
        d.set_draft(ID, start.clone(), cx);
        d.add_excerpt(&scope, 0, Capture {
            origin: Origin::File { machine:"local".into(), root:Some("/test".into()), path:"a.rs".into(), unsaved:true },
            first_line: 1, last_line: 1, columns: None, text: "ABRICOT".into(),
        }, None, cx).unwrap();
        let mut reference = quote(&MessageSnapshot {
            task: ID.into(), seq:7, project: Some("/test".into()), place:"test".into(), origin:"/test".into(),
            title:"Verger".into(), author:"assistant".into(), text:"CERISE".into(), archived:false,
        }, None, &scope.profile, Some("/test"), false).unwrap();
        reference.id = "ref-1".into();
        reference.set_instruction(&quote_instruction("MELON\n\nTOKEN=abcdef123456").unwrap()).unwrap();
        let mut changes: Changes = serde_json::from_value(json!({
            "state":"ready","repo":"/test","base":"0000000aaa","checkpoint":"0000000bbb"
        })).unwrap();
        changes.files.push(FileChange { path:"a.rs".into(), old_path:None, status:FileStatus::M, add:1, del:0, binary:false,
            lines: vec![DiffLine { kind:DiffKind::Add, a:None, b:Some(1), text:"ABRICOT".into() }] });
        d.add_note(&scope, 1, &changes, "a.rs", (0,0), "Relire", cx).unwrap();
        let set = d.excerpts.get_mut(ID).unwrap();
        set.pieces.push(Piece::Reference(reference));
        set.version += 1;
        let cards = set.pieces.clone();
        assert_eq!(d.write_excerpts(ID, cx), Saved::Kept);
        change(d, &scope, DraftAction::Save, cx).unwrap();
        assert!(!d.has_draft(ID));
        d.reset(cx);
        d.load(cx);
        let list = SavedDrafts::read(&scope, cx).unwrap();
        let e = &list.entries[0];
        assert_eq!((e.files, e.cards), (1, 3));
        assert!(!e.preview.contains("abcdef"));
        assert!(!d.has_draft(ID));
        d.set_goal_mode(ID, true, cx);
        d.set_draft(ID, Draft::text("COING"), cx);
        assert!(change(d, &scope, DraftAction::Restore { id:e.id, swap:false }, cx).is_err());
        assert_eq!(d.draft(ID).text, "COING");
        change(d, &scope, DraftAction::Restore { id:e.id, swap:true }, cx).unwrap();
        assert_eq!(d.draft(ID), start);
        assert!(!d.goal_mode(ID));
        d.reset(cx);
        d.load(cx);
        assert_eq!(d.draft(ID), start);
        assert_eq!(d.excerpt_set(ID).unwrap().pieces, cards);
        assert_eq!(d.excerpt_set(ID).unwrap().references().next().unwrap().instruction(), "MELON\n\nTOKEN=***");
        let next = SavedDrafts::read(&scope, cx).unwrap();
        assert!(next.entries[0].goal);
        change(d, &scope, DraftAction::Restore { id:next.entries[0].id, swap:true }, cx).unwrap();
        d.reset(cx);
        d.load(cx);
        assert!(d.goal_mode(ID));
        assert_eq!(d.draft(ID), Draft::text("COING"));
        assert!(d.excerpt_set(ID).is_none());
    });
}

#[gpui_kit::test]
async fn dev_ins_223_deux_fenetres_profils_et_ecritures_interrompues(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    drafts.update(cx, |d, cx| {
        let current = storage(cx);
        let local = local_store(cx);
        d.set_draft(ID, Draft::text("LITCHI"), cx);
        let read = d.begin_attachment_read(ID, cx);
        assert!(change(d, &scope, DraftAction::Save, cx).is_err());
        d.finish_attachment_read(read, cx);
        current.set_failing(Some("refus"));
        assert!(change(d, &scope, DraftAction::Save, cx).is_err());
        current.set_failing(None);
        assert_eq!(d.draft(ID).text, "LITCHI");
        change(d, &scope, DraftAction::Save, cx).unwrap();
        let original = SavedDrafts::read(&scope, cx).unwrap();
        assert!(SavedDrafts::read(&DraftScope { task: ID.into(), profile:"bash".into() }, cx).is_err());
        assert!(SavedDrafts::read(&DraftScope { task: "autre".into(), profile:scope.profile.clone() }, cx).is_err());
        d.set_draft(ID, Draft::text("LITCHI"), cx);
        let seen = d.draft_stamp(ID);
        d.set_draft(ID, Draft::text("POMME"), cx);
        d.set_draft(ID, Draft::text("LITCHI"), cx);
        assert!(d.change_saved_drafts(&original, seen, DraftAction::Save, cx).is_err());
        change(d, &scope, DraftAction::Save, cx).unwrap();
        let list = SavedDrafts::read(&scope, cx).unwrap();
        assert_eq!(list.entries.len(), 2);
        assert!(list.current(cx));
        assert!(!original.current(cx));
        let id = list.entries[0].id;
        assert_ne!(id, original.entries[0].id);
        assert!(d.change_saved_drafts(&original, d.draft_stamp(ID), DraftAction::Remove(original.entries[0].id), cx).is_err());
        local.set_failing_put(StoreName::Drafts, ID, Some("refus"));
        assert!(change(d, &scope, DraftAction::Restore { id, swap:false }, cx).is_err());
        assert_eq!(SavedDrafts::read(&scope, cx).unwrap(), list);
        local.set_failing_put(StoreName::Drafts, ID, None);
        change(d, &scope, DraftAction::Remove(id), cx).unwrap();
        assert_eq!(SavedDrafts::read(&scope, cx).unwrap(), original);
        d.set_draft(ID, Draft::text("POMME"), cx);
        local.set_failing_deletes(StoreName::Drafts, Some("refus"));
        assert!(change(d, &scope, DraftAction::Save, cx).is_err());
        local.set_failing_deletes(StoreName::Drafts, None);
        d.reset(cx);
        d.load(cx);
        assert_eq!(d.draft(ID).text, "POMME");
        let after = SavedDrafts::read(&scope, cx).unwrap();
        assert_eq!(after.entries[0].preview, "POMME");
        assert_eq!(after.entries[1], original.entries[0]);
        SavedDrafts::forget(&scope, cx).unwrap();
        assert!(SavedDrafts::read(&scope, cx).unwrap().entries.is_empty());
        for item in after.entries {
            assert!(current.try_get(&format!("{}.{}", key(&scope), item.id)).unwrap().is_none());
        }
    });
}

#[gpui_kit::test]
async fn dev_ins_223_sur_disque_refuse_un_message_incomplet_sans_deplacer_le_brouillon(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    let dir = tempfile::tempdir().unwrap();
    drafts.update(cx, |d, cx| {
        set_storage(cx, Storage::dir(dir.path()));
        set_local_store(cx, LocalStore::dir(dir.path().join("compose")));
        d.reset(cx);
        d.load(cx);
        d.set_goal_mode(ID, true, cx);
        assert!(change(d, &scope, DraftAction::Save, cx).is_err());
        assert!(d.goal_mode(ID));
        d.set_goal_mode(ID, false, cx);
        let draft = Draft { text: "ORANGE".into(), files: vec![draft_file("f.txt", b"nectarine")] };
        d.set_draft(ID, draft.clone(), cx);
        change(d, &scope, DraftAction::Save, cx).unwrap();
        let first = SavedDrafts::read(&scope, cx).unwrap();
        let id = first.entries[0].id;
        let name = key(&scope);
        let path = storage(cx).key_path(&format!("{name}.{id}")).unwrap();
        #[cfg(unix)]
        for file in [&path, &storage(cx).key_path(&name).unwrap()] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o077, 0);
        }
        let message = std::fs::read_to_string(&path).unwrap();
        let changed = message.replace("bmVjdGFyaW5l", "!mVjdGFyaW5l");
        assert_ne!(message, changed);
        std::fs::write(&path, changed).unwrap();
        set_storage(cx, Storage::dir(dir.path()));
        d.reset(cx);
        d.load(cx);
        d.set_draft(ID, Draft::text("PÊCHE"), cx);
        let restore = DraftAction::Restore { id, swap:true };
        assert!(change(d, &scope, restore, cx).is_err());
        assert_eq!(d.draft(ID).text, "PÊCHE");
        assert_eq!(SavedDrafts::read(&scope, cx).unwrap(), first);
        std::fs::write(&path, message).unwrap();
        change(d, &scope, restore, cx).unwrap();
        assert!(!path.exists());
        d.reset(cx);
        d.load(cx);
        assert_eq!(d.draft(ID), draft);
        assert_eq!(SavedDrafts::read(&scope, cx).unwrap().entries[0].preview, "PÊCHE");
    });
}
