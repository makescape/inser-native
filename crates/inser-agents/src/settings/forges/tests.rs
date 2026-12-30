use std::pin::Pin;
use std::sync::Mutex;

use gpui_kit::TestAppContext;
use inser_core::backend::{BackendError, ExecOutput, ExecRequest};
use inser_core::session_panel::forge::glab::GlabTools;

use super::*;

const HOST: &str = "gitlab.exemple.org";

/// Un `glab` connecté à `HOST`, et à une instance injoignable.
#[derive(Default)]
struct Double(Mutex<Vec<String>>);

impl ForgeRunner for Double {
    fn exec<'a, 'b, 'c>(&'a self, request: &'b ExecRequest) -> Pin<Box<dyn Future<Output = Result<ExecOutput, BackendError>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        self.0.lock().unwrap().push(args.join(" "));
        let out = |stdout: String, stderr: &str, code| ExecOutput { stdout: stdout.into(), stderr: stderr.into(), code: Some(code), ..Default::default() };
        let answer = match args.as_slice() {
            ["auth", "status", "--all"] => out(String::new(), "gitlab.com\n  x gitlab.com: API call failed: 401\n  ! No token found\ngitlab.exemple.org\n  ✓ Logged in to gitlab.exemple.org as dev.essai (/c)\ncoupe.exemple.org\n  x coupe.exemple.org: API call failed: timeout\n", 1),
            ["config", "get", key, .., host] => out(match *key { "api_host" => host, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" }.into(), "", 0),
            [.., "version"] => out("HTTP/2.0 200 OK\n\n{\"version\":\"19.7.0\"}".into(), "", 0),
            other => panic!("{other:?}"),
        };
        Box::pin(async move { Ok(answer) })
    }
}

fn opened(storage: &Storage, cx: &mut TestAppContext) -> Entity<Forges> {
    let forges = cx.update(|cx| {
        crate::persist::set_storage(cx, storage.clone());
        load(cx)
    });
    forges.update(cx, |f, _| f.runner = Some(Arc::new(Double::default())));
    forges
}

/// Un seul essai : les hôtes éteints valent pour tout le processus.
#[gpui_kit::test]
fn les_connexions_se_lisent_et_un_hote_s_eteint(cx: &mut TestAppContext) {
    let storage = Storage::memory();
    let forges = opened(&storage, cx);
    forges.update(cx, |f, cx| f.read(cx));
    cx.run_until_parked();
    forges.read_with(cx, |f, _| {
        assert_eq!(f.hosts(), [
            Seen { host: HOST.into(), state: Ok(("dev.essai".into(), Some("19.7.0".into()))) },
            Seen { host: "coupe.exemple.org".into(), state: Err("coupe.exemple.org did not respond.".into()) },
        ]);
        assert!(!f.reading() && f.problem().is_none());
    });

    let off = || GlabTools::of("glab".into()).off;
    forges.update(cx, |f, cx| f.set_on(HOST, false, cx));
    assert_eq!(off(), [HOST]);
    assert_eq!(storage.get(FORGES_KEY).unwrap(), r#"{"v":1,"off":["gitlab.exemple.org"]}"#);

    // Relu au démarrage suivant, et montré même avant la lecture de `glab`.
    glab::turn_off([]);
    let again = opened(&storage, cx);
    assert_eq!(off(), [HOST]);
    again.read_with(cx, |f, _| assert_eq!(f.hosts().len(), 1));

    // Un disque plein laisse le choix d'avant, et le dit.
    storage.set_failing(Some("disk full"));
    again.update(cx, |f, cx| f.set_on(HOST, true, cx));
    again.read_with(cx, |f, _| {
        assert!(f.is_off(HOST));
        assert_eq!(f.problem(), Some("This choice could not be saved. disk full"));
    });
    storage.set_failing(None);
    again.update(cx, |f, cx| f.set_on(HOST, true, cx));
    assert!(off().is_empty());
}

#[test]
fn une_liste_modifiee_a_la_main_est_revalidee() {
    assert_eq!(parse(r#"{"v":1,"off":["gitlab.com","gitlab.com","evil.org/x","github.com"]}"#), ["gitlab.com"]);
    for raw in ["", "[]", r#"{"v":2,"off":["gitlab.com"]}"#] {
        assert!(parse(raw).is_empty());
    }
}
