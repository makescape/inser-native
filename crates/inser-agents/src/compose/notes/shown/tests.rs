//! Notes prises sur chaque portée, sur un vrai dépôt Git : capture, en-tête envoyé, relecture avant
//! l'envoi, brouillon gardé puis relu.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use futures::future::ready;
use gpui_kit::{Entity, TestAppContext};
use inser_core::git::compare::{Comparison, Scope};
use inser_core::git::read_lines::LineBlock;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::*;
use crate::compose::drafts::DraftsStore;
use crate::compose::excerpts::{DraftScope, Piece};
use crate::compose::notes::hidden::{BlockRequest, BlockSource, CoreBlockSource, set_block_source};
use crate::compose::notes::{check, note_block};
use crate::compose::storage::{LocalStore, StoreName, set_local_store};
use crate::harness::{DiffKind, EventSink, HarnessClient, HarnessFuture, HarnessTransport, Subscription, set_harness_client};
use crate::review::files::compare::{CompareSource, CoreSource, ScopeState};
use crate::review::test_env::{fresh_with, options};
use crate::store::HarnessLink;

const ID: &str = "tache";

fn git(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(repo)
        .output()
        .expect("git doit être installé pour ces tests");
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `src/a.rs`, quarante lignes ; celles de `upper` récrites.
fn text(upper: &[u32]) -> String {
    (1..=40u32).map(|n| if upper.contains(&n) { format!("LIGNE {n}\n") } else { format!("ligne {n}\n") }).collect()
}

/// Les vraies sources (runtime et backend de `Core`), attendues sur place : le planificateur de test
/// refuse un réveil venu d'un fil tokio.
struct Real(Arc<inser_core::Core>);

impl CompareSource for Real {
    fn compare(&self, repo: String, scope: Scope, generation: u64, _: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
        let run = CoreSource::on_core(self.0.clone(), inser_core::commands::LOCAL.into(), repo, scope, generation);
        ready(self.0.runtime().block_on(run)).boxed_local()
    }
}

impl BlockSource for Real {
    fn read(&self, request: BlockRequest, _: &App) -> LocalBoxFuture<'static, Result<LineBlock, String>> {
        ready(self.0.runtime().block_on(CoreBlockSource::on_core(self.0.clone(), request))).boxed_local()
    }
}

/// Un harness dont le test donne la réponse à `harness_changes`.
struct Answer(Arc<Mutex<Result<Value, String>>>);

impl HarnessTransport for Answer {
    fn call(&self, method: &str, _: Value) -> HarnessFuture<Value> {
        let answer = if method == "harness_changes" { self.0.lock().clone() } else { Err("inattendu".into()) };
        ready(answer).boxed()
    }
    fn subscribe(&self, _: EventSink) -> HarnessFuture<Subscription> {
        ready(Err("pas d'abonnement".to_string())).boxed()
    }
}

/// Un projet sur la branche « sujet » : la ligne 5 récrite et commitée, la 15 indexée, la 30 modifiée.
struct Lab {
    dir: tempfile::TempDir,
    repo: PathBuf,
    main: String,
    head: String,
    store: Entity<AgentsStore>,
    drafts: Entity<DraftsStore>,
    changes: Arc<Mutex<Result<Value, String>>>,
}

impl Lab {
    fn new(cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("projet");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let write = |upper: &[u32]| std::fs::write(repo.join("src/a.rs"), text(upper)).unwrap();
        git(&repo, &["init", "-q"]);
        write(&[]);
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "base"]);
        let main = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-qb", "sujet"]);
        write(&[5]);
        git(&repo, &["commit", "-qam", "cinq"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        write(&[5, 15]);
        git(&repo, &["add", "-A"]);
        write(&[5, 15, 30]);

        let store = fresh_with(cx, options());
        let core = Arc::new(inser_core::Core::new(inser_core::Paths {
            data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
        }).unwrap());
        // Un diff de session sans point, comme celui de Bash : du commit de départ aux fichiers.
        let session = json!({"state": "ready", "repo": repo.to_string_lossy(), "base": head, "checkpoint": null, "files": [
            {"path": "src/a.rs", "status": "M", "add": 1, "del": 1, "binary": false, "lines": [
                {"kind": " ", "a": 29, "b": 29, "text": "ligne 29"},
                {"kind": "-", "a": 30, "b": null, "text": "ligne 30"},
                {"kind": "+", "a": null, "b": 30, "text": "LIGNE 30"},
                {"kind": " ", "a": 31, "b": 31, "text": "ligne 31"}]}]});
        let changes = Arc::new(Mutex::new(Ok(session.clone())));
        let drafts = cx.update(|cx| {
            set_harness_client(cx, Some(HarnessClient::new(Answer(changes.clone()))));
            set_block_source(cx, Some(Rc::new(Real(core.clone()))));
            DiffCompare::global(cx).update(cx, |d, cx| d.set_source(Some(Rc::new(Real(core))), cx));
            DraftsStore::global(cx)
        });
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.tasks.insert(ID.into(), serde_json::from_value(json!({"taskId": ID, "repo": repo.to_string_lossy(), "engine": "codex", "state": "idle"})).unwrap());
            s.changes.insert(ID.into(), crate::store::ChangesSlot::Ready { data: serde_json::from_value(session).unwrap() });
        });
        Self { dir, repo, main, head, store, drafts, changes }
    }

    fn write(&self, content: impl AsRef<[u8]>) {
        std::fs::write(self.repo.join("src/a.rs"), content).unwrap();
    }

    fn view(&self, scope: DiffScope, cx: &mut TestAppContext) -> ScopeView {
        cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| d.choose(ID, scope, cx)).detach());
        cx.run_until_parked();
        match cx.update(|cx| DiffCompare::global(cx).read(cx).diff_of(ID).state.clone()) {
            ScopeState::Ready(view) => view,
            other => panic!("comparaison attendue : {other:?}"),
        }
    }

    /// Une remarque sur les lignes affichées `first..=last` de `side`.
    fn note(&self, scope: DiffScope, part: Option<Part>, side: NoteSide, (first, last): (u32, u32), cx: &mut TestAppContext) -> ReviewNote {
        let view = self.view(scope, cx);
        let file = view.files.iter().find(|f| f.path == "src/a.rs" && part.is_none_or(|p| f.part == Some(p))).unwrap();
        let shown = ShownRows::new(file, false, &Expanded::default());
        let rows = (shown.row_at(side, first).unwrap(), shown.row_at(side, last).unwrap());
        let (lines, rows) = shown.note_lines(rows, Some(side));
        capture_shown(&Anchor::of_scope(&view, part).unwrap(), &file.path, None, &lines, rows, "Pourquoi ?", "n1".into()).unwrap()
    }

    fn read(&self, note: &ReviewNote, cx: &mut TestAppContext) -> Reading {
        let task = cx.update(|cx| read_again(ID, vec![note.clone()], cx));
        cx.run_until_parked();
        let (id, reading) = task.now_or_never().expect("relue").remove(0);
        assert_eq!(id, note.id);
        reading
    }
}

