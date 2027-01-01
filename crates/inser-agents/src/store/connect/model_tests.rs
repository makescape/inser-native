use super::*;
use serde_json::json;

const PARENT: &str = "desk-coord";
const ID: &str = "desk-coord-w1";

const KERNEL_MODEL: &str = "recette/qwen3-06b";
const BASH_MODEL: &str = "orcharness-local/qwen3-06b";

#[test]
fn dev_286_opencode_seul_l_hote_du_fil_fournit_les_modeles() {
    let engine = |id: &str, provider: &str, isolation: &str| -> EngineDescriptor {
        serde_json::from_value(json!({
            "id": id, "name": id, "logo": provider, "provider": provider, "providerName": provider,
            "accounts": isolation == "kernel", "isolation": isolation, "enabled": true
        })).unwrap()
    };
    let mut store = AgentsStore::empty();
    store.bash = true;
    store.bash_composer = true;
    for (id, provider) in [("opencode", "opencode"), ("claude-bash", "claude"), ("codex", "chatgpt")] {
        store.engines.push(engine(id, provider, "bash"));
        store.machine_engines.push(engine(id.trim_end_matches("-bash"), provider, "kernel"));
    }
    assert_eq!(store.machine_model_description("opencode"), None);
    assert_eq!(store.machine_model_description("claude-bash"), Some(("claude".into(), true)));
    assert_eq!(store.machine_model_description("codex"), Some(("codex".into(), true)));
    store.bash = false;
    assert_eq!(store.machine_model_description("opencode"), None);
    assert_eq!(store.machine_model_description("codex"), None);
}

#[test]
fn dev_286_un_retour_tardif_ne_libere_pas_la_lecture_de_la_nouvelle_connexion() {
    let mut store = AgentsStore::empty();
    store.rt.generation = 12;
    store.rt.loading_models.insert("opencode".into());
    assert!(!store.finish_model_read("opencode", 11));
    assert!(store.rt.loading_models.contains("opencode"));
    assert!(store.finish_model_read("opencode", 12));
    assert!(!store.rt.loading_models.contains("opencode"));
    store.rt.loading_models.insert("opencode".into());
    store.forget_reads();
    assert!(!store.rt.loading_models.contains("opencode"));
}

#[test]
fn dev_286_opencode_verifie_le_modele_au_depart_et_a_la_reprise() {
    for (bash, here, other) in [(true, BASH_MODEL, KERNEL_MODEL), (false, KERNEL_MODEL, BASH_MODEL)] {
        let mut store = worker();
        store.bash = bash;
        let task = store.tasks.get_mut(PARENT).unwrap();
        task.engine = "opencode".into();
        task.instance = "opencode".into();
        task.state = TaskState::Closed;
        let mode = Some(PermissionMode::Auto);
        let allowed = |s: &AgentsStore, model: Option<&str>| s.check_mode(mode, "opencode", None, model).is_ok();
        assert!(allowed(&store, None));
        assert!(!allowed(&store, Some(other)), "catalogue pas encore demandé, bash={bash}");
        store.rt.loading_models.insert("opencode".into());
        assert!(allowed(&store, None));
        assert!(!allowed(&store, Some(other)), "lecture en cours, bash={bash}");
        store.rt.loading_models.clear();
        store.models.insert("opencode".into(), serde_json::from_value(json!([{"id": here, "name": here}])).unwrap());
        assert!(allowed(&store, Some(here)));
        assert!(!allowed(&store, Some(other)), "autre catalogue, bash={bash}");
        for id in [other, here] {
            let choice = TurnChoice { model: Some(id.into()), ..Default::default() };
            assert_eq!(store.check_turn_mode(PARENT, mode, Some(&choice), None).is_ok(), id == here);
            assert_eq!(store.check_turn_mode(PARENT, None, Some(&choice), None).is_ok(), !bash && id == here,
                "reprise sans mode explicite, bash={bash}, modèle={id}");
        }
        // La file reçoit un choix vide pour une correction, avant le passage en vol.
        let empty = TurnChoice::default();
        for id in [other, here] {
            let meta = store.meta.entry(PARENT.into()).or_default();
            (meta.engine, meta.model) = (Some("opencode".into()), Some(id.into()));
            assert_eq!(store.check_turn_mode(PARENT, mode, Some(&empty), None).is_ok(), id == here);
            assert!(store.check_turn_mode(PARENT, mode, Some(&empty), Some("opencode")).is_ok(), "autre compte");
        }
        store.models.insert("opencode".into(), vec![]);
        assert!(allowed(&store, None));
        assert!(!allowed(&store, Some(other)));
        assert!(store.check_mode(mode, "claude", None, Some("claude-haiku-5-5")).is_ok());
    }
}

