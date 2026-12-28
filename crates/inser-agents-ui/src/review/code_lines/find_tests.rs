use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, actions};

use super::*;

actions!(file_find_tests, [ThreadFind]);

struct Pane {
    lines: Entity<CodeLines>,
    focus: FocusHandle,
    thread_searches: usize,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("AgentsView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ThreadFind, _, _| this.thread_searches += 1))
            .flex()
            .size_full()
            .child(div().key_context("AgentsFilePreview").flex().flex_col().size_full().child(self.lines.clone()))
    }
}

fn preview(cx: &mut TestAppContext, text: &str) -> (gpui_kit::AnyWindowHandle, Entity<Pane>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        crate::review::init(cx);
        let thread = inser_ui::keys::binding("ctrl-f", ThreadFind, Some("AgentsView"), cx);
        cx.bind_keys([thread]);
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Pane {
            lines: cx.new(|cx| {
                let rows = file_rows(text, "verger.txt", cx);
                CodeLines::new(rows, "Fichier", w, cx)
            }),
            focus: cx.focus_handle(),
            thread_searches: 0,
        })).unwrap()
    })
}

#[gpui_kit::test]
fn fs11_recherche_dans_le_fichier_focalise_uniquement(cx: &mut TestAppContext) {
    let (window, pane) = preview(cx, "Été œil été\r\nRien\nÉTÉ");
    let shortcut = inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos"));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("code-lines", cx);
        w.press(&shortcut, cx);
        w.render_frame(cx);
        assert_eq!(pane.read(cx).thread_searches, 0, "la recherche du fil intercepte la commande du fichier");
        assert!(w.try_find("file-find").is_some());
        w.input("ete", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("file-find-count").label(), Some("1 of 3"));
        let current = |cx: &App| pane.read(cx).lines.read(cx).find.as_ref().unwrap().current().cloned();
        assert_eq!(current(cx), Some((0, 0..5)));
        for (key, expected) in [("enter", "2 of 3"), ("enter", "3 of 3"), ("enter", "1 of 3"), ("shift-enter", "3 of 3")] {
            w.press(key, cx);
            w.render_frame(cx);
            assert_eq!(w.find("file-find-count").label(), Some(expected));
            if expected == "2 of 3" {
                assert_eq!(current(cx), Some((0, 11..16)));
            }
        }
        w.press(&shortcut, cx);
        w.input("absent", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        let lines = pane.read(cx).lines.clone();
        w.render_frame(cx);
        assert_eq!(w.find("file-find-count").label(), Some("No results"));
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("file-find").is_none());
        assert!(lines.read(cx).focus.is_focused(w));
        w.press(&shortcut, cx);
        w.input("oeil", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        let lines = pane.read(cx).lines.clone();
        w.render_frame(cx);
        assert_eq!(w.find("file-find-count").label(), Some("1 of 1"));
        assert_eq!(lines.read(cx).find.as_ref().unwrap().current(), Some(&(0, 6..10)));
        lines.update(cx, |l, cx| l.set_rows(file_rows("Autre", "nouveau.txt", cx), "Autre", cx));
        w.render_frame(cx);
        assert!(w.try_find("file-find").is_none());
        let parent = pane.read(cx).focus.clone();
        w.focus(&parent, cx);
        w.press(&shortcut, cx);
        assert_eq!(pane.read(cx).thread_searches, 1);
    }).unwrap();
}

#[gpui_kit::test]
fn fs11_resultat_au_bout_d_une_longue_ligne_et_nouvelle_cible(cx: &mut TestAppContext) {
    let text = format!("CERISE\n{}{}CERISE", "suite\n".repeat(5998), "x".repeat(512));
    let (window, pane) = preview(cx, &text);
    let lines = cx.update(|cx| pane.read(cx).lines.clone());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        lines.update(cx, |l, cx| l.open_find(w, cx));
        w.render_frame(cx);
        w.input("cerise", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("file-find-count").label(), Some("1 of 2"));
        w.click("file-find-next", cx);
        w.render_frame(cx);
        let offset = || lines.read(cx).scroll.0.borrow().base_handle.offset();
        assert!(offset().x < px(-300.0) && offset().y < px(-6000.0), "le repère doit être visible");
        assert!(lines.read(cx).selected_range().is_none(), "le résultat ne crée aucune citation");
        w.click("file-find-previous", cx);
        w.render_frame(cx);
        let offset = lines.read(cx).scroll.0.borrow().base_handle.offset();
        assert_eq!(offset, gpui_kit::point(px(0.), px(0.)));
        lines.update(cx, |l, cx| l.set_target(Some(Target { index: 250, tick: 2 }), cx));
        w.render_frame(cx);
        assert!(w.try_find("file-find").is_none());
    }).unwrap();
}
