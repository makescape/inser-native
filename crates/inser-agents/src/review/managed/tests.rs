use super::*;
use crate::harness::{Block, Entry, Role, managed::reason};
use crate::store::HarnessLink;
use inser_core::i18n::{Language, with_language};
use serde_json::json;

const ID: &str = "desk-1795940000000-aaaaaa";

#[gpui_kit::test]
fn dev_ins_90_s66_seul_le_dernier_controle_reste_visible(cx: &mut gpui_kit::TestAppContext) {
    let notices = cx.update(ToastsStore::global);
    let other = cx.update(|cx| toast(cx, "Autre avis", Tone::Info, ToastOptions::duration(12_000)));
    for result in [
        ManagedReport::Verified { files: 1, bytes: 42 },
        ManagedReport::Blocked(reason("modified")),
        ManagedReport::Verified { files: 1, bytes: 42 },
    ] {
        let (message, tone) = report(Some(result));
        cx.update(|cx| show_result(cx, message.clone(), tone));
        notices.read_with(cx, |s, _| {
            assert_eq!(s.items().len(), 2, "le résultat précédent doit disparaître");
            assert_eq!(s.items()[0].id, other);
            assert_eq!((&s.items()[1].text, s.items()[1].tone), (&message, tone));
        });
    }
}

fn store() -> AgentsStore {
    let mut s = AgentsStore::empty();
    s.bash = true;
    s.link = HarnessLink::Ready;
    s.connected = true;
    s.rpc_protocol = Some(4);
    s.session_protocols.managed_worktree_protocol = Some(1);
    s.tasks.insert(ID.into(), serde_json::from_value(json!({
        "taskId":ID, "engine":"claude-bash", "repo":"/exemple", "isolation":"bash", "state":"idle"
    })).unwrap());
    s.meta.entry(ID.into()).or_default().placement = Some(Placement::Worktree);
    s
}

#[gpui_kit::test]
fn dev_ins_249_lire_seulement_le_recu_sur_une_file_restauree(cx: &mut gpui_kit::TestAppContext) {
    use crate::compose::queue::{Hold, QueueState, SessionQueue, restored};
    use gpui_kit::AppContext as _;

    cx.update(|cx| {
        crate::persist::set_storage(cx, crate::persist::Storage::memory());
        let session = cx.new(|_| store());
        session.update(cx, |s, cx| {
            s.tasks.get_mut(ID).unwrap().state = TaskState::Closed;
            let queued = |state| restored(&SessionQueue {
                items: vec![serde_json::from_value(json!({
                    "id":"a", "taskId":ID, "bash":true, "text":"Abricot", "at":1, "state":state,
                    "attended":true, "sentAt":12,
                })).unwrap()],
                hold: Some(Hold::Failed),
                ..Default::default()
            });
            s.queues.insert(ID.into(), queued(QueueState::Waiting));
            assert!(CopyCheck::snapshot(s, ID, Read::Receipt).is_err(), "file non relue sur ce profil");
            s.queues.clear();
            s.recover_queues(cx).detach();
            assert!(s.queue_loaded_for_profile());
            for state in [QueueState::Waiting, QueueState::Flying, QueueState::Absent] {
                let q = queued(state);
                s.queues.insert(ID.into(), q.clone());
                assert!(CopyCheck::snapshot(s, ID, Read::Worktree).is_err(), "aucun contrôle de fichiers ni libération");
                let stamp = CopyCheck::snapshot(s, ID, Read::Receipt).expect("la relecture du reçu n’envoie rien");
                assert!(stamp.receipt_only());
                assert!(!stamp.same_work(&stamp), "aucune reprise de la libération après fermeture");
                assert_eq!(s.queues[ID], q);
                assert_eq!(CopyCheck::snapshot(s, ID, Read::Receipt).as_ref(), Ok(&stamp));
                s.queues.get_mut(ID).unwrap().items[0].id.push('b');
                assert_ne!(CopyCheck::snapshot(s, ID, Read::Receipt).as_ref(), Ok(&stamp));
            }
            let waiting = queued(QueueState::Waiting);
            s.queues.insert(ID.into(), waiting.clone());
            for state in [TaskState::Starting, TaskState::Running, TaskState::Idle, TaskState::Failed] {
                s.tasks.get_mut(ID).unwrap().state = state;
                assert!(CopyCheck::snapshot(s, ID, Read::Receipt).is_err(), "{state:?}");
            }
            s.tasks.get_mut(ID).unwrap().state = TaskState::Closed;
            for q in [
                SessionQueue { relay_pause: Some(1), ..waiting.clone() },
                SessionQueue { urgent: Some("a".into()), ..waiting.clone() },
                SessionQueue { stop_on_admission: Some("a".into()), ..waiting.clone() },
            ] {
                s.queues.insert(ID.into(), q);
                assert!(CopyCheck::snapshot(s, ID, Read::Receipt).is_err());
            }
            for state in [QueueState::Flying, QueueState::Guiding { turn: 1, attempt: 2 }] {
                let mut mixed = waiting.clone();
                let mut next = mixed.items[0].clone();
                next.id.push('2');
                next.state = state;
                mixed.items.push(next);
                s.queues.insert(ID.into(), mixed);
                assert!(CopyCheck::snapshot(s, ID, Read::Receipt).is_err(), "{state:?}");
            }
            s.queues.insert(ID.into(), waiting.clone());
            s.queues.get_mut(ID).unwrap().items[0].task_id = "autre".into();
            assert!(CopyCheck::snapshot(s, ID, Read::Receipt).is_err());
            s.queues.insert(ID.into(), waiting);
            s.queues.get_mut(ID).unwrap().items[0].bash = false;
            assert!(CopyCheck::snapshot(s, ID, Read::Receipt).is_err());
        });
    });
}

