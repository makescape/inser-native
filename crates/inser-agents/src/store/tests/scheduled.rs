//! Le travail fini en l'absence de l'utilisateur : non lu à la réouverture, une seule fois, et la
//! règle programmée qui l'a lancé reste nommée.

use inser_core::harness::schedule as core;
use inser_core::harness::service::{Connection, Mode};

use super::common::*;
use crate::harness::mock::MockOptions;
use crate::harness::*;
use crate::store::*;
use gpui_kit::{Entity, TestAppContext};

fn link() -> Option<Connection> {
    Some(Connection { generation: 1, cursor: 0, writer: true, interrupted: false, uncertain: 0 })
}

/// Un registre d'une règle « Journal essai » et de ses exécutions finies ou en cours.
fn registry(sessions: &[&str]) -> core::RegistryView {
    let profile = std::path::PathBuf::from("/tmp/profil-fictif");
    let version = |revision, name: &str| core::Version {
        revision,
        created_ms: 0,
        origin: core::Origin::Created,
        spec: core::Spec {
            name: name.into(),
            zone: "Europe/Paris".into(),
            calendar: core::Calendar { times: vec!["19:21".into()], days: vec![] },
            destination: core::Destination { project: "/tmp/p".into(), prompt: "Relis.".into(), engine: "claude".into(), model: None, mode: core::RunMode::Plan },
            limits: core::Limits::default(),
        },
    };
    let rule = core::Rule {
        id: "essai".into(),
        versions: vec![version(1, "Journal essai"), version(2, "Renommée depuis")],
        state: core::RuleState::Draft,
        consecutive_failures: 0,
        runs_total: 0,
        cost_micros: 0,
        running: None,
        day: None,
        day_runs: 0,
    };
    let occurrences = sessions
        .iter()
        .map(|id| {
            let mut run = core::Occurrence::reserved("essai", &format!("20261225T{id}"), "2026-12-25 19:21", 0, 1, 1);
            run.outcome = core::Outcome::Admitted { receipt: (*id).into(), pending: vec![] };
            run
        })
        .collect();
    core::RegistryView {
        now_ms: 0,
        capability: core::HostCapability { profile: profile.clone(), mode: Mode::Persistent, generation: Some(1), writer: true, admission: core::Admission::Guaranteed },
        limits: core::ServiceLimits::default(),
        registry: core::Snapshot { profile, rules: vec![rule], occurrences, ..Default::default() },
        errors: vec![],
    }
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(s, cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    t.await;
    cx.run_until_parked();
}

fn message(text: &str) -> ComposedMessage {
    ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }
}

