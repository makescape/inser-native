//! T064 · La boucle de suivi sur une forge simulée : aucune commande réelle, chaque appel à
//! `gh` est compté. Les attentes sont tenues par le test (aucune horloge réelle).

use super::*;
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};

use futures::channel::oneshot;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use inser_core::backend::{ExecOutput, ExecRequest};
use inser_core::session_panel::pr_ci::{self, CiStatus, ForgeDouble, SETTLED_MS, Verdict};
use inser_core::session_panel::pr_link::{ForgeTools, PrRef};
use serde_json::json;

const NOW: i64 = 1_800_000_000_000;
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1";

#[derive(Default)]
struct Forge {
    account: String,
    limited: bool,
    calls: usize,
    /// Une nouvelle tête poussée ; `None` : [`A`].
    head: Option<&'static str>,
    closed: bool,
}

fn out(status: &str, headers: &[(&str, String)], body: &str, code: i32) -> ExecOutput {
    let mut text = format!("HTTP/2.0 {status}\r\n");
    for (k, v) in headers {
        text.push_str(&format!("{k}: {v}\r\n"));
    }
    text.push_str("\r\n");
    text.push_str(body);
    ExecOutput {
        stdout: text.into_bytes(),
        stderr: vec![],
        code: Some(code),
        timed_out: false,
        cancelled: false,
    }
}

fn double(state: Arc<Mutex<Forge>>) -> ForgeDouble {
    ForgeDouble(Arc::new(move |request: &ExecRequest| {
        let mut f = state.lock().unwrap();
        f.calls += 1;
        assert_eq!(
            &request.args[..6],
            [
                "api",
                "--method",
                "GET",
                "--hostname",
                "github.com",
                "--include"
            ]
        );
        if f.limited {
            return out(
                "403 Forbidden",
                &[
                    ("X-Ratelimit-Remaining", "0".into()),
                    ("X-Ratelimit-Reset", (NOW / 1000 + 600).to_string()),
                ],
                r#"{"message":"API rate limit exceeded"}"#,
                1,
            );
        }
        let endpoint = request.args.last().cloned().unwrap_or_default();
        let (head, state) = (f.head.unwrap_or(A), if f.closed { "closed" } else { "open" });
        let repo = json!({"owner": {"login": "acme"}, "name": "app"});
        let body = match endpoint.as_str() {
            "user" => json!({"login": f.account}),
            "repos/acme/app/pulls/12" => json!({
                "number": 12, "state": state, "html_url": "https://github.com/acme/app/pull/12",
                "base": {"ref": "main", "repo": repo, "sha": A}, "head": {"ref": "inser/task-a", "sha": head, "repo": repo}
            }),
            "repos/acme/app/branches/main" => json!({
                "name":"main","protected": true,
                "protection": {"required_status_checks": {"enforcement_level": "everyone", "contexts": ["test"]}}
            }),
            e if e.contains("/check-runs?") => json!({"total_count": 1, "check_runs": [{
                "id": 10, "name": "test", "head_sha": head, "status": "completed", "conclusion": "failure",
                "html_url": "https://github.com/acme/app/runs/10", "app": {"id": 15368, "slug": "github-actions"},
                "output": {"title": "1 failure", "summary": "assertion failed"}
            }]}),
            e if e.contains("/status?") => json!({"sha": head, "total_count": 0, "statuses": []}),
            e if e.starts_with("repos/acme/app/rules/branches/main") => json!([]),
            _ => return out("404 Not Found", &[], r#"{"message":"Not Found"}"#, 1),
        };
        out(
            "200 OK",
            &[("X-Ratelimit-Remaining", "4000".into())],
            &body.to_string(),
            0,
        )
    }))
}

/// Les lectures passent par le double ; les attentes et, au besoin, les lectures sont tenues
/// par le test.
struct TestDriver {
    forge: ForgeDouble,
    now: Cell<i64>,
    waits: RefCell<Vec<(u64, oneshot::Sender<()>)>>,
    hold: Cell<bool>,
    gates: RefCell<Vec<oneshot::Sender<()>>>,
    /// Ce lecteur sait relire la tête seule.
    heads: Cell<bool>,
}

impl CiDriver for TestDriver {
    fn read(&self, target: CiTarget, seq: u64, now_ms: i64, cx: &mut App) -> Task<CiReading> {
        let forge = self.forge.clone();
        let gate = self.hold.get().then(|| {
            let (tx, rx) = oneshot::channel();
            self.gates.borrow_mut().push(tx);
            rx
        });
        cx.background_executor().spawn(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            pr_ci::read(&forge, &ForgeTools::default(), &target, seq, now_ms).await
        })
    }

    fn wait(&self, ms: u64, cx: &mut App) -> Task<()> {
        let (tx, rx) = oneshot::channel();
        self.waits.borrow_mut().push((ms, tx));
        cx.background_executor().spawn(async move {
            let _ = rx.await;
        })
    }

    fn reads_head(&self) -> bool {
        self.heads.get()
    }

    fn read_head(&self, target: CiTarget, now_ms: i64, cx: &mut App) -> Option<Task<HeadProbe>> {
        let forge = self.forge.clone();
        Some(cx.background_executor().spawn(async move { pr_ci::read_head(&forge, &ForgeTools::default(), &target, now_ms).await }))
    }

    fn now_ms(&self) -> i64 {
        self.now.get()
    }
}

