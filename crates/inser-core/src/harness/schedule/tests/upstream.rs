//! US61 · l'hôte réel sur un Kernel de test qui tient le contrat d'admission par clé d'Orcharness
//! (`docs/agents/start-admissions.md`) : une clé, un départ, relisible ensuite. Aucun moteur.
use super::super::upstream::{COPY_ON_REQUEST, COPY_REFUSED, copy_refusal, read_admission, task_id};
use super::*;
use crate::harness::service::{self, Mode};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq)]
enum Next {
    /// Admis, mais la réponse n'arrive pas.
    LoseAnswer,
    /// Rien n'est admis et rien ne répond.
    Silent,
    /// Refusé par un contrôle, avant l'admission.
    Refuse,
    /// Admis, puis la session n'a pas pu se préparer.
    FailAfterAdmission,
    /// Le contrat n'est pas respecté : réponse sans tâche.
    Garbled,
}

struct Admitted {
    task: String,
    state: &'static str,
    turn: bool,
}

#[derive(Default)]
struct State {
    keys: BTreeMap<String, Admitted>,
    starts: Vec<Value>,
    calls: Vec<String>,
    next: Option<Next>,
    known_since: i64,
    tasks: BTreeMap<String, &'static str>,
    archived: bool,
    cards: Vec<Value>,
    questions: Vec<Value>,
    journal: Vec<Value>,
    stops: usize,
    targeted: Vec<Value>,
    next_turn_on_stop: bool,
    replace_on_read: Option<&'static str>,
    stop_answer: Option<Value>,
    mute: bool,
    folder: Option<Value>,
}

impl State {
    fn record(&mut self, task: &str, turn: Option<u64>, kind: &str, payload: Value) {
        let seq = 7 + 3 * self.journal.len();
        self.journal.push(json!({ "seq": seq, "tsMs": 2000 + seq, "taskId": task, "turn": turn, "kind": kind, "payload": payload }));
    }
}

#[derive(Default)]
struct FakeKernel(Mutex<State>);

impl FakeKernel {
    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }
    fn event(&self, task: &str, turn: u64, kind: &str, payload: Value) {
        self.with(|s| s.record(task, Some(turn), kind, payload));
    }
}

impl KernelCalls for FakeKernel {
    fn call(&self, method: &str, params: Value) -> Result<Result<Value, String>, String> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(method.to_owned());
        if s.mute {
            return Err("aucune réponse".into());
        }
        Ok(match method {
            "harness_engines" => Ok(json!([{ "id": "claude", "isolation": "kernel" }])),
            "harness_folder_kind" => Ok(s.folder.clone().unwrap_or(json!({ "kind": "worktree", "branch": "main" }))),
            "harness_start" => {
                s.starts.push(params.clone());
                let key = params["idempotencyKey"].as_str().expect("un départ programmé porte sa clé").to_owned();
                let task = params["taskId"].as_str().unwrap().to_owned();
                assert!(!s.keys.contains_key(&key), "un départ n'est jamais renvoyé");
                let next = s.next.take();
                match next {
                    Some(Next::Refuse) => return Ok(Err("engine unavailable".into())),
                    Some(Next::Silent) => return Err("délai dépassé".into()),
                    _ => {}
                }
                let failed = next == Some(Next::FailAfterAdmission);
                s.keys.insert(key, Admitted { task: task.clone(), state: if failed { "failed" } else { "started" }, turn: !failed });
                if !failed {
                    s.record(&task, None, "task.created", json!({ "inPlace": params["placement"] == "folder" }));
                    s.record(&task, None, "session.start_admitted", json!({}));
                }
                match next {
                    Some(Next::LoseAnswer) => {
                        s.tasks.insert(task, "running");
                        return Err("délai dépassé".into());
                    }
                    Some(Next::FailAfterAdmission) => return Ok(Err("the worktree could not be created".into())),
                    Some(Next::Garbled) => return Ok(Ok(json!({ "ok": true }))),
                    _ => {}
                }
                s.tasks.insert(task.clone(), "running");
                Ok(json!({ "taskId": task, "state": "starting" }))
            }
            "harness_start_admission" => match s.keys.get(params["idempotencyKey"].as_str().unwrap()) {
                Some(a) => Ok(json!({ "admitted": true, "taskId": a.task, "admittedAtMs": 1, "state": a.state, "turnStarted": a.turn, "knownSinceMs": s.known_since })),
                None => Ok(json!({ "admitted": false, "knownSinceMs": s.known_since })),
            },
            "subscribe" => Ok(json!({
                "tasks": s.tasks.iter().filter(|_| !s.archived || params["includeArchived"] == true)
                    .map(|(id, state)| json!({ "taskId": id, "state": state })).collect::<Vec<_>>(),
                "cards": s.cards,
                "questions": s.questions,
            })),
            "harness_journal" => {
                let kinds = params["kinds"].as_array().unwrap();
                if s.replace_on_read.is_some_and(|kind| kinds.contains(&json!(kind))) {
                    s.replace_on_read = None;
                    s.keys.values_mut().next().unwrap().state = "deleted";
                    s.journal[0]["tsMs"] = json!(9999);
                }
                Ok(Value::Array(s.journal.iter().rev().filter(|e| e["taskId"] == params["taskId"] && kinds.contains(&e["kind"])).cloned().collect()))
            }
            "harness_stop" | "harness_stop_turn" => {
                let task = params["taskId"].as_str().unwrap();
                if method == "harness_stop_turn" {
                    s.targeted.push(params.clone());
                }
                // Le premier tour s'éteint juste après la lecture. Un second client a la main.
                if std::mem::take(&mut s.next_turn_on_stop) {
                    s.record(task, Some(1), "turn.interrupted", json!({}));
                    s.record(task, Some(2), "turn.started", json!({}));
                    s.record(task, Some(2), "budget.usage", json!({ "added": { "usd": 5.0 } }));
                    s.cards.push(json!({ "id": "autre", "taskId": task, "turn": 2 }));
                    if method == "harness_stop_turn" && params["expectedTurn"] == 1 {
                        return Ok(Ok(json!(false)));
                    }
                }
                let answer = s.stop_answer.clone().unwrap_or(json!(true));
                if answer == true {
                    s.stops += 1;
                }
                Ok(answer)
            }
            other => panic!("appel inattendu : {other}"),
        })
    }
}

