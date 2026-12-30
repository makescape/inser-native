//! T069 · Libellés anglais puis français, modèle de la section, et fiche rendue : lecture
//! partielle puis complète, réponses hors d'ordre ou d'un autre compte ignorées, liaison retirée,
//! brouillon intact. Aucun appel à GitHub ni au harness (pas de `Core`).

use super::*;
use gpui_kit::AppContext as _;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_discussions::{
    Anchor, DiffSide, GeneralComment, LocalVersion, Source,
};
use inser_core::session_panel::pr_link::{
    ForgeState, LinkOrigin, LinkReport, Lookup, PrRef, PrSnapshot,
};

const FOLDER: &str = "/synth/worktrees/task-a";

fn head() -> String {
    format!("1212aaa{}", "2".repeat(33))
}

fn old() -> String {
    format!("0b0b0b0{}", "0".repeat(33))
}

fn snapshot(account: &str) -> PrSnapshot {
    PrSnapshot {
        pr: PrRef::github("acme", "app", 12).unwrap(),
        title: "Remise".into(),
        url: "https://github.com/acme/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/task-a".into(),
        head_sha: head(),
        observed_at_ms: 1_000,
        account: account.into(),
    }
}

fn key() -> DiscussionKey {
    DiscussionKey::new(
        PrRef::github("acme", "app", 12).unwrap(),
        "synth-user",
        &head(),
    )
    .unwrap()
}

fn thread(n: u32, path: &str, resolved: bool, outdated: bool) -> ReviewThread {
    let anchor = |line: u32, commit: String| Anchor {
        start_line: None,
        line: Some(line),
        side: DiffSide::Right,
        commit: Some(commit),
    };
    ReviewThread {
        id: format!("PRRT_{n}"),
        comment_id: Some(900 + u64::from(n)),
        url: format!(
            "https://github.com/acme/app/pull/12#discussion_r{}",
            900 + n
        ),
        author: Some("relectrice".into()),
        path: path.into(),
        path_changed: false,
        file_level: false,
        resolved,
        outdated,
        resolved_by: resolved.then(|| "relectrice".into()),
        current: (!outdated).then(|| anchor(10, head())),
        original: Some(anchor(7, old())),
        excerpt: "@@ -1 +1 @@\n+c".into(),
        body: format!("Demande {n}\nsuite"),
        comments: 2,
        last_at_ms: Some(1_000),
        last_author: Some("kev".into()),
        carried: false,
    }
}

/// Quatre retours : fil ouvert, fil résolu, fil ancien (fichier renommé), commentaire général,
/// et un verdict de changements demandés. `partial` : la seconde page des fils manque.
fn report(open_resolved: bool, partial: bool) -> DiscussionReport {
    let mut r = DiscussionReport::unread(key(), 1_000);
    r.general = Source {
        items: vec![GeneralComment {
            id: 1,
            url: "https://github.com/acme/app/pull/12#issuecomment-1".into(),
            author: Some("lecteur".into()),
            body: "Merci".into(),
            created_at_ms: None,
            updated_at_ms: None,
        }],
        pages: 1,
        gap: None,
    };
    r.verdicts = Source {
        items: vec![Verdict {
            id: 1,
            url: "https://github.com/acme/app/pull/12#pullrequestreview-1".into(),
            author: Some("relectrice".into()),
            state: VerdictState::ChangesRequested,
            commit: Some(head()),
            submitted_at_ms: Some(1_000),
            body: "À reprendre".into(),
            superseded: false,
            on_head: true,
        }],
        pages: 1,
        gap: None,
    };
    let mut threads = vec![
        thread(1, "src/a.rs", open_resolved, false),
        thread(2, "src/b.rs", true, false),
    ];
    if !partial {
        threads.push(thread(3, "src/old_name.rs", false, true));
    }
    r.threads = Source {
        items: threads,
        pages: if partial { 1 } else { 2 },
        gap: partial.then(|| Gap::Unavailable("connexion à api.github.com impossible".into())),
    };
    r.merge = Ok(MergeState {
        mergeable: Mergeability::Unknown,
        detail: Some("unknown".into()),
        base_ref: "main".into(),
        head_sha: head(),
    });
    r.local = Ok(LocalVersion {
        folder: FOLDER.into(),
        root: FOLDER.into(),
        head: head(),
        changed_paths: vec![],
        truncated: false,
    });
    r
}

