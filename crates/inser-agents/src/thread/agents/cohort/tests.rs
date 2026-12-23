//! Lot 05 · cohortes : moteurs différents, identités exactes, faits fiables seulement, reprise.

use super::*;
use crate::harness::{Block, Executor, Role};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

const T: &str = "desk-1795940000000-parent";

fn entry(seq: i64, turn: i64, role: Role, block: Block) -> Entry {
    Entry { v: 1, seq, ts_ms: seq * 1000, turn: Some(turn), role, message: None, content: vec![block], origin: None }
}

fn delegate(seq: i64, turn: i64, call: &str) -> Entry {
    entry(seq, turn, Role::Assistant, Block::ToolUse { id: call.into(), name: "delegate".into(), input: json!({}), executor: Executor::Harness })
}

fn step(seq: i64, turn: i64, id: &str, step: &str, engine: Option<&str>, title: Option<&str>, ok: Option<bool>) -> Entry {
    let block = Block::Agent {
        agent_id: id.into(),
        step: step.into(),
        engine: engine.map(Into::into),
        agent: None,
        title: title.map(Into::into),
        text: Some(format!("{step} {id}")),
        ok,
    };
    entry(seq, turn, Role::System, block)
}

/// Tour 5, appel `d5` : deux enfants homonymes « Recherche », Codex (fini) et Claude (en cours).
fn two_engines() -> Vec<Entry> {
    vec![
        entry(1, 5, Role::User, Block::text("Compare deux pistes.")),
        delegate(2, 5, "d5"),
        step(3, 5, "d5-1", "started", Some("codex"), Some("Recherche"), None),
        step(4, 5, "d5-2", "started", Some("claude"), Some("Recherche"), None),
        step(5, 5, "d5-1", "message", None, None, None),
        step(9, 5, "d5-1", "finished", None, None, Some(true)),
    ]
}

fn facts_b() -> FactsTable {
    let key = CohortKey { task_id: T.into(), turn: Some(5), call_id: "d5".into() };
    let mut table = FactsTable::default();
    assert!(table.record(&key.child("d5-1"), ChildFacts::checked(FactOrigin::HostLog, Some("Astra 6.3"), None).unwrap()));
    let studio = ChildDestination::host("host-b", "Studio").unwrap();
    assert!(table.record(&key.child("d5-2"), ChildFacts::checked(FactOrigin::Attachment, Some("Opus 5.5"), Some(studio)).unwrap()));
    table
}

/// « deux enfants de moteurs et modèles différents, dans un même appel et un même tour : un groupe,
/// des décomptes, une durée, des noms distincts et des faits venus d'une source fiable »
#[test]
fn deux_moteurs_dans_un_meme_appel() {
    let all = cohorts(T, &two_engines(), true, &facts_b(), |_| false);
    assert_eq!(all.len(), 1);
    let c = &all[0];
    assert_eq!(c.key, CohortKey { task_id: T.into(), turn: Some(5), call_id: "d5".into() });
    assert_eq!(c.engines(), ["codex", "claude"]);
    assert_eq!(c.counts, CohortCounts { running: 1, done: 1, failed: 0, interrupted: 0 });
    assert_eq!(c.summary(), "2 subagents · 1 in progress · 1 done");
    assert_eq!(c.span(20_000), (3000, 20_000), "un enfant travaille : la durée défile");
    let seen: Vec<_> = c.members.iter().map(|m| (m.label.as_str(), m.meta(), m.status_label())).collect();
    assert_eq!(
        seen,
        [
            ("Recherche · d5-1", "Codex · Astra 6.3".to_string(), "Done"),
            ("Recherche · d5-2", "Claude Code · Opus 5.5 · on Studio".to_string(), "In progress"),
        ]
    );
    with_language(Language::French, || {
        assert_eq!(c.summary(), "2 sous-agents · 1 en cours · 1 terminé");
        assert_eq!(c.members[1].meta(), "Claude Code · Opus 5.5 · sur Studio");
        assert_eq!(ChildDestination::SessionHost.text(), "sur l’hôte de la session");
    });
    // Tous finis : la durée du groupe est figée sur la dernière fin.
    let mut done = two_engines();
    done.push(step(12, 5, "d5-2", "finished", None, None, Some(false)));
    let c = &cohorts(T, &done, true, &NoFacts, |_| false)[0];
    assert_eq!((c.counts, c.span(99_000)), (CohortCounts { running: 0, done: 1, failed: 1, interrupted: 0 }, (3000, 12_000)));
    assert_eq!(c.summary(), "2 subagents · 1 done · 1 failed");
}