#[test]
fn dev_286_opencode_la_relecture_du_fil_precede_le_choix_par_defaut() {
    for (bash, here, old) in [(true, BASH_MODEL, KERNEL_MODEL), (false, KERNEL_MODEL, BASH_MODEL)] {
        let mut s = worker();
        s.bash = bash;
        s.bash_composer = true;
        let task = s.tasks.get_mut(PARENT).unwrap();
        task.engine = "opencode".into();
        task.instance = "opencode".into();
        task.state = TaskState::Closed;
        let target = task.clone();
        let mut journal = announced(PARENT);
        journal[1].payload = json!({"engine":"opencode","model":old}).as_object().unwrap().clone();
        s.rt.mode_reads.insert(PARENT.into(), 5);
        let waiting = s.opencode_read_notice(PARENT).unwrap();
        s.rt.mode_reads.remove(PARENT);
        // Une lecture en échec ne prouve pas l'absence de préférence.
        let unavailable = s.opencode_read_notice(PARENT).unwrap();
        assert_ne!(waiting, unavailable);
        assert!(!s.apply_mode(&target, &announced(ID)));
        assert_eq!(s.opencode_read_notice(PARENT), Some(unavailable));
        assert!(s.apply_mode(&target, &journal));
        assert_eq!(s.opencode_read_notice(PARENT), None);
        assert_eq!(s.task_choice(PARENT).model.as_deref(), Some(old));
        // Un choix de l'autre fenêtre fait foi, même si le journal arrive ensuite.
        s.meta.get_mut(PARENT).unwrap().model = Some(here.into());
        assert!(!s.apply_mode(&target, &journal));
        assert_eq!(s.task_choice(PARENT).model.as_deref(), Some(here));
        s.meta.get_mut(PARENT).unwrap().model = None;
        s.apply_mode(&target, &journal[..1]);
        assert_eq!(s.opencode_read_notice(PARENT), None, "aucun modèle choisi dans ce fil");
        journal[1].kind = "engine.opencode.model_not_restored".into();
        s.apply_mode(&target, &journal);
        assert!(s.opencode_read_notice(PARENT).is_some());
        s.forget_engine_choice(PARENT);
        assert!(!s.rt.opencode_reads.contains_key(PARENT));
    }
}

#[test]
fn dev_286_opencode_les_relectures_du_prochain_moteur_ne_se_confondent_pas() {
    let mut s = worker();
    s.rt.generation = 12;
    let engine = "opencode";
    s.engine_choice.insert(PARENT.into(), EngineChoice { engine: engine.into(), ..Default::default() });
    let mut journal = announced(PARENT);
    journal[1].payload = json!({"engine":engine,"model":KERNEL_MODEL}).as_object().unwrap().clone();
    let a = Some(s.begin_opencode_pick(PARENT));
    let b = Some(s.begin_opencode_pick(PARENT));
    assert!(!s.finish_engine_model(PARENT, engine, 11, b, Some(journal.clone())));
    assert!(!s.finish_engine_model(PARENT, engine, 12, a, Some(journal.clone())));
    assert_eq!(s.task_choice(PARENT).model, None);
    let loading = s.opencode_read_notice(PARENT).unwrap();
    assert!(s.finish_engine_model(PARENT, engine, 12, b, None));
    assert_ne!(s.opencode_read_notice(PARENT).unwrap(), loading);
    assert!(!s.finish_engine_model(PARENT, engine, 12, b, Some(journal.clone())));
    let c = Some(s.begin_opencode_pick(PARENT));
    assert!(s.finish_engine_model(PARENT, engine, 12, c, Some(announced(ID))));
    assert!(s.opencode_read_notice(PARENT).is_some());
    let d = Some(s.begin_opencode_pick(PARENT));
    assert!(s.finish_engine_model(PARENT, engine, 12, d, Some(Vec::new())));
    assert_eq!(s.opencode_read_notice(PARENT), None);
    let e = Some(s.begin_opencode_pick(PARENT));
    assert!(s.finish_engine_model(PARENT, engine, 12, e, Some(journal.clone())));
    assert_eq!(s.task_choice(PARENT).model.as_deref(), Some(KERNEL_MODEL));
    let f = Some(s.begin_opencode_pick(PARENT));
    assert!(s.choose_for_engine(PARENT, &TurnChoice { model: Some(BASH_MODEL.into()), ..Default::default() }));
    assert!(!s.finish_engine_model(PARENT, engine, 12, f, Some(journal.clone())));
    assert_eq!(s.task_choice(PARENT).model.as_deref(), Some(BASH_MODEL));
    let g = Some(s.begin_opencode_pick(PARENT));
    s.forget_engine_choice(PARENT);
    assert!(!s.finish_engine_model(PARENT, engine, 12, g, Some(journal)));
    assert!(!s.rt.opencode_reads.contains_key(PARENT));
}

