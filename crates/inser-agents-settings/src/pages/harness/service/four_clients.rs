//! Lecture des Réglages sur un profil jetable saturé après une mort en vol.
use super::*;
use gpui_kit::{AppContext as _, Entity, Render, TestAppContext, Window, test::TestWindowExt as _};
use inser_agents::harness::{HarnessClient, core::CoreTransport, set_harness_client};
use inser_agents::store::{ComposedMessage, HarnessLink};
use inser_core::harness::{TARGET, service};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const SCRIPT: &str = r#"#!/bin/sh
if test "$1" = --rpc-protocol; then echo 4; exit; fi
cd "$ORCHARNESS_KERNEL_DATA" || exit 1
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    result='[]'
    case "$line" in
      *'"harness_status"'*) result='{"available":true,"version":"orcharness-kernel 0.5.5","rpcProtocol":4,"dataDir":"'"$PWD"'"}' ;;
      *'"server_methods"'*) result='[{"name":"harness_journal"},{"name":"harness_sessions"},{"name":"harness_send"}]' ;;
      *'"subscribe"'*) result='{"tasks":[{"taskId":"desk-test","repo":"/a","engine":"claude","state":"idle"}],"cards":[],"questions":[]}' ;;
      *'"harness_send"'*) echo send >> sent; cat >/dev/null; exit ;;
    esac
    printf '{"id":%s,"result":%s}\n' "$id" "$result"
done
"#;

fn digest(path: &Path) -> String {
    let output = Command::new("shasum").args(["-a", "256"]).arg(path).output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().split_whitespace().next().unwrap().into()
}

fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn proprietaire_reglages_enfant() {
    let Some(dir) = std::env::var_os("GTR_SETTINGS_DIR") else { return };
    let launch = serde_json::from_str(&std::env::var("GTR_SETTINGS_LAUNCH").unwrap()).unwrap();
    service::run_owner(Path::new(&dir), &launch).unwrap();
}

struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

struct Section(Entity<HarnessPage>);
impl Render for Section {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().children(self.0.update(cx, |page, cx| page.service_rows(cx)))
    }
}