fn announced() -> Value {
    json!({ "startAdmissionProtocol": 1, "stopTurnProtocol": 1, "scheduledTurnProtocol": 1 })
}

fn open_on(b: &Bench, kernel: &Arc<FakeKernel>, clock: &ManualClock, generation: u64) -> Scheduler<UpstreamHost, ManualClock> {
    let host = || UpstreamHost::serving(&b.profile, generation, &announced(), Arc::clone(kernel) as Arc<dyn KernelCalls>);
    reopen(|| Scheduler::open(&b.dir, &b.profile, host(), clock.clone(), ServiceLimits::default())).unwrap()
}

fn occurrence(s: &Scheduler<UpstreamHost, ManualClock>, key: &str) -> Occurrence {
    s.registry().occurrence(key).unwrap().unwrap()
}

const SLOT: &str = "nuit/20261202T0230";

/// Une règle active la veille de son créneau de 02:30.
fn active(b: &Bench, kernel: &Arc<FakeKernel>, clock: &ManualClock, spec: Spec) -> Scheduler<UpstreamHost, ManualClock> {
    let mut s = open_on(b, kernel, clock, 1);
    s.create("nuit", spec).unwrap();
    s.activate("nuit", 1).unwrap();
    s
}

/// AC-61.3 · seule l'annonce exacte ouvre l'admission ; sans elle, aucun appel et aucune réservation.
#[test]
fn sans_annonce_exacte_rien_n_est_reserve_ni_envoye() {
    let mut statuses = vec![json!({}), json!({ "idempotencyProtocol": 1 })];
    for field in ["startAdmissionProtocol", "stopTurnProtocol", "scheduledTurnProtocol"] {
        let mut missing = announced();
        missing.as_object_mut().unwrap().remove(field);
        statuses.push(missing);
        for value in [json!(2), json!("1"), json!(true)] {
            let mut status = announced();
            status[field] = value;
            statuses.push(status);
        }
    }
    for status in statuses {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let mut host = UpstreamHost::serving(&b.profile, 1, &status, kernel.clone());
        assert!(matches!(host.capability().admission, Admission::Unavailable(_)), "{status}");
        assert_eq!(host.lookup(SLOT, i64::MAX), Lookup::Unknown);
        let mut s = Scheduler::open(&b.dir, &b.profile, host, clock.clone(), ServiceLimits::default()).unwrap();
        s.create("nuit", spec(&["02:30"])).unwrap();
        s.activate("nuit", 1).unwrap();
        clock.set(wall(2026, 12, 2, 2, 30));
        assert!(matches!(s.tick().blocked, Some(Block::NoGuarantee(_))));
        assert!(s.follow(&mut Follow::default()).is_empty());
        assert!(kernel.with(|k| k.calls.is_empty()), "aucun appel sans annonce");
        assert_eq!(files_in(&b.dir.join("slots").join("nuit")), 0);
    }
}

/// Une clé par créneau, la consigne et les droits de la règle ; la réservation précède l'envoi.
#[test]
fn un_depart_porte_sa_cle_et_sa_reservation() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let mut plan = spec(&["02:30", "03:30"]);
    plan.destination.model = Some("sonnet".into());
    let mut s = active(&b, &kernel, &clock, plan);
    clock.set(wall(2026, 12, 2, 2, 30) + 5_000);
    assert_eq!(s.tick().admitted, [SLOT]);
    assert!(s.tick().admitted.is_empty());
    let start = kernel.with(|k| k.starts.clone());
    let task = task_id(SLOT, wall(2026, 12, 2, 2, 30));
    assert_eq!(start, [json!({
        "taskId": task, "idempotencyKey": "inser-rule:nuit/20261202T0230", "consigne": "Relis les tests en échec et résume.", "attachments": [],
        "repo": "/tmp/projet-fictif", "engine": "claude", "model": "sonnet", "placement": "folder", "permissionMode": "plan",
    })]);
    assert!(task.starts_with("desk-1796175000000-") && task.len() <= 64 && task.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'), "{task}");
    let o = occurrence(&s, SLOT);
    assert_eq!(o.reserved_ms, Some(clock.now_ms()));
    assert_eq!(o.outcome, Outcome::Admitted { receipt: task.clone(), pending: Vec::new() });
    // Un autre créneau : une autre clé et une autre tâche.
    assert_ne!(task, task_id("nuit/20261202T0330", wall(2026, 12, 2, 2, 30)));
}

