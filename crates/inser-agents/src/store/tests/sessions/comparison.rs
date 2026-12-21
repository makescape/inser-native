//! US30 · T149 : un groupe de trois essais sur le harness simulé et le double du contrat de
//! copie (`DoubleHost`). Trois admissions dont une incertaine, une branche qui avance, une
//! tentative répétée, un double clic, une relance et un profil distinct.

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui_kit::{Entity, Task, TestAppContext};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::super::common::*;
use crate::harness::mock::{MockHarness, Override};
use crate::harness::*;
use crate::new_session::comparison::host::{CopyMode, DOUBLE_TRIGGER_VALUE, DoubleHost, install_double};
use crate::new_session::comparison::*;
use crate::persist::storage;
use crate::store::sessions::comparison::group_key;
use crate::store::*;

const REPO: &str = "/synth/us30/projet";
const REV: &str = "c0ffee1234567890";
const MOVED: &str = "beef002000000000";
const CONSIGNE: &str = "Corrige le filtre des sessions fermées.";

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

async fn connected(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let task = act(store, cx, |s, cx| s.connect(cx));
    settle(store, cx);
    task.await;
    settle(store, cx);
}

async fn run<T: 'static>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, task: Task<T>) -> T {
    settle(store, cx);
    let out = task.await;
    settle(store, cx);
    out
}

fn double(cx: &mut TestAppContext) -> DoubleHost {
    let d = DoubleHost::new("/synth/us30/copies");
    d.add_repo(REPO, REV, Some("main"), &[]);
    cx.update(|cx| install_double(cx, d.clone(), Some(DOUBLE_TRIGGER_VALUE))).expect("double installé sur le harness simulé");
    d
}

fn choice(engine: &str, model: Option<&str>) -> VariantChoice {
    VariantChoice { engine: engine.into(), model: model.map(Into::into), ..Default::default() }
}

fn request() -> ComparisonRequest {
    ComparisonRequest {
        repo: Some(REPO.into()),
        consigne: CONSIGNE.into(),
        pieces: vec![],
        variants: vec![choice("claude", Some("claude-opus-5-5")), choice("codex", None), choice("claude", Some("claude-sonnet-5"))],
        mode: PermissionMode::Auto,
    }
}

async fn prepared(s: &Entity<AgentsStore>, cx: &mut TestAppContext, decision: &str) -> Preparation {
    let t = act(s, cx, |s, cx| s.prepare_comparison(request(), decision, cx));
    run(s, cx, t).await
}

async fn start(s: &Entity<AgentsStore>, cx: &mut TestAppContext, shown: &Preparation) -> Result<ComparisonGroup, StartRefusal> {
    let t = act(s, cx, |s, cx| s.start_comparison(shown.clone(), request(), cx));
    run(s, cx, t).await
}

fn ids(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| s.read(cx).comparison_ids(cx))
}

fn states(g: &ComparisonGroup) -> Vec<AttemptState> {
    g.variants.iter().map(|v| v.current().state).collect()
}

/// `harness_start` délégué au simulateur, après `before` (qui peut refuser ou perdre la réponse).
fn on_start(m: &MockHarness, before: impl Fn(&Value) -> Option<(bool, String)> + Send + Sync + 'static) {
    let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
        match before(&params) {
            // Réponse perdue après l'effet : la tâche existe, l'accusé manque.
            Some((true, e)) => {
                let real = m.real_call("harness_start", params);
                Box::pin(async move {
                    let _ = real.await;
                    Err(e)
                })
            }
            Some((false, e)) => Box::pin(async move { Err(e) }),
            None => m.real_call("harness_start", params),
        }
    });
    m.set_override("harness_start", Some(f));
}

/// `harness_sessions` lu sur les tâches réellement connues du simulateur.
fn list_sessions(m: &MockHarness) {
    let f: Override = Arc::new(|_, m: &MockHarness| {
        let rows: Vec<Value> = m
            .snapshot()
            .tasks
            .iter()
            .map(|t| json!({"taskId": t.task_id, "repo": t.repo, "engine": t.engine, "instance": t.instance, "account": null,
                "title": null, "archived": false, "createdAtMs": 1, "updatedAtMs": 2}))
            .collect();
        Box::pin(async move { Ok(Value::Array(rows)) })
    });
    m.set_override("harness_sessions", Some(f));
}

