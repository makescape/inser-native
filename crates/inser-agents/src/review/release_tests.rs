//! `release.test.ts` : le dossier d'une session lâché avant de la supprimer ou de l'archiver — ce
//! que la fenêtre y tient ouvert (ses terminaux) est fermé, et attendu avant la suppression.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui_kit::{App, Task, TestAppContext};
use parking_lot::Mutex;

use super::tabs::ReviewTabs;
use super::test_env::*;
use crate::harness::Placement;

/// « supprimer attend la fermeture des terminaux avant d'appeler le harness ; ses onglets partent »
#[gpui_kit::test]
async fn supprimer_attend_les_terminaux(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let tabs = cx.update(ReviewTabs::global);
    tabs.update(cx, |t, cx| t.open_terminal(&id, cx));
    let order: Arc<Mutex<Vec<String>>> = Arc::default();
    let release: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::default();
    let (log, gate, me) = (order.clone(), release.clone(), id.clone());
    act(&s, cx, |s, _| {
        s.on_session_release(Rc::new(move |task_id: String, cx: &mut App| {
            log.lock().push(format!("fermeture {}", task_id == me));
            let (tx, rx) = oneshot::channel::<()>();
            *gate.borrow_mut() = Some(tx);
            let log = log.clone();
            let t: Task<()> = cx.spawn(async move |_| {
                let _ = rx.await;
                log.lock().push("fermés".into());
            });
            t
        }))
    });
    let log = order.clone();
    wrap(&mock(cx), "harness_delete", move |_| log.lock().push("harness_delete".into()), |r| r);
    let done = act(&s, cx, |s, cx| s.delete_session(&id, cx));
    cx.run_until_parked();
    assert_eq!(*order.lock(), ["fermeture true"]);
    if let Some(tx) = release.borrow_mut().take() {
        let _ = tx.send(());
    }
    assert_eq!(wait(done, cx).await, None);
    assert_eq!(*order.lock(), ["fermeture true", "fermés", "harness_delete"]);
    assert!(!tabs.read_with(cx, |t, _| t.sets.contains_key(&id)));
}

/// « archiver ferme aussi les terminaux de la session »
#[gpui_kit::test]
async fn archiver_ferme_les_terminaux(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let closed = Rc::new(RefCell::new(Vec::new()));
    on_release(&s, cx, closed.clone(), "");
    assert!(act(&s, cx, |s, cx| s.archive_session(&id, cx)));
    assert_eq!(*closed.borrow(), [id]);
}

// ---------- US21 · libérer la copie d'une session (T105) ----------
//
// Hôte simulé strict en mémoire (`harness::client::release_double`) : aucun fichier, dossier,
// opération Git ni daemon réel. Les chemins sont artificiels.

use gpui_kit::Entity;

use super::actions::release::{Obstacle, PREVIEW_TTL_MS, RELEASE_PROTOCOL, ReleaseSlot, Step, WorktreeReleases, unknown_outcome};
use crate::harness::TaskState;
use crate::harness::client::release_double::{Contract, Fault, HostCopy, ReleaseHost, install};
use crate::harness::release::{ActivityKind, KeptReason, PREVIEW_METHOD, RELEASE_METHOD, ReleaseActivity};
use crate::store::AgentsStore;

type Host = Arc<Mutex<ReleaseHost>>;

fn path_of(id: &str) -> String {
    format!("/copies-simulees/{id}")
}

/// L'hôte simulé, ses copies, servi par le mock à la place des deux méthodes.
fn host_for(cx: &mut TestAppContext, contract: Contract, copies: Vec<(&str, HostCopy)>) -> Host {
    let mut host = ReleaseHost::new(contract);
    for (id, copy) in copies {
        host.copies.insert(id.to_string(), copy);
    }
    let host = Arc::new(Mutex::new(host));
    install(&mock(cx), host.clone());
    host
}

/// Le harness déclare les deux méthodes (et rien d'autre de destructeur que `harness_delete`) dans
/// `server_methods`, comme les Kernel publiés : ce n'est pas une annonce de la garantie (US54).
fn declare(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(s, cx, |s, _| {
        s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD, "harness_delete"].into_iter().map(String::from).collect());
    });
}

/// Le harness déclare les deux méthodes et annonce la garantie de libération.
fn announce(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    declare(s, cx);
    act(s, cx, |s, _| s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL));
}

fn close_task(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
    act(s, cx, |s, _| s.tasks.get_mut(id).expect("session").state = TaskState::Closed);
}

fn releases(cx: &mut TestAppContext) -> Entity<WorktreeReleases> {
    cx.update(WorktreeReleases::global)
}

