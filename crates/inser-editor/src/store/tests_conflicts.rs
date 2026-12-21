//! Recette hors écran. Les boutons sont ceux de la vue et les lectures passent
//! par le vrai backend local. Aucun dossier du profil courant n'est utilisé.

use std::fs;
use std::time::{Duration, Instant};

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, Bounds, Entity, HeadlessAppContext, WindowBounds, WindowOptions, px, size};
use inser_core::Paths;
use inser_ui::core::CoreHandle;
use inser_ui::workspace::FileKey;

use super::{EditorHandle, EditorStore};
use crate::model::{DiffSide, TabKey};

#[track_caller]
fn attendre(cx: &mut HeadlessAppContext, window: AnyWindowHandle, until: impl Fn(&App) -> bool) {
    // Le runtime de Core n'utilise pas l'horloge simulée de GPUI.
    let limit = Instant::now() + crate::test_wait::PATIENCE;
    loop {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        if cx.update(|cx| until(cx)) {
            return;
        }
        if Instant::now() >= limit {
            cx.update(|cx| {
                let store = EditorHandle::get(cx);
                let s = store.read(cx);
                eprintln!(
                    "onglets={:?}, tampons={}, avis={}, erreur={:?}",
                    s.g.files.keys(),
                    s.buffers.len(),
                    s.notices.len(),
                    s.error
                );
            });
            panic!("le backend n'a pas terminé dans le délai imparti");
        }
        cx.advance_clock(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ouvrir(cx: &mut HeadlessAppContext, dir: &std::path::Path) -> (AnyWindowHandle, Entity<EditorStore>, FileKey) {
    let project = dir.join("projet");
    fs::create_dir(&project).unwrap();
    let path = project.join("exemple.txt");
    fs::write(&path, "original\r\n").unwrap();
    let file = FileKey::local(path.to_str().unwrap());
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        CoreHandle::init(Paths { data_dir: Some(dir.join("data")), local_data_dir: Some(dir.join("local")) }, cx).unwrap();
        crate::init_with(crate::Startup::Nothing, cx);
        let store = EditorHandle::get(cx);
        // Dossier non monté pour choisir exactement quand relire le disque,
        // sans notification asynchrone du système de fichiers.
        store.update(cx, |s, _| {
            s.info = Some(super::WorkspaceInfo { id: None, name: None });
            s.welcome_open = false;
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.), px(480.)) })),
            ..Default::default()
        };
        let (window, _) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::EditorArea::new(w, cx))).unwrap();
        (window, store)
    });
    store.update(cx, |s, cx| s.open_file(file.clone(), None, cx).detach());
    attendre(cx, window, |cx| store.read(cx).buffers.get(&file).is_some_and(|b| !b.views.is_empty()));
    cx.update_window(window, |_, w, cx| {
        let view = store.read(cx).buffers[&file].views.values().next().unwrap().clone();
        view.update(cx, |v, cx| {
            let n = v.value().len();
            v.set_selected_range(0..n, cx);
            v.replace("édition\n".to_string(), w, cx);
        });
    })
    .unwrap();
    attendre(cx, window, |cx| store.read(cx).g.active_tab_info().unwrap().dirty);
    fs::write(&path, "externe\n").unwrap();
    store.update(cx, |s, cx| s.save_all(cx));
    attendre(cx, window, |cx| !store.read(cx).notices.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "externe\n");
    (window, store, file)
}

fn cliquer(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        win.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[test]
fn comparer_puis_garder_sa_version() {
    let cx = &mut HeadlessAppContext::with_asset_source(
        std::sync::Arc::new(gpui_kit::NoopTextSystem),
        std::sync::Arc::new(gpui_kit::assets::AllAssets),
    );
    let dir = tempfile::tempdir().unwrap();
    let (window, store, file) = ouvrir(cx, dir.path());
    cliquer(cx, window, "notice-compare-0");
    let diff = TabKey::Diff(DiffSide::Disk, file.clone());
    attendre(cx, window, |cx| store.read(cx).g.active_tab() == Some(&diff));
    cx.update_window(window, |_, w, cx| {
        assert!(w.try_find("notice-keep-0").is_none());
        let s = store.read(cx);
        assert_eq!(s.buffer_text(&file, cx).as_deref(), Some("édition\n"));
        assert_eq!(s.notices.len(), 1);
    })
    .unwrap();
    assert_eq!(fs::read_to_string(&file.path).unwrap(), "externe\n");
    cliquer(cx, window, "diff-open-file");
    cliquer(cx, window, "notice-keep-0");
    assert_eq!(fs::read_to_string(&file.path).unwrap(), "externe\n");
    store.update(cx, |s, cx| s.save_all(cx));
    attendre(cx, window, |cx| !store.read(cx).g.active_tab_info().unwrap().dirty);
    assert_eq!(fs::read_to_string(&file.path).unwrap(), "édition\r\n");
    cx.update(|cx| CoreHandle::get(cx).shutdown());
}

#[test]
fn recharger_ne_remplace_pas_le_texte_par_une_version_inconnue() {
    let cx = &mut HeadlessAppContext::with_asset_source(
        std::sync::Arc::new(gpui_kit::NoopTextSystem),
        std::sync::Arc::new(gpui_kit::assets::AllAssets),
    );
    let dir = tempfile::tempdir().unwrap();
    let (window, store, file) = ouvrir(cx, dir.path());
    let version = store.read_with(cx, |s, _| s.notices[0].disk);
    fs::write(&file.path, "encore modifié\n").unwrap();
    cliquer(cx, window, "notice-reload-0");
    attendre(cx, window, |cx| store.read(cx).notices.first().is_some_and(|n| n.disk != version));
    cx.update(|cx| {
        let s = store.read(cx);
        assert_eq!(s.buffer_text(&file, cx).as_deref(), Some("édition\n"));
        assert!(s.g.active_tab_info().unwrap().dirty);
    });
    cliquer(cx, window, "notice-reload-0");
    attendre(cx, window, |cx| store.read(cx).notices.is_empty());
    cx.update(|cx| {
        let s = store.read(cx);
        assert_eq!(s.buffer_text(&file, cx).as_deref(), Some("encore modifié\n"));
        assert!(!s.g.active_tab_info().unwrap().dirty);
        CoreHandle::get(cx).shutdown();
    });
}
