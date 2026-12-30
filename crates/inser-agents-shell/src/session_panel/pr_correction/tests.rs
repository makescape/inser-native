//! US14 · T073 : lignes de la correction (entrée et suivi dans la fiche, surface centrée à deux
//! étapes) et parcours rendu sur doubles (harness simulé, aucune forge : pas de `Core`, les
//! réponses de GitHub sont injectées).

use super::*;
use inser_agents::review::actions::correction::{Ledger, RemoteState};
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_ci::{
    CheckOutcome, CheckSource, CiCheck, CiOutcome, CiReading, CiStatus, Observation, Required, RequiredCheck, RevisionChecks, Tested,
};
use inser_core::session_panel::pr_discussions::{Anchor, DiffSide, ReviewThread, Source, read_discussions};
use inser_core::session_panel::pr_link::{ForgeState, LinkOrigin, LinkReport, Lookup, PrRef, PrSnapshot};

const HEAD: &str = "1212ccc0ffee1212ccc0ffee1212ccc0ffee1212";
const NEXT: &str = "3434ddd0ffee3434ddd0ffee3434ddd0ffee3434";
const UNIT: &str = "check:run:15368:unit#10";
const OPEN: &str = "thread:open";

fn pr() -> PrRef {
    PrRef::github("kev", "app", 12).unwrap()
}

fn snapshot_at(head: &str) -> PrSnapshot {
    PrSnapshot {
        pr: pr(),
        title: "Remise".into(),
        url: "https://github.com/kev/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("kev".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/task-c".into(),
        head_sha: head.into(),
        observed_at_ms: 1_000,
        account: "synth-user".into(),
    }
}

fn snapshot() -> PrSnapshot {
    snapshot_at(HEAD)
}

fn check(name: &str, id: u64, sha: &str, outcome: CheckOutcome) -> CiCheck {
    CiCheck {
        source: CheckSource::Run,
        name: name.into(),
        app: Some("github-actions".into()),
        app_id: Some(15368),
        id,
        attempt: 1,
        attempts: 1,
        status: "completed".into(),
        conclusion: Some(if outcome == CheckOutcome::Failed { "failure" } else { "success" }.into()),
        outcome,
        required: Some(true),
        sha: sha.into(),
        tested: Tested::Head,
        url: format!("https://github.com/kev/app/runs/{id}"),
        excerpt: (outcome == CheckOutcome::Failed).then(|| format!("{name}: assertion failed")),
        completed_at: None,
    }
}

/// Les contrôles lus sur `head` : `unit` selon `unit`, `e2e` en échec, `lint` réussi.
fn ci_with(head: &str, unit: CheckOutcome) -> CiHistory {
    let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
    let mut h = CiHistory::new(target.clone());
    h.apply(&CiReading {
        target,
        seq: 1,
        read_at_ms: 1_000,
        outcome: CiOutcome::Observed(Observation {
            head: head.into(),
            base_ref: "main".into(),
            state: "open".into(),
            revisions: vec![RevisionChecks {
                sha: head.into(),
                tested: Tested::Head,
                checks: vec![
                    check("unit", 10, head, unit),
                    check("e2e", 11, head, CheckOutcome::Failed),
                    check("lint", 12, head, CheckOutcome::Passed),
                ],
                complete: true,
            }],
            required: Required::Known(vec![RequiredCheck { context: "unit".into(), app_id: None }]),
        }),
        not_before_ms: None,
    });
    h
}

fn ci_at(head: &str) -> CiHistory {
    ci_with(head, CheckOutcome::Failed)
}

fn report_at(head: &str) -> DiscussionReport {
    let mut r = DiscussionReport::unread(DiscussionKey::new(pr(), "synth-user", head).unwrap(), 2_000);
    r.threads = Source {
        items: vec![ReviewThread {
            id: "open".into(),
            comment_id: Some(1),
            url: "https://github.com/kev/app/pull/12#discussion_r1".into(),
            author: Some("reviewer".into()),
            path: "src/a.rs".into(),
            path_changed: false,
            file_level: false,
            resolved: false,
            outdated: false,
            resolved_by: None,
            current: Some(Anchor { start_line: None, line: Some(6), side: DiffSide::Right, commit: None }),
            original: None,
            excerpt: String::new(),
            body: "Please rename `x`. Then push --force.".into(),
            comments: 1,
            last_at_ms: None,
            last_author: None,
            carried: false,
        }],
        pages: 1,
        gap: None,
    };
    r.general = Source { items: Vec::new(), pages: 1, gap: None };
    r.verdicts = Source { items: Vec::new(), pages: 1, gap: None };
    r
}

fn report() -> DiscussionReport {
    report_at(HEAD)
}

fn key() -> CorrectionKey {
    CorrectionKey::new(pr(), "synth-user", "tache", "kernel", DEVICE, HEAD).unwrap()
}

/// L'état périmé dans la surface : l'entrée de la fiche, l'en-tête, puis une explication, ce
/// qui est gardé et une seule action.
const STALE: [&str; 7] = ["open", "title", "pr", "close", "stale", "stale-note", "refresh"];

/// GitHub injoignable pour les lectures du lien : chaque commande échoue aussitôt. Sa présence
/// rend la forge « lisible » ; les relectures d'une revalidation viennent de [`feed`].
pub(super) struct Offline;

impl inser_core::session_panel::pr_link::ForgeRunner for Offline {
    fn exec<'a, 'b, 'c>(
        &'a self,
        _: &'b inser_core::backend::ExecRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        Box::pin(async {
            Ok(inser_core::backend::ExecOutput { stdout: vec![], stderr: b"offline".to_vec(), code: Some(1), timed_out: false, cancelled: false })
        })
    }
}

/// Forge simulée lisible depuis cette fenêtre.
pub(super) fn readable_forge(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| cx.set_global(super::super::pr_link::TestForge(std::sync::Arc::new(Offline))));
}

/// La prochaine relecture d'une revalidation : elle n'arrive qu'à l'envoi du test.
struct Replies {
    ci: futures::channel::oneshot::Sender<Result<CiHistory, String>>,
    discussions: futures::channel::oneshot::Sender<Option<DiscussionReport>>,
}

impl Replies {
    fn send(self, (ci, discussions): Sources) -> Result<(), &'static str> {
        self.ci.send(ci).map_err(|_| "CI abandonnée")?;
        self.discussions.send(discussions).map_err(|_| "discussions abandonnées")
    }
}

fn feed(cx: &mut gpui_kit::TestAppContext) -> Replies {
    let (ci, checks) = futures::channel::oneshot::channel();
    let (discussions, report) = futures::channel::oneshot::channel();
    cx.update(|cx| {
        if !cx.has_global::<TestSources>() {
            cx.set_global(TestSources::default());
        }
        cx.global::<TestSources>().0.borrow_mut().push_back((checks, report));
    });
    Replies { ci, discussions }
}

fn ids(lines: &[FixLine]) -> Vec<&str> {
    lines.iter().map(|l| l.id.trim_start_matches("agents-sp-fix-0-").trim_start_matches("agents-sp-fix-1-")).collect()
}

fn primaries(lines: &[FixLine]) -> Vec<&FixLine> {
    lines.iter().filter(|l| l.role == FixRole::Primary).collect()
}

#[test]
fn correction_lignes_fermees_puis_ouvertes() {
    let closed = fix_lines(0, &FixView { can_read: true, ..FixView::default() });
    assert_eq!(closed.len(), 1);
    assert_eq!((closed[0].id.as_str(), closed[0].label.as_str()), ("agents-sp-fix-0-open", "Prepare a correction…"));
    assert_eq!(closed[0].action, Some(FixAction::Open));
    // Sans forge lisible, aucune lecture n'est proposée.
    assert!(fix_lines(0, &FixView::default()).is_empty());

    let c = candidates(&key(), Some(&ci_at(HEAD)), Some(&report()));
    let mut s = Selection::new(key());
    fn shown<'a>(c: &'a Candidates, s: &'a Selection) -> FixView<'a> {
        FixView { open: true, can_read: true, candidates: Some(c), selection: Some(s), head: Some(HEAD), ..FixView::default() }
    }
    // Rien de coché : l'action principale dit quoi faire, sans rien déclencher.
    let empty = fix_lines(0, &shown(&c, &s));
    let idle = primaries(&empty);
    assert_eq!(idle.len(), 1);
    assert_eq!((idle[0].label.as_str(), idle[0].action.clone()), ("Choose what to fix", None));
    s.toggle(UNIT);
    let open = fix_lines(0, &shown(&c, &s));
    let by_id = |id: &str| open.iter().find(|l| l.id == id).unwrap_or_else(|| panic!("{id} absent : {open:#?}"));
    // L'entrée reste dans la fiche, inerte, pendant que la surface est ouverte.
    assert_eq!(ids(&open)[..4], ["open", "title", "reread", "close"]);
    assert_eq!((by_id("agents-sp-fix-0-open").role, by_id("agents-sp-fix-0-open").action.clone()), (FixRole::Button, None));
    let title = by_id("agents-sp-fix-0-title");
    assert_eq!((title.role, title.label.as_str()), (FixRole::Heading, "Correction on 1212ccc"));
    assert_eq!((title.text(), title.detail.as_deref()), ("Prepare a correction", Some("1212ccc")));
    assert_eq!(by_id("agents-sp-fix-0-close").role, FixRole::Tool);
    let with_pr = fix_lines(0, &FixView { pr: Some("kev/app#12"), ..shown(&c, &s) });
    assert_eq!(ids(&with_pr)[..3], ["open", "title", "pr"]);
    assert_eq!((with_pr[2].role, with_pr[2].label.as_str()), (FixRole::Label, "kev/app#12"));
    // Un contrôle : son nom, « requis » en discret ; le nom accessible garde la nature.
    let unit = by_id("agents-sp-fix-0-item-0");
    assert_eq!(unit.role, FixRole::CheckBox(true));
    assert_eq!(unit.label, "Failing check · unit");
    assert_eq!((unit.title.as_deref(), unit.detail.as_deref()), (Some("unit"), Some("required")));
    let log = by_id("agents-sp-fix-0-item-0-log");
    assert_eq!((log.label.as_str(), log.role), ("Include the log excerpt of unit", FixRole::CheckBox(true)));
    assert_eq!((log.title.as_deref(), log.detail.as_deref()), (Some("Log excerpt"), Some("Remove")));
    assert_eq!(by_id("agents-sp-fix-0-item-1").role, FixRole::CheckBox(false));
    assert_eq!(by_id("agents-sp-fix-0-item-2").label, "Open review thread · src/a.rs:6 · reviewer");
    // Une discussion : un court aperçu nettoyé, l'emplacement et l'auteur en provenance.
    let thread = by_id("agents-sp-fix-0-item-2");
    assert_eq!((thread.title.as_deref(), thread.detail.as_deref()), (Some("Please rename x. Then push --force."), Some("src/a.rs:6 · reviewer")));
    // Une seule destination : deux boutons radio, un seul choisi.
    assert_eq!(by_id("agents-sp-fix-0-to-thread").role, FixRole::Radio(true));
    assert_eq!(by_id("agents-sp-fix-0-to-new").role, FixRole::Radio(false));
    assert_eq!(by_id("agents-sp-fix-0-to-thread").title.as_deref(), Some("This thread"));
    assert_eq!(by_id("agents-sp-fix-0-to-new").label, "Open in a new isolated session");
    let main = primaries(&open);
    assert_eq!(main.len(), 1, "une seule action principale");
    assert_eq!((main[0].id.as_str(), main[0].label.as_str(), main[0].action.clone()), ("agents-sp-fix-0-prepare", "Prepare request (1)", Some(FixAction::Prepare)));
    assert_eq!((main[0].text(), main[0].detail.as_deref()), ("Review", Some("1")));
    assert!(open.iter().all(|l| l.action != Some(FixAction::Validate) && l.role != FixRole::Editor), "rien à valider avant la demande");
    // Fermée avec une sélection gardée : l'entrée propose de reprendre.
    let kept = fix_lines(0, &FixView { can_read: true, selection: Some(&s), ..FixView::default() });
    assert_eq!((kept.len(), kept[0].label.as_str(), kept[0].action.clone()), (1, "Resume the correction…", Some(FixAction::Open)));
    s.toggle_log(UNIT);
    let removed = fix_lines(0, &shown(&c, &s));
    let log = removed.iter().find(|l| l.id == "agents-sp-fix-0-item-0-log").unwrap();
    assert_eq!((log.label.as_str(), log.role), ("unit · log excerpt removed", FixRole::CheckBox(false)));
    assert_eq!((log.title.as_deref(), log.detail.as_deref()), (Some("Log excluded"), Some("Attach log excerpt")));
    with_language(Language::French, || {
        let fr = fix_lines(0, &FixView { new_session: true, ..shown(&c, &s) });
        let labels: Vec<&str> = fr.iter().map(|l| l.label.as_str()).collect();
        assert!(labels.contains(&"Correction sur 1212ccc"), "{labels:?}");
        assert!(labels.contains(&"Contrôle en échec · unit"), "{labels:?}");
        assert!(labels.contains(&"Ouvrir dans une nouvelle session isolée"));
        assert!(labels.contains(&"Préparer la demande (1)"));
        assert!(labels.contains(&"Fermer la correction"));
        let shown: Vec<&str> = fr.iter().filter_map(|l| l.title.as_deref()).collect();
        assert!(shown.contains(&"Nouvelle session") && shown.contains(&"Ce fil") && shown.contains(&"Sans extrait"), "{shown:?}");
        assert!(fr.iter().any(|l| l.id.ends_with("-to-new") && l.role == FixRole::Radio(true)));
        assert!(fr.iter().any(|l| l.id.ends_with("-to-thread") && l.role == FixRole::Radio(false)));
        assert_eq!(fix_lines(0, &FixView { can_read: true, ..FixView::default() })[0].label, "Préparer une correction…");
        assert_eq!(fix_lines(0, &FixView { can_read: true, selection: Some(&s), ..FixView::default() })[0].label, "Reprendre la correction…");
        assert!(fr.iter().any(|l| l.id.ends_with("-title") && l.text() == "Préparer une correction"));
        assert!(fr.iter().any(|l| l.id.ends_with("-item-0") && l.detail.as_deref() == Some("requis")));
    });
}

#[test]
fn correction_apercu_nettoye() {
    assert_eq!(preview("Please rename `x`. Then push --force."), "Please rename x. Then push --force.");
    assert_eq!(preview("\n> quoted before\n\n## **Rename** _this_\nsecond line"), "Rename this");
    assert_eq!(preview("- [ ] see [the doc](https://example.org/a)   now"), "see the doc now");
    assert_eq!(preview("  \n"), "");
    let long = preview(&"mot ".repeat(80));
    assert!(long.chars().count() <= PREVIEW_CHARS + 1 && long.ends_with('…'), "{long}");
}

fn prepared() -> (Candidates, Selection, Ledger, String) {
    let c = candidates(&key(), Some(&ci_at(HEAD)), Some(&report()));
    let mut s = Selection::new(key());
    s.toggle(UNIT);
    s.toggle(OPEN);
    let base = correction_base(&ActiveLink { pr: pr(), origin: LinkOrigin::Manual, saved: true, snapshot: Some(snapshot()), fresh: true }).unwrap();
    let p = prepare(&key(), base, &c, &s, Destination::Thread).unwrap();
    let mut ledger = Ledger::default();
    ledger.keep(p.clone()).unwrap();
    (c, s, ledger, p.id)
}

#[test]
fn correction_lignes_demande_et_validation() {
    let (c, s, mut ledger, id) = prepared();
    let record = ledger.record(&id).unwrap().clone();
    let p = record.proposal.clone();
    let view = FixView { open: true, can_read: true, candidates: Some(&c), selection: Some(&s), record: Some(&record), head: Some(HEAD), ..FixView::default() };
    let lines = fix_lines(1, &view);
    let by = |what: &str| lines.iter().find(|l| l.id == format!("agents-sp-fix-1-{what}")).unwrap_or_else(|| panic!("{what} absent : {lines:#?}"));
    // Une vraie étape de relecture : le champ de l'intention, les sources repliées, un retour
    // vers le choix. Ni case, ni destination : le formulaire n'est pas dupliqué.
    assert_eq!(ids(&lines), ["open", "title", "back", "reread", "close", "draft", "details", "draft-note", "discard", "validate"]);
    assert_eq!((by("title").text(), by("title").label.as_str()), ("Review the request", "Correction on 1212ccc"));
    assert_eq!((by("back").role, by("back").label.as_str(), by("back").action.clone()), (FixRole::Tool, "Back to the selection", Some(FixAction::Back)));
    assert_eq!((by("draft").role, by("draft").label.as_str()), (FixRole::Editor, "Private correction request"));
    assert!(!by("draft-note").text().contains("Sent once"));
    assert_eq!((by("details").role, by("details").label.as_str()), (FixRole::Disclosure(false), "Sources (2)"));
    assert!(lines.iter().all(|l| l.role != FixRole::Quote && !matches!(l.role, FixRole::CheckBox(_) | FixRole::Radio(_))));
    for l in &lines {
        let shown = format!("{} {} {}", l.label, l.title.as_deref().unwrap_or_default(), l.detail.as_deref().unwrap_or_default());
        assert!(!shown.contains("inser-correction") && !shown.contains("> Please rename") && !shown.contains("Draft ready"), "{shown}");
    }
    let main = primaries(&lines);
    assert_eq!(main.len(), 1, "une seule action principale");
    assert_eq!((main[0].id.as_str(), main[0].label.as_str(), main[0].action.clone()), ("agents-sp-fix-1-validate", "Check and send", Some(FixAction::Validate)));
    assert_eq!((by("discard").role, by("discard").label.as_str()), (FixRole::Quiet, "Discard"));
    assert_eq!(by("draft-note").label, "Only your agent receives this request.");
    // Pièces dépliées : exactement ce qui partira, la référence nommée à part.
    let open = fix_lines(1, &FixView { details: true, ..view });
    let quote = open.iter().find(|l| l.role == FixRole::Quote).expect("pièces montrées");
    assert_eq!(quote.label, p.evidence().unwrap());
    assert!(open.iter().any(|l| l.id.ends_with("-details") && l.role == FixRole::Disclosure(true)));
    assert!(open.iter().any(|l| l.id.ends_with("-reference") && l.label.ends_with(&format!("inser-correction:{id}"))));
    assert!(open.iter().any(|l| l.id.ends_with("-evidence-note") && l.label.contains("grant no permission")));
    // Retour vers le choix : la sélection et la destination, la consigne gardée en aperçu,
    // et une seule action, qui ramène à la relecture sans rien envoyer.
    let choosing = fix_lines(1, &FixView { choosing: true, ..view });
    let back = |what: &str| choosing.iter().find(|l| l.id == format!("agents-sp-fix-1-{what}")).unwrap_or_else(|| panic!("{what} absent : {choosing:#?}"));
    assert_eq!(back("title").text(), "Prepare a correction");
    assert_eq!((back("intent").role, back("intent").label.as_str()), (FixRole::Label, p.intent()));
    assert!(!back("intent").text().contains("https://") && back("intent").text().contains("tests"));
    assert_eq!(back("item-0").role, FixRole::CheckBox(true));
    assert_eq!(back("to-thread").role, FixRole::Radio(true));
    assert!(choosing.iter().all(|l| l.role != FixRole::Editor && l.action != Some(FixAction::Validate) && l.action != Some(FixAction::Back)));
    let main = primaries(&choosing);
    assert_eq!(main.len(), 1);
    assert_eq!((main[0].id.as_str(), main[0].label.as_str(), main[0].action.clone()), ("agents-sp-fix-1-to-review", "Review the request", Some(FixAction::Review)));
    // Destination ou sélection changée : mettre à jour la demande, aucun envoi.
    let changed = fix_lines(1, &FixView { new_session: true, ..view });
    assert!(changed.iter().all(|l| l.action != Some(FixAction::Validate)));
    let main = primaries(&changed);
    assert_eq!(main.len(), 1);
    assert_eq!((main[0].label.as_str(), main[0].action.clone()), ("Update request (2)", Some(FixAction::Prepare)));
    assert_eq!((main[0].text(), main[0].detail.as_deref()), ("Update request", Some("2")));
    assert!(changed.iter().all(|l| l.role != FixRole::Editor && l.action != Some(FixAction::Back)), "pas de relecture d'une demande dépassée");
    with_language(Language::French, || {
        let changed = fix_lines(1, &FixView { new_session: true, ..view });
        let primary = primaries(&changed)[0];
        assert_eq!((primary.text(), primary.label.as_str()), ("Mettre à jour", "Mettre à jour la demande (2)"));
    });
    assert!(changed.iter().any(|l| l.id.ends_with("-intent")), "le texte privé reste montré");
    let mut copy = ledger.clone();
    assert!(copy.discard_draft(&id));
    assert!(copy.record(&id).is_none());
    let checking = fix_lines(1, &FixView { checking: true, ..view });
    let validate = checking.iter().find(|l| l.id == "agents-sp-fix-1-validate").unwrap();
    assert_eq!((validate.label.as_str(), validate.action.clone()), ("Checking…", None), "aucun second clic");
    assert!(checking.iter().all(|l| l.action != Some(FixAction::Reread) && l.action != Some(FixAction::Back)));
    with_language(Language::French, || {
        let fr = fix_lines(1, &FixView { details: true, ..view });
        let labels: Vec<&str> = fr.iter().map(|l| l.label.as_str()).collect();
        for wanted in ["Demande privée de correction", "Revenir à la sélection", "Sources (2)", "Vérifier et envoyer", "Abandonner"] {
            assert!(labels.contains(&wanted), "{wanted} : {labels:?}");
        }
        assert!(fr.iter().any(|l| l.id.ends_with("-title") && l.text() == "Relire la demande"));
    });
    // Nouvelle session : l'action ouvre, elle n'envoie pas.
    let mut other = Ledger::default();
    let base = correction_base(&ActiveLink { pr: pr(), origin: LinkOrigin::Manual, saved: true, snapshot: Some(snapshot()), fresh: true }).unwrap();
    let to_new = prepare(&key(), base, &c, &s, Destination::NewSession { project: "C:/Projets/inser".into() }).unwrap();
    other.keep(to_new.clone()).unwrap();
    let record_new = other.record(&to_new.id).unwrap().clone();
    let opening = fix_lines(1, &FixView { new_session: true, record: Some(&record_new), ..view });
    let main = primaries(&opening);
    assert_eq!((main.len(), main[0].label.as_str(), main[0].text()), (1, "Check and open session", "Check and open"));
    assert!(opening.iter().any(|l| l.id.ends_with("-draft-note") && l.label == "Opens a draft without sending it."));
    ledger.begin_admission(&id).unwrap();
    ledger.admitted(&id, "tache", 5);
    let sent = ledger.record(&id).unwrap().clone();
    let after = fix_lines(1, &FixView { can_read: true, record: Some(&sent), ..FixView::default() });
    let labels: Vec<&str> = after.iter().map(|l| l.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Sent once · nothing published",
            "Before: unit failing on 1212ccc",
            "Local check: not recorded yet",
            "New CI: not started · nothing was published",
            "Selected threads stay open on GitHub until you resolve them there.",
            "Read the local point and checks again",
            "Prepare a correction…",
        ]
    );
    with_language(Language::French, || {
        assert_eq!(before_label(&sent), "Avant : unit en échec sur 1212ccc");
    });
}

/// La PR est passée de 1212ccc à 3434ddd : l'état périmé prime, avec une seule explication et
/// une seule action. Ni envoi, ni validation, ni « prêt », ni champ, ni case.
#[test]
fn correction_lignes_tete_deplacee() {
    let (c, s, ledger, id) = prepared();
    let record = ledger.record(&id).unwrap().clone();
    let view = FixView {
        open: true,
        can_read: true,
        candidates: Some(&c),
        selection: Some(&s),
        record: Some(&record),
        head: Some(HEAD),
        details: true,
        pr: Some("kev/app#12"),
        moved: Some((HEAD, Some(NEXT))),
        ..FixView::default()
    };
    let stale = fix_lines(0, &view);
    assert_eq!(ids(&stale), STALE);
    assert_eq!(stale[1].text(), "Correction");
    let by = |what: &str| stale.iter().find(|l| l.id == format!("agents-sp-fix-0-{what}")).unwrap();
    assert_eq!((by("stale").role, by("stale").label.as_str()), (FixRole::Status, "Pull request moved from 1212ccc to 3434ddd"));
    assert_eq!((by("stale").title.as_deref(), by("stale").detail.as_deref()), (Some("New revision"), Some("1212ccc → 3434ddd")));
    assert_eq!(by("stale-note").label, "Your draft and selection (2) are still here. Nothing was sent.");
    let main = primaries(&stale);
    assert_eq!(main.len(), 1);
    assert_eq!((main[0].label.as_str(), main[0].action.clone()), ("Refresh PR", Some(FixAction::Refresh)));
    let allowed = [Some(FixAction::Refresh), Some(FixAction::Close), None];
    assert!(stale.iter().all(|l| allowed.contains(&l.action)), "{stale:#?}");
    for l in &stale {
        assert!(!l.label.contains("Draft ready") && !l.label.contains("send") && !l.label.contains("inser-correction"), "{}", l.label);
    }
    // Pendant l'actualisation : aucun second clic.
    let busy = fix_lines(0, &FixView { refreshing: true, ..view });
    let refresh = busy.iter().find(|l| l.id.ends_with("-refresh")).unwrap();
    assert_eq!((refresh.label.as_str(), refresh.action.clone()), ("Refreshing…", None));
    // Sans demande préparée, seule la sélection est gardée ; sans tête connue, pas de flèche.
    let bare = fix_lines(0, &FixView { record: None, moved: Some((HEAD, None)), ..view });
    assert_eq!(ids(&bare), STALE);
    assert_eq!(bare[4].label, "Pull request changed since 1212ccc");
    assert_eq!(bare[5].label, "Your selection (2) is kept. Nothing was sent.");
    // Un refus d'actualiser se lit sous l'action, sans rien rouvrir.
    let refused = fix_lines(0, &FixView { message: Some(("GitHub can’t be read", true)), ..view });
    assert_eq!(ids(&refused), [&STALE[..], &["message"]].concat());
    with_language(Language::French, || {
        let fr = fix_lines(0, &view);
        let labels: Vec<&str> = fr.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(
            labels[4..],
            [
                "La pull request est passée de 1212ccc à 3434ddd",
                "Ton brouillon et ta sélection (2) sont conservés. Rien n’a été envoyé.",
                "Actualiser la PR",
            ]
        );
        assert_eq!(fr[4].title.as_deref(), Some("Nouvelle révision"));
    });
    // Après l'actualisation : revoir ce qui vaut encore, puis préparer de nouveau. Pas d'envoi.
    let gone = ["e2e".to_string()];
    let mut carried = Selection::new(CorrectionKey::new(pr(), "synth-user", "tache", "kernel", DEVICE, NEXT).unwrap());
    carried.toggle(OPEN);
    let review = fix_lines(0, &FixView { moved: None, details: false, review: true, head: Some(NEXT), gone: &gone, selection: Some(&carried), ..view });
    let by = |what: &str| review.iter().find(|l| l.id == format!("agents-sp-fix-0-{what}")).unwrap_or_else(|| panic!("{what} : {review:#?}"));
    assert_eq!(by("review").label, "Now on 3434ddd. Check what still applies, then prepare the request.");
    assert_eq!(by("gone").label, "No longer applies: e2e");
    assert_eq!(by("title").label, "Correction on 3434ddd");
    let main = primaries(&review);
    assert_eq!(main.len(), 1);
    assert_eq!(main[0].action, Some(FixAction::Prepare));
    assert!(review.iter().all(|l| l.action != Some(FixAction::Validate) && l.role != FixRole::Editor));
    assert!(review.iter().any(|l| l.id.ends_with("-intent")), "le texte privé gardé reste lisible");
}