fn setup(
    cx: &mut TestAppContext,
    account: &str,
) -> (Entity<AgentsStore>, Rc<TestDriver>, Arc<Mutex<Forge>>) {
    let state = Arc::new(Mutex::new(Forge {
        account: account.into(),
        ..Forge::default()
    }));
    let driver = Rc::new(TestDriver {
        forge: double(state.clone()),
        now: Cell::new(NOW),
        waits: RefCell::new(Vec::new()),
        hold: Cell::new(false),
        gates: RefCell::new(Vec::new()),
        heads: Cell::new(false),
    });
    let store = cx.update(|cx| cx.new(|_| AgentsStore::empty()));
    (store, driver, state)
}

fn target() -> CiTarget {
    CiTarget::new(&PrRef::github("acme", "app", 12).unwrap(), "synth-user", A).unwrap()
}

/// Termine la plus ancienne attente en cours.
fn fire(driver: &TestDriver, cx: &mut TestAppContext) {
    let (_, tx) = driver.waits.borrow_mut().remove(0);
    let _ = tx.send(());
    cx.run_until_parked();
}

fn reads(store: &Entity<AgentsStore>, key: &str, cx: &mut TestAppContext) -> u64 {
    store.read_with(cx, |s, _| s.ci_reads(key))
}

/// SC-012 et AC-12.3 : deux fenêtres partagent une seule boucle ; le même échec relu n'alerte
/// qu'une fois ; après l'arrêt de la dernière, aucune lecture ne part.
#[gpui_kit::test]
fn deux_fenetres_partagent_une_lecture_et_l_arret_coupe_les_lectures(cx: &mut TestAppContext) {
    let (store, driver, forge) = setup(cx, "synth-user");
    let (one, two) = store.update(cx, |s, cx| {
        let d: Rc<dyn CiDriver> = driver.clone();
        (
            s.follow_ci(target(), d.clone(), cx),
            s.follow_ci(target(), d, cx),
        )
    });
    assert_eq!(one.key(), two.key());
    assert!(
        one.key()
            .starts_with("kernel|github.com/acme/app#12@synth-user"),
        "{}",
        one.key()
    );
    let key = one.key().to_string();
    cx.run_until_parked();
    assert_eq!(reads(&store, &key, cx), 1, "une lecture pour deux fenêtres");
    store.read_with(cx, |s, _| {
        let h = s.ci_history(&key).unwrap();
        assert_eq!(h.summary().verdict, Verdict::Failing);
        assert_eq!(h.alerts.len(), 1);
        assert!(s.ci_watching(&key));
    });
    assert_eq!(driver.waits.borrow().len(), 1);
    assert_eq!(
        driver.waits.borrow()[0].0,
        SETTLED_MS,
        "rien en cours : relecture espacée"
    );

    // Le même événement relu deux fois : aucune autre alerte.
    for expected in [2, 3] {
        fire(&driver, cx);
        assert_eq!(reads(&store, &key, cx), expected);
    }
    store.read_with(cx, |s, _| {
        assert_eq!(s.ci_history(&key).unwrap().alerts.len(), 1)
    });

    // Une fenêtre arrête : l'autre suit toujours.
    store.update(cx, |s, cx| s.unfollow_ci(one, cx));
    assert!(store.read_with(cx, |s, _| s.ci_watching(&key)));
    fire(&driver, cx);
    assert_eq!(reads(&store, &key, cx), 4);

    // La dernière arrête : plus aucune interrogation, l'état reste lisible et daté.
    store.update(cx, |s, cx| s.unfollow_ci(two, cx));
    let calls = forge.lock().unwrap().calls;
    while !driver.waits.borrow().is_empty() {
        fire(&driver, cx);
    }
    driver.now.set(NOW + 3_600_000);
    cx.run_until_parked();
    assert_eq!(reads(&store, &key, cx), 4);
    assert_eq!(
        forge.lock().unwrap().calls,
        calls,
        "aucun appel après l'arrêt"
    );
    store.read_with(cx, |s, _| {
        assert!(!s.ci_watching(&key));
        let h = s.ci_history(&key).unwrap();
        assert_eq!(h.status, CiStatus::Fresh);
        assert_eq!(h.last_read_ms, Some(NOW));
    });
    assert!(
        !store.update(cx, |s, cx| s.refresh_ci(&key, cx)),
        "« Actualiser » ne relance pas un suivi arrêté"
    );
}