// AC-30.1 · SC-030 (1/2) : trois copies distinctes à base identique, groupe écrit avant chaque départ.
#[gpui_kit::test]
async fn us30_trois_essais_partent_de_la_meme_revision_dans_trois_copies(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let d = double(cx);
    let m = mock(cx);
    let profile = read(&s, cx, |s| s.draft_profile());
    let data = cx.update(|cx| storage(cx));
    let written_first: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = written_first.clone();
    on_start(&m, move |params| {
        let task = params["taskId"].as_str().unwrap_or_default();
        let stored: Value = data.get(&group_key(&profile, "cmp-d1")).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let admitted = stored["variants"].as_array().into_iter().flatten().flat_map(|v| v["attempts"].as_array().cloned().unwrap_or_default())
            .any(|a| a["taskId"] == task && a["state"] == "admitting");
        if admitted {
            seen.lock().push(task.to_string());
        }
        None
    });

    let shown = prepared(&s, cx, "d1").await;
    assert!(shown.ready(), "{:?}", shown.blockers);
    let base = shown.base.clone().unwrap();
    assert_eq!((base.revision.as_str(), base.branch.as_deref(), base.excluded.len()), (REV, Some("main"), 0));
    assert_eq!(shown.variants.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(), ["Claude Code · claude-opus-5-5", "Codex", "Claude Code · claude-sonnet-5"]);

    let g = start(&s, cx, &shown).await.expect("lancé");
    assert_eq!(states(&g), [AttemptState::Started; 3], "{g:#?}");
    let calls = m.calls_to("harness_start");
    assert_eq!(calls.len(), 3);
    let roots: BTreeSet<&str> = calls.iter().map(|c| c["repo"].as_str().unwrap()).collect();
    let tasks: BTreeSet<&str> = calls.iter().map(|c| c["taskId"].as_str().unwrap()).collect();
    assert_eq!((roots.len(), tasks.len()), (3, 3), "trois copies et trois tâches distinctes");
    assert!(!roots.contains(REPO), "aucun essai n'écrit dans le projet");
    assert!(calls.iter().all(|c| c["placement"] == "folder" && c["consigne"] == CONSIGNE));
    assert_eq!(written_first.lock().len(), 3, "chaque tentative est écrite avant son démarrage");
    assert!(d.copies().iter().all(|(_, _, base)| base == REV));
    for (v, attempt) in g.variants.iter().map(|v| (v, v.current())) {
        let copy = attempt.copy.clone().unwrap();
        let task = attempt.task_id.clone().unwrap();
        assert_eq!((copy.head.as_str(), copy.verified_before_admission), (REV, true));
        let call = calls.iter().find(|c| c["taskId"] == task.as_str()).expect("son démarrage");
        assert_eq!(call["repo"], copy.root.as_str());
        assert_eq!(call["engine"], v.choice.engine.as_str());
        assert_eq!(call.get("model").and_then(Value::as_str), v.choice.model.as_deref());
        assert_eq!(read(&s, cx, |s| s.tasks.get(&task).map(|t| t.repo.clone())), Some(copy.root.clone()));
    }

    // Ouvert dans les volets disponibles, dans l'ordre des variantes.
    let opened = act(&s, cx, |s, cx| s.open_comparison(&g.group_id, cx));
    assert_eq!(opened, 3);
    assert_eq!(read(&s, cx, |s| s.panes.clone()), g.started_tasks());
    // L'interface des US31 et US32 nomme chaque tentative et sa base.
    let refs = g.attempt_refs();
    assert!(refs.iter().all(|r| r.base_revision == REV && r.version == GROUP_VERSION && r.previous.is_none()));
}