/// Où la note serait rattachée : sa première ligne, l'extrait qu'elle y aurait, et si ce sont des lignes
/// non modifiées.
fn elsewhere(reading: Reading) -> (u32, String, bool) {
    match reading {
        Ok(Found::Elsewhere(note)) => {
            assert!(note.valid() && !note.detached, "{note:?}");
            (note.first_line, note.excerpt, note.unchanged)
        }
        other => panic!("rattachable attendue : {other:?}"),
    }
}

fn header(note: &ReviewNote) -> String {
    note_block(note).lines().next().unwrap().to_string()
}

#[gpui_kit::test]
fn dev_ins_199_la_meme_ligne_d_une_autre_copie_ne_rattache_pas_la_remarque(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    lab.write(text(&[30]));
    let original = lab.note(DiffScope::Local, Some(Part::Unstaged), NoteSide::After, (30, 30), cx);
    let mut copy = original.clone();
    copy.checkout = Some(digest("création de la copie"));
    assert!(copy.valid());
    assert_eq!(note_block(&copy), note_block(&original));
    let old = serde_json::to_value(&original).unwrap();
    assert!(old.get("checkout").is_none());
    assert_eq!(serde_json::from_value::<ReviewNote>(old).unwrap(), original);
    let copy: ReviewNote = serde_json::from_value(serde_json::to_value(&copy).unwrap()).unwrap();
    assert!(matches!(lab.read(&original, cx), Ok(Found::Same { .. })));
    assert_eq!(lab.read(&copy, cx), Ok(Found::Lost));
}

#[gpui_kit::test]
fn dev_ins_205_remarque_branche_jusqu_au_dossier_et_non_suivi(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let path = "sillon.txt";
    std::fs::write(lab.repo.join(path), "SEIGLE\n").unwrap();
    let scope = DiffScope::BranchFolder("main".into());
    let view = lab.view(scope.clone(), cx);
    let file = view.files.iter().find(|f| f.path == path).expect("fichier non suivi du dossier");
    let shown = ShownRows::new(file, false, &Expanded::default());
    let (lines, rows) = shown.note_lines((0, 0), Some(NoteSide::After));
    let anchor = Anchor::of_scope(&view, file.part).unwrap();
    let note = capture_shown(&anchor, path, None, &lines, rows, "Quantité ?", "n1".into()).unwrap();
    assert!(note.valid() && note.head.is_empty());
    assert_eq!(note.base, lab.main);
    assert!(header(&note).contains(&format!("the working tree against main {}..working tree", &lab.main[..10])));
    assert_eq!(note.compared.as_ref().unwrap().scope(), scope);
    assert_eq!(lab.read(&note, cx), Ok(Found::Same { base: lab.main.clone(), head: "".into() }));
    std::fs::write(lab.repo.join(path), "ORGE\n").unwrap();
    assert_eq!(elsewhere(lab.read(&note, cx)), (1, "ORGE".into(), false));
    let mut stale = note.clone();
    stale.checkout = Some(digest("ancienne copie"));
    assert!(stale.valid());
    assert_eq!(lab.read(&stale, cx), Ok(Found::Lost));
}

#[gpui_kit::test]
fn dev_ins_205_la_remarque_d_un_commit_initial_part_de_l_arbre_vide(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let note = lab.note(DiffScope::SingleCommit(lab.main.clone()), None, NoteSide::After, (30, 30), cx);
    assert!(note.valid() && note.base.is_empty());
    assert_eq!(note.head, lab.main);
    assert_eq!(note.excerpt, "ligne 30");
    assert!(header(&note).contains(&format!("empty tree..{}", &lab.main[..10])));
    assert_eq!(lab.read(&note, cx), Ok(Found::Same { base: String::new(), head: lab.main.clone() }));
}