/// Une fiche fermée sans lâcher explicitement son suivi : la boucle s'arrête avant de lire.
#[gpui_kit::test]
fn une_fiche_detruite_n_envoie_plus_rien(cx: &mut TestAppContext) {
    let (store, driver, forge) = setup(cx, "synth-user");
    let follow = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    let key = follow.key().to_string();
    cx.run_until_parked();
    assert_eq!(reads(&store, &key, cx), 1);
    drop(follow);
    let calls = forge.lock().unwrap().calls;
    fire(&driver, cx);
    assert_eq!(reads(&store, &key, cx), 1);
    assert_eq!(forge.lock().unwrap().calls, calls);
    assert!(
        driver.waits.borrow().is_empty(),
        "aucune nouvelle attente programmée"
    );
    assert!(!store.read_with(cx, |s, _| s.ci_watching(&key)));
}

/// AC-12.3 : le quota suspend toute lecture jusqu'à la date donnée par la forge.
#[gpui_kit::test]
fn le_quota_suspend_les_lectures_jusqu_a_la_remise_a_zero(cx: &mut TestAppContext) {
    let (store, driver, forge) = setup(cx, "synth-user");
    forge.lock().unwrap().limited = true;
    let follow = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    let key = follow.key().to_string();
    cx.run_until_parked();
    let reset = (NOW / 1000 + 600) * 1000;
    store.read_with(cx, |s, _| {
        let h = s.ci_history(&key).unwrap();
        assert!(matches!(&h.status, CiStatus::Limited(r) if r == "GitHub read limit reached"));
        assert_eq!(h.not_before_ms, Some(reset));
        assert_eq!(h.status_at_ms, Some(NOW));
    });
    assert_eq!(
        driver.waits.borrow()[0].0,
        600_000,
        "attente de la remise à zéro"
    );
    assert!(
        !store.update(cx, |s, cx| s.refresh_ci(&key, cx)),
        "« Actualiser » respecte le quota"
    );
    // L'attente finit plus tôt que prévu (mise en veille, horloge) : aucune lecture avant l'heure.
    driver.now.set(reset - 1_000);
    fire(&driver, cx);
    assert_eq!(reads(&store, &key, cx), 1);
    assert_eq!(driver.waits.borrow()[0].0, 1_000);
    driver.now.set(reset);
    forge.lock().unwrap().limited = false;
    fire(&driver, cx);
    assert_eq!(reads(&store, &key, cx), 2);
    store.read_with(cx, |s, _| {
        assert_eq!(s.ci_history(&key).unwrap().status, CiStatus::Fresh)
    });
    store.update(cx, |s, cx| s.unfollow_ci(follow, cx));
}

