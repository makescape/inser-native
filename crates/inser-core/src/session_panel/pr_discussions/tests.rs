//! T066 · Forge GitHub simulée, sans réseau ni programme réel : un fil ouvert, un fil résolu, un
//! fil ancien (fichier renommé), un commentaire général et des verdicts, répartis sur deux pages.
//! Seconde page refusée puis rétablie, fil résolu à distance, fusionnabilité inconnue, quota,
//! changement de compte et de tête. `FakeForge` vérifie le contrôle de lecture avant chaque appel
//! et garde chaque commande.

use super::*;
use crate::session_panel::pr_link::{ActiveLink, LinkOrigin, PrSnapshot};
use std::collections::HashSet;
use std::future::Future;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

const NOW: i64 = 1_800_000_000_000;
const FOLDER: &str = "/synth/worktrees/task-a";

fn head() -> String {
    format!("1212aaa{}", "2".repeat(33))
}

fn old() -> String {
    format!("0b0b0b0{}", "0".repeat(33))
}

fn other_head() -> String {
    format!("3434ccc{}", "4".repeat(33))
}

fn tools() -> ForgeTools {
    ForgeTools::default()
}

fn key() -> DiscussionKey {
    DiscussionKey::new(
        PrRef::github("acme", "app", 12).unwrap(),
        "synth-user",
        &head(),
    )
    .unwrap()
}

fn request(page_size: u32) -> DiscussionRequest {
    DiscussionRequest {
        page_size,
        ..DiscussionRequest::new(key(), Some(FOLDER.into()))
    }
}

fn ok(stdout: &str) -> ExecOutput {
    ExecOutput {
        stdout: stdout.as_bytes().to_vec(),
        stderr: vec![],
        code: Some(0),
        timed_out: false,
        cancelled: false,
    }
}

fn fail(stderr: &str) -> ExecOutput {
    ExecOutput {
        stdout: vec![],
        stderr: stderr.as_bytes().to_vec(),
        code: Some(1),
        timed_out: false,
        cancelled: false,
    }
}

fn thread(
    n: u64,
    path: &str,
    line: Option<u32>,
    side: &str,
    resolved: bool,
    outdated: bool,
    commit: &str,
) -> Value {
    json!({
        "id": format!("PRRT_{n}"),
        "isResolved": resolved,
        "isOutdated": outdated,
        "path": path,
        "line": line,
        "startLine": null,
        "originalLine": 7,
        "originalStartLine": null,
        "diffSide": side,
        "startDiffSide": null,
        "subjectType": "LINE",
        "resolvedBy": if resolved { json!({"login": "relectrice"}) } else { Value::Null },
        "comments": {"totalCount": 2, "nodes": [{
            "fullDatabaseId": 900 + n,
            "url": format!("https://github.com/acme/app/pull/12#discussion_r{}", 900 + n),
            "body": format!("Demande {n}"),
            "createdAt": "2026-12-01T10:00:00Z",
            "author": {"login": "relectrice"},
            "commit": {"oid": commit},
            "originalCommit": {"oid": old()},
            "diffHunk": "@@ -1,3 +1,4 @@\n a\n-b\n+c"
        }]},
        "latest": {"nodes": [{"createdAt": "2026-12-02T09:00:00Z", "updatedAt": "2026-12-02T09:30:00Z", "author": {"login": "kev"}}]}
    })
}

fn general(n: u64, body: &str) -> Value {
    json!({
        "id": n,
        "user": {"login": "lecteur"},
        "body": body,
        "created_at": "2026-12-01T08:00:00Z",
        "updated_at": "2026-12-01T08:05:00Z",
        "html_url": format!("https://github.com/acme/app/pull/12#issuecomment-{n}")
    })
}

fn review(n: u64, author: &str, state: &str, commit: &str, at: &str, body: &str) -> Value {
    json!({
        "id": n,
        "user": {"login": author},
        "state": state,
        "body": body,
        "commit_id": commit,
        "submitted_at": at,
        "html_url": format!("https://github.com/acme/app/pull/12#pullrequestreview-{n}")
    })
}