#[gpui_kit::test]
fn dev_ins_205_remarque_commit_seul_garde_le_commit_complet(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let scope = DiffScope::SingleCommit(lab.head[..9].into());
    let selected = lab.view(scope.clone(), cx);
    assert_eq!(selected.files.len(), 1);
    let note = lab.note(scope, None, NoteSide::After, (5, 5), cx);
    let compared = note.compared.as_ref().unwrap();
    assert_eq!(compared.scope(), DiffScope::SingleCommit(lab.head.clone()));
    assert!(cx.update(|cx| compared.shown_in(DiffCompare::global(cx).read(cx).diff_of(ID))));
    assert!(header(&note).contains(&format!("the diff of commit {} {}..{}", &lab.head[..10], &lab.main[..10], &lab.head[..10])));
    assert!(note.valid());
    assert_eq!(note.base, lab.main);
    assert_eq!(note.head, lab.head);
    lab.write(text(&[7]));
    git(&lab.repo, &["commit", "-qam", "nouvelle tête"]);
    assert_eq!(lab.read(&note, cx), Ok(Found::Same { base: lab.main.clone(), head: lab.head.clone() }));
    let mut stale = note.clone();
    stale.checkout = Some(digest("autre copie"));
    assert!(stale.valid());
    assert_eq!(lab.read(&stale, cx), Ok(Found::Lost));
}

/// Chaque portée reçoit une note : elle dit à l'agent ce qui était comparé, part tant que ses lignes
/// sont là, et s'arrête dès qu'elles changent.
#[gpui_kit::test]
fn chaque_portee_se_commente_puis_se_verifie(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let (main, head) = (&lab.main[..10], &lab.head[..10]);
    let branch = || DiffScope::Branch("main".into());
    let since = || DiffScope::Commit(lab.main.clone());
    let unstaged = lab.note(DiffScope::Local, Some(Part::Unstaged), NoteSide::After, (30, 30), cx);
    let staged = lab.note(DiffScope::Local, Some(Part::Staged), NoteSide::Before, (15, 15), cx);
    let versus = lab.note(branch(), None, NoteSide::After, (5, 6), cx);
    let commit = lab.note(since(), None, NoteSide::Before, (5, 5), cx);
    for (note, expected) in [
        (&unstaged, "Review note on src/a.rs, line 30 (after side of the unstaged changes index..working tree):".to_string()),
        (&staged, format!("Review note on src/a.rs, line 15 (before side of the staged changes {head}..index):")),
        (&versus, format!("Review note on src/a.rs, lines 5-6 (after side of the changes since main {main}..{head}):")),
        (&commit, format!("Review note on src/a.rs, line 5 (before side of the changes since commit {main} {main}..{head}):")),
    ] {
        assert_eq!(header(note), expected);
        assert!(note.valid() && note.compared.is_some() && !note.unchanged);
        assert!(matches!(lab.read(note, cx), Ok(Found::Same { .. })), "{expected}");
    }
    assert_eq!((unstaged.excerpt.as_str(), staged.excerpt.as_str()), ("LIGNE 30", "ligne 15"));
    assert_eq!(unstaged.place_label(), "line 30 (after) · Uncommitted");
    // Une ligne de plus en tête : le texte est ailleurs dans le diff.
    lab.write(format!("neuve\n{}", text(&[5, 15, 30])));
    assert_eq!(elsewhere(lab.read(&unstaged, cx)), (31, "LIGNE 30".into(), false));
    // La ligne récrite : le nouveau texte, au même numéro. Les portées qui finissent au dernier commit n'ont pas bougé.
    lab.write(text(&[5, 15]).replace("ligne 30\n", "autre chose\n"));
    assert_eq!(elsewhere(lab.read(&unstaged, cx)), (30, "autre chose".into(), false));
    assert!(matches!(lab.read(&versus, cx), Ok(Found::Same { .. })));
    // Un commit ailleurs dans le fichier : mêmes lignes, la note prend la nouvelle tête.
    git(&lab.repo, &["commit", "-qam", "trente"]);
    let moved = git(&lab.repo, &["rev-parse", "HEAD"]);
    assert_eq!(lab.read(&versus, cx), Ok(Found::Same { base: lab.main.clone(), head: moved }));
    // Un commit sur la ligne visée : elle a changé.
    lab.write(text(&[15]).replace("ligne 5\n", "cinq bis\n"));
    git(&lab.repo, &["commit", "-qam", "cinq bis"]);
    assert_eq!(elsewhere(lab.read(&versus, cx)), (5, "cinq bis\nligne 6".into(), false));
    // Le côté d'avant d'une portée au commit de départ : la même ligne retirée.
    assert!(matches!(lab.read(&commit, cx), Ok(Found::Same { .. })));
}

/// Une remarque sans les deux commits ne vaut pas accusé de relecture.
#[gpui_kit::test]
fn measured_turn_requires_a_new_read_when_the_daemon_is_gone(cx: &mut TestAppContext) {
    let anchor = Anchor {
        checkout: None,
        compared: Compared::Turn { turn: 2 }, repo: "/projet".into(), base: String::new(), head: String::new(),
    };
    let line = DiffLine { kind: DiffKind::Add, a: None, b: Some(3), text: "trois".into() };
    let note = capture_shown(&anchor, "src/a.rs", None, &[line], (0, 0), "Encore utile ?", "n1".into()).unwrap();
    let task = cx.update(|cx| read_again(ID, vec![note], cx));
    cx.run_until_parked();
    let (_, reading) = task.now_or_never().expect("relue").remove(0);
    assert!(reading.is_err(), "{reading:?}");
}

