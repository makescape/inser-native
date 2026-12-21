//! US47 · T247 en fenêtre GPUI : depuis son message d'origine, ouvrir la version rendue,
//! la version incompatible en repli, transmettre une demande comme message ordinaire ; sans
//! bibliothèque attachée ou après un accès retiré, rien n'est proposé.

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Render, TestAppContext};
use inser_agents::review::files::document::fixture;
use inser_agents::review::tabs::document::{Decision, RequestKind};
use inser_core::i18n::{Language, with_language};

use super::*;

fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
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

/// Le bas d'une réponse du fil, tel que `rows_view` le compose.
struct Host {
    message: &'static str,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        div().id("host").size_full().children(message_documents(fixture::TASK, self.message, &th, cx))
    }
}

#[gpui_kit::test]
fn us47_thread_opens_document_from_origin_message_and_hands_off_requests(cx: &mut TestAppContext) {
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::persist::{Storage, set_storage};
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
    });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let s = fixture::seed(&root).unwrap();
    let before = snapshot(&root);
    let options = gpui_kit::WindowOptions {
        window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds { origin: Default::default(), size: gpui_kit::size(px(720.0), px(900.0)) })),
        ..Default::default()
    };
    let (window, _host) = cx.update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Host { message: fixture::MESSAGE })).unwrap());
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    };
    // Sans bibliothèque attachée : rien.
    frame(cx);
    cx.update_window(window, |_, w, _| assert!(w.try_find("thread-docs-m-rapport").is_none())).unwrap();

    let docs = cx.update(ThreadDocuments::global);
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let _sub = cx.update(|cx| {
        let events = events.clone();
        cx.subscribe(&docs, move |_, e: &ThreadDocumentsEvent, _| events.borrow_mut().push(e.clone()))
    });
    docs.update(cx, |d, cx| d.attach(fixture::TASK, s.owner.clone(), cx));
    cx.run_until_parked();
    assert_eq!(docs.read_with(cx, |d, _| d.links(fixture::TASK, fixture::MESSAGE).iter().map(|l| l.number).collect::<Vec<_>>()), [1, 2]);
    assert!(docs.read_with(cx, |d, _| d.links(fixture::TASK, "m-texte").is_empty()), "une réponse sans document ne propose rien");
    frame(cx);
    cx.update_window(window, |_, w, cx| {
        assert_eq!(w.find("thread-doc-m-rapport-0").label(), Some("Open document · v1"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("thread-doc-m-rapport-1").label(), Some("Ouvrir le document · v2"));
        });
        w.click("thread-doc-m-rapport-0", cx);
    })
    .unwrap();
    frame(cx);
    frame(cx);
    cx.update_window(window, |_, w, _| {
        assert_eq!(w.find("doc-title").label(), Some("Rapport de mesures synthétique · v1"));
        assert_eq!(w.find("thread-doc-m-rapport-0").label(), Some("Close document · v1"));
    })
    .unwrap();
    assert!(events.borrow().iter().any(|e| matches!(e, ThreadDocumentsEvent::Changed { message: Some(m), .. } if m == fixture::MESSAGE)));

    // Une demande transmise sort comme message ordinaire pour cette session ; rien n'est publié.
    let view = docs.read_with(cx, |d, _| d.view(fixture::TASK, fixture::MESSAGE).unwrap());
    view.update(cx, |v, cx| {
        v.request("publier", cx);
        v.decide(Decision::Forwarded, cx);
    });
    let handoff = events.borrow().iter().find_map(|e| match e {
        ThreadDocumentsEvent::Handoff { task_id, handoff } => Some((task_id.clone(), handoff.clone())),
        _ => None,
    });
    let (task, h) = handoff.expect("la demande transmise sort du fil");
    assert_eq!(task, fixture::TASK);
    assert!(matches!(h.request.kind, RequestKind::Publish { .. }));

    // La version incompatible, depuis le même message : diagnostic et repli statique.
    cx.update_window(window, |_, w, cx| w.click("thread-doc-m-rapport-1", cx)).unwrap();
    frame(cx);
    frame(cx);
    cx.update_window(window, |_, w, _| {
        assert!(w.find("doc-diagnostic").label().unwrap().starts_with("Document format 2 isn’t supported"));
        assert!(w.find("doc-static").label().unwrap().contains("Texte relisible du format 2."));
        assert_eq!(w.find("thread-doc-m-rapport-0").label(), Some("Open document · v1"));
    })
    .unwrap();
    // Refermer, puis détacher : plus rien n'est proposé.
    cx.update_window(window, |_, w, cx| w.click("thread-doc-m-rapport-1", cx)).unwrap();
    frame(cx);
    assert!(docs.read_with(cx, |d, _| d.opened(fixture::TASK, fixture::MESSAGE).is_none()));
    docs.update(cx, |d, cx| d.detach(fixture::TASK, cx));
    frame(cx);
    cx.update_window(window, |_, w, _| assert!(w.try_find("thread-docs-m-rapport").is_none())).unwrap();

    // Accès retiré au second lecteur : aucun lien, aucune ouverture.
    s.owner.library().revoke(s.owner.who(), s.owner.project(), s.reader.who()).unwrap();
    docs.update(cx, |d, cx| d.attach(fixture::TASK, s.reader.clone(), cx));
    cx.run_until_parked();
    frame(cx);
    cx.update_window(window, |_, w, _| assert!(w.try_find("thread-docs-m-rapport").is_none())).unwrap();
    let after: BTreeMap<_, _> = snapshot(&root).into_iter().filter(|(k, _)| !k.ends_with("members.json")).collect();
    let before: BTreeMap<_, _> = before.into_iter().filter(|(k, _)| !k.ends_with("members.json")).collect();
    assert_eq!(after, before, "ouvrir, transmettre et refermer n'écrivent rien dans la bibliothèque");
}