fn unread(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> bool {
    read(s, cx, |s| s.catalog.get(id).is_some_and(|e| e.unread))
}

/// Deux sessions au repos d'un harness servi par le service en arrière-plan.
async fn idle_pair(cx: &mut TestAppContext) -> (Entity<AgentsStore>, String, String) {
    let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
    connect(&s, cx).await;
    act(&s, cx, |s, _| s.service_link = link());
    let mut ids = Vec::new();
    for consigne in ["Un.", "Deux."] {
        let task = NewTask {
            repo: Some("C:/Projets/inser".into()),
            engine: "codex".into(),
            placement: Some(Placement::Worktree),
            mode: Some(PermissionMode::Auto),
            consigne: consigne.into(),
            ..Default::default()
        };
        let t = act(&s, cx, |s, cx| s.start_task(task, cx));
        cx.run_until_parked();
        ids.push(t.await.expect("démarrée"));
        settle(&s, cx);
    }
    // Rien n'a encore été signalé ni vu finir, comme dans un Inser qui s'ouvre.
    act(&s, cx, |s, _| {
        s.rt.rules = Default::default();
        s.catalog.clear();
        s.window_focused = false;
    });
    let [a, b] = ids.try_into().unwrap();
    (s, a, b)
}

/// La session d'une règle, finie Inser fermé : non lue et nommée. Lue, elle le reste aux lectures
/// suivantes du registre. Une session ordinaire n'est pas concernée.
#[gpui_kit::test]
async fn la_session_d_une_regle_est_non_lue_une_fois(cx: &mut TestAppContext) {
    let (s, ruled, plain) = idle_pair(cx).await;
    act(&s, cx, |s, cx| s.learn_rules(&registry(&[&ruled]), None, cx));
    assert!(unread(&s, cx, &ruled) && !unread(&s, cx, &plain));
    assert_eq!(read(&s, cx, |s| s.rule_of(&ruled).map(str::to_owned)).as_deref(), Some("Journal essai"), "le nom de la version qui l'a lancée");
    assert_eq!(read(&s, cx, |s| s.rule_of(&plain).map(str::to_owned)), None);
    act(&s, cx, |s, cx| s.mark_read(&ruled, cx));
    act(&s, cx, |s, cx| s.learn_rules(&registry(&[&ruled]), None, cx));
    assert!(!unread(&s, cx, &ruled), "signalée une seule fois");
    // Le nom et l'attente survivent au stockage.
    let kept = crate::catalog::parse_catalog(&serde_json::to_value(read(&s, cx, |s| s.catalog.clone())).unwrap());
    assert_eq!(kept.get(&ruled).and_then(|e| e.rule.as_deref()), Some("Journal essai"));
}

/// Finie sous les yeux de la fenêtre, puis lue : la lecture du registre qui suit ne la rend pas neuve.
#[gpui_kit::test]
async fn un_tour_vu_finir_n_est_pas_signale_deux_fois(cx: &mut TestAppContext) {
    let (s, ruled, _) = idle_pair(cx).await;
    assert!(act(&s, cx, |s, cx| s.queue_message(&ruled, message("Encore."), cx)));
    cx.run_until_parked();
    settle(&s, cx);
    assert!(unread(&s, cx, &ruled), "comme tout tour fini sans être regardé");
    act(&s, cx, |s, cx| s.mark_read(&ruled, cx));
    act(&s, cx, |s, cx| s.learn_rules(&registry(&[&ruled]), None, cx));
    assert!(!unread(&s, cx, &ruled));
    assert!(read(&s, cx, |s| s.rule_of(&ruled).is_some()));
}

/// Un tour quitté en plein travail et fini par le service : non lu à la réouverture. Sans service, il
/// s'est arrêté avec Inser : rien à signaler.
#[gpui_kit::test]
async fn un_tour_quitte_en_plein_travail_est_non_lu_au_retour(cx: &mut TestAppContext) {
    for persistent in [true, false] {
        let (s, id, other) = idle_pair(cx).await;
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Long travail."), cx)));
        cx.run_until_parked();
        assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
        assert!(read(&s, cx, |s| s.catalog[&id].awaited), "gardé au catalogue pendant le tour");
        // Réouverture : la liste arrive déjà finie, aucun changement d'état n'est vu.
        act(&s, cx, |s, cx| {
            if !persistent {
                s.service_link = None;
            }
            s.tasks.get_mut(&id).unwrap().state = TaskState::Idle;
            s.welcome_back(cx);
        });
        assert_eq!(unread(&s, cx, &id), persistent);
        assert!(!unread(&s, cx, &other));
        assert!(read(&s, cx, |s| s.catalog.get(&id).is_none_or(|e| !e.awaited)));
        act(&s, cx, |s, cx| {
            s.mark_read(&id, cx);
            s.welcome_back(cx);
        });
        assert!(!unread(&s, cx, &id), "une seule fois");
    }
}

/// Une règle part pendant qu'Inser est ouvert : sa session, inconnue de la fenêtre, entre dans la liste.
#[gpui_kit::test]
async fn une_regle_partie_inser_ouvert_entre_dans_la_liste(cx: &mut TestAppContext) {
    let (s, ruled, other) = idle_pair(cx).await;
    act(&s, cx, |s, _| {
        s.tasks.shift_remove(&ruled);
        s.tasks.shift_remove(&other);
    });
    act(&s, cx, |s, cx| s.learn_rules(&registry(&[&ruled]), Some(&ruled), cx));
    cx.run_until_parked();
    assert!(read(&s, cx, |s| s.tasks.contains_key(&ruled)), "adoptée");
    assert_eq!(read(&s, cx, |s| s.rule_of(&ruled).map(str::to_owned)).as_deref(), Some("Journal essai"));
    act(&s, cx, |s, cx| s.learn_rules(&registry(&[&ruled]), Some(&other), cx));
    cx.run_until_parked();
    assert!(!read(&s, cx, |s| s.tasks.contains_key(&other)), "une session étrangère aux règles reste à sa fenêtre");
}