fn slot(r: &Entity<WorktreeReleases>, cx: &mut TestAppContext, id: &str) -> ReleaseSlot {
    r.read_with(cx, |r, _| r.slot(id).clone())
}

async fn preview(r: &Entity<WorktreeReleases>, cx: &mut TestAppContext, id: &str) {
    let t = r.update(cx, |r, cx| r.preview(id, cx));
    wait(t, cx).await;
}

async fn confirm(r: &Entity<WorktreeReleases>, cx: &mut TestAppContext, id: &str) {
    let t = r.update(cx, |r, cx| r.confirm(id, cx));
    wait(t, cx).await;
}

/// Le fil de `id` : la session connue, le nombre d'entrées du fil, son entrée de catalogue
/// (titre, archive…) — absente tant que rien n'a été retenu pour elle.
type Thread = (bool, usize, Option<crate::catalog::CatalogEntry>);

fn thread(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Thread {
    read(s, cx, |s| (s.tasks.contains_key(id), s.logs.get(id).map_or(0, |l| l.entries.len()), s.catalog.get(id).cloned()))
}

/// Le fil, ses reçus et son catalogue sont restés tels qu'avant la libération.
fn thread_kept(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, before: &Thread) {
    assert!(before.0 && before.1 > 0, "fil de départ vide : {before:?}");
    assert_eq!(&thread(s, cx, id), before, "fil de {id}");
}

fn no_delete(cx: &mut TestAppContext) {
    assert!(mock(cx).calls_to("harness_delete").is_empty(), "harness_delete ne remplace jamais la libération");
}

/// Un terminal lent : le crochet de fermeture attend `gate`.
fn slow_terminal(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Rc<RefCell<Option<oneshot::Sender<()>>>> {
    let gate: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::default();
    let g = gate.clone();
    act(s, cx, |s, _| {
        s.on_session_release(Rc::new(move |_: String, cx: &mut App| {
            let (tx, rx) = oneshot::channel::<()>();
            *g.borrow_mut() = Some(tx);
            cx.spawn(async move |_| {
                let _ = rx.await;
            })
        }))
    });
    gate
}

/// AC-21.1 · Archivée puis libérée après l'aperçu et l'arrêt de ses terminaux : seul le dossier
/// prévu disparaît ; fil, reçu et autre copie restent ; l'archivage seul n'a rien supprimé.
#[gpui_kit::test]
async fn liberation_copie_propre_apres_apercu_et_terminaux(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let b = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a))), (&b, HostCopy::clean(&path_of(&b)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    assert!(act(&s, cx, |s, cx| s.archive_session(&a, cx)));
    settle(cx);
    assert!(host.lock().previews.is_empty() && host.lock().releases.is_empty() && host.lock().removed.is_empty());
    let (thread_a, thread_b) = (thread(&s, cx, &a), thread(&s, cx, &b));
    assert!(thread_a.2.as_ref().is_some_and(|e| e.archived.is_some()), "archivée : {thread_a:?}");

    let gate = slow_terminal(&s, cx);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    let shown = slot(&r, cx, &a);
    assert_eq!(shown.step, Step::Ready);
    assert!(shown.obstacles.is_empty(), "{:?}", shown.obstacles);
    assert_eq!(shown.preview.as_ref().map(|p| p.path.clone()), Some(path_of(&a)));

    let done = r.update(cx, |r, cx| r.confirm(&a, cx));
    settle(cx);
    // Le terminal n'est pas fermé : rien n'est parti.
    assert_eq!(slot(&r, cx, &a).step, Step::Closing);
    assert!(host.lock().releases.is_empty());
    if let Some(tx) = gate.borrow_mut().take() {
        let _ = tx.send(());
    }
    wait(done, cx).await;
    let after = slot(&r, cx, &a);
    assert_eq!(after.step, Step::Released, "{:?}", after.error);
    assert_eq!(after.receipt.as_ref().map(|r| r.path.clone()), Some(path_of(&a)));
    assert_eq!(host.lock().releases.len(), 1);
    assert_eq!(host.lock().removed, [path_of(&a)]);
    assert!(host.lock().copies[&b].present);
    // « Fermer » (Échap, clic à côté) après la libération : le reçu et son avis restent vrais,
    // jamais « Copie conservée ».
    r.update(cx, |r, cx| r.keep(&a, cx));
    let closed = slot(&r, cx, &a);
    assert_eq!(closed.step, Step::Released);
    assert_eq!(closed.receipt, after.receipt);
    assert_eq!(closed.notice, after.notice, "l'avis de libération ne devient pas « conservée »");
    assert_eq!(host.lock().releases.len(), 1);
    thread_kept(&s, cx, &a, &thread_a);
    thread_kept(&s, cx, &b, &thread_b);
    no_delete(cx);
}

/// AC-21.2 · Un fichier apparaît après l'aperçu : l'ancien écran confirmé, l'hôte conserve, un
/// nouvel aperçu montre le fichier et bloque sans nouvel appel.
#[gpui_kit::test]
async fn liberation_fichier_apparu_entre_apercu_et_action(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    let before = thread(&s, cx, &a);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    host.lock().touch(&a, |c| c.untracked.push("notes.md".into()));
    confirm(&r, cx, &a).await;
    let kept = slot(&r, cx, &a);
    assert_eq!(kept.step, Step::Kept);
    assert!(kept.preview.is_none(), "l'ancien aperçu ne vaut plus");
    assert!(kept.error.as_deref().is_some_and(|e| e.contains("changed since the preview")), "{:?}", kept.error);
    assert!(host.lock().removed.is_empty() && host.lock().copies[&a].present);
    assert_eq!(host.lock().releases.len(), 1);

    // Préserver puis redemander : le nouvel aperçu montre le fichier et bloque.
    preview(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).obstacles, [Obstacle::Untracked(1)]);
    confirm(&r, cx, &a).await;
    assert_eq!(host.lock().releases.len(), 1, "aucun nouvel appel");
    thread_kept(&s, cx, &a, &before);
    no_delete(cx);
}

