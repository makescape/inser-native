//! Le raccourci de recherche, le compteur et la navigation dans les lignes déjà chargées.

use gpui_kit::{AnyWindowHandle, TestAppContext, test::TestWindowExt as _};
use inser_agents::harness::{DiffLine, FileChange, FileStatus};

use super::tests::{Bench, bench};
use super::*;

const FIND: &str = if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-f" };

impl DiffList {
    fn match_in(&self, file: usize, line: LineKey, right: bool) -> Option<std::ops::Range<usize>> {
        self.matches_in(file, line, right).find_map(|(r, current)| current.then_some(r))
    }
}

#[test]
fn dev_ins_235_deux_tons_sur_syntaxe_selection_et_texte_repetitif() {
    use gpui_kit::HighlightStyle;
    use inser_ui::tokens::{Accent, Tokens};

    for theme in [ResolvedTheme::Graphite, ResolvedTheme::Light, ResolvedTheme::Dark] {
        for accent in Accent::ALL {
            let t = Tokens::resolve(theme, accent);
            let syntax = HighlightStyle { color: Some(t.syn_keyword.into()), ..Default::default() };
            let selected = HighlightStyle { background_color: Some(t.selection.into()), ..Default::default() };
            let runs = rows::highlight_matches(
                vec![(0..2, syntax), (3..6, syntax), (7..12, selected), (18..21, syntax)],
                [(1..4, false), (5..9, true), (12..13, false)].into_iter(), &t,
            );
            assert!(runs.windows(2).all(|p| p[0].0.end <= p[1].0.start));
            let at = |i| runs.iter().find(|(r, _)| r.contains(&i)).unwrap().1;
            assert_eq!(at(0), syntax);
            assert_eq!(at(4), syntax);
            assert_eq!(at(9), selected);
            assert_eq!(at(19), syntax);
            for i in [1, 2, 3, 12] {
                assert_eq!(at(i).background_color, Some(t.accent_line.into()));
                assert_eq!(at(i).color, Some(t.fg.into()));
            }
            for i in 5..9 {
                assert_eq!(at(i).background_color, Some(t.accent.into()));
                assert_eq!(at(i).color, Some(t.on_accent.into()));
                assert_eq!(at(i).underline.is_some(), i >= 7);
            }
            assert_ne!(at(3).background_color, at(7).background_color);
        }
    }
    let runs = rows::highlight_matches(vec![], (0..100_000).map(|i| (i..i + 1, i == 42)), &Tokens::graphite());
    assert_eq!(runs.into_iter().map(|(r, _)| r).collect::<Vec<_>>(), [0..42, 42..43, 43..100_000]);
}

#[gpui_kit::test]
fn dev_ins_235_plafond_explicite_et_navigation_limitee_aux_resultats(cx: &mut TestAppContext) {
    let line = "x".repeat(100);
    let rows = vec![line.as_str(); 1_001];
    let b = mounted(cx, vec![added("fruits.txt", &rows)]);
    query(&b, cx, "x");
    count(&b, cx, "1 of 100000+");
    frame(cx, b.window, |w, cx| {
        w.press(if cfg!(target_os = "macos") { "cmd-shift-g" } else { "ctrl-shift-g" }, cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-find-count").label(), Some("100000 of 100000+"));
        assert_eq!(b.list.read(cx).match_in(0, LineKey { old: None, new: Some(1_000) }, true), Some(99..100));
    });
    query(&b, cx, "aucun");
    count(&b, cx, "No results");
}

#[gpui_kit::test]
fn dev_ins_235_texte_et_options_dans_160_pixels(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", ("", None), vec![added("fruits.txt", &["fruit"])], (160., 330.));
    cx.update(crate::review::init);
    query(&b, cx, "fruit");
    count(&b, cx, "1 of 1");
    frame(cx, b.window, |w, cx| {
        let bar = w.find("diff-find").bounds();
        let list = w.find("diff-list").bounds();
        assert_eq!(bar.size.width, px(160.));
        assert!(list.size.height > px(140.) && list.top() >= bar.bottom(), "{list:?}, {bar:?}");
        for id in ["diff-find-case", "diff-find-word", "diff-find-regex", "diff-find-count", "diff-find-previous", "diff-find-next", "diff-find-close"] {
            let item = w.find(id).bounds();
            assert!(item.top() >= bar.top() && item.left() >= bar.left() && item.right() <= bar.right()
                && item.bottom() <= bar.bottom() && item.size.width > px(0.), "{id}: {item:?}, {bar:?}");
        }
        w.click("diff-find-regex", cx);
    });
    query(&b, cx, "[");
    count(&b, cx, "Invalid pattern");
    frame(cx, b.window, |w, cx| {
        assert!(w.find("diff-find-close").bounds().right() <= px(160.));
        w.click("diff-find-close", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-find").is_none());
    });
}

#[gpui_kit::test]
fn dev_ins_235_resultat_lointain_sur_ligne_longue(cx: &mut TestAppContext) {
    let row = format!("{}motif", "avant ".repeat(120));
    let b = mounted(cx, vec![added("long.txt", &[&row])]);
    query(&b, cx, "motif");
    count(&b, cx, "1 of 1");
    frame(cx, b.window, |_, cx| {
        let list = b.list.read(cx);
        let point = list.painted.borrow()[&(1, true)].position_for_index(row.len() - 5).unwrap();
        let bounds = list.list.viewport_bounds();
        assert!(point.y >= bounds.top() + px(HEADER_HEIGHT) && point.y + list.line_h <= bounds.bottom(), "{point:?} hors de {bounds:?}");
    });
    cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(|p| p.wrap = false, cx)));
    frame(cx, b.window, |w, cx| w.press("enter", cx));
    frame(cx, b.window, |_, cx| {
        let list = b.list.read(cx);
        let point = list.painted.borrow()[&(1, true)].position_for_index(row.len() - 5).unwrap();
        let bounds = list.list.viewport_bounds();
        assert!(point.x >= bounds.left() + list.gutter(0, cx) && point.x < bounds.right(), "{point:?} hors de {bounds:?}");
    });
}

