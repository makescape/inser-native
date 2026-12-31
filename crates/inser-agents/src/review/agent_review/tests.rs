//! La conduite, avec un moteur scénarisé et un terrain de deux dossiers.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use futures::executor::block_on;
use inser_core::git::compare::{ChangeStatus, ComparedLine, Part};
use inser_core::i18n::{Language, with_language};
use tempfile::TempDir;

use super::*;

const HEAD: &str = "45d8fb122a5c213192fac91280202a962f7c64e1";

type Log = Rc<RefCell<Vec<String>>>;

struct Script {
    answers: RefCell<VecDeque<Result<String, String>>>,
    refuse: Option<&'static str>,
    /// L'utilisateur arrête pendant cette réponse (1 : la première).
    stop_during: usize,
    /// Le disque refuse cette étape.
    full_at: Option<Stage>,
    log: Log,
    asked: RefCell<Vec<Departure>>,
}

impl Desk for Script {
    fn stopped(&self) -> bool {
        self.stop_during > 0 && self.log.borrow().iter().filter(|l| l.starts_with("answer")).count() >= self.stop_during
    }
    fn start(&self, d: Departure) -> LocalBoxFuture<'static, Result<(), String>> {
        self.log.borrow_mut().push(format!("start {} {}", d.task, d.key));
        self.asked.borrow_mut().push(d);
        let refuse = self.refuse.map(str::to_string);
        async move { refuse.map_or(Ok(()), Err) }.boxed_local()
    }
    fn answer(&self, task: &str) -> LocalBoxFuture<'static, Result<String, String>> {
        self.log.borrow_mut().push(format!("answer {task}"));
        let next = self.answers.borrow_mut().pop_front().expect("une réponse prévue");
        async move { next }.boxed_local()
    }
    fn again(&self, task: &str, key: String, _: String) -> LocalBoxFuture<'static, Result<(), String>> {
        self.log.borrow_mut().push(format!("again {task} {key}"));
        async { Ok(()) }.boxed_local()
    }
    fn spent(&self, task: &str) -> LocalBoxFuture<'static, Option<u64>> {
        let spent = (task != "desk-2").then_some(1_000);
        async move { spent }.boxed_local()
    }
    fn close(&self, task: &str) -> LocalBoxFuture<'static, ()> {
        self.log.borrow_mut().push(format!("close {task}"));
        async {}.boxed_local()
    }
}

struct Field {
    dir: TempDir,
    log: Log,
    lay: Result<(), String>,
    intact: Result<(), String>,
}

impl Field {
    fn ground(&self) -> Ground {
        let place = |name: &str| self.dir.path().join(name).to_str().unwrap().to_string();
        let line = |old, new, text: &str| ComparedLine { old, new, text: text.into() };
        Ground {
            head: HEAD.into(), base: "b".repeat(40), base_dir: place("base"), head_dir: place("head"), diff_dir: place("diff"),
            files: vec![ComparedFile {
                part: Part::Commits, status: ChangeStatus::Modified, path: "a.py".into(), old_path: None, binary: false,
                lines: vec![line(Some(1), None, "x = n - 1"), line(None, Some(1), "x = n"), line(Some(2), Some(2), "y = 2")],
                omitted: None, whole: None, repository: false,
            }],
            unread: vec!["logo.png".into()], rules: Some("Cherche les décalages.".into()),
        }
    }
}

impl Terrain for Field {
    fn lay(&self, _: &Review) -> LocalBoxFuture<'static, Result<Ground, String>> {
        self.log.borrow_mut().push("lay".into());
        let out = self.lay.clone().map(|()| self.ground());
        async move { out }.boxed_local()
    }
    fn intact(&self, _: &Review, _: &Ground) -> LocalBoxFuture<'static, Result<(), String>> {
        let out = self.intact.clone();
        async move { out }.boxed_local()
    }
    fn clear(&self, _: &Review) -> LocalBoxFuture<'static, Vec<(String, String)>> {
        self.log.borrow_mut().push("clear".into());
        async { Vec::new() }.boxed_local()
    }
}

