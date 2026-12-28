//! Ce que les tests DOM de la palette, de la barre latérale, de la liste des sessions et de
//! « Ajouter un projet » vérifiaient sur le store (sans vue), et le reste de `store.test.ts` :
//! réglages et moteurs, activité, Stop d'un harness ancien, perte du lien, écran lu pendant la
//! connexion, archive ramenée par une décision.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gpui_kit::{Entity, Task, TestAppContext};
use parking_lot::Mutex;
use serde_json::Value;

use super::common::*;
use crate::harness::mock::{MockHarness, MockOptions, Override};
use crate::harness::*;
use crate::palette::{PaletteAction, PaletteInput, PaletteSession, palette_rows};
use crate::search::session_texts;
use crate::session_list::list_ids;
use crate::settings::pages::{NamedPage, SettingsPage};
use crate::sidebar::{DeleteContext, DeleteStep, DeleteSessionsForm, ProjectTarget};
use crate::store::*;
use crate::usage::UsageTarget;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(s, cx, |s, cx| s.connect(cx));
    settle(s, cx);
    t.await;
    settle(s, cx);
}

async fn connected(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let s = fresh(cx);
    connect(&s, cx).await;
    s
}

/// Un harness d'avant l'annonce de `rpcProtocol` : son arrêt passe par la notification
/// « Relancer » (en RPC 4, la barre de titre le porte seule).
async fn connected_unannounced(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let s = fresh_with(cx, MockOptions { rpc_protocol: None, ..MockOptions::instant() });
    connect(&s, cx).await;
    s
}

async fn run<T: 'static>(s: &Entity<AgentsStore>, cx: &mut TestAppContext, task: Task<T>) -> T {
    settle(s, cx);
    let out = task.await;
    settle(s, cx);
    out
}

/// Une tâche démarrée ; son premier tour n'est pas encore joué.
/// Une tâche dont le premier tour s'arrête sur une approbation.
async fn asking_task(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    mock(cx).confirm_next();
    new_task(s, cx, PermissionMode::Auto).await
}

async fn new_task(s: &Entity<AgentsStore>, cx: &mut TestAppContext, mode: PermissionMode) -> String {
    let t = act(s, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                placement: Some(Placement::Worktree),
                mode: Some(mode),
                consigne: "Corrige le filtre des sessions fermées.".into(),
                ..Default::default()
            },
            cx,
        )
    });
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    cx.run_until_parked();
    id
}

fn engine_page(id: &str) -> SettingsPage {
    SettingsPage::Engine(id.into())
}

// ---------- réglages (store.test.ts) ----------

// « réglages : Échap revient d'un moteur à la liste, puis referme »
#[gpui_kit::test]
async fn echap_revient_d_un_moteur_puis_referme(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { fixtures: true, ..MockOptions::instant() });
    connect(&s, cx).await;
    let first = read(&s, cx, |s| s.tasks.keys().next().cloned()).expect("tâche de démonstration");
    act(&s, cx, |s, cx| s.open_session(&first, false, cx));
    let work = read(&s, cx, |s| s.view);
    assert_eq!(work, View::Sessions);
    act(&s, cx, |s, cx| {
        s.open_settings(Some(engine_page("claude")), cx);
        s.settings_back(cx);
    });
    assert_eq!(read(&s, cx, |s| (s.view, s.settings_page.clone())), (View::Settings, SettingsPage::Named(NamedPage::Engines)));
    act(&s, cx, |s, cx| s.settings_back(cx));
    assert_eq!(read(&s, cx, |s| s.view), work);
    // Hors des réglages : rien.
    act(&s, cx, |s, cx| s.settings_back(cx));
    assert_eq!(read(&s, cx, |s| s.view), work);
}

// « réglages : un moteur disparu du harness renvoie à la liste »
#[gpui_kit::test]
async fn moteur_disparu_renvoie_a_la_liste(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, _| {
        s.view = View::Settings;
        s.settings_page = engine_page("disparu");
    });
    connect(&s, cx).await;
    assert!(read(&s, cx, |s| !s.engines.is_empty()));
    assert_eq!(read(&s, cx, |s| s.settings_page.clone()), SettingsPage::Named(NamedPage::Engines));
    // Un moteur encore proposé garde sa page.
    act(&s, cx, |s, cx| {
        s.show_settings_page(engine_page("claude"), cx);
        s.disconnect(cx);
    });
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.settings_page.clone()), engine_page("claude"));
}

// ---------- activité et journal ----------

// « lot 5 : l'activité garde la demande et la fin du tour ; le journal du mock garde la décision »
#[gpui_kit::test]
async fn activite_et_journal_de_la_decision(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle(&s, cx);
    let card = read(&s, cx, |s| s.cards.values().next().cloned()).expect("carte");
    let t = act(&s, cx, |s, cx| s.answer(&card.id, AnswerDecision::Allow, Scope::Task, cx));
    run(&s, cx, t).await;
    assert_eq!(
        read(&s, cx, |s| s.activity.iter().map(|a| (a.kind.as_str().to_string(), a.task_id.clone())).collect::<Vec<_>>()),
        vec![("idle".to_string(), id.clone()), ("card".to_string(), id.clone())]
    );
    let client = cx.update(harness_client);
    let journal = |call: JournalCall| MockHarness::block_on(client.journal(call)).expect("journal");
    let decided = journal(JournalCall { limit: 100, kind: Some("permission.decided".into()), ..Default::default() });
    assert_eq!(
        decided.iter().map(|e| (e.task_id.clone(), e.payload["by"].clone(), e.payload["scope"].clone(), e.payload["cardId"].clone())).collect::<Vec<_>>(),
        vec![(id.clone(), Value::from("human"), Value::from("task"), Value::from(card.id.clone()))]
    );
    // Tous les événements, le plus récent d'abord, une page avant un `seq`.
    let all = journal(JournalCall { limit: 100, ..Default::default() });
    assert!(all.len() > 3);
    assert!(all.windows(2).all(|w| w[1].seq < w[0].seq));
    assert!(all.iter().any(|e| e.kind == "turn.started"));
    let older = journal(JournalCall { limit: 2, before_seq: Some(all[1].seq), ..Default::default() });
    assert_eq!(older.iter().map(|e| e.seq).collect::<Vec<_>>(), all[2..4].iter().map(|e| e.seq).collect::<Vec<_>>());
    assert!(journal(JournalCall { limit: 100, task_id: Some("desk-autre-000".into()), ..Default::default() }).is_empty());
    // L'activité survit à une perte du lien.
    act(&s, cx, |s, cx| s.disconnect(cx));
    assert_eq!(read(&s, cx, |s| s.activity.len()), 2);
}

// « Stop face à un harness d'avant harness_stop : repli sur harness_interrupt, sans erreur affichée »
#[gpui_kit::test]
async fn stop_d_un_harness_ancien(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle(&s, cx);
    let m = mock(cx);
    let calls: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let refusal: Arc<Mutex<String>> = Arc::new(Mutex::new("méthode inconnue : harness_stop".into()));
    let (c, r) = (calls.clone(), refusal.clone());
    let stop: Override = Arc::new(move |_, _| {
        c.lock().push("stop");
        let e = r.lock().clone();
        Box::pin(async move { Err(e) })
    });
    let c = calls.clone();
    let interrupt: Override = Arc::new(move |params, m: &MockHarness| {
        c.lock().push("interrupt");
        m.real_call("harness_interrupt", params)
    });
    m.set_override("harness_stop", Some(stop));
    m.set_override("harness_interrupt", Some(interrupt));
    let t = act(&s, cx, |s, cx| s.stop(&id, cx));
    run(&s, cx, t).await;
    assert_eq!(*calls.lock(), ["stop", "interrupt"]);
    assert_eq!(last_error(cx), None);
    assert!(read(&s, cx, |s| s.cards.is_empty()));
    // Une autre erreur n'entraîne pas de repli : elle s'affiche.
    calls.lock().clear();
    *refusal.lock() = "tâche desk-x inconnue dans cette fenêtre de l'app".into();
    let t = act(&s, cx, |s, cx| s.stop(&id, cx));
    run(&s, cx, t).await;
    assert_eq!(*calls.lock(), ["stop"]);
    assert!(last_error(cx).is_some_and(|e| e.contains("inconnue dans cette fenêtre")));
}

// « AC-1.5 : … un arrêt du daemon le dit, retire l'usage » (usage retiré, tâches gardées)
#[gpui_kit::test]
async fn arret_du_daemon_retire_l_usage(cx: &mut TestAppContext) {
    let s = connected_unannounced(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle(&s, cx);
    let target = UsageTarget { provider: "claude".into(), account: None, instance: None };
    let t = act(&s, cx, |s, cx| s.load_usage(target, true, cx));
    run(&s, cx, t).await;
    assert!(read(&s, cx, |s| !s.usage.is_empty()));
    mock(cx).lose_harness();
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Lost { reason: harness_stopped().into(), attempts: None });
    assert!(read(&s, cx, |s| s.usage.is_empty()));
    // Les tâches restent affichées.
    assert!(read(&s, cx, |s| s.tasks.contains_key(&id)));
    let (_, label, toast) = last_toast(cx).expect("notification");
    assert_eq!(label.as_deref(), Some("Restart"));
    cx.update(|cx| crate::toasts::activate_toast(cx, toast));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    assert!(read(&s, cx, |s| s.tasks.contains_key(&id)));
}

// Changer de canal sur « Aucun harness installé » relance la connexion, donc l'installation
// depuis le nouveau canal, comme « Réessayer » ; un harness connecté ne se reconnecte pas.
#[gpui_kit::test]
async fn changer_de_canal_relance_l_installation(cx: &mut TestAppContext) {
    use crate::harness::update::{Channel, HarnessUpdateModel};
    let s = connected(cx).await;
    let generation = |s: &Entity<AgentsStore>, cx: &mut TestAppContext| read(s, cx, |s| s.rt.generation);
    let before = generation(&s, cx);
    cx.update(|cx| HarnessUpdateModel::set_channel(Channel::Latest, cx));
    settle(&s, cx);
    assert_eq!((generation(&s, cx), read(&s, cx, |s| s.link.clone())), (before, HarnessLink::Ready));
    // Le canal n'a aucune version : le lien est perdu faute de paquet.
    act(&s, cx, |s, cx| s.lose(crate::harness::core::NO_RELEASE.into(), Some(1), cx));
    let lost = generation(&s, cx);
    // Le même canal reposé ne relance rien.
    cx.update(|cx| HarnessUpdateModel::set_channel(Channel::Latest, cx));
    settle(&s, cx);
    assert_eq!(generation(&s, cx), lost);
    assert!(read(&s, cx, |s| s.link.missing_package()));
    // L'autre canal : nouvelle connexion, sans clic sur « Réessayer ».
    cx.update(|cx| HarnessUpdateModel::set_channel(Channel::Stable, cx));
    settle(&s, cx);
    assert!(generation(&s, cx) > lost);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
}