/// AC-21.2 · Une autre fenêtre ouvre la copie pendant la fermeture d'un terminal lent : l'hôte
/// conserve. Une fenêtre d'Inser détachée sur la session bloque avant tout appel.
#[gpui_kit::test]
async fn liberation_activite_apparue_pendant_la_fermeture(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    let gate = slow_terminal(&s, cx);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    let done = r.update(cx, |r, cx| r.confirm(&a, cx));
    settle(cx);
    host.lock().touch(&a, |c| c.activities.push(ReleaseActivity { kind: ActivityKind::Window, label: "editor".into() }));
    if let Some(tx) = gate.borrow_mut().take() {
        let _ = tx.send(());
    }
    wait(done, cx).await;
    assert_eq!(slot(&r, cx, &a).step, Step::Kept);
    assert!(host.lock().removed.is_empty());

    host.lock().touch(&a, |c| c.activities.clear());
    act(&s, cx, |s, cx| s.detach_session(&a, cx));
    preview(&r, cx, &a).await;
    assert!(slot(&r, cx, &a).obstacles.contains(&Obstacle::OtherWindow));
    let sent = host.lock().releases.len();
    confirm(&r, cx, &a).await;
    assert_eq!(host.lock().releases.len(), sent);
    no_delete(cx);
}

/// AC-21.3 · Le nettoyage préparatoire échoue (un terminal ne se ferme pas, l'hôte le voit encore) :
/// la copie est conservée, le nouvel aperçu montre l'activité et bloque sans nouvel appel ; le fil
/// reste et aucun autre dossier n'est touché.
#[gpui_kit::test]
async fn liberation_nettoyage_prealable_en_echec_conserve(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let b = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a))), (&b, HostCopy::clean(&path_of(&b)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    let before = thread(&s, cx, &a);
    let gate = slow_terminal(&s, cx);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    let done = r.update(cx, |r, cx| r.confirm(&a, cx));
    settle(cx);
    // La fermeture « réussit » côté fenêtre, mais le shell survit : l'hôte voit encore le terminal.
    host.lock().touch(&a, |c| c.activities.push(ReleaseActivity { kind: ActivityKind::Terminal, label: "zsh".into() }));
    if let Some(tx) = gate.borrow_mut().take() {
        let _ = tx.send(());
    }
    wait(done, cx).await;
    assert_eq!(slot(&r, cx, &a).step, Step::Kept);
    preview(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).obstacles, [Obstacle::Activities(vec!["zsh".into()])]);
    confirm(&r, cx, &a).await;
    let h = host.lock();
    assert_eq!(h.releases.len(), 1, "aucun nouvel essai devant l'activité");
    assert!(h.removed.is_empty() && h.copies[&a].present && h.copies[&b].present);
    assert!(h.previews.iter().chain(&h.releases).all(|c| c["taskId"] == a.as_str()), "aucun autre dossier visé");
    drop(h);
    thread_kept(&s, cx, &a, &before);
    no_delete(cx);
}