#[gpui_kit::test]
fn dev_ins_235_reduction_du_panneau_avec_et_sans_retour_a_la_ligne(cx: &mut TestAppContext) {
    let row = format!("{}motif étendu", "avant ".repeat(130));
    let b = mounted(cx, vec![added("fruits.txt", &[&row])]);
    query(&b, cx, "motif étendu");
    for wrap in [true, false] {
        resize(&b, cx, 660., 360.);
        cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(|p| p.wrap = wrap, cx)));
        frame(cx, b.window, |w, cx| w.click("diff-find-next", cx));
        count(&b, cx, "1 of 1");
        resize(&b, cx, 228., 220.);
        frame(cx, b.window, |_, cx| {
            let list = b.list.read(cx);
            let painted = list.painted.borrow();
            let cell = &painted[&(1, true)];
            let bounds = list.list.viewport_bounds();
            for offset in [row.find("motif").unwrap(), row.len()] {
                let point = cell.position_for_index(offset).unwrap();
                assert!(point.y >= bounds.top() + px(HEADER_HEIGHT) && point.y + list.line_h <= bounds.bottom()
                    && point.x >= bounds.left() + list.gutter(0, cx) && point.x <= bounds.right(),
                    "retour à la ligne {wrap} : {point:?} hors de {bounds:?}");
            }
        });
    }
}

#[gpui_kit::test]
fn dev_ins_235_grande_ligne_et_motif_complexe_restent_bornes(cx: &mut TestAppContext) {
    let long = format!("{}fin", "a".repeat(32 * 1024));
    let b = mounted(cx, vec![added("long.txt", &[&long])]);
    frame(cx, b.window, |w, cx| {
        b.list.update(cx, |l, cx| l.open_find(w, cx));
        w.render_frame(cx);
        w.click("diff-find-regex", cx);
    });
    query(&b, cx, "a.*b|a");
    count(&b, cx, "Line too long for regex");
    query(&b, cx, "(?:abcdefg){100000}");
    count(&b, cx, "Pattern too complex");
    query(&b, cx, "fin");
    frame(cx, b.window, |w, cx| w.click("diff-find-regex", cx));
    count(&b, cx, "1 of 1");
}

#[gpui_kit::test]
fn dev_ins_235_fichier_partiellement_lisible_et_depot_opaque(cx: &mut TestAppContext) {
    let mut partial = added("extrait.txt", &["présent"]);
    partial.add = 200;
    let mut binary = added("image.bin", &["présent"]);
    binary.binary = true;
    let b = mounted(cx, vec![partial, binary, added("opaque/", &["présent"])]);
    query(&b, cx, "présent");
    count(&b, cx, "1 of 1");
    assert!(b.list.read_with(cx, |l, _| l.is_open(0) && !l.is_open(1) && !l.is_open(2)));
}

