use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::session_panel::forge::glab::GlabTools;

const HOST: &str = "gitlab.exemple.org";

fn hosts() -> Vec<String> {
    vec![HOST.into()]
}

fn tools() -> ForgeTools {
    ForgeTools { gh: "gh".into(), git: "git".into(), glab: GlabTools { program: "glab".into(), hosts: hosts(), off: vec![] } }
}

/// Une MR telle que GitLab 19.7.0 la décrit (champs relevés sur une vraie instance).
fn mr(number: u64, branch: &str, source: u64, state: &str) -> Value {
    json!({
        "iid": number, "title": "Draft: Ajoute la médiane", "state": state, "draft": true, "target_branch": "main", "source_branch": branch,
        "source_project_id": source, "target_project_id": 1, "sha": "d".repeat(40), "merge_commit_sha": null,
        "web_url": format!("https://{HOST}/equipe/outils/app/-/merge_requests/{number}"), "diff_refs": { "base_sha": "a".repeat(40), "head_sha": "d".repeat(40), "start_sha": "b".repeat(40) },
    })
}

struct Double {
    remotes: &'static str,
    list: Vec<Value>,
    /// Les projets que le jeton ne voit pas : GitLab répond 404, comme pour un projet qui n'existe pas.
    hidden: Vec<&'static str>,
    asked: Mutex<Vec<String>>,
}

impl Double {
    fn new(remotes: &'static str, list: Vec<Value>) -> Self {
        Self { remotes, list, hidden: vec![], asked: Mutex::default() }
    }
    fn reached(&self, program: &str) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter(|a| a.starts_with(program)).cloned().collect()
    }
}