/// Un tour compare deux points passés : l'agent sait lequel, et rien n'est à relire, même si le
/// dossier a changé depuis.
#[gpui_kit::test]
fn un_tour_garde_ses_deux_points(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let anchor = Anchor {
        checkout: None,
        compared: Compared::Turn { turn: 2 }, repo: lab.repo.to_string_lossy().into(), base: "1111111aaaaa".into(), head: "2222222bbbbb".into(),
    };
    let line = DiffLine { kind: DiffKind::Add, a: None, b: Some(3), text: "trois".into() };
    let note = capture_shown(&anchor, "src/a.rs", None, &[line], (0, 0), "Encore utile ?", "n1".into()).unwrap();
    assert_eq!(header(&note), "Review note on src/a.rs, line 3 (after side of the diff of turn 2 1111111aaa..2222222bbb):");
    lab.write("tout autre\n");
    assert_eq!(lab.read(&note, cx), Ok(Found::Same { base: anchor.base, head: anchor.head }));
}

/// Une ligne dépliée n'est pas dans le diff : l'agent le lit, et elle se vérifie à sa place, dans le
/// dossier ou au commit, y compris quand le fichier a quitté le diff.
#[gpui_kit::test]
fn une_ligne_depliee_se_commente(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let context = |n: i64| DiffLine { kind: DiffKind::Context, a: Some(n), b: Some(n), text: format!("ligne {n}") };
    let on = |view: &ScopeView, part| {
        capture_shown(&Anchor::of_scope(view, part).unwrap(), "src/a.rs", None, &[context(20), context(21)], (0, 1), "Et ici ?", "n1".into()).unwrap()
    };
    let folder = on(&lab.view(DiffScope::Local, cx), Some(Part::Unstaged));
    let commit = on(&lab.view(DiffScope::Branch("main".into()), cx), None);
    assert_eq!(header(&folder), "Review note on src/a.rs, lines 20-21 (unchanged lines, after side of the unstaged changes index..working tree):");
    for note in [&folder, &commit] {
        assert!(note.unchanged);
        assert!(matches!(lab.read(note, cx), Ok(Found::Same { .. })));
    }
    // La ligne 20 récrite dans le dossier : la note de la copie de travail a changé, pas celle du commit.
    lab.write(text(&[5, 15, 20, 30]));
    assert_eq!(elsewhere(lab.read(&folder, cx)), (20, "LIGNE 20\nligne 21".into(), false));
    assert!(matches!(lab.read(&commit, cx), Ok(Found::Same { .. })));
    // Tout est commité : plus de diff local, les lignes sont encore dans le fichier.
    lab.write(text(&[5, 15, 30]));
    git(&lab.repo, &["commit", "-qam", "tout"]);
    assert!(matches!(lab.read(&folder, cx), Ok(Found::Same { .. })));
}

/// Un diff de session sans point (Bash) se commente comme les autres, sur ses lignes et sur celles qu'on
/// déplie. Relu au harness avant l'envoi : changé, la note est détachée ; sans réponse, rien ne part et
/// rien n'est détaché.
#[gpui_kit::test]
fn sous_bash_la_session_se_commente_et_se_verifie(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let scope = DraftScope { profile: "bash".into(), task: ID.into() };
    let session = lab.store.read_with(cx, |s, _| s.changes[ID].data().unwrap().clone());
    let anchor = Anchor::of_session(&session).unwrap();
    let lines = session.files[0].lines.clone();
    let hidden = [DiffLine { kind: DiffKind::Context, a: Some(20), b: Some(20), text: "ligne 20".into() }];
    lab.drafts.update(cx, |d, cx| {
        d.add_shown_note(&scope, 0, &anchor, "src/a.rs", None, &lines, (2, 2), "Pourquoi ?", cx).unwrap();
        assert_eq!(d.add_shown_note(&scope, 1, &anchor, "src/a.rs", None, &lines, (2, 2), "Pourquoi ?", cx).unwrap_err(), ExcerptRefusal::AlreadyAdded);
        d.add_shown_note(&scope, 1, &anchor, "src/a.rs", None, &hidden, (0, 0), "Et là ?", cx).unwrap();
        // Rien ne part sans relecture.
        assert_eq!(d.check_notes(ID, "bash", Some(&session), cx), Err(ExcerptRefusal::DiffUnavailable));
    });
    let send = |cx: &mut TestAppContext| -> Result<String, ExcerptRefusal> {
        let Some((version, notes)) = lab.drafts.read_with(cx, |d, _| d.shown_notes(ID)) else { panic!("des notes à relire") };
        let read = cx.update(|cx| read_again(ID, notes, cx));
        cx.run_until_parked();
        let read = read.now_or_never().expect("relue");
        lab.drafts.update(cx, |d, cx| {
            d.apply_reading(&scope, version, read, cx)?;
            assert!(d.shown_notes(ID).is_none(), "l'envoi peut reprendre");
            d.check_notes(ID, "bash", None, cx)?;
            assert!(d.shown_notes(ID).is_some(), "une relecture vaut un seul envoi");
            d.outgoing(ID, "bash", "Regarde", cx)
        })
    };
    let head = &lab.head[..10];
    let sent = format!(
        "Regarde\n\nReview note on src/a.rs, line 30 (after side of the session diff {head}..working tree):\n```\nLIGNE 30\n```\nPourquoi ?\n\nReview note on src/a.rs, line 20 (unchanged lines, after side of the session diff {head}..working tree):\n```\nligne 20\n```\nEt là ?"
    );
    assert_eq!(send(cx), Ok(sent.clone()));
    // Le harness ne répond pas : l'envoi s'arrête avec le motif, les notes restent ancrées.
    let answer = std::mem::replace(&mut *lab.changes.lock(), Err("démon arrêté".into()));
    assert!(matches!(send(cx), Err(ExcerptRefusal::Unread { .. })));
    assert!(lab.drafts.read_with(cx, |d, _| d.excerpt_set(ID).unwrap().notes().all(|n| !n.detached)));
    *lab.changes.lock() = answer;
    assert_eq!(send(cx), Ok(sent));
    // La ligne 20 a changé dans le dossier : sa note seule est détachée, et rien ne part.
    lab.write(text(&[5, 15, 20, 30]));
    assert_eq!(send(cx), Err(ExcerptRefusal::NoteDetached { count: 1 }));
    let detached = |cx: &mut TestAppContext| lab.drafts.read_with(cx, |d, _| d.excerpt_set(ID).unwrap().notes().map(|n| n.detached).collect::<Vec<_>>());
    assert_eq!(detached(cx), [false, true]);
    // Remise en place : « Rattacher » la retrouve.
    lab.write(text(&[5, 15, 30]));
    let (version, note) = lab.drafts.read_with(cx, |d, _| (d.excerpts_version(ID), d.excerpt_set(ID).unwrap().notes().nth(1).unwrap().clone()));
    let reading = lab.read(&note, cx);
    lab.drafts.update(cx, |d, cx| d.reattach_found(&scope, version, &note.id, reading, cx).unwrap());
    assert_eq!(detached(cx), [false, false]);
}

