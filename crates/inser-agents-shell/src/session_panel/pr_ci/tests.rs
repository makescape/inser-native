//! T065 · Lignes de la section « Contrôles » (rôles et libellés accessibles, anglais puis
//! français) et cycle de vie du suivi dans une fiche rendue. Aucune commande, aucun réseau :
//! les lectures sont des résultats synthétiques rendus par un double de `CiDriver`.

use std::cell::{Cell, RefCell};

use futures::channel::oneshot;
use gpui_kit::AppContext as _;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_ci::{
    CheckSource, CiOutcome, Observation, Required, RequiredCheck, RevisionChecks,
};
use inser_core::session_panel::pr_link::{
    ForgeState, LinkOrigin, LinkReport, Lookup, PrRef, PrSnapshot,
};

use super::*;

const NOW: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb2";

fn pr() -> PrRef {
    PrRef::github("kev", "app", 12).unwrap()
}

fn target() -> CiTarget {
    CiTarget::new(&pr(), "synth-user", A).unwrap()
}

fn check(id: u64, name: &str, sha: &str, outcome: CheckOutcome, required: Option<bool>) -> CiCheck {
    CiCheck {
        source: CheckSource::Run,
        name: name.into(),
        app: Some("github-actions".into()),
        app_id: Some(15368),
        id,
        attempt: 1,
        attempts: 1,
        status: if outcome == CheckOutcome::Pending {
            "in_progress".into()
        } else {
            "completed".into()
        },
        conclusion: match outcome {
            CheckOutcome::Passed => Some("success".into()),
            CheckOutcome::Failed => Some("failure".into()),
            _ => None,
        },
        outcome,
        required,
        sha: sha.into(),
        tested: Tested::Head,
        url: format!("https://github.com/kev/app/runs/{id}"),
        excerpt: (outcome == CheckOutcome::Failed && id % 2 == 0)
            .then(|| "assertion failed: left == right".into()),
        completed_at: None,
    }
}

fn observed(
    seq: u64,
    at: i64,
    head: &str,
    revs: Vec<(&str, Vec<CiCheck>)>,
    required: &[&str],
) -> CiReading {
    CiReading {
        target: target(),
        seq,
        read_at_ms: at,
        outcome: CiOutcome::Observed(Observation {
            head: head.into(),
            base_ref: "main".into(),
            state: "open".into(),
            revisions: revs
                .into_iter()
                .map(|(sha, checks)| RevisionChecks {
                    sha: sha.into(),
                    tested: Tested::Head,
                    checks,
                    complete: true,
                })
                .collect(),
            required: Required::Known(
                required
                    .iter()
                    .map(|c| RequiredCheck {
                        context: (*c).into(),
                        app_id: None,
                    })
                    .collect(),
            ),
        }),
        not_before_ms: None,
    }
}

/// AC-12.1 : un test requis en échec et un contrôle facultatif réussi sur A.
fn red_on_a() -> CiHistory {
    let mut h = CiHistory::new(target());
    h.apply(&observed(
        1,
        NOW,
        A,
        vec![(
            A,
            vec![
                check(10, "test", A, CheckOutcome::Failed, Some(true)),
                check(11, "lint", A, CheckOutcome::Passed, Some(false)),
            ],
        )],
        &["test"],
    ));
    h
}

fn labels(lines: &[CiLine]) -> Vec<(&str, CiRole, &str)> {
    lines
        .iter()
        .map(|l| (l.id.as_str(), l.role, l.label.as_str()))
        .collect()
}