fn review() -> Review {
    let model = |engine: &str| ReaderModel { id: format!("m-{engine}"), name: engine.into() };
    let reader = |engine: &str| Reader { engine: engine.into(), name: engine.into(), model: Some(model(engine)) };
    Review {
        id: "r-1".into(), main: "desk-m".into(), pr: PrRef { host: "github.com".into(), owner: "o".into(), repo: "p".into(), number: 7 },
        repo: "/p".into(), target_ref: "main".into(), head: HEAD.into(), base: None,
        reviewer: reader("codex"), checker: reader("claude"), stage: Stage::Preparing, error: None, unchecked: None, sessions: BTreeMap::new(),
        remarks: vec![], left_out: 0, unread: vec![], rules: false, kept: vec![], started_ms: 1_000, ended_ms: None, tokens: None, automatic: false, pull: None,
    }
}

fn found(rows: &[(u32, &str)]) -> String {
    let findings: Vec<_> = rows.iter().map(|(line, quote)| serde_json::json!({
        "path": "a.py", "side": "after", "start": line, "end": line, "title": format!("Ligne {line}"), "scenario": "n vaut 0.",
        "severity": "important", "category": "bug", "evidence": [{"path": "a.py", "line": line, "quote": quote}],
    })).collect();
    serde_json::json!({"contract": CONTRACT, "head": HEAD, "findings": findings}).to_string()
}

fn verdicts(rows: &[(usize, &str)]) -> String {
    let rows: Vec<_> = rows.iter().map(|(id, verdict)| serde_json::json!({"id": id, "verdict": verdict, "reason": "Lu."})).collect();
    serde_json::json!({"contract": CHECK_CONTRACT, "head": HEAD, "verdicts": rows}).to_string()
}

struct Run {
    review: Review,
    stages: Vec<Stage>,
    log: Vec<String>,
    asked: Vec<Departure>,
}

/// Joue une relecture. `stop_at` : l'utilisateur arrête quand cette étape est gardée.
fn play(answers: Vec<Result<String, String>>, change: impl FnOnce(&mut Script, &mut Field), dismissed: &[String], stop_at: Option<Stage>) -> Run {
    let log = Log::default();
    let mut field = Field { dir: tempfile::tempdir().unwrap(), log: log.clone(), lay: Ok(()), intact: Ok(()) };
    for (side, text) in [("base", "x = n - 1\ny = 2\n"), ("head", "x = n\ny = 2\n")] {
        std::fs::create_dir(field.dir.path().join(side)).unwrap();
        std::fs::write(field.dir.path().join(side).join("a.py"), text).unwrap();
    }
    let mut script = Script { answers: RefCell::new(answers.into()), refuse: None, stop_during: 0, full_at: None, log: log.clone(), asked: RefCell::default() };
    change(&mut script, &mut field);
    let (mut stages, count) = (Vec::new(), RefCell::new(0));
    let names = || { *count.borrow_mut() += 1; format!("desk-{}", count.borrow()) };
    let mut save = |r: &Review| {
        stages.push(r.stage);
        if Some(r.stage) == script.full_at { Err("disque plein".to_string()) } else { Ok(Some(r.stage) != stop_at) }
    };
    let review = block_on(conduct(review(), &script, &field, &dismissed.iter().cloned().collect(), &names, &mut save));
    let (log, asked) = (log.borrow().clone(), script.asked.borrow().clone());
    Run { review, stages, log, asked }
}

