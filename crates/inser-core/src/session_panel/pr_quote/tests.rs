//! US08 · Lecture d'une PR citée, sans réseau ni GitHub réel : un double du lanceur
//! ([`ForgeDouble`]) pour les réponses de `gh`, et un faux `gh` (script dans un dossier
//! temporaire neuf, désigné par `ForgeTools::gh`) lancé par le vrai lanceur local pour le succès
//! et le délai.

use super::*;
use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::i18n::{Language, with_language};
use crate::session_panel::pr_ci::ForgeDouble;
use crate::session_panel::pr_link::LocalForge;

const HEAD: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA1";

fn pull(number: u64, owner: &str, repo: &str) -> serde_json::Value {
    json!({
        "number": number,
        "title": "Cache\tcôté\nserveur",
        "state": "open",
        "merged_at": null,
        "body": "CORPS SECRET",
        "html_url": format!("https://github.com/{owner}/{repo}/pull/{number}"),
        "head": { "sha": HEAD, "ref": "feat/cache" },
        "base": { "ref": "main", "repo": { "name": repo, "owner": { "login": owner } } },
    })
}

fn out(code: Option<i32>, stdout: &str, stderr: &str) -> ExecOutput {
    ExecOutput { stdout: stdout.into(), stderr: stderr.into(), code, timed_out: false, cancelled: false }
}

/// Un lanceur simulé qui garde chaque commande reçue.
fn double(reply: impl Fn(&ExecRequest) -> ExecOutput + Send + Sync + 'static) -> (ForgeDouble, Arc<Mutex<Vec<ExecRequest>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let forge = ForgeDouble(Arc::new(move |r: &ExecRequest| {
        log.lock().unwrap().push(r.clone());
        reply(r)
    }));
    (forge, seen)
}

async fn read_with(forge: &ForgeDouble, owner: &str, repo: &str, number: u64) -> Result<PullFactsRead, PullReadError> {
    read(forge, &ForgeTools::default(), "github.com", owner, repo, number, DEADLINE).await
}

#[tokio::test]
async fn succes_une_seule_lecture_get_sans_shell_et_informations_approuvees() {
    let (forge, seen) = double(|_| out(Some(0), &pull(12, "Acme", "app").to_string(), ""));
    let read = read_with(&forge, "acme", "app", 12).await.unwrap();
    assert_eq!(
        read,
        PullFactsRead {
            number: 12,
            title: "Cache côté serveur".into(),
            state: "OPEN".into(),
            base: "main".into(),
            head: HEAD.to_ascii_lowercase(),
            url: "https://github.com/Acme/app/pull/12".into(),
        }
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "une seule commande");
    assert_eq!(seen[0].program, "gh", "gh lui-même, jamais un shell");
    assert_eq!(seen[0].args, ["api", "--method", "GET", "--hostname", "github.com", "repos/acme/app/pulls/12"]);
    assert_eq!(seen[0].timeout, Some(DEADLINE));
    assert_eq!(DEADLINE, Duration::from_secs(10));
    assert!(seen[0].env.contains(&("GH_PROMPT_DISABLED".into(), "1".into())), "aucune invite");
    assert!(seen[0].stdin.is_none());
    assert!(!format!("{read:?}").contains("CORPS SECRET"), "jamais le corps de la PR");
}

#[tokio::test]
async fn etats_fusionnee_et_fermee() {
    let mut merged = pull(3, "acme", "app");
    merged["state"] = json!("closed");
    merged["merged_at"] = json!("2026-01-01T00:00:00Z");
    let body = merged.to_string();
    let (forge, _) = double(move |_| out(Some(0), &body, ""));
    assert_eq!(read_with(&forge, "acme", "app", 3).await.unwrap().state, "MERGED");
    let mut closed = pull(3, "acme", "app");
    closed["state"] = json!("closed");
    let body = closed.to_string();
    let (forge, _) = double(move |_| out(Some(0), &body, ""));
    assert_eq!(read_with(&forge, "acme", "app", 3).await.unwrap().state, "CLOSED");
}