#[gpui_kit::test]
fn dev_ins_235_options_de_recherche_et_erreur_locale(cx: &mut TestAppContext) {
    let b = mounted(cx, vec![added("fruits.txt", &["Prune prune pruneau prune🍋", "mûre PRUNE."])]);
    query(&b, cx, "prune");
    count(&b, cx, "1 of 5");
    frame(cx, b.window, |w, cx| w.click("diff-find-case", cx));
    count(&b, cx, "1 of 3");
    frame(cx, b.window, |w, cx| w.click("diff-find-word", cx));
    count(&b, cx, "1 of 2");
    frame(cx, b.window, |w, cx| w.click("diff-find-regex", cx));
    query(&b, cx, "(?:prune|mûre)");
    count(&b, cx, "1 of 3");
    query(&b, cx, "[");
    count(&b, cx, "Invalid pattern");
    query(&b, cx, "a*");
    count(&b, cx, "No results");
    query(&b, cx, "prune");
    count(&b, cx, "1 of 2");
    frame(cx, b.window, |w, cx| {
        w.press("escape", cx);
        w.render_frame(cx);
        w.press(FIND, cx);
        w.render_frame(cx);
        w.input("PRUNE", cx);
    });
    count(&b, cx, "1 of 5");
}

fn query(b: &Bench, cx: &mut TestAppContext, text: &str) {
    frame(cx, b.window, |w, cx| {
        b.list.update(cx, |l, cx| l.open_find(w, cx));
        w.render_frame(cx);
        w.input(text, cx);
    });
}

fn count(b: &Bench, cx: &mut TestAppContext, expected: &str) {
    frame(cx, b.window, |w, _| assert_eq!(w.find("diff-find-count").label(), Some(expected)));
}

#[gpui_kit::test]
fn dev_ins_235_texte_litteral_cotes_et_repli(cx: &mut TestAppContext) {
    let fichier = FileChange {
        old_path: None, path: "poire.txt".into(), status: FileStatus::M, add: 2, del: 2, binary: false,
        lines: vec![
            DiffLine { kind: DiffKind::Context, a: Some(1), b: Some(1), text: "🍒 ÉTÉ.*".into() },
            DiffLine { kind: DiffKind::Del, a: Some(2), b: None, text: "  été.*".into() },
            DiffLine { kind: DiffKind::Add, a: None, b: Some(2), text: "été.*".into() },
            DiffLine { kind: DiffKind::Del, a: Some(3), b: None, text: "été avant".into() },
            DiffLine { kind: DiffKind::Add, a: None, b: Some(3), text: "été après".into() },
        ],
    };
    let b = mounted(cx, vec![added("autre.txt", &["été!"]), fichier]);
    query(&b, cx, "été.*");
    count(&b, cx, "1 of 2");
    let context = LineKey { old: Some(1), new: Some(1) };
    b.list.read_with(cx, |list, _| {
        assert!(!list.is_open(0) && list.is_open(1));
        assert_eq!(list.match_in(1, context, true), Some(5..12));
    });
    cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(|p| p.split = true, cx)));
    count(&b, cx, "2 of 4");
    frame(cx, b.window, |w, cx| {
        assert_eq!(b.list.read(cx).matches_in(1, context, false).collect::<Vec<_>>(), [(5..12, false)], "le mot de la colonne voisine doit aussi être surligné");
        assert_eq!(b.list.read(cx).matches_in(1, context, true).collect::<Vec<_>>(), [(5..12, true)]);
        w.click("diff-find-previous", cx);
        w.render_frame(cx);
        assert_eq!(b.list.read(cx).match_in(1, context, false), Some(5..12));
        w.click("diff-find-next", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-find-count").label(), Some("2 of 4"));
        w.press(if cfg!(target_os = "macos") { "cmd-g" } else { "ctrl-g" }, cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-find-count").label(), Some("3 of 4"));
        let before = LineKey { old: Some(2), new: Some(2) };
        assert_eq!(b.list.read(cx).match_in(1, before, false), Some(2..9));
        w.press("enter", cx);
        assert_eq!(b.list.read(cx).match_in(1, before, true), Some(0..7));
        assert!(b.list.read(cx).selection_text(cx).is_none());
    });
    query(&b, cx, "  été");
    count(&b, cx, "1 of 1");
    query(&b, cx, "ete");
    count(&b, cx, "No results");
}

#[gpui_kit::test]
fn dev_ins_235_contexte_disponible_uniquement_et_aucun_acces_au_disque(cx: &mut TestAppContext) {
    let mut fichier = added("notes.txt", &["modification"]);
    fichier.status = FileStatus::M;
    fichier.lines[0].b = Some(41);
    let b = mounted(cx, vec![fichier]);
    query(&b, cx, "masquée");
    count(&b, cx, "No results");
    b.list.read_with(cx, |l, _| assert!(l.reads.is_empty() && l.expanded.is_empty()));
    // Une mesure de tour garde toutes les lignes, même celles hors des trois lignes de contexte.
    b.list.update(cx, |l, cx| {
        let entry = &mut l.files[0];
        let rows = &mut Rc::make_mut(&mut entry.file).rows;
        let change = rows.pop().unwrap();
        rows.extend((1..=40).map(|n| DiffRow {
            old: Some(n), new: Some(n), kind: LineKind::Context,
            text: if n == 7 { "masquée".into() } else { format!("ligne {n}") },
        }));
        rows.push(change);
        entry.turn = Some(TurnContext::new(&entry.file));
        entry.body.take();
        l.set_open(0, true, cx);
        assert_eq!(l.body(0, cx).shown.rows.len(), 4);
    });
    query(&b, cx, "MASQUÉE");
    count(&b, cx, "1 of 1");
    b.list.read_with(cx, |l, cx| {
        assert!(l.reads.is_empty() && l.expanded.is_empty());
        let shown = &l.body(0, cx).shown;
        assert_eq!(shown.rows.len(), 5);
        assert_eq!(shown.rows[0].text, "masquée");
        assert_eq!(shown.origin[0], Some(6));
    });
}

#[gpui_kit::test]
fn dev_ins_235_actualisation_filtre_portee_et_onglet_distincts(cx: &mut TestAppContext) {
    let b = mounted(cx, vec![added("verger.txt", &["mot"]), added("tests/a.rs", &["mot mot"])]);
    query(&b, cx, "mot");
    count(&b, cx, "1 of 3");
    cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(|p| p.hide_tests = true, cx)));
    count(&b, cx, "1 of 1");
    b.store.update(cx, |s, cx| {
        let mut data = s.changes["cible"].data().unwrap().clone();
        data.files[0] = added("verger.txt", &["nouveau"]);
        s.changes.insert("cible".into(), ChangesSlot::Ready { data });
        cx.notify();
    });
    count(&b, cx, "No results");
    b.store.update(cx, |s, cx| { s.epoch += 1; cx.notify(); });
    frame(cx, b.window, |w, _| assert!(w.try_find("diff-find").is_none()));
    query(&b, cx, "nouveau");
    count(&b, cx, "1 of 1");
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
        d.tasks.entry("cible".into()).or_default().scope = DiffScope::Turn(9);
        cx.notify();
    }));
    frame(cx, b.window, |w, _| assert!(w.try_find("diff-find").is_none()));
}