// « le harness de nouveau prêt (réabonné sans passer par le bouton, après l'installation d'un
// paquet par exemple) : la notification d'échec « Relancer » part, même survolée »
#[gpui_kit::test]
async fn harness_pret_retire_la_notification_d_echec(cx: &mut TestAppContext) {
    let s = connected_unannounced(cx).await;
    mock(cx).lose_harness();
    settle(&s, cx);
    let (_, label, _) = last_toast(cx).expect("notification");
    assert_eq!(label.as_deref(), Some("Restart"));
    // Survolée, son échéance s'arrête : seul le retour du harness peut la retirer.
    cx.update(|cx| crate::toasts::ToastsStore::global(cx).update(cx, |t, cx| t.set_attention(Some(true), None, cx)));
    let t = act(&s, cx, |s, cx| s.connect(cx));
    run(&s, cx, t).await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    assert_eq!(last_toast(cx), None);
}

// « un écran lu pendant la connexion ne garde pas son refus : prêt, il se relit »
#[gpui_kit::test]
async fn ecran_lu_pendant_la_connexion(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let m = MockHarness::new(MockOptions::instant());
    // Comme le vrai harness : aucun appel n'aboutit tant que l'abonnement n'a pas lancé le daemon.
    let subscribed = Arc::new(AtomicBool::new(false));
    let sub = subscribed.clone();
    let read_trust: Override = Arc::new(move |params, m: &MockHarness| {
        if !sub.load(Ordering::SeqCst) {
            return Box::pin(async { Err("termorcharness s'est arrêté : relance-le".to_string()) });
        }
        m.real_call("harness_trusted_projects", params)
    });
    m.set_override("harness_trusted_projects", Some(read_trust));
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    let gate = Arc::new(Mutex::new(Some(rx)));
    let sub = subscribed.clone();
    let hook: SubscribeHook = Arc::new(move |_, sink, mock| {
        let rx = gate.lock().take();
        let mock = mock.clone();
        let sub = sub.clone();
        Box::pin(async move {
            if let Some(rx) = rx {
                let _ = rx.await;
            }
            sub.store(true, Ordering::SeqCst);
            mock.subscribe(sink).await
        })
    });
    install(cx, Wrapped { mock: m, subscribe: hook, calls: Arc::new(AtomicUsize::new(0)) });
    let connecting = act(&s, cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    let t = act(&s, cx, |s, cx| s.load_trust(false, cx));
    cx.run_until_parked();
    t.await;
    assert!(read(&s, cx, |s| s.trust.error.is_some()));
    let _ = tx.send(());
    settle(&s, cx);
    connecting.await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.trust.error.clone()), None);
    let t = act(&s, cx, |s, cx| s.load_trust(false, cx));
    run(&s, cx, t).await;
    assert!(read(&s, cx, |s| s.trust.projects.is_some()));
}

// « archiver : une décision demandée ensuite ramène la session (une attente n'est jamais cachée) »
#[gpui_kit::test]
async fn decision_demandee_ramene_la_session(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    assert!(act(&s, cx, |s, cx| s.archive_session(&id, cx)));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.cards.values().any(|c| c.task_id == id)));
    assert!(read(&s, cx, |s| !s.catalog.contains_key(&id)));
}

// ---------- palette (AgentsPalette.test.ts) ----------

fn with_three(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, _| {
        for id in [A, B, C] {
            s.tasks.insert(id.into(), view(id));
        }
        s.catalog = crate::catalog::set_title(&s.catalog, A, Some("Réglage du filtre"));
        s.catalog = crate::catalog::set_title(&s.catalog, B, Some("Panier"));
        s.catalog = crate::catalog::set_title(&s.catalog, C, Some("Vieille piste"));
        s.catalog = crate::catalog::set_archived(&s.catalog, C, Some(1));
    });
}

/// Les lignes de la palette lues dans le store, comme à son ouverture.
fn palette(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Vec<crate::palette::PaletteRow> {
    read(s, cx, |s| {
        let tasks: Vec<TaskView> = s.tasks.values().filter(|t| !crate::catalog::is_side(&s.catalog, &t.task_id)).cloned().collect();
        let ordered = crate::derive::by_activity(&tasks, |id| s.logs.get(id).map(|l| l.entries.as_slice()));
        palette_rows(&PaletteInput {
            sessions: ordered
                .into_iter()
                .map(|t| {
                    let id = t.task_id.clone();
                    let title = s.title_of(&id);
                    let texts = session_texts(&t, &title, s.logs.get(&id).map(|l| l.entries.as_slice()))[1..].to_vec();
                    PaletteSession { archived: crate::catalog::is_archived(&s.catalog, &id), waiting: s.waiting(&id), current: false, unread: false, task: t, title, texts }
                })
                .collect(),
            nav_open: s.nav_open,
            context_open: s.context_open,
            hidden_pages: s.hidden_settings_pages(),
            grouping: None,
        })
    })
}

fn run_palette(s: &Entity<AgentsStore>, cx: &mut TestAppContext, action: PaletteAction) {
    act(s, cx, |s, cx| {
        s.set_palette_open(false, cx);
        match action {
            PaletteAction::OpenSession(id) => s.open_session(&id, false, cx),
            PaletteAction::OpenSettings(page) => s.open_settings(Some(SettingsPage::Named(page)), cx),
            other => panic!("action inattendue : {other:?}"),
        }
    });
}

// « recherche … ; Entrée ouvre » et « une page des réglages s'ouvre » : sur le store
#[gpui_kit::test]
fn palette_ouvre_une_session_et_une_page(cx: &mut TestAppContext) {
    let s = fresh(cx);
    with_three(&s, cx);
    act(&s, cx, |s, cx| s.set_palette_open(true, cx));
    let rows = palette(&s, cx);
    let found = crate::palette::found(&rows, "filtre");
    run_palette(&s, cx, found[0].action.clone());
    assert_eq!(read(&s, cx, |s| (s.palette_open, s.panes.clone())), (false, vec![A.to_string()]));
    let found = crate::palette::found(&rows, "mcp");
    run_palette(&s, cx, found[0].action.clone());
    assert_eq!(read(&s, cx, |s| (s.view, s.settings_page.clone())), (View::Settings, SettingsPage::Named(NamedPage::Mcp)));
}

// ---------- barre latérale (AgentsSidebar.test.ts) ----------

fn sidebar_store(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let s = fresh(cx);
    act(&s, cx, |s, _| {
        s.tasks.insert(A.into(), view(A));
        s.tasks.insert(B.into(), view(B));
        let mut c = view(C);
        c.repo = format!("C:/data/sessions/{C}");
        s.tasks.insert(C.into(), c);
        s.catalog = crate::catalog::set_archived(&crate::catalog::set_title(&s.catalog, B, Some("Rangée")), B, Some(5));
        s.projects = vec!["D:/Neuf".into()];
    });
    s
}

fn shown(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Vec<String> {
    read(s, cx, |s| {
        let listed: Vec<TaskView> = s.listed_tasks().into_iter().cloned().collect();
        list_ids(
            &listed,
            |id| s.logs.get(id).map(|l| l.entries.as_slice()),
            &s.catalog,
            &s.session_query,
            &s.project_filter,
            |id| s.title_of(id),
            |id| s.coordinator_in(id),
        )
    })
}

// « AC-2.1 : le champ cherche sans accents ni casse ; Échap l'efface » et « le filtre … plusieurs se cochent »
#[gpui_kit::test]
fn recherche_et_filtre_de_la_barre(cx: &mut TestAppContext) {
    let s = sidebar_store(cx);
    act(&s, cx, |s, cx| s.set_session_query("NO project", cx));
    assert_eq!(shown(&s, cx), [C]);
    act(&s, cx, |s, cx| s.set_session_query("", cx));
    assert_eq!(shown(&s, cx), [C, A]);
    act(&s, cx, |s, cx| s.toggle_project_filter(Some("c:/projets/inser"), cx));
    assert_eq!(shown(&s, cx), [A]);
    act(&s, cx, |s, cx| s.toggle_project_filter(Some(""), cx));
    assert_eq!(shown(&s, cx), [C, A]);
}

// « AC-2.4 : supprimer un projet depuis le filtre : … arrêt au premier refus, « Réessayer » finit »
#[gpui_kit::test]
async fn supprimer_un_projet_depuis_le_filtre(cx: &mut TestAppContext) {
    let s = sidebar_store(cx);
    let m = mock(cx);
    let refuse: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(Some(A.to_string())));
    let r = refuse.clone();
    let delete: Override = Arc::new(move |params: Value, _| {
        let refused = r.lock().clone();
        Box::pin(async move {
            if params["taskId"].as_str() == refused.as_deref() {
                Err("tâche tenue par une autre opération".to_string())
            } else {
                Ok(Value::Null)
            }
        })
    });
    m.set_override("harness_delete", Some(delete));
    m.clear_calls();
    act(&s, cx, |s, cx| s.toggle_project_filter(Some("c:/projets/inser"), cx));
    let project = ProjectTarget { name: "inser".into(), path: Some("C:/Projets/inser".into()) };
    let mut form = DeleteSessionsForm::new(vec![B.into(), A.into()], Some(project), DeleteContext::default());
    form.typed = "inser".into();
    let DeleteStep::Delete(ids) = form.confirm() else { panic!("prêt") };
    let t = act(&s, cx, |s, cx| s.delete_sessions(ids, cx));
    let report = run(&s, cx, t).await;
    assert_eq!(report.deleted, [B]);
    assert!(form.finished(report.deleted, report.failed).is_none());
    assert_eq!(form.error_text(), Some(format!("Could not delete: “{A}”: tâche tenue par une autre opération")));
    *refuse.lock() = None;
    let DeleteStep::Delete(ids) = form.confirm() else { panic!("prêt") };
    assert_eq!(ids, [A]);
    let t = act(&s, cx, |s, cx| s.delete_sessions(ids, cx));
    let report = run(&s, cx, t).await;
    let end = form.finished(report.deleted, report.failed).expect("fini");
    let forget = end.forget_project.expect("projet");
    act(&s, cx, |s, cx| s.forget_project(forget.as_deref(), cx));
    assert_eq!(m.calls_to("harness_delete").len(), 3);
    assert!(read(&s, cx, |s| s.project_filter.is_empty()));
    assert_eq!(read(&s, cx, |s| s.tasks.keys().cloned().collect::<Vec<_>>()), [C]);
}

// « AC-2.4 : un projet ajouté sans session se retire, sans session à effacer »
#[gpui_kit::test]
fn projet_ajoute_sans_session_se_retire(cx: &mut TestAppContext) {
    let s = sidebar_store(cx);
    act(&s, cx, |s, cx| {
        s.toggle_project_filter(Some("d:/neuf"), cx);
        s.forget_project(Some("D:/Neuf"), cx);
    });
    assert!(read(&s, cx, |s| s.projects.is_empty() && s.project_filter.is_empty()));
}

// ---------- liste des sessions (SessionList.test.ts) ----------

fn list_store(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let s = fresh(cx);
    act(&s, cx, |s, _| {
        s.tasks.insert(A.into(), view(A));
        s.tasks.insert(B.into(), view(B));
    });
    s
}

// « lettres : P épingle (la carte passe en tête), U marque non lue, R renomme »
#[gpui_kit::test]
fn epingler_non_lue_renommer(cx: &mut TestAppContext) {
    let s = list_store(cx);
    assert_eq!(shown(&s, cx), [B, A]);
    act(&s, cx, |s, cx| s.pin_session(A, true, cx));
    assert_eq!(shown(&s, cx), [A, B]);
    act(&s, cx, |s, cx| s.mark_unread(A, cx));
    assert!(read(&s, cx, |s| s.catalog[A].unread));
    act(&s, cx, |s, cx| s.rename_session(A, Some("Nouveau titre"), cx));
    assert_eq!(read(&s, cx, |s| s.title_of(A)), "Nouveau titre");
    // Ouverte, elle n'est plus non lue.
    act(&s, cx, |s, cx| s.open_session(A, false, cx));
    assert!(read(&s, cx, |s| !s.catalog[A].unread));
}

// « A archive : la carte quitte la liste ; … grisé pour une session qui attend »
#[gpui_kit::test]
fn archiver_et_restaurer(cx: &mut TestAppContext) {
    let s = list_store(cx);
    assert!(act(&s, cx, |s, cx| s.archive_session(A, cx)));
    assert_eq!(shown(&s, cx), [B]);
    assert_eq!(read(&s, cx, |s| crate::catalog::archived_ids(&s.catalog, |id| s.tasks.contains_key(id))), [A]);
    act(&s, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Archived)), cx));
    assert_eq!(read(&s, cx, |s| (s.view, s.settings_page.clone())), (View::Settings, SettingsPage::Named(NamedPage::Archived)));
    act(&s, cx, |s, cx| s.restore_session(A, cx));
    assert_eq!(shown(&s, cx), [B, A]);
    act(&s, cx, |s, _| {
        s.cards.insert(
            "c1".into(),
            Card {
                root: None,
                id: "c1".into(),
                task_id: B.into(),
                turn: 1,
                kind: RequestKind::Tool,
                name: "run_code".into(),
                summary: "x".into(),
                input: Value::Null,
                groupable: true,
                taint: None,
                secret_request: None,
            },
        );
    });
    assert!(!act(&s, cx, |s, cx| s.archive_session(B, cx)));
}

