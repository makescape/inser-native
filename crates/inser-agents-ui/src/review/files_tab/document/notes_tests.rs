//! US47 · T248 en fenêtre GPUI : annotations privées du lecteur (ajout, modification, Échap,
//! FR et EN, vue statique, reprise, isolement de deux lecteurs, aucun export ni écriture) et
//! repli statique lisible au clavier. Bibliothèque jetable synthétique.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use inser_agents::review::files::document::{fixture, open_version};
use inser_core::i18n::{Language, with_language};

use super::tests::{setup, snapshot};
use super::*;

fn open_sized(cx: &mut TestAppContext, reader: &str, opening: Opening, height: f32) -> (AnyWindowHandle, Entity<DocumentView>) {
    let opening = Arc::new(opening);
    let reader = reader.to_owned();
    let options = gpui_kit::WindowOptions {
        window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds { origin: Default::default(), size: gpui_kit::size(px(720.0), px(height)) })),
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

#[gpui_kit::test]
fn us47_document_window_reader_notes_are_private_never_exported_and_resume(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let s = fixture::seed(&root).unwrap();
    let before = snapshot(&root);
    let (a, b) = (s.owner.who().as_str().to_owned(), s.reader.who().as_str().to_owned());
    let (wa, va) = open_sized(cx, &a, open_version(&s.owner, &s.report.id).unwrap(), 1600.0);
    let (wb, _vb) = open_sized(cx, &b, open_version(&s.reader, &s.report.id).unwrap(), 1600.0);

    cx.update_window(wa, |_, w, cx| {
        assert_eq!(w.find("doc-note-edit-mesures").label(), Some("Add note"));
        assert!(w.try_find("doc-note-mesures").is_none());
        w.click("doc-note-edit-mesures", cx);
        w.render_frame(cx);
        assert_eq!(va.read(cx).editing_note(), Some("mesures"));
        assert_eq!(w.find("doc-note-save").label(), Some("Save note"));
        let input = va.read(cx).note_input.clone();
        input.update(cx, |i, cx| i.set_value("T2 à revérifier", w, cx));
        w.click("doc-note-save", cx);
        w.render_frame(cx);
        assert_eq!(va.read(cx).editing_note(), None);
        assert_eq!(w.find("doc-note-mesures").label(), Some("Your note: T2 à revérifier"));
        assert_eq!(w.find("doc-note-edit-mesures").label(), Some("Edit note"));
        assert_eq!(w.find("doc-notice").label(), Some("Note saved. Only you can see it; the document is unchanged."));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("doc-note-mesures").label(), Some("Ta note : T2 à revérifier"));
            assert_eq!(w.find("doc-note-edit-mesures").label(), Some("Modifier la note"));
        });

        // Échap pendant la saisie : la note n'est pas enregistrée, la navigation reste suspendue.
        w.click("doc-note-edit-temperature", cx);
        w.render_frame(cx);
        input.update(cx, |i, cx| i.set_value("brouillon de note", w, cx));
        let focus = va.read(cx).state().focus;
        w.press("down", cx);
        assert_eq!(va.read(cx).state().focus, focus, "pendant la saisie, ↓ ne change pas de bloc");
        w.press("escape", cx);
        w.render_frame(cx);
        assert_eq!(va.read(cx).editing_note(), None);
        assert!(w.try_find("doc-note-temperature").is_none());
        assert_eq!(w.find("doc-notice").label(), Some("Note discarded."));

        // Une note trop longue est refusée, rien ne change.
        w.click("doc-note-edit-intro", cx);
        input.update(cx, |i, cx| i.set_value("x".repeat(model::MAX_NOTE + 1), w, cx));
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("doc-notice").label(), Some(format!("A note is limited to {} characters.", model::MAX_NOTE).as_str()));
        assert_eq!(va.read(cx).editing_note(), Some("intro"), "la saisie reste ouverte pour corriger");
        w.click("doc-note-cancel", cx);

        // Au clavier : N sur le bloc courant ouvre sa note, préremplie ; Échap l'abandonne.
        let focus = va.read(cx).focus_handle().clone();
        w.focus(&focus, cx);
        w.press("home", cx);
        w.press("down", cx);
        w.press("n", cx);
        assert_eq!(va.read(cx).editing_note(), Some("mesures"));
        assert_eq!(input.read(cx).value().to_string(), "T2 à revérifier");
        w.press("escape", cx);
        assert_eq!(va.read(cx).editing_note(), None);
        assert_eq!(va.read(cx).state().note("mesures"), Some("T2 à revérifier"));
        assert!(focus.is_focused(w), "le focus revient à la vue après Échap");
        w.press("down", cx);
        assert_eq!(va.read(cx).state().focus, 2, "la navigation reprend aussitôt");
        // Une lettre « n » tapée dans un champ du formulaire n'ouvre jamais de note.
        let field = va.read(cx).inputs[&("relance".to_owned(), "note".to_owned())].clone();
        field.update(cx, |i, cx| i.focus(w, cx));
        w.press("n", cx);
        assert_eq!(va.read(cx).editing_note(), None);
        w.focus(&focus, cx);

        // L'export ne contient pas la note ; la vue statique la montre à part, comme privée.
        w.click("doc-export", cx);
        w.click("doc-mode", cx);
        w.render_frame(cx);
        let notes = w.find("doc-notes").label().unwrap().to_owned();
        assert!(notes.starts_with("Your private notes (not exported)") && notes.contains("Mesures : T2 à revérifier"), "{notes}");
        assert!(!w.find("doc-static").label().unwrap().contains("revérifier"));
    })
    .unwrap();
    let export = va.read_with(cx, |v, _| v.export().cloned().unwrap());
    assert!(!export.text.contains("revérifier"), "{}", export.text);
    assert_eq!(va.read_with(cx, |v, _| v.state().note("mesures").map(str::to_owned)).as_deref(), Some("T2 à revérifier"));

    // L'autre lecteur ne voit rien.
    cx.update_window(wb, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("doc-note-mesures").is_none());
        assert_eq!(w.find("doc-note-edit-mesures").label(), Some("Add note"));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(snapshot(&root), before, "annoter n'écrit rien dans la bibliothèque");

    // Reprise : une nouvelle vue du même lecteur retrouve sa note.
    let (wa2, _) = open_sized(cx, &a, open_version(&s.owner, &s.report.id).unwrap(), 1600.0);
    cx.update_window(wa2, |_, w, cx| {
        w.click("doc-mode", cx);
        w.render_frame(cx);
        assert_eq!(w.find("doc-note-mesures").label(), Some("Your note: T2 à revérifier"));
    })
    .unwrap();
    let _ = dir;
}