// AC-30.2 : une branche qui avance ou des exclusions qui changent exigent une nouvelle décision.
#[gpui_kit::test]
async fn us30_branche_qui_avance_et_exclusions_demandent_une_nouvelle_decision(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let d = double(cx);
    let m = mock(cx);
    d.set_dirty(REPO, &["notes.txt"]);
    let shown = prepared(&s, cx, "d2").await;
    assert!(shown.ready());
    assert_eq!(shown.base.as_ref().unwrap().excluded, ["notes.txt"]);

    d.move_head(REPO, MOVED);
    d.set_dirty(REPO, &["notes.txt", "src/lib.rs"]);
    let Err(StartRefusal::Diverged(diff)) = start(&s, cx, &shown).await else { panic!("le départ doit être refusé") };
    assert_eq!(
        diff,
        [
            Divergence::Revision { from: Some(REV.into()), to: Some(MOVED.into()) },
            Divergence::Exclusions { added: vec!["src/lib.rs".into()], removed: vec![] },
        ]
    );
    assert!(m.calls_to("harness_start").is_empty() && d.copies().is_empty());
    assert!(cx.update(|cx| s.read(cx).comparison_group("cmp-d2", cx)).is_err(), "rien n'est écrit");

    // Nouvelle décision sur la nouvelle révision ; la branche avance encore avant la copie de C.
    let again = prepared(&s, cx, "d3").await;
    assert_eq!(again.base.as_ref().unwrap().revision, MOVED);
    d.move_head_after(2, REPO, "cafe003000000000");
    let g = start(&s, cx, &again).await.expect("lancé");
    assert_eq!(states(&g), [AttemptState::Started; 3]);
    assert!(d.copies().iter().all(|(_, _, base)| base == MOVED), "C part de la révision figée, pas de la branche");

    // Un hôte qui copie la branche courante : les essais divergents sont refusés, jamais montrés identiques.
    d.set_mode(CopyMode::FromBranch);
    let third = prepared(&s, cx, "d4").await;
    assert_eq!(third.base.as_ref().unwrap().revision, "cafe003000000000");
    d.move_head_after(4, REPO, "dead004000000000");
    let before = m.calls_to("harness_start").len();
    let g = start(&s, cx, &third).await.expect("groupe écrit");
    assert_eq!(states(&g), [AttemptState::Started, AttemptState::Refused, AttemptState::Refused]);
    assert_eq!(m.calls_to("harness_start").len(), before + 1, "aucun départ pour une base divergente");
    let reason = g.variants[1].current().reason.clone().unwrap();
    assert!(reason.contains("dead004") && reason.contains("cafe003"), "{reason}");

    // Une vérification seulement après le départ est refusée (T152).
    d.set_mode(CopyMode::CheckedAfterStart);
    let late = prepared(&s, cx, "d5").await;
    let g = start(&s, cx, &late).await.expect("groupe écrit");
    assert_eq!(states(&g), [AttemptState::Refused; 3]);
    assert_eq!(m.calls_to("harness_start").len(), before + 1);
}