// « AC-2.2 : le menu d'une sélection … archiver laisse en vue celle qui attend et le dit »
#[gpui_kit::test]
fn archiver_une_selection(cx: &mut TestAppContext) {
    let s = list_store(cx);
    act(&s, cx, |s, _| {
        s.tasks.insert(C.into(), view(C));
        s.cards.insert(
            "c1".into(),
            Card {
                root: None,
                id: "c1".into(),
                task_id: C.into(),
                turn: 1,
                kind: RequestKind::Tool,
                name: "run_code".into(),
                summary: "x".into(),
                input: Value::Null,
                groupable: true,
                taint: None,
                secret_request: None,
            },
        );
    });
    for id in [A, B, C] {
        act(&s, cx, |s, cx| s.pin_session(id, true, cx));
    }
    assert!(read(&s, cx, |s| s.catalog[A].pinned && s.catalog[C].pinned));
    let report = act(&s, cx, |s, cx| s.archive_sessions(&[C.into(), B.into(), A.into()], cx));
    assert_eq!((report.archived, report.waiting), (vec![B.to_string(), A.to_string()], vec![C.to_string()]));
    assert_eq!(shown(&s, cx), [C]);
    assert_eq!(last_toast(cx).map(|t| t.0).as_deref(), Some("2 sessions archived · 1 needs a decision and will stay visible"));
}

// « F duplique depuis le dernier checkpoint lu au journal » : la copie entre dans la liste
#[gpui_kit::test]
async fn dupliquer_ajoute_une_carte(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle(&s, cx);
    let t = act(&s, cx, |s, cx| s.last_checkpoint(&id, cx));
    let checkpoint = run(&s, cx, t).await.expect("checkpoint");
    let before = shown(&s, cx).len();
    let t = act(&s, cx, |s, cx| s.fork_session(&id, &checkpoint, cx));
    run(&s, cx, t).await.expect("copie");
    assert_eq!(shown(&s, cx).len(), before + 1);
}

// ---------- « Ajouter un projet » (AddProjectDialog.test.ts) ----------

// « parcourir : le dossier choisi devient un projet gardé, une nouvelle session s'ouvre dessus »
#[gpui_kit::test]
fn ajouter_un_projet_ouvre_une_session(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| s.set_adding_project(true, cx));
    let path = "D:\\Code\\atelier";
    act(&s, cx, |s, cx| {
        s.add_project(path, cx);
        s.set_adding_project(false, cx);
        s.new_session(Some(path.into()), cx);
    });
    assert_eq!(read(&s, cx, |s| (s.projects.clone(), s.draft_repo.clone(), s.adding_project)), (vec![path.to_string()], Some(path.to_string()), false));
}

// ---------- envoi instantané, mode changé pendant une approbation ----------

/// Les messages de l'utilisateur au transcript de `id`.
fn user_texts(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<String> {
    read(s, cx, |s| {
        s.logs
            .get(id)
            .map(|l| {
                l.entries
                    .iter()
                    .filter(|e| e.role == Role::User)
                    .flat_map(|e| e.content.iter())
                    .filter_map(|b| if let Block::Text { text } = b { Some(text.clone()) } else { None })
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn composed(text: &str, mode: Option<PermissionMode>) -> ComposedMessage {
    ComposedMessage { text: text.into(), mode, ..Default::default() }
}

// « l'envoi s'affiche dans la frame de l'appui : la bulle avant toute réponse du harness, puis
// remplacée par l'entrée du transcript, sans doublon »
#[gpui_kit::test]
async fn envoi_affiche_tout_de_suite(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
    // Synchrone : rien du harness n'a encore tourné.
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, composed("Et maintenant ?", None), cx)));
    let echo = read(&s, cx, |s| s.echoes.get(&id).cloned()).expect("écho dans la même frame");
    assert_eq!(echo.text, "Et maintenant ?");
    assert!(!user_texts(&s, cx, &id).iter().any(|t| t == "Et maintenant ?"));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.echoes.is_empty()), "l'entrée du transcript remplace l'écho");
    assert_eq!(user_texts(&s, cx, &id).iter().filter(|t| *t == "Et maintenant ?").count(), 1);
}

// « un envoi refusé par le harness quitte le fil : il revient au plateau de la file, jamais une
// bulle fantôme »
#[gpui_kit::test]
async fn envoi_refuse_retire_la_bulle(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle(&s, cx);
    let refuse: Override = Arc::new(|_, _| Box::pin(async { Err("harness occupé ailleurs".to_string()) }));
    mock(cx).set_override("harness_send", Some(refuse));
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, composed("Perdu ?", None), cx)));
    assert!(read(&s, cx, |s| s.echoes.contains_key(&id)));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.echoes.is_empty()));
    assert_eq!(read(&s, cx, |s| s.queues.get(&id).map(|q| q.items.iter().map(|m| m.text.clone()).collect::<Vec<_>>())), Some(vec!["Perdu ?".to_string()]));
}

// « une fin de tour sans l'entrée de l'utilisateur retire l'écho ; une entrée d'avant son départ
// ne le retire pas »
#[test]
fn un_echo_ne_reste_jamais() {
    use std::collections::HashMap;
    let echo = Echo { id: "m1".into(), text: "salut".into(), ts: 1, after_seq: 10, running_seen: false, switching: false };
    let mut echoes = HashMap::from([(A.to_string(), echo)]);
    let status = |state| Update::Status { task_id: A.into(), state, error: None };
    let entry = |seq, role| Update::Entries {
        task_id: A.into(),
        seq,
        entries: vec![Entry { v: 1, seq, ts_ms: 1, turn: None, role, message: None, content: vec![Block::text("x")], origin: None }],
    };
    // Un état fermé avant tout tour (la reprise n'a pas encore commencé) : l'écho reste.
    assert_eq!(settle_echo(&mut echoes, &status(TaskState::Idle)), None);
    assert_eq!(settle_echo(&mut echoes, &status(TaskState::Failed)), None);
    settle_echo(&mut echoes, &entry(9, Role::User));
    settle_echo(&mut echoes, &entry(11, Role::System));
    assert!(echoes.contains_key(A));
    settle_echo(&mut echoes, &status(TaskState::Running));
    assert_eq!(settle_echo(&mut echoes, &entry(12, Role::User)), None, "remplacé, pas perdu");
    assert!(echoes.is_empty());
    let mut echoes = HashMap::from([(A.to_string(), Echo { id: "m2".into(), text: "x".into(), ts: 1, after_seq: 0, running_seen: false, switching: false })]);
    settle_echo(&mut echoes, &status(TaskState::Running));
    let lost = settle_echo(&mut echoes, &status(TaskState::Failed));
    assert!(echoes.is_empty(), "un tour fini sans entrée de l'utilisateur ne laisse pas de bulle");
    assert_eq!(lost.map(|(id, e)| (id, e.text)), Some((A.to_string(), "x".to_string())), "son message est rendu");
}

