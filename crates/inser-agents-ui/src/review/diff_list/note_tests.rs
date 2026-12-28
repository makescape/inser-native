//! La saisie d'une remarque dans la liste continue : lignes visées, notes ancrées, refus, blocs omis,
//! reprises. Rien ne part avant l'envoi du message.

use std::rc::Rc;

use gpui_kit::{App, AppContext as _, px, test::TestWindowExt as _};
use inser_agents::compose::drafts::{Draft, DraftFile, DraftsStore};
use inser_agents::compose::excerpts::DraftScope;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{Changes, DiffKind, DiffLine, FileChange, FileStatus};
use inser_agents::review::code_lines::{DiffFile, DiffRow};
use inser_agents::store::{AgentsStore, ChangesSlot, HarnessLink};
use inser_agents::toasts::{Clock, ToastsStore, Tone, activate_toast};
use inser_core::i18n::Language;

use inser_agents::compose::notes::shown::Compared;
use super::note::{Line, SavedNote, Side, anchor as anchor_of, append};
use super::tests::{Bench, bench};

fn rows(file: &FileChange) -> Vec<DiffRow> {
    DiffFile::from_harness(file).rows
}

fn anchor(line: &DiffLine) -> Option<Line> {
    anchor_of(&rows(&FileChange { old_path: None, path: "f".into(), status: FileStatus::M, add: 0, del: 0, binary: false, lines: vec![line.clone()] })[0])
}

fn file() -> FileChange {
    FileChange {
        old_path: None,
        path: "src/écran.ts".into(),
        status: FileStatus::M,
        add: 1,
        del: 1,
        binary: false,
        lines: vec![
            DiffLine { kind: DiffKind::Del, a: Some(12), b: None, text: "avant".into() },
            DiffLine { kind: DiffKind::Add, a: None, b: Some(13), text: "après".into() },
            DiffLine { kind: DiffKind::Context, a: Some(13), b: Some(14), text: "contexte".into() },
        ],
    }
}

#[gpui_kit::test]
fn dev_ins_88_le_plus_et_la_note_nomment_le_cote_vise(cx: &mut gpui_kit::TestAppContext) {
    let renamed = FileChange { old_path: Some("src/ancien écran.ts".into()), status: FileStatus::R, ..file() };
    let b = bench(cx, "/r", ("origine", None), vec![renamed], (580.0, 420.0));
    b.open(cx, "src/écran.ts");
    let before = "diff-comment:src/écran.ts:L12";
    let after = "diff-comment:src/écran.ts:R13";
    cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(before).label(), Some("Comment on line 12 (before) of src/ancien écran.ts"));
        assert_eq!(w.find(after).label(), Some("Comment on line 13 (after) of src/écran.ts"));
        w.click(before, cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 12 (before) of src/ancien écran.ts → src/écran.ts"));
        w.input("À revoir", cx);
        w.render_frame(cx);
        w.click("diff-note-add", cx);
        w.render_frame(cx);
        let drafts = b.drafts.read(cx);
        let n = drafts.excerpt_set("cible").unwrap().notes().next().unwrap();
        assert_eq!(n.side, inser_agents::compose::notes::NoteSide::Before);
        assert_eq!(n.display_path(), "src/ancien écran.ts → src/écran.ts");
        assert_eq!(n.excerpt, "avant");
        assert_eq!(n.comment, "À revoir");
    }).unwrap();
}

#[gpui_kit::test]
fn dev_ins_88_une_autre_origine_pendant_la_saisie_garde_le_texte_et_previent(cx: &mut gpui_kit::TestAppContext) {
    let renamed = FileChange { old_path: Some("initial.ts".into()), status: FileStatus::R, ..file() };
    let b = bench(cx, "/r", ("origine", None), vec![renamed], (580.0, 480.0));
    b.open(cx, "src/écran.ts");
    cx.update_window(b.window, |_, w, cx| {
        w.click("diff-comment:src/écran.ts:L12", cx);
        w.input("Comparer avec la base", cx);
    }).unwrap();
    cx.run_until_parked();
    b.store.update(cx, |s, cx| {
        let mut data = s.changes["cible"].data().unwrap().clone();
        data.files[0].old_path = Some("autre.ts".into());
        s.changes.insert("cible".into(), ChangesSlot::Ready { data });
        cx.notify();
    });
    cx.run_until_parked();
    cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("diff-note").label().unwrap().contains("autre.ts → src/écran.ts"));
        assert!(w.try_find("diff-note-rewritten").is_some_and(|warning| warning.label().unwrap().contains("previous path")));
        assert!(b.drafts.read(cx).excerpt_set("cible").is_none_or(|s| s.notes().next().is_none()));
        w.click("diff-note-add", cx);
        w.render_frame(cx);
        let drafts = b.drafts.read(cx);
        let n = drafts.excerpt_set("cible").unwrap().notes().next().unwrap();
        assert_eq!(n.old_path.as_deref(), Some("autre.ts"));
        assert_eq!(n.comment, "Comparer avec la base");
    }).unwrap();
}

/// La note du diff, ouverte au clic, garde sa bordure au focus.
#[gpui_kit::test]
fn la_note_du_diff_garde_sa_bordure_au_focus(cx: &mut gpui_kit::TestAppContext) {
    let b = bench(cx, "/r", ("origine", None), vec![file()], (360.0, 380.0));
    b.open(cx, "src/écran.ts");
    cx.update_window(b.window, |_, w, cx| {
        w.click("diff-comment:src/écran.ts:R13", cx);
        assert!(w.try_find("diff-note-add").is_some(), "note ouverte");
        inser_ui::assert_focus_keeps_borders!("note du diff", w, cx);
    }).unwrap();
}

#[test]
fn le_numero_vient_du_bon_cote_du_diff() {
    let f = file();
    assert_eq!(anchor(&f.lines[0]).unwrap(), Line { number: 12, last: 12, side: Side::Before });
    assert_eq!(anchor(&f.lines[1]).unwrap(), Line { number: 13, last: 13, side: Side::After });
    assert_eq!(anchor(&f.lines[2]).unwrap(), Line { number: 14, last: 14, side: Side::After });
    let mut bad = f.lines[1].clone();
    for n in [None, Some(-2), Some(0), Some(i64::MAX)] {
        bad.b = n;
        assert_eq!(anchor(&bad), None);
    }
}

/// Deux blocs : lignes 6 à 13 (retraits 8 à 10, ajouts 8 à 12), puis un trou, lignes 20 à 22
/// retirées au milieu d'un contexte.
fn lines_with_gap() -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let mut push = |kind, a: Option<i64>, b: Option<i64>, text: String| lines.push(DiffLine { kind, a, b, text });
    push(DiffKind::Context, Some(6), Some(6), "c6".into());
    push(DiffKind::Context, Some(7), Some(7), "c7".into());
    for n in 8..=10 {
        push(DiffKind::Del, Some(n), None, format!("ancien {n}"));
    }
    for n in 8..=12 {
        push(DiffKind::Add, None, Some(n), format!("nouveau {n}"));
    }
    push(DiffKind::Context, Some(11), Some(13), "c11".into());
    push(DiffKind::Context, Some(19), Some(21), "c19".into());
    for n in 20..=22 {
        push(DiffKind::Del, Some(n), None, format!("retrait {n}"));
    }
    push(DiffKind::Context, Some(23), Some(22), "c23".into());
    lines
}

