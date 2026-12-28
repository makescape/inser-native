//! US36 · Modèle pur de l'attention, sur doubles synthétiques : identités, projection, badge,
//! occurrences d'avis, confidentialité et lecture vérifiée. Les parcours GPUI sont dans
//! `store/tests/view.rs` (`attention_*`).

use super::*;
use crate::persist::Storage;
use crate::zone::FixedZone;
use inser_core::i18n::{Language, with_language};

mod delivery;

#[test]
fn attention_refus_des_avis_visible_en_deux_langues() {
    assert_eq!(NotifyPermission::Denied.label(), "Blocked by the system");
    with_language(Language::French, || {
        assert_eq!(NotifyPermission::Denied.label(), "Avis refusés par le système");
        assert_eq!(NotifyPermission::Granted.label(), "Avis autorisés par le système");
    });
}

const NOW: i64 = 1_797_400_000_000;
const PROFILE: &str = "kernel-synth";

fn key(kind: AttentionKind, thread: &str, request: &str, revision: &str) -> AttentionKey {
    AttentionKey {
        profile: PROFILE.into(),
        host: LOCAL_HOST.into(),
        kind,
        thread: thread.into(),
        request: request.into(),
        revision: revision.into(),
    }
}

fn source(kind: AttentionKind, thread: &str, due: Option<Due>) -> Source {
    Source {
        key: key(kind, thread, &format!("{thread}-req"), "1"),
        session: Some(thread.into()),
        task: None,
        project: "/synth/Projet secret".into(),
        title: "Titre privé de l’utilisateur".into(),
        due,
    }
}

#[test]
fn attention_cle_qualifiee_aller_retour_et_refus() {
    let k = key(AttentionKind::Permission, "desk-1:a%b", "card-3", "7");
    let text = k.encode();
    assert!(text.starts_with("attn:v1:kernel-synth:local:permission:"), "{text}");
    assert_eq!(AttentionKey::parse(&text), Some(k.clone()));
    assert_eq!(k.to_string(), text);
    // Même demande, autre révision ou autre profil : autre clé.
    assert_ne!(
        key(AttentionKind::Permission, "desk-1:a%b", "card-3", "8").encode(),
        text
    );
    assert_ne!(
        AttentionKey {
            profile: "kernel-autre".into(),
            ..k.clone()
        }
        .encode(),
        text
    );
    for bad in [
        "",
        "attn:v2:p:local:permission:t:r:1",
        "attn:v1:p:local:inconnu:t:r:1",
        "attn:v1:p:local:permission:t:r",
        "attn:v1::local:due:t:r:1",
    ] {
        assert_eq!(AttentionKey::parse(bad), None, "{bad}");
    }
}

#[test]
fn attention_lu_reporte_et_bloquant_sont_distincts() {
    let mut file = AttentionFile::default();
    let permission = source(AttentionKind::Permission, "desk-a", None);
    let due = source(AttentionKind::Due, "bt-1", Some(Due::at(NOW - 1000, &FixedZone(60))));
    let review = source(AttentionKind::Review, "desk-b", None);
    let later = Snooze {
        until: Due::at(NOW + 3_600_000, &FixedZone(60)),
        set_ms: NOW,
    };
    for s in [&permission, &due] {
        file.entries.insert(
            s.key.encode(),
            EntryState {
                snooze: Some(later.clone()),
                ..EntryState::default()
            },
        );
    }
    file.entries.insert(
        review.key.encode(),
        EntryState {
            read_ms: Some(NOW),
            ..EntryState::default()
        },
    );
    let items = project(vec![review.clone(), due.clone(), permission.clone()], Some(&file), NOW);
    // La permission reportée reste visible et comptée, l'échéance reportée sort de la liste,
    // la relecture lue reste listée sans compter.
    assert_eq!(items[0].source, permission);
    assert!(items[0].snoozed && items[0].active() && items[0].counted());
    let due_item = items.iter().find(|i| i.kind() == AttentionKind::Due).unwrap();
    assert!(due_item.snoozed && !due_item.active() && !due_item.counted());
    let review_item = items.iter().find(|i| i.kind() == AttentionKind::Review).unwrap();
    assert!(review_item.read() && review_item.active() && !review_item.counted());
    assert_eq!(badge(&items), 1);
    // Le report expire : l'échéance revient et compte de nouveau.
    let after = project(vec![review, due, permission], Some(&file), NOW + 3_600_000);
    assert_eq!(badge(&after), 2);
    assert_eq!(next_wake(&items, &[], NOW), Some(NOW + 3_600_000));
}