fn worker() -> AgentsStore {
    let mut store = AgentsStore::empty();
    for id in [PARENT, ID] {
        store.tasks.insert(id.into(), TaskView {
            task_id: id.into(), engine: "claude".into(), instance: "claude".into(),
            repo: format!("/dossier/{id}"), state: TaskState::Running, account: None, isolation: None, error: None,
        });
    }
    store
}

fn announced(id: &str) -> Vec<JournalEvent> {
    let event = |seq, kind: &str, data: Value| JournalEvent {
        task_id: id.into(), seq, ts_ms: seq, turn: None,
        kind: kind.into(), payload: data.as_object().unwrap().clone(),
    };
    vec![
        event(340, "task.created", json!({"permissionMode":"auto"})),
        event(372, "task.model_selected", json!({"engine":"claude","model":"claude-haiku-5-5"})),
    ]
}

#[test]
fn dev_213_modele_du_travailleur_apres_son_premier_tour() {
    let mut s = worker();
    let task = s.tasks[ID].clone();
    let journal = announced(ID);
    assert!(s.apply_mode(&task, &journal[..1]));
    assert!(s.task_choice(ID).model.is_none());
    assert!(s.worker_model_missing(ID));
    assert!(s.apply_mode(&task, &journal));
    assert_eq!(s.task_choice(ID).model.as_deref(), Some("claude-haiku-5-5"));
    assert!(!s.worker_model_missing(ID));
    assert!(s.task_choice(PARENT).model.is_none());
    assert!(!s.worker_model_missing(PARENT));
}

#[test]
fn dev_213_une_reponse_tardive_ne_change_pas_de_cible() {
    for field in ["engine", "instance", "compte", "dossier", "suppression", "autre fil"] {
        let mut s = worker();
        let task = s.tasks[ID].clone();
        let view = s.tasks.get_mut(ID).unwrap();
        let mut journal = announced(ID);
        match field {
            "engine" => view.engine = "codex".into(),
            "instance" => view.instance = "nouvelle".into(),
            "compte" => view.account = Some("autre".into()),
            "dossier" => view.repo = "/nouveau".into(),
            "suppression" => { s.tasks.shift_remove(ID); }
            _ => journal = announced(PARENT),
        }
        assert!(!s.apply_mode(&task, &journal), "{field}");
        assert!(!s.meta.contains_key(ID));
    }
}

#[test]
fn dev_213_les_reglages_explicites_restent_prioritaires() {
    let mut s = worker();
    let task = s.tasks[ID].clone();
    s.meta.insert(ID.into(), TaskMeta {
        model: Some("sonnet".into()), effort: Some("low".into()), fast: Some("fast".into()),
        ..Default::default()
    });
    let selected = s.task_choice(ID);
    assert!(!s.worker_model_missing(ID));
    assert!(s.apply_mode(&task, &announced(ID)));
    assert_eq!(s.task_choice(ID), selected);
    let meta = s.meta.get_mut(ID).unwrap();
    meta.model = None;
    assert!(s.apply_mode(&task, &announced(ID)));
    assert_eq!(s.task_choice(ID).effort, selected.effort);
    assert_eq!(s.task_choice(ID).fast, selected.fast);
}

#[test]
fn dev_213_un_moteur_non_identifie_attend_la_liste_des_travailleurs() {
    let mut s = worker();
    let task = s.tasks.get_mut(ID).unwrap();
    task.engine.clear();
    assert!(!s.worker_model_missing(ID));
    s.tasks.get_mut(ID).unwrap().engine = "claude".into();
    assert!(s.worker_model_missing(ID));
    s.meta.insert(ID.into(), TaskMeta {
        engine: Some("codex".into()), model: Some("ancien".into()), effort: Some("high".into()),
        ..Default::default()
    });
    assert!(s.worker_model_missing(ID));
    let task = s.tasks[ID].clone();
    assert!(s.apply_mode(&task, &announced(ID)));
    assert_eq!(s.task_choice(ID).model.as_deref(), Some("claude-haiku-5-5"));
    assert!(s.task_choice(ID).effort.is_none());
}