/// Un brouillon d'avant la version 2 se relit, se vérifie et part comme avant ; une note d'une portée se
/// garde et se relit à l'identique.
#[gpui_kit::test]
fn un_ancien_brouillon_se_relit_a_cote_d_une_note_de_portee(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let local = LocalStore::memory();
    cx.update(|cx| set_local_store(cx, local.clone()));
    let (base, head) = ("0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    let excerpt = "ajout 1\najout 2";
    // Tel qu'écrit par la 0.1.5.
    let old = json!({"format": 1, "version": 1, "profile": "kernel", "task": ID, "pieces": [{
        "type": "reviewNote", "noteFormat": 1, "id": "n1", "repo": "/r", "path": "src/a.rs", "oldPath": null, "side": "after", "firstLine": 8, "lastLine": 9,
        "base": base, "head": head, "excerpt": excerpt, "masked": 0, "digest": digest(excerpt), "comment": "Nommer mieux", "detached": false,
        "preview": "Review note on src/a.rs, lines 8-9 (…)",
    }]});
    local.put(StoreName::Drafts, &format!("{ID}#extraits"), &old).unwrap();
    let restart = |cx: &mut TestAppContext| {
        lab.drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        })
    };
    restart(cx);
    let line = |n: i64, text: &str| DiffLine { kind: DiffKind::Add, a: None, b: Some(n), text: text.into() };
    let mut session: Changes = serde_json::from_value(json!({"state": "ready", "repo": "/r", "base": base, "checkpoint": head})).unwrap();
    session.files = vec![crate::harness::FileChange {
        old_path: None,
        path: "src/a.rs".into(), status: crate::harness::FileStatus::M, add: 2, del: 0, binary: false, lines: vec![line(8, "ajout 1"), line(9, "ajout 2")],
    }];
    let block = "Review note on src/a.rs, lines 8-9 (after side of the session diff 0000000aaa..1111111bbb):\n```\najout 1\najout 2\n```\nNommer mieux";
    lab.drafts.update(cx, |d, cx| {
        assert!(d.shown_notes(ID).is_none(), "rien à relire sur le disque");
        d.check_notes(ID, "kernel", Some(&session), cx).unwrap();
        assert_eq!(d.outgoing(ID, "kernel", "", cx).as_deref(), Ok(block));
    });
    // À côté d'elle, une note prise dans une autre portée.
    let shown = lab.note(DiffScope::Local, Some(Part::Unstaged), NoteSide::After, (30, 30), cx);
    let scope = DraftScope { profile: "kernel".into(), task: ID.into() };
    let anchor = Anchor { checkout: None, compared: Compared::Unstaged, repo: shown.repo.clone(), base: String::new(), head: String::new() };
    lab.drafts.update(cx, |d, cx| {
        d.add_shown_note(&scope, 1, &anchor, "src/a.rs", None, &[line(30, "LIGNE 30")], (0, 0), "Pourquoi ?", cx).unwrap();
    });
    let before = lab.drafts.read_with(cx, |d, _| d.excerpt_set(ID).unwrap().pieces.clone());
    restart(cx);
    let after = lab.drafts.read_with(cx, |d, _| d.excerpt_set(ID).unwrap().pieces.clone());
    assert_eq!(after, before);
    assert!(matches!(&after[..], [Piece::Note(a), Piece::Note(b)] if a.note_format == 1 && a.compared.is_none() && b.note_format == 2));
    assert!(lab.dir.path().exists());
}