// T048 : bornes inclusives sur un seul côté, sélection inversée normalisée, côté avant pour un
// retrait, refus d'une sélection à cheval sur deux côtés ou sur un trou, avec les parties
// proposées pour la scinder.
#[test]
fn plage_normalisee_sur_un_cote_et_refus_avec_scission() {
    use inser_agents::compose::notes::{NoteSide, NoteTarget, SelectionRefusal, plan, side_text};
    let lines = lines_with_gap();
    // Ajouts 8 à 12 : indices 5 à 9, dans les deux sens.
    let added = NoteTarget { side: NoteSide::After, first: 8, last: 12, rows: (5, 9) };
    assert_eq!(plan(&lines, 5, 9), Ok(added));
    assert_eq!(plan(&lines, 9, 5), Ok(added), "sélection inversée");
    assert_eq!(side_text(&lines, &added), "nouveau 8\nnouveau 9\nnouveau 10\nnouveau 11\nnouveau 12");
    // Retraits 20 à 22, choisis de 22 à 20, avec le contexte autour : côté avant, 19 à 23.
    assert_eq!(plan(&lines, 14, 12), Ok(NoteTarget { side: NoteSide::Before, first: 20, last: 22, rows: (12, 14) }));
    assert_eq!(plan(&lines, 15, 11), Ok(NoteTarget { side: NoteSide::Before, first: 19, last: 23, rows: (11, 15) }));
    // Une seule ligne, bornes incluses.
    assert_eq!(plan(&lines, 2, 2), Ok(NoteTarget { side: NoteSide::Before, first: 8, last: 8, rows: (2, 2) }));
    // Contexte seul : la version comparée (après).
    assert_eq!(plan(&lines, 0, 1), Ok(NoteTarget { side: NoteSide::After, first: 6, last: 7, rows: (0, 1) }));
    // Retraits et ajouts : deux côtés, scission proposée côté avant puis côté après.
    assert_eq!(
        plan(&lines, 1, 6),
        Err(SelectionRefusal::TwoSides {
            parts: vec![
                NoteTarget { side: NoteSide::Before, first: 7, last: 10, rows: (1, 4) },
                NoteTarget { side: NoteSide::After, first: 7, last: 9, rows: (1, 6) },
            ]
        })
    );
    // Contexte 11/13 puis 19/21 : un bloc omis entre les deux.
    let gap = plan(&lines, 10, 11);
    assert_eq!(
        gap,
        Err(SelectionRefusal::Gap {
            parts: vec![
                NoteTarget { side: NoteSide::After, first: 13, last: 13, rows: (10, 10) },
                NoteTarget { side: NoteSide::After, first: 21, last: 21, rows: (11, 11) },
            ]
        })
    );
    // Chaque partie proposée est elle-même une note valide.
    for part in gap.unwrap_err().parts() {
        assert_eq!(plan(&lines, part.rows.0, part.rows.1), Ok(*part));
    }
    assert_eq!(plan(&lines, 40, 41), Err(SelectionRefusal::NoLines));
    let mut bad = lines.clone();
    bad[5].b = Some(0);
    assert_eq!(plan(&bad, 5, 5), Err(SelectionRefusal::NoLines), "numéro invalide");
}

#[test]
fn refus_de_selection_en_deux_langues() {
    use inser_agents::compose::notes::{SelectionRefusal, plan};
    use inser_core::i18n::with_language;
    let lines = lines_with_gap();
    let two = plan(&lines, 1, 6).unwrap_err();
    let gap = plan(&lines, 10, 11).unwrap_err();
    assert_eq!(two.message(), "This selection spans removed and added lines. Keep one side to add a note.");
    assert_eq!(gap.message(), "This selection includes lines hidden from the diff. Keep one part, or open the file to read the missing lines.");
    assert_eq!(SelectionRefusal::NoLines.message(), "No line of this diff can take a note here.");
    assert_eq!(two.parts()[0].label(), "lines 7–10 (before)");
    with_language(Language::French, || {
        assert_eq!(two.message(), "Cette sélection mêle des lignes retirées et ajoutées. Garde un seul côté pour ajouter une note.");
        assert_eq!(gap.message(), "Cette sélection contient des lignes absentes du diff. Garde une partie, ou ouvre le fichier pour lire les lignes manquantes.");
        assert_eq!(SelectionRefusal::NoLines.message(), "Aucune ligne de ce diff ne peut recevoir de note ici.");
        assert_eq!(two.parts()[1].label(), "lignes 7 à 9 (après)");
        assert_eq!(gap.parts()[0].label(), "ligne 13 (après)");
        assert_eq!(two.parts()[0].keep_label(), "Garder les lignes 7 à 10 (avant)");
        assert_eq!(gap.parts()[1].keep_label(), "Garder la ligne 21 (après)");
    });
}

#[test]
fn reprise_en_texte_une_seule_fois_sans_rogner_le_message() {
    let f = file();
    let line = anchor(&f.lines[1]).unwrap();
    let mut draft = "À conserver  \n".to_string();
    assert!(!append(&mut draft, &f.path, line, "  "));
    assert!(append(&mut draft, &f.path, line, "Vérifie 🙂\nprès du bord"));
    assert_eq!(draft, "À conserver  \n\nReview of src/écran.ts:13 (after)\nCheck the reference again.\nVérifie 🙂\nprès du bord");
    assert!(append(&mut draft, &f.path, line, "Vérifie"));
    assert!(!append(&mut draft, &f.path, line, "  Vérifie 🙂\nprès du bord "));
    assert!(append(&mut draft, &f.path, Line { side: Side::Before, ..line }, "Vérifie"));
}

#[test]
fn changement_de_langue_sans_doublon_ni_traduction_du_brouillon() {
    use inser_core::i18n::with_language;
    let f = file();
    let mut draft = String::new();
    let before = anchor(&f.lines[0]).unwrap();
    let after = anchor(&f.lines[1]).unwrap();
    let body = "Vérifie 🙂\nCheck the reference again.";
    assert!(append(&mut draft, &f.path, after, body));
    with_language(Language::French, || {
        assert!(!append(&mut draft, &f.path, anchor(&f.lines[1]).unwrap(), body));
        assert!(append(&mut draft, &f.path, before, body));
    });
    assert!(!append(&mut draft, &f.path, before, body));
    assert_eq!(draft, format!(
        "Review of src/écran.ts:13 (after)\nCheck the reference again.\n{body}\n\nRevue de src/écran.ts:12 (avant)\nRéférence à revérifier.\n{body}"
    ));
}