#[gpui_kit::test]
fn dev_ins_235_selection_et_saisie_ne_sont_pas_modifiees(cx: &mut TestAppContext) {
    let b = mounted(cx, vec![added("poire.txt", &["🍋 fruit", "autre fruit"])]);
    b.open(cx, "poire.txt");
    frame(cx, b.window, |w, cx| {
        b.list.update(cx, |l, cx| {
            l.select_rows("poire.txt", 0, 0, cx);
            w.focus(&l.focus, cx);
        });
        w.press(FIND, cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-find-count").label(), Some("1 of 1"));
        assert_eq!(b.list.read(cx).selection_text(cx).as_deref(), Some("🍋 fruit"));
        w.press("escape", cx);
        w.render_frame(cx);
        w.click("diff-comment:poire.txt:R1", cx);
        w.render_frame(cx);
        w.input("garder ce commentaire", cx);
        w.press(FIND, cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-find").is_none());
        assert!(w.try_find("diff-note").is_some());
        assert!(b.drafts.read(cx).excerpt_set("cible").is_none());
    });
    query(&b, cx, "fruit");
    count(&b, cx, "1 of 2");
    frame(cx, b.window, |w, cx| {
        w.press("enter", cx);
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(b.drafts.read(cx).excerpt_set("cible").is_none());
        assert!(w.try_find("diff-note").is_some());
        w.click("diff-note-add", cx);
        w.render_frame(cx);
        let drafts = b.drafts.read(cx);
        assert_eq!(drafts.excerpt_set("cible").unwrap().notes().next().unwrap().comment, "garder ce commentaire");
    });
}

fn added(path: &str, rows: &[&str]) -> FileChange {
    FileChange {
        path: path.into(), old_path: None, status: FileStatus::A, add: rows.len() as u32, del: 0, binary: false,
        lines: rows.iter().enumerate().map(|(i, s)| DiffLine {
            kind: DiffKind::Add, a: None, b: Some(i as i64 + 1), text: (*s).into(),
        }).collect(),
    }
}

fn frame(cx: &mut TestAppContext, window: AnyWindowHandle, act: impl FnOnce(&mut Window, &mut App)) {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.render_frame(cx);
        act(w, cx);
    }).unwrap();
}