struct World {
    account: String,
    move_head: bool,
    swap_login: bool,
    moved_page: Option<u32>,
    other_reader: Option<u32>,
    forbidden: bool,
    partial: bool,
    last_credit: bool,
    head: String,
    mergeable: Value,
    merge_state: &'static str,
    general: Vec<Value>,
    reviews: Vec<Value>,
    threads: Vec<Value>,
    down: HashSet<(&'static str, u32)>,
    throttled: HashSet<(&'static str, u32)>,
    graphql_error: bool,
    local_head: String,
    status: String,
    calls: Vec<Vec<String>>,
}

#[derive(Clone)]
struct FakeForge(Arc<Mutex<World>>);

/// Quatre retours : un fil ouvert, un résolu, un ancien sur un fichier renommé, un général ; un
/// verdict de changements demandés sur la tête.
fn world() -> FakeForge {
    FakeForge(Arc::new(Mutex::new(World {
        account: "synth-user".into(),
        move_head: false,
        swap_login: false,
        moved_page: None,
        other_reader: None,
        forbidden: false,
        partial: false,
        last_credit: false,
        head: head(),
        mergeable: json!(true),
        merge_state: "clean",
        general: vec![general(1, "Merci, quelques remarques.")],
        reviews: vec![review(
            1,
            "relectrice",
            "CHANGES_REQUESTED",
            &head(),
            "2026-12-01T09:00:00Z",
            "À reprendre",
        )],
        threads: vec![
            thread(1, "src/a.rs", Some(10), "RIGHT", false, false, &head()),
            thread(2, "src/b.rs", Some(4), "RIGHT", true, false, &head()),
            thread(3, "src/old_name.rs", None, "RIGHT", false, true, &old()),
        ],
        down: HashSet::new(),
        throttled: HashSet::new(),
        graphql_error: false,
        local_head: head(),
        status: String::new(),
        calls: Vec::new(),
    })))
}

impl World {
    fn page(&self, source: &'static str, items: &[Value], page: u32, per: usize) -> ExecOutput {
        if self.throttled.contains(&(source, page)) {
            return fail("gh: API rate limit exceeded for user ID 1. (HTTP 403)");
        }
        if self.down.contains(&(source, page)) {
            return fail("error connecting to api.github.com");
        }
        let start = (page as usize - 1) * per;
        let slice = items
            .iter()
            .skip(start)
            .take(per)
            .cloned()
            .collect::<Vec<_>>();
        ok(&Value::Array(slice).to_string())
    }

    fn rest(&self, endpoint: &str) -> ExecOutput {
        let (path, query) = endpoint.split_once('?').unwrap_or((endpoint, ""));
        let param = |name: &str| {
            query
                .split('&')
                .find_map(|p| p.strip_prefix(&format!("{name}=")))
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(1)
        };
        let (page, per) = (param("page"), param("per_page") as usize);
        match path {
            "user" if self.down.contains(&("user", 2)) && self.calls.iter()
                .filter(|args| args.last().is_some_and(|s| s == "user")).count() == 2 => fail("offline"),
            "user" if self.throttled.contains(&("user", self.calls.iter()
                .filter(|args| args.last().is_some_and(|s| s == "user")).count() as u32)) =>
                ok(&format!("HTTP/2.0 200 OK\r\nX-RateLimit-Remaining: 0\r\nRetry-After: 120\r\n\r\n{}", json!({"login": self.account}))),
            "user" => ok(&json!({"login": self.account}).to_string()),
            "repos/acme/app/pulls/12" => ok(&json!({
                "number": 12,
                "html_url": "https://github.com/acme/app/pull/12",
                "mergeable": self.mergeable,
                "mergeable_state": self.merge_state,
                "base": {"ref": "main", "repo": {"name": "app", "owner": {"login": "acme"}}},
                "head": {"sha": self.head}
            })
            .to_string()),
            "repos/acme/app/issues/12/comments" if self.forbidden => ok("HTTP/2.0 403 Forbidden\r\n\r\n{}"),
            "repos/acme/app/issues/12/comments" => self.page("general", &self.general, page, per),
            "repos/acme/app/pulls/12/reviews" => self.page("reviews", &self.reviews, page, per),
            _ => fail("gh: Not Found (HTTP 404)"),
        }
    }

    fn graphql(&self, args: &[&str]) -> ExecOutput {
        let value = |name: &str| {
            args.iter()
                .find_map(|a| a.strip_prefix(&format!("{name}=")))
        };
        let per: usize = value("first").unwrap().parse().unwrap();
        let page: u32 =
            value("cursor").map_or(1, |c| c.strip_prefix("cur:").unwrap().parse().unwrap());
        if self.throttled.contains(&("threads", page)) {
            return fail("gh: API rate limit exceeded");
        }
        if self.down.contains(&("threads", page)) {
            return fail("error connecting to api.github.com");
        }
        if self.graphql_error {
            return ok(
                &json!({"data": null, "errors": [{"message": "Something went wrong"}]}).to_string(),
            );
        }
        let start = (page as usize - 1) * per;
        let nodes = self
            .threads
            .iter()
            .skip(start)
            .take(per)
            .cloned()
            .collect::<Vec<_>>();
        let next = start + per < self.threads.len();
        let viewer = if self.other_reader == Some(page) { "autre" } else { "synth-user" };
        let last = self.last_credit && self.other_reader == Some(page);
        let sha = if last { None } else if self.moved_page == Some(page) { Some(other_head()) } else { Some(head()) };
        let body = json!({"data": {"viewer":{"login":viewer},"repository": {"nameWithOwner":"acme/app","pullRequest": {"number":12,"headRefOid":sha,"reviewThreads": {
            "pageInfo": {"hasNextPage": next, "endCursor": if next { json!(format!("cur:{}", page + 1)) } else { Value::Null }},
            "nodes": nodes
        }}}}});
        if self.partial && page == 2 {
            let mut body = body;
            body["errors"] = json!([{"message":"secret"}]);
            let quota = if last { "X-RateLimit-Remaining: 0\r\nRetry-After: 120\r\n" } else { "" };
            return ExecOutput { code: Some(1), ..ok(&format!("HTTP/2.0 200 OK\r\n{quota}\r\n{body}")) };
        }
        if last {
            ok(&format!("HTTP/2.0 200 OK\r\nX-RateLimit-Remaining: 0\r\nRetry-After: 120\r\n\r\n{body}"))
        } else {
            ok(&body.to_string())
        }
    }
}

#[async_trait]
impl ForgeRunner for FakeForge {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        // Le contrôle de lecture a lieu avant tout lancement.
        assert!(
            allowed(&tools(), request).is_ok(),
            "commande non autorisée : {:?}",
            request.args
        );
        let mut w = self.0.lock().unwrap();
        w.calls.push(
            std::iter::once(request.program.clone())
                .chain(request.args.iter().cloned())
                .collect(),
        );
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        Ok(match (request.program.as_str(), args.as_slice()) {
            (
                "gh",
                ["api", "--method", "GET", "--hostname", "github.com", "--include", endpoint],
            ) => w.rest(endpoint),
            ("gh", ["api", "graphql", ..]) => {
                if w.swap_login {
                    w.account = "different".into();
                }
                if w.move_head {
                    w.head = other_head();
                }
                w.graphql(&args)
            }
            ("git", ["-C", _, "rev-parse", "--show-toplevel", "HEAD"]) => {
                ok(&format!("{FOLDER}\n{}\n", w.local_head))
            }
            ("git", ["-C", _, "config", ..]) => ok(""),
            ("git", ["-C", _, "rev-parse", "--git-common-dir"]) => ok(".git\n"),
            ("git", ["-C", _, .., "status", _, _, _, _]) => ok(&w.status),
            _ => fail("commande inconnue"),
        })
    }
}

fn block<T>(f: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

fn read(forge: &FakeForge, req: &DiscussionRequest) -> DiscussionReport {
    block(read_discussions(forge, &tools(), req, NOW))
}

fn statuses(report: &DiscussionReport) -> Vec<(String, ThreadStatus, bool)> {
    report
        .threads
        .items
        .iter()
        .map(|t| (t.id.clone(), t.status(), t.carried))
        .collect()
}

fn kinds(groups: &[Group<'_>]) -> Vec<(GroupKind, usize, bool)> {
    groups
        .iter()
        .map(|g| (g.kind, g.items.len(), g.folded))
        .collect()
}

/// SC-013 · Quatre types de retours, deux pages de fils : le compteur actif correspond aux
/// demandes ouvertes, le général est distinct, les autres restent consultables avec leur statut.
#[test]
fn sc013_quatre_retours_sur_deux_pages_compteur_actif() {
    let forge = world();
    let report = read(&forge, &request(2));
    assert!(report.complete(), "{:?}", report.gaps());
    assert_eq!(report.threads.pages, 2);
    assert_eq!(report.active_count(), Count::Exact(1));
    assert_eq!(
        statuses(&report),
        [
            ("PRRT_1".to_string(), ThreadStatus::Open, false),
            ("PRRT_2".to_string(), ThreadStatus::Resolved, false),
            ("PRRT_3".to_string(), ThreadStatus::Outdated, false),
        ]
    );
    // AC-13.1 : le fil ouvert d'abord, le général à part, les autres repliés mais présents.
    assert_eq!(
        kinds(&report.groups(Filter::Active)),
        [
            (GroupKind::Open, 1, false),
            (GroupKind::General, 1, false),
            (GroupKind::Verdicts, 1, true),
            (GroupKind::Outdated, 1, true),
            (GroupKind::Resolved, 1, true),
        ]
    );
    assert!(report.groups(Filter::All).iter().all(|g| !g.folded));
    assert!(report.verdicts.items[0].blocking());
    let open = &report.threads.items[0];
    assert_eq!(
        open.url,
        "https://github.com/acme/app/pull/12#discussion_r901"
    );
    assert_eq!(open.author.as_deref(), Some("relectrice"));
    assert_eq!(open.last_author.as_deref(), Some("kev"));
    assert_eq!(open.comments, 2);
    let current = open.current.as_ref().unwrap();
    assert_eq!(
        (current.side, current.line, current.commit.as_deref()),
        (DiffSide::Right, Some(10), Some(head().as_str()))
    );
    // Le fil ancien garde l'extrait et sa révision d'origine, sans ligne actuelle.
    let outdated = &report.threads.items[2];
    assert!(outdated.current.is_none());
    assert_eq!(outdated.original.as_ref().unwrap().line, Some(7));
    assert!(outdated.excerpt.contains("+c"));
    assert_eq!(
        report.merge.as_ref().unwrap().mergeable,
        Mergeability::Mergeable
    );
    let local = report.local.as_ref().unwrap();
    assert_eq!(
        (local.root.as_str(), local.head.as_str()),
        (FOLDER, head().as_str())
    );
    // Seules des lectures sont parties : GET REST ou la requête constante des fils.
    let calls = forge.0.lock().unwrap().calls.clone();
    for call in &calls {
        let text = call.join(" ");
        assert!(!text.to_lowercase().contains("mutation"), "{text}");
        if call[0] == "gh" {
            assert!(
                call[1..4] == ["api", "--method", "GET"] || call[1..3] == ["api", "graphql"],
                "{text}"
            );
        }
    }
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.get(2).map(String::as_str) == Some("graphql"))
            .count(),
        2
    );
}

/// T066 · AC-13.3 · La seconde page est indisponible, puis un autre compte résout le fil ouvert :
/// l'incomplet ne disparaît qu'après la lecture complète, le fil quitte alors la liste active.
#[test]
fn t066_seconde_page_indisponible_puis_fil_resolu_a_distance() {
    let forge = world();
    forge.0.lock().unwrap().down.insert(("threads", 2));
    let partial = read(&forge, &request(2));
    assert!(!partial.complete());
    assert_eq!(partial.threads.pages, 1);
    assert!(matches!(partial.threads.gap, Some(Gap::Unavailable(_))));
    assert_eq!(partial.active_count(), Count::AtLeast(1));
    // Les autres sources restent complètes : l'absence réelle se distingue de l'incomplet.
    assert!(partial.general.gap.is_none() && partial.verdicts.gap.is_none());

    {
        let mut w = forge.0.lock().unwrap();
        w.down.clear();
        w.threads[0] = thread(1, "src/a.rs", Some(10), "RIGHT", true, false, &head());
        // Le fichier a été renommé : le fil ancien vise un chemin qui n'existe plus.
        w.threads[2] = thread(3, "src/old_name.rs", None, "RIGHT", false, true, &old());
    }
    let mut full = read(&forge, &request(2));
    full.carry_from(&partial);
    assert!(full.complete());
    assert_eq!(full.active_count(), Count::Exact(0));
    assert!(full.threads.items.iter().all(|t| !t.carried));
    assert_eq!(full.threads.items[0].status(), ThreadStatus::Resolved);
    assert_eq!(
        full.threads.items[0].resolved_by.as_deref(),
        Some("relectrice")
    );
    assert!(!full
        .groups(Filter::Active)
        .iter()
        .any(|g| g.kind == GroupKind::Open));

    // Une lecture partielle après une lecture complète garde les fils non relus, marqués comme
    // non confirmés, sans les compter.
    forge.0.lock().unwrap().down.insert(("threads", 1));
    let mut again = read(&forge, &request(2));
    again.carry_from(&full);
    assert_eq!(again.threads.pages, 0);
    assert_eq!(again.active_count(), Count::AtLeast(0));
    assert_eq!(
        statuses(&again)
            .iter()
            .filter(|(_, _, carried)| *carried)
            .count(),
        3
    );
    // Jamais d'un autre compte ou d'une autre tête.
    let other = DiscussionKey::new(key().pr, "synth-user", &other_head()).unwrap();
    let mut elsewhere = DiscussionReport::unread(other, NOW);
    elsewhere.threads.gap = Some(Gap::Unavailable("x".into()));
    elsewhere.carry_from(&full);
    assert!(elsewhere.threads.items.is_empty());
}

/// T066 · La forge ignore encore la fusionnabilité, puis signale un conflit sans en donner les
/// fichiers : seul le conflit connu est rapporté.
#[test]
fn t066_fusionnabilite_inconnue_puis_conflit_connu() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.mergeable = Value::Null;
        w.merge_state = "unknown";
    }
    let report = read(&forge, &request(50));
    let merge = report.merge.as_ref().unwrap();
    assert_eq!(merge.mergeable, Mergeability::Unknown);
    assert_eq!(merge.base_ref, "main");
    // La lecture est complète : « inconnu » est une réponse de la forge, pas un échec.
    assert!(report.complete());
    {
        let mut w = forge.0.lock().unwrap();
        w.mergeable = json!(false);
        w.merge_state = "dirty";
    }
    let report = read(&forge, &request(50));
    let merge = report.merge.as_ref().unwrap();
    assert_eq!(
        (merge.mergeable, merge.detail.as_deref()),
        (Mergeability::Conflicting, Some("dirty"))
    );
    // Un état hors liste n'est pas recopié.
    forge.0.lock().unwrap().merge_state = "<script>";
    let report = read(&forge, &request(50));
    assert_eq!(report.merge.as_ref().unwrap().detail, None);
}