// AC-30.3 · SC-030 (2/2) : un échec, un double clic, une relance, une reprise ciblée.
#[gpui_kit::test]
async fn us30_echec_puis_reprise_ciblee_sans_redemarrer_les_succes(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let d = double(cx);
    let m = mock(cx);
    let refused = Arc::new(Mutex::new(false));
    let once = refused.clone();
    on_start(&m, move |params| {
        let mut done = once.lock();
        (params["engine"] == "codex" && !*done).then(|| {
            *done = true;
            (false, "quota dépassé pour ce compte".to_string())
        })
    });

    // Troisième moteur déclaré auprès du simulateur, sans accès à un service externe.
    let client = HarnessClient::new(m.clone());
    client.set_flag(FlagSet { name: "providers.declarative".into(), on: Some(true) }).await.unwrap();
    let added = client.add_provider_endpoint(EndpointAdd {
        label: "Local".into(),
        base_url: "https://example.invalid/v1".into(),
        models: Some(vec![EndpointModel { id: "fixture-3".into(), ..Default::default() }]),
        api_key: "test-placeholder-only".into(),
    }).await.unwrap();
    let engines = client.engines().await.unwrap();
    let instances = client.provider_instances().await.unwrap();
    act(&s, cx, |s, _| {
        s.engines = engines;
        s.providers.instances = Some(instances);
    });
    let mut req = request();
    req.variants[2] = choice("openai-compatible", Some("fixture-3"));
    req.variants[2].instance = Some(added.id);
    let task = act(&s, cx, |s, cx| s.prepare_comparison(req.clone(), "d6", cx));
    let shown = run(&s, cx, task).await;
    assert!(shown.ready(), "{:?}", shown.blockers);
    let first = act(&s, cx, |s, cx| s.start_comparison(shown.clone(), req.clone(), cx));
    let second = act(&s, cx, |s, cx| s.start_comparison(shown.clone(), req, cx));
    let g = run(&s, cx, first).await.expect("lancé");
    let again = run(&s, cx, second).await.expect("même groupe");
    assert_eq!(g.group_id, again.group_id);
    assert_eq!(ids(&s, cx), ["cmp-d6"]);
    let calls = m.calls_to("harness_start");
    assert_eq!(calls.iter().filter_map(|c| c["engine"].as_str()).collect::<BTreeSet<_>>(), BTreeSet::from(["claude", "codex", "openai-compatible"]));
    assert_eq!(calls.iter().filter_map(|c| c["repo"].as_str()).collect::<BTreeSet<_>>().len(), 3);
    assert!(g.variants.iter().all(|v| v.current().copy.as_ref().is_some_and(|c| c.head == REV && c.verified_before_admission)));
    assert_eq!(states(&g), [AttemptState::Started, AttemptState::Failed, AttemptState::Started]);
    assert!(g.variants[1].current().reason.as_deref().unwrap().contains("quota"));
    assert_eq!((m.calls_to("harness_start").len(), d.copies().len(), d.copy_calls()), (3, 3, 3));

    // Relancer le groupe ou le rouvrir ne redémarre rien.
    let t = act(&s, cx, |s, cx| s.launch_comparison("cmp-d6", cx));
    run(&s, cx, t).await.unwrap();
    let t = act(&s, cx, |s, cx| s.reopen_comparison("cmp-d6", cx));
    let reopened = run(&s, cx, t).await.unwrap();
    assert_eq!(states(&reopened), states(&g));
    assert_eq!(m.calls_to("harness_start").len(), 3);

    // La branche avance, puis deux clics sur « Relancer cet essai ».
    d.move_head(REPO, MOVED);
    let r1 = act(&s, cx, |s, cx| s.retry_comparison("cmp-d6", 1, cx));
    let r2 = act(&s, cx, |s, cx| s.retry_comparison("cmp-d6", 1, cx));
    let after = run(&s, cx, r1).await.expect("reprise");
    let twice = run(&s, cx, r2).await;
    assert!(twice.unwrap_err().contains("already starting"));
    let calls = m.calls_to("harness_start");
    assert_eq!(calls.len(), 4, "une seule reprise");
    assert_eq!(calls[3]["engine"], "codex");
    let b = &after.variants[1];
    assert_eq!(b.attempts.len(), 2);
    assert_eq!(b.current().state, AttemptState::Started);
    assert_eq!(b.current().previous.as_deref(), Some(b.attempts[0].attempt_id.as_str()));
    assert_eq!(b.current().copy.as_ref().unwrap().head, REV, "la base figée, pas la branche déplacée");
    for v in [0, 2] {
        let task = after.variants[v].current().task_id.clone().unwrap();
        assert_eq!(calls.iter().filter(|c| c["taskId"] == task.as_str()).count(), 1, "le succès {v} n'est pas relancé");
        assert_eq!(after.variants[v].attempts.len(), 1);
    }
}