#[test]
fn attention_une_occurrence_un_seul_avis() {
    let settings = AttentionSettings::default();
    let due = Due::at(NOW, &FixedZone(60));
    let mut item = project(vec![source(AttentionKind::Due, "bt-1", Some(due))], None, NOW)[0].clone();
    assert_eq!(item.occurrence(), NOW);
    assert!(!item.pending(&settings, NOW - 1), "pas avant l'instant prévu");
    assert!(
        item.pending(&settings, NOW),
        "un rappel se présente même sans avis système"
    );
    item.state.delivered_for = Some(NOW);
    assert!(
        !item.pending(&settings, NOW + 86_400_000),
        "déjà délivré : aucun deuxième rappel"
    );
    item.state.snooze = Some(Snooze {
        until: Due::at(NOW + 60_000, &FixedZone(-300)),
        set_ms: NOW,
    });
    assert_eq!(item.occurrence(), NOW + 60_000);
    assert!(item.pending(&settings, NOW + 60_000));
    // Une demande n'avertit qu'avec l'avis système choisi.
    let request = project(vec![source(AttentionKind::Question, "desk-a", None)], None, NOW)[0].clone();
    assert!(!request.pending(&settings, NOW));
    let on = AttentionSettings {
        system: true,
        ..AttentionSettings::default()
    };
    assert!(request.pending(&on, NOW));
    assert!(!request.pending(
        &AttentionSettings {
            decisions: false,
            ..on.clone()
        },
        NOW
    ));
}

#[test]
fn attention_avis_minimal_sans_extrait_en_francais_et_en_anglais() {
    let item = project(vec![source(AttentionKind::Permission, "desk-a", None)], None, NOW)[0].clone();
    let alert = alert_for(&item, Privacy::Minimal);
    assert_eq!(
        (alert.title.as_str(), alert.body.as_str(), alert.urgent),
        ("Inser", "An agent is waiting for your approval", true)
    );
    assert_eq!(alert.key, item.id);
    let with_project = alert_for(&item, Privacy::Project);
    assert_eq!(
        with_project.body,
        "An agent is waiting for your approval · Projet secret"
    );
    for a in [&alert, &with_project] {
        assert!(
            !a.body.contains("Titre privé") && !a.body.contains("/synth"),
            "{}",
            a.body
        );
    }
    with_language(Language::French, || {
        assert_eq!(
            alert_for(&item, Privacy::Minimal).body,
            "Un agent attend ton autorisation"
        );
        let mut snoozed = item.clone();
        snoozed.state.snooze = Some(Snooze {
            until: Due::at(NOW, &FixedZone(60)),
            set_ms: NOW,
        });
        assert_eq!(
            alert_for(&snoozed, Privacy::Minimal).body,
            "Rappel · Un agent attend ton autorisation"
        );
        assert_eq!(AttentionKind::Due.label(), "Échéance");
    });
}