#[gpui_kit::test]
fn du_diff_au_brouillon_sans_envoi_ni_ecrasement(cx: &mut gpui_kit::TestAppContext) {
    let b = bench(cx, "/r", ("origine", None), vec![file()], (360.0, 420.0));
    let Bench { window, drafts, store, .. } = b.clone();
    drafts.update(cx, |d, cx| d.set_draft("voisine", Draft::text("autre volet"), cx));
    b.open(cx, "src/écran.ts");
    let deleted = "diff-comment:src/écran.ts:L12";
    let added = "diff-comment:src/écran.ts:R13";
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(deleted).label(), Some("Comment on line 12 (before) of src/écran.ts"));
        assert_eq!(w.find(added).label(), Some("Comment on line 13 (after) of src/écran.ts"));
        // Au clavier : l'en-tête, la copie du chemin, puis chaque ligne.
        for id in ["diff-file:src/écran.ts", "diff-file-copy:src/écran.ts", deleted, added] {
            w.press("tab", cx);
            assert_eq!(w.find(id).focused(), Some(true), "{id}");
        }
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note-add").disabled(), Some(true));
        // Sans point de contrôle (Bash) : une note comme les autres, qui s'étend.
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 13 (after) of src/écran.ts"));
        assert!(w.try_find("diff-note-extend-up").is_some());
        w.input("Sans suite", cx);
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.find_all("diff-note-add").is_empty());
        assert_eq!(drafts.read(cx).draft("cible"), Draft::default());
        assert!(ToastsStore::global(cx).read(cx).items().is_empty());
        w.click(deleted, cx);
        w.input("Garder ce cas ?", cx);
    }).unwrap();
    cx.run_until_parked();
    let attachment = DraftFile { name: "test.txt".into(), size: 2, content: "ok".into() };
    cx.update_window(window, |_, w, cx| {
        drafts.update(cx, |d, cx| {
            d.set_draft("cible", Draft { text: "Modifié entre-temps".into(), files: vec![attachment.clone()] }, cx);
        });
        let data = store.read(cx).changes["cible"].data().unwrap().clone();
        for (link, slot) in [
            (HarnessLink::Lost { reason: "interrompu".into(), attempts: None }, ChangesSlot::Ready { data: data.clone() }),
            (HarnessLink::Ready, ChangesSlot::Loading { data: Some(data.clone()) }),
            (HarnessLink::Ready, ChangesSlot::Error { error: "relecture impossible".into(), data: Some(data.clone()) }),
        ] {
            store.update(cx, |s, cx| {
                s.link = link;
                s.changes.insert("cible".into(), slot);
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("diff-note-add").disabled(), Some(true));
            w.press("secondary-enter", cx);
            assert_eq!(drafts.read(cx).draft("cible").text, "Modifié entre-temps");
            assert!(ToastsStore::global(cx).read(cx).items().is_empty());
        }
        store.update(cx, |s, cx| {
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        // Relecture du même fichier, la saisie demeure.
        w.render_frame(cx);
        let confirm = w.find("diff-note-add");
        assert_ne!(confirm.disabled(), Some(true));
        assert!(confirm.bounds().right() <= px(360.0) && confirm.bounds().bottom() <= px(420.0));
        w.click("diff-note-add", cx);
        w.render_frame(cx);
        assert!(w.find_all("diff-note-add").is_empty());
        let draft = drafts.read(cx).draft("cible");
        assert_eq!(draft.files, [attachment]);
        assert_eq!(draft.text, "Modifié entre-temps", "le texte n'est pas touché");
        let notes: Vec<_> = drafts.read(cx).excerpt_set("cible").unwrap().notes().map(|n| (n.range_label(), n.comment.clone(), n.compared.clone())).collect();
        assert_eq!(notes, [("line 12 (before)".to_string(), "Garder ce cas ?".to_string(), Some(Compared::Session))]);
        assert_eq!(drafts.read(cx).draft("voisine").text, "autre volet");
        assert!(store.read(cx).queues.is_empty() && store.read(cx).echoes.is_empty());
    }).unwrap();
    cx.run_until_parked();
    let draft = cx.update_window(window, |_, w, cx| {
        let draft = drafts.read(cx).draft("cible");
        let toasts = ToastsStore::global(cx);
        assert_eq!(toasts.read(cx).items().len(), 1);
        assert_eq!(toasts.read(cx).items()[0].text, "Comment added to your draft.");
        toasts.update(cx, |s, cx| s.clear(cx));
        w.click(deleted, cx);
        w.input("Garder ce cas ?", cx);
        w.press("secondary-enter", cx);
        draft
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        let toasts = ToastsStore::global(cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-note-add").is_none());
        assert_eq!(drafts.read(cx).draft("cible"), draft);
        assert_eq!(drafts.read(cx).excerpt_set("cible").unwrap().notes().count(), 1);
        assert_eq!(toasts.read(cx).items().len(), 1);
        assert_eq!(toasts.read(cx).items()[0].text, "This comment is already in your draft.");
        toasts.update(cx, |s, cx| s.clear(cx));
        w.click(added, cx);
        w.input("Ce texte est périmé", cx);
        // Ni ce texte ni ce numéro ne sont encore dans le diff.
        let mut changed = file();
        changed.lines = vec![DiffLine { kind: DiffKind::Add, a: None, b: Some(40), text: "version suivante".into() }];
        store.update(cx, |s, cx| {
            let mut data = s.changes["cible"].data().unwrap().clone();
            data.files = vec![changed.clone()];
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        // L'événement de relecture peut devancer le rendu du panneau.
        w.press("secondary-enter", cx);
        w.render_frame(cx);
        assert!(w.find_all("diff-note-add").is_empty());
        assert_eq!(drafts.read(cx).draft("cible"), draft);
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let toasts = ToastsStore::global(cx);
        assert_eq!(toasts.read(cx).items().len(), 1);
        let warning = toasts.read(cx).items()[0].clone();
        assert_eq!(warning.clock, Clock::Sticky);
        assert_eq!(warning.tone, Tone::Warning);
        assert!(warning.text.contains("src/écran.ts:13 (after)"));
        assert_eq!(warning.action.as_ref().unwrap().label, "Add to draft");
        drafts.update(cx, |d, cx| {
            let mut draft = d.draft("cible");
            draft.text.push_str("\nAjout intermédiaire");
            d.set_draft("cible", draft, cx);
        });
        activate_toast(cx, warning.id);
        let recovered = drafts.read(cx).draft("cible");
        assert_eq!(recovered.files, draft.files);
        assert_eq!(recovered.text, format!("{}\nAjout intermédiaire\n\nReview of src/écran.ts:13 (after)\nCheck the reference again.\nCe texte est périmé", draft.text));
        assert_eq!(drafts.read(cx).draft("voisine").text, "autre volet");
        assert!(store.read(cx).queues.is_empty() && store.read(cx).echoes.is_empty());
        assert!(cx.read_from_clipboard().is_none());
        activate_toast(cx, warning.id);
        assert_eq!(drafts.read(cx).draft("cible"), recovered);
    });
}

/// `src/a.rs` : lignes 8 à 12 ajoutées. `src/b.rs` : lignes 20 à 22 retirées, puis un bloc omis
/// avant la ligne 40 ajoutée.
fn session_files() -> (FileChange, FileChange) {
    let line = |kind, a: Option<i64>, b: Option<i64>, text: String| DiffLine { kind, a, b, text };
    let mut a = vec![line(DiffKind::Context, Some(7), Some(7), "c7".into())];
    a.extend((1..=5).map(|k| line(DiffKind::Add, None, Some(7 + k), format!("ajout {k}"))));
    a.push(line(DiffKind::Context, Some(8), Some(13), "c8".into()));
    let mut b = vec![line(DiffKind::Context, Some(19), Some(19), "c19".into())];
    b.extend((1..=3).map(|k| line(DiffKind::Del, Some(19 + k), None, format!("retrait {k}"))));
    b.push(line(DiffKind::Context, Some(23), Some(20), "c23".into()));
    b.push(line(DiffKind::Add, None, Some(40), "loin".into()));
    (
        FileChange { old_path: None, path: "src/a.rs".into(), status: FileStatus::M, add: 5, del: 0, binary: false, lines: a },
        FileChange { old_path: None, path: "src/b.rs".into(), status: FileStatus::M, add: 1, del: 3, binary: false, lines: b },
    )
}

// T051, AC-10.1 et AC-10.2 dans la vraie vue : la sélection inversée 12 → 8 d'un fichier, puis
// 22 → 20 étendue au clavier dans l'autre, deviennent deux notes séparées du brouillon, avec
// leur côté ; une plage à cheval sur un trou ou sur deux côtés est refusée avec ses parties
// (FR/EN) sans toucher la première note ; le texte du brouillon, l'autre fil et la file restent
// intacts : rien n'est envoyé ni publié.
#[gpui_kit::test]
fn selection_de_deux_fichiers_en_notes_ancrees_et_refus_avec_scission(cx: &mut gpui_kit::TestAppContext) {
    use inser_agents::compose::excerpts::Piece;
    use inser_core::i18n::with_language;
    let (file_a, file_b) = session_files();
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![file_a, file_b], (640.0, 760.0));
    let Bench { window, list, drafts, store } = b.clone();
    drafts.update(cx, |d, cx| {
        d.set_draft("cible", Draft::text("À garder"), cx);
        d.set_draft("voisine", Draft::text("autre volet"), cx);
    });
    // Les deux fichiers sont dépliés ensemble : chaque remarque va au sien.
    b.open(cx, "src/a.rs");
    b.open(cx, "src/b.rs");
    let notes = |cx: &mut gpui_kit::TestAppContext| -> Vec<String> {
        drafts.read_with(cx, |d, _| d.excerpt_set("cible").map(|s| s.notes().map(|n| format!("{} {} {}", n.path, n.range_label(), n.comment)).collect()).unwrap_or_default())
    };
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        // De 12 à 8 : la sélection inversée couvre les lignes ajoutées.
        list.update(cx, |l, cx| l.select_rows("src/a.rs", 5, 1, cx));
        w.render_frame(cx);
        assert_eq!(w.find("diff-comment:src/a.rs:R10").label(), Some("Comment on the selected lines of src/a.rs"));
        assert_eq!(w.find("diff-comment:src/a.rs:R13").label(), Some("Comment on line 13 (after) of src/a.rs"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("diff-comment:src/a.rs:R10").label(), Some("Commenter les lignes sélectionnées de src/a.rs"));
        });
        w.render_frame(cx);
        // Un fichier voisin ne prend pas la sélection d'un autre.
        assert_eq!(w.find("diff-comment:src/b.rs:L22").label(), Some("Comment on line 22 (before) of src/b.rs"));
        w.click("diff-comment:src/a.rs:R10", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 8–12 (after) of src/a.rs"));
        w.input("Nommer mieux", cx);
        w.render_frame(cx);
        w.click("diff-note-add", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-note-add").is_none());
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(notes(cx), ["src/a.rs lines 8–12 (after) Nommer mieux"]);
    cx.update_window(window, |_, w, cx| {
        // La remarque se lit sous sa dernière ligne ; elle n'est encore que dans le brouillon.
        w.render_frame(cx);
        let shown = w.find("diff-draft-comment:n1");
        assert_eq!(shown.label(), Some("Comment in your draft on lines 8–12 (after): Nommer mieux"));
        assert!(shown.bounds().top() > w.find("diff-comment:src/a.rs:R12").bounds().top());
        assert!(shown.bounds().bottom() <= w.find("diff-comment:src/a.rs:R13").bounds().top());
    }).unwrap();
    cx.update(|cx| ToastsStore::global(cx).update(cx, |s, cx| s.clear(cx)));
    cx.update_window(window, |_, w, cx| {
        // Contexte 20 puis ligne 40 : un bloc omis entre les deux.
        w.click("diff-comment:src/b.rs:R20", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 20 (after) of src/b.rs"));
        w.input("Trou", cx);
        w.render_frame(cx);
        w.click("diff-note-extend-down", cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("diff-note-refusal").label(),
            Some("This selection includes lines hidden from the diff. Keep one part, or open the file to read the missing lines.")
        );
        assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep line 20 (after)"));
        assert_eq!(w.find(("diff-note-part", 1usize)).label(), Some("Keep line 40 (after)"));
        assert_eq!(w.find("diff-note-add").disabled(), Some(true));
        assert_eq!(w.find("diff-note-extend-down").disabled(), Some(true), "dernière ligne du diff");
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-refusal").label(),
                Some("Cette sélection contient des lignes absentes du diff. Garde une partie, ou ouvre le fichier pour lire les lignes manquantes.")
            );
            assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Garder la ligne 20 (après)"));
            assert_eq!(w.find("diff-note-extend-up").label(), Some("Ajouter la ligne au-dessus"));
            assert_eq!(w.find("diff-note-extend-down").label(), Some("Ajouter la ligne en dessous"));
        });
        w.render_frame(cx);
        // Scinder : garder la ligne 20, la note redevient possible.
        w.click(("diff-note-part", 0usize), cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-note-refusal").is_none());
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 20 (after) of src/b.rs"));
        assert_ne!(w.find("diff-note-add").disabled(), Some(true));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("diff-note").label(), Some("Commentaire, ligne 20 (après), src/b.rs"));
        });
        w.render_frame(cx);
        // Abandon : la saisie se ferme, rien n'est ajouté.
        w.click("diff-note-cancel", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-note-add").is_none());
        // Retrait 22 puis contexte et ajout : deux côtés.
        w.click("diff-comment:src/b.rs:L22", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 22 (before) of src/b.rs"));
        w.click("diff-note-extend-down", cx);
        w.click("diff-note-extend-down", cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("diff-note-refusal").label(),
            Some("This selection spans removed and added lines. Keep one side to add a note.")
        );
        assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep lines 22–23 (before)"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-refusal").label(),
                Some("Cette sélection mêle des lignes retirées et ajoutées. Garde un seul côté pour ajouter une note.")
            );
            assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Garder les lignes 22 à 23 (avant)"));
        });
        w.render_frame(cx);
        w.click("diff-note-cancel", cx);
        w.render_frame(cx);
    }).unwrap();
    assert_eq!(notes(cx), ["src/a.rs lines 8–12 (after) Nommer mieux"], "la première note reste intacte");
    cx.update_window(window, |_, w, cx| {
        // 22 étendue au clavier jusqu'à 20 : côté avant.
        w.click("diff-comment:src/b.rs:L22", cx);
        w.render_frame(cx);
        w.input("Pourquoi retirer ?", cx);
        w.render_frame(cx);
        w.click("diff-note-extend-up", cx);
        w.click("diff-note-extend-up", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 20–22 (before) of src/b.rs"));
        // Au clavier : depuis « Ajouter la ligne au-dessus », Tab atteint l'ajout, Entrée l'active.
        assert_eq!(w.find("diff-note-extend-up").focused(), Some(true));
        let mut tabs = 0;
        while w.find("diff-note-add").focused() != Some(true) && tabs < 12 {
            w.press("tab", cx);
            tabs += 1;
        }
        assert_eq!(w.find("diff-note-add").focused(), Some(true), "atteint en {tabs} tabulations");
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(notes(cx), ["src/a.rs lines 8–12 (after) Nommer mieux", "src/b.rs lines 20–22 (before) Pourquoi retirer ?"]);
    cx.update(|cx| {
        let d = drafts.read(cx);
        let set = d.excerpt_set("cible").unwrap();
        assert!(set.pieces.iter().all(|p| matches!(p, Piece::Note(_))));
        let sides: Vec<_> = set.notes().map(|n| (n.side, n.excerpt.clone())).collect();
        assert_eq!(sides[1], (inser_agents::compose::notes::NoteSide::Before, "retrait 1\nretrait 2\nretrait 3".to_string()));
        assert_eq!(d.draft("cible").text, "À garder", "le texte du brouillon n'est pas touché");
        assert_eq!(d.draft("voisine").text, "autre volet");
        assert!(d.excerpt_set("voisine").is_none());
        let s = store.read(cx);
        assert!(s.queues.is_empty() && s.echoes.is_empty(), "rien n'est envoyé");
    });
}

/// `git` pour préparer la recette, identité fixée, dans un répertoire temporaire neuf.
// Une ligne dépliée se commente, seule ou avec ses voisines du diff : la note va à la portée affichée
// quand un de ses bouts n'est pas dans le diff transmis.
#[gpui_kit::test]
fn une_ligne_depliee_recoit_une_note(cx: &mut gpui_kit::TestAppContext) {
    let (dir, repo, base, head) = gap_repo();
    let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
        data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
    }).unwrap());
    cx.update(|cx| inser_agents::compose::notes::hidden::set_block_source(cx, Some(Rc::new(BlockingCore(core)))));
    let (b, _) = gap_setup(cx, &repo, &base, &head);
    cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        w.click("diff-gap:src/b.rs:7", cx);
    }).unwrap();
    cx.run_until_parked();
    let add = |cx: &mut gpui_kit::TestAppContext, id: &'static str, more: usize, text: &str| {
        cx.update_window(b.window, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx);
            w.render_frame(cx);
            w.input(text, cx);
            w.render_frame(cx);
            for _ in 0..more {
                w.click("diff-note-extend-up", cx);
                w.render_frame(cx);
            }
            w.click("diff-note-add", cx);
        }).unwrap();
        cx.run_until_parked();
    };
    add(cx, "diff-comment:src/b.rs:R8", 0, "Seule");
    add(cx, "diff-comment:src/b.rs:R7", 1, "Avec la 6");
    let notes: Vec<_> = b.drafts.read_with(cx, |d, _| {
        d.excerpt_set("cible").unwrap().notes().map(|n| (n.range_label(), n.excerpt.clone(), n.unchanged, n.compared.clone())).collect()
    });
    assert_eq!(notes, [
        ("line 8 (after)".into(), "ligne 8".into(), true, Some(Compared::Session)),
        ("lines 6–7 (after)".into(), "ligne 6\nligne 7".to_string(), true, Some(Compared::Session)),
    ]);
    cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("diff-draft-comment:n1").label(), Some("Comment in your draft on line 8 (after): Seule"));
    }).unwrap();
}