// T149 : une admission incertaine se retrouve par son identité, jamais par une seconde admission.
#[gpui_kit::test]
async fn us30_admission_incertaine_retrouvee_par_identite_sans_doublon(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let _d = double(cx);
    let m = mock(cx);
    list_sessions(&m);
    // Codex : la tâche démarre mais l'accusé se perd.
    on_start(&m, |params| (params["engine"] == "codex").then(|| (true, "the harness did not respond to harness_start".to_string())));
    let shown = prepared(&s, cx, "d7").await;
    let g = start(&s, cx, &shown).await.expect("lancé");
    assert_eq!(states(&g), [AttemptState::Started, AttemptState::Uncertain, AttemptState::Started]);
    let lost = g.variants[1].current().task_id.clone().expect("identité écrite avant l'envoi");

    let t = act(&s, cx, |s, cx| s.retry_comparison("cmp-d7", 1, cx));
    assert!(run(&s, cx, t).await.unwrap_err().contains("may have started"));
    assert_eq!(m.calls_to("harness_start").len(), 3);

    let t = act(&s, cx, |s, cx| s.reopen_comparison("cmp-d7", cx));
    let found = run(&s, cx, t).await.unwrap();
    assert_eq!(states(&found), [AttemptState::Started; 3]);
    assert_eq!(found.variants[1].current().task_id.as_deref(), Some(lost.as_str()));
    assert_eq!(m.calls_to("harness_start").len(), 3, "aucun doublon");

    // Réponse perdue avant tout effet : absente de la liste, la reprise devient possible.
    on_start(&m, |params| (params["engine"] == "codex").then(|| (false, "the harness did not respond to harness_start".to_string())));
    let shown = prepared(&s, cx, "d8").await;
    let g = start(&s, cx, &shown).await.expect("lancé");
    assert_eq!(g.variants[1].current().state, AttemptState::Uncertain);
    // Liste illisible : l'état reste incertain.
    m.set_override("harness_sessions", Some(Arc::new(|_, _| Box::pin(async { Err("liste indisponible".to_string()) }))));
    let t = act(&s, cx, |s, cx| s.reopen_comparison("cmp-d8", cx));
    assert_eq!(run(&s, cx, t).await.unwrap().variants[1].current().state, AttemptState::Uncertain);
    list_sessions(&m);
    let t = act(&s, cx, |s, cx| s.reopen_comparison("cmp-d8", cx));
    assert_eq!(run(&s, cx, t).await.unwrap().variants[1].current().state, AttemptState::Failed);
    m.set_override("harness_start", None);
    let t = act(&s, cx, |s, cx| s.retry_comparison("cmp-d8", 1, cx));
    let after = run(&s, cx, t).await.unwrap();
    assert_eq!(after.variants[1].current().state, AttemptState::Started);
    assert_eq!(m.calls_to("harness_start").len(), 7);
}

// T152 : sans garantie de l'hôte, refus expliqué et aucun appel ; profil distinct ; enveloppe préservée.
#[gpui_kit::test]
async fn us30_sans_garantie_refus_sans_appel_et_groupe_propre_au_profil(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let m = mock(cx);
    m.clear_calls();
    let shown = prepared(&s, cx, "k1").await;
    assert!(!shown.ready());
    let [Blocker::NoGuarantee(why)] = shown.blockers.as_slice() else { panic!("{:?}", shown.blockers) };
    assert!(why.contains("no Git revision"), "{why}");
    assert!(matches!(start(&s, cx, &shown).await, Err(StartRefusal::Blocked(_))));
    assert!(m.calls_to("harness_start").is_empty() && m.calls_to("harness_folder_kind").is_empty());
    assert!(ids(&s, cx).is_empty());

    let _d = double(cx);
    let shown = prepared(&s, cx, "p1").await;
    let g = start(&s, cx, &shown).await.expect("lancé");
    let profile = read(&s, cx, |s| s.draft_profile());
    assert_eq!(g.profile, profile);
    assert_eq!(ids(&s, cx), ["cmp-p1"]);

    // Les champs d'une version ultérieure survivent ; une enveloppe plus récente n'est jamais réécrite.
    let data = cx.update(|cx| storage(cx));
    let key = group_key(&profile, "cmp-p1");
    let mut value: Value = serde_json::from_str(&data.get(&key).unwrap()).unwrap();
    value["favorite"] = json!({"attemptId": "x"});
    data.set(&key, &value.to_string()).unwrap();
    let t = act(&s, cx, |s, cx| s.reopen_comparison("cmp-p1", cx));
    run(&s, cx, t).await.unwrap();
    // Seule la prise, écrite avant toute demande, compte ici : la tâche de lancement est abandonnée.
    drop(act(&s, cx, |s, cx| s.launch_comparison("cmp-p1", cx)));
    let kept: Value = serde_json::from_str(&data.get(&key).unwrap()).unwrap();
    assert_eq!(kept["favorite"], json!({"attemptId": "x"}));
    value["version"] = json!(GROUP_VERSION + 1);
    data.set(&key, &value.to_string()).unwrap();
    let t = act(&s, cx, |s, cx| s.retry_comparison("cmp-p1", 0, cx));
    assert!(run(&s, cx, t).await.unwrap_err().contains("newer version"));
    assert_eq!(data.get(&key), Some(value.to_string()));
    data.set(&key, "{ illisible").unwrap();
    let t = act(&s, cx, |s, cx| s.launch_comparison("cmp-p1", cx));
    assert!(run(&s, cx, t).await.is_err());
    assert_eq!(data.get(&key).as_deref(), Some("{ illisible"));

    // Stockage en écriture refusée : rien ne part.
    data.set_failing(Some("disque plein"));
    let before = m.calls_to("harness_start").len();
    let shown = prepared(&s, cx, "p2").await;
    assert!(matches!(start(&s, cx, &shown).await, Err(StartRefusal::Storage(e)) if e == "disque plein"));
    assert_eq!(m.calls_to("harness_start").len(), before);
    data.set_failing(None);

    // Un autre profil ne voit ni ne modifie ce groupe.
    let other = HarnessStatus { data_dir: Some("/synth/autre-profil".into()), ..Default::default() };
    act(&s, cx, |s, _| s.learn_steering_profile(Some(&other)));
    assert_ne!(read(&s, cx, |s| s.draft_profile()), profile);
    assert!(cx.update(|cx| s.read(cx).comparison_group("cmp-p1", cx)).is_err());
    assert!(ids(&s, cx).is_empty());
    let t = act(&s, cx, |s, cx| s.retry_comparison("cmp-p1", 0, cx));
    assert!(run(&s, cx, t).await.is_err());
    assert_eq!(data.get(&key).as_deref(), Some("{ illisible"));
}