/// Annuler pendant la fermeture des terminaux : rien ne part ensuite.
#[gpui_kit::test]
async fn liberation_annulee_pendant_la_fermeture_n_envoie_rien(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    let gate = slow_terminal(&s, cx);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    let done = r.update(cx, |r, cx| r.confirm(&a, cx));
    settle(cx);
    r.update(cx, |r, cx| r.keep(&a, cx));
    if let Some(tx) = gate.borrow_mut().take() {
        let _ = tx.send(());
    }
    wait(done, cx).await;
    assert!(host.lock().releases.is_empty() && host.lock().removed.is_empty());
    let kept = slot(&r, cx, &a);
    assert_eq!((kept.step, kept.preview.is_none()), (Step::Idle, true));
    assert!(kept.notice.as_deref().is_some_and(|n| n.contains("kept")), "{:?}", kept.notice);
}

/// AC-21.3 · La réponse se perd après l'effet : l'état et le reçu sont relus, rien n'est réémis,
/// même en revenant sur la session.
#[gpui_kit::test]
async fn liberation_reponse_perdue_relit_le_recu_sans_reemettre(cx: &mut TestAppContext) {
    for fault in [Fault::LoseAfterEffect, Fault::GarbledAfterEffect] {
        let s = fresh_with(cx, options());
        let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
        let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
        announce(&s, cx);
        close_task(&s, cx, &a);
        let before = thread(&s, cx, &a);
        let r = releases(cx);
        r.update(cx, |r, _| r.slots.clear());
        preview(&r, cx, &a).await;
        host.lock().fault = Some(fault);
        confirm(&r, cx, &a).await;
        let read = slot(&r, cx, &a);
        assert_eq!(read.step, Step::Released, "{fault:?} {:?}", read.error);
        assert_eq!(read.receipt.as_ref().map(|r| r.path.clone()), Some(path_of(&a)));
        assert!(!read.uncertain);
        assert_eq!(host.lock().previews.len(), 2, "relu une fois");
        // Revenir sur la session : relire, jamais réémettre.
        confirm(&r, cx, &a).await;
        preview(&r, cx, &a).await;
        confirm(&r, cx, &a).await;
        // Retour après fermeture de la fenêtre (état local perdu) : sans aperçu, rien ne part ;
        // l'aperçu relit le reçu de l'hôte.
        r.update(cx, |r, _| r.slots.clear());
        confirm(&r, cx, &a).await;
        preview(&r, cx, &a).await;
        assert_eq!(slot(&r, cx, &a).step, Step::Released, "{fault:?}");
        confirm(&r, cx, &a).await;
        assert_eq!(host.lock().releases.len(), 1, "{fault:?}");
        assert_eq!(host.lock().removed, [path_of(&a)]);
        thread_kept(&s, cx, &a, &before);
        no_delete(cx);
    }
}

/// AC-21.3 · La réponse se perd avant l'effet et la relecture échoue : la copie reste, aucun
/// nouvel essai sans relecture réussie, puis un aperçu frais permet une confirmation nouvelle.
#[gpui_kit::test]
async fn liberation_reponse_perdue_sans_relecture_ne_reemet_pas(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    let before = thread(&s, cx, &a);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    let shown = slot(&r, cx, &a).preview.expect("aperçu");
    host.lock().fault = Some(Fault::LoseBeforeEffect);
    host.lock().preview_down = true;
    confirm(&r, cx, &a).await;
    let doubt = slot(&r, cx, &a);
    assert!(doubt.uncertain && doubt.preview.is_none(), "{doubt:?}");
    assert!(doubt.obstacles.contains(&Obstacle::Uncertain));
    for _ in 0..3 {
        confirm(&r, cx, &a).await;
    }
    // Même si l'ancien aperçu (jeton compris) restait affiché, le doute interdit l'envoi.
    r.update(cx, |r, _| {
        let s = r.slots.get_mut(&a).expect("état");
        s.preview = Some(shown);
        s.step = Step::Ready;
    });
    confirm(&r, cx, &a).await;
    assert_eq!(host.lock().releases.len(), 1, "aucune réémission à l'aveugle");
    assert!(host.lock().copies[&a].present);

    host.lock().preview_down = false;
    preview(&r, cx, &a).await;
    let fresh = slot(&r, cx, &a);
    assert!(!fresh.uncertain && fresh.step == Step::Ready, "{fresh:?}");
    confirm(&r, cx, &a).await;
    assert_eq!(host.lock().releases.len(), 2);
    assert_eq!(slot(&r, cx, &a).step, Step::Released);
    thread_kept(&s, cx, &a, &before);
    no_delete(cx);
}

