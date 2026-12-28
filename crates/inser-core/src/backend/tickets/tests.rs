//! Doubles entièrement synthétiques : aucun programme lancé, aucun réseau, aucun compte réel.

use std::sync::Mutex;

use super::*;

const NOW: i64 = 1_800_000_000_000;

/// La table de réponses d'un `gh` simulé : code de sortie, sortie standard, sortie d'erreur.
type Answer = Box<dyn Fn(&str) -> (i32, String, String) + Send + Sync>;

/// Un `gh` simulé : chaque lecture reçue est notée, la réponse vient d'une table.
struct FakeGh {
    seen: Mutex<Vec<ExecRequest>>,
    answer: Answer,
}

impl FakeGh {
    fn new(answer: impl Fn(&str) -> (i32, String, String) + Send + Sync + 'static) -> Self {
        Self { seen: Mutex::new(vec![]), answer: Box::new(answer) }
    }

    fn endpoints(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().map(|r| r.args.last().cloned().unwrap_or_default()).collect()
    }
}

#[async_trait]
impl TicketRunner for FakeGh {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        self.seen.lock().unwrap().push(request.clone());
        let endpoint = request.args.last().cloned().unwrap_or_default();
        let (code, stdout, stderr) = (self.answer)(&endpoint);
        Ok(ExecOutput { stdout: stdout.into_bytes(), stderr: stderr.into_bytes(), code: Some(code), timed_out: false, cancelled: false })
    }
}

fn issue(number: u64, updated: &str) -> Value {
    json!({
        "number": number, "title": format!("Issue {number}"), "body": "Corps synthétique", "state": "open",
        "updated_at": updated, "html_url": format!("https://github.com/acme/app/issues/{number}")
    })
}

fn ok(v: Value) -> (i32, String, String) {
    (0, v.to_string(), String::new())
}

fn gh_request(args: &[&str]) -> ExecRequest {
    ExecRequest::new("gh", "/synth").args(args.iter().copied())
}

#[test]
fn seules_les_lectures_d_issues_peuvent_partir() {
    let tools = GhTools::default();
    let get = |endpoint: &str| gh_request(&["api", "--method", "GET", "--hostname", "github.com", endpoint]);
    for allowed in ["user", "repos/acme/app/issues/12", "repos/acme/app/issues?state=open&per_page=50&page=2"] {
        assert!(github_read_only(&tools, &get(allowed)).is_ok(), "{allowed}");
    }
    let refused = [
        gh_request(&["api", "--method", "POST", "--hostname", "github.com", "repos/acme/app/issues"]),
        gh_request(&["api", "--method", "PATCH", "--hostname", "github.com", "repos/acme/app/issues/12"]),
        gh_request(&["api", "--hostname", "github.com", "repos/acme/app/issues/12"]),
        gh_request(&["api", "graphql", "-f", "query=mutation{}"]),
        gh_request(&["issue", "close", "12"]),
        gh_request(&["issue", "comment", "12", "--body", "x"]),
        get("repos/acme/app/issues/12/comments"),
        get("repos/acme/app/issues?state=all&per_page=50&page=1"),
        get("repos/acme/app/pulls/12"),
        get("repos/../app/issues/12"),
        get("orgs/acme/issues"),
        gh_request(&["api", "--method", "GET", "--hostname", "evil.example", "repos/acme/app/issues/12"]),
        ExecRequest::new("sh", "/synth").args(["-c", "gh api user"]),
    ];
    for request in refused {
        assert!(github_read_only(&tools, &request).is_err(), "{:?} {:?}", request.program, request.args);
    }
    let mut with_input = get("user");
    with_input.stdin = Some(b"{}".to_vec());
    assert!(github_read_only(&tools, &with_input).is_err());
}