#[gpui_kit::test]
fn us47_static_view_and_fallback_scroll_with_the_keyboard(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let s = fixture::seed(&dir.path().join("library")).unwrap();
    let (w, view) = open_sized(cx, s.owner.who().as_str(), open_version(&s.owner, &s.report.id).unwrap(), 240.0);
    cx.update_window(w, |_, w, cx| {
        w.click("doc-mode", cx);
        w.render_frame(cx);
        assert_eq!(view.read(cx).static_offset(), 0.0);
        w.press("down", cx);
        w.render_frame(cx);
        let one = view.read(cx).static_offset();
        assert!(one < 0.0, "↓ fait défiler le texte statique ({one})");
        assert_eq!(view.read(cx).state().focus, 0, "en vue statique, ↓ ne déplace pas un bloc invisible");
        w.press("end", cx);
        w.render_frame(cx);
        let end = view.read(cx).static_offset();
        assert!(end < one, "Fin va en bas ({end})");
        w.press("down", cx);
        assert_eq!(view.read(cx).static_offset(), end, "borné en bas");
        w.press("up", cx);
        assert!(view.read(cx).static_offset() > end);
        w.press("home", cx);
        assert_eq!(view.read(cx).static_offset(), 0.0);
        w.press("up", cx);
        assert_eq!(view.read(cx).static_offset(), 0.0, "borné en haut");
    })
    .unwrap();

    // Le repli d'une version incompatible se lit aussi au clavier.
    let (w2, v2) = open_sized(cx, s.owner.who().as_str(), open_version(&s.owner, &s.incompatible.id).unwrap(), 140.0);
    cx.update_window(w2, |_, w, cx| {
        w.render_frame(cx);
        w.press("pagedown", cx);
        w.render_frame(cx);
        assert!(v2.read(cx).static_offset() <= 0.0);
        w.press("home", cx);
        assert_eq!(v2.read(cx).static_offset(), 0.0);
        assert!(w.try_find("doc-note-edit-intro").is_none(), "pas d'annotation sur un repli sans blocs");
    })
    .unwrap();
}