#[test]
fn relire_verifier_puis_ranger() {
    let run = play(vec![Ok(found(&[(1, "x = n"), (2, "y = 2"), (2, "rm -rf /")])), Ok(verdicts(&[(1, "confirmed"), (2, "refuted")]))], |_, _| {}, &[], None);
    assert_eq!(run.review.stage, Stage::Ready);
    assert_eq!(run.log, [
        "lay", "start desk-1 review:r-1:review", "answer desk-1", "start desk-2 review:r-1:check", "answer desk-2", "close desk-2", "close desk-1", "clear",
    ]);
    assert_eq!(run.stages, [Stage::Preparing, Stage::Reviewing, Stage::Checking]);
    let standing: Vec<_> = run.review.remarks.iter().map(|r| (r.checked.standing, r.opinion.as_ref().map(|o| o.verdict))).collect();
    assert_eq!(standing, [
        (Standing::Kept, Some(Verdict::Confirmed)), (Standing::Folded(Fold::Refuted), Some(Verdict::Refuted)), (Standing::Folded(Fold::NotQuoted), None),
    ]);
    assert_eq!((run.review.unread.as_slice(), run.review.rules), (["logo.png".to_string()].as_slice(), true));
    // Le relecteur et le vérificateur ouvrent la base ; la tête et le diff ne sont que des dossiers à lire.
    for d in &run.asked {
        assert!(d.repo.ends_with("/base") && d.extra[0].ends_with("/head") && d.extra[1].ends_with("/diff"));
    }
    assert!(run.asked[0].text.contains("Cherche les décalages.") && !run.asked[1].text.contains("rm -rf"));
    assert_eq!((run.asked[0].engine.as_str(), run.asked[1].engine.as_str()), ("codex", "claude"));
    assert_eq!([0, 1].map(|n| run.asked[n].model.as_deref()), [Some("m-codex"), Some("m-claude")], "chaque rôle part sur le modèle montré");
}

#[test]
fn une_reponse_illisible_se_redemande_une_seule_fois() {
    let run = play(vec![Ok("RAS".into()), Ok(found(&[]))], |_, _| {}, &[], None);
    assert_eq!((run.review.stage, run.review.remarks.len()), (Stage::Ready, 0));
    assert!(run.log.contains(&"again desk-1 review:r-1:review:2".to_string()));
    with_language(Language::French, || {
        let run = play(vec![Ok("RAS".into()), Ok("RAS".into())], |_, _| {}, &[], None);
        assert_eq!((run.review.stage, run.review.error.as_deref()), (Stage::Failed, Some("Le rapport est illisible.")));
        assert_eq!(run.log.last().unwrap(), "clear");
    });
}

#[test]
fn un_second_avis_manque_se_dit_sans_perdre_la_relecture() {
    let run = play(vec![Ok(found(&[(1, "x = n")])), Err("Plus de quota.".into())], |_, _| {}, &[], None);
    assert_eq!((run.review.stage, run.review.unchecked.as_deref()), (Stage::Ready, Some("Plus de quota.")));
    assert_eq!(run.review.shown().count(), 1);
}

#[test]
fn un_arret_ne_laisse_rien_partir_et_range() {
    for at in [Stage::Preparing, Stage::Reviewing] {
        let run = play(vec![], |_, _| {}, &[], Some(at));
        assert_eq!((run.review.stage, run.log.last().unwrap().as_str(), run.asked.len()), (Stage::Stopped, "clear", 0), "{at:?}");
    }
    // Pendant la relecture : la réponse coupée n'est pas redemandée.
    let run = play(vec![Ok("{\"contract\":".into())], |s, _| s.stop_during = 1, &[], None);
    assert_eq!((run.review.stage, run.review.error, run.log.last().unwrap().as_str()), (Stage::Stopped, None, "clear"));
    assert!(!run.log.iter().any(|l| l.starts_with("again")));
}

/// L'identifiant d'une session non gardée serait perdu à la relance : elle ne part pas.
#[test]
fn une_etape_que_le_disque_refuse_ne_lance_aucun_agent() {
    for at in [Stage::Preparing, Stage::Reviewing] {
        let run = play(vec![Ok(found(&[]))], |s, _| s.full_at = Some(at), &[], None);
        assert_eq!((run.review.stage, run.review.error.as_deref(), run.asked.len()), (Stage::Failed, Some("disque plein"), 0), "{at:?}");
        assert_eq!(run.log.last().unwrap(), "clear");
    }
    // Avant le second avis : les remarques déjà trouvées restent, et leur manque d'avis se dit.
    let run = play(vec![Ok(found(&[(1, "x = n")])), Ok(verdicts(&[(1, "confirmed")]))], |s, _| s.full_at = Some(Stage::Checking), &[], None);
    assert_eq!((run.review.stage, run.review.unchecked.as_deref(), run.asked.len()), (Stage::Ready, Some("disque plein"), 1));
    assert_eq!((run.review.shown().count(), run.review.sessions.len()), (1, 1));
}