#[test]
fn ac_12_1_le_bloquant_est_isole_et_son_detail_donne_extrait_et_lien() {
    let h = red_on_a();
    let lines = ci_lines(0, &h, true, Some(A), None, NOW + 2 * MIN);
    assert_eq!(
        labels(&lines),
        vec![
            (
                "agents-sp-ci-0-verdict",
                CiRole::Status,
                "Checks failing · test blocks this pull request"
            ),
            (
                "agents-sp-ci-0-fresh",
                CiRole::Label,
                "Read 2 min ago as synth-user · following"
            ),
            (
                "agents-sp-ci-0-alert-0",
                CiRole::Status,
                "New failure: test (attempt 1) on aaaaaaa"
            ),
            (
                "agents-sp-ci-0-check-0",
                CiRole::Button,
                "test · Failed · required · attempt 1/1 · head aaaaaaa"
            ),
            (
                "agents-sp-ci-0-check-1",
                CiRole::Button,
                "lint · Passed · optional · attempt 1/1 · head aaaaaaa"
            ),
        ]
    );
    assert_eq!(
        lines[3].tone,
        CiTone::Danger,
        "le bloquant est en tête et en rouge"
    );
    let key = lines[3].check.clone().unwrap().0;
    let opened = ci_lines(0, &h, true, Some(A), Some(&key), NOW);
    assert_eq!(opened[3].check.as_ref().map(|(_, o)| *o), Some(true));
    assert_eq!(
        labels(&opened[4..6]),
        vec![
            (
                "agents-sp-ci-0-check-0-excerpt",
                CiRole::Label,
                "assertion failed: left == right"
            ),
            (
                "agents-sp-ci-0-check-0-link",
                CiRole::Button,
                "Copy the run link of test"
            ),
        ]
    );
    assert_eq!(
        opened[5].url.as_deref(),
        Some("https://github.com/kev/app/runs/10")
    );
    with_language(Language::French, || {
        let fr = ci_lines(0, &h, true, Some(A), Some(&key), NOW + 2 * MIN);
        assert_eq!(
            fr[0].label,
            "Contrôles en échec · test bloque cette pull request"
        );
        assert_eq!(
            fr[1].label,
            "Lus il y a 2 min avec synth-user · suivi actif"
        );
        assert_eq!(fr[2].label, "Nouvel échec : test (essai 1) sur aaaaaaa");
        assert_eq!(
            fr[3].label,
            "test · Échec · requis · essai 1/1 · tête aaaaaaa"
        );
        assert_eq!(fr[5].label, "Copier le lien du run de test");
        assert_eq!(
            fr[6].label,
            "lint · Réussi · facultatif · essai 1/1 · tête aaaaaaa"
        );
    });
}

#[test]
fn ac_12_2_b_remplace_a_sans_vert_et_a_reste_historique() {
    let mut h = red_on_a();
    // B lu sans résultat, puis le vert tardif de A rangé dans son historique.
    h.apply(&observed(2, NOW + MIN, B, vec![(B, vec![])], &["test"]));
    let mut green = check(12, "test", A, CheckOutcome::Passed, Some(true));
    green.attempt = 2;
    green.attempts = 2;
    let mut first = check(10, "test", A, CheckOutcome::Failed, Some(true));
    first.attempts = 2;
    h.apply(&observed(
        3,
        NOW + 2 * MIN,
        B,
        vec![(A, vec![first, green])],
        &["test"],
    ));
    let lines = ci_lines(1, &h, true, Some(A), None, NOW + 2 * MIN);
    let l = labels(&lines);
    assert_eq!(
        l[0],
        (
            "agents-sp-ci-1-verdict",
            CiRole::Status,
            "Checks running or expected · not green"
        )
    );
    assert!(l.contains(&(
        "agents-sp-ci-1-moved",
        CiRole::Label,
        "Checks on bbbbbbb (the card shows aaaaaaa). Refresh before relying on bbbbbbb."
    )));
    assert!(l.contains(&(
        "agents-sp-ci-1-missing-0",
        CiRole::Label,
        "test · Expected · required · no result on head bbbbbbb"
    )));
    assert!(l.contains(&(
        "agents-sp-ci-1-earlier-0",
        CiRole::Label,
        "Earlier revision aaaaaaa · 1 passed · 0 failed · 0 other · history only"
    )));
    assert!(
        !l.iter().any(|(id, ..)| id.contains("alert")),
        "l'alerte de A n'est plus celle de la tête"
    );
    assert!(!h.summary().merge_ready);
    with_language(Language::French, || {
        let fr = ci_lines(1, &h, true, Some(A), None, NOW);
        assert_eq!(fr[0].label, "Contrôles en cours ou attendus · pas au vert");
        assert!(
            fr.iter()
                .any(|l| l.label == "test · Attendu · requis · aucun résultat sur la tête bbbbbbb")
        );
        assert!(fr.iter().any(|l| l.label
            == "Révision précédente aaaaaaa · 1 réussis · 0 en échec · 0 autres · historique seulement"));
    });
}