#[tokio::test]
async fn la_liste_github_pagine_ecarte_les_pr_et_garde_la_provenance() {
    let full: Vec<Value> = (1..=PER_PAGE as u64).map(|n| issue(n, "2026-12-01T00:00:00Z")).collect();
    let gh = FakeGh::new(move |endpoint| match endpoint {
        "user" => ok(json!({"login": "synth-user"})),
        e if e.ends_with("&page=1") => ok(Value::Array(full.clone())),
        e if e.ends_with("&page=2") => ok(json!([issue(200, "2026-12-02T00:00:00Z"), {"number": 201, "title": "PR", "pull_request": {}}])),
        _ => (1, String::new(), "gh: Not Found (HTTP 404)".into()),
    });
    let page = list_github(&gh, &GhTools::default(), "acme", "app", NOW).await.unwrap();
    assert_eq!(page.account, "synth-user");
    assert_eq!(page.items.len(), PER_PAGE as usize + 1);
    assert!(!page.truncated);
    assert!(page.items.iter().all(|s| s.reference.provider == TicketProvider::Github && s.account == "synth-user" && s.observed_at_ms == NOW));
    assert!(!page.items.iter().any(|s| s.reference.number == 201), "une pull request n'est pas un ticket");
    assert_eq!(gh.endpoints().iter().filter(|e| e.contains("issues?")).count(), 2);
    // Toutes les commandes reçues passent la porte de lecture.
    assert!(gh.seen.lock().unwrap().iter().all(|r| github_read_only(&GhTools::default(), r).is_ok()));
}

#[tokio::test]
async fn une_liste_sans_fin_est_bornee_et_dite_incomplete() {
    let full: Vec<Value> = (1..=PER_PAGE as u64).map(|n| issue(n, "2026-12-01T00:00:00Z")).collect();
    let gh = FakeGh::new(move |endpoint| if endpoint == "user" { ok(json!({"login": "u"})) } else { ok(Value::Array(full.clone())) });
    let page = list_github(&gh, &GhTools::default(), "acme", "app", NOW).await.unwrap();
    assert!(page.truncated);
    assert_eq!(gh.endpoints().iter().filter(|e| e.contains("issues?")).count(), MAX_PAGES as usize);
}

#[tokio::test]
async fn refus_introuvable_et_indisponible_restent_distincts() {
    let reference = TicketRef::github("acme", "app", 12).unwrap();
    let answer = |stderr: &'static str| {
        FakeGh::new(move |endpoint| if endpoint == "user" { ok(json!({"login": "u"})) } else { (1, String::new(), stderr.into()) })
    };
    let read = |gh: FakeGh| {
        let reference = reference.clone();
        async move { read_github(&gh, &GhTools::default(), &reference, NOW).await }
    };
    assert_eq!(read(answer("gh: Not Found (HTTP 404)")).await, Err(TicketFailure::NotFound));
    assert!(matches!(read(answer("HTTP 403: Resource not accessible by integration")).await, Err(TicketFailure::Forbidden(_))));
    assert!(matches!(read(answer("API rate limit exceeded (HTTP 403)")).await, Err(TicketFailure::Unavailable(_))));
    assert!(matches!(read(answer("error connecting to api.github.com")).await, Err(TicketFailure::Unavailable(_))));
    // Sans compte : refus, jamais une liste vide.
    let logged_out = FakeGh::new(|_| (4, String::new(), "To get started with GitHub CLI, please run: gh auth login".into()));
    assert!(matches!(github_account(&logged_out, &GhTools::default()).await, Err(TicketFailure::Forbidden(_))));
    // Une issue devenue pull request n'est plus ce ticket.
    let turned = FakeGh::new(|endpoint| {
        if endpoint == "user" { ok(json!({"login": "u"})) } else { ok(json!({"number": 12, "title": "x", "pull_request": {}})) }
    });
    assert_eq!(read(turned).await, Err(TicketFailure::NotFound));
}