#[test]
fn arretee_avant_ou_pendant_le_second_avis_elle_garde_ses_remarques() {
    let first = || Ok(found(&[(1, "x = n")]));
    let before = play(vec![first()], |_, _| {}, &[], Some(Stage::Checking));
    let during = play(vec![first(), Ok("{".into())], |s, _| s.stop_during = 2, &[], None);
    for (run, sessions) in [(before, 1), (during, 2)] {
        assert_eq!((run.review.stage, run.review.shown().count(), run.asked.len()), (Stage::Ready, 1, sessions));
        assert!(run.review.unchecked.is_some() && !run.log.iter().any(|l| l.starts_with("again")));
        assert_eq!(run.log.last().unwrap(), "clear");
    }
}

#[test]
fn un_hote_non_hors_ligne_une_copie_changee_ou_un_depot_illisible_arretent_tout() {
    let cases: [(&str, fn(&mut Script, &mut Field)); 3] = [
        ("hôte", |s, _| s.refuse = Some("hôte")), ("copie", |_, f| f.intact = Err("copie".into())), ("dépôt", |_, f| f.lay = Err("dépôt".into())),
    ];
    for (why, change) in cases {
        let run = play(vec![Ok(found(&[(1, "x = n")]))], change, &[], None);
        assert_eq!((run.review.stage, run.review.error.as_deref(), run.review.remarks.len()), (Stage::Failed, Some(why), 0));
        assert_eq!(run.log.last().unwrap(), "clear");
    }
}

#[test]
fn une_remarque_ecartee_ne_revient_pas_et_ne_coute_pas_de_second_avis() {
    let first = play(vec![Ok(found(&[(1, "x = n")])), Ok(verdicts(&[(1, "unclear")]))], |_, _| {}, &[], None);
    let mark = first.review.remarks[0].checked.mark.clone();
    let again = play(vec![Ok(found(&[(1, "x = n")]))], |_, _| {}, &[mark], None);
    assert_eq!((again.review.stage, again.review.shown().count(), again.asked.len()), (Stage::Ready, 0, 1));
    assert_eq!(again.review.remarks[0].choice, Some(Choice::Dismissed));
}

/// L'agent rend le même défaut sous une autre plage : la remarque reste écartée, et sans second avis.
#[test]
fn une_remarque_ecartee_reste_ecartee_sous_une_plage_plus_large() {
    let first = play(vec![Ok(found(&[(1, "x = n")])), Ok(verdicts(&[(1, "unclear")]))], |_, _| {}, &[], None);
    let trace = first.review.remarks[0].checked.dismissal([]);
    let wider = found(&[(1, "x = n")]).replace("\"end\":1", "\"end\":2");
    let again = play(vec![Ok(wider.clone())], |_, _| {}, std::slice::from_ref(&trace), None);
    assert_eq!((again.review.remarks[0].checked.finding.end, again.review.shown().count(), again.asked.len()), (2, 0, 1));
    // La ligne écartée a changé : la remarque se montre et se vérifie de nouveau.
    let changed = |_: &mut Script, f: &mut Field| std::fs::write(f.dir.path().join("head/a.py"), "x = n + 1\ny = 2\n").unwrap();
    let edited = play(vec![Ok(wider.replace("x = n", "x = n + 1")), Ok(verdicts(&[(1, "confirmed")]))], changed, &[trace], None);
    assert_eq!((edited.review.shown().count(), edited.asked.len()), (1, 2));
}