// Pendant la saisie : l'aide est entière ou absente selon la place, et la ligne visée n'a plus son « + »,
// même sous le pointeur ; il revient quand la saisie se ferme.
#[gpui_kit::test]
fn aide_et_bouton_pendant_la_saisie(cx: &mut gpui_kit::TestAppContext) {
    let line = |kind, a, b, text: &str| DiffLine { kind, a, b, text: text.into() };
    let lines = vec![line(DiffKind::Add, None, Some(1), "un"), line(DiffKind::Add, None, Some(2), "deux")];
    let file = FileChange { old_path: None, path: "c.rs".into(), status: FileStatus::A, add: 2, del: 0, binary: false, lines };
    for (width, helped) in [(560.0, true), (310.0, false)] {
        let b = bench(cx, "/r", (BASE, Some(POINT)), vec![file.clone()], (width, 500.0));
        b.open(cx, "c.rs");
        cx.update_window(b.window, |_, w, cx| {
            w.render_frame(cx);
            w.click("diff-comment:c.rs:R1", cx);
            w.render_frame(cx);
            w.render_frame(cx);
            let (hint, cancel) = (w.find("diff-note-hint"), w.find("diff-note-cancel").bounds());
            assert_eq!(hint.visible(), helped, "{width}");
            assert!(!helped || hint.bounds().right() <= cancel.left());
            assert!(w.find("diff-note-add").bounds().right() <= px(width));
            assert!(w.try_find("diff-comment:c.rs:R1").is_none());
            assert!(w.try_find("diff-comment:c.rs:R2").is_some());
            w.click("diff-note-cancel", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(b.window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("diff-comment:c.rs:R1").is_some());
        }).unwrap();
    }
}

// Une plage à cheval sur les deux côtés se scinde aussi du côté des ajouts : la note garde les
// lignes ajoutées et leur texte, pas celles qui sont retirées.
#[gpui_kit::test]
fn la_partie_ajoutee_d_une_plage_a_deux_cotes(cx: &mut gpui_kit::TestAppContext) {
    let line = |kind, a, b, text: &str| DiffLine { kind, a, b, text: text.into() };
    let lines = vec![
        line(DiffKind::Del, Some(4), None, "ancien 1"),
        line(DiffKind::Del, Some(5), None, "ancien 2"),
        line(DiffKind::Add, None, Some(4), "nouveau 1"),
        line(DiffKind::Add, None, Some(5), "nouveau 2"),
    ];
    let file = FileChange { old_path: None, path: "src/c.rs".into(), status: FileStatus::M, add: 2, del: 2, binary: false, lines };
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![file], (640.0, 500.0));
    b.open(cx, "src/c.rs");
    cx.update_window(b.window, |_, w, cx| {
        b.list.update(cx, |l, cx| l.select_rows("src/c.rs", 0, 3, cx));
        w.render_frame(cx);
        w.click("diff-comment:src/c.rs:R5", cx);
        w.render_frame(cx);
        w.input("Pourquoi deux ?", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note-add").disabled(), Some(true));
        assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep lines 4–5 (before)"));
        assert_eq!(w.find(("diff-note-part", 1usize)).label(), Some("Keep lines 4–5 (after)"));
        w.click(("diff-note-part", 1usize), cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 4–5 (after) of src/c.rs"));
        w.click("diff-note-add", cx);
    }).unwrap();
    cx.run_until_parked();
    let kept = b.drafts.read_with(cx, |d, _| d.excerpt_set("cible").unwrap().notes().map(|n| (n.side, n.excerpt.clone(), n.comment.clone())).collect::<Vec<_>>());
    assert_eq!(kept, [(inser_agents::compose::notes::NoteSide::After, "nouveau 1\nnouveau 2".to_string(), "Pourquoi deux ?".to_string())]);
}

pub(super) fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git doit être installé pour ce test");
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Dépôt synthétique : `src/b.rs`, 30 lignes, dont 5 et 25 récrites au dernier point, puis une
/// modification locale. Rend (dossier, racine, base, dernier point).
fn gap_repo() -> (tempfile::TempDir, std::path::PathBuf, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("dépôt");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let text = |upper: &[u32]| -> String {
        (1..=30u32).map(|n| if upper.contains(&n) { format!("LIGNE {n}\n") } else { format!("ligne {n}\n") }).collect()
    };
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("src/b.rs"), text(&[])).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("src/b.rs"), text(&[5, 25])).unwrap();
    git(&repo, &["commit", "-qam", "tour"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("src/b.rs"), "modification locale\n").unwrap();
    (dir, repo, base, head)
}

/// Le diff de session de `src/b.rs` : lignes 7 à 23 omises entre les deux blocs.
pub(super) fn gap_file() -> FileChange {
    let line = |kind, a: Option<i64>, b: Option<i64>, text: &str| DiffLine { kind, a, b, text: text.into() };
    let lines = vec![
        line(DiffKind::Context, Some(4), Some(4), "ligne 4"),
        line(DiffKind::Del, Some(5), None, "ligne 5"),
        line(DiffKind::Add, None, Some(5), "LIGNE 5"),
        line(DiffKind::Context, Some(6), Some(6), "ligne 6"),
        line(DiffKind::Context, Some(24), Some(24), "ligne 24"),
        line(DiffKind::Del, Some(25), None, "ligne 25"),
        line(DiffKind::Add, None, Some(25), "LIGNE 25"),
        line(DiffKind::Context, Some(26), Some(26), "ligne 26"),
    ];
    FileChange { old_path: None, path: "src/b.rs".into(), status: FileStatus::M, add: 2, del: 2, binary: false, lines }
}

/// La vraie source locale (`CoreBlockSource::on_core`, runtime et backend de `Core`), attendue sur
/// place : le planificateur de test refuse un réveil venu d'un fil tokio.
pub(super) struct BlockingCore(pub(super) std::sync::Arc<inser_core::Core>);

impl inser_agents::compose::notes::hidden::BlockSource for BlockingCore {
    fn read(&self, request: inser_agents::compose::notes::hidden::BlockRequest, _: &App)
        -> futures::future::LocalBoxFuture<'static, Result<inser_core::git::read_lines::LineBlock, String>> {
        use futures::FutureExt as _;
        let read = inser_agents::compose::notes::hidden::CoreBlockSource::on_core(self.0.clone(), request);
        futures::future::ready(self.0.runtime().block_on(read)).boxed_local()
    }
}