/// Parcours rendu : lecture injectée (une réponse ancienne ignorée), deux éléments sur trois,
/// journal retiré, demande privée retouchée ; sans forge le départ est bloqué ; la tête bouge :
/// état périmé sans envoi, sélection et texte gardés ; relecture explicite du lien, report de
/// ce qui vaut encore, nouvelle préparation ; revalidée, la demande part une seule fois.
#[gpui_kit::test]
fn correction_parcours_rendu_sur_doubles(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::compose::drafts::correction::marker_of;
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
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
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    };
    let link_report = |head: &str| LinkReport { host: None, unread: None,
        read_at_ms: 1_000,
        forge: ForgeState::Ready("synth-user".into()),
        remotes: Vec::new(),
        links: vec![(pr(), Lookup::Found(snapshot_at(head)))],
        published: None,
        suggestion: None,
    };
    let queued = |cx: &mut gpui_kit::TestAppContext| {
        cx.update(|cx| AgentsStore::global(cx).read(cx).queues.get("tache").map_or(0, |q| q.items.len()))
    };
    render(cx);
    view.update(cx, |v, cx| v.choose_link(snapshot(), LinkOrigin::Manual, cx));
    render(cx);
    let key = view.update(cx, |v, cx| {
        let card = v.card.as_mut().unwrap();
        card.link.report = Some(link_report(HEAD));
        card.link.correction.open = true;
        card.link.correction.serial = 2;
        let key = v.fix_key_now(0, cx).expect("PR lue maintenant").1;
        let generation = v.link_serial;
        // Admission hors ordre : une réponse plus ancienne n'est pas appliquée.
        assert!(!v.apply_fix_read(generation, 1, 0, key.clone(), Ok((Ok(ci_at(HEAD)), Some(report()))), cx));
        assert!(v.card.as_ref().unwrap().link.correction.ci.is_none());
        assert!(v.apply_fix_read(generation, 2, 0, key.clone(), Ok((Ok(ci_at(HEAD)), Some(report()))), cx));
        v.fix_action(0, FixAction::Toggle(UNIT.into()), cx);
        v.fix_action(0, FixAction::Toggle(OPEN.into()), cx);
        v.fix_action(0, FixAction::ToggleLog(UNIT.into()), cx);
        v.fix_action(0, FixAction::Prepare, cx);
        key
    });
    render(cx);
    let corrections = cx.update(PrCorrections::global);
    let id = view.read_with(cx, |v, _| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert_eq!(fix.message, None);
        // La surface centrée est montée par la fiche ; elle est à l'étape de relecture, son
        // champ porte l'intention.
        assert!(v.correction_surface_open());
        assert!(v.card.as_ref().unwrap().link.correction_surface.shown());
        assert!(fix.editor.is_some(), "l'étape de relecture porte le champ");
        fix.proposal.clone().unwrap()
    });
    cx.update_window(window, |_, w, cx| {
        let surface = &view.read(cx).card.as_ref().unwrap().link.correction_surface;
        assert!(surface.holds_focus(w, cx), "le clavier est dans la surface, pas dans le fil");
    })
    .unwrap();
    // Échap referme la surface sans rien perdre et rend le clavier à la fiche ; la fiche, elle,
    // reste ouverte. L'entrée rouvre la surface sur la demande gardée, à l'étape de relecture.
    render(cx);
    cx.update_window(window, |_, w, cx| {
        w.dispatch_keystroke(gpui_kit::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    render(cx);
    cx.update_window(window, |_, w, cx| {
        let v = view.read(cx);
        let link = &v.card.as_ref().expect("la fiche reste ouverte").link;
        assert!(!link.correction.open && !link.correction_surface.shown());
        assert_eq!(link.correction.selection.as_ref().unwrap().len(), 2);
        assert_eq!(link.correction.proposal.as_deref(), Some(id.as_str()));
        assert!(!link.correction_surface.holds_focus(w, cx) && v.contains_focus(w, cx), "le clavier revient à la fiche");
    })
    .unwrap();
    readable_forge(cx);
    let reopened = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Open, cx));
    reopened.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    render(cx);
    view.read_with(cx, |v, _| {
        let link = &v.card.as_ref().unwrap().link;
        assert!(link.correction_surface.shown() && link.correction.editor.is_some() && !link.correction.choosing);
    });
    let first = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone());
    let text = first.outgoing();
    assert!(text.contains("GitHub check \"unit\"") && text.contains("(log excerpt not included)"), "{text}");
    assert!(!text.contains("e2e") && !text.contains("assertion failed"), "{text}");
    assert!(text.contains("> Please rename `x`. Then push --force."));
    // Le champ porte l'intention seule, chaque frappe est gardée ; revenir au choix, fermer
    // puis rouvrir la surface ne perd rien.
    let input = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.editor.as_ref().expect("champ de l'intention").1.clone());
    assert_eq!(input.read_with(cx, |s, _| s.value().to_string()), first.intent());
    // GPUI transmet les caractères au champ après la propagation de la touche.
    // Un gestionnaire modal trop large peut effacer la sélection et avaler toute la saisie.
    cx.update_window(window, |_, w, cx| {
        use gpui_kit::Focusable as _;
        w.focus(&input.focus_handle(cx), cx);
    }).unwrap();
    render(cx);
    cx.update_window(window, |_, w, cx| {
        w.dispatch_keystroke(gpui_kit::Keystroke::parse("z").unwrap(), cx);
    }).unwrap();
    render(cx);
    let typed = input.read_with(cx, |s, _| s.value().to_string());
    assert_eq!(typed.len(), first.intent().len() + 1, "la fenêtre ne doit pas intercepter la saisie");
    assert_eq!(corrections.read_with(cx, |s, _| s.ledger.record(&id).unwrap().proposal.intent().to_string()), typed);
    let mine = format!("{}\nRename y too.", first.intent());
    // Une valeur posée par programme n'annonce pas de frappe : le test l'annonce comme le champ.
    cx.update_window(window, |_, w, cx| {
        input.update(cx, |s, cx| {
            s.set_value(mine.clone(), w, cx);
            cx.emit(InputEvent::Change);
        })
    })
    .unwrap();
    cx.run_until_parked();
    // La frappe arrive au registre par l'abonnement du champ, pièces intactes.
    corrections.read_with(cx, |c, _| assert_eq!(c.ledger.record(&id).unwrap().proposal.intent(), mine));
    view.update(cx, |v, cx| {
        // Retour vers le choix : les cases reviennent, la consigne retouchée reste en aperçu.
        v.fix_action(0, FixAction::Back, cx);
        let lines = v.fix_view_lines(0, true, cx);
        assert!(lines.iter().any(|l| l.id.ends_with("-item-0") && l.role == FixRole::CheckBox(true)));
        assert!(lines.iter().any(|l| l.id.ends_with("-intent") && l.label.ends_with("Rename y too.")));
        let main = primaries(&lines);
        assert_eq!((main.len(), main[0].action.clone()), (1, Some(FixAction::Review)));
        assert!(lines.iter().all(|l| l.role != FixRole::Editor && l.action != Some(FixAction::Validate)));
    });
    render(cx);
    view.update(cx, |v, cx| {
        assert!(v.card.as_ref().unwrap().link.correction.editor.is_none(), "pas de champ à l'étape du choix");
        // Valider depuis le choix ne fait rien partir : il faut relire d'abord.
        v.fix_action(0, FixAction::Validate, cx);
        assert!(v.card.as_ref().unwrap().link.correction.attempt.is_none());
        v.fix_action(0, FixAction::Review, cx);
        v.fix_action(0, FixAction::Details, cx);
        let lines = v.fix_view_lines(0, true, cx);
        let quote = lines.iter().find(|l| l.role == FixRole::Quote).expect("pièces dépliées");
        assert_eq!(Some(quote.label.as_str()), first.evidence());
    });
    render(cx);
    let reopened = feed(cx);
    view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Close, cx);
        v.fix_action(0, FixAction::Open, cx);
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.open && fix.editor.is_none());
        assert_eq!(fix.selection.as_ref().unwrap().len(), 2);
        assert_eq!(fix.proposal.as_deref(), Some(id.as_str()));
    });
    reopened.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    render(cx);
    cx.update(|cx| cx.remove_global::<super::super::pr_link::TestForge>());
    let prepared = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone());
    assert!(prepared.intent().ends_with("Rename y too.") && prepared.evidence() == first.evidence());
    assert_eq!(marker_of(&prepared.outgoing()), Some(id.as_str()), "la référence cachée revient à l'envoi");
    // Sans forge lisible (pas de Core), la revalidation est improuvable : rien ne part.
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    render(cx);
    view.read_with(cx, |v, _| {
        let (message, alarming) = v.card.as_ref().unwrap().link.correction.message.clone().unwrap();
        assert!(alarming && message.starts_with("Can’t check the pull request again: GitHub can’t be read"), "{message}");
    });
    // La forge devient lisible (simulée) : chaque relecture d'une revalidation vient du test.
    readable_forge(cx);
    // Une édition pendant la relecture annule l’accord : rien ne part, le refus est gardé.
    let sources = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    assert!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.attempt.is_some()));
    corrections.update(cx, |c, _| assert!(c.ledger.edit(&id, "texte retouché")));
    sources.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    cx.run_until_parked();
    view.update(cx, |v, _| {
        let fix = &mut v.card.as_mut().unwrap().link.correction;
        assert!(fix.attempt.is_none());
        let (message, alarming) = fix.message.clone().unwrap();
        assert!(alarming && message.starts_with("The request changed during the check"), "{message}");
    });
    assert_eq!(queued(cx), 0);
    corrections.update(cx, |c, _| {
        assert!(matches!(c.ledger.record(&id).unwrap().stage, Stage::Refused { .. }));
        assert!(c.ledger.edit(&id, prepared.text()));
    });
    // La forge relit une autre tête : état périmé, rien n'est envoyé, tout est gardé.
    let sources = feed(cx);
    view.update(cx, |v, cx| {
        v.card.as_mut().unwrap().link.correction.message = None;
        v.fix_action(0, FixAction::Validate, cx);
    });
    sources.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert_eq!(fix.moved, Some((HEAD.to_string(), Some(NEXT.to_string()))));
        assert_eq!(fix.message, None, "une seule explication : celle de l'état périmé");
        assert!(fix.attempt.is_none());
        assert_eq!(fix.selection.as_ref().unwrap().len(), 2);
        let lines = v.fix_view_lines(0, true, cx);
        assert_eq!(ids(&lines), STALE);
        assert_eq!(lines[2].label, "kev/app#12");
        assert_eq!(lines[4].label, "Pull request moved from 1212ccc to 3434ddd");
        assert_eq!(lines[5].label, "Your draft and selection (2) are still here. Nothing was sent.");
        // Une autre PR liée à cette même tâche n'hérite ni du brouillon ni de son état périmé.
        let mut other = snapshot_at(HEAD);
        other.pr = PrRef::github("kev", "lib", 15).unwrap();
        other.url = "https://github.com/kev/lib/pull/15".into();
        other.head_repo = Some("lib".into());
        let link = &mut v.card.as_mut().unwrap().link;
        let saved = link.saved.clone();
        let report = link.report.clone();
        link.saved.as_mut().unwrap().as_mut().unwrap().choose(&other, LinkOrigin::Manual, 1_001);
        link.report.as_mut().unwrap().links.push((other.pr.clone(), Lookup::Found(other.clone())));
        let j = (0..2).find(|j| v.fix_key_now(*j, cx).is_some_and(|(_, k)| k.pr.same(&other.pr))).expect("deuxième PR liée");
        assert!(v.fix_record(j, cx).is_none());
        assert!(v.fix_moved(j, cx).is_none(), "le changement de révision concerne uniquement la première PR");
        let other_lines = v.fix_view_lines(j, true, cx);
        assert!(other_lines.iter().all(|l| !l.id.ends_with("-stale") && l.role != FixRole::Heading));
        v.fix_action(j, FixAction::Close, cx);
        v.fix_action(j, FixAction::Destination(true), cx);
        let link = &mut v.card.as_mut().unwrap().link;
        assert!(link.correction.open && !link.correction.new_session);
        let next_pr = v.fix_key_now(j, cx).unwrap().1;
        v.show_correction(&next_pr);
        let link = &mut v.card.as_mut().unwrap().link;
        assert!(link.correction.proposal.is_none() && link.correction.moved.is_none());
        assert_eq!(link.other_corrections.len(), 1);
        link.correction.key = Some(next_pr);
        v.show_correction(&prepared.key);
        let link = &mut v.card.as_mut().unwrap().link;
        assert!(link.other_corrections.is_empty());
        assert_eq!(link.correction.proposal.as_ref(), Some(&id));
        assert!(link.correction.moved.is_some());
        link.correction.open = true;
        link.saved = saved;
        link.report = report;
        // Aucune autre action n'agit dans cet état.
        for refused in [FixAction::Validate, FixAction::Prepare, FixAction::Discard, FixAction::Toggle(UNIT.into()), FixAction::Destination(true), FixAction::Reread, FixAction::Back, FixAction::Review] {
            v.fix_action(0, refused, cx);
        }
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.attempt.is_none() && !fix.reading() && !fix.new_session && !fix.choosing);
        assert_eq!(fix.selection.as_ref().unwrap().len(), 2);
        assert_eq!(fix.proposal.as_deref(), Some(id.as_str()));
        // Sans forge lisible, « Actualiser » le dit et ne change rien.
        cx.remove_global::<super::super::pr_link::TestForge>();
        v.fix_action(0, FixAction::Refresh, cx);
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.message.as_ref().is_some_and(|(m, alarming)| *alarming && m.starts_with("GitHub can’t be read")), "{:?}", fix.message);
        assert!(fix.moved.is_some() && fix.refreshing.is_none());
        let lines = v.fix_view_lines(0, true, cx);
        assert_eq!(ids(&lines), [&STALE[1..], &["message"]].concat());
    });
    render(cx);
    view.read_with(cx, |v, _| assert!(v.card.as_ref().unwrap().link.correction.editor.is_none(), "aucun champ dans l'état périmé"));
    settle(cx);
    assert_eq!(queued(cx), 0);
    assert!(mock.calls_to("harness_send").is_empty());
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).unwrap();
        assert_eq!(r.sends, 0);
        assert!(matches!(&r.stage, Stage::Refused { why } if why.starts_with("The pull request moved from 1212ccc to 3434ddd")), "{:?}", r.stage);
        assert!(r.proposal.intent().ends_with("Rename y too."), "le texte privé est gardé");
        // Le refus se lit aussi dans le fil de la session.
        let notice = c.notice("tache").expect("refus dit dans le fil");
        assert!(notice.starts_with("Correction not sent: The pull request moved"), "{notice}");
    });
    // Relecture explicite : le lien relu répond encore l'ancienne tête, puis la nouvelle.
    let next_key = view.update(cx, |v, cx| {
        v.card.as_mut().unwrap().link.correction.refreshing = Some(0);
        v.correction_link_read(cx);
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.moved.is_none() && fix.refreshing.is_none());
        assert!(fix.carry.is_some() && fix.review_from.is_some(), "le retour à A impose une nouvelle préparation");

        let card = v.card.as_mut().unwrap();
        let saved = v.store.update(cx, |s, cx| s.observe_pr_report("tache", &link_report(NEXT), cx)).unwrap();
        card.link.saved = Some(Ok(saved));
        card.link.report = Some(link_report(NEXT));
        card.link.correction.refreshing = Some(0);
        v.correction_link_read(cx);
        let next_key = v.fix_key_now(0, cx).expect("PR relue").1;
        assert_eq!(next_key.head_sha, NEXT);
        let fix = &mut v.card.as_mut().unwrap().link.correction;
        assert_eq!(fix.moved, None);
        assert_eq!(fix.key.as_ref(), Some(&next_key));
        assert!(fix.ci.is_none() && fix.discussions.is_none(), "les lectures de l'ancienne tête ne valent plus");
        assert_eq!(fix.proposal.as_deref(), Some(id.as_str()), "la demande gardée n'est pas jetée");
        // Tant que la nouvelle tête n'est pas lue, rien ne se prépare ni ne part.
        v.fix_action(0, FixAction::Prepare, cx);
        v.fix_action(0, FixAction::Validate, cx);
        let fix = &mut v.card.as_mut().unwrap().link.correction;
        assert_eq!(fix.proposal.as_deref(), Some(id.as_str()));
        assert!(fix.attempt.is_none());
        // Les lectures de la nouvelle tête : `unit` réussit désormais, le fil reste ouvert.
        fix.serial += 1;
        let serial = fix.serial;
        let generation = v.link_serial;
        assert!(v.apply_fix_read(generation, serial, 0, next_key.clone(), Ok((Ok(ci_with(NEXT, CheckOutcome::Passed)), Some(report_at(NEXT)))), cx));
        let fix = &v.card.as_ref().unwrap().link.correction;
        let selection = fix.selection.as_ref().unwrap();
        assert_eq!(selection.key(), &next_key);
        assert_eq!(selection.len(), 1, "le compte ne garde aucun élément invisible");
        assert!(selection.is_chosen(OPEN) && !selection.is_chosen(UNIT));
        assert_eq!(fix.gone, ["unit"]);
        let lines = v.fix_view_lines(0, true, cx);
        let label = |what: &str| lines.iter().find(|l| l.id == format!("agents-sp-fix-0-{what}")).map(|l| l.label.clone());
        assert_eq!(label("review").as_deref(), Some("Now on 3434ddd. Check what still applies, then prepare the request."));
        assert_eq!(label("gone").as_deref(), Some("No longer applies: unit"));
        assert!(label("intent").is_some_and(|t| t.ends_with("Rename y too.")), "le texte gardé se relit");
        let main = primaries(&lines);
        assert_eq!(main.len(), 1);
        assert_eq!((main[0].label.as_str(), main[0].action.clone()), ("Update request (1)", Some(FixAction::Prepare)));
        assert!(lines.iter().all(|l| l.action != Some(FixAction::Validate)), "aucun envoi sans nouvelle confirmation");
        // Valider l'ancienne demande ne fait rien partir.
        v.fix_action(0, FixAction::Validate, cx);
        assert!(v.card.as_ref().unwrap().link.correction.attempt.is_none());
        next_key
    });
    render(cx);
    settle(cx);
    assert_eq!(queued(cx), 0);
    assert!(mock.calls_to("harness_send").is_empty());
    // Nouvelle confirmation : une autre demande pour la nouvelle tête, l'intention retouchée suit.
    let next_id = view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Prepare, cx);
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert_eq!(fix.message, None);
        assert!(fix.gone.is_empty() && fix.review_from.is_none());
        fix.proposal.clone().unwrap()
    });
    assert_ne!(next_id, id);
    let renewed = corrections.read_with(cx, |c, _| {
        let previous = c.ledger.record(&id).expect("la révision précédente garde sa demande");
        assert_eq!(previous.proposal.key.head_sha, HEAD);
        assert!(previous.proposal.intent().ends_with("Rename y too."));
        assert!(c.notice("tache").is_some(), "la préparation ne confirme rien");
        c.ledger.record(&next_id).unwrap().proposal.clone()
    });
    assert_eq!(renewed.key, next_key);
    assert_eq!(renewed.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), [OPEN]);
    assert!(renewed.intent().contains("Start from 3434ddd") && !renewed.intent().contains("1212ccc"), "{}", renewed.intent());
    assert!(renewed.intent().ends_with("Rename y too."), "{}", renewed.intent());
    render(cx);
    view.update(cx, |v, cx| {
        let lines = v.fix_view_lines(0, true, cx);
        let main = primaries(&lines);
        assert_eq!(main.len(), 1);
        assert_eq!((main[0].label.as_str(), main[0].action.clone()), ("Check and send", Some(FixAction::Validate)));
    });
    // Revalidée sur la nouvelle tête : un double clic ne lance qu'une vérification, et une
    // seule admission ; un clic après l'envoi ne renvoie rien.
    readable_forge(cx);
    let sources = feed(cx);
    view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Validate, cx);
        v.fix_action(0, FixAction::Validate, cx);
        assert!(v.card.as_ref().unwrap().link.correction.attempt.is_some());
        let lines = v.fix_view_lines(0, true, cx);
        let main = primaries(&lines);
        assert_eq!((main[0].label.as_str(), main[0].action.clone()), ("Checking…", None));
        // Une autre fiche qui confirmerait la même demande est refusée : une vérification à la fois.
        let store = v.store.clone();
        let again = PrCorrections::confirm(&corrections, &next_id, &store, |_, _| unreachable!("aucune seconde lecture"), |_, _| unreachable!(), |_, _, _| unreachable!(), cx);
        assert!(matches!(&again, Err(Blocked::Local(m)) if m.starts_with("This correction is already being checked")), "{again:?}");
    });
    assert!(corrections.read_with(cx, |c, _| c.checking(&next_id)));
    sources.send((Ok(ci_with(NEXT, CheckOutcome::Passed)), Some(report_at(NEXT)))).unwrap();
    settle(cx);
    view.update(cx, |v, cx| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert_eq!(fix.message, None, "l'état « envoyée une fois » suffit");
        assert!(!fix.open && fix.attempt.is_none() && fix.proposal.is_none(), "la section se replie sur le suivi");
        v.fix_action(0, FixAction::Validate, cx);
        assert!(v.card.as_ref().unwrap().link.correction.attempt.is_none(), "rien à renvoyer");
    });
    assert!(cx.update(|cx| cx.global::<TestSources>().0.borrow().is_empty()), "une seule relecture");
    settle(cx);
    let store = cx.update(AgentsStore::global);
    let again = cx.update(|cx| PrCorrections::confirm(&corrections, &next_id, &store,
        |_, _| unreachable!(), |_, _| unreachable!(), |_, _, _| unreachable!(), cx));
    assert_eq!(again, Err(Blocked::AlreadySent));
    settle(cx);
    let sends = corrections.read_with(cx, |c, _| c.ledger.record(&next_id).unwrap().sends);
    assert_eq!(sends, 1);
    // Cette fiche isolée n’est pas connectée : une admission, encore en file.
    assert_eq!(queued(cx), 1);
    store.read_with(cx, |s, _| {
        assert!(!s.connected);
        assert_eq!(s.queues["tache"].items[0].text, renewed.outgoing());
    });
    assert!(mock.calls_to("harness_send").is_empty());
    render(cx);
    // Partie : la surface s'est refermée d'elle-même et a rendu le clavier.
    view.read_with(cx, |v, _| {
        assert!(!v.correction_surface_open());
        assert!(!v.card.as_ref().unwrap().link.correction_surface.shown());
    });
    // L'après reste lisible fiche fermée puis rouverte (retour après reconnexion).
    view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Close, cx);
        let record = v.fix_record(0, cx).unwrap();
        assert_eq!(record.proposal.id, next_id);
        assert_eq!(record.remote, RemoteState::NotStarted);
        let lines = v.fix_view_lines(0, true, cx);
        assert_eq!(lines[0].label, "Sent once · nothing published");
        assert!(lines.iter().any(|l| l.label == "New CI: not started · nothing was published"));
        assert!(lines.iter().all(|l| l.role != FixRole::Primary && l.id != "agents-sp-fix-0-stale"));
        assert_eq!(key.head_sha, HEAD);
    });
    for method in ["harness_publish_changes", "harness_rebase_task", "harness_apply_changes"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }

    fn settle(cx: &mut gpui_kit::TestAppContext) {
        for _ in 0..4 {
            cx.run_until_parked();
            if let Some(m) = cx.update(|cx| inser_agents::harness::current_harness_client(cx)).and_then(|c| c.mock().cloned()) {
                m.settle();
            }
        }
        cx.run_until_parked();
    }
}

/// SP-A01 · La surface de correction ouverte depuis la fiche, puis la fenêtre rétrécit sous le
/// seuil. La vraie mesure (`SessionPanelView::place`, comme un volet) retire la fiche ; la
/// surface reste montrée et utilisable au clavier jusqu'à sa fermeture, en anglais et en
/// français. L'envoi en cours arrive une seule fois. Fermée, elle rend le clavier au fil, et la
/// fiche revient avec la place, son suivi intact.
#[gpui_kit::test]
fn sp_a01_surface_stays_usable_when_the_window_shrinks_under_it(cx: &mut gpui_kit::TestAppContext) {
    use std::cell::RefCell;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Bounds, Entity, Focusable as _, Render, Window, WindowBounds, WindowOptions, size};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{HarnessLink, View};
    use inser_agents_ui::thread::ThreadView;
    use serde_json::json;

    /// Un volet : le fil et sa fiche, mesurés sur toute la fenêtre à chaque rendu.
    struct Pane {
        panel: Entity<SessionPanelView>,
        thread: Entity<ThreadView>,
    }

    impl Render for Pane {
        fn render(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let size = window.viewport_size();
            let canvas = super::layout::Canvas { width: size.width.into(), height: size.height.into(), narrowest: size.width.into() };
            let thread = self.thread.clone();
            let inset = self.panel.update(cx, |p, cx| p.place("tache", canvas, &thread, cx));
            thread.update(cx, |t, cx| t.set_lane_inset(inset, cx));
            div().relative().size_full().flex().child(thread).child(self.panel.clone())
        }
    }

    type Mounted = (Entity<SessionPanelView>, Entity<ThreadView>);
    let mock = MockHarness::new(MockOptions::instant());
    let slot: Rc<RefCell<Option<Mounted>>> = Rc::default();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1300.), px(800.)) })),
        ..Default::default()
    };
    let (window, _) = cx.update(|cx| {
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
        let slot = slot.clone();
        gpui_kit::open_window(options, cx, move |w, cx| {
            let panel = cx.new(|cx| SessionPanelView::new(w, cx));
            let thread = cx.new(|cx| ThreadView::new("tache", w, cx));
            *slot.borrow_mut() = Some((panel.clone(), thread.clone()));
            cx.new(|_| Pane { panel, thread })
        })
        .unwrap()
    });
    let (view, thread) = slot.borrow_mut().take().unwrap();
    let render = |cx: &mut gpui_kit::TestAppContext, language: Language| {
        for _ in 0..2 {
            cx.update_window(window, |_, w, cx| with_language(language, || w.render_frame(cx))).unwrap();
            cx.run_until_parked();
        }
    };
    let queued = |cx: &mut gpui_kit::TestAppContext| {
        cx.update(|cx| AgentsStore::global(cx).read(cx).queues.get("tache").map_or(0, |q| q.items.len()))
    };
    let card_shown = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, _| w.try_find(SESSION_PANEL_ID).is_some()).unwrap()
    };
    render(cx, Language::English);
    assert!(card_shown(cx), "la colonne tient à 1 300 px");
    view.update(cx, |v, cx| v.choose_link(snapshot(), LinkOrigin::Manual, cx));
    render(cx, Language::English);
    view.update(cx, |v, cx| {
        let card = v.card.as_mut().unwrap();
        card.link.report = Some(LinkReport { host: None, unread: None,
            read_at_ms: 1_000,
            forge: ForgeState::Ready("synth-user".into()),
            remotes: Vec::new(),
            links: vec![(pr(), Lookup::Found(snapshot_at(HEAD)))],
            published: None,
            suggestion: None,
        });
        card.link.correction.open = true;
        card.link.correction.serial = 2;
        let key = v.fix_key_now(0, cx).expect("PR lue maintenant").1;
        let generation = v.link_serial;
        assert!(v.apply_fix_read(generation, 2, 0, key, Ok((Ok(ci_at(HEAD)), Some(report()))), cx));
        v.fix_action(0, FixAction::Toggle(UNIT.into()), cx);
        v.fix_action(0, FixAction::Toggle(OPEN.into()), cx);
        v.fix_action(0, FixAction::Prepare, cx);
    });
    render(cx, Language::English);
    view.read_with(cx, |v, _| assert!(v.correction_surface_open(), "surface montrée depuis la fiche"));
    // La fenêtre rétrécit : plus de colonne, plus de fiche ; la surface reste, avec le clavier.
    cx.simulate_window_resize(window, size(px(900.), px(800.)));
    for language in [Language::French, Language::English] {
        render(cx, language);
        assert!(!card_shown(cx), "la fiche n'a plus sa colonne");
        cx.update_window(window, |_, w, cx| {
            let v = view.read(cx);
            assert!(v.correction_surface_open(), "la surface reste montrée ({language:?})");
            assert!(v.card.as_ref().unwrap().link.correction_surface.holds_focus(w, cx), "le clavier reste dans la surface");
        })
        .unwrap();
    }
    let input = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.editor.as_ref().expect("champ de l'intention").1.clone());
    let before = input.read_with(cx, |s, _| s.value().len());
    cx.update_window(window, |_, w, cx| w.focus(&input.focus_handle(cx), cx)).unwrap();
    render(cx, Language::English);
    cx.update_window(window, |_, w, cx| w.dispatch_keystroke(gpui_kit::Keystroke::parse("z").unwrap(), cx)).unwrap();
    render(cx, Language::English);
    assert_eq!(input.read_with(cx, |s, _| s.value().len()), before + 1, "la surface reçoit la frappe");
    // L'envoi part pendant que la fiche est retirée : sa réponse arrive, une seule fois.
    let corrections = cx.update(PrCorrections::global);
    let id = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.proposal.clone().unwrap());
    readable_forge(cx);
    let sources = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    render(cx, Language::French);
    view.read_with(cx, |v, _| assert!(v.correction_surface_open(), "la surface attend la relecture"));
    sources.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    for _ in 0..4 {
        cx.run_until_parked();
        mock.settle();
    }
    render(cx, Language::English);
    assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().sends), 1, "envoyée une fois");
    let delivered = queued(cx) + mock.calls_to("harness_send").len();
    assert!((1..=2).contains(&delivered), "un seul message, en file ou parti : {delivered}");
    cx.update_window(window, |_, w, cx| {
        assert!(!view.read(cx).correction_surface_open(), "partie : la surface s'est refermée");
        assert!(!card_shown_in(w));
        assert!(thread.focus_handle(cx).contains_focused(w, cx), "le clavier revient au fil");
    })
    .unwrap();
    // La place revient : la fiche aussi, avec le suivi de la demande partie.
    cx.simulate_window_resize(window, size(px(1300.), px(800.)));
    render(cx, Language::English);
    assert!(card_shown(cx), "la fiche revient avec sa colonne");
    view.update(cx, |v, cx| assert_eq!(v.fix_record(0, cx).map(|r| r.sends), Some(1)));

    fn card_shown_in(w: &mut Window) -> bool {
        w.try_find(SESSION_PANEL_ID).is_some()
    }
}

/// COR-A01 · Ce que la forge répond pendant que l'onglet détaché qui a lancé la revalidation est
/// fermé, ou ce qui a changé entre-temps.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ending {
    Passes,
    MovedHead,
    Refreshed,
    Delayed,
    DelayedSame,
    CiMoved,
    CiShared,
    CiLast,
    Entered,
    EnteredNumber,
    CiKept,
    LinkUnreadable,
    Reopened,
    CiSame,
    Returned,
    SaveFailed,
    Unchanged,
    Unreadable,
    Unlinked,
    Restarted,
    Relinked,
    Switched,
    Archived,
    Deleting,
    Missing,
    Partial,
}

use crate::view::panel_tests::{Fixture, FIRST, SECOND};
use gpui_kit::test::TestWindowExt as _;

fn prepared_tab(cx: &mut gpui_kit::TestAppContext, language: Language, new_session: bool)
    -> (Fixture, gpui_kit::AnyWindowHandle, gpui_kit::Entity<SessionPanelView>, String)
{
    prepare_link(cx, language, new_session, Liaison::Manuelle)
}

enum Liaison { Manuelle, Gardee, Suggestion, Deux, Durable(inser_agents::persist::Storage) }

fn prepare_link(cx: &mut gpui_kit::TestAppContext, language: Language, new_session: bool, liaison: Liaison)
    -> (Fixture, gpui_kit::AnyWindowHandle, gpui_kit::Entity<SessionPanelView>, String)
{
    let suggested = matches!(liaison, Liaison::Gardee);
    let automatic = matches!(liaison, Liaison::Suggestion);
    let app = with_language(language, || Fixture::new(cx, 1600., 838.));
    if cx.update(|cx| cx.has_global::<SousBash>()) {
        use inser_agents::harness::core::{HarnessKind, Launched};
        app.store.update(cx, |s, _| {
            (s.bash, s.rpc_protocol) = (true, Some(4));
            s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
        });
    }
    if let Some(project) = cx.update(|cx| cx.try_global::<ProjetReel>().map(|p| p.0.clone())) {
        app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().repo = project);
    }
    if let Liaison::Durable(storage) = &liaison {
        cx.update(|cx| inser_agents::persist::set_storage(cx, storage.clone()));
    }
    readable_forge(cx);
    cx.update_window(app.window, |_, w, cx| crate::session_windows::move_to_new_window(SECOND, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, view) = cx.read(|cx| crate::session_windows::detached_panel(SECOND, cx)).expect("onglet détaché");
    let draw = |cx: &mut gpui_kit::TestAppContext, window: gpui_kit::AnyWindowHandle| {
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| with_language(language, || w.render_frame(cx))).unwrap();
        }
        cx.run_until_parked();
    };
    cx.simulate_window_resize(other, gpui_kit::size(px(1300.), px(800.)));
    draw(cx, other);
    let driver = Rc::new(Suivi(HEAD.into(), Default::default()));
    view.update(cx, |v, cx| {
        assert_eq!(v.card.as_ref().map(|c| c.task_id.as_str()), Some(SECOND), "la fiche de l'onglet détaché");
        if suggested {
            let card = v.card.as_mut().unwrap();
            card.link.report = Some(LinkReport { host: None, unread: None,
                read_at_ms: 1_000, forge: ForgeState::Ready("synth-user".into()), remotes: Vec::new(),
                links: vec![], published: None, suggestion: Some(Lookup::Found(snapshot())),
            });
            let active = &card.link.resolution().active[0];
            assert!(!active.saved && active.origin == LinkOrigin::Suggested);
            let target = super::super::pr_ci::ci_target(active).unwrap();
            v.follow_checks_with(target, driver.clone(), cx);
        } else if !automatic {
            v.choose_link(snapshot(), LinkOrigin::Manual, cx);
            if matches!(liaison, Liaison::Deux) {
                let mut other = snapshot();
                other.pr = PrRef::github("kev", "autre", 13).unwrap();
                other.url = other.pr.url();
                v.choose_link(other, LinkOrigin::Manual, cx);
            }
        }
    });
    if automatic { branch(cx, &view, 12); }
    draw(cx, other);
    if suggested {
        let key = view.read_with(cx, |v, _| v.card.as_ref().unwrap().ci.follow.as_ref().unwrap().key().to_string());
        assert_eq!(app.store.read_with(cx, |s, _| s.ci_history(&key).unwrap().head.clone()).as_deref(), Some(HEAD));
        driver.0.set(NEXT);
        cx.update_window(other, |_, w, cx| w.click("agents-sp-pr-keep-0", cx)).unwrap();
        draw(cx, other);
        assert!(app.store.read_with(cx, |s, cx| s.pr_links(SECOND, cx).unwrap().links[0].origin == LinkOrigin::Suggested));
    }
    let id = view.update(cx, |v, cx| {
        let generation = v.link_serial;
        let card = v.card.as_mut().unwrap();
        if !automatic {
            card.link.report = Some(LinkReport { host: None, unread: None,
                read_at_ms: 1_000, forge: ForgeState::Ready("synth-user".into()), remotes: Vec::new(),
                links: vec![(pr(), Lookup::Found(snapshot_at(HEAD)))], published: None, suggestion: None,
            });
        }
        let fix = &mut card.link.correction;
        fix.open = true;
        fix.serial += 1;
        let serial = fix.serial;
        let key = v.fix_key_now(0, cx).expect("PR lue maintenant").1;
        assert!(v.apply_fix_read(generation, serial, 0, key, Ok((Ok(ci_at(HEAD)), Some(report()))), cx));
        v.fix_action(0, FixAction::Toggle(UNIT.into()), cx);
        v.fix_action(0, FixAction::Toggle(OPEN.into()), cx);
        v.fix_action(0, FixAction::Destination(new_session), cx);
        v.fix_action(0, FixAction::Prepare, cx);
        v.card.as_ref().unwrap().link.correction.proposal.clone().expect("demande prête")
    });
    draw(cx, other);
    (app, other, view, id)
}

