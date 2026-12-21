//! US47 · T248 en fenêtre GPUI : deux lecteurs, filtres différents, export, navigation clavier,
//! refus sans effet, repli statique, reprise, FR et EN. Bibliothèque jetable synthétique.

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use inser_agents::review::files::document::{fixture, open_version};
use inser_core::i18n::{Language, with_language};

use super::*;

pub(crate) fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.insert(p.strip_prefix(base).unwrap().display().to_string(), std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

pub(crate) fn setup(cx: &mut TestAppContext) {
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::persist::{Storage, set_storage};
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
    });
}

fn open(cx: &mut TestAppContext, reader: &str, opening: Opening) -> (AnyWindowHandle, Entity<DocumentView>) {
    let opening = Arc::new(opening);
    let reader = reader.to_owned();
    let options = gpui_kit::WindowOptions {
        window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds { origin: Default::default(), size: gpui_kit::size(px(720.0), px(1600.0)) })),
        ..Default::default()
    };
    let (window, view) = cx.update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| DocumentView::new(reader, opening, window, cx))).unwrap());
    cx.update_window(window, |_, w, cx| {
        let focus = view.read(cx).focus_handle().clone();
        w.focus(&focus, cx);
        w.render_frame(cx);
    })
    .unwrap();
    (window, view)
}