const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const POINT: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

type Setup = (Bench, Changes);

fn gap_setup(cx: &mut gpui_kit::TestAppContext, repo: &std::path::Path, base: &str, head: &str) -> Setup {
    let b = bench(cx, &repo.to_string_lossy(), (base, Some(head)), vec![gap_file()], (640.0, 620.0));
    b.drafts.update(cx, |d, cx| d.set_draft("cible", Draft::text("À garder"), cx));
    b.open(cx, "src/b.rs");
    let changes = b.store.read_with(cx, |s, _| s.changes["cible"].data().unwrap().clone());
    (b, changes)
}

fn untouched(repo: &std::path::Path, head: &str) {
    assert_eq!(git(repo, &["rev-parse", "HEAD"]), head, "HEAD inchangé");
    assert_eq!(git(repo, &["status", "--porcelain"]), "M src/b.rs", "seule la modification locale de la recette");
    assert_eq!(std::fs::read_to_string(repo.join("src/b.rs")).unwrap(), "modification locale\n");
}

// AC-10.2 « charger le bloc omis » dans la vraie vue : la sélection 6 → 24 traverse un bloc omis ;
// elle est refusée avec ses parties et « Charger les lignes masquées » (FR/EN). Les lignes sont
// lues dans le dépôt local synthétique au dernier point de la session, `plan` est rappelé, et la
// note 6 à 24 (après) devient une pièce séparée, vérifiée contre le diff de session. La note déjà
// présente, le texte du brouillon, la file et le dépôt restent intacts.
#[gpui_kit::test]
fn bloc_omis_charge_a_la_revision_de_session_puis_note_separee(cx: &mut gpui_kit::TestAppContext) {
    use inser_agents::compose::notes::hidden::set_block_source;
    use inser_core::i18n::with_language;
    let (dir, repo, base, head) = gap_repo();
    let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
        data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
    }).unwrap());
    let (b, changes) = gap_setup(cx, &repo, &base, &head);
    let Bench { window, list, drafts, store } = b.clone();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(BlockingCore(core.clone())))));
    // Une note déjà présente sur la ligne 4 : elle ne doit pas bouger.
    let scope = cx.update(|cx| DraftScope { profile: crate::thread::excerpt_inbox::current_profile(cx), task: "cible".into() });
    let first = cx.update(|cx| drafts.update(cx, |d, cx| {
        let seen = d.excerpts_version("cible");
        d.add_note(&scope, seen, &changes, "src/b.rs", (0, 0), "Garder", cx).unwrap();
        d.excerpt_set("cible").unwrap().notes().next().unwrap().clone()
    }));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        list.update(cx, |l, cx| l.select_rows("src/b.rs", 4, 3, cx));
        w.render_frame(cx);
        w.click("diff-comment:src/b.rs:R6", cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("diff-note-refusal").label(),
            Some("This selection includes lines hidden from the diff. Keep one part, or open the file to read the missing lines.")
        );
        assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep line 6 (after)"));
        assert_eq!(w.find(("diff-note-part", 1usize)).label(), Some("Keep line 24 (after)"));
        assert_eq!(w.find("diff-note-load").label(), Some("Load the hidden lines"));
        assert_eq!(w.find("diff-note-add").disabled(), Some(true));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("diff-note-load").label(), Some("Charger les lignes masquées"));
        });
        w.render_frame(cx);
        w.input("Pourquoi ce bloc ?", cx);
        w.render_frame(cx);
        w.click("diff-note-load", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("diff-note-refusal").is_none());
        assert!(w.try_find("diff-note-load").is_none());
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 6–24 (after) of src/b.rs"));
        let short = &head[..10];
        assert_eq!(w.find("diff-note-loaded").label().map(str::to_string), Some(format!("17 hidden lines loaded at revision {short} (after).")));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("diff-note-loaded").label().map(str::to_string), Some(format!("17 lignes masquées chargées à la révision {short} (après).")));
            assert_eq!(w.find("diff-note").label(), Some("Commentaire, lignes 6 à 24 (après), src/b.rs"));
        });
        w.render_frame(cx);
        assert_ne!(w.find("diff-note-add").disabled(), Some(true));
        w.click("diff-note-add", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-note-add").is_none());
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let d = drafts.read(cx);
        let set = d.excerpt_set("cible").unwrap();
        let all: Vec<_> = set.notes().cloned().collect();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], first, "l'autre note est intacte");
        let note = &all[1];
        assert_eq!((note.path.as_str(), note.range_label(), note.comment.as_str()), ("src/b.rs", "lines 6–24 (after)".to_string(), "Pourquoi ce bloc ?"));
        assert_eq!((note.base.as_str(), note.head.as_str()), (base.as_str(), head.as_str()));
        assert_eq!(note.excerpt, (6..=24).map(|n| format!("ligne {n}")).collect::<Vec<_>>().join("\n"));
        assert_eq!(inser_agents::compose::notes::check(note, &changes), Ok(()), "vérifiée contre le diff de session réel");
        assert_eq!(d.draft("cible").text, "À garder");
        let s = store.read(cx);
        assert!(s.queues.is_empty() && s.echoes.is_empty(), "rien n'est envoyé");
    });
    // Avant l'envoi, le contrôle des notes accepte la note sur le bloc chargé.
    let profile = scope.profile.clone();
    cx.update(|cx| drafts.update(cx, |d, cx| assert_eq!(d.check_notes("cible", &profile, Some(&changes), cx), Ok(()))));
    untouched(&repo, &head);
}