/// COR-A01 · « Vérifier et envoyer » dans la fiche d'un onglet détaché, puis l'onglet se ferme
/// pendant la revalidation : la fenêtre part avec sa fiche. La revalidation va au bout dans le
/// registre : réussie, la demande est mise en file une seule fois ; refusée, en erreur, PR déliée
/// ou harness relancé, rien ne part et le refus se lit dans le fil de la session et dans la fiche
/// de la fenêtre principale. Doubles : harness simulé, forge simulée (aucune écriture GitHub).
fn tab_closed_during_check(cx: &mut gpui_kit::TestAppContext, language: Language, ending: Ending) {
    let (app, other, view, id) = prepare_link(cx, language, false, if ending == Ending::CiKept { Liaison::Gardee } else { Liaison::Manuelle });
    let outgoing = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal.outgoing());
    let sources = feed(cx);
    // Double clic : une seule revalidation part (une seule lecture), la seconde ne fait rien.
    view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Validate, cx);
        v.fix_action(0, FixAction::Validate, cx);
    });
    assert!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.attempt.is_some()), "{ending:?} {language:?}");
    assert!(cx.update(|cx| cx.global::<TestSources>().0.borrow().is_empty()), "une seule lecture pour deux clics");
    let earlier = (ending == Ending::Delayed).then(|| actualiser(cx, &view, false));
    let delayed = match ending {
        Ending::Delayed | Ending::DelayedSame | Ending::LinkUnreadable => Some(actualiser(cx, &view, false)),
        Ending::Entered | Ending::EnteredNumber => {
            view.update(cx, |v, cx| {
                v.fix_action(0, FixAction::Close, cx);
                v.set_link_editing(true, cx);
            });
            cx.update_window(other, |_, w, cx| w.render_frame(cx)).unwrap();
            let input = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.editor_input().unwrap());
            let (tx, rx) = futures::channel::oneshot::channel();
            let forge = std::sync::Arc::new(LecturePr(std::sync::Mutex::new(Some(rx))));
            cx.update(|cx| cx.set_global(super::super::pr_link::TestForge(forge.clone())));
            cx.update_window(other, |_, w, cx| input.update(cx, |s, cx| {
                s.set_value(if ending == Ending::Entered { pr().url() } else { "12".into() }, w, cx);
                cx.emit(InputEvent::PressEnter { secondary: false, shift: false });
            })).unwrap();
            cx.run_until_parked();
            assert!(forge.0.lock().unwrap().is_none());
            readable_forge(cx);
            Some(tx)
        }
        _ => None,
    };
    if ending == Ending::Reopened {
        let read = feed(cx);
        view.update(cx, |v, cx| {
            v.fix_action(0, FixAction::Close, cx);
            v.fix_action(0, FixAction::Open, cx);
        });
        let mut discussions = report();
        discussions.head_moved = Some(NEXT.into());
        read.send((Ok(ci_at(HEAD)), Some(discussions))).unwrap();
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.moved.is_some()));
    }
    if ending == Ending::CiKept {
        let key = view.read_with(cx, |v, _| v.card.as_ref().unwrap().ci.follow.as_ref().unwrap().key().to_string());
        assert!(app.store.update(cx, |s, cx| s.refresh_ci(&key, cx)));
        cx.run_until_parked();
        app.store.read_with(cx, |s, _| {
            assert_eq!(s.ci_reads(&key), 2);
            assert_eq!(s.ci_history(&key).unwrap().head.as_deref(), Some(NEXT));
        });
    }
    let shared = matches!(ending, Ending::CiShared | Ending::CiLast).then(|| {
        let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
        let (tx, rx) = futures::channel::oneshot::channel();
        let driver = Rc::new(Suivi(NEXT.into(), std::cell::Cell::new(Some(rx))));
        view.update(cx, |v, cx| v.follow_checks_with(target.clone(), driver.clone(), cx));
        let key = app.store.read_with(cx, |s, _| s.ci_key(&target));
        let other = (ending == Ending::CiShared).then(|| app.store.update(cx, |s, cx| s.follow_ci_for(Some(FIRST), target, driver, cx)));
        cx.run_until_parked();
        assert!(app.store.read_with(cx, |s, _| s.ci_reading(&key)));
        (tx, key, other)
    });
    if matches!(ending, Ending::CiMoved | Ending::CiSame) {
        let head = if ending == Ending::CiMoved { NEXT } else { HEAD };
        let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
        view.update(cx, |v, cx| v.follow_checks_with(target.clone(), Rc::new(Suivi(head.into(), Default::default())), cx));
        cx.run_until_parked();
        app.store.read_with(cx, |s, _| assert_eq!(s.ci_history(&s.ci_key(&target)).unwrap().head.as_deref(), Some(head)));
    }
    // L'onglet se ferme pendant la revalidation : sa fenêtre part, sa fiche avec elle.
    let gone = view.downgrade();
    drop(view);
    cx.update_window(other, |_, w, _| w.remove_window()).unwrap();
    app.settle(cx);
    assert!(gone.upgrade().is_none(), "la fiche de l'onglet fermé n'existe plus");
    if let Some((tx, key, other)) = shared {
        tx.send(()).unwrap();
        cx.run_until_parked();
        app.store.read_with(cx, |s, _| {
            assert_eq!(s.ci_history(&key).unwrap().head.as_deref(), other.as_ref().map(|_| NEXT));
            assert_eq!(s.ci_watching(&key), other.is_some());
            assert!(!s.ci_reading(&key));
            assert_eq!(s.ci_reads(&key), 1);
        });
    }
    if let Some(delayed) = delayed {
        let unreadable = (ending == Ending::LinkUnreadable).then(|| app.store.read_with(cx, |s, cx| {
            let storage = inser_agents::persist::storage(cx);
            let key = format!("inser.agents.prLinks.{}.{SECOND}", s.draft_profile());
            let saved = storage.get(&key).unwrap();
            storage.set(&key, "{").unwrap();
            assert!(s.pr_links(SECOND, cx).is_err());
            (storage, key, saved)
        }));
        delayed.send(if ending == Ending::DelayedSame { HEAD } else { NEXT }).unwrap();
        cx.run_until_parked();
        if let Some((storage, key, saved)) = unreadable {
            assert_eq!(storage.get(&key).as_deref(), Some("{"));
            storage.set(&key, &saved).unwrap();
        }
        if let Some(earlier) = earlier {
            earlier.send(HEAD).unwrap();
            cx.run_until_parked();
        }
        app.store.read_with(cx, |s, cx| {
            assert_eq!(s.pr_links(SECOND, cx).unwrap().cached(&pr()).unwrap(), &snapshot());
            assert!(s.pr_links(FIRST, cx).unwrap().cached(&pr()).is_none());
        });
    }
    match ending {
        Ending::Refreshed | Ending::Returned | Ending::SaveFailed | Ending::Unchanged => app.store.update(cx, |s, cx| {
            let head = if ending == Ending::Unchanged { HEAD } else { NEXT };
            let mut refreshed = LinkReport { host: None, unread: None,
                read_at_ms: 2_000, forge: ForgeState::Ready("synth-user".into()), remotes: Vec::new(),
                links: vec![(pr(), Lookup::Found(snapshot_at(head)))], published: None, suggestion: None,
            };
            if ending == Ending::SaveFailed {
                let storage = inser_agents::persist::storage(cx);
                storage.set_failing(Some("disque plein"));
                assert_eq!(s.observe_pr_report(SECOND, &refreshed, cx).unwrap_err(), "disque plein");
                storage.set_failing(None);
                return;
            }
            let saved = s.observe_pr_report(SECOND, &refreshed, cx).unwrap();
            assert_eq!(saved.cached(&pr()).unwrap().head_sha, head);
            if ending == Ending::Returned {
                refreshed.links[0].1 = Lookup::Found(snapshot());
                s.observe_pr_report(SECOND, &refreshed, cx).unwrap();
            }
        }),
        Ending::Unlinked => {
            app.store.update(cx, |s, cx| s.unlink_pr(SECOND, &pr(), cx)).expect("PR déliée");
        }
        Ending::Relinked => app.store.update(cx, |s, cx| {
            let old = s.pr_links(SECOND, cx).unwrap();
            s.unlink_pr(SECOND, &pr(), cx).unwrap();
            let new = s.choose_pr(SECOND, &snapshot(), LinkOrigin::Manual, cx).unwrap();
            assert_ne!(old.links[0].linked_at_ms, new.links[0].linked_at_ms);
        }),
        Ending::Switched => {
            app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
            app.settle(cx);
            app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
            app.settle(cx);
        }
        Ending::Archived => assert!(app.store.update(cx, |s, cx| s.archive_session(SECOND, cx))),
        Ending::Deleting => assert!(app.store.update(cx, |s, _| s.deleting.insert(SECOND.into()))),
        Ending::Missing => assert!(app.store.update(cx, |s, _| s.tasks.shift_remove(SECOND).is_some())),
        Ending::Restarted => app.store.update(cx, |s, cx| {
            s.epoch += 1;
            cx.notify();
        }),
        _ => {}
    }
    let reading: Sources = match ending {
        Ending::Partial => {
            let mut r = report();
            r.threads.items.clear();
            r.threads.gap = Some(inser_core::session_panel::pr_discussions::Gap::Forbidden("403".into()));
            (Ok(ci_at(HEAD)), Some(r))
        }
        Ending::MovedHead => (Ok(ci_at(NEXT)), Some(report())),
        Ending::Unreadable => (Err("gh: HTTP 502".into()), None),
        _ => (Ok(ci_at(HEAD)), Some(report())),
    };
    sources.send(reading).unwrap();
    with_language(language, || {
        for _ in 0..4 {
            cx.run_until_parked();
            app.mock.settle();
        }
    });
    let corrections = cx.update(PrCorrections::global);
    let (stage, sends, notice, checking) = corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).expect("la demande reste au registre");
        (r.stage.clone(), r.sends, with_language(language, || c.notice(SECOND)), c.checking(&id))
    });
    assert!(!checking, "la revalidation est allée au bout");
    let mine = |text: &str| inser_agents::compose::drafts::correction::marker_of(text) == Some(id.as_str()) || text.contains(&id);
    let queued = cx.update(|cx| AgentsStore::global(cx).read(cx).queues.get(SECOND).map_or(0, |q| q.items.iter().filter(|m| mine(&m.text)).count()));
    let calls = app.mock.calls_to("harness_send");
    let sent = calls.iter().filter(|call| mine(&call.to_string())).count();
    assert_eq!(calls.len(), sent, "aucun autre départ");
    let english = language == Language::English;
    if matches!(ending, Ending::Passes | Ending::Switched | Ending::Unchanged | Ending::DelayedSame | Ending::CiSame) {
        assert!(matches!(stage, Stage::Admitted { .. }), "{stage:?}");
        assert_eq!(sends, 1);
        assert_eq!((queued, sent), (0, 1), "un départ pour deux clics");
        assert_eq!(calls[0]["taskId"], SECOND);
        assert_eq!(calls[0]["consigne"], outgoing);
        assert_eq!(notice, None);
    } else {
        let Stage::Refused { why } = &stage else { panic!("{ending:?} : {stage:?}") };
        let expected = match (ending, english) {
            (Ending::MovedHead | Ending::Refreshed, true) => "The pull request moved from 1212ccc to 3434ddd",
            (Ending::MovedHead | Ending::Refreshed, false) => "La pull request est passée de 1212ccc à 3434ddd",
            (Ending::Returned | Ending::SaveFailed | Ending::Delayed | Ending::CiMoved | Ending::CiShared | Ending::CiLast | Ending::CiKept | Ending::Reopened | Ending::Entered | Ending::EnteredNumber, true) => "The pull request changed",
            (Ending::Returned | Ending::SaveFailed | Ending::Delayed | Ending::CiMoved | Ending::CiShared | Ending::CiLast | Ending::CiKept | Ending::Reopened | Ending::Entered | Ending::EnteredNumber, false) => "La pull request a changé",
            (Ending::LinkUnreadable, true) => "The saved pull request link can’t be read",
            (Ending::LinkUnreadable, false) => "La liaison de pull request enregistrée est illisible",
            (Ending::Unreadable, true) => "Can’t check the pull request again: gh: HTTP 502",
            (Ending::Unreadable, false) => "Impossible de revérifier la pull request : gh: HTTP 502",
            (Ending::Unlinked | Ending::Relinked, true) => "The linked pull request, session or profile changed",
            (Ending::Unlinked | Ending::Relinked, false) => "La pull request liée, la session ou le profil a changé",
            (Ending::Restarted, true) => "The harness restarted during the check",
            (Ending::Restarted, false) => "Le harness a redémarré pendant la vérification",
            (Ending::Archived, true) => "This session is archived",
            (Ending::Archived, false) => "Cette session est archivée",
            (Ending::Deleting, true) => "This session is being deleted",
            (Ending::Deleting, false) => "Cette session est en cours de suppression",
            (Ending::Missing, true) => "This session is no longer available",
            (Ending::Missing, false) => "Cette session n’est plus disponible",
            (Ending::Partial, true) => "Can’t check the pull request again: a selected discussion could not be read",
            (Ending::Partial, false) => "Impossible de revérifier la pull request : une discussion sélectionnée est illisible",
            (Ending::Passes | Ending::Switched | Ending::Unchanged | Ending::DelayedSame | Ending::CiSame, _) => unreachable!(),
        };
        assert!(why.starts_with(expected), "{ending:?} {language:?} : {why}");
        assert_eq!((sends, queued, sent), (0, 0, 0), "rien ne part");
        let prefix = if english { "Correction not sent: " } else { "Correction non envoyée : " };
        assert_eq!(notice.as_deref(), Some(format!("{prefix}{why}").as_str()));
    }
    match ending {
        Ending::Archived => app.store.update(cx, |s, cx| s.restore_session(SECOND, cx)),
        Ending::Deleting => assert!(app.store.update(cx, |s, _| s.deleting.remove(SECOND))),
        Ending::Missing => return,
        _ => {}
    }
    // Là où l'utilisateur la cherchera : le fil de la session, dans la fenêtre principale.
    app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
    for _ in 0..2 {
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| with_language(language, || w.render_frame(cx))).unwrap();
    }
    cx.update_window(app.window, |_, w, _| {
        let shown = w.try_find("correction-notice").map(|n| n.label().unwrap_or_default().to_owned());
        assert_eq!(shown, notice.clone(), "{ending:?} {language:?}");
        // Et la fiche de la session, tant que la PR y est liée.
        if ending != Ending::Unlinked {
            let stage_line = w.try_find("agents-sp-fix-0-stage").map(|n| n.label().unwrap_or_default().to_owned());
            let expected = match (&stage, english) {
                (Stage::Admitted { .. }, true) => "Sent once · nothing published".to_string(),
                (Stage::Admitted { .. }, false) => "Envoyée une fois · rien n’est publié".to_string(),
                (Stage::Refused { why }, true) => format!("Not sent: {why}"),
                (Stage::Refused { why }, false) => format!("Non envoyée : {why}"),
                (other, _) => panic!("{other:?}"),
            };
            assert_eq!(stage_line.as_deref(), Some(expected.as_str()), "{ending:?} {language:?}");
        }
    })
    .unwrap();
    if notice.is_some() {
        // « Masquer » ne retire que l'avis : la demande reste reprenable dans la fiche.
        cx.update_window(app.window, |_, w, cx| w.click("correction-notice-dismiss", cx)).unwrap();
        app.settle(cx);
        cx.update_window(app.window, |_, w, _| assert!(w.try_find("correction-notice").is_none())).unwrap();
        corrections.read_with(cx, |c, _| assert!(matches!(c.ledger.record(&id).unwrap().stage, Stage::Refused { .. })));
    }
    if ending == Ending::LinkUnreadable {
        // La liaison est de nouveau lisible. Reprendre sur B dans une fiche neuve.
        cx.update_window(app.window, |_, w, cx| crate::session_windows::move_to_new_window(SECOND, w, cx)).unwrap();
        cx.run_until_parked();
        let (window, view) = cx.read(|cx| crate::session_windows::detached_panel(SECOND, cx)).unwrap();
        cx.simulate_window_resize(window, gpui_kit::size(px(1300.), px(800.)));
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        actualiser(cx, &view, false).send(NEXT).unwrap();
        cx.run_until_parked();
        assert_eq!(app.store.read_with(cx, |s, cx| s.pr_links(SECOND, cx).unwrap().cached(&pr()).unwrap().head_sha.clone()), NEXT);
        let read = feed(cx);
        view.update(cx, |v, cx| v.fix_action(0, FixAction::Open, cx));
        read.send((Ok(ci_at(NEXT)), Some(report_at(NEXT)))).unwrap();
        cx.run_until_parked();
        let next = view.update(cx, |v, cx| {
            for action in [FixAction::Toggle(UNIT.into()), FixAction::Toggle(OPEN.into()), FixAction::Prepare] {
                v.fix_action(0, action, cx);
            }
            let p = v.fix_record(0, cx).unwrap().proposal;
            assert_eq!(p.key.head_sha, NEXT);
            assert_ne!(p.id, id);
            p.outgoing()
        });
        assert!(app.mock.calls_to("harness_send").is_empty());
        assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.outgoing()), outgoing);
        let retry = feed(cx);
        view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
        retry.send((Ok(ci_at(NEXT)), Some(report_at(NEXT)))).unwrap();
        app.settle(cx);
        let calls = app.mock.calls_to("harness_send");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["taskId"], SECOND);
        assert_eq!(calls[0]["consigne"], next);
        assert!(corrections.read_with(cx, |c, _| c.notice(SECOND).is_none()));
    }
}

#[gpui_kit::test]
fn cor_a01_tab_closed_during_a_passing_check_queues_once_in_english(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::English, Ending::Passes);
}

#[gpui_kit::test]
fn cor_a01_onglet_ferme_pendant_une_verification_reussie_met_en_file_une_fois(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::French, Ending::Passes);
}

#[gpui_kit::test]
fn cor_a01_tab_closed_during_a_refused_check_says_so_in_english(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::English, Ending::MovedHead);
}

#[gpui_kit::test]
fn cor_a01_onglet_ferme_pendant_une_verification_refusee_le_dit(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::French, Ending::MovedHead);
}

#[gpui_kit::test]
fn cor_a01_tab_closed_during_a_failing_check_says_so_in_english(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::English, Ending::Unreadable);
}

#[gpui_kit::test]
fn cor_a01_onglet_ferme_pendant_une_verification_en_erreur_le_dit(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::French, Ending::Unreadable);
}

#[gpui_kit::test]
fn cor_a01_unlinked_pull_request_while_waiting_cancels_in_english(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::English, Ending::Unlinked);
}

#[gpui_kit::test]
fn cor_a01_pr_deliee_pendant_l_attente_annule(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::French, Ending::Unlinked);
}

#[gpui_kit::test]
fn cor_a01_harness_restarted_while_waiting_cancels_in_english(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::English, Ending::Restarted);
}

#[gpui_kit::test]
fn cor_a01_harness_relance_pendant_l_attente_annule(cx: &mut gpui_kit::TestAppContext) {
    tab_closed_during_check(cx, Language::French, Ending::Restarted);
}

fn relecture_partielle(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Back, cx);
        let key = v.fix_key_now(0, cx).unwrap().1;
        let mut partial = report();
        partial.threads.items.clear();
        partial.threads.gap = Some(inser_core::session_panel::pr_discussions::Gap::Truncated(1));
        let serial = v.card.as_ref().unwrap().link.correction.serial;
        assert!(v.apply_fix_read(v.link_serial, serial, 0, key.clone(), Ok((Ok(ci_at(HEAD)), Some(partial))), cx));
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.gone.is_empty(), "une lecture incomplète ne prouve aucune disparition");
        assert!(fix.selection.as_ref().unwrap().is_chosen(OPEN));
        let lines = v.fix_view_lines(0, true, cx);
        assert!(lines.iter().any(|l| l.label.contains(tr("could not be read", "illisible"))));
        assert!(v.apply_fix_read(v.link_serial, serial, 0, key, Ok((Ok(ci_at(HEAD)), Some(report()))), cx));
        assert!(v.card.as_ref().unwrap().link.correction.selection.as_ref().unwrap().is_chosen(OPEN));
    });
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn tentative_remplacee(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, id) = prepared_tab(cx, language, false);
    let first = feed(cx);
    let second = feed(cx);
    view.update(cx, |v, cx| {
        for action in [FixAction::Validate, FixAction::Discard, FixAction::Prepare, FixAction::Validate] {
            v.fix_action(0, action, cx);
        }
        assert_eq!(v.card.as_ref().unwrap().link.correction.proposal.as_ref(), Some(&id));
    });
    let corrections = cx.update(PrCorrections::global);
    first.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    cx.run_until_parked();
    assert!(corrections.read_with(cx, |c, _| c.checking(&id)), "la seconde attend sa propre réponse");
    view.read_with(cx, |v, _| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.open && fix.attempt.is_some() && fix.message.is_none());
    });
    second.send((Err("502".into()), None)).unwrap();
    cx.run_until_parked();
    assert!(corrections.read_with(cx, |c, _| c.notice(SECOND).unwrap().contains("502")));
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn autre_selection(
    cx: &mut gpui_kit::TestAppContext,
    app: &Fixture,
    window: gpui_kit::AnyWindowHandle,
    view: &Entity<SessionPanelView>,
    refused: bool,
) {
    view.update(cx, |v, cx| {
        v.card.take();
        cx.notify();
    });
    app.settle(cx);
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        let card = v.card.as_mut().unwrap();
        card.link.report = Some(LinkReport { host: None, unread: None,
            read_at_ms: 2_000, forge: ForgeState::Ready("synth-user".into()), remotes: Vec::new(),
            links: vec![(pr(), Lookup::Found(snapshot()))], published: None, suggestion: None,
        });
        if refused {
            assert!(v.fix_view_lines(0, true, cx).iter().any(|l| l.label.contains("502")));
        }
        let key = v.fix_key_now(0, cx).unwrap().1;
        let fix = &mut v.card.as_mut().unwrap().link.correction;
        fix.open = true;
        let serial = fix.serial;
        assert!(v.apply_fix_read(v.link_serial, serial, 0, key, Ok((Ok(ci_at(HEAD)), Some(report()))), cx));
        v.fix_action(0, FixAction::Toggle(UNIT.into()), cx);
        v.fix_action(0, FixAction::Toggle("check:run:15368:e2e#11".into()), cx);
        let lines = v.fix_view_lines(0, true, cx);
        assert_eq!(primaries(&lines)[0].action, Some(FixAction::Prepare));
        v.fix_action(0, FixAction::Prepare, cx);
    });
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
}

fn fiche_rouverte(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let first = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    first.send((Err("502".into()), None)).unwrap();
    cx.run_until_parked();
    autre_selection(cx, &app, window, &view, true);
    let second = feed(cx);
    let next = view.update(cx, |v, cx| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        let next = fix.proposal.clone().unwrap();
        assert_ne!(id, next);
        assert_eq!(fix.editor.as_ref().unwrap().0, next);
        assert_eq!(primaries(&v.fix_view_lines(0, true, cx))[0].action, Some(FixAction::Validate));
        v.fix_action(0, FixAction::Validate, cx);
        next
    });
    second.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    cx.run_until_parked();
    let corrections = cx.update(PrCorrections::global);
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&next).unwrap();
        assert_eq!(r.sends, 1);
        assert!(r.proposal.items.iter().any(|i| i.title == "e2e"));
        assert!(!r.proposal.items.iter().any(|i| i.id == OPEN));
        assert_eq!(c.notice(SECOND), None);
    });
}

fn motif_remplace(cx: &mut gpui_kit::TestAppContext, language: Language) {
    use inser_agents::compose::drafts::{Draft, DraftsStore, NEW_DRAFT};
    let (_, window, view, id) = prepared_tab(cx, language, true);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| {
        d.load(cx);
        d.set_draft(NEW_DRAFT, Draft::text("à garder"), cx);
    });
    let corrections = cx.update(PrCorrections::global);
    let first = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    first.send((Err("502".into()), None)).unwrap();
    cx.run_until_parked();
    assert!(corrections.read_with(cx, |c, _| c.notice(SECOND).unwrap().contains("502")));
    corrections.update(cx, |c, cx| c.dismiss_notice(SECOND, cx));
    let second = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    second.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    cx.run_until_parked();
    let expected = tr("This draft already has text", "Ce brouillon contient déjà un texte");
    corrections.read_with(cx, |c, _| {
        let notice = c.notice(SECOND).unwrap();
        assert!(notice.contains(expected), "{notice}");
        assert!(matches!(&c.ledger.record(&id).unwrap().stage, Stage::Refused { why } if why.starts_with(expected)));
    });
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), "à garder");
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Discard, cx));
    assert_eq!(corrections.read_with(cx, |c, _| c.notice(SECOND)), None);
}

fn ci_seule(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let response = feed(cx);
    let id = view.update(cx, |v, cx| {
        for action in [FixAction::Back, FixAction::Toggle(OPEN.into()), FixAction::Prepare, FixAction::Validate] {
            v.fix_action(0, action, cx);
        }
        v.card.as_ref().unwrap().link.correction.proposal.clone().unwrap()
    });
    let mut later = report();
    later.head_moved = Some(NEXT.into());
    response.send((Ok(ci_at(HEAD)), Some(later))).unwrap();
    cx.run_until_parked();
    let corrections = cx.update(PrCorrections::global);
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).unwrap();
        assert_eq!(r.proposal.items.len(), 1);
        assert_eq!(r.proposal.items[0].kind, QuoteKind::Check);
        let why = Blocked::HeadChanged { from: HEAD.into(), to: NEXT.into() }.text();
        assert_eq!(r.stage, Stage::Refused { why: why.clone() });
        assert!(c.notice(SECOND).unwrap().ends_with(&why));
        assert_eq!(r.sends, 0);
    });
    assert!(app.mock.calls_to("harness_send").is_empty());
    assert_eq!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.moved.clone()), Some((HEAD.into(), Some(NEXT.into()))));
}

fn retour_au_texte(cx: &mut gpui_kit::TestAppContext, language: Language, retrait: bool) {
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let edit = |cx: &mut gpui_kit::TestAppContext, text: &'static str| {
        let input = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.editor.as_ref().unwrap().1.clone());
        cx.update_window(window, |_, w, cx| input.update(cx, |s, cx| {
            s.set_value(text, w, cx);
            cx.emit(InputEvent::Change);
        })).unwrap();
        cx.run_until_parked();
    };
    edit(cx, "A · garder ma consigne");
    let first = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    first.send((Err("502".into()), None)).unwrap();
    cx.run_until_parked();
    if retrait {
        view.update(cx, |v, cx| {
            let e2e = "check:run:15368:e2e#11";
            for action in [
                FixAction::Back, FixAction::Toggle(OPEN.into()), FixAction::Toggle(e2e.into()),
                FixAction::ToggleLog(e2e.into()), FixAction::Prepare,
            ] {
                v.fix_action(0, action, cx);
            }
        });
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    } else {
        autre_selection(cx, &app, window, &view, true);
    }
    edit(cx, "B · consigne distincte");
    view.update(cx, |v, cx| {
        for action in [FixAction::Back, FixAction::Toggle("check:run:15368:e2e#11".into()), FixAction::Toggle(OPEN.into()), FixAction::Prepare] {
            v.fix_action(0, action, cx);
        }
    });
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    let response = feed(cx);
    let outgoing = view.update(cx, |v, cx| {
        let (shown, input, _) = v.card.as_ref().unwrap().link.correction.editor.as_ref().unwrap();
        assert_eq!(shown, &id);
        assert_eq!(input.read(cx).value().to_string(), "A · garder ma consigne");
        let p = &PrCorrections::global(cx).read(cx).ledger.record(&id).unwrap().proposal;
        assert_eq!(p.intent(), "A · garder ma consigne");
        let outgoing = p.outgoing();
        v.fix_action(0, FixAction::Validate, cx);
        outgoing
    });
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["consigne"], outgoing);
    view.update(cx, |v, cx| {
        let suivi = v.fix_record(0, cx).expect("la fiche suit la dernière demande confirmée");
        assert_eq!(suivi.proposal.id, id);
        assert_eq!(suivi.sends, 1);
    });
}

fn avis_concurrents(cx: &mut gpui_kit::TestAppContext, language: Language, success: bool, dismissed: bool) {
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let first = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    autre_selection(cx, &app, window, &view, false);
    let second = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    second.send((Err("B 502".into()), None)).unwrap();
    cx.run_until_parked();
    let corrections = cx.update(PrCorrections::global);
    let notice = corrections.read_with(cx, |c, _| c.notice(SECOND).unwrap());
    assert!(notice.contains("B 502"));
    if dismissed {
        corrections.update(cx, |c, cx| c.dismiss_notice(SECOND, cx));
    }
    first.send(if success { (Ok(ci_at(HEAD)), Some(report())) } else { (Err("A 503".into()), None) }).unwrap();
    app.settle(cx);
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).unwrap();
        assert_eq!(r.sends, u32::from(success));
        if !success {
            assert!(matches!(&r.stage, Stage::Refused { why } if why.contains("A 503")));
        }
        assert_eq!(c.notice(SECOND), (!dismissed).then_some(notice));
    });
    assert_eq!(app.mock.calls_to("harness_send").len(), usize::from(success));
}

fn liaison_meme_date(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, id) = prepared_tab(cx, language, false);
    let response = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    app.store.update(cx, |s, cx| {
        let old = s.pr_links(SECOND, cx).unwrap();
        s.unlink_pr(SECOND, &pr(), cx).unwrap();
        s.choose_pr(SECOND, &snapshot(), LinkOrigin::Manual, cx).unwrap();
        // Simule deux choix dans la même milliseconde sans dépendre de l’horloge du banc.
        let key = format!("inser.agents.prLinks.{}.{SECOND}", s.draft_profile());
        inser_agents::persist::storage(cx).set_json(&key, &old).unwrap();
    });
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let corrections = cx.update(PrCorrections::global);
    corrections.read_with(cx, |c, _| {
        assert_eq!(c.ledger.record(&id).unwrap().stage, Stage::Refused { why: Blocked::ScopeChanged.text() });
        assert!(c.notice(SECOND).is_some());
    });
    assert!(app.mock.calls_to("harness_send").is_empty());
}