/// Une exécution qui modifie part dans une copie du projet ; sans copie possible, elle ne part pas.
#[test]
fn les_modifications_partent_dans_une_copie() {
    for (folder, expected) in [
        (json!({ "kind": "worktree" }), Some("worktree")),
        (json!({ "kind": "folder", "reason": "no-repository" }), None),
        (json!({ "kind": "folder", "reason": "no-commit" }), None),
        (json!({ "kind": "folder", "reason": "missing" }), None),
        // Une session a déjà travaillé dans le projet : refusé, sauf si le Kernel accorde la copie.
        (json!({ "kind": "folder", "reason": "in-place" }), None),
        (json!({ "kind": "folder", "reason": "in-place", COPY_ON_REQUEST: false }), None),
        (json!({ "kind": "folder", "reason": "in-place", COPY_ON_REQUEST: true }), Some("worktree")),
    ] {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        kernel.with(|k| k.folder = Some(folder.clone()));
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let mut auto = spec(&["02:30"]);
        auto.destination.mode = RunMode::Auto;
        let mut s = active(&b, &kernel, &clock, auto);
        clock.set(wall(2026, 12, 2, 2, 30));
        let tick = s.tick();
        let start = kernel.with(|k| k.starts.clone());
        assert_eq!(start.first().map(|p| (p["placement"].as_str().unwrap(), p["permissionMode"].as_str().unwrap())), expected.map(|p| (p, "auto")), "{folder}");
        assert_eq!(tick.refused.len(), usize::from(expected.is_none()));
        if expected.is_none() {
            // L'historique garde la raison que l'avertissement aurait donnée.
            let said = copy_refusal(&folder, "/tmp/projet-fictif").unwrap();
            assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Refused { reason, .. } if reason == said), "{folder}");
        }
    }
}

/// Chaque raison du Kernel a sa phrase, dans les deux langues ; aucune ne parle de Git à tort.
#[test]
fn chaque_refus_de_copie_dit_sa_raison() {
    use crate::i18n::{Language, with_language};
    let said = |reason: Option<&str>| {
        let mut kind = json!({ "kind": "folder" });
        if let Some(reason) = reason {
            kind["reason"] = json!(reason);
        }
        copy_refusal(&kind, "/tmp/projet-fictif").unwrap()
    };
    for (reason, en, fr) in [
        (Some("no-repository"), "is not a Git repository", "n'est pas un dépôt Git"),
        (Some("no-commit"), "has no commit yet", "n'a encore aucun commit"),
        (Some("in-place"), "has already worked directly in this project's folder", "a déjà travaillé directement dans le dossier"),
        (Some("missing"), "folder is missing: /tmp/projet-fictif", "a disparu : /tmp/projet-fictif"),
        (Some("raison-future"), "does not offer a separate copy of this project (raison-future)", "ne propose pas de copie séparée de ce projet (raison-future)"),
        (None, "(no reason given)", "(sans raison donnée)"),
    ] {
        let (english, french) = (said(reason), with_language(Language::French, || said(reason)));
        assert!(english.contains(en), "{english}");
        assert!(french.contains(fr), "{french}");
        assert_eq!(english.contains("Git"), matches!(reason, Some("no-repository" | "no-commit")), "{english}");
    }
    // Déjà travaillé sur place et sans dépôt : la raison est celle qui se corrige.
    let kind = json!({ "kind": "folder", "reason": "in-place", COPY_REFUSED: "no-commit" });
    assert_eq!(copy_refusal(&kind, "/tmp/projet-fictif"), Some(said(Some("no-commit"))));
}

/// La table de relecture de `docs/agents/start-admissions.md`, réponse par réponse.
#[test]
fn relecture_d_une_cle_admise_absente_ou_inconnue() {
    let admitted = |state: &str, turn: bool| json!({ "admitted": true, "taskId": "desk-1-a", "admittedAtMs": 5, "state": state, "turnStarted": turn, "knownSinceMs": 0 });
    let yes = Lookup::Admitted("desk-1-a".into());
    for (answer, expected) in [
        (admitted("starting", false), yes.clone()),
        (admitted("started", true), yes.clone()),
        (admitted("deleted", true), yes.clone()),
        (admitted("failed", false), Lookup::Absent),
        (admitted("interrupted", false), Lookup::Absent),
        (admitted("deleted", false), Lookup::Absent),
        (json!({ "admitted": false, "knownSinceMs": 100 }), Lookup::Absent),
        // Envoyée avant la mémoire de l'hôte : oubliée ou jamais reçue, rien ne le dit.
        (json!({ "admitted": false, "knownSinceMs": 101 }), Lookup::Unknown),
        (json!({ "admitted": false }), Lookup::Unknown),
        (admitted("un état futur", false), Lookup::Unknown),
        (json!({ "admitted": true, "state": "started", "turnStarted": true }), Lookup::Unknown),
        (json!({ "admitted": true, "taskId": "desk-1-a", "state": "started" }), Lookup::Unknown),
        (json!(null), Lookup::Unknown),
    ] {
        assert_eq!(read_admission(&answer, 100), expected, "{answer}");
    }
}