type Answer = futures::channel::oneshot::Sender<Result<inser_core::git::read_lines::LineBlock, String>>;
type HeldCall = (inser_agents::compose::notes::hidden::BlockRequest, Option<Answer>);

/// Une source dont la réponse est donnée par le test.
#[derive(Clone, Default)]
struct Held(Rc<std::cell::RefCell<Vec<HeldCall>>>);

impl inser_agents::compose::notes::hidden::BlockSource for Held {
    fn read(&self, request: inser_agents::compose::notes::hidden::BlockRequest, _: &App)
        -> futures::future::LocalBoxFuture<'static, Result<inser_core::git::read_lines::LineBlock, String>> {
        use futures::FutureExt as _;
        let (tx, rx) = futures::channel::oneshot::channel();
        self.0.borrow_mut().push((request, Some(tx)));
        rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
    }
}

// AC-10.2, refus : sans dépôt local, bornes changées pendant la lecture, révision absente du
// dépôt. Chaque fois, le motif est dit (FR/EN), la scission reste proposée, rien n'est ajouté.
#[gpui_kit::test]
fn bloc_omis_refuse_sans_depot_local_ou_si_la_revision_change(cx: &mut gpui_kit::TestAppContext) {
    use inser_agents::compose::notes::hidden::set_block_source;
    use inser_core::git::read_lines::LineBlock;
    use inser_core::i18n::with_language;
    let (dir, repo, base, head) = gap_repo();
    let (b, _) = gap_setup(cx, &repo, &base, &head);
    let Bench { window, list, drafts, store } = b.clone();
    let no_notes = |cx: &mut gpui_kit::TestAppContext| drafts.read_with(cx, |d, _| d.excerpt_set("cible").is_none_or(|s| s.notes().next().is_none()));
    // 1. Aucun dépôt local déclaré.
    cx.update(|cx| set_block_source(cx, None));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        list.update(cx, |l, cx| l.select_rows("src/b.rs", 3, 4, cx));
        w.render_frame(cx);
        w.click("diff-comment:src/b.rs:R6", cx);
        w.input("Bloc", cx);
        w.render_frame(cx);
        w.click("diff-note-load", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find("diff-note-load-refusal").label(),
            Some("Hidden lines can only be loaded from a local Git repository. Keep one part instead.")
        );
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-load-refusal").label(),
                Some("Les lignes masquées ne se chargent que depuis un dépôt Git local. Garde plutôt une partie.")
            );
        });
        w.render_frame(cx);
        assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep line 6 (after)"), "la scission reste proposée");
        assert_eq!(w.find("diff-note-add").disabled(), Some(true));
    }).unwrap();
    assert!(no_notes(cx));

    // 2. Le dernier point change pendant la lecture : la réponse est écartée.
    let held = Held::default();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(held.clone()))));
    cx.update_window(window, |_, w, cx| {
        w.click("diff-note-load", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note-loading").label(), Some("Loading the hidden lines…"));
        assert_eq!(w.find("diff-note-load").disabled(), Some(true));
        assert!(w.try_find("diff-note-load-refusal").is_none());
    }).unwrap();
    cx.run_until_parked();
    let request = held.0.borrow()[0].0.clone();
    assert_eq!((request.rev.as_deref(), request.path.as_str(), request.first, request.last), (Some(head.as_str()), "src/b.rs", 6, 24));
    let moved = "2222222ccccccccccccccccccccccccccccccccc";
    store.update(cx, |s, cx| {
        let mut data = s.changes["cible"].data().unwrap().clone();
        data.checkpoint = Some(moved.into());
        s.changes.insert("cible".into(), ChangesSlot::Ready { data });
        cx.notify();
    });
    let tx = held.0.borrow_mut()[0].1.take().unwrap();
    let _ = tx.send(Ok(LineBlock {
        commit: Some(head.clone()), path: "src/b.rs".into(), first: 6, lines: (6..=24).map(|n| format!("ligne {n}")).collect(), total: 30,
    }));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find("diff-note-load-refusal").label(),
            Some("The session diff changed while loading the hidden lines. Nothing was added; select the lines again.")
        );
        assert!(w.try_find("diff-note-loaded").is_none());
        assert!(w.try_find("diff-note-refusal").is_some(), "la sélection reste refusée");
        assert_eq!(w.find("diff-note-add").disabled(), Some(true));
    }).unwrap();
    assert!(no_notes(cx));

    // 3. Révision absente du dépôt synthétique : refus de Git, dit tel quel.
    let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
        data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
    }).unwrap());
    cx.update(|cx| set_block_source(cx, Some(Rc::new(BlockingCore(core)))));
    let unknown = "0123456789abcdef0123456789abcdef01234567";
    store.update(cx, |s, cx| {
        let mut data = s.changes["cible"].data().unwrap().clone();
        data.checkpoint = Some(unknown.into());
        s.changes.insert("cible".into(), ChangesSlot::Ready { data });
        cx.notify();
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("diff-note-load", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("diff-note-load-refusal").label(), Some("Hidden lines not loaded: The file changed since this diff. Reload the changes."));
        // Scinder reste possible : garder la ligne 24.
        w.click(("diff-note-part", 1usize), cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-note-refusal").is_none() && w.try_find("diff-note-load-refusal").is_none());
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 24 (after) of src/b.rs"));
    }).unwrap();
    assert!(no_notes(cx));
    cx.update(|cx| assert_eq!(drafts.read(cx).draft("cible").text, "À garder"));
    untouched(&repo, &head);
}