/// Un lien posé par la PR ne fait pas lire un fichier de l'utilisateur.
#[cfg(unix)]
#[test]
fn aucun_lien_de_la_pr_n_est_suivi() {
    use report::Lines as _;
    let dir = tempfile::tempdir().unwrap();
    let (base, head) = (dir.path().join("base"), dir.path().join("head"));
    std::fs::create_dir_all(head.join("vrai")).unwrap();
    std::fs::write(dir.path().join("prive"), "secret\n").unwrap();
    std::fs::write(head.join("vrai/a"), "un\ndeux\ntrois\n").unwrap();
    std::os::unix::fs::symlink(dir.path().join("prive"), head.join("lien")).unwrap();
    std::os::unix::fs::symlink(dir.path(), head.join("dossier")).unwrap();
    let copies = Copies::new(base, head);
    assert_eq!(copies.read(Side::After, "vrai/a", 2, 9), Some(vec!["deux".into(), "trois".into()]));
    for path in ["lien", "dossier/prive", "../prive", "vrai", "absent"] {
        assert_eq!(copies.read(Side::After, path, 1, 1), None, "{path}");
    }
    assert_eq!(copies.read(Side::Before, "vrai/a", 1, 1), None);
}

/// Un rapport cite souvent le même gros fichier : une seule lecture, et l'interface n'attend pas.
#[test]
fn les_preuves_se_lisent_une_fois_et_hors_du_fil_de_l_interface() {
    use futures::FutureExt as _;
    use report::Lines as _;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a"), "un\ndeux\n").unwrap();
    let copies = Copies::new(dir.path().join("absent"), dir.path());
    assert_eq!(copies.read(Side::After, "a", 1, 1), Some(vec!["un".into()]));
    std::fs::remove_file(dir.path().join("a")).unwrap();
    assert_eq!(copies.read(Side::After, "a", 2, 2), Some(vec!["deux".into()]));

    let log = Log::default();
    let field = Field { dir: tempfile::tempdir().unwrap(), log: log.clone(), lay: Ok(()), intact: Ok(()) };
    std::fs::create_dir(field.dir.path().join("head")).unwrap();
    std::fs::write(field.dir.path().join("head/a.py"), "x = n\n".repeat(1_000_000)).unwrap();
    let answers = RefCell::new([Ok(found(&[(1, "x = n")])), Ok(verdicts(&[(1, "confirmed")]))].into());
    let script = Script { answers, refuse: None, stop_during: 0, full_at: None, log: log.clone(), asked: RefCell::default() };
    // Tout le reste répond aussitôt : en un seul passage, le contrôle aurait lu 6 Mo sur ce fil.
    assert!(conduct(review(), &script, &field, &BTreeSet::new(), &|| "desk-1".into(), &mut |_| Ok(true)).now_or_never().is_none());
    assert_eq!(log.borrow().last().unwrap(), "answer desk-1");
}

fn file(path: &str, whole: Option<(usize, usize)>, omitted: Option<compare::Omitted>) -> ComparedFile {
    ComparedFile {
        part: Part::Commits, status: ChangeStatus::Modified, path: path.into(), old_path: None, binary: false,
        lines: vec![ComparedLine { old: None, new: Some(1), text: "x".into() }; 5_000], omitted,
        whole: whole.map(|(added, removed)| compare::Whole { lines: added + removed, added, removed }), repository: false,
    }
}

/// La comparaison ne garde que 5 000 lignes par fichier : les autres comptent quand même.
#[test]
fn les_lignes_non_gardees_comptent_dans_la_taille_de_la_pr() {
    use compare::Omitted::{FileLimit, Unattributed};
    assert_eq!(oversize(&[file("a", None, None), file("b", None, None)], 0), None);
    assert_eq!(oversize(&[file("a", Some((9_000, 1_000)), Some(FileLimit))], 0), None);
    with_language(Language::French, || {
        let why = oversize(&[file("a", Some((9_000, 3_000)), Some(FileLimit))], 0).unwrap();
        assert!(why.contains("1 fichiers, 12000 lignes changées"), "{why}");
        // Aucun compte : la limite ne peut pas être vérifiée.
        assert!(oversize(&[file("a", None, Some(Unattributed))], 0).unwrap().contains("sa taille est inconnue"));
    });
    assert!(oversize(&[file("a", None, None)], report::MAX_FILES).is_some());
}