/// Seules les lectures prévues passent le contrôle : aucune mutation, aucune requête GraphQL
/// libre, aucun autre hôte, aucune lecture de fichier par `-F @`.
#[test]
fn refus_des_ecritures_et_des_requetes_libres() {
    let t = tools();
    let gh = |args: &[&str]| {
        ExecRequest::new("gh", "/tmp").args(args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    };
    let git = |args: &[&str]| {
        ExecRequest::new("git", "/tmp").args(args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    };
    let q = format!("query={THREADS_QUERY}");
    let base = [
        "api",
        "graphql",
        "--hostname",
        "github.com",
        "-f",
        q.as_str(),
        "-f",
        "owner=acme",
        "-f",
        "name=app",
        "-F",
        "number=12",
        "-F",
        "first=50",
    ];
    assert!(allowed(&t, &gh(&base)).is_ok());
    let mut paged = base.to_vec();
    paged.extend(["-f", "cursor=Y3Vyc29yOnYyOpK0"]);
    assert!(allowed(&t, &gh(&paged)).is_ok());
    for endpoint in [
        "user",
        "repos/acme/app/pulls/12",
        "repos/acme/app/issues/12/comments?per_page=50&page=1",
        "repos/acme/app/pulls/12/reviews?per_page=50&page=10",
    ] {
        assert!(
            allowed(
                &t,
                &gh(&[
                    "api",
                    "--method",
                    "GET",
                    "--hostname",
                    "github.com",
                    endpoint
                ])
            )
            .is_ok(),
            "{endpoint}"
        );
    }
    assert!(allowed(
        &t,
        &git(&["-C", FOLDER, "rev-parse", "--show-toplevel", "HEAD"])
    )
    .is_ok());
    assert!(allowed(
        &t,
        &git(&[
            "-C",
            FOLDER,
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=no",
            "--ignore-submodules=dirty"
        ])
    )
    .is_ok());
    // Les réglages qui neutralisent, et aucun autre.
    for (setting, accepted) in [("filter.x.clean=", true), ("core.fsmonitor=false", true), ("core.sshCommand=x", false)] {
        let status = ["status", "--porcelain=v1", "-z", "--untracked-files=no", "--ignore-submodules=dirty"];
        let request = git(&[&["-C", FOLDER, "-c", setting][..], &status].concat());
        assert_eq!(allowed(&t, &request).is_ok(), accepted, "{setting}");
    }

    let mutation = "query=mutation{resolveReviewThread(input:{threadId:\"x\"}){thread{id}}}";
    let refused: Vec<ExecRequest> = vec![
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            mutation,
            "-f",
            "owner=acme",
            "-f",
            "name=app",
            "-F",
            "number=12",
            "-F",
            "first=50",
        ]),
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            "query={viewer{login}}",
            "-f",
            "owner=acme",
            "-f",
            "name=app",
            "-F",
            "number=12",
            "-F",
            "first=50",
        ]),
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            q.as_str(),
            "-F",
            "owner=@/etc/passwd",
            "-f",
            "name=app",
            "-F",
            "number=12",
            "-F",
            "first=50",
        ]),
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            q.as_str(),
            "-f",
            "owner=acme",
            "-f",
            "name=app",
            "-F",
            "number=@n",
            "-F",
            "first=50",
        ]),
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            q.as_str(),
            "-f",
            "owner=acme",
            "-f",
            "name=app",
            "-F",
            "number=12",
            "-F",
            "first=500",
        ]),
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            q.as_str(),
            "-f",
            "owner=acme",
            "-f",
            "name=app",
            "-F",
            "number=12",
            "-F",
            "first=50",
            "-f",
            "cursor=a b",
        ]),
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            q.as_str(),
            "-f",
            "owner=acme",
            "-f",
            "name=app",
            "-F",
            "number=12",
            "-F",
            "first=50",
            "--method",
            "PATCH",
        ]),
        gh(&[
            "api",
            "graphql",
            "--hostname",
            "evil.example",
            "-f",
            q.as_str(),
            "-f",
            "owner=acme",
            "-f",
            "name=app",
            "-F",
            "number=12",
            "-F",
            "first=50",
        ]),
        gh(&[
            "api",
            "--method",
            "POST",
            "--hostname",
            "github.com",
            "repos/acme/app/issues/12/comments",
        ]),
        gh(&[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "repos/acme/app/pulls/12/merge",
        ]),
        gh(&[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "repos/acme/app/issues/12/comments?per_page=50&page=1&x=1",
        ]),
        gh(&[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "repos/acme/app/pulls/12/reviews?per_page=500&page=1",
        ]),
        gh(&[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "https://evil.example/x",
        ]),
        gh(&[
            "api",
            "--method",
            "GET",
            "--hostname",
            "evil.example",
            "user",
        ]),
        gh(&["pr", "review", "12", "--approve"]),
        git(&["-C", FOLDER, "push"]),
        git(&["-C", FOLDER, "status"]),
        git(&[
            "-C",
            "--upload-pack=x",
            "rev-parse",
            "--show-toplevel",
            "HEAD",
        ]),
        ExecRequest::new("sh", "/tmp").args(vec!["-c".to_string(), "gh api user".to_string()]),
    ];
    for request in &refused {
        assert!(allowed(&t, request).is_err(), "{:?}", request.args);
    }
    // La requête constante ne contient aucune mutation et ses accolades s'équilibrent.
    assert!(!THREADS_QUERY.contains("mutation") && THREADS_QUERY.starts_with("query("));
    let depth = THREADS_QUERY.chars().try_fold(0i32, |d, c| {
        let d = d + i32::from(c == '{') - i32::from(c == '}');
        (d >= 0).then_some(d)
    });
    assert_eq!(depth, Some(0));
}