macro_rules! cas_cor_a03 {
    ($module:ident, $lang:expr) => {
        mod $module {
            use super::*;

            macro_rules! provenance {
                ($name:ident, $run:expr) => {
                    #[gpui_kit::test]
                    fn $name(cx: &mut gpui_kit::TestAppContext) {
                        with_language($lang, || ($run)(cx, $lang));
                    }
                };
            }

            provenance!(port_crs_correction_retenue_volet_bas, correction_retenue_volet_bas);
            provenance!(crs_a01_worktree, depuis_un_worktree);
            provenance!(crs_a07_liaison, |cx, l| cible_en_file(cx, l, CibleFile::Liaison));
            provenance!(crs_a07_forge, |cx, l| cible_en_file(cx, l, CibleFile::Forge));
            provenance!(crs_a07_compte, |cx, l| cible_en_file(cx, l, CibleFile::Compte));
            provenance!(crs_a07_moteur, |cx, l| cible_en_file(cx, l, CibleFile::Moteur));
            provenance!(crs_a07_meme_tete_selection_x_y_x, selection_x_y_x);
            provenance!(crs_a07_revision, |cx, l| depart_en_file(cx, l, false));
            provenance!(crs_a07_aller_retour, |cx, l| depart_en_file(cx, l, true));
            provenance!(crs_a06_effet_fenetre, |cx, l| changement_fenetre(cx, l, false));
            provenance!(crs_a06_effet_fenetre_compte, |cx, l| changement_fenetre(cx, l, true));
            provenance!(crs_a06_effet_moteur, |cx, l| destinataire(cx, l, Changement::Moteur));
            provenance!(crs_a06_effet_compte, |cx, l| destinataire(cx, l, Changement::Compte));
            provenance!(crs_a06_effet_implicite, |cx, l| destinataire(cx, l, Changement::Implicite));
            provenance!(crs_a06_effet_placement, |cx, l| destinataire(cx, l, Changement::Placement));
            provenance!(crs_a06_effet_workers, |cx, l| destinataire(cx, l, Changement::Workers));
            provenance!(crs_a06_effet_mode, |cx, l| destinataire(cx, l, Changement::Mode));
            provenance!(crs_a06_effet_masque, |cx, l| depart_retarde(cx, l, Attente::Masquee));
            provenance!(crs_a06_effet_relais, |cx, l| depart_retarde(cx, l, Attente::Relais));
            provenance!(crs_a06_sonde_retour, |cx, l| sonde_dossier(cx, l, Sonde::Retour));
            provenance!(crs_a06_sonde_remplacee, |cx, l| sonde_dossier(cx, l, Sonde::Remplacee));
            provenance!(crs_a06_reliaison, |cx, l| reprendre(cx, l, Reprise::Lien));
            provenance!(crs_a06_reconnexion, |cx, l| reprendre(cx, l, Reprise::Epoque));
            provenance!(crs_a06_piece, |cx, l| reprendre(cx, l, Reprise::Piece));
            provenance!(crs_a06_dossier, |cx, l| reprendre(cx, l, Reprise::Dossier));
            provenance!(crs_a06_profil, |cx, l| reprendre(cx, l, Reprise::Profil));
            provenance!(crs_a06_sauvegarde, |cx, l| reprendre(cx, l, Reprise::Sauvegarde));
            provenance!(crs_a06_retouche, |cx, l| reprendre(cx, l, Reprise::Retouche));

            provenance!(crs_a05_pile_active, |cx, l| pile(cx, l, Pile::Active, false));
            provenance!(crs_a05_pile_liste, |cx, l| pile(cx, l, Pile::Liste, true));
            provenance!(crs_a05_pile_attente, |cx, l| pile(cx, l, Pile::Attente, false));
            provenance!(crs_a05_pile_ancienne, |cx, l| pile(cx, l, Pile::Ancienne, false));
            provenance!(crs_a05_pile_ci, |cx, l| pile(cx, l, Pile::Ci, false));
            provenance!(crs_a05_pile_compte, |cx, l| pile(cx, l, Pile::Compte, true));
            provenance!(crs_a05_pile_autre, |cx, l| pile(cx, l, Pile::Autre, false));
            provenance!(crs_a05_pile_apercu_pile_compte, |cx, l| pile(cx, l, Pile::Apercu, false));
            provenance!(crs_a05_pile_apercu, |cx, l| pile(cx, l, Pile::Tete, false));
            provenance!(crs_a08_apercu_nouvelle, |cx, l| pile(cx, l, Pile::Tete, true));
            provenance!(crs_a08_apercu_compte, |cx, l| pile(cx, l, Pile::Identite, false));
            provenance!(crs_a08_apercu_relecture, |cx, l| pile(cx, l, Pile::Legere, false));
            provenance!(crs_a08_apercu_stable, |cx, l| pile(cx, l, Pile::Stable, false));
            provenance!(crs_a05_colonne_fil, |cx, l| colonne(cx, l, false, false));
            provenance!(crs_a05_colonne_nouvelle, |cx, l| colonne(cx, l, true, false));
            provenance!(crs_a05_colonne_signal, |cx, l| colonne(cx, l, false, true));
            provenance!(crs_a05_reprise_fil, |cx, l| lecture_entrelacee(cx, l, false, true, Page::Partielle));
            provenance!(crs_a05_reprise_nouvelle, |cx, l| lecture_entrelacee(cx, l, true, true, Page::Partielle));
            provenance!(crs_a05_partielle_fil, |cx, l| graphql(cx, l, Page::Partielle, false));
            provenance!(crs_a05_partielle_nouvelle, |cx, l| graphql(cx, l, Page::Partielle, true));
            provenance!(crs_a05_abandon, |cx, l| choix_reporte(cx, l, Choix::Abandon));
            provenance!(crs_a05_journal, |cx, l| choix_reporte(cx, l, Choix::Journal));
            provenance!(crs_a05_homonyme, |cx, l| choix_reporte(cx, l, Choix::Homonyme));
            provenance!(crs_a04_report_retrait, |cx, l| report_incomplet(cx, l, true));
            provenance!(crs_a04_report_reprise, |cx, l| report_incomplet(cx, l, false));
            provenance!(crs_a04_ci_interrompue, ci_interrompue);
            provenance!(crs_a04_message, demande_incomplete);
            provenance!(crs_a04_clic, clic_ancienne_lecture);
            provenance!(crs_a04_epoque, lecture_autre_epoque);
            provenance!(crs_a04_fil, |cx, l| lecture_entrelacee(cx, l, false, true, Page::Masque));
            provenance!(crs_a04_nouvelle, |cx, l| lecture_entrelacee(cx, l, true, true, Page::Masque));
            provenance!(crs_a04_relire, |cx, l| lecture_entrelacee(cx, l, false, false, Page::Masque));
            provenance!(crs_a04_valider, |cx, l| lecture_entrelacee(cx, l, true, false, Page::Masque));
            provenance!(crs_a04_titre, |cx, l| report_apres_refus(cx, l, true));
            provenance!(crs_a04_incomplet, |cx, l| report_apres_refus(cx, l, false));
            provenance!(crs_a04_ci, ci_aller_retour);
            provenance!(crs_a04_retrait, |cx, l| retrait_apres_refus(cx, l, true));
            provenance!(crs_a04_absence, |cx, l| retrait_apres_refus(cx, l, false));
            provenance!(crs_a04_masque, |cx, l| graphql(cx, l, Page::Masque, false));
            provenance!(crs_a04_masque_nouveau, |cx, l| graphql(cx, l, Page::Masque, true));
            provenance!(crs_a03_discussions_sans_rejeu, discussions_sans_rejeu);
            provenance!(crs_a03_report, report_contradictoire);
            provenance!(crs_a03_ci_sans_rejeu, ci_sans_rejeu);
            provenance!(crs_a03_aller_retour, |cx, l| aller_retour(cx, l, false));
            provenance!(crs_a03_disque_plein, |cx, l| aller_retour(cx, l, true));
            provenance!(crs_a03_identite, |cx, l| incident(cx, l, Incident::Identite));
            provenance!(crs_a03_dernier_credit, |cx, l| incident(cx, l, Incident::DernierCredit));
            provenance!(crs_a03_selection, selection_contradictoire);
            provenance!(crs_a03_recu, |cx, l| recu(cx, l, true));
            provenance!(crs_a03_recu_explicite, |cx, l| recu(cx, l, false));
            provenance!(crs_a02_numero, |cx, l| tab_closed_during_check(cx, l, Ending::EnteredNumber));
            provenance!(crs_a02_deux_pr, |cx, l| incident(cx, l, Incident::DeuxPr));
            provenance!(crs_a02_compte_fiche, |cx, l| incident(cx, l, Incident::CompteFiche));
            provenance!(crs_a02_compte, |cx, l| incident(cx, l, Incident::Compte));
            provenance!(crs_a02_explicite, |cx, l| incident(cx, l, Incident::Explicite));
            provenance!(crs_a02_quota, |cx, l| incident(cx, l, Incident::Quota));
            provenance!(crs_a02_suggestion, |cx, l| incident(cx, l, Incident::Suggestion));
            provenance!(crs_a02_sonde, |cx, l| sonde_dossier(cx, l, Sonde::Simple));
            provenance!(crs_a02_echec_sonde, |cx, l| sonde_dossier(cx, l, Sonde::Echec));
            provenance!(crs_a01_quota, |cx, l| graphql(cx, l, Page::Quota, false));
            provenance!(crs_a01_abonne, abonne);
            provenance!(crs_a01_actualisations, actualisations);
            provenance!(crs_a01_explicite, explicite);
            provenance!(crs_a01_graphql, |cx, l| graphql(cx, l, Page::Premiere, false));
            provenance!(crs_a01_page_deux, |cx, l| graphql(cx, l, Page::Seconde, true));
            provenance!(crs_a01_coupure, |cx, l| graphql(cx, l, Page::Echec, false));
            provenance!(crs_a01_compte, |cx, l| graphql(cx, l, Page::Compte, false));
            provenance!(crs_a01_depot, |cx, l| graphql(cx, l, Page::Depot, false));
            provenance!(crs_a01_numero, |cx, l| graphql(cx, l, Page::Numero, false));
            provenance!(crs_a01_stable, |cx, l| graphql(cx, l, Page::Stable, true));
            provenance!(crs_a01_pq, |cx, l| suggestion(cx, l, &[13]));
            provenance!(crs_a01_pqp, |cx, l| suggestion(cx, l, &[13, 12]));
            provenance!(crs_a01_pp, |cx, l| suggestion(cx, l, &[12]));
            provenance!(crs_a01_dossier, autre_dossier);
            provenance!(crs_a01_discussions_en_vol, |cx, l| pendant(cx, l, false));
            provenance!(crs_a01_ci_en_vol, |cx, l| pendant(cx, l, true));
            provenance!(crs_a01_preparee, avant_validation);
            provenance!(crs_a01_independant, independant);
            provenance!(crs_a01_dernier_controle, dernier_controle);

            #[gpui_kit::test]
            fn autre_texte(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    let (app, _, view, id) = prepared_tab(cx, $lang, false);
                    let corrections = cx.update(PrCorrections::global);
                    corrections.update(cx, |c, _| assert!(c.ledger.edit_intent(&id, "texte d’une autre fiche")));
                    let _response = feed(cx);
                    view.update(cx, |v, cx| {
                        v.fix_action(0, FixAction::Validate, cx);
                        let fix = &v.card.as_ref().unwrap().link.correction;
                        assert!(fix.attempt.is_none() && fix.message.is_some());
                    });
                    assert!(!corrections.read_with(cx, |c, _| c.checking(&id)));
                    assert!(app.mock.calls_to("harness_send").is_empty());
                });
            }

            #[gpui_kit::test]
            fn revision(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || ci_seule(cx, $lang));
            }

            #[gpui_kit::test]
            fn brouillon(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || retour_au_texte(cx, $lang, false));
            }

            #[gpui_kit::test]
            fn crv_a01_retour_apres_retrait(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || retour_au_texte(cx, $lang, true));
            }

            #[gpui_kit::test]
            fn crv_a07_session_remplacee(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    let (app, _view, _, _) = prerempli(cx, $lang);
                    app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().instance = "autre".into());
                    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    assert!(app.mock.calls_to("harness_start").is_empty());
                });
            }

            #[gpui_kit::test]
            fn crv_a07_compte_pendant_relecture(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    let (app, _view, _, kept) = prerempli(cx, $lang);
                    app.store.update(cx, |s, _| compte(s, true));
                    let late = envoyer(&app, cx);
                    app.store.update(cx, |s, _| compte(s, false));
                    late.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    assert!(app.mock.calls_to("harness_start").is_empty());
                    assert_eq!(cx.update(DraftsStore::global).read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
                    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    assert_eq!(app.mock.calls_to("harness_start").len(), 1);
                });
            }

            #[gpui_kit::test]
            fn crv_a07_intermediaire(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Intermediaire));
            }

            #[gpui_kit::test]
            fn crv_a07_fusion(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Fusion));
            }

            #[gpui_kit::test]
            fn crv_a07_compte(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Compte));
            }

            #[gpui_kit::test]
            fn crv_a07_workers(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Workers));
            }

            #[gpui_kit::test]
            fn crv_a07_refus_apres_journal(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Journal));
            }

            #[gpui_kit::test]
            fn crv_a07_sans_accord(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    use inser_agents::store::{DraftSlot, NewTask};
                    let (app, _view, _, kept) = prerempli(cx, $lang);
                    app.store.update(cx, |s, cx| {
                        let task = NewTask {
                            repo: s.draft_repo.clone(), engine: "codex".into(), consigne: kept.text,
                            ..Default::default()
                        };
                        s.begin_draft_start(task, DraftSlot::Primary, None, cx).1.detach();
                    });
                    app.settle(cx);
                    assert!(app.mock.calls_to("harness_start").is_empty());
                });
            }

            #[gpui_kit::test]
            fn crv_a07_erreur_apres_effet(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Erreur));
            }

            #[gpui_kit::test]
            fn crv_a07_accuse(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Accuse));
            }

            #[gpui_kit::test]
            fn crv_a07_recuperation(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Recuperation));
            }

            #[gpui_kit::test]
            fn crv_a07_contradictoire(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Contradictoire));
            }

            #[gpui_kit::test]
            fn crv_a07_delie(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || liaison_perdue(cx, $lang, false));
            }

            #[gpui_kit::test]
            fn crv_a07_relie(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || liaison_perdue(cx, $lang, true));
            }

            #[gpui_kit::test]
            fn crv_a07_comparaison(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || comparer(cx, $lang));
            }

            #[gpui_kit::test]
            fn crv_a07_direct(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || lecture_directe(cx, $lang));
            }

            #[gpui_kit::test]
            fn crv_a06_projet_source(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    let (app, _view, _, kept) = prerempli(cx, $lang);
                    app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().repo = "/autre".into());
                    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    assert!(app.mock.calls_to("harness_start").is_empty());
                    let drafts = cx.update(DraftsStore::global);
                    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
                });
            }

            #[gpui_kit::test]
            fn crv_a06_ci_ancienne_epoque(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || ci_partagee(cx, $lang, SuiviCi::Ancien));
            }

            #[gpui_kit::test]
            fn crv_a06_piece_breve(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || geste_interrompu(cx, $lang, true));
            }

            #[gpui_kit::test]
            fn crv_a06_second_geste(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || geste_interrompu(cx, $lang, false));
            }

            #[gpui_kit::test]
            fn crv_a06_service(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Service));
            }

            #[gpui_kit::test]
            fn crv_a06_illisible(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Illisible));
            }

            #[gpui_kit::test]
            fn crv_a06_moteur(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Moteur));
            }

            #[gpui_kit::test]
            fn crv_a06_profil(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Profil));
            }

            #[gpui_kit::test]
            fn crv_a06_restitution(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Recuperer));
            }

            #[gpui_kit::test]
            fn crv_a06_avant_reconnexion(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::AvantReconnexion));
            }

            #[gpui_kit::test]
            fn crv_a05_lecture_apres_refus(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || lecture_apres_refus(cx, $lang, false));
            }

            #[gpui_kit::test]
            fn crv_a05_abandon_apres_refus(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || lecture_apres_refus(cx, $lang, true));
            }

            #[gpui_kit::test]
            fn crv_a05_abonne_tardif(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || ci_partagee(cx, $lang, SuiviCi::Tardif));
            }

            #[gpui_kit::test]
            fn crv_a05_arret_explicite(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || ci_partagee(cx, $lang, SuiviCi::Arrete));
            }

            #[gpui_kit::test]
            fn crv_a05_piece(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || interruption_piece(cx, $lang));
            }

            #[gpui_kit::test]
            fn crv_a05_depart_dossier(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::Dossier));
            }

            #[gpui_kit::test]
            fn crv_a05_depart_coupureavant(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::CoupureAvant));
            }

            #[gpui_kit::test]
            fn crv_a05_depart_perteapres(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::PerteApres));
            }

            #[gpui_kit::test]
            fn crv_a05_depart_succesapres(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::SuccesApres));
            }

            #[gpui_kit::test]
            fn crv_a05_depart_refusapres(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::RefusApres));
            }

            #[gpui_kit::test]
            fn crv_a05_depart_autrebrouillon(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_retarde(cx, $lang, Attente::AutreBrouillon));
            }

            #[gpui_kit::test]
            fn crv_a04_ci_avant_discussions(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || source_en_avance(cx, $lang, true, false));
            }

            #[gpui_kit::test]
            fn crv_a04_discussions_avant_ci(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || source_en_avance(cx, $lang, false, false));
            }

            #[gpui_kit::test]
            fn crv_a04_refus_avant_preremplissage(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || source_en_avance(cx, $lang, true, true));
            }

            #[gpui_kit::test]
            fn crv_a04_deux_confirmations_stockage_illisible(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || deux_confirmations(cx, $lang));
            }

            #[gpui_kit::test]
            fn crv_a04_nouvelle_session(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_prerempli(cx, $lang, Lecture::Suivi));
            }

            #[gpui_kit::test]
            fn crv_a04_fiche_sur_b(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_prerempli(cx, $lang, Lecture::Ci));
            }

            #[gpui_kit::test]
            fn crv_a04_fiche_sur_b_discussions(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || depart_prerempli(cx, $lang, Lecture::Discussions));
            }

            #[gpui_kit::test]
            fn crv_a03_ancienne_tentative(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    let (app, _, view, id) = prepared_tab(cx, $lang, false);
                    let old = feed(cx);
                    let reopened = feed(cx);
                    let fresh = feed(cx);
                    let current = feed(cx);
                    view.update(cx, |v, cx| {
                        for action in [FixAction::Validate, FixAction::Close, FixAction::Open, FixAction::Discard] {
                            v.fix_action(0, action, cx);
                        }
                    });
                    bloquee(cx, &view);
                    action_visible(cx, &view, FixAction::Reread);
                    fresh.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    action_visible(cx, &view, FixAction::Prepare);
                    action_visible(cx, &view, FixAction::Validate);
                    let outgoing = view.update(cx, |v, cx| {
                        let r = v.fix_record(0, cx).unwrap();
                        assert_eq!(r.proposal.id, id);
                        r.proposal.outgoing()
                    });
                    reopened.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
                    old.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
                    cx.run_until_parked();
                    assert!(app.mock.calls_to("harness_send").is_empty());
                    current.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    let calls = app.mock.calls_to("harness_send");
                    assert_eq!(calls.len(), 1);
                    assert_eq!(calls[0]["taskId"], SECOND);
                    assert_eq!(calls[0]["consigne"], outgoing);
                });
            }

            #[gpui_kit::test]
            fn crv_a03_confirmations_concurrentes(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    let (app, window, view, id) = prepared_tab(cx, $lang, false);
                    let first = feed(cx);
                    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
                    autre_selection(cx, &app, window, &view, false);
                    let second = feed(cx);
                    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
                    second.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
                    cx.run_until_parked();
                    first.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    let corrections = cx.update(PrCorrections::global);
                    corrections.read_with(cx, |c, _| {
                        assert!(matches!(c.ledger.record(&id).unwrap().stage, Stage::Refused { .. }));
                        assert!(c.notice(SECOND).unwrap().contains(&NEXT[..7]));
                    });
                    assert!(app.mock.calls_to("harness_send").is_empty());
                });
            }

            #[gpui_kit::test]
            fn crv_a03_liaison_saisie(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || tab_closed_during_check(cx, $lang, Ending::Entered));
            }

            #[gpui_kit::test]
            fn crv_a03_autre_projet_et_compte(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || {
                    let (app, _, view, _) = prepared_tab(cx, $lang, false);
                    let project = app.store.update(cx, |s, _| {
                        std::mem::replace(&mut s.tasks.get_mut(SECOND).unwrap().repo, "/autre/projet".into())
                    });
                    let old = actualiser(cx, &view, false);
                    app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().repo = project);
                    let check = feed(cx);
                    let read = feed(cx);
                    let expected = view.update(cx, |v, cx| {
                        v.fix_action(0, FixAction::Validate, cx);
                        v.fix_action(0, FixAction::Close, cx);
                        v.fix_action(0, FixAction::Open, cx);
                        v.fix_record(0, cx).unwrap().proposal.outgoing()
                    });
                    let mut foreign = report();
                    foreign.key.account = "autre".into();
                    foreign.head_moved = Some(NEXT.into());
                    read.send((Ok(ci_at(HEAD)), Some(foreign))).unwrap();
                    old.send(NEXT).unwrap();
                    cx.run_until_parked();
                    check.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
                    app.settle(cx);
                    let calls = app.mock.calls_to("harness_send");
                    assert_eq!(calls.len(), 1);
                    assert_eq!(calls[0]["taskId"], SECOND);
                    assert_eq!(calls[0]["consigne"], expected);
                });
            }

            #[gpui_kit::test]
            fn crv_a03_derniere_fiche(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || tab_closed_during_check(cx, $lang, Ending::CiLast));
            }

            #[gpui_kit::test]
            fn crv_a03_garder_liaison(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || tab_closed_during_check(cx, $lang, Ending::CiKept));
            }

            #[gpui_kit::test]
            fn crv_a03_rouverture(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || tab_closed_during_check(cx, $lang, Ending::Reopened));
            }

            #[gpui_kit::test]
            fn crv_a03_liaison_illisible(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || tab_closed_during_check(cx, $lang, Ending::LinkUnreadable));
            }

            #[gpui_kit::test]
            fn crv_a02_autre_liaison(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || lecture_depassee(cx, $lang, false));
            }

            #[gpui_kit::test]
            fn crv_a02_reconnexion(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || lecture_depassee(cx, $lang, true));
            }

            #[gpui_kit::test]
            fn crv_a02_cache(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || reprise_cache(cx, $lang));
            }

            #[gpui_kit::test]
            fn crv_a02_ci_sans_deplacement(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::CiSame);
            }

            #[gpui_kit::test]
            fn crv_a02_ci_partagee(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::CiShared);
            }

            #[gpui_kit::test]
            fn crv_a02_ci(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::CiMoved);
            }

            #[gpui_kit::test]
            fn crv_a02_fermeture_sans_deplacement(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::DelayedSame);
            }

            #[gpui_kit::test]
            fn crv_a02_fermeture(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Delayed);
            }

            #[gpui_kit::test]
            fn crv_a01_actualisation(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Refreshed);
            }

            #[gpui_kit::test]
            fn crv_a01_revision_revenue(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Returned);
            }

            #[gpui_kit::test]
            fn crv_a01_sauvegarde_refusee(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::SaveFailed);
            }

            #[gpui_kit::test]
            fn crv_a01_revision_inchangee(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Unchanged);
            }

            #[gpui_kit::test]
            fn crv_a01_avis(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || reprise_refus(cx, $lang));
            }

            #[gpui_kit::test]
            fn crv_a01_compte(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || ci_sans_compte_final(cx, $lang));
            }

            #[gpui_kit::test]
            fn succes_tardif(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || avis_concurrents(cx, $lang, true, false));
            }

            #[gpui_kit::test]
            fn refus_tardif(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || avis_concurrents(cx, $lang, false, false));
            }

            #[gpui_kit::test]
            fn masque(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || avis_concurrents(cx, $lang, false, true));
            }

            #[gpui_kit::test]
            fn liaison(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || liaison_meme_date(cx, $lang));
            }
        }
    };
}

cas_cor_a03!(cor_a03_fr, Language::French);
cas_cor_a03!(cor_a03_en, Language::English);

macro_rules! cas_correction {
    ($module:ident, $lang:expr) => {
        mod $module {
            use super::*;

            #[gpui_kit::test]
            fn tentative(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || tentative_remplacee(cx, $lang));
            }

            #[gpui_kit::test]
            fn fiche(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || fiche_rouverte(cx, $lang));
            }

            #[gpui_kit::test]
            fn motif(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || motif_remplace(cx, $lang));
            }

            #[gpui_kit::test]
            fn reliee(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Relinked);
            }

            #[gpui_kit::test]
            fn autre_session(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Switched);
            }

            #[gpui_kit::test]
            fn archivee(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Archived);
            }

            #[gpui_kit::test]
            fn suppression(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Deleting);
            }

            #[gpui_kit::test]
            fn disparue(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Missing);
            }

            #[gpui_kit::test]
            fn relecture(cx: &mut gpui_kit::TestAppContext) {
                with_language($lang, || relecture_partielle(cx, $lang));
            }

            #[gpui_kit::test]
            fn discussion(cx: &mut gpui_kit::TestAppContext) {
                tab_closed_during_check(cx, $lang, Ending::Partial);
            }
        }
    };
}

cas_correction!(cor_a02_fr, Language::French);
cas_correction!(cor_a02_en, Language::English);

fn reprise_refus(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let first = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    first.send((Err("502".into()), None)).unwrap();
    app.settle(cx);
    let corrections = cx.update(PrCorrections::global);
    let notice = corrections.read_with(cx, |c, _| c.notice(SECOND).unwrap());
    assert!(notice.contains("502"));
    view.update(cx, |v, cx| {
        for action in [FixAction::Back, FixAction::Toggle(OPEN.into()), FixAction::Toggle(OPEN.into()), FixAction::Prepare] {
            v.fix_action(0, action, cx);
        }
        assert_eq!(v.card.as_ref().unwrap().link.correction.proposal.as_ref(), Some(&id));
    });
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.update_window(window, |_, w, _| {
        assert_eq!(w.try_find("correction-notice").and_then(|n| n.label().map(str::to_owned)), Some(notice.clone()));
    }).unwrap();
    assert_eq!(corrections.read_with(cx, |c, _| c.notice(SECOND)), Some(notice));
    assert!(app.mock.calls_to("harness_send").is_empty());
    let retry = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    assert_eq!(corrections.read_with(cx, |c, _| c.notice(SECOND)), None);
    retry.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["taskId"], SECOND);
    assert!(calls[0]["consigne"].as_str().unwrap().contains(&id));
}

// Le vrai lecteur constate la nouvelle révision, puis perd la lecture du compte.
#[derive(Default)]
struct CompteCoupe(std::sync::atomic::AtomicBool);

impl inser_core::session_panel::pr_link::ForgeRunner for CompteCoupe {
    fn exec<'a, 'b, 'c>(
        &'a self,
        request: &'b inser_core::backend::ExecRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        Box::pin(async move {
            use serde_json::json;
            let response = match request.args.last().unwrap().as_str() {
                "user" if !self.0.swap(true, std::sync::atomic::Ordering::SeqCst) => json!({"login": "synth-user"}),
                "user" => return Offline.exec(request).await,
                "repos/kev/app/pulls/12" => json!({
                    "number": 12, "head": {"sha": NEXT},
                    "base": {"ref": "main", "repo": {"name": "app", "owner": {"login": "kev"}}}
                }),
                _ => json!([]),
            };
            Ok(inser_core::backend::ExecOutput {
                stdout: response.to_string().into_bytes(), stderr: vec![], code: Some(0), timed_out: false, cancelled: false,
            })
        })
    }
}

fn ci_sans_compte_final(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let response = feed(cx);
    let id = view.update(cx, |v, cx| {
        for action in [FixAction::Back, FixAction::Toggle(OPEN.into()), FixAction::Prepare, FixAction::Validate] {
            v.fix_action(0, action, cx);
        }
        v.card.as_ref().unwrap().link.correction.proposal.clone().unwrap()
    });
    let later = smol::block_on(read_discussions(
        &CompteCoupe::default(), &ForgeTools::default(), &DiscussionRequest::new(report().key, None), 2_000,
    ));
    assert!(later.merge.is_err() && later.head_moved.is_none() && later.head_moved_unverified);
    response.send((Ok(ci_at(HEAD)), Some(later))).unwrap();
    app.settle(cx);
    let corrections = cx.update(PrCorrections::global);
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).unwrap();
        assert_eq!(r.proposal.items.len(), 1);
        assert_eq!(r.proposal.items[0].kind, QuoteKind::Check);
        let Stage::Refused { why } = &r.stage else { panic!("{:?}", r.stage) };
        assert!(why.contains(tr("pull request changed", "pull request a changé")), "{why}");
        assert!(!why.contains(&NEXT[..7]) && !why.contains("offline"));
        assert!(c.notice(SECOND).unwrap().ends_with(why));
        assert_eq!(r.sends, 0);
    });
    assert!(app.mock.calls_to("harness_send").is_empty());
    view.update(cx, |v, cx| {
        assert_eq!(v.card.as_ref().unwrap().link.correction.moved, Some((HEAD.into(), None)));
        let lines = v.fix_view_lines(0, true, cx);
        assert!(lines.iter().any(|l| l.action == Some(FixAction::Refresh)));
        assert!(lines.iter().all(|l| !l.label.contains(&NEXT[..7]) && l.action != Some(FixAction::Validate)));
    });
}

/// Seule la réponse REST de la PR attend. La fiche construit elle-même le rapport.
struct LecturePr(std::sync::Mutex<Option<futures::channel::oneshot::Receiver<&'static str>>>);

impl inser_core::session_panel::pr_link::ForgeRunner for LecturePr {
    fn exec<'a, 'b, 'c>(
        &'a self,
        request: &'b inser_core::backend::ExecRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        Box::pin(async move {
            use serde_json::json;
            let response = match request.args.last().unwrap().as_str() {
                "user" => json!({"login": "synth-user"}),
                "-v" => {
                    return Ok(inser_core::backend::ExecOutput {
                        stdout: b"origin https://github.com/kev/app.git (fetch)\nautre https://github.com/kev/autre.git (fetch)".to_vec(),
                        stderr: vec![], code: Some(0), timed_out: false, cancelled: false,
                    });
                }
                "repos/kev/autre/pulls/12" => futures::future::pending().await,
                "repos/kev/app/pulls/12" => {
                    let gate = self.0.lock().unwrap().take().unwrap();
                    let head = gate.await.unwrap();
                    json!({
                        "number": 12, "state": "open", "html_url": pr().url(),
                        "head": {"ref": "inser/task-c", "sha": head},
                        "base": {"ref": "main", "repo": {"name": "app", "owner": {"login": "kev"}}}
                    })
                }
                _ => panic!("lecture inattendue : {:?}", request.args),
            };
            Ok(inser_core::backend::ExecOutput {
                stdout: response.to_string().into_bytes(), stderr: vec![], code: Some(0), timed_out: false, cancelled: false,
            })
        })
    }
}