/// « Rattacher », note d'une portée : le même texte s'il est à un seul endroit, même hors du diff ; sinon ce
/// que le diff montre aux mêmes numéros ; sinon rien, et la note reste avec son commentaire.
#[gpui_kit::test]
fn rattacher_au_texte_puis_aux_numeros_puis_dire_que_rien_ne_reste(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let view = lab.view(DiffScope::Local, cx);
    let context = |n: i64| DiffLine { kind: DiffKind::Context, a: Some(n), b: Some(n), text: format!("ligne {n}") };
    let unfolded = capture_shown(&Anchor::of_scope(&view, Some(Part::Unstaged)).unwrap(), "src/a.rs", None, &[context(20)], (0, 0), "Et ici ?", "n2".into()).unwrap();
    let changed = lab.note(DiffScope::Local, Some(Part::Unstaged), NoteSide::After, (30, 30), cx);

    // Deux lignes de plus en tête : la ligne dépliée, que le diff ne montre pas, est retrouvée dans le fichier.
    lab.write(format!("une\ndeux\n{}", text(&[5, 15, 30])));
    assert_eq!(elsewhere(lab.read(&unfolded, cx)), (22, "ligne 20".into(), true));
    // Son texte à deux endroits : ce qui est maintenant à son numéro.
    lab.write(text(&[5, 15, 30]).replace("ligne 20\n", "autre\n").replace("ligne 25\n", "ligne 20\nligne 20\n"));
    assert_eq!(elsewhere(lab.read(&unfolded, cx)), (20, "autre".into(), false));

    // Défaite : ni son texte ni son numéro ne sont dans ce diff.
    let scope = DraftScope { profile: "bash".into(), task: ID.into() };
    let anchor = Anchor { checkout: None, compared: Compared::Unstaged, repo: changed.repo.clone(), base: changed.base.clone(), head: changed.head.clone() };
    let line = [DiffLine { kind: DiffKind::Add, a: None, b: Some(30), text: "LIGNE 30".into() }];
    let id = lab.drafts.update(cx, |d, cx| d.add_shown_note(&scope, 0, &anchor, "src/a.rs", None, &line, (0, 0), "Pourquoi ?", cx).unwrap().0);
    let kept = |cx: &mut TestAppContext| lab.drafts.read_with(cx, |d, _| d.excerpt_set(ID).unwrap().notes().next().unwrap().clone());
    let lost = |cx: &mut TestAppContext| lab.drafts.read_with(cx, |d, cx| d.note_lost(ID, &id, cx));
    let send = |cx: &mut TestAppContext| {
        let (version, notes) = lab.drafts.read_with(cx, |d, _| d.shown_notes(ID)).expect("une note à relire");
        let read = cx.update(|cx| read_again(ID, notes, cx));
        cx.run_until_parked();
        let read = read.now_or_never().expect("relue");
        lab.drafts.update(cx, |d, cx| d.apply_reading(&scope, version, read, cx))
    };
    let click = |cx: &mut TestAppContext| {
        let reading = lab.read(&kept(cx), cx);
        lab.drafts.update(cx, |d, cx| {
            let seen = d.excerpts_version(ID);
            d.reattach_found(&scope, seen, &id, reading, cx)
        })
    };
    lab.write(text(&[5, 15]));
    assert_eq!(send(cx), Err(ExcerptRefusal::NoteLost { count: 1 }));
    assert!(lost(cx));
    assert_eq!(click(cx), Ok(None));
    let note = kept(cx);
    assert_eq!((note.comment.as_str(), note.excerpt.as_str(), note.detached), ("Pourquoi ?", "LIGNE 30", true), "rien n'est perdu");
    // Le diff est relu et a changé : un nouvel essai vaut la peine, l'envoi en refait un lui-même.
    lab.write(text(&[5, 15, 31]));
    lab.view(DiffScope::Local, cx);
    assert!(!lost(cx));
    assert_eq!(send(cx), Err(ExcerptRefusal::NoteDetached { count: 1 }));
    // Le numéro 30 est là, son texte est celui d'une ligne non modifiée : la note le montre avant l'envoi.
    assert!(matches!(click(cx), Ok(Some(_))));
    let note = kept(cx);
    assert_eq!((note.excerpt.as_str(), note.first_line, note.unchanged, note.detached, note.comment.as_str()), ("ligne 30", 30, true, false, "Pourquoi ?"));
    assert_eq!(send(cx), Ok(()));
}