#[gpui_kit::test]
async fn us30_recapitulatif_relie_au_profil_et_au_contenu(cx: &mut TestAppContext) {
    let store = fresh(cx);
    connected(&store, cx).await;
    let host = double(cx);
    let shown = prepared(&store, cx, "invariant").await;
    let g = start(&store, cx, &shown).await.unwrap();
    let mut other = request();
    other.consigne = "Autre demande".into();
    let pending = act(&store, cx, |s, cx| s.start_comparison(shown.clone(), other, cx));
    assert!(run(&store, cx, pending).await.is_err(), "une autre consigne ne désigne pas le même groupe");
    let other = HarnessStatus { data_dir: Some("/synth/second".into()), ..Default::default() };
    act(&store, cx, |s, _| s.learn_steering_profile(Some(&other)));
    assert_ne!(g.profile, read(&store, cx, |s| s.draft_profile()));
    assert!(start(&store, cx, &shown).await.is_err());
    assert_eq!(host.copy_calls(), 3);
    assert!(ids(&store, cx).is_empty());
}

#[gpui_kit::test]
async fn us30_preserve_groupe_deteriore_sans_acces_a_la_derniere_tentative(cx: &mut TestAppContext) {
    let store = fresh(cx);
    connected(&store, cx).await;
    let host = double(cx);
    let shown = prepared(&store, cx, "structure").await;
    let group = start(&store, cx, &shown).await.unwrap();
    let key = group_key(&group.profile, &group.group_id);
    let data = cx.update(|cx| storage(cx));
    let original = data.try_get(&key).unwrap().unwrap();
    let mut broken = group.clone();
    broken.variants[1].attempts.clear();
    let mut altered = group.clone();
    altered.consigne.push_str(" inattendue");
    let mut duplicate = group.clone();
    duplicate.variants[2].attempts = duplicate.variants[0].attempts.clone();
    for invalid in [broken, altered, duplicate] {
        let bytes = serde_json::to_string(&invalid).unwrap();
        data.set(&key, &bytes).unwrap();
        assert!(cx.update(|cx| store.read(cx).comparison_group(&group.group_id, cx)).is_err());
        assert_eq!(data.try_get(&key).unwrap(), Some(bytes));
    }
    data.set(&key, &original).unwrap();
    assert_eq!(host.copy_calls(), 3);
}