/// « sans source fiable, ni modèle ni hôte : un titre ou un texte qui les nomme ne compte pas »
#[test]
fn rien_n_est_deduit_d_un_titre() {
    let mut e = two_engines();
    e.push(step(10, 5, "d5-3", "started", Some("grok"), Some("Opus 5.5 sur host-b"), None));
    e.push(step(11, 5, "d5-3", "message", None, None, None));
    let c = &cohorts(T, &e, true, &NoFacts, |_| false)[0];
    assert!(c.members.iter().all(|m| m.facts.is_none()));
    assert_eq!(c.members.iter().map(CohortMember::meta).collect::<Vec<_>>(), ["Codex", "Claude Code", "Grok"]);
    // La table ne répond que pour les identités enregistrées : d5-3 reste sans fait.
    let c = &cohorts(T, &e, true, &facts_b(), |_| false)[0];
    assert_eq!(c.members[2].facts, None);
}

/// « les faits sont nettoyés et bornés ; un identifiant d'hôte inutilisable est refusé »
#[test]
fn faits_nettoyes_et_bornes() {
    let f = ChildFacts::checked(FactOrigin::HostLog, Some("  \x1b[1mOpus\x1b[0m\n  5.5\u{7} "), None).unwrap();
    assert_eq!((f.model(), f.destination(), f.origin()), (Some("Opus 5.5"), None, FactOrigin::HostLog));
    assert_eq!(ChildFacts::checked(FactOrigin::HostLog, Some(" \n "), None), None);
    assert_eq!(ChildFacts::checked(FactOrigin::HostLog, None, None), None);
    let long = ChildFacts::checked(FactOrigin::HostLog, Some(&"m".repeat(100)), None).unwrap();
    assert_eq!(long.model().unwrap().chars().count(), 65);
    assert!(long.model().unwrap().ends_with('…'));
    for bad in ["", "host b", "host\tb", "h\0", &"h".repeat(257)] {
        assert_eq!(ChildDestination::host(bad, "Studio"), None, "{bad:?}");
    }
    assert_eq!(ChildDestination::host("host-b", " "), Some(ChildDestination::Host { host_id: "host-b".into(), label: "host-b".into() }));
    let only_host = ChildFacts::checked(FactOrigin::Attachment, None, ChildDestination::host("host-b", "Studio")).unwrap();
    assert_eq!(only_host.destination().map(ChildDestination::text).as_deref(), Some("on Studio"));
    assert_eq!((only_host.short(), only_host.line()), ("on Studio".to_string(), "on Studio".to_string()));
    let both = ChildFacts::checked(FactOrigin::Attachment, Some("Opus 5.5"), ChildDestination::host("host-b", "Studio")).unwrap();
    assert_eq!((both.short(), both.line()), ("Opus 5.5 · on Studio".to_string(), "Model Opus 5.5 · on Studio".to_string()));
    with_language(Language::French, || assert_eq!(both.line(), "Modèle Opus 5.5 · sur Studio"));
}