/// SC-061 · trois créneaux, une coupure pendant l'admission de chacun : trois départs au plus, aucun
/// renvoi, et la règle continue sans intervention quand la clé tranche.
#[test]
fn trois_creneaux_et_des_coupures_sans_doublon() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    drop(active(&b, &kernel, &clock, spec(&["02:30"])));
    let reserve = |day: u32| {
        // Le propriétaire meurt entre la réservation et la réponse.
        let s = open_on(&b, &kernel, &clock, u64::from(day));
        let at = wall(2026, 12, day, 2, 30);
        let mut o = Occurrence::reserved("nuit", &format!("202612{day:02}T0230"), &format!("2026-12-{day:02} 02:30"), at, 1, u64::from(day));
        o.reserved_ms = Some(at);
        assert!(s.registry().reserve(&o).unwrap());
        o
    };
    // 2 décembre : coupé avant l'envoi. 3 décembre : admis, réponse perdue avec le propriétaire.
    let before = reserve(2);
    let after = reserve(3);
    let task = task_id(&after.key, after.at_ms);
    kernel.with(|k| k.keys.insert(format!("inser-rule:{}", after.key), Admitted { task: task.clone(), state: "started", turn: true }));
    clock.set(wall(2026, 12, 3, 2, 31));
    let mut s = open_on(&b, &kernel, &clock, 4);
    let tick = s.tick();
    assert!(tick.admitted.is_empty() && tick.paused.is_empty(), "{tick:?}");
    assert_eq!(occurrence(&s, &before.key).outcome, Outcome::Skipped { reason: SkipReason::Interrupted });
    assert_eq!(occurrence(&s, &after.key).outcome, Outcome::Admitted { receipt: task.clone(), pending: Vec::new() });
    assert!(matches!(s.rule("nuit").unwrap().state, RuleState::Active { .. }), "aucune suspension : la clé a tranché");
    // Le Kernel est reparti avec ce propriétaire : le tour du 3 est coupé, le créneau du 4 part.
    let mut follow = Follow::default();
    for _ in 0..3 {
        clock.advance(5_000);
        s.follow(&mut follow);
    }
    assert!(matches!(occurrence(&s, &after.key).outcome, Outcome::Finished { status: RunStatus::Cancelled, reason: Some(EndReason::Interrupted), .. }));
    clock.set(wall(2026, 12, 4, 2, 30));
    assert_eq!(s.tick().admitted, ["nuit/20261204T0230"]);
    assert_eq!(kernel.with(|k| k.starts.len()), 1, "aucune clé n'est renvoyée");
}

/// Une erreur du Kernel : la clé dit si elle est venue avant ou après l'admission. Sans réponse, la
/// relecture rattache une admission, et ne conclut jamais à une absence.
#[test]
fn erreur_ou_silence_pendant_le_depart() {
    for (next, admitted) in [(Next::Refuse, "refused"), (Next::FailAfterAdmission, "refused"), (Next::LoseAnswer, "admitted"), (Next::Silent, "uncertain"), (Next::Garbled, "admitted")] {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let mut s = active(&b, &kernel, &clock, spec(&["02:30"]));
        kernel.with(|k| k.next = Some(next));
        clock.set(wall(2026, 12, 2, 2, 30));
        let tick = s.tick();
        let got = if !tick.refused.is_empty() { "refused" } else if !tick.uncertain.is_empty() { "uncertain" } else { "admitted" };
        assert_eq!(got, admitted);
        assert_eq!(s.tick(), Tick::default(), "rien n'est renvoyé");
        assert_eq!(kernel.with(|k| k.starts.len()), 1);
    }
}