/// « Rattacher », note de format 1, ancrée aux deux bornes du diff de session (Kernel) : les mêmes trois
/// cas. Hors du diff, ses bornes ne la vérifient plus : elle devient une note de portée et part.
#[gpui_kit::test]
fn rattacher_une_note_aux_bornes_de_la_session(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let scope = DraftScope { profile: "kernel".into(), task: ID.into() };
    // Le diff de session, du commit de départ au dernier : `lines` autour de la ligne 5.
    let point = |lines: Value, cx: &mut TestAppContext| -> Changes {
        let head = git(&lab.repo, &["rev-parse", "HEAD"]);
        let files = if lines.is_null() { json!([]) } else { json!([{"path": "src/a.rs", "status": "M", "add": 1, "del": 1, "binary": false, "lines": lines}]) };
        let session = json!({"state": "ready", "repo": lab.repo.to_string_lossy(), "base": lab.main, "checkpoint": head, "files": files});
        *lab.changes.lock() = Ok(session.clone());
        let data: Changes = serde_json::from_value(session).unwrap();
        lab.store.update(cx, |s, _| s.changes.insert(ID.into(), crate::store::ChangesSlot::Ready { data: data.clone() }));
        data
    };
    let hunk = |five: &str| json!([
        {"kind": " ", "a": 4, "b": 4, "text": "ligne 4"}, {"kind": "-", "a": 5, "b": null, "text": "ligne 5"},
        {"kind": "+", "a": null, "b": 5, "text": five}, {"kind": " ", "a": 6, "b": 6, "text": "ligne 6"}]);
    let commit = |content: String| {
        lab.write(content);
        git(&lab.repo, &["commit", "-qam", "suite"]);
    };
    let first = point(hunk("LIGNE 5"), cx);
    let ids = lab.drafts.update(cx, |d, cx| {
        let five = d.add_note(&scope, 0, &first, "src/a.rs", (2, 2), "Pourquoi cinq ?", cx).unwrap().0;
        [five, d.add_note(&scope, 1, &first, "src/a.rs", (3, 3), "Et six ?", cx).unwrap().0]
    });
    let note = |i: usize, cx: &mut TestAppContext| lab.drafts.read_with(cx, |d, _| d.excerpt_set(ID).unwrap().notes().nth(i).unwrap().clone());
    let click = |i: usize, session: &Changes, cx: &mut TestAppContext| {
        let seen = lab.drafts.read_with(cx, |d, _| d.excerpts_version(ID));
        let direct = lab.drafts.update(cx, |d, cx| d.reattach_note(&scope, seen, &ids[i], session, cx));
        assert_eq!(direct, Err(ExcerptRefusal::Missing), "son texte n'est plus dans le diff");
        let reading = lab.read(&note(i, cx), cx);
        lab.drafts.update(cx, |d, cx| d.reattach_found(&scope, seen, &ids[i], reading, cx))
    };

    // La ligne visée est récrite : son nouveau texte, aux nouvelles bornes, toujours au format 1.
    commit(text(&[]).replace("ligne 5\n", "cinq bis\n"));
    let second = point(hunk("cinq bis"), cx);
    lab.drafts.update(cx, |d, cx| assert_eq!(d.check_notes(ID, "kernel", Some(&second), cx), Err(ExcerptRefusal::NoteDetached { count: 2 })));
    assert!(matches!(click(0, &second, cx), Ok(Some(_))));
    let five = note(0, cx);
    assert_eq!((five.excerpt.as_str(), five.first_line, five.comment.as_str(), five.note_format), ("cinq bis", 5, "Pourquoi cinq ?", 1));
    assert!(five.valid() && check(&five, &second).is_ok());

    // Le diff ne montre plus que la ligne 40 : la 6, non modifiée, est retrouvée dans le fichier.
    commit(text(&[40]));
    let third = point(json!([{"kind": " ", "a": 39, "b": 39, "text": "ligne 39"}, {"kind": "-", "a": 40, "b": null, "text": "ligne 40"}, {"kind": "+", "a": null, "b": 40, "text": "LIGNE 40"}]), cx);
    assert!(matches!(click(1, &third, cx), Ok(Some(_))));
    let six = note(1, cx);
    assert_eq!((six.excerpt.as_str(), six.compared.clone(), six.unchanged, six.note_format), ("ligne 6", Some(Compared::Session), true, 2));
    assert!(six.valid());
    // La 5 n'est plus nulle part : elle reste, et le dit.
    assert_eq!(click(0, &third, cx), Ok(None));
    lab.drafts.update(cx, |d, cx| {
        assert!(d.note_lost(ID, &ids[0], cx) && !d.note_lost(ID, &ids[1], cx));
        assert_eq!(d.excerpt_set(ID).unwrap().notes().next().unwrap().comment, "Pourquoi cinq ?");
        // Retirée, l'autre part telle que sa fiche la montre.
        let seen = d.excerpts_version(ID);
        d.remove_excerpt(&scope, seen, &ids[0], cx).unwrap();
    });
    let (version, notes) = lab.drafts.read_with(cx, |d, _| d.shown_notes(ID)).unwrap();
    let read = cx.update(|cx| read_again(ID, notes, cx));
    cx.run_until_parked();
    let read = read.now_or_never().expect("relue");
    let sent = lab.drafts.update(cx, |d, cx| {
        d.apply_reading(&scope, version, read, cx).unwrap();
        d.check_notes(ID, "kernel", Some(&third), cx).unwrap();
        d.outgoing(ID, "kernel", "", cx).unwrap()
    });
    let head = third.checkpoint.as_deref().unwrap();
    assert_eq!(sent, format!("Review note on src/a.rs, line 6 (unchanged lines, after side of the session diff {}..{}):\n```\nligne 6\n```\nEt six ?", &lab.main[..10], &head[..10]));
}

#[gpui_kit::test]
fn dev_ins_88_contexte_recalcule_meme_si_la_ligne_garde_son_texte(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let mut reply = lab.changes.lock().as_ref().unwrap().clone();
    reply["checkpoint"] = json!(lab.main);
    let session: Changes = serde_json::from_value(reply.clone()).unwrap();
    let after = super::super::capture(&session, "src/a.rs", (2, 2), "Vérifier", "n".into()).unwrap();
    let shown = capture_shown(&Anchor::of_session(&session).unwrap(), &after.path, None, &session.files[0].lines, (2, 2), "Vérifier", "n".into()).unwrap();
    assert!(!after.unchanged && !shown.unchanged);
    reply["files"][0]["lines"][2] = json!({"kind":" ","a":30,"b":30,"text":"LIGNE 30"});
    reply["files"][0]["lines"].as_array_mut().unwrap().remove(1);
    *lab.changes.lock() = Ok(reply);
    for note in [&after, &shown] {
        let Ok(Found::Elsewhere(proposal)) = lab.read(note, cx) else { panic!("nouveau contexte à relire") };
        assert!(proposal.unchanged);
        assert_eq!(proposal.note_format, note.note_format);
        assert_eq!((&proposal.excerpt, proposal.first_line), (&note.excerpt, note.first_line));
        assert!(matches!(lab.read(&proposal, cx), Ok(Found::Same { .. })));
    }
}