/// « les faits répondent pour l'identité exacte : session, tour, appel, agent ; jamais sans tour »
#[test]
fn faits_par_identite_exacte() {
    let mut table = facts_b();
    let key = CohortKey { task_id: T.into(), turn: Some(5), call_id: "d5".into() };
    assert!(table.facts(&key.child("d5-2")).is_some());
    let other = |task: &str, turn: Option<u32>, call: Option<&str>, agent: &str| ChildIdentity {
        task_id: task.into(),
        turn,
        call_id: call.map(Into::into),
        agent_id: agent.into(),
    };
    assert!(table.facts(&other(T, Some(6), Some("d5"), "d5-2")).is_none(), "autre tour");
    assert!(table.facts(&other(T, Some(5), Some("d9"), "d5-2")).is_none(), "autre appel");
    assert!(table.facts(&other("desk-1795940000000-autre", Some(5), Some("d5"), "d5-2")).is_none(), "autre session");
    assert!(table.facts(&other(T, None, Some("d5"), "d5-2")).is_none(), "sans tour");
    assert!(table.facts(&other(T, Some(5), None, "d5-2")).is_some(), "appel inconnu de l'appelant : la clé durable suffit");
    let fact = ChildFacts::checked(FactOrigin::HostLog, Some("X"), None).unwrap();
    assert!(!table.record(&other(T, None, None, "z"), fact));
    table.forget_task(T);
    assert!(table.facts(&key.child("d5-2")).is_none());
}

/// « des états indépendants : un arrêt confirmé ne compte et ne s'affiche que pour son enfant »
#[test]
fn etats_independants_et_arret_d_un_seul() {
    let mut e = two_engines();
    e.push(step(10, 5, "d5-3", "started", Some("opencode"), Some("Tests"), None));
    let target = CohortKey { task_id: T.into(), turn: Some(5), call_id: "d5".into() }.child("d5-2");
    let c = &cohorts(T, &e, true, &NoFacts, |child| *child == target)[0];
    assert_eq!(c.counts, CohortCounts { running: 1, done: 1, failed: 0, interrupted: 1 });
    assert_eq!(c.members.iter().map(CohortMember::status_label).collect::<Vec<_>>(), ["Done", "Interrupted", "In progress"]);
    assert_eq!(c.member(&target).map(|m| m.agent.id.as_str()), Some("d5-2"));
    let keys: Vec<_> = c.members.iter().filter_map(|m| m.identity.stop_key()).collect();
    assert_eq!(keys.iter().map(|k| (k.turn, k.agent_id.as_str())).collect::<Vec<_>>(), [(5, "d5-1"), (5, "d5-2"), (5, "d5-3")]);
    // Le même id dans un autre tour n'est pas cet enfant.
    assert!(c.member(&ChildIdentity { turn: Some(6), ..target.clone() }).is_none());
    with_language(Language::French, || {
        assert_eq!(c.summary(), "3 sous-agents · 1 en cours · 1 terminé · 1 interrompu");
        assert_eq!(c.members[1].status_label(), "Interrompu");
    });
}

/// « deux tours et deux appels, même id d'agent : deux cohortes, deux identités »
#[test]
fn cohortes_par_tour_et_par_appel() {
    let e = vec![
        delegate(1, 4, "d4"),
        step(2, 4, "a", "started", Some("codex"), Some("Recherche"), None),
        step(3, 4, "a", "finished", None, None, Some(true)),
        delegate(4, 5, "d5"),
        step(5, 5, "a", "started", Some("claude"), Some("Recherche"), None),
        delegate(6, 5, "d6"),
        step(7, 5, "d6-1", "started", Some("grok"), Some("Tests"), None),
    ];
    let all = cohorts(T, &e, true, &NoFacts, |_| false);
    let seen: Vec<_> = all.iter().map(|c| (c.key.turn, c.key.call_id.as_str(), c.members.iter().map(|m| (m.agent.engine.as_str(), m.agent.status)).collect::<Vec<_>>())).collect();
    assert_eq!(
        seen,
        [
            (Some(4), "d4", vec![("codex", AgentStatus::Done)]),
            (Some(5), "d5", vec![("claude", AgentStatus::Run)]),
            (Some(5), "d6", vec![("grok", AgentStatus::Run)]),
        ]
    );
    assert_ne!(all[0].members[0].identity, all[1].members[0].identity);
    // Pas d'homonyme dans une cohorte d'un seul enfant : le nom reste nu.
    assert_eq!(all[1].members[0].label, "Recherche");
    let calls = child_calls(&e, true);
    let children = super::super::turn_children(&e, true);
    let ids: Vec<_> = children.iter().map(|c| c.identity(T, &calls)).map(|i| (i.turn, i.call_id, i.agent_id)).collect();
    assert_eq!(
        ids,
        [(Some(4), Some("d4".into()), "a".into()), (Some(5), Some("d5".into()), "a".into()), (Some(5), Some("d6".into()), "d6-1".into())]
    );
}