#[test]
fn ac_12_3_quota_puis_arret_date_motif_et_lien_a_la_place_de_l_extrait() {
    let mut h = red_on_a();
    h.apply(&CiReading {
        target: target(),
        seq: 2,
        read_at_ms: NOW + 5 * MIN,
        outcome: CiOutcome::Limited("GitHub read limit reached".into()),
        not_before_ms: Some(NOW + 15 * MIN),
    });
    // Le journal du contrôle bloquant n'est pas accessible : aucun extrait.
    let key = h.summary().blocking[0].attempt_key();
    if let Some(r) = h.revisions.iter_mut().find(|r| r.sha == A) {
        r.checks.iter_mut().for_each(|c| c.excerpt = None);
    }
    let now = NOW + 6 * MIN;
    let following = ci_lines(0, &h, true, Some(A), Some(&key), now);
    assert!(labels(&following).contains(&(
        "agents-sp-ci-0-status",
        CiRole::Status,
        "GitHub read limit reached (1 min ago) · next read allowed in 9 min"
    )));
    assert_eq!(
        following[1].label,
        "Read 6 min ago as synth-user · following"
    );
    let stopped = ci_lines(0, &h, false, Some(A), Some(&key), now);
    let l = labels(&stopped);
    assert_eq!(
        l[1],
        (
            "agents-sp-ci-0-fresh",
            CiRole::Label,
            "Last read 6 min ago as synth-user · not following"
        )
    );
    assert_eq!(
        l[2],
        (
            "agents-sp-ci-0-status",
            CiRole::Status,
            "GitHub read limit reached (1 min ago)"
        )
    );
    assert!(l.contains(&(
        "agents-sp-ci-0-check-0-excerpt",
        CiRole::Label,
        "No excerpt available. Copy the run link to read it on GitHub."
    )));
    assert!(
        stopped
            .iter()
            .any(|l| l.url.as_deref() == Some("https://github.com/kev/app/runs/10"))
    );
    with_language(Language::French, || {
        let fr = ci_lines(0, &h, false, Some(A), Some(&key), now);
        assert_eq!(
            fr[1].label,
            "Dernière lecture il y a 6 min avec synth-user · suivi arrêté"
        );
        assert_eq!(fr[2].label, "GitHub read limit reached (il y a 1 min)");
        assert!(fr.iter().any(|l| l.label
            == "Aucun extrait disponible. Copie le lien du run pour le lire sur GitHub."));
        let fr = ci_lines(0, &h, true, Some(A), None, now);
        assert_eq!(
            fr[2].label,
            "GitHub read limit reached (il y a 1 min) · prochaine lecture permise dans 9 min"
        );
    });
}