#[gpui_kit::test]
async fn us30_index_illisible_et_verrou_interprocessus_interdisent_le_depart(cx: &mut TestAppContext) {
    use crate::persist::{Storage, set_storage};
    let store = fresh(cx);
    connected(&store, cx).await;
    let host = double(cx);
    let tmp = tempfile::tempdir().unwrap();
    let data = Storage::dir(tmp.path());
    cx.update(|cx| set_storage(cx, data.clone()));
    let shown = prepared(&store, cx, "partage").await;
    let profile = read(&store, cx, |s| s.draft_profile());
    let index = format!("inser.agents.comparisons.{profile}");
    data.set(&index, "[illisible").unwrap();
    assert!(start(&store, cx, &shown).await.is_err());
    assert_eq!(data.try_get(&index).unwrap().as_deref(), Some("[illisible"));
    assert_eq!(host.copy_calls(), 0);
    data.set(&index, "[]").unwrap();
    let other = Storage::dir(tmp.path());
    let lock = other.guard(&index).unwrap().unwrap();
    assert!(start(&store, cx, &shown).await.is_err());
    assert_eq!(host.copy_calls(), 0);
    drop(lock);
    let group = start(&store, cx, &shown).await.unwrap();
    let key = group_key(&profile, &group.group_id);
    let _guard = other.guard(&key).unwrap().unwrap();
    let mut stale = group.clone();
    stale.variants[1].attempts[0].state = AttemptState::Failed;
    data.set_durable(&key, &stale).unwrap();
    let retry = act(&store, cx, |s, cx| s.retry_comparison(&group.group_id, 1, cx));
    assert!(run(&store, cx, retry).await.is_err());
    assert_eq!(host.copy_calls(), 3);
}

#[gpui_kit::test]
async fn us30_le_compte_demande_n_est_plus_accessible(cx: &mut TestAppContext) {
    let store = fresh(cx);
    connected(&store, cx).await;
    let host = double(cx);
    let mut req = request();
    req.variants[0].account = Some("compte-ferme".into());
    let t = act(&store, cx, |s, cx| s.prepare_comparison(req, "ferme", cx));
    let prep = run(&store, cx, t).await;
    assert!(prep.blockers.iter().any(|b| matches!(b, Blocker::Unusable(_))));
    assert!(mock(cx).calls_to("harness_start").is_empty());
    assert_eq!(host.copy_calls(), 0);
}

#[gpui_kit::test]
async fn crv_a07_comparaison_differee_et_autre_volet(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftsStore, NEW_DRAFT};
    let store = fresh(cx);
    connected(&store, cx).await;
    let host = double(cx);
    let harness = mock(cx);
    let drafts = cx.update(DraftsStore::global);
    let shown = prepared(&store, cx, "d7").await;
    assert!(shown.ready());
    let pending = act(&store, cx, |s, cx| s.start_draft_comparison(shown.clone(), request(), Some(DraftSlot::Primary), cx));
    drafts.update(cx, |d, cx| {
        d.set_draft(NEW_DRAFT, Draft::text(CONSIGNE), cx);
        d.mark_correction(NEW_DRAFT, "corr-7");
    });
    assert!(run(&store, cx, pending).await.is_err());
    assert_eq!(host.copy_calls(), 0);
    // Le contrôle final précède l'appel, même si la vérification d'une copie attendait.
    let (release, wait) = futures::channel::oneshot::channel();
    let check = Box::pin(async move { wait.await.unwrap(); Ok(()) });
    let task = NewTask {
        repo: Some(REPO.into()), engine: "codex".into(), placement: Some(Placement::Folder),
        consigne: CONSIGNE.into(), ..Default::default()
    };
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::default(), cx));
    let (_, pending) = act(&store, cx, |s, cx| s.begin_checked_task(task, None, fresh_task_id(), Some((check, Some(DraftSlot::Primary))), cx));
    settle(&store, cx);
    drafts.update(cx, |d, cx| {
        d.set_draft(NEW_DRAFT, Draft::text(CONSIGNE), cx);
        d.mark_correction(NEW_DRAFT, "corr-8");
    });
    release.send(()).unwrap();
    assert!(run(&store, cx, pending).await.is_none());
    assert!(harness.calls_to("harness_start").is_empty());
    let allowed = act(&store, cx, |s, cx| s.start_draft_comparison(shown, request(), Some(DraftSlot::Second), cx));
    assert_eq!(states(&run(&store, cx, allowed).await.unwrap()), [AttemptState::Started; 3]);
    assert_eq!(harness.calls_to("harness_start").len(), 3);
}
