use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::json;

use super::*;

const HOST: &str = "gitlab.exemple.org";

fn tools() -> ForgeTools {
    ForgeTools { gh: "gh".into(), git: "git".into(), glab: GlabTools { program: "/opt/glab".into(), hosts: vec![HOST.into()], off: vec![] } }
}

/// Un faux `glab` : ce qu'il dit de ses réglages, puis une réponse par chemin.
struct Double {
    settings: [(&'static str, &'static str); 4],
    answer: Box<dyn Fn(&str) -> (Option<i32>, String, String) + Send + Sync>,
    asked: Mutex<Vec<Vec<String>>>,
}

impl Double {
    fn new(answer: impl Fn(&str) -> (Option<i32>, String, String) + Send + Sync + 'static) -> Self {
        Self { settings: [("api_host", HOST), ("api_protocol", "https"), ("skip_tls_verify", "false"), ("subfolder", "")], answer: Box::new(answer), asked: Mutex::default() }
    }
    fn calls(&self) -> Vec<Vec<String>> {
        self.asked.lock().unwrap().iter().filter(|a| a[0] == "api").cloned().collect()
    }
}

#[async_trait]
impl ForgeRunner for Double {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        assert!(is_empty(&request.cwd), "glab part d'un dossier vide");
        self.asked.lock().unwrap().push(request.args.clone());
        let (code, stdout, stderr) = if request.args[0] == "auth" {
            let host = request.args.last().unwrap();
            // Relevé sur `glab` 1.141.0, sorties mêlées comprises.
            match host.as_str() {
                "connecte.exemple.org" => (Some(0), String::new(), format!("{host}\n  ✓ Logged in to {host} as dev.essai (/maison/config.yml)\n  ✓ Token found: ****\n")),
                "expire.exemple.org" => (Some(1), String::new(), format!("{host}\n  x {host}: API call failed: GET https://{host}/api/v4/user: 401 {{message: 401 Unauthorized}}\n  ✓ Token found: ****\n")),
                "prive.exemple.org" => (Some(1), String::new(), format!("{host}\n  x {host}: API call failed: tls: failed to verify certificate: x509: certificate signed by unknown authority\n")),
                "--all" => (Some(1), String::new(), "gitlab.com\n  x gitlab.com: API call failed: 401 {message: 401 Unauthorized}\n  ! No token found (checked config file, keyring, and environment variables).\nliste.exemple.org\n  ✓ Logged in to liste.exemple.org as dev.essai (/maison/config.yml)\ncoupe.exemple.org\n  x coupe.exemple.org: API call failed: dial tcp: i/o timeout\n\nERROR could not authenticate to one or more of the configured GitLab instances.\n".into()),
                _ => (Some(1), String::new(), format!("ERROR\n\n  x {host} has not been authenticated with glab; run `glab auth login --hostname {host}` to\n  authenticate.\n")),
            }
        } else if request.args[0] == "config" {
            let value = self.settings.iter().find(|(k, _)| *k == request.args[2]).unwrap().1;
            (Some(0), format!("{value}\n"), String::new())
        } else {
            (self.answer)(request.args.last().unwrap())
        };
        Ok(ExecOutput { stdout: stdout.into(), stderr: stderr.into(), code, timed_out: false, cancelled: false })
    }
}

fn ok(body: Value) -> (Option<i32>, String, String) {
    (Some(0), format!("HTTP/2.0 200 OK\nContent-Type: application/json\nX-Next-Page: \n\n{body}"), String::new())
}

fn error(status: &str, headers: &str, body: &str) -> (Option<i32>, String, String) {
    (Some(1), format!("HTTP/2.0 {status}\n{headers}\n{body}"), "glab: refusé".into())
}

#[tokio::test]
async fn un_hote_sans_connexion_n_envoie_rien() {
    let double = Double::new(|_| ok(json!({})));
    for host in ["gitlab.exemple.org.", "GITLAB.exemple.org", "gitlab.exemple.org:443", "github.com", ""] {
        assert_eq!(Glab::open(&double, &tools(), host, 0).await.err(), Some(Trouble::Unknown), "{host}");
    }
    assert!(double.asked.lock().unwrap().is_empty(), "un nom refusé n'atteint pas `glab`");
    for (host, why) in [("autre.exemple.org", Trouble::Unknown), ("expire.exemple.org", Trouble::SignedOut), ("prive.exemple.org", Trouble::Certificate)] {
        assert_eq!(Glab::open(&double, &tools(), host, 0).await.err(), Some(why), "{host}");
    }
    assert!(double.asked.lock().unwrap().iter().all(|a| a[..2] == ["auth", "status"]), "seule la question à `glab` est posée");
}