#[gpui_kit::test]
async fn gtr_reconnaissance_quatre_clients_sans_place_supplementaire(cx: &mut TestAppContext) {
    let vars = ["INSER_HARNESS_PACKAGE", "ORCHARNESS_KERNEL_DATA", "ORCHARNESS_BASH_DATA", "TERMORCHARNESS_DATA"];
    if vars.iter().any(|v| std::env::var_os(v).is_some()) {
        let mut command = Command::new(std::env::current_exe().unwrap());
        for name in vars { command.env_remove(name); }
        let output = command.args([std::thread::current().name().unwrap(), "--exact"]).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
        return;
    }
    cx.executor().allow_parking();
    let work = tempfile::tempdir_in("/tmp").unwrap();
    let root = work.path().canonicalize().unwrap();
    let source = root.join("source");
    fs::create_dir_all(source.join("bin")).unwrap();
    let script = source.join("bin/orcharness-kerneld");
    fs::write(&script, SCRIPT).unwrap();
    let manifest = source.join("harness.json");
    fs::write(&manifest, serde_json::json!({
        "format":1,"id":"orcharness","name":"Orcharness","version":"0.5.5+abcdef0","target":TARGET,
        "launch":{"protocol":1,"program":"bin/orcharness-kerneld","args":["--stdio"]},"rpcProtocol":4,
        "files":{"bin/orcharness-kerneld":{"sha256":digest(&script),"executable":true}}
    }).to_string()).unwrap();
    let core = Arc::new(Core::new(inser_core::Paths {
        data_dir: Some(root.join("data")), local_data_dir: Some(root.join("local")),
    }).unwrap());
    core.runtime().block_on(inser_core::harness::harness_package_install(&core.harness, source)).unwrap();
    let (dir, profile) = core.harness.service_paths().unwrap();
    fs::create_dir_all(&profile).unwrap();
    service::write_mode(&dir, &profile, Mode::Persistent).unwrap();
    let launch = service::Launch {
        profile: profile.clone(), manifest: digest(&manifest), program: "/bin/sh".into(),
        args: vec![script.to_str().unwrap().into()], log: root.join("test.log"), limits: Default::default(),
    };
    let start = || {
        let child = Child(Command::new(std::env::current_exe().unwrap()).arg("proprietaire_reglages_enfant")
            .env("GTR_SETTINGS_DIR", &dir).env("GTR_SETTINGS_LAUNCH", serde_json::to_string(&launch).unwrap())
            .spawn().unwrap());
        wait(|| std::os::unix::net::UnixStream::connect(dir.join("s")).is_ok()
            && matches!(service::inspect(&dir, &profile).owner, Owner::Running { pid, .. } if pid == child.0.id()));
        child
    };
    let owner = start();
    let store = crate::test_support::fresh(cx);
    cx.update(|cx| {
        cx.set_global(inser_ui::core::CoreHandle(core.clone()));
        set_harness_client(cx, Some(HarnessClient::new(CoreTransport::new(core.clone()))));
    });
    store.update(cx, |s, cx| {
        s.link_retry_ms = 0;
        s.liveness_ms = None;
        s.connect(cx)
    }).await;
    assert!(store.update(cx, |s, cx| s.queue_message("desk-test", ComposedMessage {
        text: "une fois".into(), files: vec![], choice: Default::default(), mode: None,
    }, cx)));
    wait(|| { cx.run_until_parked(); profile.join("sent").exists() });
    drop(owner);
    wait(|| { cx.run_until_parked(); store.read_with(cx, |s, _| matches!(s.link, HarnessLink::Lost { .. })) });
    let _next = start();
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert_eq!(store.read_with(cx, |s, _| s.link.clone()), HarnessLink::Ready);
    let mut other = cx.new_app();
    other.executor().allow_parking();
    let reader = Arc::new(Core::new(inser_core::Paths {
        data_dir: Some(root.join("reader")), local_data_dir: Some(root.join("local")),
    }).unwrap());
    let view = crate::test_support::fresh(&mut other);
    other.update(|cx| {
        cx.set_global(inser_ui::core::CoreHandle(reader.clone()));
        set_harness_client(cx, Some(HarnessClient::new(CoreTransport::new(reader.clone()))));
    });
    view.update(&mut other, |s, cx| { s.liveness_ms = None; s.connect(cx) }).await;
    assert!(view.read_with(&other, |s, _| s.can_take_control()));
    let readers = [(); 2].map(|_| service::Attachment::attach(&dir, &profile, service::Role::Reader, Default::default()).unwrap());
    let before = readers[0].status().unwrap();
    assert_eq!((before.clients, before.uncertain.len()), (4, 1));
    for (app, writer) in [(&mut other, false), (cx, true)] {
        let (section, cx) = app.add_window_view(|w, cx| Section(cx.new(|cx| HarnessPage::new(w, cx))));
        let page = section.read_with(cx, |section, _| section.0.clone());
        page.update(cx, |p, cx| { p.service.summary = None; p.read_service(cx); });
        wait(|| { cx.run_until_parked(); page.read_with(cx, |p, _| p.service.summary.is_some()) });
        let seen = page.read_with(cx, |p, _| p.service.summary.as_ref().unwrap().as_ref().unwrap().host.clone().unwrap()).unwrap();
        assert_eq!(seen, before);
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.try_find("harness-service-reviewed").is_some(), writer);
            if writer { w.click("harness-service-reviewed", cx); }
        });
        wait(|| { cx.run_until_parked(); page.read_with(cx, |p, _| !p.service.busy) });
    }
    let after = readers[0].status().unwrap();
    assert!(after.uncertain.is_empty());
    assert_eq!((after.clients, after.revision), (4, before.revision));
    assert_eq!(fs::read_to_string(profile.join("sent")).unwrap(), "send\n");
    reader.harness.shutdown();
    other.quit();
    core.harness.shutdown();
}