#[test]
fn libelles_anglais_puis_francais() {
    let t = thread(1, "src/a.rs", false, false);
    let gone = thread(3, "src/old_name.rs", false, true);
    let merge = |mergeable| {
        Ok(MergeState {
            mergeable,
            detail: None,
            base_ref: "main".into(),
            head_sha: head(),
        })
    };
    assert_eq!(count_label(Count::Exact(0)), "No active request");
    assert_eq!(count_label(Count::Exact(1)), "1 active request");
    assert_eq!(
        count_label(Count::AtLeast(2)),
        "At least 2 active requests · incomplete read"
    );
    assert_eq!(filter_label(Filter::Active, 1), "Active (1)");
    assert_eq!(
        folded_label(GroupKind::Resolved, 2),
        "Resolved threads (2) · show"
    );
    assert_eq!(location_label(&t), "src/a.rs:10");
    assert_eq!(location_label(&gone), "src/old_name.rs · was line 7");
    assert_eq!(
        merge_label(&merge(Mergeability::Unknown)),
        "Mergeability unknown: GitHub has not computed it yet"
    );
    assert_eq!(
        merge_label(&merge(Mergeability::Conflicting)),
        "Merge conflict with main · GitHub does not list the files"
    );
    assert_eq!(
        gap_label(SourceKind::Threads, &Gap::Truncated(10)),
        "Incomplete · Review threads: more than 10 pages"
    );
    assert_eq!(
        status_label(ThreadStatus::Open, true),
        "Not confirmed · previous read"
    );
    assert_eq!(
        quota_label(61_000, 1_000),
        "GitHub read limit reached · next read in 60 s"
    );
    assert_eq!(
        head_moved_label(&old()),
        "The pull request moved to 0b0b0b0 after it was linked · refresh"
    );
    with_language(Language::French, || {
        assert_eq!(count_label(Count::Exact(3)), "3 demandes actives");
        assert_eq!(
            count_label(Count::AtLeast(1)),
            "Au moins 1 demande active · lecture incomplète"
        );
        assert_eq!(
            count_label(Count::AtLeast(4)),
            "Au moins 4 demandes actives · lecture incomplète"
        );
        assert_eq!(filter_label(Filter::All, 5), "Toutes (5)");
        assert_eq!(
            group_label(GroupKind::General, 1),
            "Commentaires généraux (1)"
        );
        assert_eq!(
            location_label(&gone),
            "src/old_name.rs · ligne 7 à l’origine"
        );
        assert_eq!(
            merge_label(&merge(Mergeability::Unknown)),
            "Fusionnabilité inconnue : GitHub ne l’a pas encore calculée"
        );
        assert_eq!(
            merge_label(&Err(Gap::NotRead)),
            "État de fusion non lu : non lu"
        );
        assert_eq!(status_label(ThreadStatus::Outdated, false), "Ancien");
        assert_eq!(
            refusal_label(JumpRefusal::BaseSide),
            "Commentaire côté base : ouvre la discussion sur GitHub"
        );
        let v = report(false, false).verdicts.items[0].clone();
        assert_eq!(
            verdict_label(&Verdict {
                superseded: true,
                on_head: false,
                ..v
            }),
            "relectrice · Changements demandés · remplacé · révision antérieure"
        );
    });
}