#[test]
fn dev_ins_249_un_autre_recu_meme_au_meme_endroit_perime_la_relecture() {
    let mut s = store();
    s.tasks.get_mut(ID).unwrap().state = TaskState::Closed;
    let creation = ManagedWorktreeCheck { task_id: ID.into(), expected_created: 1, expected_created_ms: 20 };
    let receipt = |seq| ReleaseReceipt {
        path: "/exemple/copie".into(), checkpoint: Some("a".repeat(40)), receipt: format!("release-{seq}"),
    };
    let released = |seq| {
        let receipt = receipt(seq);
        let proof = ManagedRelease::new(ID, creation.clone(), &receipt).unwrap();
        ChangesSlot::Released {
            origin: "/exemple".into(), path: receipt.path, remade: true, managed: Some(Box::new(proof)),
        }
    };
    s.changes.insert(ID.into(), released(5));
    let before = CopyCheck::snapshot(&s, ID, Read::Receipt).unwrap();
    assert!(before.same_receipt(&creation, &receipt(5)));
    assert!(!before.same_receipt(&creation, &receipt(8)));
    assert!(!before.same_receipt(&creation, &ReleaseReceipt { path: "/autre".into(), ..receipt(5) }));
    assert!(!before.same_receipt(&ManagedWorktreeCheck { expected_created_ms: 21, ..creation.clone() }, &receipt(5)));
    s.changes.insert(ID.into(), released(8));
    assert_ne!(CopyCheck::snapshot(&s, ID, Read::Receipt).as_ref(), Ok(&before));
}

#[test]
fn dev_ins_240_ne_pas_deduire_une_copie_geree_du_placement_ou_du_protocole_seuls() {
    let mut s = store();
    assert!(matches!(CopyCheck::offer(&s, ID), Some(Err(_))), "pas de profil vérifié");
    s.bash = false;
    assert!(!CopyCheck::advertised(&s));
    s.bash = true;
    for protocol in [None, Some(0), Some(2)] {
        s.session_protocols.managed_worktree_protocol = protocol;
        assert!(CopyCheck::offer(&s, ID).is_none());
    }
    s.session_protocols.managed_worktree_protocol = Some(1);
    s.rpc_protocol = Some(2);
    assert!(CopyCheck::offer(&s, ID).is_none());
    s.rpc_protocol = Some(4);
    s.meta.get_mut(ID).unwrap().placement = Some(Placement::Folder);
    assert!(CopyCheck::offer(&s, ID).is_none());
    assert!(CopyCheck::offer(&s, "desk-autre").is_none());
}