/// Le contrat actuel (`taskId` seul, ni jeton ni verrou, méthodes déclarées sans annonce) : la
/// libération est refusée et expliquée, rien ne part, pas même l'aperçu (US54).
#[gpui_kit::test]
async fn liberation_contrat_actuel_conserve_et_explique(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Current, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    declare(&s, cx);
    close_task(&s, cx, &a);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    let shown = slot(&r, cx, &a);
    assert_eq!(shown.obstacles, [Obstacle::Unattested]);
    confirm(&r, cx, &a).await;
    assert!(host.lock().previews.is_empty() && host.lock().releases.is_empty() && host.lock().removed.is_empty());
    assert!(slot(&r, cx, &a).error.as_deref().is_some_and(|e| e.contains("does not attest")));
    no_delete(cx);
}

/// US54 · AC-54.3 : un Kernel publié (0.6.1, 0.6.8) déclare les deux méthodes sans annoncer la
/// garantie et répond `{status, checkpoint|reason}`. Demander la libération, relancer l'aperçu,
/// confirmer : aucun appel ne part (compté sur le transport du double), la copie reste, et
/// l'explication actuelle s'affiche en anglais et en français, sans texte technique.
#[gpui_kit::test]
async fn liberation_kernel_publie_sans_annonce_rien_ne_part(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Current, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    declare(&s, cx);
    close_task(&s, cx, &a);
    let before = thread(&s, cx, &a);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    preview(&r, cx, &a).await;
    confirm(&r, cx, &a).await;
    let shown = slot(&r, cx, &a);
    let m = mock(cx);
    assert_eq!((m.calls_to(PREVIEW_METHOD).len(), m.calls_to(RELEASE_METHOD).len()), (0, 0), "appels émis : {:?}", shown.error);
    assert!(host.lock().previews.is_empty() && host.lock().releases.is_empty());
    assert!(host.lock().removed.is_empty() && host.lock().copies[&a].present);
    assert_eq!((shown.step, shown.preview.is_none(), shown.sent), (Step::Idle, true, 0));
    assert_eq!(shown.obstacles, [Obstacle::Unattested]);
    let error = shown.error.clone().unwrap_or_default();
    for technical in ["taskId", "missing field", "harness_", "Could not read", "unreadable", "illisible"] {
        assert!(!error.contains(technical), "texte technique « {technical} » : {error}");
    }
    let en = "The harness does not attest that it rechecks this worktree exclusively when freeing it. The worktree is kept.";
    let fr = "Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer. La copie est conservée.";
    assert_eq!(error, en);
    assert_eq!(with_language(Language::French, || super::actions::release::obstacle_text(&shown.obstacles[0])), fr);
    thread_kept(&s, cx, &a, &before);
    no_delete(cx);
}

/// Sans annonce explicite des deux méthodes, ni aperçu ni libération ne partent.
#[gpui_kit::test]
async fn liberation_sans_annonce_explicite_rien_ne_part(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    close_task(&s, cx, &a);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    confirm(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).obstacles, [Obstacle::Unsupported]);
    act(&s, cx, |s, _| s.harness_methods = Some([PREVIEW_METHOD.to_string()].into_iter().collect()));
    preview(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).obstacles, [Obstacle::Unsupported]);
    // US54 : l'annonce de la garantie ne remplace pas celle des méthodes…
    act(&s, cx, |s, _| s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL));
    preview(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).obstacles, [Obstacle::Unsupported]);
    // …et une version d'annonce inconnue n'est pas une annonce.
    declare(&s, cx);
    act(&s, cx, |s, _| s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL + 1));
    preview(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).obstacles, [Obstacle::Unattested]);
    assert!(host.lock().previews.is_empty() && host.lock().releases.is_empty());
    assert!(mock(cx).calls_to(PREVIEW_METHOD).is_empty() && mock(cx).calls_to(RELEASE_METHOD).is_empty());
    // Annoncée en version 1 : l'aperçu part, le parcours existant reprend.
    act(&s, cx, |s, _| s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL));
    preview(&r, cx, &a).await;
    assert_eq!(host.lock().previews.len(), 1);
    assert_eq!(slot(&r, cx, &a).step, Step::Ready);
}

/// Permis périmé : localement (aperçu trop ancien) puis côté hôte (échéance passée).
#[gpui_kit::test]
async fn liberation_permis_perime(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    r.update(cx, |r, _| r.slots.get_mut(&a).expect("aperçu").read_at_ms -= PREVIEW_TTL_MS + 1);
    confirm(&r, cx, &a).await;
    let stale = slot(&r, cx, &a);
    assert!(stale.obstacles.contains(&Obstacle::Stale) && stale.preview.is_none(), "{stale:?}");
    assert!(host.lock().releases.is_empty());

    preview(&r, cx, &a).await;
    // Un seul verrou à la fois : deux gardes temporaires dans la même instruction s'interbloquent.
    let permit = host.lock().permit_ms;
    host.lock().now_ms += permit + 1;
    confirm(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).step, Step::Kept);
    assert!(host.lock().removed.is_empty());
}

