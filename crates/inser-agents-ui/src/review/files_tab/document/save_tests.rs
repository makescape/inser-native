//! US47 · « Enregistrer l'export… » en fenêtre GPUI : sélecteur standard simulé par la plateforme
//! de test (aucun vrai sélecteur), annulation et refus sans écriture, vue figée à l'instant de la
//! demande, dossier privé annoncé puis confirmé, deux lecteurs isolés, FR et EN.

use std::path::PathBuf;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use inser_agents::review::files::document::{fixture, open_version};
use inser_core::i18n::{Language, with_language};

use super::tests::{setup, snapshot};
use super::*;

fn open(cx: &mut TestAppContext, reader: &str, opening: Opening, exports: Option<PathBuf>) -> (AnyWindowHandle, Entity<DocumentView>) {
    let opening = Arc::new(opening);
    let reader = reader.to_owned();
    let options = gpui_kit::WindowOptions {
        window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds { origin: Default::default(), size: gpui_kit::size(px(720.0), px(1600.0)) })),
        ..Default::default()
    };
    let (window, view) = cx.update(|cx| {
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let mut v = DocumentView::new(reader, opening, window, cx);
                v.set_exports_root(exports);
                v
            })
        })
        .unwrap()
    });
    cx.update_window(window, |_, w, cx| {
        let focus = view.read(cx).focus_handle().clone();
        w.focus(&focus, cx);
        w.render_frame(cx);
    })
    .unwrap();
    (window, view)
}

fn notice(cx: &mut TestAppContext, view: &Entity<DocumentView>) -> Option<String> {
    view.read_with(cx, |v, _| v.notice().map(str::to_owned))
}

fn click(cx: &mut TestAppContext, w: AnyWindowHandle, id: &'static str) {
    cx.update_window(w, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
}

/// Le sélecteur standard signale qu'il n'est pas disponible ; sa réponse tardive ne fait rien.
fn unavailable(cx: &mut TestAppContext, w: AnyWindowHandle, view: &Entity<DocumentView>) {
    click(cx, w, "doc-save-export");
    view.update(cx, |v, cx| v.choose_destination(SaveChoice::Unavailable, cx));
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn us47_save_export_writes_the_frozen_view_where_the_user_chooses_and_cancel_writes_nothing(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let out = dir.path().join("choisi");
    std::fs::create_dir(&out).unwrap();
    let s = fixture::seed(&root).unwrap();
    let before = snapshot(&root);
    let a = s.owner.who().as_str().to_owned();
    let (w, view) = open(cx, &a, open_version(&s.owner, &s.report.id).unwrap(), None);
    cx.update_window(w, |_, w, cx| {
        assert_eq!(w.find("doc-save-export").label(), Some("Save export…"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("doc-save-export").label(), Some("Enregistrer l’export…"));
        });
        w.click("doc-filter-mesures-0-1", cx);
    })
    .unwrap();

    // Annulé dans le sélecteur : rien n'est écrit.
    click(cx, w, "doc-save-export");
    assert!(cx.did_prompt_for_new_path(), "le sélecteur standard du dépôt est proposé");
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert_eq!(notice(cx, &view).as_deref(), Some("Export cancelled. Nothing was written."));
    assert!(snapshot(&out).is_empty());

    // Choisi : la vue figée est écrite à l'emplacement choisi, une seule fois.
    let target = out.join("vue-a.md");
    click(cx, w, "doc-save-export");
    cx.simulate_new_path_selection({
        let t = target.clone();
        move |_| Some(t)
    });
    cx.run_until_parked();
    let text = std::fs::read_to_string(&target).unwrap();
    assert!(text.contains("Inser view export · format 1") && text.contains("- Mesures : Site = Nord") && !text.contains("Sud | T3"), "{text}");
    assert_eq!(notice(cx, &view), Some(format!("Export saved: {}", target.display())));
    assert_eq!(view.read_with(cx, |v, _| v.saved().map(PathBuf::from)), Some(target.clone()));

    // Le même emplacement une seconde fois : rien n'est écrasé.
    click(cx, w, "doc-save-export");
    cx.simulate_new_path_selection({
        let t = target.clone();
        move |_| Some(t)
    });
    with_language(Language::French, || cx.run_until_parked());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), text);
    assert_eq!(notice(cx, &view), Some(format!("Existe déjà, rien n’a été écrasé : {}", target.display())));
    assert_eq!(snapshot(&out).len(), 1);
    assert_eq!(snapshot(&root), before, "la bibliothèque n'est jamais écrite");
}