/// Le créneau au résultat inconnu : son reçu tardif est rattaché sans attendre un redémarrage ; sinon
/// la réactivation, décision de l'utilisateur, laisse partir les créneaux suivants.
#[test]
fn un_creneau_incertain_ne_bloque_plus_la_regle() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let mut s = active(&b, &kernel, &clock, spec(&["02:30"]));
    kernel.with(|k| k.next = Some(Next::Silent));
    clock.set(wall(2026, 12, 2, 2, 30));
    assert_eq!(s.tick().uncertain, [SLOT]);
    assert_eq!(s.rule("nuit").unwrap().state_reason(), Some(PauseReason::Uncertain));
    // Absente chez le même Kernel : la demande peut être en route, l'occurrence reste à vérifier.
    s.tick();
    assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Uncertain { .. }));
    // Admise entre-temps : rattachée, suivie, jamais renvoyée. La pause reste à lever à la main.
    let task = task_id(SLOT, wall(2026, 12, 2, 2, 30));
    kernel.with(|k| k.keys.insert(format!("inser-rule:{SLOT}"), Admitted { task: task.clone(), state: "started", turn: true }));
    s.tick();
    assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Admitted { receipt: task, pending: Vec::new() });
    assert_eq!(s.rule("nuit").unwrap().state_reason(), Some(PauseReason::Uncertain));
    drop(s);

    // Hôte incapable de prouver (mémoire postérieure au créneau) : l'utilisateur tranche.
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    clock.set(wall(2026, 12, 1, 12, 0));
    let mut s = active(&b, &kernel, &clock, spec(&["02:30"]));
    kernel.with(|k| {
        k.next = Some(Next::Silent);
        k.known_since = i64::MAX;
    });
    clock.set(wall(2026, 12, 2, 2, 30));
    s.tick();
    drop(s);
    let mut s = open_on(&b, &kernel, &clock, 2);
    s.tick();
    assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Uncertain { .. }), "sans preuve, rien n'est clos");
    clock.set(wall(2026, 12, 2, 9, 0));
    s.activate("nuit", 1).unwrap();
    clock.set(wall(2026, 12, 3, 2, 30));
    assert_eq!(s.tick().admitted, ["nuit/20261203T0230"], "les créneaux suivants repartent");
    assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Uncertain { .. }), "l'ancien reste à vérifier");
}

#[test]
fn dev_ins_276_moteur_non_propose_refuse_avant_envoi() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let mut plan = spec(&["02:30"]);
    plan.destination.engine = "absent".into();
    let mut s = active(&b, &kernel, &clock, plan);
    clock.set(wall(2026, 12, 2, 2, 30));
    assert_eq!(s.tick().refused.len(), 1);
    assert!(kernel.with(|k| k.starts.is_empty()));
}

fn one_minute(b: &Bench, kernel: &Arc<FakeKernel>, clock: &ManualClock, mode: RunMode) -> (Scheduler<UpstreamHost, ManualClock>, String) {
    let mut short = spec(&["02:30"]);
    short.destination.mode = mode;
    short.limits.max_minutes = 1;
    let mut s = active(b, kernel, clock, short);
    clock.set(wall(2026, 12, 2, 2, 30));
    assert_eq!(s.tick().admitted, [SLOT]);
    (s, task_id(SLOT, clock.now_ms()))
}

#[test]
fn dev_ins_276_n_plus_un_entre_lecture_et_arret() {
    for mode in [RunMode::Plan, RunMode::Auto] {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let (mut s, task) = one_minute(&b, &kernel, &clock, mode);
        kernel.event(&task, 1, "turn.started", json!({}));
        kernel.event(&task, 1, "budget.usage", json!({ "added": { "usd": 0.02 } }));
        kernel.with(|k| k.next_turn_on_stop = true);
        let mut follow = Follow::default();
        for _ in 0..3 {
            assert!(s.follow(&mut follow).is_empty());
            clock.advance(30_000);
        }
        assert_eq!(kernel.with(|k| k.stops), 0, "le tour manuel n'est pas arrêté");
        assert_eq!(kernel.with(|k| k.targeted.clone()), [json!({
            "taskId": task, "expectedCreated": 7, "expectedCreatedMs": 2007, "expectedTurn": 1, "expectedStartedSeq": 13
        })]);
        assert!(s.follow(&mut follow).is_empty());
        assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Finished {
            receipt: task, status: RunStatus::Cancelled, reason: Some(EndReason::Interrupted), cost_micros: Some(20_000), pending: vec![],
        });
        assert_eq!(kernel.with(|k| (k.starts.len(), k.targeted.len())), (1, 1));
    }
}

#[test]
fn dev_ins_276_un_arret_non_confirme_ne_prouve_pas_la_duree_meme_sur_un_fil_archive() {
    for (reply, status, reason) in [
        (json!(false), RunStatus::Cancelled, Some(EndReason::Interrupted)),
        (json!({}), RunStatus::Cancelled, Some(EndReason::Interrupted)),
        (json!(true), RunStatus::Failed, Some(EndReason::TimeLimit)),
    ] {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let (mut s, task) = one_minute(&b, &kernel, &clock, RunMode::Plan);
        kernel.event(&task, 1, "turn.started", json!({}));
        kernel.with(|k| {
            k.archived = true;
            k.stop_answer = Some(reply.clone());
        });
        let mut follow = Follow::default();
        for i in 0..3 {
            assert_eq!(s.follow(&mut follow).is_empty(), i < 2 || reply.is_boolean());
            clock.advance(30_000);
        }
        assert_eq!(kernel.with(|k| k.targeted.len()), 1);
        kernel.event(&task, 1, "turn.interrupted", json!({}));
        kernel.event(&task, 1, "budget.usage", json!({ "added": { "usd": 0.04 } }));
        kernel.event(&task, 1, "turn.failed", json!({ "reason": "interrupted" }));
        assert!(s.follow(&mut follow).is_empty());
        assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Finished { receipt: task, status, reason, cost_micros: Some(40_000), pending: vec![] });
    }
}