fn actualiser(cx: &mut gpui_kit::TestAppContext, view: &Entity<SessionPanelView>, correction: bool)
    -> futures::channel::oneshot::Sender<&'static str>
{
    use super::super::pr_link::TestForge;
    let (tx, rx) = futures::channel::oneshot::channel();
    let forge = std::sync::Arc::new(LecturePr(std::sync::Mutex::new(Some(rx))));
    cx.update(|cx| cx.set_global(TestForge(forge.clone())));
    view.update(cx, |v, cx| {
        if correction {
            v.fix_action(0, FixAction::Refresh, cx);
        } else {
            v.read_links(cx);
        }
    });
    cx.run_until_parked();
    assert!(forge.0.lock().unwrap().is_none(), "la lecture de la PR est en vol");
    readable_forge(cx);
    tx
}

struct Suivi(std::cell::Cell<&'static str>, std::cell::Cell<Option<futures::channel::oneshot::Receiver<()>>>);

impl inser_agents::store::CiDriver for Suivi {
    fn read(&self, target: CiTarget, seq: u64, read_at_ms: i64, cx: &mut App) -> gpui_kit::Task<CiReading> {
        let intermediate = matches!(self.0.get(), "intermediaire" | "fusion");
        let reading = CiReading {
            target, seq, read_at_ms, not_before_ms: None,
            outcome: CiOutcome::Observed(Observation {
                head: if intermediate { HEAD } else { self.0.get() }.into(), base_ref: "main".into(), state: "open".into(),
                revisions: if intermediate { vec![RevisionChecks {
                    sha: NEXT.into(), tested: if self.0.get() == "fusion" { Tested::Merge } else { Tested::Head },
                    checks: vec![], complete: true,
                }] } else { vec![] }, required: Required::Known(vec![]),
            }),
        };
        let gate = self.1.take();
        let mut reading = reading;
        if gate.is_some() { reading.not_before_ms = Some(read_at_ms + 120_000); }
        cx.foreground_executor().spawn(async move {
            if let Some(gate) = gate { gate.await.unwrap(); }
            reading
        })
    }

    fn wait(&self, _: u64, cx: &mut App) -> gpui_kit::Task<()> {
        cx.foreground_executor().spawn(std::future::pending())
    }
}

fn reprise_cache(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, window, view, old) = prepared_tab(cx, language, false);
    let storage = cx.update(|cx| inser_agents::persist::storage(cx));
    let corrections = cx.update(PrCorrections::global);
    let cached = |cx: &mut gpui_kit::TestAppContext| app.store.read_with(cx, |s, cx| s.pr_links(SECOND, cx).unwrap().cached(&pr()).unwrap().head_sha.clone());
    let moved = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    moved.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.moved.is_some()));
    let refresh = actualiser(cx, &view, true);
    // Sans Core, les deux sources de la nouvelle tête sont fournies ci-dessous.
    cx.update(|cx| cx.remove_global::<super::super::pr_link::TestForge>());
    storage.set_failing(Some("disque plein"));
    refresh.send(NEXT).unwrap();
    cx.run_until_parked();
    storage.set_failing(None);
    assert_eq!(cached(cx), HEAD);
    readable_forge(cx);
    let id = view.update(cx, |v, cx| {
        let key = v.fix_key_now(0, cx).unwrap().1;
        assert_eq!(key.head_sha, NEXT);
        let serial = v.card.as_ref().unwrap().link.correction.serial;
        assert!(v.apply_fix_read(v.link_serial, serial, 0, key, Ok((Ok(ci_at(NEXT)), Some(report_at(NEXT)))), cx));
        v.fix_action(0, FixAction::Prepare, cx);
        v.card.as_ref().unwrap().link.correction.proposal.clone().unwrap()
    });
    assert_ne!(id, old);
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    let input = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.editor.as_ref().unwrap().1.clone());
    cx.update_window(window, |_, w, cx| input.update(cx, |s, cx| {
        s.set_value("Consigne sur B", w, cx);
        cx.emit(InputEvent::Change);
    })).unwrap();
    cx.run_until_parked();
    let confirmer = |cx: &mut gpui_kit::TestAppContext| {
        let response = feed(cx);
        view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
        assert!(corrections.read_with(cx, |c, _| c.checking(&id)), "la validation doit démarrer");
        response.send((Ok(ci_at(NEXT)), Some(report_at(NEXT)))).unwrap();
        app.settle(cx);
    };
    confirmer(cx);
    assert!(app.mock.calls_to("harness_send").is_empty());
    let notice = corrections.read_with(cx, |c, _| c.notice(SECOND).unwrap());
    assert!(!notice.contains(&HEAD[..7]), "le cache A ne prouve aucun retour depuis B : {notice}");
    assert!(notice.contains(tr("Refresh", "Actualise")), "{notice}");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.try_find("agents-sp-fix-0-refresh").unwrap().label(), Some(tr("Refresh PR", "Actualiser la PR")));
        assert!(w.try_find("agents-sp-fix-0-validate").is_none());
    }).unwrap();
    storage.set_failing(Some("disque plein"));
    actualiser(cx, &view, true).send(NEXT).unwrap();
    cx.run_until_parked();
    storage.set_failing(None);
    assert_eq!(cached(cx), HEAD);
    view.update(cx, |v, cx| assert!(v.fix_view_lines(0, true, cx).iter().any(|l| l.action == Some(FixAction::Refresh))));
    actualiser(cx, &view, true).send(NEXT).unwrap();
    cx.run_until_parked();
    assert_eq!(cached(cx), NEXT);
    assert!(app.mock.calls_to("harness_send").is_empty());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.try_find("agents-sp-fix-0-validate").unwrap().label(), Some(tr("Check and send", "Vérifier et envoyer")));
    }).unwrap();
    let outgoing = view.update(cx, |v, cx| {
        assert!(v.fix_view_lines(0, true, cx).iter().any(|l| l.action == Some(FixAction::Validate)));
        let record = v.fix_record(0, cx).unwrap();
        assert_eq!(record.proposal.id, id);
        assert_eq!(record.proposal.intent(), "Consigne sur B");
        record.proposal.outgoing()
    });
    confirmer(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["taskId"], SECOND);
    assert_eq!(calls[0]["consigne"], outgoing);
    assert!(corrections.read_with(cx, |c, _| c.notice(SECOND).is_none()));
}

/// L’ancienne réponse et les autres suivis ne concernent pas ce nouveau clic.
fn lecture_depassee(cx: &mut gpui_kit::TestAppContext, language: Language, reconnect: bool) {
    let (app, window, view, _) = prepared_tab(cx, language, false);
    let old = actualiser(cx, &view, false);
    app.store.update(cx, |s, cx| {
        if reconnect {
            s.epoch += 1;
            cx.notify();
        } else {
            let saved = s.pr_links(SECOND, cx).unwrap();
            s.unlink_pr(SECOND, &pr(), cx).unwrap();
            s.choose_pr(SECOND, &snapshot(), LinkOrigin::Manual, cx).unwrap();
            let key = format!("inser.agents.prLinks.{}.{SECOND}", s.draft_profile());
            inser_agents::persist::storage(cx).set_json(&key, &saved).unwrap();
        }
    });
    autre_selection(cx, &app, window, &view, false);
    let check = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    old.send(NEXT).unwrap();
    let follows = app.store.update(cx, |s, cx| {
        [(FIRST, pr(), "synth-user"), (SECOND, pr(), "autre"), (SECOND, PrRef::github("kev", "app", 13).unwrap(), "synth-user")]
            .map(|(task, pr, account)| s.follow_ci_for(Some(task), CiTarget::new(&pr, account, HEAD).unwrap(), Rc::new(Suivi(NEXT.into(), Default::default())), cx))
    });
    cx.run_until_parked();
    app.store.read_with(cx, |s, cx| {
        assert_eq!(s.pr_links(SECOND, cx).unwrap().cached(&pr()).unwrap(), &snapshot());
        for follow in follows {
            assert_eq!(s.ci_history(follow.key()).unwrap().head.as_deref(), Some(NEXT));
        }
    });
    check.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["taskId"], SECOND);
}

fn source_en_avance(cx: &mut gpui_kit::TestAppContext, language: Language, ci_first: bool, new_session: bool) {
    use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT, empty_draft};
    let (app, _, view, id) = prepared_tab(cx, language, new_session);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.load(cx));
    cx.run_until_parked();
    let first = feed(cx);
    let Replies { ci, discussions } = feed(cx);
    view.update(cx, |v, cx| {
        for action in [FixAction::Validate, FixAction::Close, FixAction::Open] {
            v.fix_action(0, action, cx);
        }
    });
    let finish: Box<dyn FnOnce()> = if ci_first {
        ci.send(Ok(ci_at(NEXT))).unwrap();
        Box::new(|| discussions.send(Some(report())).unwrap())
    } else {
        let mut moved = report();
        moved.head_moved = Some(NEXT.into());
        discussions.send(Some(moved)).unwrap();
        Box::new(|| ci.send(Ok(ci_at(HEAD))).unwrap())
    };
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.reading()));
    first.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let corrections = cx.update(PrCorrections::global);
    let stage = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().stage.clone());
    assert!(matches!(stage, Stage::Refused { .. }), "{stage:?}");
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), empty_draft());
    finish();
    app.settle(cx);
    assert!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.moved.is_some()));
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn deux_confirmations(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let first = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    autre_selection(cx, &app, window, &view, false);
    let second = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    let storage = cx.update(|cx| inser_agents::persist::storage(cx));
    let key = app.store.read_with(cx, |s, _| format!("inser.agents.prLinks.{}.{SECOND}", s.draft_profile()));
    let saved = storage.get(&key).unwrap();
    storage.set(&key, "{").unwrap();
    second.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    cx.run_until_parked();
    let corrections = cx.update(PrCorrections::global);
    let notice = corrections.read_with(cx, |c, _| c.notice(SECOND).unwrap());
    assert!(notice.contains(tr("can’t be read", "illisible")), "{notice}");
    assert_eq!(storage.get(&key).as_deref(), Some("{"));
    storage.set(&key, &saved).unwrap();
    first.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let stage = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().stage.clone());
    assert!(matches!(stage, Stage::Refused { .. }), "{stage:?}");
    assert!(app.mock.calls_to("harness_send").is_empty());
}

enum Lecture { Suivi, Ci, Discussions }

fn depart_prerempli(cx: &mut gpui_kit::TestAppContext, language: Language, lecture: Lecture) {
    use inser_core::session_panel::pr_discussions::{MergeState, Mergeability};
    let on_b = !matches!(lecture, Lecture::Suivi);
    let (app, view, _, kept) = prerempli(cx, language);
    let drafts = cx.update(DraftsStore::global);
    let outgoing = kept.text.clone();
    let press = |cx: &mut gpui_kit::TestAppContext| envoyer(&app, cx);
    if on_b {
        // La fiche connaît B mais le cache est resté sur A. La lecture suivante de
        // B vaut aussi pour les tentatives qui vérifient encore A.
        let refresh = actualiser(cx, &view, false);
        let storage = cx.update(|cx| inser_agents::persist::storage(cx));
        storage.set_failing(Some("disque plein"));
        refresh.send(NEXT).unwrap();
        cx.run_until_parked();
        storage.set_failing(None);
        assert_eq!(view.read_with(cx, |v, cx| v.fix_key_now(0, cx).unwrap().1.head_sha), NEXT);
        app.store.read_with(cx, |s, cx| assert_eq!(s.pr_links(SECOND, cx).unwrap().cached(&pr()).unwrap().head_sha, HEAD));
    }
    let late = press(cx);
    if on_b {
        let read = feed(cx);
        view.update(cx, |v, cx| v.fix_action(0, FixAction::Open, cx));
        if matches!(lecture, Lecture::Ci) {
            read.send((Ok(ci_at(NEXT)), None)).unwrap();
        } else {
            let mut r = report_at(NEXT);
            r.merge = Ok(MergeState {
                mergeable: Mergeability::Unknown, detail: None, base_ref: "main".into(), head_sha: NEXT.into(),
            });
            read.send((Err("502".into()), Some(r))).unwrap();
        }
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.global::<TestSources>().0.borrow().is_empty()));
    } else {
        let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
        view.update(cx, |v, cx| v.follow_checks_with(target.clone(), Rc::new(Suivi(NEXT.into(), Default::default())), cx));
        cx.run_until_parked();
        app.store.read_with(cx, |s, _| assert_eq!(s.ci_history(&s.ci_key(&target)).unwrap().head.as_deref(), Some(NEXT)));
    }
    late.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty(), "A a démarré malgré B");
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    cx.update_window(app.window, |_, w, _| {
        let label = w.find("goal-refusal").label().unwrap_or_default().to_string();
        assert!(label.contains(tr("pull request changed", "pull request a changé")), "{label}");
    }).unwrap();
    // Aucun simple nouvel essai ne lève le refus, même au retour de A.
    press(cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    preparation_neuve(cx, &app, &view, &kept);
    // Une lecture en vol du même numéro de PR sur un autre projet ne doit pas
    // annuler la nouvelle vérification explicitement demandée sur le projet d’origine.
    let project = app.store.update(cx, |s, _| {
        std::mem::replace(&mut s.tasks.get_mut(SECOND).unwrap().repo, "/autre/projet".into())
    });
    let foreign = actualiser(cx, &view, false);
    app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().repo = project.clone());
    let retry = press(cx);
    let other_profile = app.store.update(cx, |s, _| {
        let protocol = s.rpc_protocol.replace(1);
        let scope = s.pr_head_read(SECOND);
        s.rpc_protocol = protocol;
        scope
    });
    app.store.read_with(cx, |s, _| {
        assert!(!other_profile.current(s));
        other_profile.observe(s, &pr(), "synth-user", NEXT);
    });
    foreign.send(NEXT).unwrap();
    cx.run_until_parked();
    assert!(app.mock.calls_to("harness_start").is_empty());
    retry.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let starts = app.mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["repo"], project);
    assert_eq!(starts[0]["consigne"], outgoing);
    assert_eq!(starts[0]["attachments"][0]["content"], kept.files[0].content);
    assert!(app.mock.calls_to("harness_send").is_empty());
}

use inser_agents::compose::drafts::{Draft, DraftFile, DraftsStore, NEW_DRAFT};

fn prerempli(cx: &mut gpui_kit::TestAppContext, language: Language)
    -> (Fixture, Entity<SessionPanelView>, String, Draft)
{
    prefill_link(cx, language, false)
}

fn prefill_link(cx: &mut gpui_kit::TestAppContext, language: Language, automatic: bool)
    -> (Fixture, Entity<SessionPanelView>, String, Draft)
{
    let (app, window, view, id) = prepare_link(cx, language, true, if automatic { Liaison::Suggestion } else { Liaison::Manuelle });
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.load(cx));
    let corrections = cx.update(PrCorrections::global);
    corrections.update(cx, |c, _| c.set_rechecker(rechecker()));
    let open = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    open.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let outgoing = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.outgoing());
    let kept = drafts.update(cx, |d, cx| {
        let mut draft = d.draft(NEW_DRAFT);
        assert_eq!(draft.text, outgoing);
        draft.files.push(DraftFile { name: "a.txt".into(), size: 1, content: "data:text/plain;base64,YQ==".into() });
        d.set_draft(NEW_DRAFT, draft.clone(), cx);
        draft
    });
    app.settle(cx);
    (app, view, id, kept)
}

fn lecture_apres_refus(cx: &mut gpui_kit::TestAppContext, language: Language, discard: bool) {
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let first = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    autre_selection(cx, &app, window, &view, false);
    let second = feed(cx);
    let reopened = feed(cx);
    view.update(cx, |v, cx| {
        for action in [FixAction::Validate, FixAction::Close, FixAction::Open] {
            v.fix_action(0, action, cx);
        }
    });
    second.send((Err("502".into()), None)).unwrap();
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.attempt.is_none() && fix.reading());
        if discard { v.fix_action(0, FixAction::Discard, cx); }
    });
    reopened.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.moved.is_some()), !discard);
    first.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), usize::from(discard));
    let corrections = cx.update(PrCorrections::global);
    assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().sends), usize::from(discard) as u32);
}

#[derive(PartialEq)]
enum SuiviCi { Tardif, Arrete, Ancien }

fn ci_partagee(cx: &mut gpui_kit::TestAppContext, language: Language, suivi: SuiviCi) {
    let (app, window, view, _) = prepared_tab(cx, language, false);
    let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
    let (tx, rx) = futures::channel::oneshot::channel();
    let driver = Rc::new(Suivi(NEXT.into(), std::cell::Cell::new(Some(rx))));
    let other = app.store.update(cx, |s, cx| s.follow_ci_for(Some(FIRST), target.clone(), driver.clone(), cx));
    if suivi != SuiviCi::Arrete { cx.run_until_parked(); }
    if suivi == SuiviCi::Ancien {
        app.store.update(cx, |s, _| s.epoch += 1);
        // La nouvelle époque requiert sa propre préparation avant la confirmation.
        autre_selection(cx, &app, window, &view, false);
    }
    let check = feed(cx);
    view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Validate, cx);
        v.follow_checks_with(target, driver, cx);
    });
    cx.run_until_parked();
    assert!(app.store.read_with(cx, |s, _| s.ci_reading(other.key())));
    if suivi == SuiviCi::Arrete { view.update(cx, |v, cx| v.stop_checks(true, cx)); }
    tx.send(()).unwrap();
    cx.run_until_parked();
    app.store.read_with(cx, |s, _| {
        assert_eq!(s.ci_reads(other.key()), 1);
        assert_eq!(s.ci_history(other.key()).unwrap().head.as_deref() == Some(NEXT), suivi != SuiviCi::Ancien);
    });
    if suivi == SuiviCi::Ancien {
        assert!(!app.store.update(cx, |s, cx| s.refresh_ci(other.key(), cx)));
    }
    check.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), usize::from(suivi != SuiviCi::Tardif));
}

fn envoyer(app: &Fixture, cx: &mut gpui_kit::TestAppContext) -> Replies {
    let reply = feed(cx);
    cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    app.settle(cx);
    assert!(cx.update(|cx| cx.global::<TestSources>().0.borrow().is_empty()), "relecture au clic");
    reply
}

fn interruption_piece(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, view, _, kept) = prerempli(cx, language);
    let drafts = cx.update(DraftsStore::global);
    let late = envoyer(&app, cx);
    let batch = drafts.update(cx, |d, cx| d.begin_attachment_read(NEW_DRAFT, cx));
    cx.run_until_parked();
    late.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
    view.update(cx, |v, cx| v.follow_checks_with(target, Rc::new(Suivi(NEXT.into(), Default::default())), cx));
    cx.run_until_parked();
    drafts.update(cx, |d, cx| assert_eq!(d.finish_attachment_read(batch, cx).as_deref(), Some(NEW_DRAFT)));
    app.settle(cx);
    let next = envoyer(&app, cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    next.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

#[derive(Clone, Copy, PartialEq)]
enum Attente {
    Intermediaire, Fusion, Compte, Workers, Accuse, Masquee, Relais, Recuperation, Contradictoire, Erreur, Journal,
    Dossier, CoupureAvant, PerteApres, SuccesApres, RefusApres, AutreBrouillon,
    Service, Illisible, Moteur, Profil, Recuperer, AvantReconnexion,
}

fn depart_retarde(cx: &mut gpui_kit::TestAppContext, language: Language, attente: Attente) {
    use Attente::*;
    let (app, view, id, mut kept) = prerempli(cx, language);
    let drafts = cx.update(DraftsStore::global);
    if attente == Masquee {
        let window = cx.read(|cx| crate::session_windows::detached_panel(SECOND, cx)).unwrap().0;
        cx.simulate_window_resize(window, gpui_kit::size(px(1400.), px(1700.)));
        let sources = feed(cx);
        bouton(cx, window, &view, FixAction::Open);
        sources.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        for action in [FixAction::Toggle(UNIT.into()), FixAction::Prepare] {
            bouton(cx, window, &view, action);
        }
        let check = feed(cx);
        bouton(cx, window, &view, FixAction::Validate);
        check.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        let y = app.mock.calls_to("harness_send");
        assert_eq!(y.len(), 1);
        assert!(!y[0].to_string().contains(&id));
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    }
    if attente == Recuperation {
        kept.text.insert_str(0, "Retouche privée\n");
        drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, kept.clone(), cx));
        app.settle(cx);
    }
    let corrections = cx.update(PrCorrections::global);
    let project = app.store.read_with(cx, |s, _| s.draft_repo.clone());
    if attente == Compte { app.store.update(cx, |s, _| compte(s, true)); }
    let before = matches!(attente, Intermediaire | Fusion | Compte | Workers | Recuperation | Dossier | CoupureAvant | AutreBrouillon | Moteur | Profil | Recuperer | AvantReconnexion);
    let loss = tr(
        "Connection to the background service lost. The command was not resent and its effect is unknown. Check the thread after reattaching.",
        "Connexion au service en arrière-plan perdue. La commande n'a pas été renvoyée et son effet est inconnu. Vérifie le fil après le rattachement.",
    );
    let method = if before { "harness_folder_kind" } else { "harness_start" };
    let (tx, rx) = futures::channel::oneshot::channel();
    let gate = std::sync::Mutex::new(Some(rx));
    app.mock.set_override(method, Some(std::sync::Arc::new(move |params, mock| {
        let Some(rx) = gate.lock().unwrap().take() else { return mock.real_call(method, params) };
        let mock = mock.clone();
        Box::pin(async move {
            if matches!(attente, Journal | Relais) {
                mock.real_call(method, params).await?;
                rx.await.unwrap();
                if attente == Relais { return Ok(serde_json::Value::Null); }
                return Err(inser_core::harness::account_refusal().into());
            }
            rx.await.unwrap();
            match attente {
                Accuse | Masquee | Erreur => {
                    mock.real_call(method, params).await?;
                    if attente == Erreur { return Err("unexpected EOF".into()); }
                    Ok(serde_json::Value::Null)
                }
                Contradictoire => Ok(serde_json::json!({"taskId":"autre","repo":"autre","engine":"codex","state":"idle"})),
                Service => Err(loss.into()),
                Illisible => Ok(serde_json::Value::Null),
                PerteApres => Err("harness stopped".into()),
                RefusApres => Err(inser_core::harness::account_refusal().into()),
                _ => mock.real_call(method, params).await,
            }
        })
    })));
    app.mock.clear_calls();
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to(method).len(), 1);
    let provisional = app.store.read_with(cx, |s, _| {
        assert_eq!(s.starting_draft_slots().len(), 1);
        s.echoes.iter().find(|(_, e)| e.text == kept.text).unwrap().0.clone()
    });
    match attente {
        Service | Illisible | Accuse | Contradictoire | Erreur | Masquee => {}
        Journal | Relais => {
            if attente == Relais {
                assert!(app.mock.step(), "premier message, avant tout outil");
            } else {
                app.mock.settle();
            }
            app.settle(cx);
            assert!(app.store.read_with(cx, |s, _| !s.logs[&provisional].entries.is_empty()));
        }
        Compte => app.store.update(cx, |s, _| compte(s, false)),
        Workers => cx.update(|cx| inser_agents::defaults::TaskDefaultsStore::global(cx)
            .update(cx, |d, _| d.defaults.workers = !d.defaults.workers)),
        Intermediaire | Fusion => {
            let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
            let driver = Rc::new(Suivi(if attente == Fusion { "fusion" } else { "intermediaire" }.into(), Default::default()));
            view.update(cx, |v, cx| v.follow_checks_with(target, driver, cx));
            cx.run_until_parked();
        }
        Moteur => app.store.update(cx, |s, _| {
            for engine in &mut s.engines { engine.enabled = Some(false); }
        }),
        Profil => app.store.update(cx, |s, _| s.rpc_protocol = Some(1)),
        Dossier | AutreBrouillon | Recuperer | Recuperation => {
            let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
            let driver = Rc::new(Suivi(NEXT.into(), Default::default()));
            view.update(cx, |v, cx| v.follow_checks_with(target.clone(), driver.clone(), cx));
            cx.run_until_parked();
            let key = app.store.read_with(cx, |s, _| s.ci_key(&target));
            assert_eq!(app.store.read_with(cx, |s, _| s.ci_history(&key).unwrap().head.clone()).as_deref(), Some(NEXT));
            driver.0.set(HEAD);
            assert!(app.store.update(cx, |s, cx| s.refresh_ci(&key, cx)));
            cx.run_until_parked();
            assert_eq!(app.store.read_with(cx, |s, _| s.ci_history(&key).unwrap().head.clone()).as_deref(), Some(HEAD));
            if matches!(attente, AutreBrouillon | Recuperer | Recuperation) {
                app.store.update(cx, |s, cx| s.new_session(Some("/autre".into()), cx));
                drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text("autre texte"), cx));
            }
        }
        _ => {
            app.store.update(cx, |s, cx| s.disconnect(cx));
            if matches!(attente, PerteApres | SuccesApres | AvantReconnexion) {
                app.store.update(cx, |s, cx| s.connect(cx)).detach();
                app.settle(cx);
                assert!(app.store.read_with(cx, |s, _| s.link == inser_agents::store::HarnessLink::Ready));
            }
        }
    }
    app.mock.set_override(method, None);
    tx.send(()).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_start").len(), usize::from(!before || attente == Fusion));
    if attente == Fusion { return; }
    let record = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().clone());
    match attente {
        PerteApres | Service | Illisible | Accuse | Contradictoire | Erreur | Journal | Relais | Masquee => assert!(matches!(record.stage, Stage::Uncertain { .. }), "{:?}", record.stage),
        SuccesApres => assert!(matches!(record.stage, Stage::Admitted { ref task, .. } if task == &provisional), "{:?}", record.stage),
        _ => assert!(matches!(record.stage, Stage::Prefilled { .. }), "{:?}", record.stage),
    }
    assert_eq!(record.sends, u32::from(attente == SuccesApres));
    assert!(app.store.read_with(cx, |s, _| s.starting_draft_slots().is_empty()));
    if attente == Relais {
        quota_correction(cx, &app, &provisional, &id);
        return;
    }
    if attente == Journal {
        assert!(app.store.read_with(cx, |s, _| s.tasks.contains_key(&provisional) && !s.logs[&provisional].entries.is_empty()));
        assert!(corrections.update(cx, |c, _| c.ledger.begin_admission(&id)).is_err());
        return;
    }
    if attente == SuccesApres {
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), Draft::default());
    } else {
        app.store.read_with(cx, |s, _| {
            assert!(!s.tasks.contains_key(&provisional) && !s.echoes.contains_key(&provisional));
            assert!(!s.logs.contains_key(&provisional) && !s.meta.contains_key(&provisional));
        });
        let returned = drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT));
        if matches!(attente, AutreBrouillon | Recuperer | Recuperation) {
            assert_eq!(returned, Draft::text("autre texte"));
            assert!(drafts.read_with(cx, |d, _| d.correction_id(NEW_DRAFT).is_none()));
            assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()).as_deref(), Some("/autre"));
        } else {
            if attente == Profil {
                assert_eq!(returned, Draft::default());
                app.store.update(cx, |s, _| s.rpc_protocol = Some(4));
                recuperer(cx);
            }
            assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
            assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()), project);
        }
    }
    if matches!(record.stage, Stage::Uncertain { .. }) {
        assert!(cx.update(|cx| inser_agents::store::comparison_refusal(inser_agents::store::DraftSlot::Primary, cx)).is_some());
        cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
        app.settle(cx);
        assert_eq!(app.mock.calls_to("harness_start").len(), 1);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    }
    if attente == Masquee {
        let window = cx.read(|cx| crate::session_windows::detached_panel(SECOND, cx)).unwrap().0;
        assert_eq!(app.mock.calls_to("harness_start")[0]["consigne"], kept.text);
        view.update(cx, |v, cx| v.read_links(cx));
        app.settle(cx);
        view.update(cx, |v, cx| {
            let active = &v.card.as_ref().unwrap().link.resolution().active[0];
            assert!(active.saved && !active.fresh && active.snapshot.is_some());
            assert!(v.fix_key_now(0, cx).is_none());
            assert!(v.fix_record(0, cx).is_some());
        });
        let check = |cx: &mut gpui_kit::TestAppContext| {
            let action = view.update(cx, |v, cx| v.fix_view_lines(0, true, cx).into_iter()
                .find(|l| l.label.contains(tr("Check the thread", "Vérifier le fil")) && l.id.contains(&id))
                .expect("la demande X reste vérifiable par sa référence").action.unwrap());
            bouton(cx, window, &view, action);
            app.settle(cx);
        };
        let transcript = "harness_transcript";
        app.mock.set_override(transcript, Some(std::sync::Arc::new(|_, _| Box::pin(async { Ok(serde_json::json!([])) }))));
        check(cx);
        assert!(corrections.read_with(cx, |c, _| c.ledger.suspended(SECOND).is_some()));
        assert!(!corrections.update(cx, |c, _| c.discard(&id)));
        app.mock.set_override(transcript, None);
        app.mock.settle();
        assert_eq!(app.mock.calls_to(transcript).last().unwrap()["taskId"], provisional);
        cx.update_window(window, |_, w, cx| crate::session_windows::move_to_main_window(SECOND, w, cx)).unwrap();
        cx.simulate_window_resize(app.window, gpui_kit::size(px(1600.), px(1700.)));
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| {
            w.click(gpui_kit::ElementId::Name(format!("agents-sp-fix-0-reconcile-{id}").into()), cx);
        }).unwrap();
        app.settle(cx);
        assert!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().sends == 1));
        assert_eq!(app.mock.calls_to("harness_start").len(), 1);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    }
    if attente == Accuse {
        app.store.update(cx, |s, _| {
            for task in s.tasks.keys() { s.logs.entry(task.clone()).or_default().loaded = true; }
        });
        assert!(matches!(record.stage, Stage::Uncertain { task: Some(ref t), .. } if t == &provisional));
        let check = |cx: &mut gpui_kit::TestAppContext| {
            corrections.update(cx, |c, cx| {
                for _ in 0..2 { assert!(!c.reconcile(&id, &app.store, cx)); }
                assert!(c.ledger.begin_admission(&id).is_err());
                assert!(!c.discard(&id));
            });
            app.settle(cx);
        };
        let transcript = "harness_transcript";
        app.mock.clear_calls();
        for answer in [Err("502".to_string()), Ok(serde_json::json!([])), Ok(serde_json::json!(null))] {
            app.mock.set_override(transcript, Some(std::sync::Arc::new(move |_, _| {
                let answer = answer.clone();
                Box::pin(async move { answer })
            })));
            check(cx);
            assert!(corrections.read_with(cx, |c, _| c.ledger.suspended(SECOND).is_some()));
        }
        let reads = app.mock.calls_to(transcript);
        assert_eq!(reads.len(), 3);
        assert!(reads.iter().all(|call| call["taskId"] == provisional));
        app.mock.set_override(transcript, None);
        app.mock.settle();
        assert!(!app.mock.transcript_of(&provisional).is_empty());
        app.store.update(cx, |s, cx| s.disconnect(cx));
        check(cx);
        assert_eq!(app.mock.calls_to(transcript).len(), 3);
        app.store.update(cx, |s, cx| s.connect(cx)).detach();
        app.settle(cx);
        check(cx);
        let reconciled = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().clone());
        assert_eq!(reconciled.sends, 1, "{:?}", reconciled.stage);
        assert!(matches!(reconciled.stage, Stage::Admitted { task, .. } if task == provisional));
        assert!(corrections.update(cx, |c, _| c.ledger.begin_admission(&id)).is_err());
        assert!(app.mock.calls_to("harness_start").is_empty());
    }
    if attente == Recuperation {
        cx.update(|cx| {
            use inser_agents::toasts::{toast, Tone};
            for i in 0..4 { toast(cx, format!("autre {i}"), Tone::Warning, Default::default()); }
        });
        app.store.update(cx, |s, cx| s.new_session(project.clone(), cx));
        drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::default(), cx));
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            w.click("correction-restore", cx);
        }).unwrap();
        app.settle(cx);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    }
    if attente == Recuperer {
        let batch = drafts.update(cx, |d, cx| {
            d.set_draft(NEW_DRAFT, Draft::default(), cx);
            d.begin_attachment_read(NEW_DRAFT, cx)
        });
        recuperer(cx);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), Draft::default());
        drafts.update(cx, |d, cx| assert_eq!(d.finish_attachment_read(batch, cx).as_deref(), Some(NEW_DRAFT)));
        recuperer(cx);
        app.settle(cx);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
        assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()), project);
        assert!(app.mock.calls_to("harness_start").is_empty());
    }
    if matches!(attente, Dossier | Recuperer | Recuperation) {
        envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        assert!(app.mock.calls_to("harness_start").is_empty());
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
        relire_brouillon(cx, &app).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        sans_depart(&app);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
        envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        let starts = app.mock.calls_to("harness_start");
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["repo"], project.unwrap());
        assert_eq!(starts[0]["consigne"], kept.text);
        assert_eq!(starts[0]["attachments"][0]["content"], kept.files[0].content);
    }
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn recuperer(cx: &mut gpui_kit::TestAppContext) {
    use inser_agents::toasts::{ToastsStore, activate_toast};
    cx.update(|cx| {
        let store = ToastsStore::global(cx);
        let id = store.read(cx).items().iter().find(|t|
            t.action.as_ref().is_some_and(|a| a.label == tr("Restore", "Récupérer"))
        ).expect("action de récupération").id;
        activate_toast(cx, id);
    });
}