/// Quota atteint : la lecture s'arrête, rien d'autre ne part vers GitHub, une attente est datée.
#[test]
fn quota_atteint_arret_et_attente() {
    let forge = world();
    forge.0.lock().unwrap().throttled.insert(("reviews", 1));
    let report = read(&forge, &request(2));
    assert!(matches!(report.verdicts.gap, Some(Gap::Throttled(_))));
    assert!(matches!(report.threads.gap, Some(Gap::Throttled(_))));
    assert_eq!(report.retry_after_ms, Some(NOW + QUOTA_WAIT_MS));
    assert!(!report.may_read(NOW + 1_000) && report.may_read(NOW + QUOTA_WAIT_MS));
    let calls = forge.0.lock().unwrap().calls.clone();
    let gh: Vec<_> = calls.iter().filter(|c| c[0] == "gh").collect();
    assert_eq!(gh.len(), 4, "{gh:?}");
    assert!(gh.iter().all(|c| c[2] == "--method"), "{gh:?}");
    assert!(!calls
        .iter()
        .any(|c| c.get(2).map(String::as_str) == Some("graphql")));
}

/// Un autre compte GitHub entre la liaison et la lecture : aucune donnée n'est gardée.
#[test]
fn compte_change_aucune_donnee() {
    let forge = world();
    forge.0.lock().unwrap().account = "autre-compte".into();
    let report = read(&forge, &request(2));
    assert!(
        report.general.items.is_empty()
            && report.verdicts.items.is_empty()
            && report.threads.items.is_empty()
    );
    assert!(matches!(report.threads.gap, Some(Gap::AccountChanged(_))));
    assert!(matches!(report.merge, Err(Gap::AccountChanged(_))));
    assert!(!report.complete());
    assert_eq!(
        forge
            .0
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| c[0] == "gh")
            .count(),
        1
    );
}

/// La tête a changé depuis la liaison : la lecture le dit et n'est pas définitive.
#[test]
fn tete_deplacee_depuis_la_liaison() {
    let forge = world();
    forge.0.lock().unwrap().head = other_head();
    let report = read(&forge, &request(2));
    assert_eq!(report.head_moved.as_deref(), Some(other_head().as_str()));
    assert!(!report.complete());
}