#[test]
fn dev_ins_276_suppression_et_reemploi_pendant_la_premiere_lecture() {
    for kind in ["task.created", "budget.usage"] {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let (mut s, task) = one_minute(&b, &kernel, &clock, RunMode::Plan);
        kernel.event(&task, 1, "turn.started", json!({}));
        kernel.event(&task, 1, "budget.usage", json!({ "added": { "usd": 6.0 } }));
        kernel.event(&task, 1, "turn.finished", json!({}));
        kernel.with(|k| k.replace_on_read = Some(kind));
        assert_eq!(s.follow(&mut Follow::default()).len(), 1, "{kind}");
        assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Admitted { .. }));
        assert_eq!(s.rule("nuit").unwrap().cost_micros, 0);
    }
}

#[test]
fn dev_ins_276_la_cible_lue_precedemment_ne_peut_pas_etre_remplacee() {
    for change in ["création", "départ", "reçu", "carte"] {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let (mut s, task) = one_minute(&b, &kernel, &clock, RunMode::Plan);
        kernel.event(&task, 1, "turn.started", json!({}));
        let mut follow = Follow::default();
        for _ in 0..2 {
            assert!(s.follow(&mut follow).is_empty());
            clock.advance(30_000);
        }
        kernel.with(|k| match change {
            "création" => k.journal[0]["tsMs"] = json!(9876),
            "départ" => k.journal[2]["seq"] = json!(14),
            "reçu" => k.keys.values_mut().next().unwrap().state = "deleted",
            "carte" => k.cards.push(json!({ "id": "sans-tour", "taskId": task })),
            _ => unreachable!(),
        });
        assert_eq!(s.follow(&mut follow).len(), 1, "{change}");
        assert_eq!(kernel.with(|k| (k.targeted.len(), k.stops)), (0, 0), "{change}");
    }
}

#[test]
fn dev_ins_276_premier_tour_humain_apres_refus_sans_tour() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let (mut s, task) = one_minute(&b, &kernel, &clock, RunMode::Plan);
    kernel.with(|k| {
        let key = k.keys.get_mut(&format!("inser-rule:{SLOT}")).unwrap();
        (key.state, key.turn) = ("failed", false);
        k.cards.push(json!({ "id": "humaine", "taskId": task, "turn": 1 }));
    });
    // Même un premier envoi humain sans clé, donc sans admissionId dans le journal.
    kernel.event(&task, 1, "turn.started", json!({}));
    kernel.event(&task, 1, "budget.usage", json!({ "added": { "usd": 8.0 } }));
    kernel.event(&task, 1, "turn.finished", json!({}));
    assert!(s.follow(&mut Follow::default()).is_empty());
    assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Finished {
        receipt: task, status: RunStatus::Failed, reason: Some(EndReason::NotStarted), cost_micros: None, pending: vec![],
    });
    assert_eq!(kernel.with(|k| (k.starts.len(), k.stops)), (1, 0));
}

#[test]
fn dev_ins_276_les_cartes_et_le_cout_du_tour_suivant_restent_a_part() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let (mut s, task) = one_minute(&b, &kernel, &clock, RunMode::Plan);
    kernel.event(&task, 1, "turn.started", json!({}));
    kernel.with(|k| {
        k.cards.push(json!({ "id": "accord", "taskId": task, "turn": 1 }));
        k.questions.push(json!({ "id": "question", "taskId": task, "turn": 1 }));
    });
    let mut follow = Follow::default();
    assert!(s.follow(&mut follow).is_empty());
    assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Admitted { receipt: task.clone(), pending: vec!["accord".into(), "question".into()] });
    kernel.event(&task, 1, "budget.usage", json!({ "added": { "usd": 0.03 } }));
    kernel.event(&task, 1, "turn.finished", json!({}));
    kernel.with(|k| {
        k.record(&task, None, "task.reopened", json!({}));
        k.cards = vec![json!({ "id": "plus-tard", "taskId": task, "turn": 2 })];
        k.questions = vec![json!({ "id": "sans-tour", "taskId": task })];
    });
    kernel.event(&task, 2, "turn.started", json!({}));
    kernel.event(&task, 2, "budget.usage", json!({ "added": { "usd": 1.0 } }));
    kernel.with(|k| k.record(&task, None, "budget.usage", json!({ "added": { "usd": 3.0 } })));
    clock.advance(REREAD);
    assert!(s.follow(&mut follow).is_empty());
    assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Finished {
        receipt: task, status: RunStatus::Succeeded, reason: None, cost_micros: Some(30_000), pending: vec![],
    });
}