/// Un fichier généré d'une seule ligne de plusieurs Mo tient dans une fiche qui se relit.
#[test]
fn une_ligne_sans_fin_ne_perd_pas_la_fiche() {
    let long = format!("x = n{}", " ".repeat(5 * 1024 * 1024));
    let run = play(vec![Ok(found(&[(1, "x = n")])), Ok(verdicts(&[(1, "confirmed")]))], |_, f| {
        std::fs::write(f.dir.path().join("head/a.py"), &long).unwrap();
    }, &[], None);
    let checked = &run.review.remarks[0].checked;
    assert_eq!((checked.lines.len(), checked.lines[0].chars().count()), (1, MAX_LINE + 1));
    // Retrouvée au commit suivant par la ligne entière.
    assert_eq!(report::find_again(checked, &format!("avant\n{long}")), Some((2, 2)));
    let dir = tempfile::tempdir().unwrap();
    shelf::save(dir.path(), &run.review).unwrap();
    assert_eq!(shelf::open(dir.path(), 2_000).0, std::slice::from_ref(&run.review));
    // Au-delà de ce qui se relit, la fiche d'avant reste.
    let mut huge = run.review.clone();
    huge.remarks[0].checked.lines = vec![long];
    assert!(shelf::save(dir.path(), &huge).is_err());
    assert_eq!(shelf::open(dir.path(), 2_000).0, [run.review]);
}

/// Un dépôt GitHub et son miroir GitLab, au même chemin, gardent chacun leurs fiches.
#[test]
fn les_fiches_se_comptent_par_forge() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..30i64 {
        let mut r = review();
        (r.id, r.started_ms, r.stage) = (format!("r-{i}"), 1_000 + i, Stage::Ready);
        r.pr.host = if i < 5 { "gitlab.com" } else { "github.com" }.into();
        shelf::save(dir.path(), &r).unwrap();
    }
    let kept = shelf::open(dir.path(), 2_000).0;
    let on = |host: &str| kept.iter().filter(|r| r.pr.host == host).count();
    assert_eq!((on("gitlab.com"), on("github.com")), (5, 20));
}

#[test]
fn les_fiches_se_relisent_et_une_relecture_coupee_se_dit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("p");
    let day = 24 * 3600 * 1000;
    for i in 0..25i64 {
        let mut r = review();
        (r.id, r.started_ms, r.stage) = (format!("r-{i}"), 40 * day + i, if i == 24 { Stage::Checking } else { Stage::Ready });
        shelf::save(&root, &r).unwrap();
    }
    std::fs::write(root.join("r-abime.json"), "{").unwrap();
    let mut marks = shelf::Dismissed::from([("o/p#7".to_string(), BTreeSet::from(["m".to_string()])), ("vide".to_string(), BTreeSet::new())]);
    shelf::save_dismissed(&root, &mut marks).unwrap();
    let (kept, dismissed, cut) = shelf::open(&root, 41 * day);
    assert_eq!((kept.len(), kept[0].id.as_str(), kept[0].stage, kept[0].ended_ms), (20, "r-24", Stage::Interrupted, Some(41 * day)));
    assert_eq!(kept[1].stage, Stage::Ready);
    assert_eq!((dismissed.len(), cut.len(), cut[0].id.as_str()), (1, 1, "r-24"));
    // Coupé avant d'avoir rangé, le rangement est redemandé, même des semaines après.
    assert_eq!(shelf::open(&root, 80 * day).2.len(), 1);
    shelf::save(&root, &cut[0]).unwrap();
    assert!(!root.join("r-0.json").exists() && root.join("r-abime.json").exists());
    assert!(shelf::open(&root, 80 * day).0.is_empty());
    assert!(shelf::open(&root, 80 * day).2.is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(root.join("dismissed.json")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&root).unwrap().permissions().mode() & 0o777, 0o700);
    }
}