#[test]
fn dev_ins_240_changement_de_connexion_fil_ou_activite_invalide_la_lecture() {
    let previous = CopyCheck::snapshot(&store(), ID, Read::Worktree).unwrap();
    let mut wrong_profile = previous.clone();
    wrong_profile.profile = "autre-profil".into();
    assert!(wrong_profile != previous);
    let mut wrong_link = previous.clone();
    wrong_link.generation += 1;
    assert!(wrong_link != previous);
    let changed = |s: AgentsStore| assert!(CopyCheck::snapshot(&s, ID, Read::Worktree).as_ref() != Ok(&previous));
    let mut s = store();
    s.epoch += 1;
    changed(s);
    let mut s = store();
    s.tasks.get_mut(ID).unwrap().repo.push_str("/ailleurs");
    changed(s);
    let mut s = store();
    s.tasks.get_mut(ID).unwrap().task_id = "desk-ailleurs".into();
    assert!(CopyCheck::snapshot(&s, ID, Read::Worktree).is_err());
    let mut s = store();
    s.tasks.get_mut(ID).unwrap().account = Some("autre".into());
    changed(s);
    let mut s = store();
    s.logs.entry(ID.into()).or_default().entries.push(Entry {
        v:1, seq:1, ts_ms:5, turn:Some(2), role:Role::User, content:vec![Block::text("Deux.")],
        origin:None, message:None,
    });
    changed(s);
    let mut s = store();
    s.tasks.get_mut(ID).unwrap().state = TaskState::Closed;
    assert!(CopyCheck::snapshot(&s, ID, Read::Worktree).is_ok());
    changed(s);
    for state in [TaskState::Starting, TaskState::Running] {
        let mut s = store();
        s.tasks.get_mut(ID).unwrap().state = state;
        assert!(CopyCheck::snapshot(&s, ID, Read::Worktree).is_err());
    }
    let mut s = store();
    s.queues.entry(ID.into()).or_default().relay_pause = Some(1);
    assert!(CopyCheck::snapshot(&s, ID, Read::Worktree).is_err());
    let mut s = store();
    s.deleting.insert(ID.into());
    assert!(CopyCheck::snapshot(&s, ID, Read::Worktree).is_err());
}

#[test]
fn dev_ins_90_la_fermeture_permet_un_avis_systeme_sans_nouveau_travail() {
    let mut s = store();
    let before = CopyCheck::snapshot(&s, ID, Read::Worktree).unwrap();
    s.tasks.get_mut(ID).unwrap().state = TaskState::Closed;
    s.logs.entry(ID.into()).or_default().entries.push(Entry {
        v:1, seq:1, ts_ms:5, turn:None, role:Role::System, content:vec![Block::text("Fermeture")],
        origin:None, message:None,
    });
    let closed = CopyCheck::snapshot(&s, ID, Read::Worktree).unwrap();
    assert_ne!(before, closed);
    assert!(before.same_work(&closed));
    let mut changed = closed.clone();
    changed.generation += 1;
    assert!(!before.same_work(&changed));
    let mut changed = closed.clone();
    changed.epoch += 1;
    assert!(!before.same_work(&changed));
    let mut changed = closed;
    changed.profile = "autre".into();
    assert!(!before.same_work(&changed));
    s.logs.get_mut(ID).unwrap().entries[0].role = Role::User;
    assert!(!before.same_work(&CopyCheck::snapshot(&s, ID, Read::Worktree).unwrap()));
    s.logs.get_mut(ID).unwrap().entries.clear();
    s.tasks.get_mut(ID).unwrap().account = Some("autre".into());
    assert!(!before.same_work(&CopyCheck::snapshot(&s, ID, Read::Worktree).unwrap()));
}

#[test]
fn dev_ins_240_resultat_exact_sans_chemins_ni_suppression() {
    for (language, success, units, one, kept, extra) in [
        (Language::French, "commit de départ", "2 fichiers, 135 octets", "1 fichier, 1 octet", "Copie conservée", "ignorés"),
        (Language::English, "starting commit", "2 files, 135 bytes", "1 file, 1 byte", "Worktree kept", "ignored"),
    ] {
        with_language(language, || {
            for (files, bytes, expected) in [(2, 135, units), (1, 1, one)] {
                let (message, tone) = report(Some(ManagedReport::Verified { files, bytes }));
                assert_eq!(tone, Tone::Success);
                assert!(message.contains(success) && message.contains(expected), "{message}");
            }
            let (blocked, tone) = report(Some(ManagedReport::Blocked(reason("untracked"))));
            assert_eq!(tone, Tone::Warning);
            assert!(blocked.contains(kept) && blocked.contains(extra), "{blocked}");
            for result in [None, Some(ManagedReport::Blocked(reason("/exemple/confidentiel.txt")))] {
                let (warning, tone) = report(result);
                assert_eq!(tone, Tone::Warning);
                assert!(warning.contains(kept) && !warning.contains('/') && !warning.contains("confidentiel"));
            }
        });
    }
}