/// SC-021 · Copie propre, copie modifiée, dossier direct : seule la première est libérée ;
/// l'archivage seul supprime zéro copie ; le dossier direct ne reçoit aucun appel.
#[gpui_kit::test]
async fn liberation_sc021_seule_la_copie_propre(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let clean = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let dirty = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    // Un dossier sans dépôt : le harness y garde le placement `folder` (un dépôt serait isolé).
    let direct = session(&s, cx, "D:/notes", Placement::Folder).await;
    assert_eq!(read(&s, cx, |s| s.meta.get(&direct).and_then(|m| m.placement)), Some(Placement::Folder));
    let mut modified = HostCopy::clean(&path_of(&dirty));
    modified.tracked.push("src/lib.rs".into());
    let mut folder = HostCopy::clean("D:/notes");
    folder.managed = false;
    let host = host_for(cx, Contract::Attested, vec![
        (&clean, HostCopy::clean(&path_of(&clean))),
        (&dirty, modified),
        (&direct, folder),
    ]);
    announce(&s, cx);
    for id in [&clean, &dirty, &direct] {
        close_task(&s, cx, id);
        assert!(act(&s, cx, |s, cx| s.archive_session(id, cx)));
    }
    settle(cx);
    assert!(host.lock().removed.is_empty(), "l'archivage seul supprime zéro copie");
    assert!(host.lock().previews.is_empty() && host.lock().releases.is_empty());
    let threads: Vec<Thread> = [&clean, &dirty, &direct].into_iter().map(|id| thread(&s, cx, id)).collect();

    let r = releases(cx);
    for id in [&clean, &dirty, &direct] {
        preview(&r, cx, id).await;
        confirm(&r, cx, id).await;
    }
    let h = host.lock();
    assert_eq!(h.removed, [path_of(&clean)]);
    let touched = |calls: &[serde_json::Value], id: &str| calls.iter().any(|c| c["taskId"] == id);
    assert!(!touched(&h.previews, &direct) && !touched(&h.releases, &direct), "aucun effet sur le dossier direct");
    assert!(!touched(&h.releases, &dirty), "la copie modifiée n'est jamais soumise");
    assert!(h.copies[&dirty].present && h.copies[&direct].present);
    drop(h);
    assert_eq!(slot(&r, cx, &clean).step, Step::Released);
    assert_eq!(slot(&r, cx, &dirty).obstacles, [Obstacle::Tracked(1)]);
    assert_eq!(slot(&r, cx, &direct).obstacles, [Obstacle::DirectFolder]);
    for (id, before) in [&clean, &dirty, &direct].into_iter().zip(&threads) {
        thread_kept(&s, cx, id, before);
    }
    no_delete(cx);
}