/// Les cartes ouvertes de `id`.
fn cards_of(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<Card> {
    read(s, cx, |s| s.cards.values().filter(|c| c.task_id == id).cloned().collect())
}

// « passer à Yolo pendant qu'une approbation attend : elle est approuvée, celles du
// même tour aussi, le tour va au bout ; le mode part avec le message suivant »
#[gpui_kit::test]
async fn bypass_pendant_une_approbation_debloque_le_tour(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle(&s, cx);
    assert_eq!(cards_of(&s, cx, &id).len(), 1, "la cellule attend une carte");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
    act(&s, cx, |s, cx| s.choose_mode(&id, PermissionMode::Full, cx));
    settle(&s, cx);
    assert!(cards_of(&s, cx, &id).is_empty(), "plus aucune demande n'attend");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle, "le tour est allé au bout");
    // Rien n'est encore parti : le harness tient Auto, le choix attend le message suivant.
    assert_eq!(read(&s, cx, |s| (s.meta[&id].mode, s.mode_choice.get(&id).copied())), (Some(PermissionMode::Auto), Some(PermissionMode::Full)));
    let client = cx.update(harness_client);
    let decided = MockHarness::block_on(client.journal(JournalCall { limit: 100, kind: Some("permission.decided".into()), ..Default::default() })).expect("journal");
    assert!(!decided.is_empty() && decided.iter().all(|e| e.payload["scope"] == "once"), "une carte à la fois, jamais au-delà");
    // Le message suivant emporte le mode : le harness le tient, plus aucune carte.
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, composed("Continue.", Some(PermissionMode::Full)), cx)));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| (s.meta[&id].mode, s.mode_choice.get(&id).copied())), (Some(PermissionMode::Full), None));
    assert!(cards_of(&s, cx, &id).is_empty());
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
}

// « Yolo lève la carte ; Plan n'approuve rien ; revenir au mode tenu efface le choix »
#[gpui_kit::test]
async fn un_mode_plus_etroit_n_approuve_rien(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle(&s, cx);
    act(&s, cx, |s, cx| s.choose_mode(&id, PermissionMode::Plan, cx));
    settle(&s, cx);
    assert_eq!(cards_of(&s, cx, &id).len(), 1, "Plan : la demande reste affichée et attend");
    act(&s, cx, |s, cx| s.choose_mode(&id, PermissionMode::Auto, cx));
    assert!(read(&s, cx, |s| !s.mode_choice.contains_key(&id)));
    act(&s, cx, |s, cx| s.choose_mode(&id, PermissionMode::Full, cx));
    settle(&s, cx);
    assert!(cards_of(&s, cx, &id).is_empty());
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
}

// « une approbation par le mode que le harness refuse : la carte reste affichée, l'erreur est dite »
#[gpui_kit::test]
async fn approbation_par_le_mode_refusee(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle(&s, cx);
    let refuse: Override = Arc::new(|_, _| Box::pin(async { Err("carte inconnue".to_string()) }));
    mock(cx).set_override("harness_answer", Some(refuse));
    act(&s, cx, |s, cx| s.choose_mode(&id, PermissionMode::Full, cx));
    settle(&s, cx);
    assert_eq!(cards_of(&s, cx, &id).len(), 1, "jamais cachée tant qu'elle attend");
    assert!(last_error(cx).is_some_and(|e| e.contains("carte inconnue")));
}

// « une session que la fenêtre n'a pas démarrée : le sélecteur lit son mode au journal, jamais
// « Mode actuel » ; un changement de mode l'emporte sur celui de la création »
#[gpui_kit::test]
async fn le_mode_d_une_session_vient_du_journal(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let plan = new_task(&s, cx, PermissionMode::Plan).await;
    let auto = new_task(&s, cx, PermissionMode::Auto).await;
    settle(&s, cx);
    assert!(act(&s, cx, |s, cx| s.queue_message(&auto, composed("Plus large.", Some(PermissionMode::Full)), cx)));
    settle(&s, cx);
    // Comme après un redémarrage de la fenêtre : ni mode ni transcript connus.
    act(&s, cx, |s, _| {
        s.meta.clear();
        s.logs.clear();
    });
    for id in [&plan, &auto] {
        let t = act(&s, cx, |s, cx| s.load_transcript(id, true, cx));
        run(&s, cx, t).await;
    }
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| (s.meta[&plan].mode, s.meta[&auto].mode)), (Some(PermissionMode::Plan), Some(PermissionMode::Full)));
}

#[test]
fn mode_du_journal_meme_tronque() {
    let event = |seq, kind: &str, payload: Value| JournalEvent {
        seq,
        ts_ms: 0,
        task_id: A.into(),
        turn: None,
        kind: kind.into(),
        payload: payload.as_object().cloned().unwrap_or_default(),
    };
    let created = event(1, "task.created", serde_json::json!({ "permissionMode": "ask" }));
    assert_eq!(journaled_mode(std::slice::from_ref(&created)), Some(PermissionMode::Ask));
    let cut = event(1, "task.created", serde_json::json!({ "truncated": "{\"repo\":\"x\",\"permissionMode\":\"plan\",\"consigne\":\"lo" }));
    assert_eq!(journaled_mode(&[cut]), Some(PermissionMode::Plan));
    let changes = [event(3, "task.mode_changed", serde_json::json!({ "to": "auto" })), event(2, "task.mode_changed", serde_json::json!({ "to": "full" })), created];
    assert_eq!(journaled_mode(&changes), Some(PermissionMode::Auto));
    assert_eq!(journaled_mode(&[]), None);
}

// « B02 : depuis « Nouvelle session », la frame de l'appui montre la session : sa bulle, son
// titre (jamais l'id « desk-… »), un tour qui démarre ; puis le transcript prend le relais »
#[gpui_kit::test]
async fn nouvelle_session_affichee_tout_de_suite(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let task = NewTask { repo: None, engine: "claude".into(), mode: Some(PermissionMode::Auto), consigne: "e2e-B02 envoi instantané".into(), ..Default::default() };
    let (id, started) = act(&s, cx, |s, cx| s.begin_task(task, cx));
    // Synchrone : rien du harness n'a encore tourné (pas même le dossier de session).
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Starting);
    assert_eq!(read(&s, cx, |s| s.echoes.get(&id).map(|e| e.text.clone())), Some("e2e-B02 envoi instantané".into()));
    assert_eq!(read(&s, cx, |s| s.title_of(&id)), "e2e-B02 envoi instantané");
    assert!(read(&s, cx, |s| crate::derive::is_loose(&id, &s.tasks[&id].repo)), "sans projet dès la première frame");
    assert_eq!(run(&s, cx, started).await, Some(id.clone()));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.echoes.is_empty()));
    assert_eq!(user_texts(&s, cx, &id), ["e2e-B02 envoi instantané"]);
    assert_eq!(read(&s, cx, |s| s.title_of(&id)), "e2e-B02 envoi instantané");
    assert!(read(&s, cx, |s| !s.tasks[&id].repo.is_empty()), "le dossier du harness remplace le provisoire");
}

// « un démarrage refusé retire la session provisoire, son écho et son volet »
#[gpui_kit::test]
async fn demarrage_refuse_retire_la_session(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let refuse: Override = Arc::new(|_, _| Box::pin(async { Err("moteur indisponible".to_string()) }));
    mock(cx).set_override("harness_start", Some(refuse));
    let task = NewTask { repo: None, engine: "claude".into(), consigne: "Refusé ?".into(), ..Default::default() };
    let (id, started) = act(&s, cx, |s, cx| s.begin_task(task, cx));
    act(&s, cx, |s, cx| s.open_session(&id, false, cx));
    assert_eq!(read(&s, cx, |s| s.panes.clone()), vec![id.clone()]);
    assert_eq!(run(&s, cx, started).await, None);
    assert!(read(&s, cx, |s| !s.tasks.contains_key(&id) && !s.echoes.contains_key(&id) && s.panes.is_empty()));
    assert!(last_error(cx).is_some_and(|e| e.contains("moteur indisponible")));
}

// « B03 : Échap pendant le démarrage : l'arrêt attend que le harness ait le message, sans erreur »
#[gpui_kit::test]
async fn arret_pendant_le_demarrage(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let task = NewTask { repo: None, engine: "claude".into(), mode: Some(PermissionMode::Auto), consigne: "Arrête-moi.".into(), ..Default::default() };
    mock(cx).confirm_next();
    let (id, started) = act(&s, cx, |s, cx| s.begin_task(task, cx));
    let stop = act(&s, cx, |s, cx| s.stop(&id, cx));
    run(&s, cx, stop).await;
    assert_eq!(run(&s, cx, started).await, Some(id.clone()));
    settle(&s, cx);
    assert!(errors(cx).is_empty(), "{:?}", errors(cx));
    assert_ne!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running, "le tour démarré a été arrêté");
    assert!(cards_of(&s, cx, &id).is_empty());
    // Comme Claude Code : le message reste dans le fil, vrai (au transcript), puis « Tour
    // arrêté » ; le titre est le message, le champ reste vide.
    assert_eq!(user_texts(&s, cx, &id), ["Arrête-moi."]);
    let stopped = read(&s, cx, |s| {
        s.logs[&id].entries.iter().flat_map(|e| e.content.iter()).any(|b| matches!(b, Block::Notice { kind, .. } if kind == "turn.failed"))
    });
    assert!(stopped, "le tour a été arrêté après avoir pris le message");
    assert_eq!(read(&s, cx, |s| s.title_of(&id)), "Arrête-moi.");
    let draft = cx.update(|cx| crate::compose::drafts::DraftsStore::global(cx).read(cx).draft(&id));
    assert!(draft.text.is_empty());
    assert!(read(&s, cx, |s| s.echoes.is_empty()));
}

// « Échap juste après Entrée dans une session ouverte : le message reste dans le fil, puis le tour
// s'arrête ; rien ne revient au champ »
#[gpui_kit::test]
async fn arret_juste_apres_l_envoi(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
    act(&s, cx, |s, cx| {
        assert!(s.queue_message(&id, composed("Puis arrête.", None), cx));
        s.stop(&id, cx).detach();
    });
    settle(&s, cx);
    assert!(user_texts(&s, cx, &id).iter().any(|t| t == "Puis arrête."));
    assert_eq!(read(&s, cx, |s| s.tasks[&id].error.clone()).map(|e| e.contains("arrêté")), Some(true));
    let draft = cx.update(|cx| crate::compose::drafts::DraftsStore::global(cx).read(cx).draft(&id));
    assert!(draft.text.is_empty());
    assert!(errors(cx).is_empty(), "{:?}", errors(cx));
}