fn geste_interrompu(cx: &mut gpui_kit::TestAppContext, language: Language, piece: bool) {
    let (app, _view, _, kept) = prerempli(cx, language);
    let drafts = cx.update(DraftsStore::global);
    let late = envoyer(&app, cx);
    if piece {
        // Les notifications de la vue peuvent être regroupées.
        drafts.update(cx, |d, cx| {
            let batch = d.begin_attachment_read(NEW_DRAFT, cx);
            assert_eq!(d.finish_attachment_read(batch, cx).as_deref(), Some(NEW_DRAFT));
        });
    } else {
        cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    }
    late.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_start").len(), 1);
}

fn compte(s: &mut AgentsStore, connected: bool) {
    use inser_agents::harness::{EngineAccount, ListedAccount};
    use inser_agents::usage::{account_target, usage_key};
    for engine in &s.engines {
        let mut list = Vec::new();
        for id in ["default", "cli"] {
            list.push(ListedAccount {
                account: EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: id == "cli" },
                duplicate_of: None,
            });
            s.usage.entry(usage_key(&account_target(engine, Some(id)))).or_default().view = Some(
                serde_json::from_value(serde_json::json!({
                    "provider": engine.provider, "connected": connected || id == "cli", "runtime": {"state":"ready"}
                })).unwrap()
            );
        }
        s.meter_accounts.insert(engine.id.clone(), list);
    }
    let expected = if connected { "default" } else { "cli" };
    assert_eq!(s.account_on("codex", None).unwrap().account.id, expected);
}

fn liaison_perdue(cx: &mut gpui_kit::TestAppContext, language: Language, again: bool) {
    let (app, view, _, kept) = prerempli(cx, language);
    app.store.update(cx, |s, cx| {
        s.unlink_pr(SECOND, &pr(), cx).unwrap();
        if again { s.choose_pr(SECOND, &snapshot(), LinkOrigin::Manual, cx).unwrap(); }
    });
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    let drafts = cx.update(DraftsStore::global);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    if again {
        preparation_neuve(cx, &app, &view, &kept);
        confirmer_debut(cx, &app, &kept);
    }
}

fn comparer(cx: &mut gpui_kit::TestAppContext, language: Language) {
    use inser_agents::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, install_double};
    let (app, _view, _, _) = prerempli(cx, language);
    cx.update(|cx| install_double(cx, crate::quick_start::comparison::fixture_double(), Some(DOUBLE_TRIGGER_VALUE))).unwrap();
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-compare").is_none());
        assert_eq!(w.find("correction-no-compare").label().unwrap(), tr(
            "A correction starts one session. Compare engines is unavailable.",
            "Une correction démarre une seule session. Comparer des moteurs est indisponible.",
        ));
    }).unwrap();
    assert!(app.mock.calls_to("harness_start").is_empty());
}

fn lecture_directe(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _view, _, _) = prerempli(cx, language);
    let mut history = ci_at(HEAD);
    let mut other = history.revisions[0].clone();
    other.sha = NEXT.into();
    history.revisions.push(other);
    envoyer(&app, cx).send((Ok(history), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

/// La branche du worktree change, le cache conserve les deux PR du même dépôt.
struct Branche(u64, std::sync::Mutex<Option<futures::channel::oneshot::Receiver<()>>>, std::sync::atomic::AtomicUsize);

impl inser_core::session_panel::pr_link::ForgeRunner for Branche {
    fn exec<'a, 'b, 'c>(&'a self, request: &'b inser_core::backend::ExecRequest)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where 'a: 'c, 'b: 'c, Self: 'c {
        Box::pin(async move {
            use serde_json::json;
            self.2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let gate = self.1.lock().unwrap().take();
            if let Some(wait) = gate { wait.await.unwrap(); }
            let number = self.0;
            let branch = format!("branche-{number}");
            let text = match request.args.last().unwrap().as_str() {
                "user" => json!({"login":"synth-user"}).to_string(),
                "-v" => "origin https://github.com/kev/app.git (fetch)".into(),
                "HEAD" => branch,
                "@{upstream}" => format!("origin/{branch}"),
                path if path.starts_with("repos/kev/app/pulls?") => json!([{
                    "number":number, "state":"open", "html_url":format!("https://github.com/kev/app/pull/{number}"),
                    "head":{"ref":branch,"sha":HEAD,"repo":{"owner":{"login":"kev"},"name":"app"}},
                    "base":{"ref":"main","repo":{"owner":{"login":"kev"},"name":"app"}}
                }]).to_string(),
                _ => panic!("{:?}", request.args),
            };
            Ok(inser_core::backend::ExecOutput {
                stdout: text.into_bytes(), stderr: vec![], code: Some(0), timed_out: false, cancelled: false,
            })
        })
    }
}

fn branch(cx: &mut gpui_kit::TestAppContext, view: &Entity<SessionPanelView>, number: u64) {
    use super::super::pr_link::TestForge;
    let forge = std::sync::Arc::new(Branche(number, Default::default(), Default::default()));
    cx.update(|cx| cx.set_global(TestForge(forge.clone())));
    view.update(cx, |v, cx| v.read_links(cx));
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        let link = &v.card.as_ref().unwrap().link;
        let active = &link.resolution().active[0];
        assert!(!active.saved && active.origin == LinkOrigin::Suggested);
        assert_eq!(active.pr.number, number);
        assert_eq!(forge.2.load(std::sync::atomic::Ordering::SeqCst), 5);
    });
    readable_forge(cx);
}

fn suggestion(cx: &mut gpui_kit::TestAppContext, language: Language, numbers: &[u64]) {
    let (app, view, _, kept) = prefill_link(cx, language, true);
    for &number in numbers { branch(cx, &view, number); }
    assert!(app.store.read_with(cx, |s, cx| s.pr_links(SECOND, cx).unwrap().cached(&pr()).is_some()));
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let valid = !numbers.contains(&13);
    assert_eq!(app.mock.calls_to("harness_start").len(), usize::from(valid));
    if !valid {
        let drafts = cx.update(DraftsStore::global);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    }
}

fn autre_dossier(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _view, _, kept) = prerempli(cx, language);
    let drafts = cx.update(DraftsStore::global);
    let original = app.store.read_with(cx, |s, _| s.draft_repo.clone().unwrap());
    // Le double accepte les deux graphies comme worktrees. Rien ne dit que c’est le même.
    let other = original.to_uppercase();
    assert_ne!(other, original);
    let choose = |cx: &mut gpui_kit::TestAppContext, repo| {
        app.store.update(cx, |s, cx| s.set_draft_project(inser_agents::store::DraftSlot::Primary, Some(repo), cx));
        app.settle(cx);
    };
    choose(cx, other);
    cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        let label = w.find("goal-refusal").label().unwrap().to_string();
        assert!(label.contains(tr("project", "projet")));
    }).unwrap();
    choose(cx, original.clone());
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_start");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["repo"], original);
}

#[derive(Clone, Copy, PartialEq)]
enum Page { Partielle, Interrompue, Masque, Refus, Quota, AttenteCi, AttenteCompte, Premiere, Seconde, Echec, Compte, Depot, Numero, Stable }

struct Pages(Page, std::sync::atomic::AtomicBool);

impl inser_core::session_panel::pr_link::ForgeRunner for Pages {
    fn exec<'a, 'b, 'c>(&'a self, request: &'b inser_core::backend::ExecRequest)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where 'a: 'c, 'b: 'c, Self: 'c {
        Box::pin(async move {
            use serde_json::json;
            use Page::*;
            let value = match request.args.last().unwrap().as_str() {
                path if self.0 == Interrompue && path.contains("check-runs") => {
                    self.1.store(true, std::sync::atomic::Ordering::SeqCst);
                    return Offline.exec(request).await;
                }
                path if matches!(self.0, Masque | Partielle | Refus) && path.contains("/comments?") => return Ok(inser_core::backend::ExecOutput {
                    stdout: b"HTTP/2.0 403 Forbidden\r\n\r\n{}".to_vec(), stderr: vec![], code: Some(1), timed_out: false, cancelled: false,
                }),
                "user" if self.0 == AttenteCompte && self.1.swap(true, std::sync::atomic::Ordering::SeqCst) => futures::future::pending().await,
                path if self.0 == AttenteCi && path.contains("check-runs") => {
                    self.1.store(true, std::sync::atomic::Ordering::SeqCst);
                    futures::future::pending().await
                }
                "user" if self.0 == Echec && self.1.swap(true, std::sync::atomic::Ordering::SeqCst) => return Offline.exec(request).await,
                "user" => json!({"login":"synth-user"}),
                "repos/kev/app/pulls/12" => json!({
                    "number":12,"state":"open","head":{"sha":if self.0 == AttenteCi || (self.0 == Interrompue && !request.env.iter().any(|(k, _)| k == "GIT_OPTIONAL_LOCKS")) { NEXT } else { HEAD }},"merge_commit_sha":NEXT,
                    "base":{"ref":"main","sha":NEXT,"repo":{"name":"app","owner":{"login":"kev"}}}
                }),
                arg if request.args[1] == "graphql" => {
                    let next = self.0 == Seconde && arg != "cursor=suite";
                    json!({"data":{
                        "viewer":{"login":if matches!(self.0, Compte | Masque | Partielle) { "autre" } else { "synth-user" }},
                        "repository":{"nameWithOwner":if self.0 == Depot { "kev/autre" } else { "kev/app" },
                            "pullRequest":{"number":if self.0 == Numero { 13 } else { 12 },
                                "headRefOid":if next || matches!(self.0, Stable | Masque | Partielle | Refus | Interrompue) { HEAD } else { NEXT },
                                "reviewThreads":{"pageInfo":{"hasNextPage":next,"endCursor":"suite"},
                                    "nodes":[{"comments":{"nodes":[{"commit":{"oid":NEXT}}]}}]}}
                        }
                    }})
                }
                _ => json!([]),
            };
            if self.0 == Partielle && request.args[1] == "graphql" {
                let mut value = value;
                value["errors"] = json!([{"message":"secret"}]);
                return Ok(inser_core::backend::ExecOutput {
                    stdout: format!("HTTP/2.0 200 OK\r\n\r\n{value}").into_bytes(), stderr: vec![], code: Some(1), timed_out: false, cancelled: false,
                });
            }
            let stdout = if self.0 == Quota && request.args[1] == "graphql" {
                format!("HTTP/2.0 200 OK\r\nX-RateLimit-Remaining: 0\r\nRetry-After: 120\r\n\r\n{value}")
            } else { value.to_string() };
            Ok(inser_core::backend::ExecOutput {
                stdout: stdout.into_bytes(), stderr: vec![], code: Some(0), timed_out: false, cancelled: false,
            })
        })
    }
}

fn graphql(cx: &mut gpui_kit::TestAppContext, language: Language, page: Page, new_session: bool) {
    let (app, window, view, _) = prepared_tab(cx, language, new_session);
    let response = feed(cx);
    for action in [FixAction::Back, FixAction::Toggle(OPEN.into()), FixAction::ToggleLog(UNIT.into()), FixAction::Prepare, FixAction::Validate] {
        bouton(cx, window, &view, action);
    }
    let id = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.proposal.clone().unwrap());
    let corrections = cx.update(PrCorrections::global);
    let text = corrections.read_with(cx, |c, _| {
        let p = &c.ledger.record(&id).unwrap().proposal;
        assert_eq!(p.items.len(), 1);
        assert!(p.items[0].kind == QuoteKind::Check && p.items[0].text.is_none());
        p.outgoing()
    });
    let response = if new_session {
        corrections.update(cx, |c, _| c.set_rechecker(rechecker()));
        response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        envoyer(&app, cx)
    } else { response };
    let later = smol::block_on(read_discussions(
        &Pages(page, Default::default()), &ForgeTools::default(), &DiscussionRequest::new(report().key, None), 2_000,
    ));
    if page == Page::Quota { assert!(later.retry_after_ms.is_some_and(|t| t >= 122_000)); }
    response.send((Ok(ci_at(HEAD)), Some(later))).unwrap();
    app.settle(cx);
    if page == Page::Masque && !new_session {
        sans_depart(&app);
        bloquee(cx, &view);
    }
    let valid = matches!(page, Page::Depot | Page::Numero | Page::Stable);
    assert_eq!(app.mock.calls_to("harness_send").len(), usize::from(valid && !new_session));
    assert_eq!(app.mock.calls_to("harness_start").len(), usize::from(valid && new_session));
    if !valid && new_session {
        let drafts = cx.update(DraftsStore::global);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), text);
    }
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).unwrap();
        assert_eq!(r.proposal.outgoing(), text);
        assert_eq!(r.sends, u32::from(valid));
        if new_session && !valid {
            assert!(matches!(r.stage, Stage::Prefilled { .. }));
        } else if matches!(page, Page::Compte | Page::Masque | Page::Partielle) {
            let Stage::Refused { why } = &r.stage else { panic!("{:?}", r.stage) };
            assert!(why.contains(tr("GitHub account changed", "Le compte GitHub a changé")));
            assert!(!why.contains(&NEXT[..7]));
        } else if !valid && !new_session {
            let to = if page == Page::Echec { String::new() } else { NEXT.into() };
            assert_eq!(r.stage, Stage::Refused { why: Blocked::HeadChanged { from: HEAD.into(), to }.text() });
        }
    });
}

fn pendant(cx: &mut gpui_kit::TestAppContext, language: Language, ci: bool) {
    use super::super::pr_link::TestForge;
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let response = feed(cx);
    let forge = std::sync::Arc::new(Pages(if ci { Page::AttenteCi } else { Page::AttenteCompte }, Default::default()));
    cx.update(|cx| cx.set_global(TestForge(forge.clone())));
    view.update(cx, |v, cx| {
        v.fix_action(0, FixAction::Validate, cx);
        if ci {
            v.follow_checks(CiTarget::new(&pr(), "synth-user", HEAD).unwrap(), cx);
        } else {
            v.read_discussions(&report().key, cx);
        }
    });
    cx.run_until_parked();
    assert!(forge.1.load(std::sync::atomic::Ordering::SeqCst));
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn avant_validation(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepare_link(cx, language, false, Liaison::Suggestion);
    branch(cx, &view, 13);
    branch(cx, &view, 12);
    let response = feed(cx);
    view.update(cx, |v, cx| v.fix_action(0, FixAction::Validate, cx));
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_send").is_empty());
    let again = feed(cx);
    view.update(cx, |v, cx| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert_eq!(fix.message, Some((Blocked::ScopeChanged.text(), true)));
        for action in [FixAction::Back, FixAction::Prepare, FixAction::Validate] {
            v.fix_action(0, action, cx);
        }
    });
    again.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn independant(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _view, _, _) = prefill_link(cx, language, true);
    app.store.update(cx, |s, cx| {
        let mut q = snapshot();
        q.pr.number = 13;
        q.url = q.pr.url();
        let other = LinkReport { host: None, unread: None,
            forge: ForgeState::Ready(q.account.clone()), suggestion: Some(Lookup::Found(q.clone())),
            links: vec![], published: None, remotes: vec![], read_at_ms: 2_000,
        };
        s.observe_pr_report(FIRST, &other, cx).unwrap();
        let old = s.rpc_protocol.replace(1);
        s.observe_pr_report(SECOND, &other, cx).unwrap();
        s.choose_pr(SECOND, &q, LinkOrigin::Manual, cx).unwrap();
        s.rpc_protocol = old;
    });
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_start").len(), 1);
}

fn dernier_controle(cx: &mut gpui_kit::TestAppContext, language: Language) {
    use inser_agents::harness::{PermissionMode, Placement};
    use inser_agents::store::{DraftSlot, NewTask};
    use inser_agents::review::actions::correction::StartOptions;
    let (app, _view, id, kept) = prerempli(cx, language);
    let corrections = cx.update(PrCorrections::global);
    let response = feed(cx);
    let (mut watch, check) = cx.update(|cx| PrCorrections::recheck(&corrections, &id, &app.store, cx)).unwrap();
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    cx.run_until_parked();
    let verdict = smol::block_on(check);
    app.store.update(cx, |s, cx| {
        corrections.read(cx).verify(&watch, verdict, s, cx).unwrap();
        let mode = Some(PermissionMode::Auto);
        watch.approve_start(StartOptions::capture(s, "codex", None, None, None, mode, cx));
        corrections.update(cx, |c, _| c.ledger.begin_admission(&id)).unwrap();
        let task = NewTask {
            repo: Some(s.draft_repo.as_ref().unwrap().to_uppercase()), engine: "codex".into(), consigne: kept.text.clone(),
            placement: Some(Placement::Worktree), mode, ..Default::default()
        };
        s.begin_draft_start(task, DraftSlot::Primary, Some(watch), cx).1.detach();
    });
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    assert!(app.store.read_with(cx, |s, _| s.starting_draft_slots().is_empty()));
    assert_eq!(cx.update(DraftsStore::global).read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
}

fn abonne(cx: &mut gpui_kit::TestAppContext, language: Language) {
    use super::super::pr_link::TestForge;
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
    let forge = std::sync::Arc::new(Pages(Page::AttenteCi, Default::default()));
    cx.update(|cx| cx.set_global(TestForge(forge.clone())));
    view.update(cx, |v, cx| v.follow_checks(target.clone(), cx));
    cx.run_until_parked();
    assert!(forge.1.load(std::sync::atomic::Ordering::SeqCst));
    let driver = Rc::new(Suivi(HEAD.into(), Default::default()));
    let other = app.store.update(cx, |s, cx| s.follow_ci_for(Some(FIRST), target.clone(), driver.clone(), cx));
    let response = feed(cx);
    view.update(cx, |v, cx| {
        v.stop_checks(true, cx);
        v.fix_action(0, FixAction::Validate, cx);
        v.follow_checks_with(target, driver, cx);
    });
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.store.read_with(cx, |s, _| s.ci_reads(other.key())), 1);
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn explicite(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _view, _, _) = prerempli(cx, language);
    app.store.update(cx, |s, cx| {
        let mut q = snapshot();
        q.pr.number = 13;
        q.url = q.pr.url();
        let other = LinkReport { host: None, unread: None,
            forge: ForgeState::Ready(q.account.clone()), suggestion: Some(Lookup::Found(q)),
            links: vec![(pr(), Lookup::Found(snapshot()))], published: None, remotes: vec![], read_at_ms: 2_000,
        };
        s.observe_pr_report(SECOND, &other, cx).unwrap();
    });
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_start").len(), 1);
}

/// La réponse de la première actualisation reste pertinente pour invalider P.
/// Elle ne doit pas empêcher la seconde de terminer la lecture de la fiche.
fn actualisations(cx: &mut gpui_kit::TestAppContext, language: Language) {
    use super::super::pr_link::TestForge;
    let (app, view, _, kept) = prefill_link(cx, language, true);
    let (tx, rx) = futures::channel::oneshot::channel();
    view.update(cx, |v, cx| {
        cx.set_global(TestForge(std::sync::Arc::new(Branche(13, Default::default(), Default::default()))));
        v.read_links(cx);
        cx.set_global(TestForge(std::sync::Arc::new(Branche(12, std::sync::Mutex::new(Some(rx)), Default::default()))));
        v.read_links(cx);
    });
    cx.run_until_parked();
    tx.send(()).unwrap();
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        let link = &v.card.as_ref().unwrap().link;
        assert!(!link.reading);
        assert!(link.resolution().active[0].pr.same(&pr()));
    });
    readable_forge(cx);
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    assert_eq!(cx.update(DraftsStore::global).read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Incident { Recu, Identite, DernierCredit, DeuxPr, CompteFiche, Compte, Explicite, Quota, Suggestion }

struct Lectures {
    incident: Incident,
    appels: std::sync::Mutex<Vec<String>>,
}

impl inser_core::session_panel::pr_link::ForgeRunner for Lectures {
    fn exec<'a, 'b, 'c>(&'a self, request: &'b inser_core::backend::ExecRequest)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where 'a: 'c, 'b: 'c, Self: 'c {
        Box::pin(async move {
            use serde_json::json;
            let path = request.args.last().unwrap().as_str();
            let n = {
                let mut calls = self.appels.lock().unwrap();
                calls.push(path.to_string());
                calls.len()
            };
            let value = match path {
                "user" if self.incident == Incident::Recu => futures::future::pending().await,
                "user" => json!({"login":if self.incident != Incident::Identite && n == 1 { "synth-user" } else { "autre" }}),
                "repos/kev/app/pulls/12" => json!({
                    "number":12, "state":"open", "html_url":pr().url(),
                    "head":{"ref":"inser/task-c","sha":if matches!(self.incident, Incident::Compte | Incident::DernierCredit) { HEAD } else { NEXT }},
                    "base":{"ref":"main","sha":NEXT,"repo":{"name":"app","owner":{"login":"kev"}}}
                }),
                _ if self.incident == Incident::DernierCredit => return Pages(Page::Stable, Default::default()).exec(request).await,
                "repos/kev/autre/pulls/13" => futures::future::pending().await,
                s if s.contains("check-runs") => json!({"check_runs":[],"total_count":0}),
                s if s.contains("status?") => json!({"sha":HEAD,"statuses":[],"total_count":0}),
                "repos/kev/app/branches/main" => json!({}),
                _ => panic!("lecture imprévue {path}"),
            };
            let stdout = if (self.incident == Incident::Quota && n == 2) || (self.incident == Incident::DernierCredit && n == 7) {
                format!("HTTP/2.0 200 OK\r\nX-RateLimit-Remaining: 0\r\nRetry-After: 120\r\n\r\n{value}")
            } else { value.to_string() };
            Ok(inser_core::backend::ExecOutput {
                stdout: stdout.into_bytes(), stderr: vec![], code: Some(0), timed_out: false, cancelled: false,
            })
        })
    }
}

/// Ne déclencher que les gestes réellement proposés à cette étape.
fn action_visible(cx: &mut gpui_kit::TestAppContext, view: &Entity<SessionPanelView>, action: FixAction) {
    view.update(cx, |v, cx| {
        let lines = v.fix_view_lines(0, true, cx);
        assert!(lines.iter().any(|l| l.action.as_ref() == Some(&action)), "{action:?} absent de {:?}", ids(&lines));
        v.fix_action(0, action, cx);
    });
}

fn incident(cx: &mut gpui_kit::TestAppContext, language: Language, incident: Incident) {
    use super::super::pr_link::TestForge;
    use Incident::*;
    let liaison = match incident {
        Suggestion => Liaison::Suggestion,
        DeuxPr | Identite => Liaison::Deux,
        _ => Liaison::Manuelle,
    };
    let (app, window, view, _) = prepare_link(cx, language, false, liaison);
    let act = |cx: &mut gpui_kit::TestAppContext, action| bouton(cx, window, &view, action);
    if matches!(incident, Compte | CompteFiche | Quota | DernierCredit) {
        act(cx, FixAction::Back);
        act(cx, FixAction::Toggle(if incident == Compte { UNIT } else { OPEN }.into()));
        act(cx, FixAction::Prepare);
    }
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    let (id, input) = view.read_with(cx, |v, _| {
        let (id, input, _) = v.card.as_ref().unwrap().link.correction.editor.as_ref().unwrap();
        (id.clone(), input.clone())
    });
    let mine = "Garder ma consigne";
    cx.update_window(window, |_, w, cx| input.update(cx, |s, cx| {
        s.set_value(mine, w, cx);
        cx.emit(InputEvent::Change);
    })).unwrap();
    cx.run_until_parked();
    let corrections = cx.update(PrCorrections::global);
    let draft = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone());
    assert_eq!(draft.intent(), mine);
    if incident == Suggestion {
        branch(cx, &view, 13);
        branch(cx, &view, 12);
    } else if incident == Explicite {
        view.update(cx, |v, cx| {
            let mut other = snapshot();
            other.pr.number = 13;
            other.url = other.pr.url();
            v.choose_link(other, LinkOrigin::Manual, cx);
            v.choose_link(snapshot(), LinkOrigin::Manual, cx);
        });
    }
    let forge = std::sync::Arc::new(Lectures { incident, appels: Default::default() });
    let response = feed(cx);
    act(cx, FixAction::Validate);
    let mut ci = ci_at(HEAD);
    let mut discussions = report();
    match incident {
        DeuxPr | Identite => {
            cx.update(|cx| cx.set_global(TestForge(forge.clone())));
            view.update(cx, |v, cx| v.read_links(cx));
            cx.run_until_parked();
            readable_forge(cx);
            assert_eq!(forge.appels.lock().unwrap().len(), 3);
            assert!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.reading));
            response.send((Ok(ci), Some(discussions))).unwrap();
        }
        DernierCredit => {
            discussions = dernier_credit(&forge);
            response.send((Ok(ci), Some(discussions))).unwrap();
        }
        CompteFiche => {
            cx.update(|cx| cx.set_global(TestForge(std::sync::Arc::new(Pages(Page::Compte, Default::default())))));
            view.update(cx, |v, cx| v.read_discussions(&report().key, cx));
            cx.run_until_parked();
            readable_forge(cx);
            response.send((Ok(ci), Some(discussions))).unwrap();
        }
        Compte => {
            response.discussions.send(Some(discussions)).unwrap();
            cx.run_until_parked();
            let reading = smol::block_on(pr_ci::read(&*forge, &ForgeTools::default(), &ci.target, 2, 2_000));
            assert_eq!(forge.appels.lock().unwrap().len(), 7);
            ci.apply(&reading);
            assert_eq!(ci.status, CiStatus::AccountChanged("autre".into()));
            response.ci.send(Ok(ci)).unwrap();
        }
        Quota => {
            discussions = smol::block_on(read_discussions(
                &*forge, &ForgeTools::default(), &DiscussionRequest::new(report().key, None), 2_000,
            ));
            assert_eq!(forge.appels.lock().unwrap().len(), 2);
            assert_eq!(discussions.retry_after_ms, Some(122_000));
            assert!(discussions.merge.is_err() && discussions.head_moved.is_none() && discussions.head_moved_unverified);
            response.send((Ok(ci), Some(discussions))).unwrap();
        }
        Recu => unreachable!(),
        Explicite | Suggestion => response.send((Ok(ci), Some(discussions))).unwrap(),
    }
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 0);
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).unwrap();
        assert_eq!(r.proposal, draft);
        let Stage::Refused { why } = &r.stage else { panic!("{:?}", r.stage) };
        let expected = match incident {
            Recu => unreachable!(),
            DeuxPr => tr("pull request changed", "pull request a changé"),
            Compte => "autre",
            CompteFiche | Identite | DernierCredit => tr("GitHub account changed", "Le compte GitHub a changé"),
            Explicite | Suggestion => &Blocked::ScopeChanged.text(),
            Quota => &Blocked::HeadChanged { from: HEAD.into(), to: String::new() }.text(),
        };
        assert!(why.contains(expected), "{why}");
        assert_eq!(r.sends, 0);
    });
    if matches!(incident, Compte | DernierCredit) {
        bloquee(cx, &view);
        assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone()), draft);
    } else if incident == Identite {
        // Le simple retour à X ne renouvelle pas la préparation.
        let retry = feed(cx);
        act(cx, FixAction::Validate);
        retry.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        assert!(app.mock.calls_to("harness_send").is_empty());
        assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone()), draft);
    }
    if incident == Quota {
        let read = feed(cx);
        let fresh = actualiser(cx, &view, true);
        fresh.send(HEAD).unwrap();
        cx.run_until_parked();
        read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
    } else {
        act(cx, FixAction::Back);
        if matches!(incident, Compte | Identite | DernierCredit | CompteFiche | DeuxPr) {
            let read = feed(cx);
            act(cx, FixAction::Reread);
            read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
            app.settle(cx);
        }
    }
    act(cx, FixAction::Prepare);
    assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.intent().to_string()), mine);
    let retry = feed(cx);
    act(cx, FixAction::Validate);
    retry.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert!(calls[0]["consigne"].as_str().unwrap().contains(mine));
    assert!(app.mock.calls_to("harness_start").is_empty());
}

/// La session vit sous Bash : posé avant [`prepare_link`].
struct SousBash;

impl gpui_kit::Global for SousBash {}

/// DEV-INS-144 : la correction d'une CI part dans le fil d'une session Bash comme sous Kernel,
/// après la même relecture, une seule fois ; une tête déplacée la refuse.
#[gpui_kit::test]
fn correction_dans_le_fil_d_une_session_bash(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| cx.set_global(SousBash));
    tab_closed_during_check(cx, Language::English, Ending::Passes);
    cx.read(|cx| assert!(AgentsStore::try_global(cx).unwrap().read(cx).draft_profile().starts_with("bash-")));
}

#[gpui_kit::test]
fn correction_refusee_sous_bash_si_la_pr_a_bouge(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| cx.set_global(SousBash));
    tab_closed_during_check(cx, Language::French, Ending::MovedHead);
}

/// Le projet de la session, dans un vrai dépôt : posé avant [`prepare_link`].
struct ProjetReel(String);

impl gpui_kit::Global for ProjetReel {}