#[tokio::test]
async fn la_revision_change_avec_le_contenu() {
    let gh = FakeGh::new(|endpoint| if endpoint == "user" { ok(json!({"login": "u"})) } else { ok(issue(12, "2026-12-01T00:00:00Z")) });
    let reference = TicketRef::github("acme", "app", 12).unwrap();
    let first = read_github(&gh, &GhTools::default(), &reference, NOW).await.unwrap();
    let gh2 =FakeGh::new(|endpoint| if endpoint == "user" { ok(json!({"login": "u"})) } else { ok(issue(12, "2026-12-02T00:00:00Z")) });
    let second = read_github(&gh2, &GhTools::default(), &reference, NOW).await.unwrap();
    assert_ne!(first.revision, second.revision);
    assert_eq!(first.reference, second.reference);
}

#[test]
fn un_meme_numero_chez_deux_fournisseurs_reste_deux_tickets() {
    let gh = TicketRef::github("acme", "app", 12).unwrap();
    let lin = TicketRef::linear("acme", "ENG", 12, "lin-1").unwrap();
    let other_repo = TicketRef::github("acme", "web", 12).unwrap();
    assert_ne!(gh.key(), lin.key());
    assert_ne!(gh.key(), other_repo.key());
    assert_eq!(gh.label(), "acme/app#12");
    assert_eq!(lin.label(), "ENG-12");
    assert!(gh.key().starts_with("v1:github:"));
    assert!(TicketRef::github("-x", "app", 1).is_none());
    assert!(TicketRef::github("acme", "app", 0).is_none());
    assert!(TicketRef::linear("acme", "ENG", 1, "a b").is_none());
}

/// Linear simulé : note les opérations reçues.
struct FakeLinear {
    seen: Mutex<Vec<LinearQuery>>,
    pages: Vec<Value>,
    issue: Value,
    org: &'static str,
}

#[async_trait]
impl LinearTransport for FakeLinear {
    async fn query(&self, query: &LinearQuery) -> Result<Value, TicketFailure> {
        let n = self.seen.lock().unwrap().iter().filter(|q| matches!(q, LinearQuery::TeamIssues { .. })).count();
        self.seen.lock().unwrap().push(query.clone());
        Ok(match query {
            LinearQuery::Viewer => json!({"viewer": {"id": "lin-user-1"}, "organization": {"urlKey": self.org}}),
            LinearQuery::TeamIssues { .. } => self.pages.get(n).cloned().unwrap_or(json!({"issues": {"nodes": []}})),
            LinearQuery::Issue { .. } => self.issue.clone(),
        })
    }
}

fn lin_node(number: u64, title: &str) -> Value {
    json!({
        "id": format!("lin-{number}"), "identifier": format!("ENG-{number}"), "number": number, "title": title,
        "description": "Synthétique", "url": format!("https://linear.app/synth/issue/ENG-{number}"),
        "updatedAt": "2026-12-01T00:00:00Z", "state": {"name": "Todo"}, "team": {"key": "ENG"}
    })
}