#[test]
fn dev_ins_276_aucun_arret_sur_preuve_incomplete_ou_contradictoire() {
    for cause in ["clé", "état", "tour", "date", "ordre", "absent", "doublon", "réouverture", "envoi", "sans tour", "numéro", "ancien", "borne", "contenu", "travailleurs"] {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let (mut s, task) = one_minute(&b, &kernel, &clock, RunMode::Plan);
        kernel.with(|k| match cause {
            "réouverture" => k.record(&task, None, "task.reopened", json!({})),
            "sans tour" => k.record(&task, None, "session.start_no_turn", json!({})),
            _ => {}
        });
        kernel.event(&task, 1, "turn.started", json!({}));
        kernel.with(|k| match cause {
            "clé" => k.keys.values_mut().next().unwrap().task = "ailleurs".into(),
            "état" => k.keys.values_mut().next().unwrap().state = "failed",
            "tour" => k.keys.values_mut().next().unwrap().turn = false,
            "date" => k.journal[0]["tsMs"] = json!(0),
            "ordre" => k.journal[1]["seq"] = json!(6),
            "absent" => k.journal.clear(),
            "doublon" => k.record(&task, Some(1), "turn.started", json!({})),
            "envoi" => k.journal[2]["payload"]["admissionId"] = json!("manuel"),
            "numéro" => k.journal[2]["turn"] = json!(2),
            "ancien" => { k.journal.remove(1); }
            "borne" => k.journal[1]["turn"] = json!(1),
            "contenu" => k.journal[1]["payload"] = json!({ "texte": "inutile" }),
            "travailleurs" => k.record(&task, None, "task.workers", json!({ "enabled": true })),
            _ => {}
        });
        let mut follow = Follow::default();
        for _ in 0..4 {
            assert!(!s.follow(&mut follow).is_empty(), "{cause}");
            clock.advance(30_000);
        }
        assert_eq!(kernel.with(|k| (k.targeted.len(), k.stops)), (0, 0), "{cause}");
        assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Admitted { .. }), "{cause}");
        kernel.with(|k| k.tasks.clear());
        for _ in 0..3 {
            s.follow(&mut follow);
        }
        assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Finished {
            status: RunStatus::Cancelled, reason: Some(EndReason::Interrupted), cost_micros: None, ..
        }), "{cause}");
    }
}

/// Le Kernel n'a aucune limite de temps : le service arrête le tour. Ni l'attente d'une place ni
/// celle d'un accord ne comptent.
#[test]
fn la_duree_maximale_arrete_le_tour() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let mut short = spec(&["02:30"]);
    short.limits.max_minutes = 2;
    let mut s = active(&b, &kernel, &clock, short);
    clock.set(wall(2026, 12, 2, 2, 30));
    s.tick();
    let task = task_id(SLOT, wall(2026, 12, 2, 2, 30));
    let mut follow = Follow::default();
    let mut pass = |s: &mut Scheduler<UpstreamHost, ManualClock>, seconds: i64| {
        for _ in 0..seconds / 5 {
            clock.advance(5_000);
            assert!(s.follow(&mut follow).is_empty());
        }
    };
    kernel.with(|k| {
        k.tasks.insert(task.clone(), "starting");
        let key = k.keys.values_mut().next().unwrap();
        (key.state, key.turn) = ("starting", false);
        k.cards.push(json!({ "id": "avant", "taskId": task, "turn": 1 }));
    });
    pass(&mut s, 300);
    assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Admitted { receipt: task.clone(), pending: vec![] });
    kernel.with(|k| {
        k.tasks.insert(task.clone(), "running");
        let key = k.keys.values_mut().next().unwrap();
        (key.state, key.turn) = ("started", true);
        k.cards.clear();
    });
    kernel.event(&task, 1, "turn.started", json!({}));
    pass(&mut s, 60);
    kernel.with(|k| k.cards.push(json!({ "id": "carte-1", "taskId": task, "turn": 1 })));
    pass(&mut s, 600);
    assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Admitted { receipt: task.clone(), pending: vec!["carte-1".into()] });
    assert_eq!(kernel.with(|k| k.stops), 0, "une demande d'accord attend sans être coupée");
    kernel.with(|k| k.cards.clear());
    pass(&mut s, 50);
    assert_eq!(kernel.with(|k| k.stops), 0);
    pass(&mut s, 20);
    assert!(kernel.with(|k| k.stops) >= 1, "arrêtée après deux minutes de travail");
    kernel.event(&task, 1, "budget.usage", json!({ "added": { "usd": 0.25 } }));
    kernel.event(&task, 1, "turn.failed", json!({ "reason": "interrupted", "error": "turn interrupted" }));
    kernel.with(|k| k.tasks.insert(task.clone(), "idle"));
    pass(&mut s, 5);
    assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Finished {
        receipt: task, status: RunStatus::Failed, cost_micros: Some(250_000), pending: Vec::new(), reason: Some(EndReason::TimeLimit),
    });
    let rule = s.rule("nuit").unwrap();
    assert_eq!((rule.running, rule.consecutive_failures, rule.cost_micros), (None, 1, 250_000));
}