fn frame(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn us47_document_window_two_readers_filter_export_refuse_static_and_resume(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let s = fixture::seed(&root).unwrap();
    let before = snapshot(&root);
    let (a, b) = (s.owner.who().as_str().to_owned(), s.reader.who().as_str().to_owned());
    let (wa, va) = open(cx, &a, open_version(&s.owner, &s.report.id).unwrap());
    let (wb, vb) = open(cx, &b, open_version(&s.reader, &s.report.id).unwrap());

    cx.update_window(wa, |_, w, cx| {
        assert_eq!(w.find("doc-title").label(), Some("Rapport de mesures synthétique · v1"));
        assert_eq!(w.find("doc-count-mesures").label(), Some("6 of 6 rows"));
        // Site : Est, Nord, Sud → Nord.
        w.click("doc-filter-mesures-0-1", cx);
        w.render_frame(cx);
        assert_eq!(w.find("doc-count-mesures").label(), Some("2 of 6 rows"));
        assert!(w.try_find("doc-block-carte").is_some(), "le bloc inconnu reste à sa place, isolé");
        w.click("doc-export", cx);
    })
    .unwrap();
    cx.update_window(wb, |_, w, cx| {
        // Statut : alerte, ok → alerte. En français.
        w.click("doc-filter-mesures-2-0", cx);
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("doc-count-mesures").label(), Some("2 lignes sur 6"));
            assert_eq!(w.find("doc-export").label(), Some("Exporter la vue"));
        });
        with_language(Language::French, || w.click("doc-export", cx));
    })
    .unwrap();
    let ea = va.read_with(cx, |v, _| v.export().cloned().unwrap());
    let eb = vb.read_with(cx, |v, _| v.export().cloned().unwrap());
    assert!(ea.text.contains("Version 1 · format 1") && ea.text.contains("- Mesures : Site = Nord") && !ea.text.contains("Sud | T3"), "{}", ea.text);
    assert!(eb.text.contains("Filtres :") && eb.text.contains("- Mesures : Statut = alerte") && !eb.text.contains("Nord | T1"), "{}", eb.text);
    assert_eq!(ea.file_name, "Rapport-de-mesures-synthétique-v1-view.md");

    // Clavier : jusqu'au formulaire « relance » (5e bloc), Entrée prépare, Échap refuse.
    cx.update_window(wa, |_, w, cx| {
        for _ in 0..4 {
            w.press("down", cx);
        }
        assert_eq!(va.read(cx).state().focus, 4);
        w.render_frame(cx);
        assert_eq!(w.find("doc-block-relance").label(), Some("Block 5 of 7: form"));
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.find("doc-pending").label().unwrap().starts_with("The document asks: Use the tool mesure.relancer."));
        w.press("escape", cx);
        w.render_frame(cx);
        assert_eq!(w.find("doc-notice").label(), Some("Request refused. Nothing was done."));
        assert!(w.try_find("doc-pending").is_none());
        assert!(va.read(cx).handoff().is_none());
        w.press("home", cx);
        assert_eq!(va.read(cx).state().focus, 0);
        // Repli statique, au clavier aussi (le bouton est dans l'ordre de tabulation).
        w.click("doc-mode", cx);
        w.render_frame(cx);
        assert!(w.find("doc-static").label().unwrap().starts_with("# Rapport de mesures synthétique"));
        assert_eq!(w.find("doc-mode").label(), Some("Interactive view"));
    })
    .unwrap();
    assert!(va.read_with(cx, |v, _| v.opening().static_text()).contains("[Block carte (map) isolated: Unsupported block type]"));
    cx.run_until_parked();
    assert_eq!(snapshot(&root), before, "filtres, export, refus et repli n'écrivent rien");

    // Reprise : une nouvelle vue du même lecteur retrouve son état ; l'autre lecteur garde le sien.
    let (wa2, va2) = open(cx, &a, open_version(&s.owner, &s.report.id).unwrap());
    let st = va2.read_with(cx, |v, _| v.state().clone());
    assert_eq!(st.mode, Mode::Static);
    assert_eq!(st.filter("mesures").map(|f| f.len()), Some(1));
    let rev = va2.read_with(cx, |v, _| v.opening().revision().cloned().unwrap());
    assert_eq!(st.visible_rows(&rev, "mesures"), [0, 1]);
    assert_eq!(vb.read_with(cx, |v, _| v.state().visible_rows(&rev, "mesures")), [1, 4]);
    cx.update_window(wa2, |_, w, cx| {
        w.click("doc-mode", cx);
        w.render_frame(cx);
        w.press("end", cx);
        w.press("up", cx);
        w.press("up", cx);
        w.press("enter", cx);
    })
    .unwrap();
    // La demande refusée ne revient pas : aucun double effet.
    assert_eq!(va2.read_with(cx, |v, _| v.notice().map(str::to_owned)).as_deref(), Some("You already refused this request."));

    // Transmettre la publication : un message ordinaire, rien n'est publié.
    cx.update_window(wb, |_, w, cx| {
        for _ in 0..5 {
            w.press("down", cx);
        }
        w.press("enter", cx);
        w.render_frame(cx);
        w.click("doc-forward", cx);
        w.render_frame(cx);
        assert!(w.find("doc-handoff").label().unwrap().contains("Publish to espace partagé fictif"));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(snapshot(&root), before);
    let _ = dir;
}

#[gpui_kit::test]
fn us47_document_window_incompatible_version_shows_diagnostic_and_static_preview(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let s = fixture::seed(&dir.path().join("library")).unwrap();
    let (w, view) = open(cx, s.owner.who().as_str(), open_version(&s.owner, &s.incompatible.id).unwrap());
    frame(cx, w);
    cx.update_window(w, |_, w, cx| {
        assert_eq!(w.find("doc-diagnostic").label(), Some("Document format 2 isn’t supported by this version of Inser (format 1). Static preview below."));
        assert!(w.try_find("doc-mode").is_none(), "pas de rendu interactif à proposer");
        assert!(w.try_find("doc-blocks").is_none());
        assert!(w.find("doc-static").label().unwrap().contains("Texte relisible du format 2."));
        w.press("down", cx);
        w.click("doc-export", cx);
        with_language(Language::French, || {
            w.render_frame(cx);
            assert!(w.find("doc-diagnostic").label().unwrap().starts_with("Le format de document 2 n’est pas pris en charge"));
        });
    })
    .unwrap();
    assert_eq!(view.read_with(cx, |v, _| v.mode()), Mode::Static);
    assert!(view.read_with(cx, |v, _| v.export().unwrap().text.contains("Version 2")));
}