#[test]
fn attention_lecture_verifiee_garde_un_fichier_inconnu() {
    let storage = Storage::memory();
    assert_eq!(read_attention(&storage, PROFILE), Ok(AttentionFile::default()));
    let mut file = AttentionFile::default();
    file.entries.insert(
        key(AttentionKind::Due, "bt-1", "bt-1", "5").encode(),
        EntryState {
            read_ms: Some(1),
            ..EntryState::default()
        },
    );
    storage.set_json(&attention_storage_key(PROFILE), &file).unwrap();
    assert_eq!(read_attention(&storage, PROFILE), Ok(file.clone()));
    // Une entrée d'un autre profil, une autre version ou un texte illisible : lecture seule.
    assert!(
        read_attention(&storage, "kernel-autre").unwrap().entries.is_empty(),
        "clé séparée par profil"
    );
    storage.set_json(&attention_storage_key("kernel-autre"), &file).unwrap();
    assert!(read_attention(&storage, "kernel-autre").is_err());
    storage
        .set(&attention_storage_key(PROFILE), r#"{"version":2,"entries":{}}"#)
        .unwrap();
    assert!(read_attention(&storage, PROFILE).is_err());
    storage.set(&attention_storage_key(PROFILE), "{").unwrap();
    assert!(read_attention(&storage, PROFILE).is_err());
}

fn task(id: &str, state: crate::harness::TaskState, error: Option<&str>) -> crate::harness::TaskView {
    serde_json::from_value(serde_json::json!({
        "taskId": id, "repo": "/synth/app", "engine": "claude", "state": state, "error": error
    }))
    .expect("tâche")
}

fn changes(checkpoint: Option<&str>, applied: Option<&str>, files: usize) -> crate::harness::Changes {
    serde_json::from_value(serde_json::json!({
        "state": "ready", "repo": "/synth/app", "base": "b0", "checkpoint": checkpoint, "applied": applied,
        "files": (0..files).map(|i| serde_json::json!({ "path": format!("f{i}.rs"), "status": "M", "add": 1, "del": 0, "binary": false, "lines": [] })).collect::<Vec<_>>()
    }))
    .expect("changements")
}

// FR-036 : échecs et résultats à relire rejoignent les demandes ; un chat latéral compte pour sa
// session mère ; une session archivée, fermée ou supprimée n'apporte rien.
#[test]
fn attention_sources_echecs_relectures_et_sessions_masquees() {
    use crate::harness::{Card, QuestionRequest, RequestKind, TaskState};
    use crate::store::{AgentsStore, ChangesSlot};

    let mut s = AgentsStore::empty();
    for t in [
        task("desk-fail", TaskState::Failed, Some("Erreur avec un chemin privé")),
        task("desk-review", TaskState::Idle, None),
        task("desk-applied", TaskState::Idle, None),
        task("desk-parent", TaskState::Idle, None),
        task("desk-side", TaskState::Idle, None),
        task("desk-archived", TaskState::Idle, None),
        task("desk-closed", TaskState::Closed, None),
        task("desk-deleting", TaskState::Idle, None),
    ] {
        s.tasks.insert(t.task_id.clone(), t);
    }
    s.changes.insert(
        "desk-review".into(),
        ChangesSlot::Ready {
            data: changes(Some("c2"), Some("c1"), 2),
        },
    );
    s.changes.insert(
        "desk-applied".into(),
        ChangesSlot::Ready {
            data: changes(Some("c2"), Some("c2"), 2),
        },
    );
    s.catalog.entry("desk-side".into()).or_default().side = Some("desk-parent".into());
    s.catalog.entry("desk-archived".into()).or_default().archived = Some(1);
    s.deleting.insert("desk-deleting".into());
    let card = |id: &str, task: &str| Card {
        root: None,
        id: id.into(),
        task_id: task.into(),
        turn: 3,
        kind: RequestKind::Tool,
        name: "run_code".into(),
        summary: String::new(),
        input: serde_json::json!({}),
        groupable: true,
        taint: None,
        secret_request: None,
    };
    for (id, t) in [
        ("card-1", "desk-archived"),
        ("card-2", "desk-closed"),
        ("card-3", "desk-deleting"),
    ] {
        s.cards.insert(id.into(), card(id, t));
    }
    s.questions.insert(
        "q-side".into(),
        QuestionRequest {
            id: "q-side".into(),
            task_id: "desk-side".into(),
            turn: 2,
            questions: vec![],
        },
    );

    let sources = collect_sources(&s, &[], PROFILE, LOCAL_HOST, NOW);
    let keys: Vec<(AttentionKind, &str, &str)> = sources
        .iter()
        .map(|x| (x.key.kind, x.key.thread.as_str(), x.key.revision.as_str()))
        .collect();
    assert_eq!(keys.len(), 3, "{keys:?}");
    assert!(
        keys.contains(&(
            AttentionKind::Question,
            "desk-side",
            "2-245087313d66e8e726766f9a7525f2cc90e6322556dcbacf27cf46e034704b9f"
        )),
        "{keys:?}"
    );
    assert!(keys.contains(&(AttentionKind::Review, "desk-review", "c2")), "{keys:?}");
    let failure = sources
        .iter()
        .find(|x| x.key.kind == AttentionKind::Failure)
        .expect("échec");
    assert_eq!(failure.key.thread, "desk-fail");
    assert!(
        !failure.key.encode().contains("privé"),
        "la révision d'un échec est une empreinte"
    );
    // Le chat latéral ouvre sa propre demande, mais vit dans le projet de sa session mère.
    let side = sources.iter().find(|x| x.key.kind == AttentionKind::Question).unwrap();
    assert_eq!(
        (side.session.as_deref(), side.project.as_str()),
        (Some("desk-side"), "/synth/app")
    );
    // Relire puis appliquer : la révision change, puis l'élément disparaît.
    s.changes.insert(
        "desk-review".into(),
        ChangesSlot::Ready {
            data: changes(Some("c3"), Some("c3"), 2),
        },
    );
    assert!(
        !collect_sources(&s, &[], PROFILE, LOCAL_HOST, NOW)
            .iter()
            .any(|x| x.key.kind == AttentionKind::Review)
    );
}

// Une échéance future n'est pas encore à traiter ; une délégation sans retour l'est.
#[test]
fn attention_echeances_et_delegations_du_backlog() {
    use crate::backlog::{AgendaItem, BacklogState};
    use crate::store::AgentsStore;

    let item = |id: &str, at: Option<i64>, to_verify: bool| AgendaItem {
        key: format!("backlog:{PROFILE}:{id}"),
        task_id: id.into(),
        project: "/synth/app".into(),
        title: "Titre".into(),
        due: at.map(|at| Due::at(at, &FixedZone(60))),
        state: if to_verify {
            BacklogState::ToVerify
        } else {
            BacklogState::Open
        },
        to_verify,
        session: None,
    };
    let agenda = [
        item("bt-past", Some(NOW - 1), false),
        item("bt-later", Some(NOW + 1), false),
        item("bt-check", None, true),
    ];
    let sources = collect_sources(&AgentsStore::empty(), &agenda, PROFILE, LOCAL_HOST, NOW);
    let kinds: Vec<(AttentionKind, &str)> = sources.iter().map(|x| (x.key.kind, x.key.thread.as_str())).collect();
    assert_eq!(
        kinds,
        [(AttentionKind::Due, "bt-past"), (AttentionKind::Verify, "bt-check")]
    );
    assert_eq!(
        sources[0].key.revision,
        (NOW - 1).to_string(),
        "la révision d'une échéance est son instant UTC"
    );
    let items = project(sources, None, NOW);
    assert_eq!(next_wake(&items, &agenda, NOW), Some(NOW + 1));
}

#[test]
fn attention_reports_proposes_dans_la_zone_choisie() {
    let presets = snooze_presets(NOW, &FixedZone(60));
    assert_eq!(presets.len(), 3);
    assert_eq!(presets[0].until.at_ms, NOW + 3_600_000);
    assert!(
        presets
            .iter()
            .all(|p| p.until.zone == "UTC+01:00" && p.until.at_ms > NOW)
    );
    with_language(Language::French, || {
        assert_eq!(snooze_presets(NOW, &FixedZone(60))[0].label, "Dans 1 heure")
    });
}