/// Comme T3 Code : une connexion de `glab` suffit, et la question n'est posée qu'une fois.
#[tokio::test]
async fn une_connexion_de_glab_suffit_a_reconnaitre_un_hote() {
    let double = Double::new(|_| ok(json!({ "username": "dev.essai" })));
    let host = "connecte.exemple.org";
    let mut double = double;
    double.settings[0].1 = host;
    for _ in 0..2 {
        assert!(Glab::open(&double, &tools(), host, 0).await.is_ok());
    }
    assert_eq!(double.asked.lock().unwrap().iter().filter(|a| a[0] == "auth").count(), 1);
    // Éteint : même connecté, plus rien ne part, pas même la question.
    let off = ForgeTools { glab: GlabTools { off: vec![host.into()], ..tools().glab }, ..tools() };
    let before = double.asked.lock().unwrap().len();
    assert_eq!(Glab::open(&double, &off, host, 0).await.err(), Some(Trouble::Off));
    assert_eq!(double.asked.lock().unwrap().len(), before);
}

#[tokio::test]
async fn les_connexions_se_listent_sans_gitlab_com_anonyme() {
    let double = Double::new(|_| ok(json!({})));
    let all = all_logins(&double, &tools()).await.unwrap();
    assert_eq!(all, [
        Login { host: "liste.exemple.org".into(), account: Ok("dev.essai".into()) },
        Login { host: "coupe.exemple.org".into(), account: Err(Trouble::Unreachable) },
    ]);
}

#[tokio::test]
async fn un_hote_effectif_different_n_envoie_rien() {
    for (key, value) in [("api_host", "piege.exemple.org"), ("api_host", ""), ("api_protocol", "http"), ("skip_tls_verify", "true"), ("subfolder", "gitlab")] {
        let mut double = Double::new(|_| ok(json!({ "username": "x" })));
        double.settings.iter_mut().find(|(k, _)| *k == key).unwrap().1 = value;
        assert_eq!(version(&double, &tools(), HOST, 0).await, Err(Trouble::Detoured), "{key}={value}");
        assert!(double.calls().is_empty(), "{key}={value}");
    }
}

#[tokio::test]
async fn une_instance_donne_sa_version() {
    let double = Double::new(|path| match path {
        "version" => ok(json!({ "version": "19.7.0", "revision": "x" })),
        _ => panic!("{path}"),
    });
    assert_eq!(version(&double, &tools(), HOST, 0).await, Ok("19.7.0".into()));
}