fn mounted(cx: &mut TestAppContext, files: Vec<FileChange>) -> Bench {
    let b = bench(cx, "/r", ("", None), files, (360., 230.));
    cx.update(crate::review::init);
    b
}

fn resize(b: &Bench, cx: &mut TestAppContext, width: f32, height: f32) {
    cx.simulate_window_resize(b.window, gpui_kit::size(px(width), px(height)));
    frame(cx, b.window, |_, _| {});
}

fn last_visible(b: &Bench, cx: &mut TestAppContext) {
    frame(cx, b.window, |_, cx| {
        let list = &b.list.read(cx).list;
        let area = list.viewport_bounds();
        let last = list.bounds_for_item(6_000);
        assert!(last.is_some_and(|r| r.top() >= area.top() + px(HEADER_HEIGHT) && r.bottom() <= area.bottom()),
            "ligne 6000 hors de la liste {area:?} : {last:?}");
    });
}

#[gpui_kit::test]
fn dev_ins_235_redimensionnement_garde_le_mot_visible_sauf_apres_defilement(cx: &mut TestAppContext) {
    let mut rows = vec!["ligne"; 6_000];
    rows[5_999] = "dernière ligne";
    let b = bench(cx, "/r", ("", None), vec![added("verger.txt", &rows)], (1400., 900.));
    cx.update(crate::review::init);
    query(&b, cx, "ligne");
    frame(cx, b.window, |w, cx| w.press("shift-enter", cx));
    count(&b, cx, "6000 of 6000");
    last_visible(&b, cx);
    resize(&b, cx, 720., 480.);
    last_visible(&b, cx);
    frame(cx, b.window, |w, cx| {
        w.focus(&b.list.read(cx).focus.clone(), cx);
        w.press("home", cx);
    });
    resize(&b, cx, 480., 320.);
    count(&b, cx, "6000 of 6000");
    assert_eq!(b.list.read_with(cx, |l, _| l.list.logical_scroll_top().item_ix), 0);
    frame(cx, b.window, |w, cx| w.click("diff-find-regex", cx));
    query(&b, cx, r"dernière\s+ligne$");
    count(&b, cx, "1 of 1");
    last_visible(&b, cx);
    resize(&b, cx, 160., 248.);
    last_visible(&b, cx);
    b.list.update(cx, |l, cx| l.set_open(0, false, cx));
    resize(&b, cx, 360., 320.);
    assert!(!b.list.read_with(cx, |l, _| l.is_open(0)));
    frame(cx, b.window, |w, cx| w.click("diff-find-previous", cx));
    last_visible(&b, cx);
    resize(&b, cx, 160., 240.);
    frame(cx, b.window, |w, cx| w.click("diff-find-next", cx));
    last_visible(&b, cx);
}

#[gpui_kit::test]
fn dev_ins_235_recherche_dans_six_mille_lignes_et_retour_au_diff(cx: &mut TestAppContext) {
    let mut rows = vec!["sans résultat"; 6_000];
    rows[0] = "Été et ÉTÉ";
    rows[5_999] = "fin été";
    let b = mounted(cx, vec![added("verger.txt", &rows)]);
    b.open(cx, "verger.txt");
    frame(cx, b.window, |w, cx| {
        w.click("diff-list", cx);
        assert!(b.list.read(cx).focus.is_focused(w));
        w.press(FIND, cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-find").is_some(), "⌘F doit rechercher dans les changements");
        w.input("été", cx);
    });
    frame(cx, b.window, |w, cx| {
        assert_eq!(w.find("diff-find-count").label(), Some("1 of 3"));
        for (key, expected) in [("enter", "2 of 3"), ("enter", "3 of 3"), ("enter", "1 of 3"), ("shift-enter", "3 of 3")] {
            w.press(key, cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-find-count").label(), Some(expected));
        }
    });
    frame(cx, b.window, |w, cx| {
        let list = &b.list.read(cx).list;
        let last = list.bounds_for_item(6_000).unwrap();
        assert!(last.top() >= list.viewport_bounds().top() + px(HEADER_HEIGHT) && last.bottom() <= list.viewport_bounds().bottom());
        w.press(FIND, cx);
        w.input("absent", cx);
    });
    frame(cx, b.window, |w, cx| {
        assert_eq!(w.find("diff-find-count").label(), Some("No results"));
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-find").is_none());
        assert!(b.list.read(cx).focus.is_focused(w));
    });
}