/// AC-13.1 et AC-13.2 dans le modèle de la section.
#[test]
fn modele_quatre_retours_filtres_et_cibles() {
    let r = report(false, false);
    let model = lines(&r, Filter::Active, Some(FOLDER), 1_000);
    let Line::Header { count, filters } = &model[0] else {
        panic!("{model:?}")
    };
    assert_eq!(count, "1 active request");
    assert_eq!(filters[0], (Filter::Active, "Active (1)".to_string(), true));
    assert_eq!(filters[1], (Filter::All, "All (5)".to_string(), false));
    assert_eq!(
        model[1],
        Line::Note {
            text: "Mergeability unknown: GitHub has not computed it yet".into(),
            alarming: false
        }
    );
    let groups: Vec<(GroupKind, bool)> = model
        .iter()
        .filter_map(|l| match l {
            Line::Group { kind, folded, .. } => Some((*kind, *folded)),
            _ => None,
        })
        .collect();
    assert_eq!(
        groups,
        [
            (GroupKind::Open, false),
            (GroupKind::General, false),
            (GroupKind::Verdicts, true),
            (GroupKind::Outdated, true),
            (GroupKind::Resolved, true)
        ]
    );
    // Le fil ouvert s'ouvre au bon endroit ; seul lui est listé avant les commentaires généraux.
    let Line::Thread { id, jump, body, .. } = &model[3] else {
        panic!("{model:?}")
    };
    assert_eq!(id, "PRRT_1");
    assert_eq!(body, "Demande 1");
    assert!(
        matches!(jump, ReviewJump::File(target) if target.path == "src/a.rs" && target.line == Some(10))
    );
    assert!(matches!(&model[5], Line::General { label, .. } if label == "lecteur · Merci"));

    // Tous les retours : le fil ancien garde son extrait et ne mène qu'à GitHub.
    let all = lines(&r, Filter::All, Some(FOLDER), 1_000);
    let outdated = all.iter().find_map(|l| match l {
        Line::Thread {
            id,
            jump,
            excerpt,
            url,
            ..
        } if id == "PRRT_3" => Some((jump.clone(), excerpt.clone(), url.clone())),
        _ => None,
    });
    let (jump, excerpt, url) = outdated.unwrap();
    assert_eq!(
        jump,
        ReviewJump::Original {
            url: url.clone(),
            why: JumpRefusal::Outdated
        }
    );
    assert!(excerpt.contains("+c") && url.ends_with("#discussion_r903"));
    assert!(
        all.iter()
            .any(|l| matches!(l, Line::Verdict { blocking: true, .. }))
    );

    // Lecture incomplète : minimum seulement et motif affiché.
    let partial = lines(&report(false, true), Filter::Active, Some(FOLDER), 1_000);
    assert!(
        matches!(&partial[0], Line::Header { count, .. } if count == "At least 1 active request · incomplete read")
    );
    assert!(partial.contains(&Line::Note {
        text: "Incomplete · Review threads: connexion à api.github.com impossible".into(),
        alarming: true
    }));
    // Un autre dossier que celui lu : aucun saut.
    let elsewhere = lines(&r, Filter::Active, Some("/synth/worktrees/task-b"), 1_000);
    assert!(elsewhere.iter().all(|l| !matches!(
        l,
        Line::Thread {
            jump: ReviewJump::File(_),
            ..
        }
    )));
}