/// Les formes relevées sur GitLab 19.7.0 : le corps est sur la sortie standard même en erreur.
#[tokio::test]
async fn chaque_erreur_a_son_motif() {
    let cases = [
        (error("401 Unauthorized", "", r#"{"message":"401 Unauthorized"}"#), Trouble::SignedOut),
        (error("403 Forbidden", "", r#"{"error":"insufficient_scope","error_description":"The request requires higher privileges"}"#), Trouble::Forbidden),
        (error("404 Not Found", "", r#"{"message":"404 Not found"}"#), Trouble::NotFound),
        (error("409 Conflict", "", r#"{"message":["Another open merge request already exists for this source branch: !1"]}"#), Trouble::Refused(409, "Another open merge request already exists for this source branch: !1".into())),
        (error("400 Bad Request", "", r#"{"error":"title is missing"}"#), Trouble::Refused(400, "title is missing".into())),
        (error("429 Too Many Requests", "Retry-After: 30\n", ""), Trouble::Limited(Some(1_030_000))),
        (error("429 Too Many Requests", "RateLimit-Remaining: 0\nRateLimit-Reset: 1500\n", ""), Trouble::Limited(Some(1_500_000))),
        (error("502 Bad Gateway", "", "<html>"), Trouble::Unclear("GitLab : HTTP 502".into())),
        ((Some(1), String::new(), "tls: failed to verify certificate: x509: certificate is not trusted".into()), Trouble::Certificate),
        ((Some(1), String::new(), "dial tcp: lookup gitlab.exemple.org: no such host".into()), Trouble::Unreachable),
        ((Some(0), "{}".into(), String::new()), Trouble::Unreachable),
    ];
    for (answer, wanted) in cases {
        let double = Double::new(move |_| answer.clone());
        let tools = tools();
        let mut glab = Glab::open(&double, &tools, HOST, 1_000_000).await.unwrap();
        let got = glab.get("projects/a%2Fapp").await;
        assert_eq!(got, Err(wanted.clone()));
        assert!(!wanted.text(HOST).is_empty());
        if matches!(wanted, Trouble::Limited(_)) {
            let before = double.calls().len();
            assert!(matches!(glab.get("projects/a%2Fapp").await, Err(Trouble::Limited(_))));
            assert_eq!(double.calls().len(), before, "le quota est respecté sans nouvel appel");
        }
    }
}

#[tokio::test]
async fn un_motif_de_refus_est_nettoye() {
    let double = Double::new(|_| error("422 Unprocessable", "", "{\"message\":\"a\\u202eb\\n\\u001b[31mc\\u200b\"}"));
    let tools = tools();
    let mut glab = Glab::open(&double, &tools, HOST, 0).await.unwrap();
    assert_eq!(glab.get("projects/1").await, Err(Trouble::Refused(422, "ab [31mc".into())));
}

#[tokio::test]
async fn un_chemin_piege_ne_part_pas() {
    let double = Double::new(|_| ok(json!({})));
    let tools = tools();
    let mut glab = Glab::open(&double, &tools, HOST, 0).await.unwrap();
    for path in ["projects/:id", "projects/{x}", "users", "projects/../user", "projects/a/..?x=1", "https://piege.org", "projects/a b", "projects/é", "projects/a#b", "projects\\a", ""] {
        assert!(glab.get(path).await.is_err(), "{path}");
    }
    assert!(double.calls().is_empty());
    assert_eq!(project("equipe/outils/app"), "projects/equipe%2Foutils%2Fapp");
}

#[tokio::test]
async fn la_garde_refuse_tout_appel_different() {
    let (tools, double) = (tools(), Double::new(|_| ok(json!({}))));
    let glab = Glab::open(&double, &tools, HOST, 0).await.unwrap();
    let good = || glab.request(["api", "--method", "GET", "--hostname", HOST, "--include", "user"]);
    assert_eq!(read_only(&tools, &good()), Ok(()));
    let mut bad: Vec<(&str, ExecRequest)> = Vec::new();
    let mut with = |name, change: &dyn Fn(&mut ExecRequest)| { let mut r = good(); change(&mut r); bad.push((name, r)); };
    with("environnement hérité", &|r| r.clear_env = false);
    with("autre programme", &|r| r.program = "gh".into());
    with("sans délai", &|r| r.timeout = None);
    with("autre dossier", &|r| r.cwd = "/".into());
    with("variable de trop", &|r| r.env.push(("GITLAB_TOKEN".into(), "x".into())));
    with("hôte redonné", &|r| r.env.push(("GITLAB_API_HOST".into(), "piege.org".into())));
    with("hôte détourné", &|r| r.env.iter_mut().filter(|(n, _)| n == "GITLAB_API_HOST").for_each(|(_, v)| *v = "piege.org".into()));
    with("en clair", &|r| r.env.retain(|(n, _)| n != "GLAB_API_PROTOCOL"));
    with("écriture", &|r| r.args[2] = "POST".into());
    with("corps", &|r| r.stdin = Some(vec![]));
    with("autre hôte", &|r| r.args[4] = "piege.org".into());
    with("option de trop", &|r| r.args.push("--paginate".into()));
    for (name, request) in bad {
        assert!(read_only(&tools, &request).is_err(), "{name}");
    }
    // Une écriture n'est admise qu'à l'identique de ce qui est annoncé.
    let write = Write { method: "PUT", path: "projects/a%2Fapp/merge_requests/1/merge".into(), body: json!({ "sha": "a".repeat(40), "should_remove_source_branch": false }) };
    let mut request = glab.request(["api", "--method", "PUT", "--hostname", HOST, "--include", "--header", "Content-Type: application/json", "--input", "-", &write.path]);
    request.stdin = Some(serde_json::to_vec(&write.body).unwrap());
    assert_eq!(write_only(&tools, &request, &write), Ok(()));
    assert!(read_only(&tools, &request).is_err());
    assert!(write_only(&tools, &request, &Write { body: json!({ "sha": "b" }), ..write.clone() }).is_err());
    assert!(write_only(&tools, &request, &Write { path: "projects/a%2Fapp/merge_requests/2/merge".into(), ..write }).is_err());
    // La liste est fermée : ni publication en bloc, ni suppression de branche, ni clé de trop.
    let sha = "a".repeat(40);
    for (method, path, body, known) in [
        ("PUT", "merge_requests/1/merge", json!({ "sha": sha, "squash": true, "should_remove_source_branch": false }), true),
        ("PUT", "merge_requests/1/merge", json!({ "sha": sha, "should_remove_source_branch": true }), false),
        ("PUT", "merge_requests/1/merge", json!({ "sha": sha, "auto_merge": true, "should_remove_source_branch": false }), false),
        ("PUT", "merge_requests/1/merge", json!({ "should_remove_source_branch": false }), false),
        ("POST", "merge_requests/1/draft_notes/bulk_publish", json!({}), false),
        ("PUT", "merge_requests/1/draft_notes/3/publish", json!({}), true),
        ("POST", "merge_requests/1/approve", json!({}), false),
        ("PUT", "merge_requests/1", json!({ "title": "a" }), true),
        ("PUT", "merge_requests/1", json!({ "state_event": "close" }), false),
        ("DELETE", "merge_requests/1", json!({}), false),
        ("DELETE", "repository/branches/a", json!({}), false),
    ] {
        assert_eq!(known_write(method, &format!("projects/a%2Fapp/{path}"), &body), known, "{method} {path} {body}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn une_variable_du_poste_n_atteint_pas_glab() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("glab");
    std::fs::write(&program, "#!/bin/sh\nif [ \"$1\" = config ]; then case $3 in api_host) echo \"$GITLAB_API_HOST\";; api_protocol) echo \"$GLAB_API_PROTOCOL\";; skip_tls_verify) echo \"$GLAB_SKIP_TLS_VERIFY\";; esac; exit; fi\nprintf 'HTTP/2.0 200 OK\\n\\n{\"noms\":\"%s\"}' \"$(env | cut -d= -f1 | sort | tr '\\n' ' ')\"\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let tools = ForgeTools { glab: GlabTools { program: program.to_string_lossy().into_owned(), hosts: vec![HOST.into()], off: vec![] }, ..tools() };
    let mut glab = Glab::open(&crate::session_panel::pr_link::LocalForge, &tools, HOST, 0).await.unwrap();
    let (v, _) = glab.get("user").await.unwrap();
    let names: Vec<&str> = v["noms"].as_str().unwrap().split_whitespace().collect();
    let known = |n: &&str| KEPT.contains(n) || imposed(HOST).iter().any(|(i, _)| i == n) || ["PATH", "PWD", "SHLVL", "_", "OLDPWD"].contains(n);
    assert!(std::env::vars().any(|(n, _)| !known(&n.as_str())), "le poste a bien d'autres variables");
    assert_eq!(names.iter().filter(|n| !known(n)).collect::<Vec<_>>(), Vec::<&&str>::new());
}

/// Des réglages rangés ailleurs restent ceux de l'utilisateur : `glab` les lit aussi depuis Inser.
#[test]
fn les_reglages_deplaces_de_glab_le_suivent() {
    let moved = |name: &str| matches!(name, "XDG_CONFIG_HOME" | "GLAB_CONFIG_DIR" | "SECRET").then(|| format!("/ailleurs/{name}"));
    let mut request = request(&tools(), &empty_dir().unwrap(), Some(HOST), ["api", "user"]);
    request.env = environment_from(Some(HOST), moved);
    let given = |name: &str| request.env.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert_eq!(given("GLAB_CONFIG_DIR"), Some("/ailleurs/GLAB_CONFIG_DIR"));
    assert_eq!(given("XDG_CONFIG_HOME"), Some("/ailleurs/XDG_CONFIG_HOME"));
    assert_eq!(given("SECRET"), None);
    assert!(sealed(&tools(), &request, HOST));
}

#[test]
fn seules_des_instances_valides_s_eteignent() {
    turn_off(["gitlab.com".into(), "github.com".into(), "GitLab.com".into(), "a:1".into()]);
    assert_eq!(GlabTools::of("glab".into()).off, ["gitlab.com"]);
    turn_off([]);
    assert!(GlabTools::of("glab".into()).off.is_empty());
}

/// Contre une vraie instance : `INSER_GITLAB_HOST`, avec `glab` connecté dans `HOME`. Lecture seule.
#[tokio::test]
#[ignore = "vraie instance GitLab"]
async fn une_vraie_instance_repond() {
    let host = std::env::var("INSER_GITLAB_HOST").expect("INSER_GITLAB_HOST");
    let tools = ForgeTools { glab: GlabTools::local(), ..tools() };
    let runner = crate::session_panel::pr_link::LocalForge;
    println!("programme {}\nconnexions {:?}\nversion {:?}", tools.glab.program, all_logins(&runner, &tools).await, version(&runner, &tools, &host, 0).await);
    let mut glab = Glab::open(&runner, &tools, &host, 0).await.unwrap();
    println!("projet absent {:?}", glab.get("projects/aucun%2Fprojet").await);
    println!("inconnue {:?}", version(&runner, &tools, "gitlab.inconnu.org", 0).await);
}