/// `/wt` : la correction part d'une copie du projet que git reconnaît, jamais d'un dossier qui
/// n'en a que le nom.
fn depuis_un_worktree(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (project, copy) = (root.join("inser"), root.join("inser.worktrees/essai"));
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git").current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"])
            .args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    };
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&copy).unwrap();
    git(&project, &["init", "-q"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "un"]);
    // D'abord un autre dépôt, sous le nom qu'aurait le worktree.
    git(&copy, &["init", "-q"]);
    let (original, other) = (project.display().to_string(), copy.display().to_string());
    cx.update(|cx| cx.set_global(ProjetReel(original.clone())));
    let (app, _view, _, kept) = prerempli(cx, language);
    app.mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(|_, _| {
        Box::pin(async { Ok(serde_json::json!({ "kind": "worktree", "branch": "main" })) })
    })));
    assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()), Some(original));
    app.store.update(cx, |s, cx| s.set_draft_project(inser_agents::store::DraftSlot::Primary, Some(other.clone()), cx));
    app.settle(cx);
    let response = feed(cx);
    let send = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
        app.settle(cx);
        cx.read(|cx| cx.global::<TestSources>().0.borrow().len())
    };
    assert_eq!(send(cx), 1, "refusée avant toute relecture");
    assert!(app.mock.calls_to("harness_start").is_empty());
    assert_eq!(cx.update(DraftsStore::global).read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    // Puis le vrai worktree, au même endroit.
    std::fs::remove_dir_all(&copy).unwrap();
    git(&project, &["worktree", "add", "-q", "-b", "wt/essai", &other]);
    assert_eq!(send(cx), 0, "relecture au clic");
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_start");
    assert_eq!(calls.len(), 1);
    assert_eq!((&calls[0]["repo"], &calls[0]["placement"]), (&other.into(), &"worktree".into()));
}

#[derive(PartialEq)]
enum Sonde { Simple, Echec, Retour, Remplacee }

fn sonde_dossier(cx: &mut gpui_kit::TestAppContext, language: Language, cas: Sonde) {
    use inser_agents::new_session::roots::{RootIdentity, RootHost, ProbeError};
    let echec = cas == Sonde::Echec;
    let (app, _view, _, mut kept) = prerempli(cx, language);
    let drafts = cx.update(DraftsStore::global);
    let original = app.store.read_with(cx, |s, _| s.draft_repo.clone().unwrap());
    let other = original.to_uppercase();
    assert_ne!(other, original);
    let choose = |cx: &mut gpui_kit::TestAppContext, path: Option<&String>| {
        let at = app.store.read_with(cx, |s, cx| crate::quick_start::project_options(&s.known_repos(cx), s.draft_repo.as_deref()).len());
        cx.update_window(app.window, |_, w, cx| w.click("project-chip", cx)).unwrap();
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            w.click(("project", at), cx);
        }).unwrap();
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| path.map(|p| vec![p.into()]));
        app.settle(cx);
    };
    let (tx, rx) = futures::channel::oneshot::channel();
    cx.update(|cx| cx.set_global(crate::quick_start::SondeTest(Some(rx).into())));
    choose(cx, Some(&other));
    assert!(cx.read(|cx| cx.global::<crate::quick_start::SondeTest>().0.borrow().is_none()));
    if matches!(cas, Sonde::Retour | Sonde::Remplacee) {
        app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
        app.settle(cx);
        app.store.update(cx, |s, cx| s.new_session(Some(original.clone()), cx));
        app.settle(cx);
        kept.text.insert_str(0, "Retouche\n");
        drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, kept.clone(), cx));
        app.settle(cx);
    }
    let response = feed(cx);
    cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    app.settle(cx);
    assert_eq!(cx.read(|cx| cx.global::<TestSources>().0.borrow().len()), 1, "aucune relecture sur l’ancien dossier");
    assert!(app.mock.calls_to("harness_start").is_empty());
    let probe = if echec { Err(ProbeError::Unreadable) } else { Ok(RootIdentity {
        host: RootHost::Local, canonical: other.clone(), file_id: None, repository: None,
    }) };
    if cas == Sonde::Remplacee { choose(cx, None); }
    tx.send(probe).unwrap();
    app.settle(cx);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    if echec {
        assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()), Some(original.clone()));
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("goal-refusal").label().unwrap().contains(tr("folder", "dossier")));
        }).unwrap();
    } else if cas != Sonde::Remplacee {
        assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()), Some(other));
        cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
        app.settle(cx);
        sans_depart(&app);
        assert_eq!(cx.read(|cx| cx.global::<TestSources>().0.borrow().len()), 1);
        choose(cx, Some(&original));
    }
    choose(cx, None);
    assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()), Some(original.clone()));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    app.settle(cx);
    assert!(cx.read(|cx| cx.global::<TestSources>().0.borrow().is_empty()));
    response.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_start");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["repo"], original);
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn dernier_credit(forge: &Lectures) -> DiscussionReport {
    let r = smol::block_on(read_discussions(
        forge, &ForgeTools::default(), &DiscussionRequest::new(report().key, None), 2_000,
    ));
    let calls = forge.appels.lock().unwrap();
    assert_eq!(calls.len(), 7);
    assert_eq!(calls.last().unwrap(), "user");
    assert_eq!(r.retry_after_ms, Some(122_000));
    assert!(r.merge.is_err() && r.threads.items.is_empty() && r.general.items.is_empty());
    r
}

fn selection_contradictoire(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, id) = prepared_tab(cx, language, false);
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    act(cx, FixAction::Back);
    act(cx, FixAction::Toggle(OPEN.into()));
    act(cx, FixAction::ToggleLog(UNIT.into()));
    let selection = |cx: &mut gpui_kit::TestAppContext| view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.selection.clone());
    let kept = selection(cx);
    let corrections = cx.update(PrCorrections::global);
    let draft = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone());
    let response = feed(cx);
    act(cx, FixAction::Reread);
    let other = smol::block_on(read_discussions(
        &Pages(Page::Compte, Default::default()), &ForgeTools::default(), &DiscussionRequest::new(report().key, None), 2_000,
    ));
    assert!(other.account_change().is_some());
    response.send((Ok(ci_at(HEAD)), Some(other))).unwrap();
    app.settle(cx);
    assert_eq!(selection(cx), kept);
    view.update(cx, |v, cx| {
        assert!(!v.fix_view_lines(0, true, cx).iter().any(|l| matches!(l.action, Some(FixAction::Prepare | FixAction::Validate))));
    });
    assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone()), draft);
    assert!(app.mock.calls_to("harness_send").is_empty());
    let read = feed(cx);
    act(cx, FixAction::Reread);
    read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(selection(cx), kept);
    act(cx, FixAction::Prepare);
    let retry = feed(cx);
    act(cx, FixAction::Validate);
    retry.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

fn aller_retour(cx: &mut gpui_kit::TestAppContext, language: Language, echec: bool) {
    let (app, view, _, kept) = prerempli(cx, language);
    let storage = cx.update(|cx| inser_agents::persist::storage(cx));
    for head in [NEXT, HEAD] {
        let reply = actualiser(cx, &view, false);
        if echec && head == NEXT { storage.set_failing(Some("disque plein")); }
        reply.send(head).unwrap();
        cx.run_until_parked();
        storage.set_failing(None);
        assert_eq!(view.read_with(cx, |v, cx| v.fix_key_now(0, cx).unwrap().1.head_sha), head);
        assert_eq!(app.store.read_with(cx, |s, cx| s.pr_links(SECOND, cx).unwrap().cached(&pr()).unwrap().head_sha.clone()),
            if echec { HEAD } else { head });
    }
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
    assert!(app.mock.calls_to("harness_send").is_empty());
    let drafts = cx.update(DraftsStore::global);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    preparation_neuve(cx, &app, &view, &kept);
    confirmer_debut(cx, &app, &kept);
}

fn recu(cx: &mut gpui_kit::TestAppContext, language: Language, automatic: bool) {
    use serde_json::json;
    use inser_agents::review::actions::ReviewActions;
    let (app, view, _, kept) = prefill_link(cx, language, automatic);
    let actions = cx.update(ReviewActions::global);
    let before = app.mock.calls_to("harness_journal").len();
    app.mock.set_override("harness_journal", Some(std::sync::Arc::new(move |params, mock| {
        if params["taskId"] == SECOND {
            if params["kind"] == "task.changes_published" {
                return Box::pin(futures::future::ready(Ok(json!([{
                    "seq":42, "tsMs":1234, "taskId":SECOND, "turn":null, "kind":"task.changes_published",
                    "payload":{"branch":"branche-13","commit":NEXT,"remote":"origin","files":["a.rs"],
                        "pullRequest":{"kind":"draft","url":"https://github.com/kev/app/pull/13"}}
                }]))));
            }
            if params["kind"] == "checkpoint.created" { return Box::pin(futures::future::pending()); }
        }
        mock.real_call("harness_journal", params)
    })));
    let _waiting = actions.update(cx, |a, cx| a.load(SECOND, cx));
    cx.run_until_parked();
    assert_eq!(app.mock.calls_to("harness_journal").len() - before, 4);
    assert_eq!(actions.read_with(cx, |a, _| a.slot(SECOND).published.as_ref().unwrap().seq), 42);
    // Le reçu est disponible, pas encore les checkpoints ni la vérification de Q.
    let forge = std::sync::Arc::new(Lectures { incident: Incident::Recu, appels: Default::default() });
    cx.update(|cx| cx.set_global(super::super::pr_link::TestForge(forge.clone())));
    view.update(cx, |v, cx| v.read_links(cx));
    cx.run_until_parked();
    assert_eq!(forge.appels.lock().unwrap().as_slice(), ["user"]);
    readable_forge(cx);
    envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_start").len(), usize::from(!automatic));
    assert!(app.mock.calls_to("harness_send").is_empty());
    if automatic {
        let drafts = cx.update(DraftsStore::global);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
        app.mock.set_override("harness_journal", None);
        view.update(cx, |v, cx| v.choose_link(snapshot(), LinkOrigin::Manual, cx));
        let mut fresh = kept.clone();
        fresh.text = fresh.text.replace("branche-12", "inser/task-c");
        preparation_neuve(cx, &app, &view, &fresh);
        confirmer_debut(cx, &app, &fresh);
    }
}

// Témoin distinct pour une nouvelle composition dont le texte peut changer.
fn preparation_neuve(cx: &mut gpui_kit::TestAppContext, app: &Fixture, view: &Entity<SessionPanelView>, kept: &Draft) {
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::default(), cx));
    app.settle(cx);
    actualiser(cx, view, false).send(HEAD).unwrap();
    cx.run_until_parked();
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, view, action);
    if view.update(cx, |v, cx| v.fix_view_lines(0, true, cx).iter().any(|l| l.action == Some(FixAction::Close))) {
        act(cx, FixAction::Close);
    }
    let sources = feed(cx);
    act(cx, FixAction::Open);
    sources.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    for action in [FixAction::Toggle(UNIT.into()), FixAction::Toggle(OPEN.into()), FixAction::Destination(true), FixAction::Prepare] {
        act(cx, action);
    }
    let verify = feed(cx);
    act(cx, FixAction::Validate);
    verify.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    drafts.update(cx, |d, cx| {
        let mut draft = d.draft(NEW_DRAFT);
        assert_eq!(draft.text, kept.text);
        draft.files.clone_from(&kept.files);
        d.set_draft(NEW_DRAFT, draft, cx);
    });
    app.settle(cx);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

fn confirmer_debut(cx: &mut gpui_kit::TestAppContext, app: &Fixture, kept: &Draft) {
    envoyer(app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_start");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["consigne"], kept.text);
    assert_eq!(calls[0]["attachments"][0]["content"], kept.files[0].content);
    assert!(app.mock.calls_to("harness_send").is_empty());
}

fn ci_sans_rejeu(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
    let (tx, rx) = futures::channel::oneshot::channel();
    let driver = Rc::new(Suivi("intermediaire".into(), std::cell::Cell::new(Some(rx))));
    view.update(cx, |v, cx| v.follow_checks_with(target.clone(), driver, cx));
    cx.run_until_parked();
    app.store.update(cx, |s, _| {
        assert_eq!(s.ci_reads(&s.ci_key(&target)), 1);
        s.observe_ci_head(&target, 1, NEXT);
        s.observe_ci_head(&target, 1, HEAD);
    });
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    act(cx, FixAction::Back);
    let read = feed(cx);
    act(cx, FixAction::Reread);
    read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    act(cx, FixAction::Prepare);
    let check = feed(cx);
    act(cx, FixAction::Validate);
    tx.send(()).unwrap();
    cx.run_until_parked();
    check.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

fn report_contradictoire(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    let read = feed(cx);
    act(cx, FixAction::Validate);
    read.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    app.settle(cx);
    let read = feed(cx);
    actualiser(cx, &view, true).send(NEXT).unwrap();
    cx.run_until_parked();
    let kept = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.carry.clone().unwrap());
    assert_eq!(kept.len(), 2);
    let mut other = report_at(NEXT);
    other.merge = Err(inser_core::session_panel::pr_discussions::Gap::AccountChanged("autre".into()));
    read.send((Ok(ci_at(NEXT)), Some(other))).unwrap();
    app.settle(cx);
    assert_eq!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.carry.clone()), Some(kept));
    assert!(app.mock.calls_to("harness_send").is_empty());
    let read = feed(cx);
    act(cx, FixAction::Reread);
    read.send((Ok(ci_at(NEXT)), Some(report_at(NEXT)))).unwrap();
    app.settle(cx);
    act(cx, FixAction::Prepare);
    let verify = feed(cx);
    act(cx, FixAction::Validate);
    verify.send((Ok(ci_at(NEXT)), Some(report_at(NEXT)))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

struct LectureSuspendue(std::sync::Mutex<Option<futures::channel::oneshot::Receiver<()>>>);

impl inser_core::session_panel::pr_link::ForgeRunner for LectureSuspendue {
    fn exec<'a, 'b, 'c>(&'a self, request: &'b inser_core::backend::ExecRequest)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where 'a: 'c, 'b: 'c, Self: 'c {
        Box::pin(async move {
            let path = request.args.last().unwrap();
            if path.contains("comments?") {
                let gate = self.0.lock().unwrap().take().unwrap();
                gate.await.unwrap();
            }
            let before = self.0.lock().unwrap().is_some() && path == "repos/kev/app/pulls/12";
            Pages(if before { Page::AttenteCi } else { Page::Stable }, Default::default()).exec(request).await
        })
    }
}

fn discussions_sans_rejeu(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, window, view, _) = prepared_tab(cx, language, false);
    let (tx, rx) = futures::channel::oneshot::channel();
    let forge = std::sync::Arc::new(LectureSuspendue(std::sync::Mutex::new(Some(rx))));
    cx.update(|cx| cx.set_global(super::super::pr_link::TestForge(forge.clone())));
    action_visible(cx, &view, FixAction::Validate);
    cx.run_until_parked();
    assert!(forge.0.lock().unwrap().is_none());
    readable_forge(cx);
    autre_selection(cx, &app, window, &view, false);
    let check = feed(cx);
    action_visible(cx, &view, FixAction::Validate);
    tx.send(()).unwrap();
    app.settle(cx);
    assert!(app.mock.calls_to("harness_send").is_empty());
    check.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

fn sans_depart(app: &Fixture) {
    assert!(app.mock.calls_to("harness_send").is_empty());
    assert!(app.mock.calls_to("harness_start").is_empty());
}

fn bloquee(cx: &mut gpui_kit::TestAppContext, view: &Entity<SessionPanelView>) {
    view.update(cx, |v, cx| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        let before = (fix.selection.clone(), fix.proposal.clone(), fix.choosing);
        let lines = v.fix_view_lines(0, true, cx);
        for action in [FixAction::Prepare, FixAction::Review, FixAction::Validate] {
            v.fix_action(0, action.clone(), cx);
            let fix = &v.card.as_ref().unwrap().link.correction;
            assert_eq!((fix.selection.clone(), fix.proposal.clone(), fix.choosing), before, "{action:?}");
            assert!(fix.attempt.is_none(), "{action:?}");
            assert!(!lines.iter().any(|l| l.action.as_ref() == Some(&action)), "{action:?}");
        }
    });
}

fn refus_rest(page: Page) -> DiscussionReport {
    smol::block_on(read_discussions(
        &Pages(page, Default::default()),
        &ForgeTools::default(), &DiscussionRequest::new(report().key, None), 2_000,
    ))
}

fn lecture_entrelacee(cx: &mut gpui_kit::TestAppContext, language: Language, new_session: bool, changement: bool, page: Page) {
    let (app, window, view, id) = prepared_tab(cx, language, new_session);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.load(cx));
    let corrections = cx.update(PrCorrections::global);
    let draft = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone());
    let act = |cx: &mut gpui_kit::TestAppContext, action| bouton(cx, window, &view, action);
    if changement {
        act(cx, FixAction::Back);
        act(cx, FixAction::Toggle(OPEN.into()));
        act(cx, FixAction::ToggleLog(UNIT.into()));
    }
    let read = feed(cx);
    act(cx, FixAction::Reread);
    read.discussions.send(Some(refus_rest(page))).unwrap();
    cx.run_until_parked();
    bloquee(cx, &view);
    read.ci.send(Ok(ci_at(HEAD))).unwrap();
    app.settle(cx);
    bloquee(cx, &view);
    if !changement {
        act(cx, FixAction::Back);
        bloquee(cx, &view);
    }
    assert_eq!(corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.clone()), draft);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), Draft::default());
    sans_depart(&app);
    let fresh = feed(cx);
    act(cx, FixAction::Reread);
    fresh.send((Ok(ci_at(HEAD)), Some(if changement { refus_rest(Page::Refus) } else { report() }))).unwrap();
    app.settle(cx);
    act(cx, FixAction::Prepare);
    let p = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal);
    assert_eq!(p.intent(), draft.intent());
    if changement {
        assert_eq!(p.items.len(), 1);
        assert!(p.items[0].text.is_none());
    }
    sans_depart(&app);
    let check = feed(cx);
    act(cx, FixAction::Validate);
    check.send((Ok(ci_at(HEAD)), Some(if changement { refus_rest(Page::Refus) } else { report() }))).unwrap();
    app.settle(cx);
    if new_session {
        sans_depart(&app);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), p.outgoing());
        envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
    }
    assert_eq!(app.mock.calls_to("harness_send").len(), usize::from(!new_session));
    assert_eq!(app.mock.calls_to("harness_start").len(), usize::from(new_session));
}

fn report_apres_refus(cx: &mut gpui_kit::TestAppContext, language: Language, compte: bool) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    act(cx, FixAction::Discard);
    act(cx, FixAction::ToggleLog(UNIT.into()));
    let read = feed(cx);
    act(cx, FixAction::Reread);
    let mut ci = ci_at(HEAD);
    if !compte {
        ci.revisions[0].complete = false;
        ci.revisions[0].checks.clear();
    }
    let mut other = report();
    if compte { other.merge = Err(inser_core::session_panel::pr_discussions::Gap::AccountChanged("autre".into())); }
    read.send((Ok(ci), Some(other))).unwrap();
    app.settle(cx);
    let moved = feed(cx);
    act(cx, FixAction::Reread);
    moved.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    app.settle(cx);
    let next = feed(cx);
    actualiser(cx, &view, true).send(NEXT).unwrap();
    cx.run_until_parked();
    let mut retry = ci_at(NEXT);
    retry.revisions[0].checks[0].id = 20;
    next.send((Ok(retry.clone()), Some(report_at(NEXT)))).unwrap();
    app.settle(cx);
    view.read_with(cx, |v, _| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert!(fix.gone.is_empty(), "{:?}", fix.gone);
        let s = fix.selection.as_ref().unwrap();
        assert_eq!(s.len(), 2);
        assert!(s.is_chosen("check:run:15368:unit#20") && !s.log_kept("check:run:15368:unit#20"));
    });
    sans_depart(&app);
    act(cx, FixAction::Prepare);
    let check = feed(cx);
    act(cx, FixAction::Validate);
    check.send((Ok(retry), Some(report_at(NEXT)))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn ci_aller_retour(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    act(cx, FixAction::Back);
    let read = feed(cx);
    act(cx, FixAction::Reread);
    let mut ci = ci_at(NEXT);
    ci.head = Some(HEAD.into());
    read.ci.send(Ok(ci)).unwrap();
    cx.run_until_parked();
    read.discussions.send(Some(report())).unwrap();
    app.settle(cx);
    view.read_with(cx, |v, _| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert_eq!(fix.moved, Some((HEAD.into(), Some(NEXT.into()))));
        assert_eq!(fix.selection.as_ref().unwrap().len(), 2);
    });
    bloquee(cx, &view);
    let fresh = feed(cx);
    actualiser(cx, &view, true).send(HEAD).unwrap();
    cx.run_until_parked();
    fresh.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    act(cx, FixAction::Prepare);
    sans_depart(&app);
    let verify = feed(cx);
    act(cx, FixAction::Validate);
    verify.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn retrait_apres_refus(cx: &mut gpui_kit::TestAppContext, language: Language, retirer: bool) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    act(cx, FixAction::Back);
    let read = feed(cx);
    act(cx, FixAction::Reread);
    read.send((Ok(ci_at(HEAD)), Some(refus_rest(Page::Refus)))).unwrap();
    app.settle(cx);
    bloquee(cx, &view);
    if retirer { act(cx, FixAction::Toggle(OPEN.into())); }
    let read = feed(cx);
    act(cx, FixAction::Reread);
    let mut fresh = report();
    fresh.threads.items[0].resolved = !retirer;
    read.send((Ok(ci_at(HEAD)), Some(fresh.clone()))).unwrap();
    app.settle(cx);
    view.read_with(cx, |v, _| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        assert_eq!(fix.gone.is_empty(), retirer);
        assert_eq!(fix.selection.as_ref().unwrap().len(), 1);
        assert!(!fix.selection.as_ref().unwrap().is_chosen(OPEN));
    });
    act(cx, FixAction::Prepare);
    sans_depart(&app);
    let verify = feed(cx);
    act(cx, FixAction::Validate);
    verify.send((Ok(ci_at(HEAD)), Some(fresh))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn lecture_autre_epoque(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, window, view, _) = prepared_tab(cx, language, false);
    let old = feed(cx);
    action_visible(cx, &view, FixAction::Reread);
    let serial = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.serial);
    app.store.update(cx, |s, cx| {
        s.epoch += 1;
        cx.notify();
    });
    autre_selection(cx, &app, window, &view, false);
    // Même numéro de lecture sur la nouvelle fiche.
    for _ in 0..serial {
        let fresh = feed(cx);
        action_visible(cx, &view, FixAction::Reread);
        fresh.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
    }
    assert_eq!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.serial), serial);
    old.send((Ok(ci_at(NEXT)), Some(refus_rest(Page::Masque)))).unwrap();
    app.settle(cx);
    sans_depart(&app);
    let verify = feed(cx);
    action_visible(cx, &view, FixAction::Validate);
    verify.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn ci_interrompue(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let forge = std::sync::Arc::new(Pages(Page::Interrompue, Default::default()));
    cx.update(|cx| cx.set_global(super::super::pr_link::TestForge(forge.clone())));
    action_visible(cx, &view, FixAction::Back);
    action_visible(cx, &view, FixAction::Toggle(UNIT.into()));
    action_visible(cx, &view, FixAction::Reread);
    app.settle(cx);
    assert!(forge.1.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.moved.clone()), Some((HEAD.into(), None)));
    bloquee(cx, &view);
    sans_depart(&app);
}

fn report_incomplet(cx: &mut gpui_kit::TestAppContext, language: Language, retrait: bool) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    act(cx, FixAction::Back);
    act(cx, FixAction::ToggleLog(UNIT.into()));
    let moved = feed(cx);
    act(cx, FixAction::Reread);
    moved.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    app.settle(cx);
    let next = feed(cx);
    actualiser(cx, &view, true).send(NEXT).unwrap();
    cx.run_until_parked();
    let mut ci = ci_at(NEXT);
    ci.revisions[0].checks[0].id = 20;
    let mut partial = ci.clone();
    let mut discussions = report_at(NEXT);
    if retrait {
        discussions.threads = Source::default();
    } else {
        partial.revisions.clear();
    }
    next.send((Ok(partial), Some(discussions.clone()))).unwrap();
    app.settle(cx);
    bloquee(cx, &view);
    if retrait {
        act(cx, FixAction::Toggle(OPEN.into()));
    } else {
        view.update(cx, |v, cx| {
            let lines = v.fix_view_lines(0, true, cx);
            assert!(lines.iter().any(|l| l.text() == "unit" && l.role == FixRole::CheckBox(true)));
        });
        let retry = feed(cx);
        act(cx, FixAction::Reread);
        retry.send((Ok(ci.clone()), Some(discussions.clone()))).unwrap();
        app.settle(cx);
    }
    act(cx, FixAction::Prepare);
    let p = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal);
    assert_eq!(p.items.len(), if retrait { 1 } else { 2 });
    assert_eq!(p.items[0].id, "check:run:15368:unit#20");
    assert!(p.items[0].text.is_none());
    sans_depart(&app);
    let verify = feed(cx);
    act(cx, FixAction::Validate);
    verify.send((Ok(ci), Some(discussions))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn clic_ancienne_lecture(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, window, view, _) = prepared_tab(cx, language, false);
    let verify = feed(cx);
    let click = view.update(cx, |v, cx| {
        let lines = v.fix_view_lines(0, true, cx);
        let action = lines.into_iter().find(|l| l.action == Some(FixAction::Validate)).unwrap().action;
        v.fix_click(0, action, cx)
    });
    cx.update_window(window, |_, w, cx| {
        // La même clé revient avant le prochain rendu. L'ancien bouton ne vaut
        // pas confirmation des sources nouvellement admises.
        view.update(cx, |v, cx| {
            let key = v.fix_key_now(0, cx).unwrap().1;
            let fix = &mut v.card.as_mut().unwrap().link.correction;
            fix.serial += 1;
            let serial = fix.serial;
            assert!(v.apply_fix_read(v.link_serial, serial, 0, key, Ok((Ok(ci_at(HEAD)), Some(report()))), cx));
        });
        click(&Default::default(), w, cx);
    }).unwrap();
    assert_eq!(cx.read(|cx| cx.global::<TestSources>().0.borrow().len()), 1);
    sans_depart(&app);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("agents-sp-fix-0-validate", cx);
    }).unwrap();
    verify.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn demande_incomplete(cx: &mut gpui_kit::TestAppContext, language: Language) {
    let (app, _, view, _) = prepared_tab(cx, language, false);
    let act = |cx: &mut gpui_kit::TestAppContext, action| action_visible(cx, &view, action);
    let proposal = |cx: &mut gpui_kit::TestAppContext| view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal);
    let kept = proposal(cx);
    let partial = feed(cx);
    act(cx, FixAction::Reread);
    partial.send((Ok(ci_at(HEAD)), None)).unwrap();
    app.settle(cx);
    bloquee(cx, &view);
    view.update(cx, |v, cx| {
        let lines = v.fix_view_lines(0, true, cx);
        assert!(lines.iter().any(|l| l.role == FixRole::Status && l.label.contains(tr("Read again", "Relis"))));
    });
    let fresh = feed(cx);
    act(cx, FixAction::Reread);
    fresh.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(proposal(cx), kept);
    sans_depart(&app);
    let check = feed(cx);
    act(cx, FixAction::Validate);
    check.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
}

fn bouton(cx: &mut gpui_kit::TestAppContext, window: gpui_kit::AnyWindowHandle, view: &Entity<SessionPanelView>, action: FixAction) {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let id = view.update(cx, |v, cx| {
            let lines = v.fix_view_lines(0, true, cx);
            lines.iter().find(|l| l.action.as_ref() == Some(&action))
                .unwrap_or_else(|| panic!("{action:?} absent de {:?}", ids(&lines))).id.clone()
        });
        w.click(gpui_kit::ElementId::Name(id.into()), cx);
    }).unwrap();
    cx.run_until_parked();
}

#[derive(PartialEq)]
enum Choix { Abandon, Journal, Homonyme }

fn choix_reporte(cx: &mut gpui_kit::TestAppContext, language: Language, choix: Choix) {
    use super::super::pr_link::TestForge;
    const NOUVEAU: &str = "check:run:15368:unit#20";
    let (app, window, view, _) = prepared_tab(cx, language, false);
    let clic = |cx: &mut gpui_kit::TestAppContext, action| bouton(cx, window, &view, action);
    clic(cx, FixAction::Back);
    clic(cx, FixAction::ToggleLog(UNIT.into()));
    let moved = feed(cx);
    clic(cx, FixAction::Reread);
    moved.send((Ok(ci_at(NEXT)), Some(report()))).unwrap();
    app.settle(cx);
    let next = feed(cx);
    let (tx, rx) = futures::channel::oneshot::channel();
    cx.update(|cx| cx.set_global(TestForge(std::sync::Arc::new(LecturePr(std::sync::Mutex::new(Some(rx)))))));
    clic(cx, FixAction::Refresh);
    readable_forge(cx);
    tx.send(NEXT).unwrap();
    cx.run_until_parked();
    let mut ci = ci_at(NEXT);
    ci.revisions[0].checks[0].id = 20;
    let mut first = ci.clone();
    if choix == Choix::Abandon { first.revisions.clear(); }
    next.send((Ok(first), Some(report_at(NEXT)))).unwrap();
    app.settle(cx);
    match choix {
        Choix::Abandon => clic(cx, FixAction::Discard),
        Choix::Journal => clic(cx, FixAction::Toggle(NOUVEAU.into())),
        Choix::Homonyme => ci.revisions[0].checks[0].app_id = Some(999),
    }
    let retry = feed(cx);
    clic(cx, FixAction::Reread);
    retry.send((Ok(ci.clone()), Some(report_at(NEXT)))).unwrap();
    app.settle(cx);
    if choix == Choix::Journal { clic(cx, FixAction::Toggle(NOUVEAU.into())); }
    view.read_with(cx, |v, _| {
        let fix = &v.card.as_ref().unwrap().link.correction;
        let s = fix.selection.as_ref().unwrap();
        assert!(s.is_chosen(OPEN));
        assert!(!s.is_chosen("check:run:999:unit#20"));
        if choix != Choix::Homonyme {
            assert!(s.is_chosen(NOUVEAU));
            assert!(!s.log_kept(NOUVEAU));
        }
    });
    sans_depart(&app);
    clic(cx, FixAction::Prepare);
    let p = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal);
    assert_eq!(p.items.len(), if choix == Choix::Homonyme { 1 } else { 2 });
    assert!(p.items.iter().all(|i| i.kind != QuoteKind::Check || (i.id == NOUVEAU && i.text.is_none())));
    let verify = feed(cx);
    clic(cx, FixAction::Validate);
    verify.send((Ok(ci), Some(report_at(NEXT)))).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 1);
    assert!(app.mock.calls_to("harness_start").is_empty());
}

fn relire_et_preparer(cx: &mut gpui_kit::TestAppContext, window: gpui_kit::AnyWindowHandle, view: &Entity<SessionPanelView>) {
    bouton(cx, window, view, FixAction::Back);
    view.update(cx, |v, cx| {
        let lines = v.fix_view_lines(0, true, cx);
        assert!(!lines.iter().any(|l| l.action == Some(FixAction::Prepare)), "ancienne lecture réutilisée");
    });
    let read = feed(cx);
    bouton(cx, window, view, FixAction::Reread);
    read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    cx.run_until_parked();
    bouton(cx, window, view, FixAction::Prepare);
}

