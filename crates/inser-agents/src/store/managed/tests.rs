use super::*;
use crate::compose::storage::{LocalStore, set_local_store};

#[gpui_kit::test]
fn managed_destination_blocks_comparison_only_for_its_draft(cx: &mut gpui_kit::TestAppContext) {
    let slot = DraftSlot::Second;
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| set_local_store(cx, LocalStore::dir(dir.path())));
    let store = cx.new(|cx| {
        let mut store = AgentsStore::empty();
        store.load_managed_choices(cx);
        store.remember_copy(slot, Some(Intent {
            project: digest("/atelier"), profile: digest("bash"), pending: None,
        }), cx).unwrap();
        store
    });
    cx.update(|cx| {
        AgentsStore::set_global(cx, store.clone());
        assert!(comparison_refusal(DraftSlot::Primary, cx).is_none());
        assert!(comparison_refusal(slot, cx).is_some());
        store.update(cx, |s, cx| {
            assert!(s.draft_comparison_refusal(slot, cx).is_some());
            s.cancel_managed_copy(slot, cx).unwrap();
        });
        assert!(comparison_refusal(slot, cx).is_none());
    });
}

#[gpui_kit::test]
fn managed_destination_survives_a_restart_without_reusing_authority(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let local = LocalStore::dir(dir.path());
    let slot = DraftSlot::Third;
    cx.update(|cx| set_local_store(cx, local.clone()));
    let make = |cx: &mut gpui_kit::TestAppContext| cx.new(|cx| {
        let mut store = AgentsStore::empty();
        store.load_managed_choices(cx);
        store
    });
    let store = make(cx);
    let intent = Intent { project: digest("/dossier"), profile: digest("profil"), pending: None };
    store.update(cx, |s, cx| {
        assert!(!s.has_managed_choice(slot));
        s.remember_copy(slot, Some(intent.clone()), cx).unwrap();
    });
    let again = make(cx);
    again.update(cx, |s, cx| {
        assert!(!s.has_managed_choice(DraftSlot::Second));
        assert!(matches!(s.managed_choice(slot), Some(ManagedChoice::Blocked(_))));
        assert!(!s.can_choose_managed_copy(slot));
        s.remember_copy(slot, Some(Intent { pending: Some(fresh_task_id()), ..intent }), cx).unwrap();
    });
    let reopened = make(cx);
    reopened.update(cx, |s, cx| {
        assert_eq!(s.managed_choice(slot), Some(ManagedChoice::Uncertain));
        assert!(!s.managed_copy_host());
        s.cancel_managed_copy(slot, cx).unwrap();
        assert!(!s.has_managed_choice(slot));
    });
    assert!(local.read(StoreName::Placements).unwrap().entries.is_empty());
}

#[gpui_kit::test]
fn unreadable_destination_never_means_on_site(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let local = LocalStore::dir(dir.path());
    let slot = DraftSlot::Primary;
    local.put(StoreName::Placements, slot.key(), &serde_json::json!({"project":42})).unwrap();
    cx.update(|cx| set_local_store(cx, local.clone()));
    let store = cx.new(|_| AgentsStore::empty());
    store.update(cx, |s, cx| {
        s.load_managed_choices(cx);
        assert!(matches!(s.managed_choice(slot), Some(ManagedChoice::Blocked(_))));
        assert!(s.choose_managed_copy(slot, cx).is_err());
        assert!(s.has_managed_choice(slot));
        s.cancel_managed_copy(slot, cx).unwrap();
    });
}