#[gpui_kit::test]
fn us47_save_export_view_changed_while_choosing_writes_nothing(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let s = fixture::seed(&dir.path().join("library")).unwrap();
    let out = dir.path().join("choisi");
    std::fs::create_dir(&out).unwrap();
    let (w, view) = open(cx, s.owner.who().as_str(), open_version(&s.owner, &s.report.id).unwrap(), None);
    click(cx, w, "doc-save-export");
    // Pendant le choix de l'emplacement, le lecteur change de filtre.
    click(cx, w, "doc-filter-mesures-0-1");
    let target = out.join("vue.md");
    cx.simulate_new_path_selection({
        let t = target.clone();
        move |_| Some(t)
    });
    cx.run_until_parked();
    assert_eq!(notice(cx, &view).as_deref(), Some("The view changed since the request. Nothing was written; save again."));
    assert!(!target.exists());
    // Reprise explicite : la nouvelle demande porte la vue actuelle.
    click(cx, w, "doc-save-export");
    cx.simulate_new_path_selection({
        let t = target.clone();
        move |_| Some(t)
    });
    cx.run_until_parked();
    assert!(std::fs::read_to_string(&target).unwrap().contains("- Mesures : Site = Nord"));
}

#[gpui_kit::test]
fn us47_save_export_private_folder_is_announced_then_confirmed_or_cancelled_for_each_reader(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let s = fixture::seed(&root).unwrap();
    let before = snapshot(&root);
    let exports = dir.path().join("donnees").join("exports");
    let (a, b) = (s.owner.who().as_str().to_owned(), s.reader.who().as_str().to_owned());
    let (wa, va) = open(cx, &a, open_version(&s.owner, &s.report.id).unwrap(), Some(exports.clone()));
    let (wb, vb) = open(cx, &b, open_version(&s.reader, &s.report.id).unwrap(), Some(exports.clone()));
    click(cx, wa, "doc-filter-mesures-0-1");
    click(cx, wb, "doc-filter-mesures-2-0");

    // Le sélecteur standard ne convient pas : le dossier privé est annoncé, rien n'est créé.
    unavailable(cx, wa, &va);
    let announced = va.read_with(cx, |v, _| v.offer().map(Path::to_path_buf)).unwrap();
    assert!(announced.starts_with(exports.join(&a)), "{}", announced.display());
    cx.update_window(wa, |_, w, cx| {
        w.render_frame(cx);
        let label = w.find("doc-save-offer").label().unwrap().to_owned();
        assert!(label.starts_with("The system save dialog isn’t available. Save the export to Inser’s private exports folder?"), "{label}");
        assert!(label.contains(&announced.display().to_string()));
        assert_eq!(w.find("doc-save-here").label(), Some("Save here"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("doc-save-here").label(), Some("Enregistrer ici"));
            assert!(w.find("doc-save-offer").label().unwrap().starts_with("Le dialogue d’enregistrement du système n’est pas disponible."));
        });
        // Échap annule : rien n'est écrit.
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("doc-save-offer").is_none());
    })
    .unwrap();
    assert_eq!(notice(cx, &va).as_deref(), Some("Export cancelled. Nothing was written."));
    assert!(!exports.exists(), "annuler n'écrit rien, pas même le dossier");

    // Confirmé : chaque lecteur écrit sa vue dans son propre dossier.
    unavailable(cx, wa, &va);
    click(cx, wa, "doc-save-here");
    cx.run_until_parked();
    unavailable(cx, wb, &vb);
    click(cx, wb, "doc-save-here");
    cx.run_until_parked();
    let (pa, pb) = (va.read_with(cx, |v, _| v.saved().map(Path::to_path_buf)).unwrap(), vb.read_with(cx, |v, _| v.saved().map(Path::to_path_buf)).unwrap());
    assert!(pa.starts_with(exports.join(&a)) && pb.starts_with(exports.join(&b)));
    let (ta, tb) = (std::fs::read_to_string(&pa).unwrap(), std::fs::read_to_string(&pb).unwrap());
    assert!(ta.contains("- Mesures : Site = Nord") && !ta.contains("Statut = alerte"), "{ta}");
    assert!(tb.contains("- Mesures : Statut = alerte") && !tb.contains("Site = Nord"), "{tb}");
    assert_eq!(snapshot(&exports).len(), 2);
    assert_eq!(snapshot(&root), before);

    // Aucun dossier résolu par Inser : rien n'est proposé ni écrit.
    let (wc, vc) = open(cx, &a, open_version(&s.owner, &s.report.id).unwrap(), None);
    unavailable(cx, wc, &vc);
    assert!(vc.read_with(cx, |v, _| v.offer().is_none()));
    assert_eq!(notice(cx, &vc).as_deref(), Some("No save location is available. Nothing was written."));
}