#[tokio::test]
async fn linear_lit_par_requetes_constantes_et_suit_le_curseur() {
    let linear = FakeLinear {
        seen: Mutex::new(vec![]),
        pages: vec![
            json!({"issues": {"nodes": [lin_node(12, "A")], "pageInfo": {"hasNextPage": true, "endCursor": "c1"}}}),
            json!({"issues": {"nodes": [lin_node(13, "B")], "pageInfo": {"hasNextPage": false, "endCursor": "c2"}}}),
        ],
        issue: json!({"issue": lin_node(12, "A modifié")}),
        org: "synth",
    };
    let page = list_linear(&linear, "ENG", NOW).await.unwrap();
    assert_eq!(page.items.iter().map(|s| s.reference.label()).collect::<Vec<_>>(), ["ENG-12", "ENG-13"]);
    assert_eq!(page.account, "lin-user-1");
    assert!(page.items.iter().all(|s| s.reference.org == "synth"));
    let seen = linear.seen.lock().unwrap().clone();
    assert!(seen.contains(&LinearQuery::TeamIssues { team: "ENG".into(), first: PER_PAGE, after: Some("c1".into()) }));
    // Aucune opération ne porte une mutation : seules les trois constantes existent.
    for q in &seen {
        assert!(q.document().starts_with("query Inser"));
        assert!(!q.document().contains("mutation"));
        assert_eq!(q.body()["query"], q.document());
    }
    let reread = read_linear(&linear, &page.items[0].reference, NOW).await.unwrap();
    assert_ne!(reread.revision, page.items[0].revision);
    // Un autre espace : refus, rien n'est lu du ticket.
    let other = FakeLinear { seen: Mutex::new(vec![]), pages: vec![], issue: json!({"issue": lin_node(12, "A")}), org: "autre" };
    assert!(matches!(read_linear(&other, &page.items[0].reference, NOW).await, Err(TicketFailure::Forbidden(_))));
    assert!(!other.seen.lock().unwrap().iter().any(|q| matches!(q, LinearQuery::Issue { .. })));
    // Ticket supprimé ou masqué : introuvable.
    let gone = FakeLinear { seen: Mutex::new(vec![]), pages: vec![], issue: json!({"issue": null}), org: "synth" };
    assert_eq!(read_linear(&gone, &page.items[0].reference, NOW).await, Err(TicketFailure::NotFound));
}

#[tokio::test]
async fn sans_acces_linear_la_lecture_dit_le_raccord() {
    let reference = TicketRef::linear("synth", "ENG", 12, "lin-12").unwrap();
    match read_linear(&NoLinearAccess, &reference, NOW).await {
        Err(TicketFailure::Unavailable(e)) => assert!(e.contains("INSER_LINEAR_READ_HEADERS")),
        other => panic!("{other:?}"),
    }
    assert!(matches!(list_linear(&NoLinearAccess, "ENG", NOW).await, Err(TicketFailure::Unavailable(_))));
    // Les doubles ne sont pas servis sans déclencheur.
    if std::env::var(MOCK_TICKETS_ENV).is_err() {
        assert!(GhTools::demo().is_none());
        assert!(linear_demo().is_none());
    }
}

/// Les doubles de recette (automation) : même numéro chez deux fournisseurs, Linear modifié
/// à la relecture, aucune commande réelle.
#[cfg(feature = "automation")]
#[tokio::test]
async fn les_doubles_de_recette_servent_la_recette_us35() {
    struct Fixture;
    #[async_trait]
    impl TicketRunner for Fixture {
        async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
            Ok(fixture::gh(request))
        }
    }
    let tools = GhTools { gh: "inser-test:gh-tickets".into() };
    let page = list_github(&Fixture, &tools, "acme", "app", NOW).await.unwrap();
    assert_eq!(page.items.iter().map(|s| s.reference.label()).collect::<Vec<_>>(), ["acme/app#12"]);
    let linear = fixture::FixtureLinear::default();
    let listed = list_linear(&linear, "ENG", NOW).await.unwrap();
    assert_eq!(listed.items.iter().map(|s| s.reference.label()).collect::<Vec<_>>(), ["ENG-12"]);
    assert_ne!(listed.items[0].reference.key(), page.items[0].reference.key());
    let reread = read_linear(&linear, &listed.items[0].reference, NOW).await.unwrap();
    assert_ne!(reread.revision, listed.items[0].revision, "modifié pendant la préparation");
    assert_eq!(read_github(&Fixture, &tools, &page.items[0].reference, NOW).await.unwrap().revision, page.items[0].revision);
}