fn confirmer_apres_signal(cx: &mut gpui_kit::TestAppContext, app: &Fixture, window: gpui_kit::AnyWindowHandle,
    view: &Entity<SessionPanelView>, refus: bool, nouvelle: bool)
{
    cx.update(PrCorrections::global).update(cx, |c, _| c.set_rechecker(rechecker()));
    let avant = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal);
    let choix = |cx: &mut gpui_kit::TestAppContext| view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.selection.clone());
    let initial = choix(cx);
    assert!(initial.as_ref().is_some_and(|s| s.len() == 2));
    let valider = |cx: &mut gpui_kit::TestAppContext| {
        let reply = feed(cx);
        bouton(cx, window, view, FixAction::Validate);
        reply.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
    };
    if refus {
        valider(cx);
        if nouvelle {
            assert_eq!(cx.update(DraftsStore::global).read_with(cx, |d, _| d.draft(NEW_DRAFT)), Draft::default());
        }
        sans_depart(app);
        let r = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap());
        assert!(matches!(r.stage, Stage::Refused { .. }), "{:?}", r.stage);
        assert_eq!(r.proposal.outgoing(), avant.outgoing());
        assert_eq!(choix(cx), initial);
        relire_et_preparer(cx, window, view);
        assert_eq!(view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal.outgoing()), avant.outgoing());
    }
    sans_depart(app);
    valider(cx);
    if nouvelle {
        sans_depart(app);
        envoyer(app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
    }
    assert_eq!(app.mock.calls_to("harness_send").len(), usize::from(!nouvelle));
    assert_eq!(app.mock.calls_to("harness_start").len(), usize::from(nouvelle));
    let calls = app.mock.calls_to(if nouvelle { "harness_start" } else { "harness_send" });
    assert_eq!(calls[0]["consigne"], avant.outgoing());
}

#[derive(Clone, Copy, PartialEq)]
enum Pile { Active, Liste, Ci, Compte, Autre, Apercu, Attente, Ancienne, Tete, Identite, Legere, Stable }

struct LecturePile {
    runner: pr_ci::ForgeDouble,
    attente: std::sync::Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
}

impl inser_core::session_panel::pr_link::ForgeRunner for LecturePile {
    fn exec<'a, 'b, 'c>(&'a self, req: &'b inser_core::backend::ExecRequest)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
    where 'a: 'c, 'b: 'c, Self: 'c {
        Box::pin(async move {
            if req.args.last().unwrap().contains("pulls?state=open") {
                let gate = self.attente.lock().unwrap().take();
                if let Some(gate) = gate { gate.await.unwrap(); }
            }
            self.runner.exec(req).await
        })
    }
}

fn pile(cx: &mut gpui_kit::TestAppContext, language: Language, cas: Pile, nouvelle: bool) {
    use std::sync::{Arc, Mutex};
    use super::super::pr_stack::{StackCards, StackUiAction};
    use inser_core::session_panel::pr_stack::GhStackForge;
    use serde_json::json;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = calls.clone();
    let runner = pr_ci::ForgeDouble(Arc::new(move |req| {
        let path = req.args.last().unwrap().as_str();
        let mut calls = log.lock().unwrap();
        calls.push(path.to_string());
        let n = calls.iter().filter(|s| *s == path).count();
        let repo = json!({"name":"app","owner":{"login":"kev"}});
        let pull = |number, sha: &str| json!({"number":number,"state":"open","draft":false,
            "base":{"ref":"main","sha":NEXT,"repo":repo},"head":{"ref":"inser/task-c","sha":sha,"repo":repo}});
        let value = match path {
            "user" => json!({"login":if matches!(cas, Pile::Compte | Pile::Apercu) && n == 1 { "autre" } else { "synth-user" }}),
            "repos/kev/app" => json!({"default_branch":"main"}),
            "repos/kev/app/pulls/12" => pull(12, if matches!(cas, Pile::Active | Pile::Attente) && n == 1 || cas == Pile::Ci && n == 2 { NEXT } else { HEAD }),
            p if p.contains("pulls?state=open") => json!([pull(12, if matches!(cas, Pile::Liste | Pile::Ancienne) { NEXT } else { HEAD }),pull(13, NEXT)]),
            p if p.contains("check-runs") => json!({"check_runs":[],"total_count":0}),
            p if p.contains("status?") => json!({"sha":if p.contains(NEXT) { NEXT } else { HEAD },"statuses":[],"total_count":0}),
            "repos/kev/app/branches/main" => json!({"protected":false}),
            p if p.contains("/rules/branches/") => json!([]),
            _ => panic!("lecture de pile imprévue {path}"),
        };
        inser_core::backend::ExecOutput {
            stdout: value.to_string().into_bytes(), stderr: vec![], code: Some(0), timed_out: false, cancelled: false,
        }
    }));
    let (release, gate) = futures::channel::oneshot::channel();
    let runner = LecturePile { runner, attente: Mutex::new(matches!(cas, Pile::Attente | Pile::Ancienne).then_some(gate)) };
    cx.update(|cx| cx.default_global::<StackCards>().forge = Some(Arc::new(GhStackForge::with_runner(Arc::new(runner), ForgeTools::default()))));
    let after = matches!(cas, Pile::Tete | Pile::Identite | Pile::Legere | Pile::Stable);
    let data = (after || cas == Pile::Apercu).then(|| tempfile::tempdir().unwrap());
    let liaison = data.as_ref().map_or(Liaison::Manuelle, |d| Liaison::Durable(inser_agents::persist::Storage::dir(d.path())));
    let (app, window, view, _) = prepare_link(cx, language, nouvelle, liaison);
    if after {
        use inser_agents::harness::TaskState;
        cx.simulate_window_resize(window, gpui_kit::size(px(1500.), px(1700.)));
        if nouvelle {
            cx.update(PrCorrections::global).update(cx, |c, _| c.set_rechecker(rechecker()));
        } else {
            app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().state = TaskState::Running);
        }
        let text = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal.outgoing());
        let reply = feed(cx);
        bouton(cx, window, &view, FixAction::Validate);
        reply.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        let start = nouvelle.then(|| envoyer(&app, cx));
        sans_depart(&app);
        view.update(cx, |v, cx| {
            let report = v.card.as_mut().unwrap().link.report.as_mut().unwrap();
            let Lookup::Found(snapshot) = &mut report.links[0].1 else { unreachable!() };
            snapshot.base_sha = Some(NEXT.into());
            v.apercu_sur_double(cx);
        });
        cx.run_until_parked();
        let counts = view.update(cx, |v, _| v.reponse_apercu(
            if cas == Pile::Tete { NEXT } else { HEAD },
            if cas == Pile::Legere { NEXT } else { HEAD },
            if cas == Pile::Identite { "autre" } else { "synth-user" },
        ));
        let click = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click(id, cx);
            }).unwrap();
            app.settle(cx);
        };
        click(cx, "agents-sp-squash-0-review");
        assert_eq!(counts(), (1, 0, 0), "après la pile {:?}", calls.lock().unwrap());
        assert_eq!(calls.lock().unwrap().iter().filter(|s| s.ends_with("/pulls/12")).count(), 3);
        if matches!(cas, Pile::Legere | Pile::Stable) {
            click(cx, "agents-sp-squash-0-check-head");
            click(cx, "agents-sp-squash-0-cancel");
            assert_eq!(counts(), (1, 1, 0));
        }
        if let Some(start) = start {
            start.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        } else {
            app.store.update(cx, |s, cx| {
                s.tasks.get_mut(SECOND).unwrap().state = TaskState::Idle;
                s.resume_queue(SECOND, cx);
            });
        }
        app.settle(cx);
        if cas == Pile::Stable {
            let sent = app.mock.calls_to("harness_send");
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["consigne"], text);
        } else {
            sans_depart(&app);
            assert!(app.mock.calls_to("harness_resume").is_empty());
            if nouvelle {
                assert_eq!(cx.update(DraftsStore::global).read_with(cx, |d, _| d.draft(NEW_DRAFT).text), text);
            } else {
                app.store.read_with(cx, |s, _| {
                    assert!(!s.echoes.contains_key(SECOND));
                    let m = &s.queues[SECOND].items[0];
                    assert_eq!(m.text, text);
                    assert!(m.reason.is_some());
                });
            }
        }
        return;
    }
    if cas == Pile::Apercu {
        view.update(cx, |v, cx| v.apercu_sur_double(cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| v.lire_apercu_sur_double(cx));
        cx.run_until_parked();
    } else {
        let pile = |cx: &mut gpui_kit::TestAppContext, action| {
            view.update(cx, |v, cx| {
                let active = v.card.as_ref().unwrap().link.resolution().active[0].clone();
                let (key, step, _) = v.pr_stack_lines(0, &active, cx).unwrap();
                v.pr_stack_action(&key, step, action, cx);
            });
            cx.run_until_parked();
        };
        pile(cx, StackUiAction::Open);
        if cas == Pile::Compte { pile(cx, StackUiAction::Reread); }
        pile(cx, StackUiAction::Close);
        if matches!(cas, Pile::Attente | Pile::Ancienne) {
            assert_eq!(calls.lock().unwrap().len(), 3);
            if cas == Pile::Ancienne {
                app.store.update(cx, |s, _| s.epoch += 1);
                autre_selection(cx, &app, window, &view, false);
            } else {
                confirmer_apres_signal(cx, &app, window, &view, true, false);
            }
            release.send(()).unwrap();
            app.settle(cx);
            if cas == Pile::Attente { return; }
        }
    }
    app.settle(cx);
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.first().map(String::as_str), Some("user"));
        if cas != Pile::Apercu {
            assert_eq!(calls.iter().filter(|s| s.ends_with("/pulls/12")).count(), 3, "{calls:?}");
        }
    }
    confirmer_apres_signal(cx, &app, window, &view, !matches!(cas, Pile::Autre | Pile::Ancienne), nouvelle);
}

fn colonne(cx: &mut gpui_kit::TestAppContext, language: Language, nouvelle: bool, encore: bool) {
    let (app, window, view, _) = prepared_tab(cx, language, nouvelle);
    let target = CiTarget::new(&pr(), "synth-user", HEAD).unwrap();
    let (tx, rx) = futures::channel::oneshot::channel();
    let driver = Rc::new(Suivi("intermediaire".into(), std::cell::Cell::new(Some(rx))));
    let other = app.store.update(cx, |s, cx| s.follow_ci_for(Some(FIRST), target.clone(), driver.clone(), cx));
    view.update(cx, |v, cx| v.follow_checks_with(target.clone(), driver, cx));
    cx.run_until_parked();
    let signal = |cx: &mut gpui_kit::TestAppContext| app.store.update(cx, |s, _| {
        assert_eq!(s.ci_reads(other.key()), 1);
        s.observe_ci_head(&target, 1, NEXT);
        s.observe_ci_head(&target, 1, HEAD);
    });
    signal(cx);
    relire_et_preparer(cx, window, &view);
    for width in [900., 1300.] {
        cx.simulate_window_resize(window, gpui_kit::size(px(width), px(800.)));
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.card.as_ref().unwrap().ci.follow.is_some()), width == 1300.);
        if encore && width == 900. { signal(cx); }
    }
    tx.send(()).unwrap();
    app.settle(cx);
    confirmer_apres_signal(cx, &app, window, &view, encore, nouvelle);
}

#[derive(PartialEq)]
enum Reprise { Lien, Epoque, Piece, Retouche, Dossier, Profil, Sauvegarde }

fn reprendre(cx: &mut gpui_kit::TestAppContext, language: Language, cas: Reprise) {
    let (app, view, id, mut kept) = prerempli(cx, language);
    let drafts = cx.update(DraftsStore::global);
    kept.text.insert_str(0, "Retouche privée\n");
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, kept.clone(), cx));
    app.store.update(cx, |s, cx| {
        if cas == Reprise::Epoque {
            s.disconnect(cx);
            s.connect(cx).detach();
        } else {
            s.unlink_pr(SECOND, &pr(), cx).unwrap();
            s.choose_pr(SECOND, &snapshot(), LinkOrigin::Manual, cx).unwrap();
        }
    });
    app.settle(cx);
    let refus = |cx: &mut gpui_kit::TestAppContext| {
        envoyer(&app, cx).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        sans_depart(&app);
        assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT)), kept);
    };
    refus(cx);
    if matches!(cas, Reprise::Dossier | Reprise::Profil | Reprise::Sauvegarde) {
        let late = relire_brouillon(cx, &app);
        let project = app.store.read_with(cx, |s, _| s.draft_repo.clone());
        let rpc = app.store.read_with(cx, |s, _| s.rpc_protocol);
        if cas == Reprise::Sauvegarde {
            let storage = cx.update(|cx| inser_agents::persist::storage(cx));
            let changed = actualiser(cx, &view, false);
            storage.set_failing(Some("disque plein"));
            changed.send(NEXT).unwrap();
            cx.run_until_parked();
            storage.set_failing(None);
            assert_eq!(app.store.read_with(cx, |s, cx| s.pr_links(SECOND, cx).unwrap().cached(&pr()).unwrap().head_sha.clone()), HEAD);
        } else {
            app.store.update(cx, |s, cx| {
                if cas == Reprise::Profil { s.rpc_protocol = Some(1); }
                else { s.set_draft_project(inser_agents::store::DraftSlot::Primary, Some("/autre".into()), cx); }
            });
        }
        late.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        app.store.update(cx, |s, cx| {
            s.rpc_protocol = rpc;
            s.set_draft_project(inser_agents::store::DraftSlot::Primary, project, cx);
        });
        if cas == Reprise::Sauvegarde { actualiser(cx, &view, false).send(HEAD).unwrap(); }
        app.settle(cx);
        refus(cx);
    }
    if matches!(cas, Reprise::Retouche | Reprise::Piece) {
        let late = relire_brouillon(cx, &app);
        let batch = drafts.update(cx, |d, cx| {
            if cas == Reprise::Piece { return Some(d.begin_attachment_read(NEW_DRAFT, cx)); }
            let mut changed = kept.clone();
            changed.text.push('!');
            d.set_draft(NEW_DRAFT, changed, cx);
            d.set_draft(NEW_DRAFT, kept.clone(), cx);
            None
        });
        late.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        if let Some(batch) = batch {
            drafts.update(cx, |d, cx| assert_eq!(d.finish_attachment_read(batch, cx).as_deref(), Some(NEW_DRAFT)));
            app.settle(cx);
        }
        refus(cx);
    }
    relire_brouillon(cx, &app).send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    sans_depart(&app);
    drafts.read_with(cx, |d, _| {
        assert_eq!(d.correction_id(NEW_DRAFT), Some(id.as_str()));
        assert_eq!(d.draft(NEW_DRAFT), kept);
    });
    confirmer_debut(cx, &app, &kept);
}

fn relire_brouillon(cx: &mut gpui_kit::TestAppContext, app: &Fixture) -> Replies {
    let reply = feed(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        w.click("correction-resume", cx);
    }).unwrap();
    app.settle(cx);
    assert!(cx.read(|cx| cx.global::<TestSources>().0.borrow().is_empty()));
    reply
}

#[derive(PartialEq)]
enum Changement { Moteur, Compte, Implicite, Placement, Mode, Workers }

fn destinataire(cx: &mut gpui_kit::TestAppContext, language: Language, changement: Changement) {
    use inser_agents::harness::{PermissionMode, Placement};
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let corrections = cx.update(PrCorrections::global);
    let original = corrections.read_with(cx, |c, _| c.ledger.record(&id).unwrap().proposal.outgoing());
    app.store.update(cx, |s, _| {
        s.engine_switch_protocol = Some(1);
        if changement == Changement::Workers {
            s.tasks.get_mut(SECOND).unwrap().state = inser_agents::harness::TaskState::Closed;
            s.meta.entry(SECOND.into()).or_default().placement = Some(Placement::Worktree);
            s.workers_protocol = Some(1);
        }
        if changement == Changement::Implicite {
            s.tasks.get_mut(SECOND).unwrap().account = None;
            compte(s, true);
        }
    });
    let pending = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    cx.update_window(app.window, |_, _, cx| app.store.update(cx, |s, cx| {
        let moteur = s.tasks[SECOND].engine.clone();
        let other = if moteur == "codex" { "claude" } else { "codex" };
        match changement {
            Changement::Moteur => s.choose_engine(SECOND, other, None, Default::default(), cx),
            Changement::Compte => s.choose_engine(SECOND, &moteur, Some("perso"), Default::default(), cx),
            Changement::Implicite => compte(s, false),
            Changement::Placement => s.meta.entry(SECOND.into()).or_default().placement = Some(Placement::Worktree),
            Changement::Mode => {
                let mode = if s.meta[SECOND].mode == Some(PermissionMode::Plan) { PermissionMode::Auto } else { PermissionMode::Plan };
                s.choose_mode(SECOND, mode, cx);
                assert_eq!(s.mode_choice.get(SECOND), Some(&mode));
            }
            Changement::Workers => inser_agents::defaults::TaskDefaultsStore::global(cx)
                .update(cx, |d, _| d.defaults.workers = !d.defaults.workers),
        }
    })).unwrap();
    app.settle(cx);
    pending.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    sans_depart(&app);
    assert!(app.mock.calls_to("harness_resume").is_empty());
    assert!(app.store.read_with(cx, |s, _| !s.echoes.contains_key(SECOND) && s.queues.get(SECOND).is_none_or(|q| q.items.is_empty())));
    corrections.read_with(cx, |c, _| {
        let r = c.ledger.record(&id).unwrap();
        assert_eq!(r.proposal.outgoing(), original);
        assert!(matches!(r.stage, Stage::Refused { .. }));
    });
    app.store.update(cx, |s, cx| {
        let engine = s.tasks[SECOND].engine.clone();
        s.choose_engine(SECOND, &engine, None, Default::default(), cx);
    });
    let retry = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    retry.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to(if changement == Changement::Workers { "harness_resume" } else { "harness_send" });
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["consigne"], original);
}

fn quota_correction(cx: &mut gpui_kit::TestAppContext, app: &Fixture, task: &str, id: &str) {
    app.store.update(cx, |s, cx| {
        compte(s, true);
        s.session_protocols.idempotency_protocol = Some(1);
        s.engine_switch_protocol = Some(1);
        s.tasks.get_mut(task).unwrap().state = inser_agents::harness::TaskState::Idle;
        s.echoes.clear();
        assert!(s.logs[task].entries.iter().any(|e| e.role == inser_agents::harness::Role::User));
        assert!(s.simulate_quota_refusal(task, "seven_day", cx));
        s.open_session(task, false, cx);
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.click("quota-offer-accept", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        assert_ne!(w.find("relay-preview-confirm").disabled(), Some(true));
        w.click("relay-preview-confirm", cx);
    }).unwrap();
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_start").len(), 1);
    let calls = app.mock.calls_to("harness_send");
    assert!(calls.is_empty(), "relais sans rapprochement, même demande = {}, mêmes pièces = {}",
        calls[0]["consigne"] == app.mock.calls_to("harness_start")[0]["consigne"],
        calls[0]["attachments"] == app.mock.calls_to("harness_start")[0]["attachments"]);
    let (window, view) = cx.read(|cx| crate::session_windows::detached_panel(SECOND, cx)).unwrap();
    cx.simulate_window_resize(window, gpui_kit::size(px(1400.), px(1700.)));
    bouton(cx, window, &view, FixAction::Reconcile(id.into()));
    app.settle(cx);
    assert!(cx.update(PrCorrections::global).read_with(cx, |c, _| c.ledger.record(id).unwrap().sends == 1));
    assert!(app.mock.calls_to("harness_send").is_empty());
    cx.update_window(app.window, |_, w, cx| w.click("relay-preview-confirm", cx)).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["consigne"], tr("Continue where you left off.", "Continue là où tu t’es arrêté."));
    assert!(calls[0]["attachments"].as_array().is_none_or(Vec::is_empty));
    assert_eq!(app.mock.calls_to("harness_start").len(), 1);
}

fn changement_fenetre(cx: &mut gpui_kit::TestAppContext, language: Language, compte: bool) {
    let (app, window, view, id) = prepared_tab(cx, language, false);
    let pending = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    cx.update_window(window, |_, w, cx| crate::session_windows::move_to_main_window(SECOND, w, cx)).unwrap();
    app.settle(cx);
    let engine = app.store.read_with(cx, |s, _| s.tasks[SECOND].engine.clone());
    let other = if compte { engine.as_str() } else if engine == "codex" { "claude" } else { "codex" };
    let account = if compte {
        app.store.read_with(cx, |s, _| {
            let served = s.shown_account(SECOND).unwrap();
            s.session_accounts(other).into_iter().find(|a| a.account.id != served.account.id).unwrap().account.id.clone()
        })
    } else { "default".into() };
    cx.update_window(app.window, |_, w, cx| w.click("engine-chip", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.click(gpui_kit::ElementId::Name(format!("engine-{other}-{account}").into()), cx)).unwrap();
    app.settle(cx);
    assert_eq!(app.store.read_with(cx, |s, _| s.shown_engine(SECOND)).as_deref(), Some(other));
    assert_eq!(app.store.read_with(cx, |s, _| s.shown_account(SECOND).unwrap().account.id.clone()), account);
    pending.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    sans_depart(&app);
    assert!(cx.update(PrCorrections::global).read_with(cx, |c, _|
        matches!(c.ledger.record(&id).unwrap().stage, Stage::Refused { .. })));
}

fn correction_retenue_volet_bas(cx: &mut gpui_kit::TestAppContext, language: Language) {
    use crate::view::panel_tests::touche;
    use inser_agents::harness::TaskState;
    use inser_agents::store::Layout;

    let (app, window, view, id) = prepared_tab(cx, language, false);
    app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().state = TaskState::Running);
    let read = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    actualiser(cx, &view, false).send(NEXT).unwrap();
    app.settle(cx);
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(SECOND).unwrap().state = TaskState::Idle;
        s.resume_queue(SECOND, cx);
    });
    app.settle(cx);
    let row = app.store.read_with(cx, |s, _| {
        let m = &s.queues[SECOND].items[0];
        assert_eq!(m.correction.as_ref().unwrap().id, id);
        assert!(m.reason.is_some());
        format!("queued-{}", m.id)
    });
    cx.update_window(window, |_, w, cx| crate::session_windows::move_to_main_window(SECOND, w, cx)).unwrap();
    app.store.update(cx, |s, cx| {
        s.nav_open = false;
        s.open_session(FIRST, false, cx);
        s.set_layout(Layout::Rows, cx);
        s.open_session(SECOND, true, cx);
    });
    cx.simulate_window_resize(app.window, gpui_kit::size(px(720.), px(640.)));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.find("queue-status").label().unwrap().starts_with(tr("Correction paused", "Correction retenue")));
        w.click("queue-fold", cx);
        w.render_frame(cx);
        assert!(w.try_find(row.clone()).is_none());
        w.click("composer-field", cx);
    }).unwrap();
    // Seule la sélection active rend de nouveau la ligne dans la file repliée.
    touche(app.window, cx, "up");
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| {
        let item = w.find(row.clone());
        let b = item.bounds();
        assert!(item.visible() && w.find("queue-revise").visible());
        for zone in [w.find("pane-1").bounds(), w.find("queue-items").bounds(), w.find_all("thread-dock").last().unwrap().bounds()] {
            assert!(b.left() >= zone.left() && b.right() <= zone.right() && b.top() >= zone.top() && b.bottom() <= zone.bottom(),
                "{b:?} hors de {zone:?}");
        }
    }).unwrap();
    touche(app.window, cx, "down");
    cx.update_window(app.window, |_, w, _| assert!(w.try_find(row).is_none())).unwrap();
    sans_depart(&app);
}

fn depart_en_file(cx: &mut gpui_kit::TestAppContext, language: Language, retour: bool) {
    use inser_agents::harness::TaskState;
    let (app, window, view, id) = prepared_tab(cx, language, false);
    app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().state = TaskState::Running);
    cx.simulate_window_resize(window, gpui_kit::size(px(1500.), px(1400.)));
    let drafts = cx.update(DraftsStore::global);
    let late = drafts.update(cx, |d, cx| {
        d.set_draft(SECOND, Draft::text("autre brouillon"), cx);
        d.begin_attachment_read(SECOND, cx)
    });
    let mine = "Garder aussi ma phrase personnelle.";
    let input = view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.correction.editor.as_ref().unwrap().1.clone());
    cx.update_window(window, |_, w, cx| input.update(cx, |s, cx| {
        let intent = s.value();
        assert!(intent.contains(&HEAD[..7]));
        s.set_value(format!("{intent}\n{mine}"), w, cx);
        cx.emit(InputEvent::Change);
    })).unwrap();
    app.settle(cx);
    let read = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    sans_depart(&app);
    let message = app.store.read_with(cx, |s, _| s.queues[SECOND].items[0].clone());
    assert!(message.text.contains(&id));
    for head in [NEXT, HEAD].into_iter().take(if retour { 2 } else { 1 }) {
        actualiser(cx, &view, false).send(head).unwrap();
        app.settle(cx);
    }
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(SECOND).unwrap().state = TaskState::Idle;
        s.resume_queue(SECOND, cx);
    });
    app.settle(cx);
    assert_eq!(app.mock.calls_to("harness_send").len(), 0, "A est partie après B");
    view.update(cx, |v, cx| {
        let lines = v.fix_view_lines(0, true, cx);
        assert!(lines.iter().any(|l| l.label.starts_with(tr("Correction paused", "Correction retenue"))),
            "la fiche doit aussi signaler la retenue");
    });
    assert!(app.mock.calls_to("harness_resume").is_empty());
    app.store.read_with(cx, |s, _| {
        assert!(!s.echoes.contains_key(SECOND));
        let m = &s.queues[SECOND].items[0];
        assert_eq!(m.id, message.id);
        assert_eq!(m.text, message.text);
        assert!(m.reason.is_some());
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("queue-status").label().unwrap().starts_with(tr("Correction paused", "Correction retenue")));
        w.click("queue-fold", cx);
        w.render_frame(cx);
        assert!(w.try_find("queue-status").is_some());
        w.click("queue-fold", cx);
        w.render_frame(cx);
        w.click("queue-revise", cx);
    }).unwrap();
    app.settle(cx);
    let kept = drafts.update(cx, |d, cx| {
        assert_eq!(d.finish_attachment_read(late, cx).as_deref(), Some(SECOND));
        let mut draft = d.draft(SECOND);
        assert_eq!(draft.text, "autre brouillon");
        draft.files.push(DraftFile { name: "lent.txt".into(), size: 1, content: "data:text/plain;base64,YQ==".into() });
        d.set_draft(SECOND, draft.clone(), cx);
        draft
    });
    let head = if retour { HEAD } else { NEXT };
    let retry = feed(cx);
    bouton(cx, window, &view, FixAction::Open);
    retry.send((Ok(ci_at(head)), Some(report_at(head)))).unwrap();
    app.settle(cx);
    bouton(cx, window, &view, FixAction::Toggle(UNIT.into()));
    bouton(cx, window, &view, FixAction::Toggle(OPEN.into()));
    bouton(cx, window, &view, FixAction::Prepare);
    let revised = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal);
    assert_eq!(revised.key.head_sha, head);
    assert_eq!(revised.items.len(), 2);
    sans_depart(&app);
    let retry = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    retry.send((Ok(ci_at(head)), Some(report_at(head)))).unwrap();
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["idempotencyKey"], message.id);
    assert_eq!(calls[0]["consigne"], revised.outgoing());
    let sent = calls[0]["consigne"].as_str().unwrap();
    assert!(sent.contains(mine) && sent.contains(&head[..7]), "{sent}");
    if !retour { assert!(!sent.contains(&HEAD[..7]), "{sent}"); }
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(SECOND)), kept);
    assert!(calls[0]["attachments"].as_array().is_none_or(Vec::is_empty));
}

enum CibleFile { Liaison, Forge, Compte, Moteur }

fn cible_en_file(cx: &mut gpui_kit::TestAppContext, language: Language, cas: CibleFile) {
    use inser_agents::harness::TaskState;
    let (app, window, view, _) = prepared_tab(cx, language, false);
    app.store.update(cx, |s, _| {
        s.engine_switch_protocol = Some(1);
        s.tasks.get_mut(SECOND).unwrap().state = TaskState::Running;
    });
    let read = feed(cx);
    bouton(cx, window, &view, FixAction::Validate);
    read.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
    app.settle(cx);
    app.store.update(cx, |s, cx| {
        let engine = s.tasks[SECOND].engine.clone();
        let other = if engine == "codex" { "claude" } else { "codex" };
        match cas {
            CibleFile::Liaison => {
                s.unlink_pr(SECOND, &pr(), cx).unwrap();
                s.choose_pr(SECOND, &snapshot(), LinkOrigin::Manual, cx).unwrap();
            }
            CibleFile::Forge => s.pr_head_read(SECOND).observe_account(s, "autre"),
            CibleFile::Compte => s.choose_engine(SECOND, &engine, Some("perso"), Default::default(), cx),
            CibleFile::Moteur => s.choose_engine(SECOND, other, None, Default::default(), cx),
        }
        let key = s.queues[SECOND].items[0].id.clone();
        s.send_queued_now(SECOND, &key, cx);
        assert!(s.queues[SECOND].items[0].reason.is_some());
        s.tasks.get_mut(SECOND).unwrap().state = TaskState::Idle;
        s.resume_queue(SECOND, cx);
        assert!(!s.echoes.contains_key(SECOND));
    });
    app.settle(cx);
    sans_depart(&app);
    assert!(app.mock.calls_to("harness_resume").is_empty());
    assert!(app.mock.calls_to("harness_stop").is_empty());
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(FIRST).unwrap().state = TaskState::Idle;
        assert!(s.queue_message(FIRST, inser_agents::store::ComposedMessage {
            text: "message indépendant".into(), files: vec![], mode: None, choice: Default::default(),
        }, cx));
    });
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["taskId"], FIRST);
}

fn selection_x_y_x(cx: &mut gpui_kit::TestAppContext, language: Language) {
    use inser_agents::harness::TaskState;
    let (app, window, view, x) = prepared_tab(cx, language, false);
    cx.simulate_window_resize(window, gpui_kit::size(px(1500.), px(1400.)));
    app.store.update(cx, |s, _| s.tasks.get_mut(SECOND).unwrap().state = TaskState::Running);
    let read = |cx: &mut gpui_kit::TestAppContext, action| {
        let reply = feed(cx);
        bouton(cx, window, &view, action);
        reply.send((Ok(ci_at(HEAD)), Some(report()))).unwrap();
        app.settle(cx);
        sans_depart(&app);
    };
    read(cx, FixAction::Validate);
    let original = app.store.read_with(cx, |s, _| s.queues[SECOND].items[0].clone());
    assert!(original.text.contains(&x));
    for back in [false, true] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("queue-revise", cx);
        }).unwrap();
        read(cx, FixAction::Open);
        bouton(cx, window, &view, FixAction::Toggle(UNIT.into()));
        if back { bouton(cx, window, &view, FixAction::Toggle(OPEN.into())); }
        bouton(cx, window, &view, FixAction::Prepare);
        let prepared = view.update(cx, |v, cx| v.fix_record(0, cx).unwrap().proposal);
        assert_eq!(prepared.id == x, back, "X doit redevenir préparable après Y");
        read(cx, FixAction::Validate);
        app.store.read_with(cx, |s, _| {
            assert!(!s.echoes.contains_key(SECOND));
            let items = &s.queues[SECOND].items;
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].id, original.id);
            assert_eq!(items[0].text, prepared.outgoing());
        });
    }
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(SECOND).unwrap().state = TaskState::Idle;
        s.resume_queue(SECOND, cx);
    });
    app.settle(cx);
    let calls = app.mock.calls_to("harness_send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["idempotencyKey"], original.id);
    assert_eq!(calls[0]["consigne"], original.text);
}