/// Un autre compte `gh` : le suivi s'arrête de lui-même, sans lire les contrôles.
#[gpui_kit::test]
fn un_autre_compte_arrete_le_suivi(cx: &mut TestAppContext) {
    let (store, driver, forge) = setup(cx, "someone-else");
    let follow = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    let key = follow.key().to_string();
    cx.run_until_parked();
    assert_eq!(forge.lock().unwrap().calls, 1, "seul le compte est lu");
    assert!(driver.waits.borrow().is_empty());
    store.read_with(cx, |s, _| {
        assert!(!s.ci_watching(&key));
        assert!(matches!(&s.ci_history(&key).unwrap().status, CiStatus::AccountChanged(a) if a == "someone-else"));
        assert!(s.ci_history(&key).unwrap().revisions.is_empty());
    });
    drop(follow);
    forge.lock().unwrap().account = "synth-user".into();
    let _next = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        assert_eq!(s.ci_history(&key).unwrap().status, CiStatus::Fresh)
    });
}

/// Arrêt pendant une lecture : sa réponse arrive ensuite et n'est jamais appliquée ;
/// « Actualiser » n'ajoute pas une seconde lecture à celle en vol.
#[gpui_kit::test]
fn la_reponse_d_un_suivi_arrete_est_ignoree(cx: &mut TestAppContext) {
    let (store, driver, forge) = setup(cx, "synth-user");
    driver.hold.set(true);
    let follow = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    let key = follow.key().to_string();
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.ci_reading(&key)));
    assert!(
        !store.update(cx, |s, cx| s.refresh_ci(&key, cx)),
        "une lecture à la fois"
    );
    store.update(cx, |s, cx| s.unfollow_ci(follow, cx));
    for gate in driver.gates.borrow_mut().drain(..) {
        let _ = gate.send(());
    }
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        let h = s.ci_history(&key).unwrap();
        assert_eq!(h.head, None, "réponse d'un suivi arrêté ignorée");
        assert_eq!(h.status, CiStatus::Pending);
        assert!(!s.ci_reading(&key));
    });
    assert_eq!(reads(&store, &key, cx), 1);
    assert!(driver.waits.borrow().is_empty());
    let _ = forge;
}

#[gpui_kit::test]
fn crv_a07_quota_apres_reconnexion(cx: &mut TestAppContext) {
    let (store, driver, forge) = setup(cx, "synth-user");
    forge.lock().unwrap().limited = true;
    driver.hold.set(true);
    let follow = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    cx.run_until_parked();
    store.update(cx, |s, _| s.epoch += 1);
    driver.gates.borrow_mut().remove(0).send(()).unwrap();
    cx.run_until_parked();
    let reset = (NOW / 1000 + 600) * 1000;
    store.read_with(cx, |s, _| {
        let h = s.ci_history(follow.key()).unwrap();
        assert_eq!(h.status, CiStatus::Pending);
        assert_eq!(h.not_before_ms, Some(reset));
    });
    assert!(!store.update(cx, |s, cx| s.refresh_ci(follow.key(), cx)));
    store.update(cx, |s, _| {
        let protocol = s.rpc_protocol;
        s.rpc_protocol = Some(1);
        assert_ne!(s.ci_key(&target()), follow.key());
        assert!(s.ci_history(&s.ci_key(&target())).is_none());
        s.rpc_protocol = protocol;
    });
    driver.hold.set(false);
    driver.now.set(reset);
    forge.lock().unwrap().limited = false;
    fire(&driver, cx);
    assert_eq!(reads(&store, follow.key(), cx), 2);
    store.update(cx, |s, cx| s.unfollow_ci(follow, cx));
}

#[gpui_kit::test]
fn crs_a05_destinataires_du_signal_avant_abonnement(cx: &mut TestAppContext) {
    use crate::review::actions::correction::CorrectionKey;
    let (store, driver, _) = setup(cx, "synth-user");
    driver.hold.set(true);
    let other = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    cx.run_until_parked();
    store.update(cx, |s, cx| {
        s.link = crate::store::HarnessLink::Ready;
        s.tasks.insert("t".into(), serde_json::from_value(json!({
            "taskId":"t","repo":"/synthetique/app","engine":"codex","state":"idle"
        })).unwrap());
        let key = CorrectionKey::new(target().pr, "synth-user", "t", &s.draft_profile(), "local", A).unwrap();
        let ancien = s.watch_pr_head(&key);
        let b = "b".repeat(40);
        s.observe_ci_head(&target(), 1, &b);
        assert!(ancien.get().is_none());
        let neuf = s.watch_pr_head(&key);
        let suivi = s.follow_ci_for(Some("t"), target(), driver.clone(), cx);
        assert!(ancien.get().is_some() && neuf.get().is_none());
        s.observe_ci_head(&target(), 1, &b);
        assert!(neuf.get().is_some());
        s.unfollow_ci(suivi, cx);
        let abandon = s.watch_pr_head(&key);
        s.observe_ci_head(&target(), 1, &b);
        assert!(abandon.get().is_none());
        s.epoch += 1;
        let actuel = s.watch_pr_head(&key);
        let _suivi = s.follow_ci_for(Some("t"), target(), driver, cx);
        s.observe_ci_head(&target(), 1, &b);
        assert!(actuel.get().is_none());
        assert_eq!(s.ci_reads(other.key()), 1);
    });
}