// AC-10.2, interruption et reprise : une saisie annulée pendant la lecture écarte la réponse sans
// rien dire ; un diff relu autrement pendant la lecture garde la saisie et le dit, une fois ; une
// nouvelle demande sur le diff revenu aboutit, une seule note est ajoutée.
#[gpui_kit::test]
fn bloc_omis_interrompu_puis_repris(cx: &mut gpui_kit::TestAppContext) {
    use inser_agents::compose::notes::hidden::set_block_source;
    use inser_core::git::read_lines::LineBlock;
    let (dir, repo, base, head) = gap_repo();
    let (b, changes) = gap_setup(cx, &repo, &base, &head);
    let Bench { window, list, drafts, store } = b.clone();
    let held = Held::default();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(held.clone()))));
    let block = || LineBlock { commit: Some(head.clone()), path: "src/b.rs".into(), first: 6, lines: (6..=24).map(|n| format!("ligne {n}")).collect(), total: 30 };
    let open_and_load = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            list.update(cx, |l, cx| l.select_rows("src/b.rs", 3, 4, cx));
            w.render_frame(cx);
            w.click("diff-comment:src/b.rs:R6", cx);
            w.input("Bloc", cx);
            w.render_frame(cx);
            w.click("diff-note-load", cx);
        }).unwrap();
        cx.run_until_parked();
    };
    // 1. Annulée pendant la lecture.
    open_and_load(cx);
    cx.update_window(window, |_, w, cx| {
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-note").is_none());
    }).unwrap();
    let _ = held.0.borrow_mut()[0].1.take().unwrap().send(Ok(block()));
    cx.run_until_parked();
    cx.update(|cx| assert!(ToastsStore::global(cx).read(cx).items().is_empty(), "annulation : rien à dire"));
    // 2. Le fichier change pendant la lecture : la réponse est écartée, la saisie reste et le dit.
    open_and_load(cx);
    let mut changed = gap_file();
    changed.lines[3].text = "ligne six".into();
    store.update(cx, |s, cx| {
        let mut data = s.changes["cible"].data().unwrap().clone();
        data.files = vec![changed.clone()];
        s.changes.insert("cible".into(), ChangesSlot::Ready { data });
        cx.notify();
    });
    cx.run_until_parked();
    let _ = held.0.borrow_mut()[1].1.take().unwrap().send(Ok(block()));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find("diff-note-load-refusal").label(),
            Some("The session diff changed while loading the hidden lines. Nothing was added; select the lines again.")
        );
        assert_eq!(w.find("diff-note-rewritten").label(), Some("These lines changed while you were writing. Check them before adding the comment."));
        assert!(ToastsStore::global(cx).read(cx).items().is_empty(), "dit une seule fois");
    }).unwrap();
    assert!(drafts.read_with(cx, |d, _| d.excerpt_set("cible").is_none_or(|s| s.notes().next().is_none())));
    // 3. Reprise sur le diff revenu : la vraie source locale lit le bloc, une seule note.
    let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
        data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
    }).unwrap());
    cx.update(|cx| set_block_source(cx, Some(Rc::new(BlockingCore(core)))));
    store.update(cx, |s, cx| {
        s.changes.insert("cible".into(), ChangesSlot::Ready { data: changes.clone() });
        cx.notify();
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("diff-note-load", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 6–24 (after) of src/b.rs"));
        w.click("diff-note-add", cx);
    }).unwrap();
    cx.run_until_parked();
    let ranges: Vec<String> = drafts.read_with(cx, |d, _| d.excerpt_set("cible").map(|s| s.notes().map(|n| n.range_label()).collect()).unwrap_or_default());
    assert_eq!(ranges, ["lines 6–24 (after)"]);
    untouched(&repo, &head);
}