/// « relire le fil, le recevoir en deux fois ou avec des départs et rapports relivrés donne la
/// même cohorte : rien n'est compté deux fois, aucune durée ne repart »
#[test]
fn reprise_apres_relecture_et_doublons() {
    let full = two_engines();
    let expected = cohorts(T, &full, true, &facts_b(), |_| false);
    // Relecture complète par-dessus le journal déjà chargé, puis en deux morceaux.
    let mut reread = full.clone();
    assert!(!crate::derive::merge_entries_into(&mut reread, &full));
    assert_eq!(cohorts(T, &reread, true, &facts_b(), |_| false), expected);
    let mut halves = full[3..].to_vec();
    crate::derive::merge_entries_into(&mut halves, &full[..3]);
    assert_eq!(cohorts(T, &halves, true, &facts_b(), |_| false), expected);
    // L'hôte relivre un départ et un rapport sous de nouveaux numéros.
    let mut again = full.clone();
    again.push(step(10, 5, "d5-2", "started", Some("claude"), Some("Recherche"), None));
    again.push(step(11, 5, "d5-1", "finished", None, None, Some(false)));
    let replayed = cohorts(T, &again, true, &facts_b(), |_| false);
    assert_eq!(replayed[0].counts, expected[0].counts);
    let span = |c: &[Cohort]| c[0].members.iter().map(|m| (m.agent.started_at, m.agent.ended_at, m.agent.status)).collect::<Vec<_>>();
    assert_eq!(span(&replayed), span(&expected));
    // La session ne travaille plus : l'enfant resté en cours est interrompu, l'autre reste fini.
    let settled = &cohorts(T, &full, false, &NoFacts, |_| false)[0];
    assert_eq!(settled.counts, CohortCounts { running: 0, done: 1, failed: 0, interrupted: 1 });
}

/// « le store sert les cohortes d'une session, sans confondre deux sessions »
#[test]
fn cohortes_du_store() {
    let mut s = AgentsStore::empty();
    for id in [T, "desk-1795940000000-autre"] {
        s.tasks.insert(id.into(), serde_json::from_value(json!({"taskId":id, "repo":"/projet", "engine":"codex", "state":"running", "isolation":"kernel"})).unwrap());
    }
    s.logs.insert(T.into(), crate::store::TaskLog { loaded: true, entries: two_engines(), ..Default::default() });
    let c = s.cohorts_of(T, &NoFacts);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].counts.running, 1);
    assert!(s.cohorts_of("desk-1795940000000-autre", &NoFacts).is_empty());
    assert!(!s.child_interrupted(&c[0].members[1].identity), "aucun arrêt confirmé");
    assert_eq!(s.child_calls_of(T).get(&(Some(5), "d5-2".to_string())).map(String::as_str), Some("d5"));
}