/// Textes, auteurs, adresses et extraits venant de la forge sont nettoyés et bornés.
#[test]
fn encodage_et_bornes_des_textes() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        let long = format!("Début\u{202e}caché\u{0007} {}", "é".repeat(MAX_BODY * 2));
        let mut g = general(1, &long);
        g["user"]["login"] = json!("pas un login!");
        g["html_url"] = json!("https://evil.example/phish");
        w.general = vec![g];
        let mut t = thread(
            1,
            "src/a\u{200b}.rs",
            Some(10),
            "RIGHT",
            false,
            false,
            &head(),
        );
        t["comments"]["nodes"][0]["url"] =
            json!("https://github.com/acme/app/pull/13#discussion_r1");
        t["comments"]["nodes"][0]["diffHunk"] = json!((0..40)
            .map(|i| format!("+ligne {i}"))
            .collect::<Vec<_>>()
            .join("\n"));
        w.threads = vec![t];
    }
    let report = read(&forge, &request(50));
    let g = &report.general.items[0];
    assert!(!g.body.contains('\u{202e}') && !g.body.contains('\u{0007}'));
    assert!(g.body.chars().count() <= MAX_BODY + 1);
    assert!(g.body.ends_with('…'));
    assert_eq!(g.author, None);
    assert_eq!(g.url, "https://github.com/acme/app/pull/12");
    let t = &report.threads.items[0];
    assert_eq!(t.url, "https://github.com/acme/app/pull/12");
    assert_eq!(t.path, "src/a.rs");
    assert!(
        t.path_changed,
        "un chemin nettoyé ne doit pas servir de cible"
    );
    assert_eq!(t.excerpt.lines().count(), MAX_EXCERPT_LINES);
    assert!(t.excerpt.ends_with("+ligne 39"));
}

/// Une réponse incohérente rend la source incomplète, pas vide.
#[test]
fn reponse_incoherente_incomplete() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.graphql_error = true;
        w.general.push(json!({"body": "sans identifiant"}));
    }
    let report = read(&forge, &request(50));
    assert!(matches!(report.threads.gap, Some(Gap::Unavailable(_))));
    assert!(matches!(report.general.gap, Some(Gap::Unavailable(_))));
    assert_eq!(report.general.items.len(), 1);
    assert_eq!(report.active_count(), Count::AtLeast(0));
}

/// Au-delà du nombre de pages permis, la lecture est tronquée et le dit.
#[test]
fn troncature_au_dela_des_pages_permises() {
    let forge = world();
    forge.0.lock().unwrap().general = (1..=u64::from(MAX_PAGES) + 1)
        .map(|n| general(n, "x"))
        .collect();
    let report = read(&forge, &request(1));
    assert_eq!(report.general.pages, MAX_PAGES);
    assert_eq!(report.general.gap, Some(Gap::Truncated(MAX_PAGES)));
    assert_eq!(report.general.items.len(), MAX_PAGES as usize);
}

/// Un verdict remplacé, un verdict sur une ancienne révision et un commentaire de revue ne
/// bloquent pas de la même façon ; les revues en attente et les conteneurs vides sont ignorés.
#[test]
fn verdicts_remplaces_et_anciens() {
    let forge = world();
    forge.0.lock().unwrap().reviews = vec![
        review(
            1,
            "relectrice",
            "CHANGES_REQUESTED",
            &old(),
            "2026-12-01T09:00:00Z",
            "À reprendre",
        ),
        review(
            2,
            "relectrice",
            "APPROVED",
            &head(),
            "2026-12-02T09:00:00Z",
            "",
        ),
        review(3, "bob", "APPROVED", &old(), "2026-12-01T10:00:00Z", ""),
        review(4, "carol", "COMMENTED", &head(), "2026-12-01T11:00:00Z", ""),
        review(
            5,
            "dave",
            "PENDING",
            &head(),
            "2026-12-01T12:00:00Z",
            "brouillon",
        ),
        review(
            6,
            "erin",
            "CHANGES_REQUESTED",
            &head(),
            "2026-12-01T13:00:00Z",
            "Non",
        ),
        review(
            7,
            "erin",
            "COMMENTED",
            &head(),
            "2026-12-02T13:00:00Z",
            "Précision",
        ),
    ];
    let report = read(&forge, &request(50));
    let by_id = |id: u64| report.verdicts.items.iter().find(|v| v.id == id);
    assert!(by_id(4).is_none() && by_id(5).is_none());
    let first = by_id(1).unwrap();
    assert!(first.superseded && !first.on_head && !first.blocking());
    let approved = by_id(2).unwrap();
    assert!(!approved.superseded && approved.on_head);
    assert!(!by_id(3).unwrap().on_head);
    // Un commentaire de revue ne remplace pas une demande de changements.
    assert!(by_id(6).unwrap().blocking());
    assert!(!by_id(7).unwrap().superseded);
    assert_eq!(report.blocking_verdicts(), 1);
}

/// La version locale : racine, tête et fichiers modifiés (renommage compris).
#[test]
fn version_locale_et_fichiers_modifies() {
    let forge = world();
    forge.0.lock().unwrap().status =
        "M  src/a.rs\0R  src/new.rs\0src/old.rs\0 M src\\win.rs\0".into();
    let report = read(&forge, &request(50));
    let local = report.local.as_ref().unwrap();
    assert_eq!(local.folder, FOLDER);
    assert!(local.root_matches());
    for path in ["src/a.rs", "src/new.rs", "src/old.rs", "src/win.rs"] {
        assert!(local.changed(path), "{path}");
    }
    assert!(!local.changed("src/b.rs"));
    let none = DiscussionRequest::new(key(), None);
    assert!(read(&forge, &none).local.is_err());
    // Relue seule avant un saut : aucune lecture GitHub.
    let before = forge.0.lock().unwrap().calls.len();
    let again = block(read_local_version(&forge, &tools(), FOLDER)).unwrap();
    assert_eq!(&again, local);
    let calls = forge.0.lock().unwrap().calls[before..].to_vec();
    assert!(
        // La racine, les réglages et leur dossier, l'état.
        calls.len() == 4 && calls.iter().all(|c| c[0] == "git"),
        "{calls:?}"
    );
    assert!(block(read_local_version(&forge, &tools(), "  ")).is_err());
}

/// L'identité vient d'une PR liée et fraîche, avec son compte et sa tête complète.
#[test]
fn identite_depuis_un_lien_frais() {
    let snapshot = PrSnapshot {
        pr: PrRef::github("acme", "app", 12).unwrap(),
        title: "Remise".into(),
        url: "https://github.com/acme/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/task-a".into(),
        head_sha: head(),
        observed_at_ms: NOW,
        account: "synth-user".into(),
    };
    let link = |fresh: bool, snapshot: Option<PrSnapshot>| ActiveLink {
        pr: PrRef::github("acme", "app", 12).unwrap(),
        origin: LinkOrigin::Published,
        saved: false,
        snapshot,
        fresh,
    };
    assert_eq!(
        DiscussionKey::of(&link(true, Some(snapshot.clone()))),
        Some(key())
    );
    assert_eq!(
        DiscussionKey::of(&link(false, Some(snapshot.clone()))),
        None
    );
    assert_eq!(DiscussionKey::of(&link(true, None)), None);
    let short = PrSnapshot {
        head_sha: "1212aaa".into(),
        ..snapshot.clone()
    };
    assert_eq!(DiscussionKey::of(&link(true, Some(short))), None);
    let other = PrSnapshot {
        pr: PrRef::github("kev", "app", 12).unwrap(),
        ..snapshot
    };
    assert_eq!(DiscussionKey::of(&link(true, Some(other))), None);
    assert_eq!(key().short_sha(), "1212aaa");
    assert!(DiscussionKey::new(key().pr, "a b", &head()).is_none());
}