/// Fin, coût connu ou inconnu, arrêt par l'utilisateur, départ avorté : chacun a son mot. Un message
/// envoyé ensuite dans la même session n'appartient plus à la règle.
#[test]
fn la_fin_d_une_execution_est_lue_dans_son_journal() {
    type Case = (&'static str, Value, Vec<Value>, RunStatus, Option<u64>, Option<EndReason>);
    let cases: Vec<Case> = vec![
        ("turn.finished", json!({}), vec![json!({ "added": { "usd": 0.01 } }), json!({ "added": { "usd": 0.02 } })], RunStatus::Succeeded, Some(30_000), None),
        ("turn.finished", json!({}), vec![json!({ "added": { "usd": 0.01 } }), json!({ "added": { "usd": null } })], RunStatus::Succeeded, None, None),
        ("turn.finished", json!({}), vec![], RunStatus::Succeeded, None, None),
        ("turn.failed", json!({ "error": "quota" }), vec![], RunStatus::Failed, None, None),
        ("turn.failed", json!({ "error": "turn stopped before its end: stopped by the user" }), vec![], RunStatus::Cancelled, None, Some(EndReason::StoppedByUser)),
        ("turn.failed", json!({ "reason": "interrupted", "error": "interrupted" }), vec![], RunStatus::Cancelled, None, Some(EndReason::Interrupted)),
        ("turn.interrupted", json!({}), vec![], RunStatus::Cancelled, None, Some(EndReason::Interrupted)),
    ];
    for (kind, payload, usage, status, cost, reason) in cases {
        let b = bench();
        let kernel = Arc::new(FakeKernel::default());
        let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
        let mut s = active(&b, &kernel, &clock, spec(&["02:30"]));
        clock.set(wall(2026, 12, 2, 2, 30));
        s.tick();
        let task = task_id(SLOT, wall(2026, 12, 2, 2, 30));
        kernel.event(&task, 1, "turn.started", json!({}));
        for report in usage {
            kernel.event(&task, 1, "budget.usage", report);
        }
        kernel.event(&task, 1, kind, payload);
        // L'utilisateur a enchaîné : la session travaille encore, pour un autre tour.
        kernel.event(&task, 2, "turn.started", json!({}));
        kernel.event(&task, 2, "budget.usage", json!({ "added": { "usd": 9.0 } }));
        clock.advance(REREAD);
        assert!(s.follow(&mut Follow::default()).is_empty());
        assert_eq!(occurrence(&s, SLOT).outcome, Outcome::Finished { receipt: task, status, cost_micros: cost, pending: Vec::new(), reason }, "{kind}");
        assert_eq!(kernel.with(|k| k.stops), 0);
    }
    // Kernel muet : rien n'est inventé, l'exécution reste en cours. Puis un départ avorté.
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let mut s = active(&b, &kernel, &clock, spec(&["02:30"]));
    clock.set(wall(2026, 12, 2, 2, 30));
    s.tick();
    kernel.with(|k| k.mute = true);
    assert_eq!(s.follow(&mut Follow::default()).len(), 1);
    assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Admitted { .. }));
    kernel.with(|k| {
        k.mute = false;
        k.tasks.clear();
        let admitted = k.keys.values_mut().next().unwrap();
        (admitted.state, admitted.turn) = ("failed", false);
    });
    s.follow(&mut Follow::default());
    assert!(matches!(occurrence(&s, SLOT).outcome, Outcome::Finished { status: RunStatus::Failed, reason: Some(EndReason::NotStarted), .. }));
}

const REREAD: i64 = 31_000;

/// Une fenêtre décrit la capacité sans jamais admettre : elle n'a pas de Kernel à appeler.
#[test]
fn une_fenetre_n_admet_rien_elle_meme() {
    let view = service::ServiceView {
        incompatible: None,
        mode: Ok(Mode::Persistent),
        owner: service::Owner::Running { generation: 3, pid: 1 },
        interrupted: None,
        uncertain: Vec::new(),
        last_failure: None,
        stopped: false,
    };
    let host = UpstreamHost::from_service(Path::new("/tmp/p"), &view, None);
    assert!(matches!(host.capability().admission, Admission::Unavailable(_)));
}

/// Ce que la fenêtre reçoit et envoie passe le fil sans perte, occurrences bornées.
#[test]
fn le_registre_et_les_gestes_passent_le_fil() {
    let b = bench();
    let kernel = Arc::new(FakeKernel::default());
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let mut s = open_on(&b, &kernel, &clock, 1);
    for action in [
        Action::Create { id: "nuit".into(), spec: spec(&["02:30"]) },
        Action::Edit { id: "nuit".into(), expected_revision: 1, spec: spec(&["03:30"]) },
        Action::Activate { id: "nuit".into(), seen_revision: 2 },
        Action::Pause { id: "nuit".into() },
        Action::Migrate { id: "autre".into(), spec: spec(&["04:00"]), legacy_id: "ancienne".into() },
        Action::Archive { id: "autre".into() },
    ] {
        let wire = serde_json::to_value(&action).unwrap();
        let back: Action = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(back, action, "{wire}");
        back.apply(&mut s).unwrap();
    }
    for day in 0..80 {
        let civil = format!("2025{:02}{:02}T0230", day / 28 + 1, day % 28 + 1);
        s.registry().reserve(&Occurrence::reserved("nuit", &civil, &civil, day, 1, 1)).unwrap();
    }
    let view = RegistryView::of(&s, vec!["erreur".into()]);
    assert_eq!((view.registry.occurrences.len(), view.registry.occurrences.last().map(|o| o.at_ms)), (60, Some(79)));
    let back: RegistryView = serde_json::from_str(&serde_json::to_string(&view).unwrap()).unwrap();
    assert_eq!(back, view);
}