#[test]
fn le_cache_est_strictement_lie_au_compte() {
    let snap = |account: &str, number: u64| TicketSnapshot {
        reference: TicketRef::github("acme", "app", number).unwrap(),
        account: account.into(),
        title: "t".into(),
        body: String::new(),
        url: String::new(),
        state: "open".into(),
        updated_at: String::new(),
        revision: "r".into(),
        observed_at_ms: NOW,
    };
    let mut cache = TicketCache::default();
    cache.observe(TicketProvider::Github, "alice", &[snap("alice", 1), snap("alice", 2), snap("bob", 3)]);
    let r1 = TicketRef::github("acme", "app", 1).unwrap();
    assert!(cache.get("alice", &r1).is_some());
    assert!(cache.get("bob", &r1).is_none());
    assert_eq!(cache.listed(TicketProvider::Github, "alice").len(), 2, "une lecture d'un autre compte n'est pas gardée");
    // Un autre compte lit : ce que le premier avait gardé disparaît.
    cache.observe(TicketProvider::Github, "bob", &[snap("bob", 3)]);
    assert!(cache.get("alice", &r1).is_none());
    assert!(cache.listed(TicketProvider::Github, "alice").is_empty());
    assert_eq!(cache.account(TicketProvider::Github), Some("bob"));
    cache.forget(TicketProvider::Github);
    assert!(cache.listed(TicketProvider::Github, "bob").is_empty());
}

#[tokio::test]
async fn dev_ins_294_identifiants_des_issues_sans_aucun_get_supplementaire() {
    for (viewer, number, authorized) in [(7, 42, true), (0, 42, false), (7, 0, false)] {
        let gh = FakeGh::new(move |endpoint| {
            if endpoint == "user" {
                return ok(json!({"login": "alpha", "id": viewer}));
            }
            let mut item = issue(12, "2026-12-01T00:00:00Z");
            item["id"] = json!(number);
            ok(json!([item, issue(13, "2026-12-01T00:00:00Z")]))
        });
        let page = list_github(&gh, &GhTools::default(), "acme", "app", NOW).await.unwrap();
        assert_eq!(gh.endpoints(), ["user", "repos/acme/app/issues?state=open&per_page=50&page=1", "user"]);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.github.get(&page.items[0].reference).copied(), authorized.then_some(GithubIdentity { viewer, issue: number }));
        assert!(!page.github.contains_key(&page.items[1].reference));
    }
}

#[tokio::test]
async fn dev_ins_294_le_meme_login_ne_suffit_pas_si_le_compte_change() {
    let uid = std::sync::atomic::AtomicU64::new(1);
    let gh = FakeGh::new(move |endpoint| match endpoint {
        "user" => ok(json!({"login": "alpha", "id": uid.fetch_add(1, std::sync::atomic::Ordering::SeqCst)})),
        _ => ok(json!([issue(12, "2026-12-01T00:00:00Z")])),
    });
    let result = list_github(&gh, &GhTools::default(), "acme", "app", NOW).await;
    assert!(matches!(result, Err(TicketFailure::Forbidden(_))));
}

#[tokio::test]
async fn une_lecture_github_n_est_pas_assignee_au_mauvais_compte() {
    let count = std::sync::atomic::AtomicUsize::new(0);
    let gh = FakeGh::new(move |endpoint| match endpoint {
        "user" => ok(json!({"login": if count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 { "alpha" } else { "beta" }})),
        _ => ok(json!([issue(12, "2026-12-01T00:00:00Z")])),
    });
    let result = list_github(&gh, &GhTools::default(), "acme", "app", NOW).await;
    assert!(matches!(result, Err(TicketFailure::Forbidden(_))));
}

#[tokio::test]
async fn linear_refuse_la_page_partielle_ou_l_equipe_etrangere() {
    for page in [
        json!({"issues": {"nodes": [lin_node(12,"a")], "pageInfo":{"hasNextPage":true}}}),
        json!({"issues": {"nodes": [lin_node(12,"a")], "pageInfo":{"hasNextPage":false}}}),
    ] {
        let team = if page["issues"]["pageInfo"]["hasNextPage"] == true { "ENG" } else { "OTHER" };
        let fake = FakeLinear { seen: Mutex::new(vec![]), pages: vec![page], issue: Value::Null, org: "synth" };
        assert!(list_linear(&fake, team, NOW).await.is_err());
    }
}