/// La fixture de la démo passe le même contrôle de lecture et ne lance aucun programme réel.
#[cfg(feature = "automation")]
#[test]
fn fixture_de_demo_sans_commande_reelle() {
    let tools = ForgeTools {
        gh: "inser-test:gh".into(),
        git: "inser-test:git".into(),
        glab: Default::default(),
    };
    let request = DiscussionRequest::new(key(), Some(FOLDER.into()));
    let report = block(read_discussions(
        &LocalDiscussionForge,
        &tools,
        &request,
        NOW,
    ));
    assert_eq!(report.general.items.len(), 1);
    assert_eq!(report.blocking_verdicts(), 1);
    assert_eq!(
        report.merge.as_ref().unwrap().mergeable,
        Mergeability::Unknown
    );
    assert!(report.head_moved.is_none());
    assert!(report.local.as_ref().is_ok_and(LocalVersion::root_matches));
    if std::env::var_os("INSER_MOCK_DISCUSSIONS").is_none() {
        assert_eq!(report.threads.pages, 2);
        assert!(report.complete(), "{:?}", report.gaps());
        assert_eq!(report.active_count(), Count::Exact(1));
    }
}

#[test]
fn une_page_repetee_ne_peut_pas_valider_le_compteur() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.threads[2] = w.threads[0].clone();
        let same = w.general[0].clone();
        w.general.push(same);
    }
    let report = read(&forge, &request(2));
    assert!(!report.complete());
    assert_eq!(report.active_count(), Count::AtLeast(1));
    assert!(report.general.gap.is_some());
}

#[test]
fn un_compte_remplace_pendant_les_pages_ne_reutilise_pas_le_cache() {
    let forge = world();
    let previous = read(&forge, &request(2));
    forge.0.lock().unwrap().swap_login = true;
    let mut report = read(&forge, &request(2));
    report.carry_from(&previous);
    assert!(matches!(report.threads.gap, Some(Gap::AccountChanged(_))));
    assert!(
        report.threads.items.is_empty()
            && report.general.items.is_empty()
            && report.verdicts.items.is_empty()
    );
}

#[test]
fn la_tete_et_les_autres_sources_conditionnent_le_compteur_definitif() {
    for changed in [true, false] {
        let forge = world();
        {
            let mut w = forge.0.lock().unwrap();
            w.move_head = changed;
            if !changed {
                w.down.insert(("reviews", 1));
            }
        }
        let report = read(&forge, &request(2));
        assert!(!report.complete());
        if changed {
            assert_eq!(report.head_moved, Some(other_head()));
        }
        assert!(matches!(report.active_count(), Count::AtLeast(_)));
    }
}

#[test]
fn une_ancre_sans_commentaire_est_incomplete() {
    let forge = world();
    forge.0.lock().unwrap().threads[0]["comments"]["nodes"] = json!([]);
    let report = read(&forge, &request(2));
    assert!(!report.complete());
    assert!(report.threads.gap.is_some());
}

#[test]
fn un_identifiant_de_commentaire_64_bits_reste_exact() {
    let forge = world();
    forge.0.lock().unwrap().threads[0]["comments"]["nodes"][0]["fullDatabaseId"] =
        json!("9007199254740993");
    let report = read(&forge, &request(2));
    assert_eq!(report.threads.items[0].comment_id, Some(9007199254740993));
    assert!(THREADS_QUERY.contains("fullDatabaseId"));
}

/// Un dépôt éphémère sans commit, rien n'est lu en dehors du dossier de ce test.
#[tokio::test]
async fn git_reel_refuse_un_texte_de_meme_longueur_et_une_ligne_absente() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .env("HOME", dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", dir.path().join("no-config"))
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--quiet"]);
    let path = "a[1] b.md";
    let content = "texte\nA\n";
    std::fs::write(dir.path().join(path), content).unwrap();
    git(&["--literal-pathspecs", "add", "--", path]);
    let root = dir
        .path()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let v = LocalVersion {
        head: git(&["write-tree"]),
        folder: root.clone(),
        root,
        changed_paths: vec![],
        truncated: false,
    };
    let tools = tools();
    let check = |p: &'static str, t: &'static str, n: u32| {
        matches_review_text(&LocalDiscussionForge, &tools, &v, p, t, Some(n))
    };
    assert!(check(path, content, 2).await);
    assert!(!check(path, "texte\nB\n", 2).await);
    assert!(!check(path, content, 3).await);
    assert!(!check("absent", content, 2).await);
    assert!(!check("../ailleurs", content, 2).await);
}

#[test]
fn un_statut_git_tronque_ne_doit_pas_suggérer_un_fichier_propre() {
    for s in ["M  a.rs", "R  b.rs\0", "ab\0", "   \0"] {
        assert!(parse_status(s).1);
    }
}

// ---------- T354 · réponses GitHub réelles enregistrées ----------
//
// Relevé le 17/12/2026 sur le dépôt d'essai public de la recette US75 (PR 1, 56 fils), par
// `gh api graphql` avec `THREADS_QUERY`, `first=50`, en lecture seule. Gardé tel quel : l'ordre
// des fils, leur ligne d'origine, leur état (5 résolus, 1 ancien), l'heure de chaque commentaire,
// la forme de chaque nœud et de `pageInfo`. Expurgé : logins, identifiants de nœud et de
// commentaire, curseurs, URL et nom du dépôt (devenu acme/app#12), extrait de diff raccourci.
// Le relevé montre aussi qu'un curseur non reconnu ne provoque aucune erreur : GitHub renvoie la
// première page, octet pour octet.

/// Tête réelle de la PR 1 et révision de la ligne 119 avant son correctif.
const REAL_HEAD: &str = "e5e1530909c8da59139b82639e2fbf66697248aa";
const REAL_OLD: &str = "dd4d13f1a64008310bf19dd203d66d56a059cfd1";
/// Curseur de fin de la première page (forme réelle `cursor:v2:…` en base64, contenu remplacé).
const REAL_END_1: &str = "Y3Vyc29yOnYyOmVzc2FpLTUw";
const REAL_END_2: &str = "Y3Vyc29yOnYyOmVzc2FpLTU2";
/// Minute et seconde (17 h) du premier commentaire de chaque fil, dans l'ordre renvoyé.
const REAL_TIMES: &str = "20:11 20:13 20:16 20:18 20:20 20:22 20:24 20:26 20:29 20:31 20:33 20:35 20:37 20:39 20:42 20:44 20:46 20:48 20:50 20:53 20:55 20:57 20:59 21:02 21:04 21:06 21:08 21:11 21:13 21:15 21:18 21:20 21:22 21:24 21:26 21:28 21:31 21:33 21:35 21:37 21:39 21:42 21:44 21:46 21:49 21:51 21:53 21:56 21:58 22:00 22:02 22:05 22:07 22:09 22:11 22:13";
/// Sortie réelle de `gh` quand api.github.com ne répond pas.
const GH_OFFLINE: &str =
    "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com\n";