// « après un redémarrage d'inser, le sélecteur dit le modèle de la session (lu au journal), pas
// « Modèle » ; le dernier choisi l'emporte sur celui du démarrage »
#[gpui_kit::test]
async fn le_modele_d_une_session_vient_du_journal(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let t = act(&s, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                mode: Some(PermissionMode::Auto),
                model: Some("claude-opus-5-5".into()),
                effort: Some("max".into()),
                consigne: "Premier tour.".into(),
                ..Default::default()
            },
            cx,
        )
    });
    let id = run(&s, cx, t).await.expect("démarrée");
    settle(&s, cx);
    let choice = TurnChoice { model: Some("claude-sonnet-5".into()), effort: Some("low".into()), fast: None };
    let sent = act(&s, cx, |s, cx| s.send(&id, "Ajoute un test.".into(), None, Some(choice), cx));
    assert!(run(&s, cx, sent).await);
    settle(&s, cx);
    act(&s, cx, |s, _| {
        s.meta.clear();
        s.logs.clear();
    });
    let t = act(&s, cx, |s, cx| s.load_transcript(&id, true, cx));
    run(&s, cx, t).await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| (s.meta[&id].model.clone(), s.meta[&id].effort.clone())), (Some("claude-sonnet-5".into()), Some("low".into())));
}

#[test]
fn modele_du_journal() {
    let event = |seq, kind: &str, payload: Value| JournalEvent {
        seq,
        ts_ms: 0,
        task_id: A.into(),
        turn: None,
        kind: kind.into(),
        payload: payload.as_object().cloned().unwrap_or_default(),
    };
    let events = [
        event(3, "turn.queued_by_user", serde_json::json!({ "consigne": "x", "model": null })),
        event(2, "turn.queued_by_user", serde_json::json!({ "model": { "model": "claude-sonnet-5", "effort": "low", "fast": null } })),
        event(1, "task.model_selected", serde_json::json!({ "engine": "claude", "model": "claude-opus-5-5", "effort": "max" })),
        event(4, "task.model_selected", serde_json::json!({ "engine": "codex", "model": "gpt-6.1-sol" })),
    ];
    let found = journaled_model(&events, "claude").expect("modèle");
    assert_eq!((found.model.as_str(), found.effort.as_deref()), ("claude-sonnet-5", Some("low")));
    assert_eq!(journaled_model(&events[2..3], "claude").map(|m| m.model), Some("claude-opus-5-5".into()));
    assert_eq!(journaled_model(&events[..1], "claude"), None);
    let mut history = events.to_vec();
    history.push(event(5, "engine.claude.model_not_restored", serde_json::json!({ "model": "claude-sonnet-5" })));
    assert_eq!(journaled_model(&history, "claude"), None);
    assert_eq!(journaled_model(&history, "codex").unwrap().model, "gpt-6.1-sol");
    history.insert(0, event(6, "task.model_selected", serde_json::json!({ "engine": "claude", "model": "claude-haiku-5-5" })));
    assert_eq!(journaled_model(&history, "claude").unwrap().model, "claude-haiku-5-5");
}

// Après une coupure, la barre de titre offre déjà « Relancer » au daemon RPC 2.
#[gpui_kit::test]
async fn une_seule_relance_pour_le_protocole_annonce(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { rpc_protocol: Some(2), ..MockOptions::instant() });
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.rpc_protocol), Some(2));
    mock(cx).lose_harness();
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Lost { reason: harness_stopped().into(), attempts: None });
    assert!(read(&s, cx, |s| s.rt.lost_toast.is_none()), "ne pas proposer deux fois la relance");
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    act(&s, cx, |s, cx| s.lose("Diagnostic".into(), None, cx));
    assert!(read(&s, cx, |s| s.rt.lost_toast.is_some()), "garder les diagnostics précis");
}

// « D06 / T01 : le harness s'arrête (ou est tué) en plein tour : plus de tour fantôme, le tour est
// marqué interrompu, ses demandes partent ; « Relancer » relit l'état vrai »
#[gpui_kit::test]
async fn perte_du_lien_en_plein_tour(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
    assert!(!cards_of(&s, cx, &id).is_empty());
    let before = user_texts(&s, cx, &id);
    // Une réponse en flux, que le harness n'aura jamais écrite.
    act(&s, cx, |s, cx| s.on_update(Update::Delta { task_id: id.clone(), kind: DeltaKind::Text, text: "un\ndeux\ntrente".into() }, cx));
    act(&s, cx, |s, cx| s.lose(harness_stopped().into(), None, cx));
    assert_eq!(read(&s, cx, |s| s.cut.get(&id).map(|c| c.text.clone())), Some("un\ndeux\ntrente".into()), "la partie reçue en flux reste");
    assert!(read(&s, cx, |s| s.logs[&id].delta.is_none()), "plus de réponse « en cours »");
    assert_eq!(read(&s, cx, |s| (s.tasks[&id].state, s.tasks[&id].error.clone())), (TaskState::Failed, Some(lost_turn().to_string())));
    assert!(cards_of(&s, cx, &id).is_empty(), "les demandes du harness parti ne restent pas");
    assert_eq!(user_texts(&s, cx, &id), before, "la partie déjà reçue reste");
    // « Relancer » : l'état vient du harness (ici, le harness simulé n'est pas mort).
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
}

// « P02 : un harness gelé est signalé « ne répond pas » ; il revient : le signal part seul »
#[gpui_kit::test]
async fn harness_qui_ne_repond_plus(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, _| s.liveness_ms = Some((10, 20)));
    connect(&s, cx).await;
    let m = mock(cx);
    // Une réponse lente mais dans le délai : rien.
    cx.executor().advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.unresponsive), None);
    let frozen: Override = Arc::new(|_, _| Box::pin(futures::future::pending()));
    m.set_override("harness_status", Some(frozen));
    cx.executor().advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    assert!(read(&s, cx, |s| s.unresponsive.is_some()));
    let shown = cx.update(|cx| crate::toasts::ToastsStore::global(cx).read(cx).items().iter().any(|t| t.text.contains("is not responding")));
    assert!(shown);
    m.set_override("harness_status", None);
    cx.executor().advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.unresponsive), None);
    let still = cx.update(|cx| crate::toasts::ToastsStore::global(cx).read(cx).items().iter().any(|t| t.text.contains("is not responding")));
    assert!(!still, "la notification part quand il répond");
}

// « T01 : après la perte du harness, écrire la suite le relance, et le message part (jamais
// « incertain » faute de lien) »
#[gpui_kit::test]
async fn ecrire_apres_la_perte_relance(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle(&s, cx);
    act(&s, cx, |s, cx| s.lose(harness_stopped().into(), None, cx));
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, composed("Et la suite ?", None), cx)));
    assert!(read(&s, cx, |s| s.queues.get(&id).is_some_and(|q| q.items.iter().all(|m| m.state == crate::compose::queue::QueueState::Waiting))));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    assert!(user_texts(&s, cx, &id).iter().any(|t| t == "Et la suite ?"));
    assert!(read(&s, cx, |s| !s.queues.contains_key(&id)));
}

// ---------- US35 · préparer et déléguer une tâche avant le premier tour (T177) ----------

mod us35 {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    use gpui_kit::{App, AppContext as _, Entity, Task, TestAppContext};
    use inser_core::backend::tickets::{TicketFailure, TicketRef, TicketSnapshot, ticket_revision};

    use super::*;
    use crate::backlog::{
        AddOutcome, BacklogState, BacklogStore, DelegateOutcome, DelegationChoice, DelegationPreview, Due, VersionChoice, backlog_key,
        set_ticket_reader,
    };
    use crate::persist::storage;
    use crate::zone::FixedZone;

    const PROJECT: &str = "C:/Projets/inser";
    const OTHER: &str = "C:/Projets/site";
    /// 16 décembre 2026, 17 h UTC.
    const DUE_AT: i64 = 1_797_440_400_000;

    fn snapshot(reference: TicketRef, account: &str, title: &str, updated: &str) -> TicketSnapshot {
        let body = format!("Corps synthétique de {}.", reference.label());
        TicketSnapshot {
            revision: ticket_revision(updated, "open", title, &body),
            url: format!("https://example.invalid/{}", reference.label()),
            reference,
            account: account.into(),
            title: title.into(),
            body,
            state: "open".into(),
            updated_at: updated.into(),
            observed_at_ms: 1,
        }
    }

    fn github12() -> TicketSnapshot {
        snapshot(TicketRef::github("acme", "app", 12).unwrap(), "synth-user", "Filtre des sessions", "2026-12-14T09:00:00Z")
    }

    fn linear12(title: &str, updated: &str) -> TicketSnapshot {
        snapshot(TicketRef::linear("synth-org", "ENG", 12, "lin-synth-12").unwrap(), "lin-user", title, updated)
    }

    /// Fournisseur de tickets simulé : il ne sait que lire, chaque lecture est notée.
    #[derive(Clone, Default)]
    struct Tickets {
        reads: Rc<RefCell<Vec<String>>>,
        table: Rc<RefCell<HashMap<String, Result<TicketSnapshot, TicketFailure>>>>,
    }

    impl Tickets {
        fn install(&self, cx: &mut TestAppContext) {
            // Le double général n'offre pas les sessions archivées. Ici l'hôte est vide
            // pour les essais de non-admission, même en incluant les archives.
            mock(cx).set_override("harness_sessions", Some(Arc::new(|params, _| Box::pin(async move {
                assert_eq!(params["includeArchived"], true);
                Ok(serde_json::json!([]))
            }))));
            let me = self.clone();
            cx.update(|cx| {
                set_ticket_reader(
                    cx,
                    Rc::new(move |reference: &TicketRef, _: &mut App| {
                        me.reads.borrow_mut().push(reference.key());
                        Task::ready(me.table.borrow().get(&reference.key()).cloned().unwrap_or(Err(TicketFailure::NotFound)))
                    }),
                )
            });
        }

        fn set(&self, snap: &TicketSnapshot) {
            self.table.borrow_mut().insert(snap.reference.key(), Ok(snap.clone()));
        }