/// Le double strict : toute course après l'aperçu (préparation, activité, autre fenêtre, fichier
/// ignoré ou non suivi, sous-module, lien, objet non récupérable, partage, tâche rouverte) périme
/// le jeton et conserve la copie ; le contrat des Kernel publiés ignore le jeton.
#[test]
fn liberation_le_double_conserve_a_la_moindre_course() {
    use serde_json::json;
    let id = "desk-1795940000000-aaaaaa";
    type Race = Box<dyn Fn(&mut HostCopy)>;
    let races: Vec<(&str, Race)> = vec![
        ("préparation", Box::new(|c| c.activities.push(ReleaseActivity { kind: ActivityKind::Preparation, label: "setup".into() }))),
        ("terminal", Box::new(|c| c.activities.push(ReleaseActivity { kind: ActivityKind::Terminal, label: "zsh".into() }))),
        ("fenêtre", Box::new(|c| c.activities.push(ReleaseActivity { kind: ActivityKind::Window, label: "editor".into() }))),
        ("ignoré", Box::new(|c| c.ignored.push("target/out".into()))),
        ("non suivi", Box::new(|c| c.untracked.push("notes.md".into()))),
        ("sous-module", Box::new(|c| c.submodules.push("vendor/x".into()))),
        ("lien", Box::new(|c| c.links.push("data -> /ailleurs".into()))),
        ("objet", Box::new(|c| c.unrecoverable.push("commit abc".into()))),
        ("partage", Box::new(|c| c.shared_with.push("desk-autre".into()))),
        ("rouverte", Box::new(|c| c.closed = false)),
    ];
    for (name, race) in races {
        let mut host = ReleaseHost::new(Contract::Attested);
        host.copies.insert(id.into(), HostCopy::clean("/copies-simulees/a"));
        let token = host.preview(json!({"taskId": id})).unwrap()["previewToken"].clone();
        host.touch(id, |c| race(c));
        let reply = host.release(json!({"taskId": id, "previewToken": token})).unwrap();
        assert_eq!(reply["outcome"], "kept", "{name}");
        assert_eq!(reply["reason"], serde_json::to_value(KeptReason::Changed).unwrap(), "{name}");
        assert!(host.removed.is_empty() && host.copies[id].present, "{name}");
    }
    // Un Kernel publié : sa réponse n'est pas l'inventaire qu'Inser lit, et il ignore un jeton
    // qu'il ne connaît pas puis libère quand même. D'où l'annonce exigée avant tout appel (US54).
    let mut current = ReleaseHost::new(Contract::Current);
    current.copies.insert(id.into(), HostCopy::clean("/copies-simulees/a"));
    let shape = current.preview(json!({"taskId": id})).unwrap();
    assert_eq!(shape, json!({"status":"ready","checkpoint":"0000001"}));
    let unreadable = serde_json::from_value::<crate::harness::release::ReleasePreview>(shape).unwrap_err().to_string();
    assert!(unreadable.contains("missing field `taskId`"), "{unreadable}");
    current.touch(id, |c| c.untracked.push("notes.md".into()));
    assert_eq!(current.release(json!({"taskId": id})).unwrap(), json!({"status":"retained","reason":"changed"}));
    current.touch(id, |c| c.untracked.clear());
    assert_eq!(current.release(json!({"taskId": id, "previewToken": "jeton-inconnu"})).unwrap()["status"], "released");
    assert_eq!(current.removed, ["/copies-simulees/a"]);
}

/// US54 · Un statut RPC 4 qui annonce le changement de moteur et porte une annonce de libération
/// mal typée (ou d'une autre version, ou nulle) : le statut est lu, le lien est prêt, le moteur se
/// change toujours, et la libération est refusée sans qu'aucun appel ne parte.
#[gpui_kit::test]
async fn liberation_annonce_mal_typee_statut_lu_et_rien_ne_part(cx: &mut TestAppContext) {
    use crate::harness::mock::MockHarness;
    use crate::store::HarnessLink;
    use serde_json::{Value, json};
    let values = [json!(true), json!("1"), json!(1.0), json!(-1), json!(2), Value::Null];
    for value in values.into_iter().map(Some).chain([None]) {
        let s = fresh_with(cx, options());
        let v = value.clone();
        mock(cx).set_override(
            "harness_status",
            Some(Arc::new(move |params: Value, m: &MockHarness| {
                let status = m.real_call("harness_status", params);
                let v = v.clone();
                Box::pin(async move {
                    let mut status = status.await?;
                    assert_eq!(status["engineSwitchProtocol"], json!(1));
                    assert_eq!(status["rpcProtocol"], json!(4));
                    if let Some(v) = v {
                        status["worktreeReleaseProtocol"] = v;
                    }
                    Ok(status)
                })
            })),
        );
        let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
        let state = read(&s, cx, |s| (s.link.clone(), s.engine_switch_protocol, s.session_protocols.worktree_release_protocol));
        assert_eq!((state.0, state.1), (HarnessLink::Ready, Some(1)), "{value:?} : statut non lu");
        assert_ne!(state.2, Some(RELEASE_PROTOCOL), "{value:?}");
        let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
        declare(&s, cx);
        close_task(&s, cx, &a);
        let r = releases(cx);
        preview(&r, cx, &a).await;
        confirm(&r, cx, &a).await;
        assert_eq!(slot(&r, cx, &a).obstacles, [Obstacle::Unattested], "{value:?}");
        let m = mock(cx);
        assert_eq!((m.calls_to(PREVIEW_METHOD).len(), m.calls_to(RELEASE_METHOD).len()), (0, 0), "{value:?}");
        assert!(host.lock().previews.is_empty() && host.lock().releases.is_empty() && host.lock().copies[&a].present);
        no_delete(cx);
    }
}