/// Un fil tel que relevé : lignes 2 à 10 résolues, 12 à 110 ouvertes, 119 ancienne.
fn real_thread(i: usize, time: &str) -> Value {
    let outdated = i == 55;
    let line = if outdated { 119 } else { 2 + 2 * i as u32 };
    let resolved = line <= 10;
    let at = format!("2026-12-17T17:{time}Z");
    let id = 4_966_182_000u64 + i as u64;
    json!({
        "id": format!("PRRT_essai_{i:02}"),
        "isResolved": resolved,
        "isOutdated": outdated,
        "path": "donnees/lignes.txt",
        "line": if outdated { Value::Null } else { json!(line) },
        "startLine": if outdated { Value::Null } else { json!(line) },
        "originalLine": line,
        "originalStartLine": null,
        "diffSide": "RIGHT",
        "startDiffSide": null,
        "subjectType": "LINE",
        "resolvedBy": if resolved { json!({"login": "relectrice"}) } else { Value::Null },
        "comments": {"totalCount": 1, "nodes": [{
            "fullDatabaseId": id.to_string(),
            "url": format!("https://github.com/acme/app/pull/12#discussion_r{id}"),
            "body": format!("Remarque d'essai sur la ligne {line}."),
            "createdAt": at,
            "author": {"login": "relectrice"},
            "commit": {"oid": if outdated { REAL_OLD } else { REAL_HEAD }},
            "originalCommit": {"oid": REAL_OLD},
            "diffHunk": "@@ -1,120 +1,120 @@\n-ligne 001 : valeur initiale\n-ligne 002 : valeur initiale"
        }]},
        "latest": {"nodes": [{"createdAt": at, "updatedAt": at, "author": {"login": "relectrice"}}]}
    })
}

fn real_page(nodes: &[Value], end: &str, next: bool) -> String {
    json!({"data": {"viewer": {"login": "synth-user"}, "repository": {"nameWithOwner": "acme/app",
        "pullRequest": {"number": 12, "headRefOid": REAL_HEAD, "reviewThreads": {
            "pageInfo": {"hasNextPage": next, "endCursor": end},
            "nodes": nodes
        }}}}})
    .to_string()
}

#[derive(Clone, Copy, PartialEq)]
enum SecondPage {
    Served,
    Offline,
    /// Le curseur n'est pas reconnu : GitHub renvoie la première page (relevé réel).
    FirstAgain,
}

/// Rejoue le relevé : la PR, le commentaire général et les deux pages de fils.
#[derive(Clone)]
struct Recorded(Arc<Mutex<(SecondPage, Vec<Vec<String>>)>>);

impl Recorded {
    fn new(second: SecondPage) -> Self {
        Self(Arc::new(Mutex::new((second, Vec::new()))))
    }
    fn set(&self, second: SecondPage) {
        self.0.lock().unwrap().0 = second;
    }
    fn calls(&self) -> Vec<Vec<String>> {
        self.0.lock().unwrap().1.clone()
    }
}

#[async_trait]
impl ForgeRunner for Recorded {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        assert!(allowed(&tools(), request).is_ok(), "commande non autorisée : {:?}", request.args);
        let mut state = self.0.lock().unwrap();
        state.1.push(request.args.clone());
        let threads: Vec<Value> =
            REAL_TIMES.split(' ').enumerate().map(|(i, t)| real_thread(i, t)).collect();
        let first = || ok(&real_page(&threads[..50], REAL_END_1, true));
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        Ok(match (request.program.as_str(), args.as_slice()) {
            ("gh", ["api", "--method", "GET", "--hostname", "github.com", "--include", endpoint]) => {
                match endpoint.split('?').next().unwrap_or_default() {
                    "user" => ok(&json!({"login": "synth-user"}).to_string()),
                    "repos/acme/app/pulls/12" => ok(&json!({
                        "number": 12,
                        "html_url": "https://github.com/acme/app/pull/12",
                        "mergeable": true,
                        "mergeable_state": "blocked",
                        "base": {"ref": "main", "repo": {"name": "app", "owner": {"login": "acme"}}},
                        "head": {"sha": REAL_HEAD}
                    })
                    .to_string()),
                    // Le commentaire général relevé, seul sur sa page.
                    "repos/acme/app/issues/12/comments" => ok(&json!([{
                        "id": 1,
                        "user": {"login": "lecteur"},
                        "body": "Commentaire général d'essai sur la PR.",
                        "created_at": "2026-12-17T17:23:00Z",
                        "updated_at": "2026-12-17T17:23:00Z",
                        "html_url": "https://github.com/acme/app/pull/12#issuecomment-1"
                    }])
                    .to_string()),
                    "repos/acme/app/pulls/12/reviews" => ok("[]"),
                    _ => fail("gh: Not Found (HTTP 404)"),
                }
            }
            ("gh", ["api", "graphql", ..]) => {
                let cursor = args.iter().find_map(|a| a.strip_prefix("cursor="));
                match (cursor, state.0) {
                    (None, _) => first(),
                    (Some(REAL_END_1), SecondPage::Served) => {
                        ok(&real_page(&threads[50..], REAL_END_2, false))
                    }
                    (Some(REAL_END_1), SecondPage::Offline) => fail(GH_OFFLINE),
                    (Some(_), _) => first(),
                }
            }
            ("git", ["-C", _, "rev-parse", "--show-toplevel", "HEAD"]) => {
                ok(&format!("{FOLDER}\n{REAL_HEAD}\n"))
            }
            ("git", ["-C", _, "status", ..]) => ok(""),
            _ => fail("commande inconnue"),
        })
    }
}

fn real_request() -> DiscussionRequest {
    let key = DiscussionKey::new(PrRef::github("acme", "app", 12).unwrap(), "synth-user", REAL_HEAD)
        .unwrap();
    DiscussionRequest {
        page_size: 50,
        ..DiscussionRequest::new(key, Some(FOLDER.into()))
    }
}