#[test]
fn delegate_models_stay_qualified_by_turn_call_and_engine() {
    let mut entries = two_engines();
    let mut call = delegate(2, 5, "d5");
    let Block::ToolUse { input, .. } = &mut call.content[0] else { panic!() };
    *input = json!({"agents":[
        {"title":"Recherche","engine":"codex","prompt":"model claude-x sur host-2"},
        {"title":"Recherche","engine":"claude","model":"claude-fixture-test","destination":"host-2"}
    ]});
    entries[1] = call.clone();
    let inspect = |e: &[Entry]| cohorts(T, e, true, &NoFacts, |_| false).remove(0);
    let joined = inspect(&entries);
    assert!(joined.members[0].facts.is_none());
    let info = joined.members[1].facts.as_ref().expect("le modèle demandé");
    assert_eq!(info.model(), Some("claude-fixture-test"));
    assert!(info.destination().is_none());
    assert_eq!(info.line(), "Requested model claude-fixture-test");
    assert!(joined.members[1].meta().contains("requested"));
    let other = cohorts(T, &entries, true, &facts_b(), |_| false).remove(0);
    assert_eq!(other.members[1].facts.as_ref().unwrap().model(), Some("Opus 5.5"));
    let mut earlier = call.clone();
    earlier.turn = Some(4);
    entries[1] = delegate(2, 5, "d5");
    entries.push(earlier);
    assert!(inspect(&entries).members[1].facts.is_none());
    entries.pop();
    entries[1] = call.clone();
    if let Block::ToolUse { input, .. } = &mut entries[1].content[0] {
        input["agents"][1]["engine"] = json!("codex");
    }
    assert!(inspect(&entries).members[1].facts.is_none());
    entries[1] = call.clone();
    if let Block::ToolUse { executor, .. } = &mut entries[1].content[0] {
        *executor = Executor::Engine;
    }
    assert!(inspect(&entries).members[1].facts.is_none());
    entries[1] = call.clone();
    entries.push(call);
    assert!(inspect(&entries).members[1].facts.is_none(), "deux appels ambigus");
}

/// Une ligne du fil qui réunit deux appels : chaque enfant garde l'identité du sien.
#[test]
fn une_ligne_de_deux_appels_garde_l_identite_de_chacun() {
    let agent = |id: &str, status, started_at, ended_at| SubAgent {
        id: id.into(), engine: "codex".into(), engine_reported: true, requested: None, agent: String::new(), title: id.into(),
        status, started_at, ended_at, activity: None,
    };
    let key = CohortKey { task_id: "t".into(), turn: Some(1), call_id: "d1".into() };
    let agents = [agent("d1-1", AgentStatus::Done, 5, Some(9)), agent("d2-1", AgentStatus::Err, 3, Some(12)), agent("sans", AgentStatus::Done, 6, Some(7))];
    let row = Cohort::of_row(key.clone(), &agents, &FactsTable::default(), |_| false);
    let calls: Vec<_> = row.members.iter().map(|m| (m.agent.id.as_str(), m.identity.call_id.as_deref())).collect();
    assert_eq!(calls, [("d1-1", Some("d1")), ("sans", Some("d1")), ("d2-1", Some("d2"))]);
    assert_eq!((row.counts.done, row.counts.failed, row.started_at, row.ended_at), (2, 1, 3, Some(12)));
    // Deux appels qui lancent chacun « Research » : la ligne les distingue.
    let mut same = [agent("d1-1", AgentStatus::Done, 5, Some(9)), agent("d2-1", AgentStatus::Done, 3, Some(4))];
    same.iter_mut().for_each(|a| a.title = "Research".into());
    let row = Cohort::of_row(key.clone(), &same, &FactsTable::default(), |_| false);
    assert_eq!(row.members.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(), ["Research · d1-1", "Research · d2-1"]);
    let running = [agent("d1-1", AgentStatus::Done, 5, Some(9)), agent("d2-1", AgentStatus::Run, 3, None)];
    assert_eq!(Cohort::of_row(key, &running, &FactsTable::default(), |_| false).ended_at, None);
}
