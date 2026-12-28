//! DEV-INS-180. L’arbre, la sélection et la copie du fichier entier restent indépendants.
use super::mention_tests::{files, preview, setup};
use super::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{ClipboardItem, TestAppContext};

#[gpui_kit::test]
fn dev_ins_180_masquer_reafficher_puis_replier_sans_relire(cx: &mut TestAppContext) {
    let source = setup(cx);
    let (window, tab) = files(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("files-search").is_some(), "accès direct à la recherche");
        assert!(w.try_find("files-toggle").is_none(), "pas d’onglet sans aperçu ni arbre");
        assert!(w.try_find_by_label("remise.py").is_some());
        w.click(("file-row", 1usize), cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("files-toggle", cx);
        w.render_frame(cx);
        assert!(w.try_find(("file-row", 0usize)).is_none());
        assert!(w.try_find("files-collapse").is_none());
        assert!(w.try_find("code-lines").is_some());
        assert!(w.try_find("files-search").is_some());
        w.click("files-toggle", cx);
        w.render_frame(cx);
        assert!(w.try_find_by_label("remise.py").is_some());
        w.click("files-collapse", cx);
        w.render_frame(cx);
        assert!(w.try_find_by_label("remise.py").is_none());
        assert!(w.try_find("code-lines").is_some());
        assert!(tab.read(cx).tree_focus.is_focused(w));
        w.press("right", cx);
        w.render_frame(cx);
        assert!(w.try_find_by_label("remise.py").is_some());
        w.click("files-toggle", cx);
        w.render_frame(cx);
        w.click("close-preview", cx);
        w.render_frame(cx);
        assert!(w.try_find("files-toggle").is_none());
        assert!(w.try_find_by_label("remise.py").is_some());
        assert!(tab.read(cx).tree_focus.is_focused(w));
    }).unwrap();
    assert_eq!(source.calls_to("harness_list_dir").len(), 2);
    assert_eq!(source.calls_to("harness_read_file").len(), 1);
}

#[gpui_kit::test]
fn dev_ins_180_copie_du_texte_exact_et_refus_sur_autre_profil(cx: &mut TestAppContext) {
    let source = setup(cx);
    let window = preview(cx);
    cx.update_window(window, |_, w, cx| {
        assert!(w.try_find("preview-copy").is_some(), "copier le fichier en entier");
        w.click("preview-copy", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("ligne 1\nTOKEN=exemple\n"));
        cx.write_to_clipboard(ClipboardItem::new_string("à garder".into()));
        AgentsStore::global(cx).update(cx, |s, _| s.epoch += 1);
        w.click("preview-copy", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("à garder"));
    }).unwrap();
    assert_eq!(source.calls_to("harness_read_file").len(), 1);
    assert!(source.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn dev_ins_180_aucune_copie_partielle_ou_issue_d_une_ancienne_lecture(cx: &mut TestAppContext) {
    let _source = setup(cx);
    let (_, tab) = files(cx);
    tab.update(cx, |tab, _| {
        let file = inser_agents::harness::TaskFile {
            path: "résumé".into(), content: "été\r\n\r\n".into(), binary: false, truncated: false,
        };
        tab.shown = Some((file.path.clone(), file.content.clone(), 42));
        let mut p = Preview {
            path: file.path.clone(), tick: 42, line: None, revision: None,
            state: PreviewState::Ready { file: file.clone() },
        };
        assert_eq!(tab.displayed_text(&p), Some("été\r\n\r\n"));
        p.tick += 1;
        assert!(tab.displayed_text(&p).is_none());
        p.tick -= 1;
        for invalid in [
            PreviewState::Loading { file: Some(file.clone()) },
            PreviewState::Error { error: "supprimé".into(), file: Some(file.clone()) },
            PreviewState::Ready { file: inser_agents::harness::TaskFile { binary: true, ..file.clone() } },
            PreviewState::Ready { file: inser_agents::harness::TaskFile { truncated: true, ..file.clone() } },
            PreviewState::Ready { file: inser_agents::harness::TaskFile { path: "autre".into(), ..file.clone() } },
            PreviewState::Ready { file: inser_agents::harness::TaskFile { content: "hiver".into(), ..file.clone() } },
        ] {
            p.state = invalid;
            assert!(tab.displayed_text(&p).is_none());
        }
    });
}