/// T354 · AC-75.3 : la seconde page réelle coupée laisse « au moins 45 » (les 50 fils de la
/// page 1 moins 5 résolus), puis la relecture complète donne exactement 50 (56 − 5 − 1 ancien),
/// les chiffres vus à l'écran sur GitHub réel au lot 03.
#[test]
fn t354_pages_reelles_seconde_page_coupee_puis_lecture_complete() {
    let forge = Recorded::new(SecondPage::Offline);
    let partial = block(read_discussions(&forge, &tools(), &real_request(), NOW));
    assert!(!partial.complete());
    assert_eq!(partial.threads.pages, 1);
    assert_eq!(partial.threads.items.len(), 50);
    assert!(
        matches!(&partial.threads.gap, Some(Gap::Unavailable(reason)) if reason.contains("api.github.com") && !reason.contains("githubstatus")),
        "{:?}",
        partial.threads.gap
    );
    assert_eq!(partial.active_count(), Count::AtLeast(45));
    assert!(partial.general.gap.is_none() && partial.general.items.len() == 1);
    // Le curseur réel de la page 1 a bien été demandé, une seule fois.
    let graphql: Vec<_> = forge.calls().into_iter().filter(|a| a.get(1).map(String::as_str) == Some("graphql")).collect();
    assert_eq!(graphql.len(), 2);
    assert!(graphql[1].iter().any(|a| a == &format!("cursor={REAL_END_1}")));

    forge.set(SecondPage::Served);
    let mut full = block(read_discussions(&forge, &tools(), &real_request(), NOW + 60_000));
    full.carry_from(&partial);
    assert!(full.complete());
    assert_eq!(full.threads.pages, 2);
    assert_eq!(full.threads.items.len(), 56);
    assert_eq!(full.active_count(), Count::Exact(50));
    let count = |status: ThreadStatus| full.threads.items.iter().filter(|t| t.status() == status).count();
    assert_eq!((count(ThreadStatus::Resolved), count(ThreadStatus::Outdated)), (5, 1));
    assert!(full.threads.items.iter().all(|t| !t.carried));
}

/// T354 · Relevé réel : un curseur que GitHub ne reconnaît pas renvoie la première page sans
/// erreur. La lecture ne doit jamais en tirer un décompte définitif.
#[test]
fn t354_curseur_non_reconnu_renvoie_la_premiere_page_jamais_un_compte_definitif() {
    let forge = Recorded::new(SecondPage::FirstAgain);
    let report = block(read_discussions(&forge, &tools(), &real_request(), NOW));
    assert!(!report.complete());
    assert!(report.threads.gap.is_some(), "{:?}", report.threads.gap);
    assert!(matches!(report.active_count(), Count::AtLeast(_)), "{:?}", report.active_count());
    let ids: HashSet<_> = report.threads.items.iter().map(|t| t.id.clone()).collect();
    assert_eq!(ids.len(), report.threads.items.len(), "aucun fil compté deux fois");
}

#[test]
fn crv_a01_compte_final_illisible_apres_deplacement_ne_reutilise_ni_sha_ni_textes() {
    let forge = world();
    let previous = read(&world(), &request(2));
    {
        let mut w = forge.0.lock().unwrap();
        w.move_head = true;
        w.down.insert(("user", 2));
    }
    let mut report = read(&forge, &request(2));
    assert!(report.merge.is_err());
    assert_eq!(report.head_moved, None);
    assert!(report.head_moved_unverified);
    report.carry_from(&previous);
    assert!(report.threads.items.is_empty() && report.general.items.is_empty() && report.verdicts.items.is_empty());
}

#[test]
fn crs_a01_tete_graphql_sur_chaque_page_meme_si_la_suite_echoue() {
    for page in [1, 2] {
        for coupe in [false, true] {
            let forge = world();
            {
                let mut w = forge.0.lock().unwrap();
                w.moved_page = Some(page);
                if coupe { w.down.insert(("user", 2)); }
            }
            let r = read(&forge, &request(2));
            assert!(!r.threads.complete());
            if coupe {
                assert!(r.head_moved_unverified && r.head_moved.is_none());
                assert!(r.threads.items.is_empty());
            } else {
                assert_eq!(r.merge.unwrap().head_sha, head());
                assert_eq!(r.head_moved, Some(other_head()));
            }
        }
    }
}

#[test]
fn crs_a02_quota_avant_confirmation_du_compte() {
    for changed in [false, true] {
        let forge = world();
        {
            let mut w = forge.0.lock().unwrap();
            if changed { w.head = other_head(); }
            w.throttled.insert(("reviews", 1));
        }
        let r = read(&forge, &request(2));
        assert_eq!(r.retry_after_ms, Some(NOW + QUOTA_WAIT_MS));
        assert_eq!(r.head_moved_unverified, changed);
        assert!(r.merge.is_err() && r.general.items.is_empty() && r.head_moved.is_none());
        assert_eq!(forge.0.lock().unwrap().calls.iter().filter(|c| c[0] == "gh").count(), 4);
    }
}

#[test]
fn crs_a03_identite_au_dernier_credit() {
    for changed in [true, false] {
        for last in [true, false] {
            let forge = world();
            {
                let mut w = forge.0.lock().unwrap();
                w.throttled.insert(("user", if last { 2 } else { 1 }));
                if last { w.swap_login = changed; }
                else if changed { w.account = "different".into(); }
            }
            let r = read(&forge, &request(100));
            assert_eq!(r.account_change().is_some(), changed);
            assert_eq!(r.retry_after_ms, Some(NOW + 120_000));
            assert!(r.merge.is_err() && r.general.items.is_empty() && r.threads.items.is_empty() && r.verdicts.items.is_empty());
            assert_eq!(forge.0.lock().unwrap().calls.len(), if last { 7 } else { 1 });
        }
    }
}

#[test]
fn crs_a04_refus_rest_avant_changement_de_lecteur() {
    for page in [Some(1), Some(2), None] {
        let forge = world();
        {
            let mut w = forge.0.lock().unwrap();
            w.forbidden = true;
            w.other_reader = page;
        }
        let r = read(&forge, &request(2));
        assert_eq!(r.account_change().is_some(), page.is_some());
        assert_eq!(r.retry_after_ms, None);
        assert!(r.merge.is_err() && r.general.items.is_empty() && r.threads.items.is_empty() && r.verdicts.items.is_empty());
        assert_eq!(forge.0.lock().unwrap().calls.len(), 4 + page.unwrap_or(2) as usize);
    }
}

#[test]
fn crs_a04_lecteur_connu_malgre_la_tete_manquante_au_dernier_credit() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.forbidden = true;
        w.other_reader = Some(2);
        w.last_credit = true;
    }
    let r = read(&forge, &request(2));
    assert_eq!(r.retry_after_ms, Some(NOW + 120_000));
    assert_eq!(forge.0.lock().unwrap().calls.len(), 6);
    assert!(r.account_change().is_some());
    assert!(r.merge.is_err() && r.general.items.is_empty() && r.threads.items.is_empty() && r.verdicts.items.is_empty());
}

#[test]
fn crs_a05_page_partielle_apres_refus() {
    for (autre, quota) in [(true, false), (true, true), (false, false)] {
        let forge = world();
        {
            let mut w = forge.0.lock().unwrap();
            w.forbidden = true;
            w.partial = true;
            w.other_reader = autre.then_some(2);
            w.moved_page = (!autre).then_some(2);
            w.last_credit = quota;
        }
        let r = read(&forge, &request(2));
        assert_eq!(r.account_change().is_some(), autre);
        assert_eq!(r.head_moved_unverified, !autre);
        assert_eq!(r.retry_after_ms, quota.then_some(NOW + 120_000));
        assert_eq!(forge.0.lock().unwrap().calls.len(), 6);
        assert!(r.merge.is_err() && r.general.items.is_empty() && r.threads.items.is_empty() && r.verdicts.items.is_empty());
        assert!(!format!("{r:?}").contains("secret"));
    }
}