        fn fail(&self, reference: &TicketRef, failure: TicketFailure) {
            self.table.borrow_mut().insert(reference.key(), Err(failure));
        }

        fn reads(&self) -> usize {
            self.reads.borrow().len()
        }
    }

    fn state(cx: &mut TestAppContext, id: &str) -> Option<BacklogState> {
        cx.update(|cx| BacklogStore::global(cx).read(cx).state_of(id))
    }

    fn linked(cx: &mut TestAppContext, id: &str) -> Option<String> {
        cx.update(|cx| BacklogStore::global(cx).read(cx).task(id).and_then(|t| t.session.clone()))
    }

    fn starts(cx: &mut TestAppContext) -> usize {
        mock(cx).calls_to("harness_start").len()
    }

    fn sessions_on_host(cx: &mut TestAppContext) -> usize {
        mock(cx).snapshot().tasks.len()
    }

    fn added(outcome: Result<AddOutcome, String>) -> String {
        match outcome {
            Ok(AddOutcome::Added(id)) => id,
            other => panic!("tâche non ajoutée : {other:?}"),
        }
    }

    async fn prepare(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> DelegationPreview {
        let t = act(s, cx, |s, cx| s.prepare_delegation(id, Some("claude".into()), cx));
        run(s, cx, t).await.expect("aperçu")
    }

    async fn confirm(s: &Entity<AgentsStore>, cx: &mut TestAppContext, preview: &DelegationPreview, choice: DelegationChoice) -> DelegateOutcome {
        let t = act(s, cx, |s, cx| s.confirm_delegation(preview.clone(), choice, cx));
        run(s, cx, t).await
    }

    /// Une nouvelle fenêtre après une relance d'inser : même stockage, même hôte, état d'exécution oublié.
    fn reopen(cx: &mut TestAppContext) -> Entity<AgentsStore> {
        cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s.setup_poll_ms = 1;
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let backlog = cx.new(|cx| BacklogStore::observing(&store, cx));
            BacklogStore::set_global(cx, backlog);
            store
        })
    }

    #[gpui_kit::test]
    fn dev_ins_292_import_du_ticket_limite_a_la_lecture_et_au_lien(cx: &mut TestAppContext) {
        use crate::harness::core::{HarnessKind, Launched};

        cx.update(|cx| crate::persist::set_storage(cx, crate::persist::Storage::memory()));
        let store = reopen(cx);
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_str().unwrap();
        let ticket = github12();
        for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
            store.update(cx, |s, cx| {
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.bash = kind == HarnessKind::Bash;
                s.rpc_protocol = Some(4);
                s.harness_launch = Some(Launched { kind, version: None, bash: true, notice: None });
                s.projects = vec![project.to_string()];
                let backlog = s.backlog(cx);
                let start = |s: &AgentsStore, cx: &mut App| backlog.update(cx, |b, cx| {
                    let read = b.begin_ticket_import(s, project.into(), cx).unwrap();
                    b.cache.observe(ticket.reference.provider, &ticket.account, std::slice::from_ref(&ticket));
                    read
                });
                let old = start(s, cx);
                let read = start(s, cx);
                assert!(s.add_read_ticket(&old, &ticket, false, cx).is_err(), "ancienne fenêtre");
                s.bash = !s.bash;
                assert!(s.add_read_ticket(&read, &ticket, false, cx).is_err(), "autre profil");
                s.bash = !s.bash;
                s.rt.generation += 1;
                assert!(s.add_read_ticket(&read, &ticket, true, cx).is_err(), "même profil reconnecté");
                assert!(backlog.read(cx).tasks().is_empty());

                let read = start(s, cx);
                let original = added(s.add_read_ticket(&read, &ticket, false, cx));
                assert_eq!(s.add_read_ticket(&read, &ticket, false, cx), Ok(AddOutcome::Existing(original.clone())));
                let copy = added(s.add_read_ticket(&read, &ticket, true, cx));
                let task = backlog.read(cx).task(&copy).unwrap();
                assert_eq!(task.duplicate_of.as_ref(), Some(&original));
                assert_eq!(task.project, project);
                assert_eq!(backlog.read(cx).tasks().len(), 2);
            });
        }
    }

    #[gpui_kit::test]
    fn dev_ins_270_backlog_ajouter_ne_duplique_pas_la_derniere_copie_sur_chaque_profil(cx: &mut TestAppContext) {
        cx.update(|cx| crate::persist::set_storage(cx, crate::persist::Storage::memory()));
        let store = reopen(cx);
        let gh = github12();
        let mut copies = Vec::new();
        for bash in [false, true] {
            store.update(cx, |s, cx| {
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.bash = bash;
                s.rpc_protocol = Some(4);
                assert!(s.backlog(cx).read(cx).tasks().is_empty());
                let original = added(s.add_ticket_task(PROJECT, &gh, false, cx));
                let copy = added(s.add_ticket_task(PROJECT, &gh, true, cx));
                assert_eq!(s.add_ticket_task(PROJECT, &gh, false, cx), Ok(AddOutcome::Existing(original.clone())));
                s.close_backlog_task(&original, cx).unwrap();
                assert_eq!(s.add_ticket_task(PROJECT, &gh, false, cx), Ok(AddOutcome::Existing(copy.clone())));
                assert_eq!(s.backlog(cx).read(cx).tasks().len(), 2);
                let explicit = added(s.add_ticket_task(PROJECT, &gh, true, cx));
                assert_eq!(s.backlog(cx).read(cx).task(&explicit).unwrap().duplicate_of.as_ref(), Some(&copy));
                copies.push(copy);
            });
        }
        assert_ne!(copies[0], copies[1]);
        let restored = reopen(cx);
        restored.update(cx, |s, cx| {
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            assert_eq!(s.add_ticket_task(PROJECT, &gh, false, cx), Ok(AddOutcome::Existing(copies[0].clone())));
        });
    }

    // AC-35.1 et SC-035 : trois sources, aucune session avant la délégation, une seule ensuite.
    #[gpui_kit::test]
    async fn backlog_trois_sources_puis_une_seule_session_pour_le_ticket(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let gh = github12();
        let lin = linear12("Filtre des sessions", "2026-12-14T09:00:00Z");
        tickets.set(&gh);
        tickets.set(&lin);

        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Préparer la démo", "Notes locales", cx)).expect("tâche locale");
        let gh_id = added(act(&s, cx, |s, cx| s.add_ticket_task(PROJECT, &gh, false, cx)));
        let lin_id = added(act(&s, cx, |s, cx| s.add_ticket_task(PROJECT, &lin, false, cx)));
        // Même numéro chez deux fournisseurs : deux tâches. Même origine et projet : la tâche existante.
        assert_ne!(gh_id, lin_id);
        assert_eq!(act(&s, cx, |s, cx| s.add_ticket_task(PROJECT, &gh, false, cx)), Ok(AddOutcome::Existing(gh_id.clone())));
        let elsewhere = added(act(&s, cx, |s, cx| s.add_ticket_task(OTHER, &gh, false, cx)));
        let copy = added(act(&s, cx, |s, cx| s.add_ticket_task(PROJECT, &gh, true, cx)));
        assert_eq!(cx.update(|cx| BacklogStore::global(cx).read(cx).task(&copy).and_then(|t| t.duplicate_of.clone())), Some(gh_id.clone()));
        act(&s, cx, |s, cx| s.close_backlog_task(&copy, cx)).expect("fermée localement");
        // Identités locales, jamais des identifiants de session ; aucune session, aucun tour.
        for id in [&local, &gh_id, &lin_id, &elsewhere] {
            assert!(id.starts_with("bt-"), "{id}");
            assert!(read(&s, cx, |s| !s.tasks.contains_key(id.as_str())));
            assert_eq!(state(cx, id), Some(BacklogState::Open));
        }
        settle(&s, cx);
        assert_eq!((starts(cx), sessions_on_host(cx), tickets.reads()), (0, 0, 0));

        // La tâche locale est datée : l'instant UTC et la zone sont gardés, rien ne part.
        let due = Due::at(DUE_AT, &FixedZone(60));
        act(&s, cx, |s, cx| s.set_backlog_due(&local, Some(due.clone()), cx)).expect("échéance");
        settle(&s, cx);
        assert_eq!(starts(cx), 0);
        let agenda = cx.update(|cx| BacklogStore::global(cx).read(cx).agenda());
        let dated = agenda.iter().find(|item| item.task_id == local).expect("échéance projetée pour US36");
        assert_eq!((dated.due.as_ref().map(|d| d.at_ms), dated.due.as_ref().map(|d| d.zone.as_str())), (Some(DUE_AT), Some("UTC+01:00")));

        // Aperçu : la consigne externe est séparée et présentée comme telle, le texte est modifiable.
        let mut preview = prepare(&s, cx, &gh_id).await;
        assert_eq!(tickets.reads(), 1, "la source est relue pour l'aperçu");
        assert!(!preview.divergence && preview.unreadable.is_none() && preview.linked.is_none());
        let external = preview.external.clone().expect("consigne externe");
        assert!(external.contains(&gh.body) && external.contains("acme/app#12"));
        assert!(!preview.text.contains(&gh.body), "le texte modifiable ne mélange pas la consigne externe");
        assert_eq!((preview.engine.as_str(), preview.project.as_str()), ("claude", PROJECT));
        preview.text = "Corrige le filtre en priorité.".into();
        assert_eq!(starts(cx), 0, "l'aperçu ne lance rien");

        // Deux validations identiques : une seule session.
        let mut reread = gh.clone();
        reread.observed_at_ms += 1000;
        tickets.set(&reread);
        let first = act(&s, cx, |s, cx| s.confirm_delegation(preview.clone(), DelegationChoice::default(), cx));
        let second = act(&s, cx, |s, cx| s.confirm_delegation(preview.clone(), DelegationChoice::default(), cx));
        let (first, second) = (run(&s, cx, first).await, run(&s, cx, second).await);
        let session = match (&first, &second) {
            (DelegateOutcome::Started(id), other) | (other, DelegateOutcome::Started(id)) => {
                assert!(!matches!(other, DelegateOutcome::Started(_) | DelegateOutcome::Uncertain(_)), "{other:?}");
                id.clone()
            }
            other => panic!("aucune délégation : {other:?}"),
        };
        settle(&s, cx);
        assert_eq!((starts(cx), sessions_on_host(cx)), (1, 1));
        let sent = &mock(cx).calls_to("harness_start")[0];
        let reserved = cx.update(|cx| BacklogStore::global(cx).read(cx).task(&gh_id).unwrap().delegation.as_ref().unwrap().reserved.clone());
        assert_eq!(sent["taskId"], reserved, "l’intention avant le départ porte déjà l’identité donnée à l’hôte");
        assert_eq!(sent["repo"], PROJECT);
        let consigne = sent["consigne"].as_str().unwrap_or_default();
        assert!(consigne.starts_with("Corrige le filtre en priorité.") && consigne.contains(&gh.body), "{consigne}");
        assert_eq!(state(cx, &gh_id), Some(BacklogState::Delegated));
        assert_eq!(linked(cx, &gh_id), Some(session.clone()));
        assert!(read(&s, cx, |s| s.tasks.contains_key(&session)));
        assert_eq!(state(cx, &local), Some(BacklogState::Open));
        assert_eq!(state(cx, &lin_id), Some(BacklogState::Open));
        // Le fournisseur n'a reçu que des lectures de ce ticket (aperçu, relecture avant départ).
        assert!(tickets.reads.borrow().iter().all(|k| *k == gh.reference.key()));
        assert_eq!(tickets.reads(), 2);

        // Persisté en v1 sous le profil : une relance retrouve le même état.
        let profile = read(&s, cx, |s| s.draft_profile());
        let saved = cx.update(|cx| storage(cx).get_json(&backlog_key(&profile)));
        assert_eq!(saved["version"], 1);
        let s = reopen(cx);
        connect(&s, cx).await;
        act(&s, cx, |s, cx| s.reconcile_backlog(cx));
        assert_eq!(state(cx, &gh_id), Some(BacklogState::Delegated));
        assert_eq!(cx.update(|cx| BacklogStore::global(cx).read(cx).task(&local).and_then(|t| t.due.clone())), Some(due));
        assert_eq!(starts(cx), 1);
    }

    // AC-35.2 : divergence, rattachement existant et ticket illisible exigent un choix explicite.
    #[gpui_kit::test]
    async fn backlog_divergence_lien_existant_et_ticket_illisible(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let lin = linear12("Filtre des sessions", "2026-12-14T09:00:00Z");
        let gh = github12();
        tickets.set(&gh);
        let lin_id = added(act(&s, cx, |s, cx| s.add_ticket_task(PROJECT, &lin, false, cx)));
        let gh_id = added(act(&s, cx, |s, cx| s.add_ticket_task(PROJECT, &gh, false, cx)));

        // Le ticket Linear a changé depuis son ajout.
        let changed = linear12("Filtre des sessions (périmètre élargi)", "2026-12-15T10:00:00Z");
        tickets.set(&changed);
        let preview = prepare(&s, cx, &lin_id).await;
        assert!(preview.divergence);
        assert_eq!(preview.remote.as_ref().map(|r| r.revision.clone()), Some(changed.revision.clone()));
        assert_eq!(preview.stored_revision.as_deref(), Some(lin.revision.as_str()));
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::NeedsChoice(_)));
        assert_eq!(starts(cx), 0);
        // Il change encore entre l'aperçu et le départ : relu juste avant, rien ne part.
        let again = linear12("Filtre des sessions (v3)", "2026-12-15T11:00:00Z");
        tickets.set(&again);
        let remote = DelegationChoice { version: Some(VersionChoice::Remote), ..Default::default() };
        assert!(matches!(confirm(&s, cx, &preview, remote.clone()).await, DelegateOutcome::NeedsChoice(_)));
        assert_eq!(starts(cx), 0);
        // Choix explicite de la version distante sur un aperçu à jour.
        let preview = prepare(&s, cx, &lin_id).await;
        let DelegateOutcome::Started(session) = confirm(&s, cx, &preview, remote).await else { panic!("délégation attendue") };
        let kept = cx.update(|cx| BacklogStore::global(cx).read(cx).task(&lin_id).cloned()).expect("tâche");
        assert_eq!(kept.title, again.title);
        assert_eq!(kept.ticket().map(|t| t.revision.clone()), Some(again.revision.clone()));
        assert_eq!(starts(cx), 1);

        // Déjà lié : le rattachement est affiché, aucun deuxième fil sans choix explicite.
        let preview = prepare(&s, cx, &lin_id).await;
        assert_eq!(preview.linked.as_deref(), Some(session.as_str()));
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::NeedsChoice(_)));
        assert_eq!(starts(cx), 1);

        // Plus lisible : l'erreur est affichée ; seule la version gardée, choisie, peut partir.
        tickets.fail(&gh.reference, TicketFailure::Forbidden("HTTP 403".into()));
        let preview = prepare(&s, cx, &gh_id).await;
        assert!(preview.unreadable.as_deref().is_some_and(|e| e.contains("HTTP 403")));
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::NeedsChoice(_)));
        assert_eq!(starts(cx), 1);
        let stored = DelegationChoice { version: Some(VersionChoice::Stored), ..Default::default() };
        assert!(matches!(confirm(&s, cx, &preview, stored).await, DelegateOutcome::Started(_)));
        assert_eq!(starts(cx), 2);

        // Rattacher un fil existant ne déclenche aucun tour.
        let elsewhere = act(&s, cx, |s, cx| s.add_backlog_task(OTHER, "Relire la page", "", cx)).unwrap();
        assert!(act(&s, cx, |s, cx| s.attach_backlog_session(&elsewhere, &session, cx)).is_err());
        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Relire la page", "", cx)).unwrap();
        let sends = mock(cx).calls_to("harness_send").len();
        // Une session d'un worktree du projet est du projet, comme dans la liste proposée.
        let here = read(&s, cx, |s| s.tasks[&session].repo.clone());
        act(&s, cx, |s, _| s.tasks.get_mut(&session).unwrap().repo = format!("{PROJECT}.worktrees/essai"));
        act(&s, cx, |s, cx| s.attach_backlog_session(&local, &session, cx)).expect("rattachée");
        act(&s, cx, |s, _| s.tasks.get_mut(&session).unwrap().repo = here);
        settle(&s, cx);
        assert_eq!((starts(cx), mock(cx).calls_to("harness_send").len()), (2, sends));
        assert_eq!(state(cx, &local), Some(BacklogState::Delegated));
        assert!(act(&s, cx, |s, cx| s.attach_backlog_session(&local, "desk-absente", cx)).is_err());

        // « Terminée » n'est pas « Déléguée » ; fermer localement ne touche pas le ticket.
        let reads = tickets.reads();
        act(&s, cx, |s, cx| s.complete_backlog_task(&lin_id, cx)).unwrap();
        act(&s, cx, |s, cx| s.close_backlog_task(&gh_id, cx)).unwrap();
        assert_eq!((state(cx, &lin_id), state(cx, &gh_id)), (Some(BacklogState::Done), Some(BacklogState::Closed)));
        assert_eq!(tickets.reads(), reads);
    }

    // AC-35.3 : admission incertaine, relance d'inser, rapprochement sans répétition automatique.
    #[gpui_kit::test]
    async fn backlog_admission_incertaine_reste_a_verifier_jusqu_au_rapprochement(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let gh = github12();
        tickets.set(&gh);
        let gh_id = added(act(&s, cx, |s, cx| s.add_ticket_task(PROJECT, &gh, false, cx)));
        let preview = prepare(&s, cx, &gh_id).await;
        // L'hôte démarre la session mais la réponse se perd.
        let lost: Override = Arc::new(|params, m| {
            let real = m.real_call("harness_start", params);
            Box::pin(async move {
                let _ = real.await;
                Err("termorcharness n'a pas répondu à harness_start".to_string())
            })
        });
        mock(cx).set_override("harness_start", Some(lost));
        let DelegateOutcome::Uncertain(reserved) = confirm(&s, cx, &preview, DelegationChoice::default()).await else {
            panic!("admission incertaine attendue")
        };
        mock(cx).set_override("harness_start", None);
        assert_eq!(state(cx, &gh_id), Some(BacklogState::ToVerify));
        assert_eq!((starts(cx), sessions_on_host(cx)), (1, 1));
        let agenda = cx.update(|cx| BacklogStore::global(cx).read(cx).agenda());
        assert!(agenda.iter().any(|i| i.task_id == gh_id && i.to_verify));
        // La même demande n'est pas répétée, même revalidée.
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::Refused(_)));
        assert_eq!(starts(cx), 1);

        // Relance d'inser : à vérifier tant que le rapprochement n'est pas fait.
        let s = reopen(cx);
        connect(&s, cx).await;
        settle(&s, cx);
        assert_eq!(state(cx, &gh_id), Some(BacklogState::ToVerify));
        assert_eq!(starts(cx), 1, "rien n'est relancé automatiquement");
        act(&s, cx, |s, cx| s.reconcile_backlog(cx));
        assert_eq!(state(cx, &gh_id), Some(BacklogState::Delegated));
        assert_eq!(linked(cx, &gh_id), Some(reserved));
        assert_eq!((starts(cx), sessions_on_host(cx)), (1, 1));
    }

    #[gpui_kit::test]
    async fn backlog_une_verification_n_autorise_pas_la_relance_apres_redemarrage(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Mettre à jour la doc", "Section Board", cx)).unwrap();
        let preview = prepare(&s, cx, &local).await;
        assert!(preview.external.is_none(), "une tâche locale n'a pas de consigne externe");
        let lost: Override = Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_start".to_string()) }));
        mock(cx).set_override("harness_start", Some(lost));
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::Uncertain(_)));
        mock(cx).set_override("harness_start", None);
        act(&s, cx, |s, cx| s.reconcile_backlog(cx));
        assert_eq!(state(cx, &local), Some(BacklogState::ToVerify));
        let check = act(&s, cx, |s, cx| s.verify_delegation(&local, cx));
        assert_eq!(run(&s, cx, check).await, Ok(false));
        let s = reopen(cx);
        connect(&s, cx).await;
        settle(&s, cx);
        let preview = prepare(&s, cx, &local).await;
        let relaunch = DelegationChoice { relaunch: true, ..Default::default() };
        assert!(matches!(confirm(&s, cx, &preview, relaunch).await, DelegateOutcome::NeedsChoice(_)));
        assert_eq!(starts(cx), 1);
    }

    #[gpui_kit::test]
    async fn backlog_creation_kernel_avec_instance_seule(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Mettre à jour la doc", "Section Board", cx)).unwrap();
        let preview = prepare(&s, cx, &local).await;
        assert!(preview.external.is_none(), "une tâche locale n'a pas de consigne externe");
        let lost: Override = Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_start".to_string()) }));
        mock(cx).set_override("harness_start", Some(lost));
        let DelegateOutcome::Uncertain(reserved) = confirm(&s, cx, &preview, DelegationChoice::default()).await else {
            panic!("réponse perdue attendue");
        };
        mock(cx).set_override("harness_start", None);
        act(&s, cx, |s, cx| s.reconcile_backlog(cx));
        assert_eq!(state(cx, &local), Some(BacklogState::ToVerify));
        let id = reserved.clone();
        let engine = preview.engine.clone();
        let event: Override = Arc::new(move |params, _| {
            assert_eq!(params["taskId"], id);
            assert_eq!(params["kind"], "task.created");
            let reply = serde_json::json!([{"taskId":id, "seq":1, "tsMs":1, "kind":"task.created",
                "payload":{"repo":PROJECT, "instance":engine}}]);
            Box::pin(async move { Ok(reply) })
        });
        mock(cx).set_override("harness_journal", Some(event));
        let check = act(&s, cx, |s, cx| s.verify_delegation(&local, cx));
        assert_eq!(run(&s, cx, check).await, Ok(true));
        assert_eq!(linked(cx, &local), Some(reserved));
        assert_eq!(starts(cx), 1);
    }

    #[gpui_kit::test]
    async fn backlog_journal_d_une_autre_session_ne_prouve_aucune_admission(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Mettre à jour la doc", "Section Board", cx)).unwrap();
        let preview = prepare(&s, cx, &local).await;
        assert!(preview.external.is_none(), "une tâche locale n'a pas de consigne externe");
        let lost: Override = Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_start".to_string()) }));
        mock(cx).set_override("harness_start", Some(lost));
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::Uncertain(_)));
        mock(cx).set_override("harness_start", None);
        act(&s, cx, |s, cx| s.reconcile_backlog(cx));
        assert_eq!(state(cx, &local), Some(BacklogState::ToVerify));
        let unrelated: Override = Arc::new(|_, _| Box::pin(async {
            Ok(serde_json::json!([{"taskId":"desk-autre", "seq":1, "tsMs":1, "kind":"task.created",
                "payload":{"repo":PROJECT, "engine":"codex"}}]))
        }));
        mock(cx).set_override("harness_journal", Some(unrelated));
        let check = act(&s, cx, |s, cx| s.verify_delegation(&local, cx));
        assert!(run(&s, cx, check).await.is_err());
        assert_eq!(state(cx, &local), Some(BacklogState::ToVerify));
        assert_eq!(starts(cx), 1);
    }

    // AC-35.3 : la session n'existe pas ; seule une relance explicite, après vérification, repart.
    #[gpui_kit::test]
    async fn backlog_relance_explicite_apres_verification_du_journal(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Mettre à jour la doc", "Section Board", cx)).unwrap();
        let preview = prepare(&s, cx, &local).await;
        assert!(preview.external.is_none(), "une tâche locale n'a pas de consigne externe");
        let lost: Override = Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_start".to_string()) }));
        mock(cx).set_override("harness_start", Some(lost));
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::Uncertain(_)));
        mock(cx).set_override("harness_start", None);
        act(&s, cx, |s, cx| s.reconcile_backlog(cx));
        assert_eq!(state(cx, &local), Some(BacklogState::ToVerify));
        // Relance demandée sans vérification : refusée.
        let relaunch = DelegationChoice { relaunch: true, ..Default::default() };
        let preview = prepare(&s, cx, &local).await;
        assert_eq!(preview.pending, Some(BacklogState::ToVerify));
        assert!(matches!(confirm(&s, cx, &preview, relaunch.clone()).await, DelegateOutcome::NeedsChoice(_)));
        assert_eq!(starts(cx), 1);
        // Sessions et journal consultés : rien. La relance explicite part une fois.
        let checked = act(&s, cx, |s, cx| s.verify_delegation(&local, cx));
        assert_eq!(run(&s, cx, checked).await, Ok(false));
        assert!(mock(cx).calls_to("harness_journal").iter().any(|c| c["taskId"].is_string()));
        let preview = prepare(&s, cx, &local).await;
        assert!(matches!(confirm(&s, cx, &preview, relaunch.clone()).await, DelegateOutcome::Started(_)));
        assert!(matches!(confirm(&s, cx, &preview, relaunch).await, DelegateOutcome::Refused(_) | DelegateOutcome::NeedsChoice(_)));
        let attempts = mock(cx).calls_to("harness_start");
        assert_eq!(attempts[0]["taskId"], attempts[1]["taskId"]);
        assert_eq!((starts(cx), sessions_on_host(cx)), (2, 1));
        assert_eq!(state(cx, &local), Some(BacklogState::Delegated));
    }

    // Persistance v1 : version inconnue, fichier illisible et disque en échec ne sont jamais écrasés,
    // et rien ne part sans intention écrite.
    #[gpui_kit::test]
    async fn backlog_persistance_refuse_version_inconnue_et_disque_en_echec(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let profile = read(&s, cx, |s| s.draft_profile());
        let key = backlog_key(&profile);
        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Tâche", "", cx)).unwrap();
        let preview = prepare(&s, cx, &local).await;

        // Disque en échec à l'écriture de l'intention : aucune session.
        cx.update(|cx| storage(cx).set_failing(Some("disque plein")));
        match confirm(&s, cx, &preview, DelegationChoice::default()).await {
            DelegateOutcome::Refused(e) => assert!(e.contains("disque plein"), "{e}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(starts(cx), 0);
        assert!(act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Autre", "", cx)).is_err());
        cx.update(|cx| storage(cx).set_failing(None));
        assert_eq!(state(cx, &local), Some(BacklogState::Open));

        // Version inconnue : lecture seule, rien n'est réécrit, rien ne part.
        let newer = serde_json::json!({"version": 2, "tasks": [], "future": true}).to_string();
        cx.update(|cx| storage(cx).set(&key, &newer)).unwrap();
        let s2 = reopen(cx);
        connect(&s2, cx).await;
        assert!(act(&s2, cx, |s, cx| s.add_backlog_task(PROJECT, "Nouvelle", "", cx)).is_err());
        assert!(cx.update(|cx| BacklogStore::global(cx).read(cx).error().is_some()));
        assert!(matches!(confirm(&s2, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::Refused(_)));
        assert_eq!(cx.update(|cx| storage(cx).get(&key)), Some(newer));
        // Illisible : idem.
        cx.update(|cx| storage(cx).set(&key, "{ pas du json")).unwrap();
        let s3 = reopen(cx);
        connect(&s3, cx).await;
        assert!(act(&s3, cx, |s, cx| s.add_backlog_task(PROJECT, "Nouvelle", "", cx)).is_err());
        assert_eq!(cx.update(|cx| storage(cx).get(&key)).as_deref(), Some("{ pas du json"));
        assert_eq!(starts(cx), 0);
        // Un autre profil a son propre backlog, les anciennes clés ne sont pas touchées.
        assert!(cx.update(|cx| storage(cx).get(&backlog_key("legacy"))).is_none());
    }

    // Deux fenêtres observent le même état ; un aperçu préparé avant une reconnexion est périmé.
    #[gpui_kit::test]
    async fn backlog_deux_fenetres_meme_etat_et_apercu_perime(cx: &mut TestAppContext) {
        let s = connected(cx).await;
        let tickets = Tickets::default();
        tickets.install(cx);
        let local = act(&s, cx, |s, cx| s.add_backlog_task(PROJECT, "Partagée", "", cx)).unwrap();
        let (main, detached) = cx.update(|cx| (BacklogStore::global(cx), BacklogStore::global(cx)));
        assert_eq!(main.entity_id(), detached.entity_id());
        let preview = prepare(&s, cx, &local).await;
        // Reconnexion entre l'aperçu et la validation : l'époque a changé.
        act(&s, cx, |s, cx| s.disconnect(cx));
        connect(&s, cx).await;
        assert!(matches!(confirm(&s, cx, &preview, DelegationChoice::default()).await, DelegateOutcome::Refused(_)));
        assert_eq!(starts(cx), 0);
        let fresh = prepare(&s, cx, &local).await;
        assert!(matches!(confirm(&s, cx, &fresh, DelegationChoice::default()).await, DelegateOutcome::Started(_)));
        let seen = |e: &Entity<BacklogStore>, cx: &mut TestAppContext| cx.update(|cx| e.read(cx).state_of(&local));
        assert_eq!(seen(&main, cx), Some(BacklogState::Delegated));
        assert_eq!(seen(&detached, cx), Some(BacklogState::Delegated));
    }
}

/// Le refus du cœur quand le profil persistant n'a pas de service, tel que le vrai
/// `service::bound_start_allowed` l'écrit dans la langue demandée.
fn service_refusal(language: inser_core::i18n::Language) -> String {
    use inser_core::harness::service;
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("orcharness");
    let dir = service::service_dir(&profile);
    service::write_mode(&dir, &profile, service::Mode::Persistent).unwrap();
    assert_eq!(service::inspect(&dir, &profile).owner, service::Owner::Absent);
    inser_core::i18n::with_language(language, || service::bound_start_allowed(&dir, &profile).unwrap_err())
}

// U65 : la raison que le cœur donne au lien perdu suffit à reconnaître le service arrêté, en
// français comme en anglais ; aucune autre perte n'est prise pour lui.
#[test]
fn le_service_arrete_se_reconnait_a_la_raison_du_coeur() {
    use inser_core::i18n::Language;
    for language in Language::ALL {
        let lost = HarnessLink::Lost { reason: service_refusal(language), attempts: Some(2) };
        assert!(lost.service_stopped(), "{language:?}");
        assert!(!lost.missing_package());
        assert_eq!(link_waiting(&lost), "Harness stopped");
    }
    for reason in [harness_stopped(), crate::harness::core::NO_PACKAGE, "termorcharness s'est arrêté", ""] {
        assert!(!HarnessLink::Lost { reason: reason.into(), attempts: None }.service_stopped(), "{reason}");
    }
    assert!(!HarnessLink::Connecting { attempt: 2 }.service_stopped());
    assert!(!HarnessLink::Ready.service_stopped());
}