#[tokio::test]
async fn introuvable_ou_privee_404() {
    let (forge, _) = double(|_| {
        out(Some(1), r#"{"message":"Not Found","documentation_url":"https://docs.github.com","status":"404"}"#, "gh: Not Found (HTTP 404)\n")
    });
    let err = read_with(&forge, "acme", "secret", 7).await.unwrap_err();
    assert_eq!(err, PullReadError::NotFound);
    assert_eq!(err.message(), "pull request not found, or private for this gh account");
    with_language(Language::French, || assert_eq!(err.message(), "pull request introuvable, ou privée pour ce compte gh"));
}

#[tokio::test]
async fn non_connecte_invite_a_gh_auth_login() {
    let (forge, _) = double(|_| out(Some(4), "", "To get started with GitHub CLI, please run:  gh auth login\nAlternatively, populate the GH_TOKEN environment variable.\n"));
    let err = read_with(&forge, "acme", "app", 12).await.unwrap_err();
    assert_eq!(err, PullReadError::NotLoggedIn);
    assert_eq!(err.message(), "gh isn’t signed in: run gh auth login, then read again");
    with_language(Language::French, || assert_eq!(err.message(), "gh n’est pas connecté : lance gh auth login, puis relis"));
    // Identifiants révoqués : même invitation.
    let (forge, _) = double(|_| out(Some(1), r#"{"message":"Bad credentials"}"#, "gh: Bad credentials (HTTP 401)\n"));
    assert_eq!(read_with(&forge, "acme", "app", 12).await.unwrap_err(), PullReadError::NotLoggedIn);
}

#[tokio::test]
async fn delai_depasse_et_autres_echecs() {
    let (forge, _) = double(|_| ExecOutput { timed_out: true, ..out(None, "", "") });
    let err = read_with(&forge, "acme", "app", 12).await.unwrap_err();
    assert_eq!(err, PullReadError::TimedOut { secs: 10 });
    assert_eq!(err.message(), "GitHub did not respond within 10 s");
    with_language(Language::French, || assert_eq!(err.message(), "GitHub n’a pas répondu en 10 s"));
    let (forge, _) = double(|_| out(Some(1), "", "gh: API rate limit exceeded (HTTP 403)\n"));
    assert_eq!(read_with(&forge, "acme", "app", 12).await.unwrap_err(), PullReadError::RateLimited);
    let (forge, _) = double(|_| out(Some(1), "", "gh: Resource not accessible by integration (HTTP 403)\n"));
    assert_eq!(read_with(&forge, "acme", "app", 12).await.unwrap_err(), PullReadError::Forbidden);
    let (forge, _) = double(|_| out(Some(1), "", "error connecting to api.github.com\n"));
    assert_eq!(
        read_with(&forge, "acme", "app", 12).await.unwrap_err(),
        PullReadError::Unavailable("connection to api.github.com failed".into())
    );
    let huge = "x".repeat(MAX_OUTPUT + 1);
    let (forge, _) = double(move |_| out(Some(0), &huge, ""));
    assert_eq!(read_with(&forge, "acme", "app", 12).await.unwrap_err(), PullReadError::TooLarge);
}

#[tokio::test]
async fn gh_absent() {
    struct Missing;
    #[async_trait::async_trait]
    impl ForgeRunner for Missing {
        async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
            Err(BackendError::ProgramNotFound(r.program.clone()))
        }
    }
    let err = read(&Missing, &ForgeTools::default(), "github.com", "acme", "app", 12, DEADLINE).await.unwrap_err();
    assert_eq!(err, PullReadError::GhMissing);
    with_language(Language::French, || {
        assert_eq!(err.message(), "gh introuvable : installe GitHub CLI (gh) pour lire les pull requests")
    });
}

#[tokio::test]
async fn reponse_d_une_autre_pr_ou_illisible_refusee() {
    for body in [
        pull(13, "acme", "app").to_string(),
        pull(12, "other", "app").to_string(),
        pull(12, "acme", "fork").to_string(),
        {
            let mut v = pull(12, "acme", "app");
            v["head"]["sha"] = json!("abc");
            v.to_string()
        },
        {
            let mut v = pull(12, "acme", "app");
            v["state"] = json!("draft?");
            v.to_string()
        },
        "pas du json".to_string(),
    ] {
        let (forge, _) = double(move |_| out(Some(0), &body, ""));
        assert_eq!(read_with(&forge, "acme", "app", 12).await.unwrap_err(), PullReadError::Unexpected);
    }
}

#[tokio::test]
async fn arguments_refuses_sans_rien_lancer() {
    let (forge, seen) = double(|_| out(Some(0), "{}", ""));
    let cases: [(&str, &str, &str, u64, PullReadError); 10] = [
        ("github.com", "-R", "app", 1, PullReadError::Refused { field: "owner" }),
        ("github.com", "acme", "--jq=.body", 1, PullReadError::Refused { field: "repo" }),
        ("github.com", "acme", "app;rm", 1, PullReadError::Refused { field: "repo" }),
        ("github.com", "ac me", "app", 1, PullReadError::Refused { field: "owner" }),
        ("github.com", "acme", "../x", 1, PullReadError::Refused { field: "repo" }),
        ("github.com", "acme", "..", 1, PullReadError::Refused { field: "repo" }),
        ("github.com", "", "app", 1, PullReadError::Refused { field: "owner" }),
        ("github.com", "acme", "app", 0, PullReadError::Refused { field: "number" }),
        ("github.com", "acme", "app", u64::from(u32::MAX) + 1, PullReadError::Refused { field: "number" }),
        ("git lab.com", "acme", "app", 1, PullReadError::UnsupportedHost("git lab.com".into())),
    ];
    for (host, owner, repo, number, expected) in cases {
        let got = read(&forge, &ForgeTools::default(), host, owner, repo, number, DEADLINE).await;
        assert_eq!(got, Err(expected), "{host} {owner}/{repo}#{number}");
    }
    assert!(seen.lock().unwrap().is_empty(), "aucun argument refusé ne lance quoi que ce soit");
    with_language(Language::French, || {
        assert_eq!(
            PullReadError::Refused { field: "owner" }.message(),
            "propriétaire de pull request refusé : seuls les lettres, chiffres, « . », « _ » et « - » sont permis, sans « - » au début"
        );
    });
    // Le contrôle de lecture seule de la fiche de session vaut aussi ici.
    let request = request(&ForgeTools::default(), "github.com", "acme", "app", 12, DEADLINE).unwrap();
    assert!(read_only(&ForgeTools::default(), &request).is_ok());
}

/// Un faux `gh` exécutable, seul dans un dossier temporaire neuf.
#[cfg(unix)]
fn fake_gh(script: &str) -> (tempfile::TempDir, ForgeTools) {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gh");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tools = ForgeTools { gh: path.to_string_lossy().into_owned(), ..ForgeTools::default() };
    (dir, tools)
}

#[cfg(unix)]
#[tokio::test]
async fn faux_gh_reel_succes_par_le_lanceur_local() {
    let body = pull(12, "acme", "app").to_string();
    // Le faux gh vérifie ses arguments : toute autre commande échoue.
    let (_dir, tools) = fake_gh(&format!(
        "[ \"$*\" = \"api --method GET --hostname github.com repos/acme/app/pulls/12\" ] || {{ echo \"args: $*\" >&2; exit 9; }}\ncat <<'EOF'\n{body}\nEOF"
    ));
    let read = read(&LocalForge, &tools, "github.com", "acme", "app", 12, DEADLINE).await.unwrap();
    assert_eq!((read.title.as_str(), read.state.as_str(), read.base.as_str()), ("Cache côté serveur", "OPEN", "main"));
    assert_eq!(read.head, HEAD.to_ascii_lowercase());
}

#[cfg(unix)]
#[tokio::test]
async fn faux_gh_reel_delai_strict_arrete_la_commande() {
    let (_dir, tools) = fake_gh("exec sleep 30");
    let started = std::time::Instant::now();
    let err = read(&LocalForge, &tools, "github.com", "acme", "app", 12, Duration::from_millis(300)).await.unwrap_err();
    assert_eq!(err, PullReadError::TimedOut { secs: 1 });
    assert!(started.elapsed() < Duration::from_secs(5), "arrêté au délai, pas au bout de 30 s : {:?}", started.elapsed());
}

#[cfg(unix)]
#[tokio::test]
async fn faux_gh_reel_abandon_de_la_lecture_tue_le_processus() {
    let marker = tempfile::tempdir().unwrap();
    let done = marker.path().join("done");
    let (_dir, tools) = fake_gh(&format!("sleep 1\ntouch '{}'", done.display()));
    let reading = read(&LocalForge, &tools, "github.com", "acme", "app", 12, DEADLINE);
    // Abandonnée avant la fin : le processus est tué avec le futur.
    assert!(tokio::time::timeout(Duration::from_millis(200), reading).await.is_err());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!done.exists(), "la commande abandonnée n'a pas continué");
}