/// US54 · La réponse à la libération se perd et, entre-temps, l'hôte n'annonce plus la garantie :
/// la relecture ne part pas vers lui, le doute reste affiché et rien n'est réémis. Quand l'annonce
/// revient, l'aperçu relit le reçu et la libération déjà faite apparaît.
#[gpui_kit::test]
async fn liberation_reponse_perdue_annonce_disparue_rien_ne_part(cx: &mut TestAppContext) {
    use crate::harness::mock::MockHarness;
    use serde_json::Value;
    let s = fresh_with(cx, options());
    let a = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let host = host_for(cx, Contract::Attested, vec![(&a, HostCopy::clean(&path_of(&a)))]);
    announce(&s, cx);
    close_task(&s, cx, &a);
    let before = thread(&s, cx, &a);
    let r = releases(cx);
    preview(&r, cx, &a).await;
    assert_eq!(slot(&r, cx, &a).step, Step::Ready);
    // La réponse de l'hôte est retenue le temps de retirer l'annonce, puis se perd.
    host.lock().fault = Some(Fault::LoseAfterEffect);
    let (open, gate) = oneshot::channel::<()>();
    let gate = Arc::new(Mutex::new(Some(gate)));
    let h = host.clone();
    mock(cx).set_override(
        RELEASE_METHOD,
        Some(Arc::new(move |params: Value, _: &MockHarness| {
            let reply = h.lock().release(params);
            let gate = gate.lock().take();
            Box::pin(async move {
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                reply
            })
        })),
    );
    let sending = r.update(cx, |r, cx| r.confirm(&a, cx));
    settle(cx);
    assert_eq!(slot(&r, cx, &a).step, Step::Releasing);
    act(&s, cx, |s, _| s.session_protocols.worktree_release_protocol = None);
    let _ = open.send(());
    wait(sending, cx).await;
    let doubt = slot(&r, cx, &a);
    let m = mock(cx);
    assert_eq!(m.calls_to(PREVIEW_METHOD).len(), 1, "relecture envoyée à un hôte sans annonce : {doubt:?}");
    assert_eq!(host.lock().previews.len(), 1);
    assert!(doubt.uncertain && doubt.preview.is_none() && doubt.step == Step::Idle, "{doubt:?}");
    assert_eq!(doubt.obstacles, [Obstacle::Unattested, Obstacle::Uncertain]);
    // L'hôte a supprimé la copie : la fenêtre dit ce qui est su, ni « conservée » ni « supprimée ».
    let said = |slot: &ReleaseSlot| {
        let u = unknown_outcome(slot).expect("issue inconnue");
        (u.facts, u.advice)
    };
    assert!(!host.lock().copies[&a].present, "le double a bien libéré la copie");
    {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(
            with_language(Language::English, || said(&doubt)),
            (
                vec![
                    "The harness doesn’t announce the release guarantee right now, so Inser can’t read the folder and its receipt again.".to_string(),
                    "A request to free this worktree was sent and its answer was lost. Inser doesn’t know whether the worktree is still there.".to_string(),
                ],
                "To find out, look in the worktree folder. Once the harness announces the guarantee again, Preview again reads the folder and its receipt.".to_string(),
            )
        );
        assert_eq!(
            with_language(Language::French, || said(&doubt)),
            (
                vec![
                    "Le harness n’annonce pas la garantie de libération pour l’instant : Inser ne peut pas relire le dossier et son reçu.".to_string(),
                    "Une demande de libération de cette copie est partie et sa réponse s’est perdue. Inser ne sait pas si la copie est encore là.".to_string(),
                ],
                "Pour le savoir, regarde dans le dossier de la copie. Quand le harness annoncera de nouveau la garantie, « Relancer l’aperçu » relira le dossier et son reçu.".to_string(),
            )
        );
    }
    // Insister ne fait rien partir, et le doute reste dit tel quel.
    for _ in 0..2 {
        preview(&r, cx, &a).await;
        confirm(&r, cx, &a).await;
        assert_eq!(said(&slot(&r, cx, &a)), said(&doubt));
    }
    assert_eq!((m.calls_to(PREVIEW_METHOD).len(), m.calls_to(RELEASE_METHOD).len()), (1, 1));
    assert!(slot(&r, cx, &a).uncertain);
    // Fermer sans libérer n'annonce pas « Copie conservée » : on ne le sait pas.
    r.update(cx, |r, cx| r.keep(&a, cx));
    let closed = slot(&r, cx, &a);
    assert_eq!((closed.notice.clone(), closed.uncertain), (None, true), "{closed:?}");
    // L'annonce revient : l'aperçu relit le reçu de l'hôte, sans réémettre.
    announce(&s, cx);
    preview(&r, cx, &a).await;
    let back = slot(&r, cx, &a);
    assert_eq!(back.step, Step::Released, "{back:?}");
    assert!(!back.uncertain);
    assert_eq!(host.lock().releases.len(), 1);
    assert_eq!(host.lock().removed, [path_of(&a)]);
    thread_kept(&s, cx, &a, &before);
    no_delete(cx);
}