#[test]
fn libelles_des_etats_et_des_cibles() {
    let mut c = check(10, "e2e", A, CheckOutcome::Failed, None);
    c.conclusion = Some("timed_out".into());
    c.tested = Tested::Merge;
    assert_eq!(
        check_label(&c),
        "e2e · Timed out · required unknown · attempt 1/1 · test merge aaaaaaa"
    );
    assert_eq!(wait_label(30_000), "1 min");
    assert_eq!(wait_label(90 * MIN), "2 h");
    let mut h = CiHistory::new(target());
    assert_eq!(verdict_label(&h), "Checks not read yet");
    h.apply(&CiReading {
        target: target(),
        seq: 1,
        read_at_ms: NOW,
        outcome: CiOutcome::AccountChanged("other".into()),
        not_before_ms: None,
    });
    assert_eq!(
        status_line(&h, true, NOW).as_deref(),
        Some("GitHub now reads as other: checks are no longer read for synth-user")
    );
    // Règles illisibles : jamais vert.
    let mut unknown = CiHistory::new(target());
    let mut reading = observed(
        1,
        NOW,
        A,
        vec![(A, vec![check(11, "test", A, CheckOutcome::Passed, None)])],
        &[],
    );
    if let CiOutcome::Observed(o) = &mut reading.outcome {
        o.required = Required::Unknown("illisible".into());
    }
    unknown.apply(&reading);
    assert_eq!(
        verdict_label(&unknown),
        "Required checks unknown · not green"
    );
    // Une PR ancienne ou une révision abrégée ne se suit pas.
    let snapshot = PrSnapshot {
        pr: pr(),
        title: "Remise".into(),
        url: pr().url(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("kev".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/task-c".into(),
        head_sha: A.into(),
        observed_at_ms: NOW,
        account: "synth-user".into(),
    };
    let fresh = ActiveLink {
        pr: pr(),
        origin: LinkOrigin::Manual,
        saved: true,
        snapshot: Some(snapshot.clone()),
        fresh: true,
    };
    assert_eq!(ci_target(&fresh), Ok(target()));
    let stale = ActiveLink {
        fresh: false,
        ..fresh.clone()
    };
    assert_eq!(
        ci_target(&stale).unwrap_err(),
        "Read the pull request again to follow its checks"
    );
    let short = ActiveLink {
        snapshot: Some(PrSnapshot {
            head_sha: "aaaaaaa".into(),
            ..snapshot
        }),
        ..fresh
    };
    assert!(ci_target(&short).is_err());
    with_language(Language::French, || {
        assert_eq!(
            check_label(&c),
            "e2e · Délai dépassé · requis inconnu · essai 1/1 · fusion provisoire aaaaaaa"
        );
        assert_eq!(
            ci_target(&stale).unwrap_err(),
            "Relis la pull request pour suivre ses contrôles"
        );
        assert_eq!(
            verdict_label(&unknown),
            "Contrôles requis inconnus · pas au vert"
        );
    });
}

/// Le double : chaque lecture rend A avec `test` en échec ; les attentes sont tenues par le test.
struct Driver {
    reads: Cell<u32>,
    waits: RefCell<Vec<oneshot::Sender<()>>>,
}

impl CiDriver for Driver {
    fn read(&self, target: CiTarget, seq: u64, now_ms: i64, _: &mut App) -> Task<CiReading> {
        self.reads.set(self.reads.get() + 1);
        let mut reading = observed(
            seq,
            now_ms,
            A,
            vec![(
                A,
                vec![check(10, "test", A, CheckOutcome::Failed, Some(true))],
            )],
            &["test"],
        );
        reading.target = target;
        Task::ready(reading)
    }

    fn wait(&self, _: u64, cx: &mut App) -> Task<()> {
        let (tx, rx) = oneshot::channel();
        self.waits.borrow_mut().push(tx);
        cx.background_executor().spawn(async move {
            let _ = rx.await;
        })
    }

    fn now_ms(&self) -> i64 {
        NOW
    }
}

/// La fiche rendue suit les contrôles d'une PR lue, puis le retrait de la liaison et le
/// changement de profil arrêtent toute lecture. Aucune commande, aucun appel au harness.
#[gpui_kit::test]
fn le_suivi_s_arrete_avec_la_liaison_et_avec_la_fiche(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{
        HarnessClient,
        mock::{MockHarness, MockOptions},
        set_harness_client,
    };
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{HarnessLink, View};
    use serde_json::json;

    let mock = MockHarness::new(MockOptions::instant());
    let (window, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_agents_ui::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec!["tache".into()];
            s.tasks.insert(
                "tache".into(),
                serde_json::from_value(json!({"taskId":"tache","repo":"C:/Projets/inser","engine":"codex","state":"idle"})).unwrap(),
            );
            s
        });
        AgentsStore::set_global(cx, store);
        SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
    });
    let render = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    let snapshot = PrSnapshot {
        pr: pr(),
        title: "Remise".into(),
        url: pr().url(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("kev".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/task-c".into(),
        head_sha: A.into(),
        observed_at_ms: NOW,
        account: "synth-user".into(),
    };
    let driver = Rc::new(Driver {
        reads: Cell::new(0),
        waits: RefCell::new(Vec::new()),
    });
    let link_and_follow = |cx: &mut gpui_kit::TestAppContext| {
        view.update(cx, |view, cx| {
            view.choose_link(snapshot.clone(), LinkOrigin::Manual, cx);
            let card = view.card.as_mut().unwrap();
            // Une lecture fraîche de la PR pour le compte courant.
            card.link.report = Some(LinkReport { host: None, unread: None,
                read_at_ms: NOW,
                forge: ForgeState::Ready("synth-user".into()),
                remotes: vec![],
                links: vec![(pr(), Lookup::Found(snapshot.clone()))],
                published: None,
                suggestion: None,
            });
            let active = card.link.resolution().active[0].clone();
            assert!(active.fresh);
            view.follow_checks_with(ci_target(&active).unwrap(), driver.clone(), cx);
        });
        render(cx);
    };
    let key = cx.update(|cx| AgentsStore::global(cx).read(cx).ci_key(&target()));
    let watching = |cx: &mut gpui_kit::TestAppContext| {
        cx.update(|cx| AgentsStore::global(cx).read(cx).ci_watching(&key))
    };

    render(cx);
    link_and_follow(cx);
    assert!(watching(cx));
    assert_eq!(driver.reads.get(), 1);
    cx.update(|cx| {
        let h = AgentsStore::global(cx)
            .read(cx)
            .ci_history(&key)
            .cloned()
            .unwrap();
        assert_eq!(h.alerts.len(), 1);
        assert_eq!(h.summary().verdict, Verdict::Failing);
    });
    // Le rendu garde le suivi tant que la PR reste liée et lue avec ce compte.
    render(cx);
    view.read_with(cx, |view, _| {
        assert!(view.card.as_ref().unwrap().ci.follow.is_some())
    });

    // Délier : la fiche lâche le suivi au rendu suivant, plus aucune lecture.
    view.update(cx, |view, cx| view.unlink(pr(), cx));
    render(cx);
    view.read_with(cx, |view, _| {
        assert!(view.card.as_ref().unwrap().ci.follow.is_none())
    });
    assert!(!watching(cx));
    for tx in driver.waits.borrow_mut().drain(..) {
        let _ = tx.send(());
    }
    cx.run_until_parked();
    assert_eq!(driver.reads.get(), 1, "aucune lecture après le retrait");

    // De nouveau suivie, puis le profil change : la fiche part, le suivi aussi.
    link_and_follow(cx);
    assert!(watching(cx));
    let reads = driver.reads.get();
    view.update(cx, |view, cx| {
        view.store.update(cx, |s, cx| {
            s.epoch += 1;
            cx.notify();
        })
    });
    cx.run_until_parked();
    // La fiche de l'ancien profil est partie ; une fiche rouverte ne reprend aucun suivi.
    view.read_with(cx, |view, _| {
        assert!(view.card.as_ref().is_none_or(|c| c.ci.follow.is_none()))
    });
    assert!(!watching(cx));
    for tx in driver.waits.borrow_mut().drain(..) {
        let _ = tx.send(());
    }
    cx.run_until_parked();
    assert_eq!(
        driver.reads.get(),
        reads,
        "aucune lecture après la fermeture de la fiche"
    );
    assert!(mock.calls_to("harness_publish_changes").is_empty());
}

#[test]
fn pas_de_verdict_vert_si_la_fiche_et_les_controles_divergent() {
    let mut h = red_on_a();
    let green = check(12, "test", A, CheckOutcome::Passed, Some(true));
    h.apply(&observed(
        2,
        NOW + MIN,
        A,
        vec![(A, vec![green])],
        &["test"],
    ));
    assert!(h.summary().merge_ready);
    assert!(!ci_lines(0,&h,true,Some(A),None,NOW+MIN).iter().any(|l|l.id.contains("-alert-")));
    assert_eq!(
        ci_lines(0, &h, true, Some(A), None, NOW + MIN)[0].label,
        "Required checks passed"
    );
    assert_eq!(
        ci_lines(0, &h, true, Some(B), None, NOW + MIN)[0].label,
        "Revision differs · refresh the pull request"
    );
}

#[test]
fn sans_controle_requis_le_verdict_ne_parle_pas_de_requis_reussis() {
    // GH2 : dépôt public sans protection, `lint` facultatif en échec, `tests` facultatif réussi.
    let mut optional_red = CiHistory::new(target());
    optional_red.apply(&observed(
        1,
        NOW,
        A,
        vec![(
            A,
            vec![
                check(10, "recette/lint", A, CheckOutcome::Failed, Some(false)),
                check(11, "recette/tests", A, CheckOutcome::Passed, Some(false)),
            ],
        )],
        &[],
    ));
    let mut optional_green = CiHistory::new(target());
    optional_green.apply(&observed(
        1,
        NOW,
        A,
        vec![(A, vec![check(11, "recette/tests", A, CheckOutcome::Passed, Some(false))])],
        &[],
    ));
    let mut two_green = CiHistory::new(target());
    two_green.apply(&observed(
        1,
        NOW,
        A,
        vec![(
            A,
            vec![
                check(11, "recette/tests", A, CheckOutcome::Passed, Some(false)),
                check(13, "recette/build", A, CheckOutcome::Passed, Some(false)),
            ],
        )],
        &[],
    ));
    assert_eq!(verdict_label(&optional_red), "An optional check failed · no check is required");
    assert_eq!(verdict_label(&optional_green), "No required check · 1 optional check passed");
    assert_eq!(verdict_label(&two_green), "No required check · 2 optional checks passed");
    with_language(Language::French, || {
        assert_eq!(verdict_label(&optional_red), "Un contrôle facultatif a échoué · aucun contrôle n’est requis");
        assert_eq!(verdict_label(&optional_green), "Aucun contrôle requis · 1 contrôle facultatif réussi");
        assert_eq!(verdict_label(&two_green), "Aucun contrôle requis · 2 contrôles facultatifs réussis");
    });
    // Avec un contrôle requis réellement réussi, le libellé reste celui des requis.
    let mut required_green = red_on_a();
    required_green.apply(&observed(
        2,
        NOW + MIN,
        A,
        vec![(
            A,
            vec![
                check(12, "test", A, CheckOutcome::Passed, Some(true)),
                check(14, "lint", A, CheckOutcome::Failed, Some(false)),
            ],
        )],
        &["test"],
    ));
    assert_eq!(verdict_label(&required_green), "An optional check failed · required checks passed");
}