/// La fiche rendue : une lecture partielle puis complète après résolution à distance ; une
/// réponse hors d'ordre, d'un autre compte ou d'une liaison retirée n'est jamais montrée ; le
/// brouillon de la session reste intact.
#[gpui_kit::test]
fn lecture_partielle_puis_complete_sans_toucher_au_brouillon(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::compose::drafts::{Draft, DraftsStore};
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
        DraftsStore::global(cx).update(cx, |d, _| {
            d.drafts.insert("tache".into(), Draft::text("mon brouillon privé"));
        });
        SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
    });
    let render = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    render(cx);
    // La PR liée, lue maintenant avec le compte synth-user.
    let fresh = |view: &mut SessionPanelView, account: &str, cx: &mut Context<SessionPanelView>| {
        view.read_links(cx);
        let s = snapshot(account);
        let card = view.card.as_mut().unwrap();
        card.link.report = Some(LinkReport { host: None, unread: None,
            read_at_ms: 1_000,
            forge: ForgeState::Ready(account.into()),
            remotes: vec![],
            links: vec![(s.pr.clone(), Lookup::Found(s))],
            published: None,
            suggestion: None,
        });
        cx.notify();
    };
    view.update(cx, |view, cx| {
        view.store
            .update(cx, |s, cx| {
                s.choose_pr("tache", &snapshot("synth-user"), LinkOrigin::Manual, cx)
            })
            .unwrap();
        fresh(view, "synth-user", cx);
    });
    render(cx);
    let rows = |view: &mut SessionPanelView, cx: &mut Context<SessionPanelView>| {
        let active = view.card.as_ref().unwrap().link.resolution().active[0].clone();
        view.discussion_rows(0, &active, cx).len()
    };

    // Sans outil (pas de `Core`), rien ne part et rien n'est montré.
    let first = view.update(cx, |view, cx| {
        view.read_discussions(&key(), cx);
        assert_eq!(rows(view, cx), 0);
        let card = view.card.as_mut().unwrap();
        assert_eq!(targets(&card.link.resolution()), [key()]);
        let older = card.link.discussions.begin(&key(), None, 1_000).unwrap();
        let newer = card.link.discussions.begin(&key(), None, 1_000).unwrap();
        // La réponse d'une lecture remplacée arrive après : ignorée.
        assert!(!view.apply_discussions(view.link_serial, older, report(false, true), cx));
        assert!(view.apply_discussions(view.link_serial, newer, report(false, true), cx));
        assert!(rows(view, cx) > 0);
        newer
    });
    render(cx);
    view.update(cx, |view, cx| {
        let card = view.card.as_ref().unwrap();
        let r = card
            .link
            .discussions
            .entry(&key())
            .unwrap()
            .report
            .as_ref()
            .unwrap();
        assert_eq!(r.active_count(), Count::AtLeast(1));
        // Détail ouvert, tous les retours : le rendu reste possible.
        view.toggle_thread("PRRT_1".into(), cx);
        view.set_discussion_filter(Filter::All, cx);
        // Saut demandé sans outil : rien ne s'ouvre, le motif est dit.
        view.open_thread(key(), "PRRT_1".into(), cx);
        let message = view.card.as_ref().unwrap().link.discussions.message.clone();
        assert_eq!(
            message,
            Some((refusal_label(JumpRefusal::UnknownVersion).into(), true))
        );
        assert!(
            !view.apply_discussions(view.link_serial, first, report(true, false), cx),
            "déjà appliquée"
        );
    });
    render(cx);

    // AC-13.3 : le fil a été résolu ailleurs, la lecture complète retire l'incomplet.
    view.update(cx, |view, cx| {
        let serial = view
            .card
            .as_mut()
            .unwrap()
            .link
            .discussions
            .begin(&key(), None, 2_000)
            .unwrap();
        assert!(view.apply_discussions(view.link_serial, serial, report(true, false), cx));
        let r = view
            .card
            .as_ref()
            .unwrap()
            .link
            .discussions
            .entry(&key())
            .unwrap()
            .report
            .clone()
            .unwrap();
        assert!(r.complete());
        assert_eq!(r.active_count(), Count::Exact(0));
        assert!(r.threads.items.iter().all(|t| !t.carried));
    });
    render(cx);
    let draft = cx.update(|cx| DraftsStore::global(cx).read(cx).draft("tache"));
    assert_eq!(draft.text, "mon brouillon privé");

    // Un autre compte répond désormais : la lecture précédente n'est plus montrée, et une
    // réponse destinée à l'ancien compte est ignorée.
    view.update(cx, |view, cx| {
        let serial = view
            .card
            .as_mut()
            .unwrap()
            .link
            .discussions
            .begin(&key(), None, 3_000)
            .unwrap();
        fresh(view, "autre-compte", cx);
        assert_eq!(rows(view, cx), 0);
        assert!(!view.apply_discussions(view.link_serial, serial, report(false, false), cx));
    });
    render(cx);

    // Liaison retirée : plus aucune discussion, aucune réponse appliquée.
    view.update(cx, |view, cx| {
        fresh(view, "synth-user", cx);
        let serial = view
            .card
            .as_mut()
            .unwrap()
            .link
            .discussions
            .begin(&key(), None, 4_000)
            .unwrap();
        let generation = view.link_serial;
        view.store
            .update(cx, |s, cx| s.unlink_pr("tache", &key().pr, cx))
            .unwrap();
        view.sync_link_choice(cx);
        assert!(
            view.card
                .as_ref()
                .unwrap()
                .link
                .resolution()
                .active
                .is_empty()
        );
        assert!(!view.apply_discussions(generation, serial, report(false, false), cx));
    });
    render(cx);
    assert!(mock.calls_to("harness_publish_changes").is_empty());
}