#[async_trait]
impl ForgeRunner for Double {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        self.asked.lock().unwrap().push(format!("{} {}", request.program, args.join(" ")));
        let found = |body: Value| (0, format!("HTTP/2.0 200 OK\n\n{body}"));
        let (code, stdout) = match (request.program.as_str(), args.as_slice()) {
            ("git", [_, _, "remote", "-v"]) => (0, self.remotes.to_string()),
            ("git", [_, _, "rev-parse", "--abbrev-ref", "HEAD"]) => (0, "sujet/mediane\n".into()),
            ("git", _) => (128, String::new()),
            ("glab", ["auth", ..]) => (1, String::new()),
            ("glab", ["config", "get", key, ..]) => (0, match *key { "api_host" => HOST, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" }.into()),
            ("glab", [.., "user"]) => found(json!({ "username": "dev.essai" })),
            ("glab", [.., "projects/7"]) => found(json!({ "path_with_namespace": "dev.essai/app" })),
            ("glab", [.., path]) if self.hidden.iter().any(|p| path.starts_with(&format!("{}/", project(p)))) => (1, "HTTP/2.0 404 Not Found\n\n{\"message\":\"404 Project Not Found\"}".into()),
            ("glab", [.., path]) if path.contains("merge_requests?") => found(Value::Array(self.list.clone())),
            ("glab", [.., path]) => {
                let number = path.rsplit('/').next().and_then(|n| n.parse::<u64>().ok());
                match self.list.iter().find(|v| v["iid"].as_u64() == number) {
                    Some(v) => found(v.clone()),
                    None => (1, "HTTP/2.0 404 Not Found\n\n{\"message\":\"404 Not found\"}".into()),
                }
            }
            ("gh", _) => (0, r#"{"login":"kev"}"#.into()),
            other => panic!("{other:?}"),
        };
        Ok(ExecOutput { stdout: stdout.into(), stderr: vec![], code: Some(code), timed_out: false, cancelled: false })
    }
}

/// Aucune de ces adresses n'est lue comme une merge request, donc aucune connexion n'est possible.
#[tokio::test]
async fn le_corpus_hostile_n_ouvre_aucune_connexion() {
    let hostile = [
        "http://gitlab.exemple.org/a/app/-/merge_requests/1", "https://gіtlab.exemple.org/a/app/-/merge_requests/1", "https://gitlab.exemple.org./a/app/-/merge_requests/1",
        "https://GitLab.exemple.org/a/app/-/merge_requests/1", "https://u:p@gitlab.exemple.org/a/app/-/merge_requests/1", "https://gitlab.exemple.org@piege.org/a/app/-/merge_requests/1",
        "https://gitlab.exemple.org:8443/a/app/-/merge_requests/1", "https://gitlab.exemple.org/a/../b/app/-/merge_requests/1", "https://gitlab.exemple.org/a%2Fb/app/-/merge_requests/1",
        "https://gitlab.exemple.org/a/app%00/-/merge_requests/1", "https://gitlab.exemple.org/a/app/-/merge_requests/01", "https://gitlab.exemple.org/a/app/-/merge_requests/1/../../x",
        "https://gitlab.exemple.org/app/-/merge_requests/1", "https://gitlab.exemple.org/a/app/-/issues/1", "https://gitlab.exemple.org\\@piege.org/a/app/-/merge_requests/1", "https://[::1]/a/app/-/merge_requests/1",
        "https://127.0.0.1/a/app/-/merge_requests/1", "https://github.com/a/app/-/merge_requests/1",
    ];
    for url in hostile {
        assert_eq!(mr_from_url(url), None, "{url}");
        assert!(!matches!(parse_pr_input(url), Ok(PrInput::Qualified(_))), "{url}");
    }
    // Bien écrites, mais d'un hôte où `glab` n'est pas connecté : nommées, jamais jointes.
    let double = Double::new("", vec![]);
    for host in ["gitlab.exemple.org.piege.org", "piege.org", "xn--gtlab-9za.exemple.org"] {
        let url = format!("https://{host}/a/app/-/merge_requests/1");
        let pr = mr_from_url(&url).unwrap();
        assert_eq!(input(&url, &hosts()), Some(Ok(PrInput::Qualified(pr.clone()))));
        assert_eq!(view(&double, &tools(), &pr, 0).await, Lookup::Forbidden(Trouble::Unknown.text(host)));
    }
    assert!(double.asked.lock().unwrap().iter().all(|a| a.starts_with("glab auth status --hostname ")));
}

#[test]
fn une_saisie_gitlab_se_lit() {
    let mr = PrRef::gitlab(HOST, "equipe/outils/app", 12).unwrap();
    for text in ["", "/diffs", "/commits?x=1", "/pipelines/", "#note_4", "?tab=a#b"].map(|tail| format!("https://{HOST}/equipe/outils/app/-/merge_requests/12{tail}")) {
        assert_eq!(input(&text, &hosts()), Some(Ok(PrInput::Qualified(mr.clone()))), "{text}");
    }
    assert_eq!(input("equipe/outils/app!12", &hosts()), Some(Ok(PrInput::Qualified(mr))));
    assert_eq!(input("!12", &hosts()), Some(Ok(PrInput::Number(12))));
    assert_eq!(input("!0", &hosts()), Some(Err(InputRefusal::Unreadable)));
    // L'hôte n'est pas nommé : sans instance, ou avec deux, rien ne se devine.
    assert_eq!(input("equipe/app!12", &[]), Some(Err(InputRefusal::Unreadable)));
    assert_eq!(input("equipe/app!12", &[HOST.into(), "gitlab.com".into()]), Some(Err(InputRefusal::Unreadable)));
    // Ce qui vise GitHub ne passe pas par ici.
    for text in ["#12", "12", "a/app#12", "https://github.com/a/app/pull/12"] {
        assert_eq!(input(text, &hosts()), None, "{text}");
    }
}

#[test]
fn le_port_ssh_ne_change_pas_l_hote() {
    let same = Some((HOST.to_string(), "equipe/outils/app".to_string()));
    for url in [
        "git@gitlab.exemple.org:equipe/outils/app.git", "ssh://git@gitlab.exemple.org:2222/equipe/outils/app.git", "ssh://git@gitlab.exemple.org/equipe/outils/app",
        "https://gitlab.exemple.org/equipe/outils/app.git", "https://oauth2:secret@gitlab.exemple.org/equipe/outils/app.git/",
    ] {
        assert_eq!(remote(url), same, "{url}");
    }
    for url in ["https://gitlab.exemple.org:8443/a/app.git", "http://gitlab.exemple.org/a/app.git", "/srv/depot.git", "serveur:a/app", "git@serveur:a/app", "git@github.com:a/app.git", "file:///a/app"] {
        assert_eq!(remote(url), None, "{url}");
    }
}

#[tokio::test]
async fn origin_choisit_la_forge() {
    let lines = |all: &[(&str, &str)]| all.iter().map(|(n, u)| (n.to_string(), u.to_string())).collect::<Vec<_>>();
    let (lab, hub, other) = ("git@gitlab.exemple.org:a/app.git", "git@github.com:a/app.git", "git@bitbucket.org:a/app.git");
    let double = Double::new("", vec![]);
    let known = tools();
    let none = ForgeTools { glab: GlabTools { hosts: vec![], ..tools().glab }, ..tools() };
    let asked = || double.asked.lock().unwrap().len();
    for (all, wanted) in [
        (vec![("origin", lab), ("miroir", hub)], Place::GitLab(HOST.into())),
        (vec![("origin", hub), ("miroir", lab)], Place::GitHub),
        (vec![("origin", other), ("miroir", lab)], Place::GitLab(HOST.into())),
        (vec![("origin", other)], Place::Unread("bitbucket.org".into(), Trouble::Unknown)),
        (vec![("origin", "/srv/depot.git")], Place::GitHub),
    ] {
        assert_eq!(place(&double, &known, &lines(&all)).await, wanted, "{all:?}");
    }
    assert_eq!(place(&double, &none, &lines(&[("origin", lab), ("miroir", hub)])).await, Place::GitHub, "sans connexion, GitHub comme avant");
    let before = asked();
    assert_eq!(place(&double, &none, &lines(&[("origin", hub), ("amont", hub)])).await, Place::GitHub);
    assert_eq!(asked(), before, "un dépôt GitHub ne demande rien à `glab`");
}

fn request() -> LinkRequest {
    LinkRequest { folder: Some("/depot".into()), suggest: true, ..Default::default() }
}

#[tokio::test]
async fn un_sous_groupe_est_retrouve_par_sa_branche() {
    let double = Double::new("origin\tssh://git@gitlab.exemple.org:2222/equipe/outils/app.git (fetch)\n", vec![mr(1, "sujet/mediane", 1, "closed"), mr(2, "sujet/mediane", 1, "opened")]);
    let report = gather(&Forge { runner: &double, tools: &tools(), folder: Some("/depot".into()), now_ms: 5 }, HOST, &[("origin".into(), "git@gitlab.exemple.org:equipe/outils/app.git".into())], &request()).await.0;
    let Some(Lookup::Found(s)) = &report.suggestion else { panic!("{report:?}") };
    assert_eq!((s.pr.label(), s.state.as_str(), s.is_draft, s.account.as_str()), ("equipe/outils/app!2".into(), "OPEN", true, "dev.essai"));
    assert_eq!((s.head_owner.as_deref(), s.head_repo.as_deref(), s.base_sha.clone()), (Some("equipe/outils"), Some("app"), Some("b".repeat(40))));
    // Par la porte commune, sans jamais appeler `gh`.
    let (same, _) = super::super::gather_head(&double, &tools(), &request(), 5).await;
    assert_eq!(same.suggestion, report.suggestion);
    assert!(double.reached("gh ").is_empty());
}

/// « Délier » retire la suggestion, pas la forge : ni appel à `gh`, ni merge request proposée. Un dépôt GitHub délié,
/// lui, ne demande rien à `glab`.
#[tokio::test]
async fn une_fiche_deliee_garde_sa_forge() {
    let deliee = |mr: PrRef| {
        let mut saved = TaskPrLinks::default();
        saved.unlink(&mr, 4);
        saved.request(Some("/depot".into()), None)
    };
    let double = Double::new("origin\tgit@gitlab.exemple.org:equipe/outils/app.git (fetch)\n", vec![mr(2, "sujet/mediane", 1, "opened")]);
    let (report, _) = super::super::gather_head(&double, &tools(), &deliee(PrRef::gitlab(HOST, "equipe/outils/app", 2).unwrap()), 5).await;
    assert_eq!((report.host.as_deref(), report.forge.account()), (Some(HOST), Some("dev.essai")));
    assert!(report.suggestion.is_none(), "{:?}", report.suggestion);
    assert!(double.reached("gh ").is_empty(), "{:?}", double.reached("gh "));

    let double = Double::new("origin\tgit@github.com:a/app.git (fetch)\n", vec![]);
    let (report, _) = super::super::gather_head(&double, &tools(), &deliee(PrRef::github("a", "app", 2).unwrap()), 5).await;
    assert_eq!((report.host, report.forge.account()), (None, Some("kev")));
    assert!(report.suggestion.is_none() && double.reached("glab ").is_empty());
}

/// Un jeton limité à un autre projet : ce n'est pas « aucune merge request ».
#[tokio::test]
async fn un_projet_cache_n_est_pas_une_branche_sans_mr() {
    const ONE: &str = "origin\tgit@gitlab.exemple.org:equipe/outils/app.git (fetch)\n";
    const TWO: &str = "origin\tgit@gitlab.exemple.org:equipe/outils/app.git (fetch)\namont\tgit@gitlab.exemple.org:equipe/amont/app.git (fetch)\n";
    let refused = Lookup::Forbidden("Repository not found or not accessible with this account: equipe/outils/app".into());
    let cases = [(ONE, vec!["equipe/outils/app"], refused.clone(), 1), (TWO, vec!["equipe/outils/app"], Lookup::Empty, 2), (ONE, vec![], Lookup::Empty, 1)];
    for (remotes, hidden, wanted, searches) in cases {
        let double = Double { hidden: hidden.clone(), ..Double::new(remotes, vec![]) };
        let (report, _) = super::super::gather_head(&double, &tools(), &request(), 5).await;
        assert_eq!((report.suggestion, report.forge), (Some(wanted), ForgeState::Ready("dev.essai".into())), "{hidden:?}");
        assert_eq!(double.reached("glab api").iter().filter(|a| a.contains("merge_requests?")).count(), searches, "un refus ne se redemande pas");
    }
    // La recherche demandée à la main le dit aussi, dépôt par dépôt, comme avant.
    let double = Double { hidden: vec!["equipe/outils/app"], ..Double::new(TWO, vec![]) };
    let forge = Forge { runner: &double, tools: &tools(), folder: Some("/depot".into()), now_ms: 5 };
    let lines = [("origin".to_string(), "git@gitlab.exemple.org:equipe/outils/app.git".to_string()), ("amont".into(), "git@gitlab.exemple.org:equipe/amont/app.git".into())];
    let found = search_branch(&forge, HOST, &lines, "sujet/mediane").await;
    assert_eq!((found.lookup, found.refused), (Lookup::Empty, Some("Repository not found or not accessible with this account: equipe/outils/app".into())));
}

#[tokio::test]
async fn un_fork_inconnu_n_est_pas_suggere() {
    let double = Double::new("origin\tgit@gitlab.exemple.org:equipe/outils/app.git (fetch)\n", vec![mr(3, "sujet/mediane", 7, "opened")]);
    let (report, _) = super::super::gather_head(&double, &tools(), &request(), 5).await;
    assert_eq!(report.suggestion, Some(Lookup::Empty), "même branche, autre projet source");
    // Désignée, elle se lit, avec son vrai projet source.
    let pr = PrRef::gitlab(HOST, "equipe/outils/app", 3).unwrap();
    let Lookup::Found(s) = view(&double, &tools(), &pr, 5).await else { panic!() };
    assert_eq!((s.head_owner.as_deref(), s.head_repo.as_deref()), (Some("dev.essai"), Some("app")));
}

#[tokio::test]
async fn un_hote_inconnu_donne_son_motif() {
    let double = Double::new("origin\tgit@bitbucket.org:a/app.git (fetch)\n", vec![]);
    let (report, _) = super::super::gather_head(&double, &tools(), &request(), 5).await;
    assert_eq!(report.forge, ForgeState::Unavailable(Trouble::Unknown.text("bitbucket.org")));
    assert_eq!(report.unread, Some(("bitbucket.org".into(), Trouble::Unknown)));
    assert_eq!(double.reached("glab"), ["glab auth status --hostname bitbucket.org"]);
    let numbered = lookup_input(&double, &tools(), Some("/depot".into()), &PrInput::Number(2), 5).await;
    assert_eq!(numbered, Err(InputRefusal::Unread(Trouble::Unknown.text("bitbucket.org"))));
}

#[tokio::test]
async fn une_mr_encore_en_preparation_n_invente_pas_son_commit() {
    let mut v = mr(4, "sujet/mediane", 1, "opened");
    v["sha"] = Value::Null;
    let double = Double::new("", vec![v]);
    let pr = PrRef::gitlab(HOST, "equipe/outils/app", 4).unwrap();
    assert!(matches!(view(&double, &tools(), &pr, 5).await, Lookup::Unavailable(e) if e.contains("still preparing")));
}

#[tokio::test]
async fn un_projet_renomme_n_est_pas_confondu() {
    let mut v = mr(5, "sujet/mediane", 1, "opened");
    v["web_url"] = json!(format!("https://{HOST}/equipe/nouveau/app/-/merge_requests/5"));
    let double = Double::new("", vec![v]);
    let pr = PrRef::gitlab(HOST, "equipe/outils/app", 5).unwrap();
    assert!(matches!(view(&double, &tools(), &pr, 5).await, Lookup::Unavailable(_)));
}

/// Contre une vraie instance : la MR 2 de `equipe/outils/app`, retrouvée par sa branche puis par son adresse.
#[tokio::test]
#[ignore = "vraie instance GitLab"]
async fn une_vraie_mr_se_retrouve() {
    let host = std::env::var("INSER_GITLAB_HOST").expect("INSER_GITLAB_HOST");
    let tools = ForgeTools { glab: GlabTools { hosts: vec![host.clone()], ..GlabTools::local() }, ..tools() };
    let dir = tempfile::tempdir().unwrap();
    for args in [vec!["init", "-q", "-b", "sujet/mediane"], vec!["remote", "add", "origin", &format!("ssh://git@{host}:2289/equipe/outils/app.git")], vec!["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "--allow-empty", "-m", "x"]] {
        assert!(std::process::Command::new("git").arg("-C").arg(dir.path()).args(args).status().unwrap().success());
    }
    let folder = Some(dir.path().to_string_lossy().into_owned());
    let (report, _) = super::super::gather_head(&LocalForge, &tools, &LinkRequest { folder, suggest: true, ..Default::default() }, 5).await;
    println!("par la branche : {:#?}", report.suggestion);
    let pr = mr_from_url(&format!("https://{host}/equipe/outils/app/-/merge_requests/2/diffs")).unwrap();
    println!("par l'adresse : {}", matches!(view(&LocalForge, &tools, &pr, 5).await, Lookup::Found(s) if Some(Lookup::Found(s.clone())) == report.suggestion));
}