/// Un ancien brouillon ne nommait que la destination. Le rattachement doit
/// rester un choix même si le texte, le côté et les numéros n'ont pas changé.
#[gpui_kit::test]
fn dev_ins_88_une_nouvelle_origine_ne_rattache_pas_la_note_seule(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let mut reply = lab.changes.lock().as_ref().unwrap().clone();
    let mut change: Changes = serde_json::from_value(reply.clone()).unwrap();
    let file = &change.files[0];
    let anchor = Anchor::of_session(&change).unwrap();
    let legacy = capture_shown(&anchor, &file.path, None, &file.lines, (1, 1), "Vérifier", "n".into()).unwrap();
    assert!(matches!(lab.read(&legacy, cx), Ok(Found::Same { .. })));
    reply["files"][0]["status"] = json!("R");
    reply["files"][0]["oldPath"] = json!("calculs.py");
    *lab.changes.lock() = Ok(reply.clone());
    let Ok(Found::Elsewhere(proposal)) = lab.read(&legacy, cx) else { panic!("rattachement explicite attendu") };
    assert_eq!(proposal.old_path.as_deref(), Some("calculs.py"));
    assert_eq!((&proposal.comment, &proposal.excerpt), (&legacy.comment, &legacy.excerpt));
    assert_eq!(proposal.side, NoteSide::Before);
    assert!(matches!(lab.read(&proposal, cx), Ok(Found::Same { .. })));
    reply["files"][0]["oldPath"] = json!("autre.py");
    *lab.changes.lock() = Ok(reply.clone());
    assert!(matches!(lab.read(&proposal, cx), Ok(Found::Elsewhere(n)) if n.old_path.as_deref() == Some("autre.py")));
    reply["files"][0].as_object_mut().unwrap().remove("oldPath");
    *lab.changes.lock() = Ok(reply.clone());
    let Ok(Found::Elsewhere(unknown)) = lab.read(&legacy, cx) else { panic!("origine inconnue à vérifier") };
    assert!(unknown.old_path_unknown && unknown.old_path.is_none());
    assert!(matches!(lab.read(&unknown, cx), Ok(Found::Same { .. })));
    change.files[0] = serde_json::from_value(reply["files"][0].clone()).unwrap();
    let file = DiffFile::from_harness(&change.files[0]);
    let scope = DraftScope { profile: "test".into(), task: ID.into() };
    lab.drafts.update(cx, |drafts, cx| {
        drafts.add_shown_note(&scope, 0, &anchor, &file.path, Some(&file), &change.files[0].lines, (2, 2), None, cx).unwrap();
        let quote = drafts.excerpt_set(ID).unwrap().notes().next().unwrap();
        assert!(quote.is_quote() && quote.old_path_unknown && quote.old_path.is_none());
    });
}

/// Un fichier que l'agent vient de créer se commente dans « Non commité », se vérifie avant l'envoi et suit
/// son texte, y compris une fois connu de Git.
#[gpui_kit::test]
fn un_nouveau_fichier_se_commente(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    std::fs::write(lab.repo.join("neuf.py"), "un\ndeux\n").unwrap();
    let view = lab.view(DiffScope::Local, cx);
    let file = view.files.iter().find(|f| f.path == "neuf.py").unwrap();
    assert_eq!((file.part, file.rows.len()), (Some(Part::Untracked), 2));
    let shown = ShownRows::new(file, false, &Expanded::default());
    assert!(shown.gaps.is_empty(), "montré en entier");
    let (lines, rows) = shown.note_lines((1, 1), Some(NoteSide::After));
    let note = capture_shown(&Anchor::of_scope(&view, file.part).unwrap(), "neuf.py", None, &lines, rows, "Pourquoi ?", "n1".into()).unwrap();
    assert_eq!(header(&note), "Review note on neuf.py, line 2 (after side of the unstaged changes index..working tree):");
    assert!(matches!(lab.read(&note, cx), Ok(Found::Same { .. })));
    std::fs::write(lab.repo.join("neuf.py"), "zéro\nun\ndeux\n").unwrap();
    assert_eq!(elsewhere(lab.read(&note, cx)), (3, "deux".into(), false));
    git(&lab.repo, &["add", "-N", "neuf.py"]);
    assert_eq!(elsewhere(lab.read(&note, cx)), (3, "deux".into(), false));
}

/// La vérification d'une remarque relit la portée : le panneau, s'il la montre, montre aussi ce qu'elle a
/// trouvé, sans seconde comparaison. Une autre portée affichée ne change pas.
#[gpui_kit::test]
fn le_panneau_suit_ce_que_la_verification_a_lu(cx: &mut TestAppContext) {
    let lab = Lab::new(cx);
    let note = lab.note(DiffScope::Local, Some(Part::Unstaged), NoteSide::After, (30, 30), cx);
    let line = |cx: &mut TestAppContext| cx.update(|cx| {
        let compare = DiffCompare::global(cx).read(cx);
        let view = compare.diff_of(ID).state.view().unwrap();
        (view.scope.clone(), view.files.iter().flat_map(|f| &f.rows).any(|r| r.text == "modifié encore"), compare.revision(ID))
    });
    let before = line(cx);
    assert!(!before.1);
    // Rien n'a changé : le panneau ne bouge pas.
    lab.read(&note, cx).unwrap();
    assert_eq!(line(cx), before);
    lab.write(text(&[5, 15]).replace("ligne 30\n", "modifié encore\n"));
    assert_eq!(elsewhere(lab.read(&note, cx)).1, "modifié encore");
    assert_eq!(line(cx), (DiffScope::Local, true, before.2 + 1));
    lab.view(DiffScope::Branch("main".into()), cx);
    let other = line(cx);
    lab.write(text(&[5, 15]));
    let _ = lab.read(&note, cx);
    assert_eq!(line(cx), other);
}