#[gpui_kit::test]
fn reconnexion_et_recuperation_seulement_dans_la_session_d_origine(cx: &mut gpui_kit::TestAppContext) {
    let storage = LocalStore::memory();
    let (store, note) = cx.update(|cx| {
        set_local_store(cx, storage.clone());
        let store = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, store.clone());
        let note = Rc::new(SavedNote {
            store: store.downgrade(), task: "cible".into(), repo: "/r".into(), path: "f.rs".into(),
            line: Line { number: 2, last: 2, side: Side::Before }, text: "Ma remarque".into(),
        });
        note.clone().offer(cx);
        (store, note)
    });
    cx.run_until_parked();
    let toasts = cx.update(ToastsStore::global);
    let drafts = cx.update(DraftsStore::global);
    cx.update(|cx| assert_eq!(toasts.read(cx).items()[0].action.as_ref().unwrap().label, "Copy"));
    store.update(cx, |s, cx| {
        s.tasks.insert("cible".into(), serde_json::from_value(serde_json::json!({
            "taskId": "cible", "repo": "/r", "engine": "codex", "state": "idle"
        })).unwrap());
        s.link = HarnessLink::Ready;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(toasts.read(cx).items().len(), 1);
        let warning = toasts.read(cx).items()[0].clone();
        assert_eq!(warning.action.as_ref().unwrap().label, "Add to draft");
        assert!(!warning.text.contains("Diff modifié"));
        // L'identifiant seul ne suffit pas si le projet change avant le clic.
        store.update(cx, |s, _| s.tasks.get_mut("cible").unwrap().repo = "/autre".into());
        activate_toast(cx, warning.id);
        assert_eq!(drafts.read(cx).draft("cible"), Draft::default());
        let fallback = toasts.read(cx).items()[0].clone();
        assert_eq!(fallback.action.as_ref().unwrap().label, "Copy");
        assert_eq!(fallback.clock, Clock::Sticky);
        assert!(cx.read_from_clipboard().is_none());
        // Le presse-papiers de TestPlatform est propre à ce test, en mémoire.
        activate_toast(cx, fallback.id);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("Ma remarque"));
        assert!(toasts.read(cx).items().is_empty());

        store.update(cx, |s, _| s.tasks.get_mut("cible").unwrap().repo = "/r".into());
        storage.set_failing(Some("échec simulé"));
        note.offer(cx);
        let id = toasts.read(cx).items()[0].id;
        activate_toast(cx, id);
        assert!(drafts.read(cx).draft("cible").text.ends_with("Ma remarque"));
        let fallback = &toasts.read(cx).items()[0];
        assert_eq!(fallback.clock, Clock::Sticky);
        assert_eq!(fallback.action.as_ref().unwrap().label, "Copy");
        assert!(fallback.text.contains("not saved"));
    });
}

// Le diff est relu pendant qu'on écrit : la saisie garde son texte et son focus, et suit ses lignes. Les
// mêmes, décalées : sans un mot. Récrites : un avis, montré avant tout ajout. Parties : voir
// `du_diff_au_brouillon_sans_envoi_ni_ecrasement`.
#[gpui_kit::test]
fn la_saisie_suit_ses_lignes_dans_un_diff_relu(cx: &mut gpui_kit::TestAppContext) {
    let (base, point) = ("0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", ["1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "2222222ccccccccccccccccccccccccccccccccc", "3333333ddddddddddddddddddddddddddddddddd"]);
    let b = bench(cx, "/r", (base, Some(point[0])), vec![file()], (420.0, 420.0));
    let Bench { window, drafts, store, .. } = b.clone();
    b.open(cx, "src/écran.ts");
    // Le diff de session relu à un nouveau point, `lines` avant la fin.
    let reread = |head: &str, lines: Vec<DiffLine>, cx: &mut gpui_kit::TestAppContext| {
        store.update(cx, |s, cx| {
            let mut data = s.changes["cible"].data().unwrap().clone();
            (data.checkpoint, data.files[0].lines) = (Some(head.into()), lines);
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
    };
    let add = |n: i64, text: &str| DiffLine { kind: DiffKind::Add, a: None, b: Some(n), text: text.into() };
    let lines = |shift: i64, text: &str| {
        let mut lines = vec![file().lines[0].clone()];
        lines.extend((0..shift).map(|k| add(13 + k, "de plus")));
        lines.extend([add(13 + shift, text), DiffLine { kind: DiffKind::Context, a: Some(13), b: Some(14 + shift), text: "contexte".into() }]);
        lines
    };
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("diff-comment:src/écran.ts:R13", cx);
        w.input("Pourquoi ", cx);
    }).unwrap();
    cx.run_until_parked();
    // Deux lignes de plus au-dessus.
    reread(point[1], lines(2, "après"), cx);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 15 (after) of src/écran.ts"));
        assert!(w.try_find("diff-note-rewritten").is_none());
        // La frappe continue dans la même saisie.
        w.input("ce mot ?", cx);
    }).unwrap();
    cx.run_until_parked();
    // La ligne est récrite pendant que « ⌘ Entrée » est déjà en route : rien n'est ajouté sans avoir été vu.
    reread(point[2], lines(2, "version suivante"), cx);
    cx.update_window(window, |_, w, cx| {
        w.press("secondary-enter", cx);
        assert!(drafts.read(cx).excerpt_set("cible").is_none());
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 15 (after) of src/écran.ts"));
        assert_eq!(w.find("diff-note-rewritten").label(), Some("These lines changed while you were writing. Check them before adding the comment."));
        inser_core::i18n::with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("diff-note-rewritten").label(), Some("Ces lignes ont changé pendant la saisie. Vérifie-les avant d’ajouter le commentaire."));
        });
        assert!(ToastsStore::global(cx).read(cx).items().is_empty());
        w.press("secondary-enter", cx);
    }).unwrap();
    cx.run_until_parked();
    drafts.read_with(cx, |d, _| {
        let notes: Vec<_> = d.excerpt_set("cible").unwrap().notes().map(|n| (n.first_line, n.excerpt.as_str(), n.comment.as_str(), n.head.as_str())).collect();
        assert_eq!(notes, [(15, "version suivante", "Pourquoi ce mot ?", point[2])]);
    });
}