/// Tout est terminé : la tête se relit seule chaque minute, en une requête. Un nouveau commit
/// relance aussitôt une lecture entière ; sinon elle attend ses cinq minutes. La PR refermée se
/// voit aussi, et ses contrôles ne se lisent plus.
#[gpui_kit::test]
fn une_nouvelle_tete_se_voit_en_une_minute(cx: &mut TestAppContext) {
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb2";
    let (store, driver, forge) = setup(cx, "synth-user");
    driver.heads.set(true);
    let follow = store.update(cx, |s, cx| s.follow_ci(target(), driver.clone(), cx));
    let key = follow.key().to_string();
    cx.run_until_parked();
    let minute = |driver: &TestDriver, cx: &mut TestAppContext| {
        assert_eq!(driver.waits.borrow()[0].0, HEAD_MS);
        driver.now.set(driver.now.get() + HEAD_MS as i64);
        fire(driver, cx);
    };
    let calls = forge.lock().unwrap().calls;
    minute(&driver, cx);
    assert_eq!((reads(&store, &key, cx), forge.lock().unwrap().calls), (1, calls + 1), "une requête, aucune lecture entière");

    forge.lock().unwrap().head = Some(B);
    minute(&driver, cx);
    assert_eq!(reads(&store, &key, cx), 2);
    store.read_with(cx, |s, _| {
        let h = s.ci_history(&key).unwrap();
        assert_eq!((h.head.as_deref(), h.current().map(|r| r.checks.len())), (Some(B), Some(1)));
        assert!(!s.ci_closed(&key));
    });

    // Sans changement, la lecture entière revient à son échéance, pas avant.
    for _ in 0..4 {
        minute(&driver, cx);
        assert_eq!(reads(&store, &key, cx), 2);
    }
    minute(&driver, cx);
    assert_eq!(reads(&store, &key, cx), 3);

    forge.lock().unwrap().closed = true;
    for _ in 0..6 {
        minute(&driver, cx);
        assert_eq!(reads(&store, &key, cx), 3);
        store.read_with(cx, |s, _| assert!(s.ci_closed(&key) && s.ci_history(&key).unwrap().status == CiStatus::Fresh));
    }
    forge.lock().unwrap().closed = false;
    minute(&driver, cx);
    assert_eq!((reads(&store, &key, cx), store.read_with(cx, |s, _| s.ci_closed(&key))), (4, false), "rouverte");

    // Refermée juste avant une lecture entière : son échec se comprend deux secondes après.
    forge.lock().unwrap().closed = true;
    store.update(cx, |s, cx| assert!(s.refresh_ci(&key, cx)));
    cx.run_until_parked();
    assert_eq!(reads(&store, &key, cx), 5);
    assert_eq!(driver.waits.borrow().last().map(|(ms, _)| *ms), Some(AFTER_FAILURE_MS));
    while driver.waits.borrow().len() > 1 {
        fire(&driver, cx);
    }
    fire(&driver, cx);
    assert!(store.read_with(cx, |s, _| s.ci_closed(&key)));

    // Quota atteint : la forge fixe l'attente. L'arrêt coupe tout.
    forge.lock().unwrap().limited = true;
    minute(&driver, cx);
    assert_eq!(reads(&store, &key, cx), 5);
    assert!(store.read_with(cx, |s, _| s.ci_history(&key).unwrap().not_before_ms) > Some(driver.now.get()));
    store.update(cx, |s, cx| s.unfollow_ci(follow, cx));
    let calls = forge.lock().unwrap().calls;
    while !driver.waits.borrow().is_empty() {
        fire(&driver, cx);
    }
    assert_eq!(forge.lock().unwrap().calls, calls);
}
