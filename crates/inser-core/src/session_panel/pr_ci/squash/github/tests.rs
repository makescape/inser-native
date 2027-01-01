//! Transport GitHub de US17 sur une forge GitHub simulée en mémoire : aucun programme lancé,
//! aucun réseau, aucun compte. Le double répond à `gh api` (GET, la requête GraphQL constante et
//! le PUT de fusion) avec les règles de GitHub, applique un squash comme GitHub (un commit, parent
//! la pointe de la base) et journalise séparément lectures et écritures.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::super::{BODY_CHARS, SquashResult, TITLE_CHARS, execute, preview, reconcile};
use super::*;
use crate::i18n::{Language, with_language};
use crate::session_panel::pr_link::{LinkOrigin, PrSnapshot};

const NOW: i64 = 1_800_000_000_000;

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    futures::executor::block_on(f)
}

fn sha(n: u32, salt: char) -> String {
    format!("{n:08x}{}", salt.to_string().repeat(32))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    /// La demande n'arrive pas : aucun effet, aucune réponse.
    BeforeEffect,
    /// La fusion a lieu, la réponse est perdue.
    AfterEffect,
}

#[derive(Clone, Debug)]
struct TargetCommit {
    sha: String,
    parents: Vec<String>,
    message: String,
}

/// GitHub simulé pour `acme/app#12`.
struct Hub {
    account: String,
    /// La visibilité que dit le dépôt ; `None` : absente de la réponse.
    private: Option<bool>,
    allow_squash: Option<bool>,
    delete_on_merge: Option<bool>,
    perms: Option<(bool, bool, bool)>,
    title: String,
    body: String,
    open: bool,
    merged: Option<String>,
    draft: bool,
    mergeable: Value,
    merge_state: String,
    auto_merge: bool,
    head_owner: String,
    head_ref: String,
    source: Vec<String>,
    source_exists: bool,
    base_ref: String,
    /// Le `base.sha` de la PR : la pointe de la cible à l'ouverture. GitHub ne le rafraîchit
    /// pas quand la cible avance.
    opened_on: String,
    target: Vec<TargetCommit>,
    protected: bool,
    enforcement: Option<&'static str>,
    strict_detail: Option<bool>,
    rules: Option<Vec<Value>>,
    /// La réponse de `rules/branches`, telle quelle, à la place de `rules`.
    rules_answer: Option<ExecOutput>,
    /// Celle des contrôles requis classiques, à la place de `strict_detail`.
    strict_answer: Option<ExecOutput>,
    decision: Value,
    queue_enabled: bool,
    in_queue: bool,
    admin_merge: bool,
    unresolved: u32,
    gql_errors: bool,
    /// Conclusion du contrôle requis `build` sur la tête ; `None` : aucun résultat.
    check: Option<&'static str>,
    other_build: bool,
    /// Les runs GitHub Actions de la tête, le plus récent d'abord : id, fichier, conclusion, ou `~état` tant qu'il n'est
    /// pas terminé.
    actions: Vec<(u64, &'static str, &'static str)>,
    /// La réponse à leur lecture, telle quelle.
    actions_answer: Option<ExecOutput>,
    /// Nombre de runs annoncé, quand il dépasse ceux de la page.
    actions_total: Option<u64>,
    /// Statut posé par une CI externe sur la tête.
    status: Option<&'static str>,
    /// Workflows du dépôt, lancés ou non.
    workflows: u64,
    workflows_answer: Option<ExecOutput>,
    move_head_on_put: bool,
    advance_base_on_put: bool,
    put_answer: Option<(u16, String)>,
    cut: Option<Cut>,
    /// La tête bouge juste après la n-ième lecture de la PR.
    move_head_after_pulls: Option<usize>,
    pulls: usize,
    /// US66 · La prochaine réponse à la lecture de la PR, telle quelle (quota, panne, autre PR).
    pull_answer: Option<ExecOutput>,
    /// La cible avance juste après la n-ième lecture de sa branche.
    advance_base_after_branches: Option<usize>,
    branches: usize,
    reads: Vec<Vec<String>>,
    writes: Vec<(Vec<String>, Vec<u8>)>,
    strays: Vec<Vec<String>>,
    effects: u32,
    serial: u32,
}

fn default_rules() -> Vec<Value> {
    vec![
        json!({"type": "pull_request", "parameters": {
            "required_approving_review_count": 1, "dismiss_stale_reviews_on_push": true,
            "require_code_owner_review": false, "require_last_push_approval": false,
            "required_review_thread_resolution": true, "allowed_merge_methods": ["squash", "merge"]
        }}),
        json!({"type": "required_status_checks", "parameters": {
            "strict_required_status_checks_policy": false,
            "required_status_checks": [{"context": "build"}]
        }}),
        json!({"type": "deletion"}),
        json!({"type": "non_fast_forward"}),
    ]
}

impl Hub {
    fn ready() -> Self {
        let root = TargetCommit { sha: sha(1, 'a'), parents: vec![], message: "initial".into() };
        Self {
            account: "synth-user".into(),
            private: Some(false),
            allow_squash: Some(true),
            delete_on_merge: Some(false),
            perms: Some((false, false, true)),
            title: "Session acme".into(),
            body: "Trois commits relus".into(),
            open: true,
            merged: None,
            draft: false,
            mergeable: json!(true),
            merge_state: "clean".into(),
            auto_merge: false,
            head_owner: "acme".into(),
            head_ref: "inser/task-a".into(),
            source: (2..=4).map(|n| sha(n, 'c')).collect(),
            source_exists: true,
            base_ref: "main".into(),
            opened_on: root.sha.clone(),
            target: vec![root],
            protected: false,
            enforcement: None,
            strict_detail: None,
            rules: Some(default_rules()),
            rules_answer: None,
            strict_answer: None,
            decision: json!("APPROVED"),
            queue_enabled: false,
            in_queue: false,
            admin_merge: false,
            unresolved: 0,
            gql_errors: false,
            check: Some("success"),
            other_build: false,
            actions: vec![(41, ".github/workflows/build.yml", "success")],
            actions_answer: None,
            actions_total: None,
            status: None,
            workflows: 1,
            workflows_answer: None,
            move_head_on_put: false,
            advance_base_on_put: false,
            put_answer: None,
            cut: None,
            move_head_after_pulls: None,
            pulls: 0,
            pull_answer: None,
            advance_base_after_branches: None,
            branches: 0,
            reads: Vec::new(),
            writes: Vec::new(),
            strays: Vec::new(),
            effects: 0,
            serial: 10,
        }
    }

    fn next(&mut self, salt: char) -> String {
        self.serial += 1;
        sha(self.serial, salt)
    }

    fn head(&self) -> String {
        self.source.last().unwrap().clone()
    }

    fn tip(&self) -> &TargetCommit {
        self.target.last().unwrap()
    }

    fn push_head(&mut self) -> String {
        let sha = self.next('c');
        self.source.push(sha.clone());
        sha
    }

    fn advance_base(&mut self) -> String {
        let parent = self.tip().sha.clone();
        let sha = self.next('b');
        self.target.push(TargetCommit { sha: sha.clone(), parents: vec![parent], message: "other change".into() });
        sha
    }

    fn pull(&self) -> Value {
        let repo = |owner: &str| json!({"owner": {"login": owner}, "name": "app"});
        json!({
            "number": 12, "state": if self.open { "open" } else { "closed" },
            "merged": self.merged.is_some(),
            "merged_at": self.merged.as_ref().map(|_| "2026-12-16T10:00:00Z"),
            "merge_commit_sha": self.merged, "draft": self.draft,
            "title": self.title, "body": self.body, "user": {"login": "author-1"},
            "commits": self.source.len(), "mergeable": self.mergeable, "mergeable_state": self.merge_state,
            "auto_merge": if self.auto_merge { json!({"merge_method": "merge"}) } else { Value::Null },
            "html_url": "https://github.com/acme/app/pull/12",
            "base": {"ref": self.base_ref, "sha": self.opened_on, "repo": repo("acme")},
            "head": {"ref": self.head_ref, "sha": self.head(), "repo": repo(&self.head_owner)}
        })
    }

    fn repo(&self) -> Value {
        let mut v = json!({"full_name": "acme/app", "squash_merge_commit_message": "PR_BODY"});
        if let Some(private) = self.private {
            v["private"] = json!(private);
        }
        if let Some(allow) = self.allow_squash {
            v["allow_squash_merge"] = json!(allow);
        }
        if let Some(delete) = self.delete_on_merge {
            v["delete_branch_on_merge"] = json!(delete);
        }
        if let Some((admin, maintain, push)) = self.perms {
            v["permissions"] = json!({"admin": admin, "maintain": maintain, "push": push, "triage": true, "pull": true});
        }
        v
    }

    fn branch(&self) -> Value {
        let checks = match self.enforcement {
            Some(level) => json!({"enforcement_level": level, "contexts": ["build"]}),
            None => json!({"enforcement_level": "off", "contexts": []}),
        };
        json!({"name": self.base_ref, "commit": {"sha": self.tip().sha}, "protected": self.protected,
               "protection": {"enabled": self.protected, "required_status_checks": checks}})
    }

    fn graphql(&self) -> Value {
        if self.gql_errors {
            return json!({"errors": [{"message": "Something went wrong"}]});
        }
        let mut nodes: Vec<Value> = (0..self.unresolved).map(|_| json!({"isResolved": false})).collect();
        nodes.push(json!({"isResolved": true}));
        json!({"data": {"viewer": {"login": self.account}, "repository": {"nameWithOwner": "acme/app", "pullRequest": {
            "number": 12, "headRefOid": self.head(), "baseRefName": self.base_ref,
            "reviewDecision": self.decision, "isInMergeQueue": self.in_queue,
            "isMergeQueueEnabled": self.queue_enabled, "viewerCanMergeAsAdmin": self.admin_merge,
            "mergeQueueEntry": if self.in_queue { json!({"position": 2, "headCommit": {"oid": self.head()}}) } else { Value::Null },
            "reviewThreads": {"totalCount": nodes.len(), "nodes": nodes}
        }}}})
    }

    fn get(&mut self, endpoint: &str) -> ExecOutput {
        let head = self.head();
        match endpoint {
            "user" => return http(200, json!({"login": self.account})),
            "repos/acme/app" => return http(200, self.repo()),
            "repos/acme/app/pulls/12" => {
                if let Some(answer) = self.pull_answer.take() {
                    return answer;
                }
                let v = self.pull();
                self.pulls += 1;
                if self.move_head_after_pulls == Some(self.pulls) {
                    self.push_head();
                }
                return http(200, v);
            }
            "repos/acme/app/branches/main" => {
                let v = self.branch();
                self.branches += 1;
                if self.advance_base_after_branches == Some(self.branches) {
                    self.advance_base();
                }
                return http(200, v);
            }
            "repos/acme/app/rules/branches/main?per_page=100" => {
                if let Some(answer) = &self.rules_answer {
                    return answer.clone();
                }
                return self.rules.clone().map_or_else(|| http(404, json!({"message": "Not Found"})), |r| http(200, json!(r)));
            }
            "repos/acme/app/branches/main/protection/required_status_checks" => {
                if let Some(answer) = &self.strict_answer {
                    return answer.clone();
                }
                return self.strict_detail.map_or_else(|| http(404, json!({"message": "Not Found"})), |s| http(200, json!({"strict": s, "contexts": ["build"]})));
            }
            _ => {}
        }
        if endpoint.starts_with(&format!("repos/acme/app/commits/{head}/check-runs?")) {
            let mut runs: Vec<Value> = self
                .check
                .map(|c| json!({"id": 7, "name": "build", "head_sha": head, "status": if c == "running" { "in_progress" } else { "completed" },
                                "conclusion": (c != "running").then_some(c),
                                "app": {"id": 15368, "slug": "github-actions"}, "html_url": "https://github.com/acme/app/actions/runs/41/job/7"}))
                .into_iter()
                .collect();
            if self.other_build {
                runs.push(json!({"id": 8, "name": "build", "head_sha": head, "status": "completed", "conclusion": "success",
                    "app": {"id": 15368, "slug": "github-actions"}, "html_url": "https://github.com/acme/app/actions/runs/42/job/8"}));
            }
            return http(200, json!({"total_count": runs.len(), "check_runs": runs}));
        }
        if endpoint == format!("repos/acme/app/actions/runs?head_sha={head}&per_page=100") {
            if let Some(answer) = &self.actions_answer {
                return answer.clone();
            }
            // Relevé sur GitHub le 31/12/2026 : un workflow au YAML cassé ou à la clé inconnue porte son chemin pour nom,
            // un événement `push`, et aucun contrôle ni statut.
            let state = |said: &'static str| said.strip_prefix('~').map_or(("completed", Some(said)), |status| (status, None));
            // `fichier#pull_request` : le même fichier, lancé par un autre événement.
            let by = |path: &'static str| path.split_once('#').unwrap_or((path, "push"));
            let runs: Vec<Value> = self.actions.iter().map(|(id, path, said)| json!({
                "id": id, "name": by(path).0, "path": by(path).0, "event": by(path).1, "status": state(said).0, "conclusion": state(said).1, "run_attempt": 1,
                "run_number": 1, "check_suite_id": 143_219_828_300u64, "head_sha": head, "display_title": "Ajoute un workflow", "created_at": "2026-12-31T10:49:00Z"
            })).collect();
            return http(200, json!({"total_count": self.actions_total.unwrap_or(runs.len() as u64), "workflow_runs": runs}));
        }
        if endpoint == "repos/acme/app/actions/workflows?per_page=1" {
            if let Some(answer) = &self.workflows_answer {
                return answer.clone();
            }
            let list: Vec<Value> = (0..self.workflows.min(1)).map(|_| json!({"id": 300_911_343u64, "name": "build", "path": ".github/workflows/build.yml", "state": "active"})).collect();
            return http(200, json!({"total_count": self.workflows, "workflows": list}));
        }
        if endpoint.starts_with(&format!("repos/acme/app/commits/{head}/status?")) {
            // Sans statut, GitHub dit « pending » (vérifié le 31/12/2026).
            let list: Vec<Value> = self.status.iter().map(|state| json!({"id": 9, "context": "externe", "state": state, "target_url": "https://ci.example/9"})).collect();
            return http(200, json!({"sha": head, "state": self.status.unwrap_or("pending"), "total_count": list.len(), "statuses": list}));
        }
        let commit = endpoint.strip_prefix("repos/acme/app/commits/").and_then(|commit| self.target.iter().find(|c| c.sha == commit));
        if let Some(c) = commit {
            let parents: Vec<Value> = c.parents.iter().map(|p| json!({"sha": p})).collect();
            return http(200, json!({"sha": c.sha, "parents": parents}));
        }
        if endpoint == format!("repos/{}/app/branches/{}", self.head_owner, self.head_ref) && self.source_exists {
            return http(200, json!({"name": self.head_ref, "commit": {"sha": head}}));
        }
        http(404, json!({"message": "Not Found"}))
    }

    /// GitHub : `sha` doit être la tête, squash permis, pas de file, PR prête ; un compte qui
    /// peut contourner fusionnerait quand même une PR bloquée (contournement implicite).
    fn put(&mut self, stdin: &[u8]) -> ExecOutput {
        let body: Value = serde_json::from_slice(stdin).unwrap_or(Value::Null);
        if std::mem::take(&mut self.move_head_on_put) {
            self.push_head();
        }
        if std::mem::take(&mut self.advance_base_on_put) {
            self.advance_base();
        }
        if let Some((code, message)) = self.put_answer.take() {
            return http(code, json!({"message": message}));
        }
        if self.cut == Some(Cut::BeforeEffect) {
            self.cut = None;
            return lost();
        }
        let refuse = |code, message: &str| http(code, json!({"message": message}));
        if body["merge_method"].as_str() != Some("squash") {
            return refuse(405, "Merge method not allowed");
        }
        if body["sha"].as_str() != Some(self.head().as_str()) {
            return refuse(409, "Head branch was modified. Review and try the merge again.");
        }
        if self.allow_squash != Some(true) {
            return refuse(405, "Squash merges are not allowed on this repository.");
        }
        if self.queue_enabled {
            return refuse(405, "Changes must be made through the merge queue");
        }
        if !self.open || self.merged.is_some() {
            return refuse(405, "Pull Request is not mergeable");
        }
        if !matches!(self.merge_state.as_str(), "clean" | "unstable") && !self.admin_merge {
            return refuse(405, "Pull Request is not mergeable");
        }
        let parent = self.tip().sha.clone();
        let commit = self.next('d');
        let message = format!("{}\n\n{}", body["commit_title"].as_str().unwrap_or(&self.title), body["commit_message"].as_str().unwrap_or(&self.body));
        self.target.push(TargetCommit { sha: commit.clone(), parents: vec![parent], message });
        self.merged = Some(commit.clone());
        self.open = false;
        self.effects += 1;
        if self.delete_on_merge == Some(true) {
            self.source_exists = false;
        }
        if self.cut == Some(Cut::AfterEffect) {
            self.cut = None;
            return lost();
        }
        http(200, json!({"sha": commit, "merged": true, "message": "Pull Request successfully merged"}))
    }
}

fn http(code: u16, body: Value) -> ExecOutput {
    let ok = (200..300).contains(&code);
    let text = format!("HTTP/2.0 {code} X\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{body}");
    ExecOutput {
        stdout: text.into_bytes(),
        stderr: if ok { Vec::new() } else { format!("gh: {} (HTTP {code})\n", body["message"].as_str().unwrap_or_default()).into_bytes() },
        code: Some(if ok { 0 } else { 1 }),
        timed_out: false,
        cancelled: false,
    }
}

/// Délai dépassé : le processus est arrêté sans réponse.
fn lost() -> ExecOutput {
    ExecOutput { stdout: Vec::new(), stderr: Vec::new(), code: None, timed_out: true, cancelled: false }
}

type Shared = Arc<Mutex<Hub>>;

struct Double(Shared);

#[async_trait]
impl ForgeRunner for Double {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let mut hub = self.0.lock().unwrap();
        assert_eq!(request.program, "gh", "seul gh est appelé");
        assert_eq!(request.timeout, Some(DEADLINE), "chaque appel est borné");
        let args = request.args.clone();
        let all: Vec<&str> = args.iter().map(String::as_str).collect();
        Ok(match all.as_slice() {
            ["api", "--method", "GET", "--hostname", "github.com", "--include", endpoint] if request.stdin.is_none() => {
                hub.reads.push(args.clone());
                hub.get(endpoint)
            }
            ["api", "graphql", ..] if request.stdin.is_none() => {
                hub.reads.push(args.clone());
                http(200, hub.graphql())
            }
            ["api", "--method", "PUT", "--hostname", "github.com", "--include", "repos/acme/app/pulls/12/merge", "--input", "-"] => {
                let stdin = request.stdin.clone().unwrap_or_default();
                hub.writes.push((args.clone(), stdin.clone()));
                hub.put(&stdin)
            }
            _ => {
                hub.strays.push(args.clone());
                http(404, json!({"message": "Not Found"}))
            }
        })
    }
}

fn hub() -> Shared {
    Arc::new(Mutex::new(Hub::ready()))
}

fn with<T>(hub: &Shared, f: impl FnOnce(&mut Hub) -> T) -> T {
    f(&mut hub.lock().unwrap())
}

fn pr() -> PrRef {
    PrRef::github("acme", "app", 12).unwrap()
}

fn scope() -> SquashScope {
    SquashScope::new(&pr(), "synth-user", "task-a", "profil-test").unwrap()
}

fn link() -> LinkedPr {
    LinkedPr { pr: pr(), account: "synth-user".into(), head_owner: Some("acme".into()), head_ref: "inser/task-a".into() }
}

fn forge_of(hub: &Shared, profile: ForgeProfile, link: Option<LinkedPr>) -> GhSquashForge {
    GhSquashForge::new(Arc::new(Double(hub.clone())), ForgeTools::default(), profile, link)
}

fn forge(hub: &Shared) -> GhSquashForge {
    forge_of(hub, ForgeProfile::Real, Some(link()))
}

fn agreed(forge: &GhSquashForge) -> SquashConsent {
    let view = block_on(forge.observe(&scope())).expect("lecture");
    preview(&scope(), &view, &forge.capabilities(), None).expect("admissible")
}

fn run(forge: &GhSquashForge, consent: &SquashConsent) -> SquashResult {
    block_on(execute(forge, &scope(), consent, NOW))
}

fn refused(result: &SquashResult) -> &[Block] {
    match result {
        SquashResult::Refused(blocks) => blocks,
        other => panic!("refus attendu, obtenu {other:?}"),
    }
}

fn writes(hub: &Shared) -> usize {
    with(hub, |h| h.writes.len())
}

/// Chaque lecture est un GET ou la requête GraphQL constante ; rien d'autre n'est parti.
fn reads_only_read(hub: &Shared) {
    with(hub, |h| {
        assert!(h.strays.is_empty(), "{:?}", h.strays);
        for args in &h.reads {
            let get = args[1] == "--method" && args[2] == "GET";
            let gql = args[1] == "graphql" && args[6] == format!("query={MERGE_QUERY}");
            assert!(get || gql, "{args:?}");
        }
    });
}

/// Rien sur la cible, source intacte, aucun effet.
fn untouched(hub: &Shared) {
    with(hub, |h| {
        assert_eq!((h.effects, h.target.len()), (0, 1));
        assert!(h.source_exists && h.merged.is_none() && h.open);
    });
}

#[test]
fn squash_gh_lecture_typee_de_toutes_les_exigences_sans_ecriture() {
    let hub = hub();
    let gh = forge(&hub);
    let (head, tip) = with(&hub, |h| (h.head(), h.tip().sha.clone()));
    let view = block_on(gh.observe(&scope())).unwrap();
    assert_eq!((view.host.as_str(), view.account.as_str()), ("github.com", "synth-user"));
    assert_eq!((view.head_sha.as_str(), view.base_sha.as_str()), (head.as_str(), tip.as_str()), "base : pointe relue de la branche");
    assert_eq!((view.head_ref.as_str(), view.base_ref.as_str(), view.commits), ("inser/task-a", "main", 3));
    assert_eq!(view.state, RemoteState::Open);
    assert!(view.source_exists && !view.draft);
    assert_eq!(view.mergeable, Mergeability::Mergeable);
    assert_eq!((view.reviews, view.threads), (Gate::Satisfied, Gate::Satisfied));
    assert_eq!(view.checks, ChecksView { gate: Gate::Satisfied, tested_sha: Some(head.clone()) }, "contrôles requis US12 sur la tête");
    assert_eq!((view.rules.squash, view.rules.queue), (Allowance::Allowed, Requirement::NotRequired));
    assert!(view.rules.unknown.is_empty(), "{:?}", view.rules.unknown);
    assert!(view.rules.revision.starts_with("gh:") && view.rules.revision.len() == 67);
    assert_eq!(view.permission, Permission::Allowed);
    assert_eq!(view.message, SquashMessage { title: "Session acme (#12)".into(), body: "Trois commits relus".into(), configurable: true });
    assert_eq!(view.queue, None);
    assert_eq!(gh.capabilities(), CAPABILITIES);
    // Relire donne la même révision des règles.
    assert_eq!(block_on(gh.observe(&scope())).unwrap().rules.revision, view.rules.revision);
    assert_eq!(writes(&hub), 0);
    reads_only_read(&hub);
    with(&hub, |h| assert!(h.reads.iter().any(|a| a.iter().any(|s| s.contains("check-runs"))), "la CI vient de la lecture US12"));
}

#[test]
fn squash_gh_trois_commits_un_seul_put_conditionnel_un_seul_commit_sur_la_cible() {
    let hub = hub();
    let gh = forge(&hub);
    let (head, base) = with(&hub, |h| (h.head(), h.tip().sha.clone()));
    let consent = agreed(&gh);
    assert_eq!((consent.path, consent.commits, consent.strategy.as_str()), (SquashPath::Direct, 3, "squash"));
    let result = run(&gh, &consent);
    let SquashResult::Merged(receipt) = &result else { panic!("{result:?}") };
    with(&hub, |h| {
        assert_eq!(h.target.len(), 2, "un seul commit ajouté à la cible");
        assert_eq!(h.tip().parents, vec![base.clone()], "squash : un seul parent");
        assert_eq!(h.tip().sha, receipt.merged_commit);
        assert_eq!(h.tip().message, "Session acme (#12)\n\nTrois commits relus", "message relu envoyé");
        assert_eq!((h.source.len(), h.source_exists, h.effects), (3, true, 1), "branche source gardée");
        assert_eq!(h.writes.len(), 1, "une seule écriture");
        let (args, body) = &h.writes[0];
        assert_eq!(*args, merge_args(&pr()));
        let body: Value = serde_json::from_slice(body).unwrap();
        assert_eq!(body, json!({"sha": head, "merge_method": "squash", "commit_title": "Session acme (#12)", "commit_message": "Trois commits relus"}));
    });
    assert_eq!((receipt.base_sha_before.as_str(), receipt.head_sha.as_str()), (base.as_str(), head.as_str()));
    assert_eq!((receipt.path, receipt.source_kept, receipt.source_ref.as_str()), (SquashPath::Direct, true, "inser/task-a"));
    reads_only_read(&hub);
    assert!(gh.spent().contains(&consent.fingerprint), "une fusion faite ne repart jamais");
    // Rejouer l'ancien récapitulatif : déjà fusionnée, rien de plus.
    let again = run(&gh, &consent);
    assert!(refused(&again).iter().any(|b| matches!(b, Block::AlreadyMerged { .. })), "{again:?}");
    assert_eq!(writes(&hub), 1);
}

#[test]
fn squash_gh_tete_changee_apres_apercu_arret_sans_ecriture() {
    let hub = hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    let new_head = with(&hub, Hub::push_head);
    let result = run(&gh, &consent);
    assert!(refused(&result).contains(&Block::HeadChanged { consented: consent.head_sha.clone(), current: new_head }), "{result:?}");
    assert_eq!(writes(&hub), 0, "aucune autre stratégie, rien n'est envoyé");
    untouched(&hub);
}

#[test]
fn squash_gh_tete_changee_au_moment_de_l_ecriture_refus_409_sans_relance() {
    let hub = hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, |h| h.move_head_on_put = true);
    let result = run(&gh, &consent);
    assert_eq!(refused(&result), &[Block::Forge(ForgeRefusal::HeadMismatch)]);
    assert_eq!(writes(&hub), 1, "une seule tentative");
    untouched(&hub);
    assert!(gh.spent().is_empty(), "un refus certain n'a rien fait : un nouvel aperçu peut repartir");
}

#[test]
fn squash_gh_base_changee_apres_apercu_arret_et_base_avancee_a_l_ecriture_recu_exact() {
    // Base avancée après l'aperçu : divergence observée, arrêt.
    let hub = hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, Hub::advance_base);
    let blocks = refused(&run(&gh, &consent)).to_vec();
    assert!(blocks.iter().any(|b| matches!(b, Block::BaseChanged { .. })), "{blocks:?}");
    assert_eq!(writes(&hub), 0);

    // Base avancée entre la dernière relecture et l'écriture, sans politique de base à jour :
    // GitHub fusionne sur la nouvelle pointe ; le reçu donne ce parent réel, pas la base supposée.
    let hub = self::hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, |h| h.advance_base_on_put = true);
    let result = run(&gh, &consent);
    let SquashResult::Merged(receipt) = &result else { panic!("{result:?}") };
    let other = with(&hub, |h| h.target[1].sha.clone());
    assert_eq!(receipt.base_sha_before, other);
    assert_ne!(receipt.base_sha_before, consent.base_sha);
    with(&hub, |h| assert_eq!((h.target.len(), h.tip().parents.clone(), h.effects), (3, vec![other.clone()], 1)));
}

#[test]
fn squash_gh_politique_de_base_a_jour_sans_garantie_bloquee() {
    let preview_of = |change: fn(&mut Hub)| {
        let hub = hub();
        with(&hub, change);
        let gh = forge(&hub);
        let view = block_on(gh.observe(&scope())).unwrap();
        (preview(&scope(), &view, &gh.capabilities(), None), hub)
    };
    // Ensemble de règles strict.
    let (r, hub) = preview_of(|h| h.rules.as_mut().unwrap()[1]["parameters"]["strict_required_status_checks_policy"] = json!(true));
    assert_eq!(r.unwrap_err(), vec![Block::BaseLockUnavailable]);
    assert_eq!(writes(&hub), 0);
    // Paramètre strict absent : inconnu.
    let (r, _) = preview_of(|h| {
        h.rules.as_mut().unwrap()[1]["parameters"].as_object_mut().unwrap().remove("strict_required_status_checks_policy");
    });
    assert_eq!(r.unwrap_err(), vec![Block::BaseLockUnknown]);
    // Protection classique avec contrôles requis, caractère strict illisible (404 sans droits).
    let (r, _) = preview_of(|h| {
        h.protected = true;
        h.enforcement = Some("everyone");
    });
    assert_eq!(r.unwrap_err(), vec![Block::BaseLockUnknown]);
    // Lisible et strict : bloqué ; lisible et non strict : admissible.
    let (r, _) = preview_of(|h| {
        h.protected = true;
        h.enforcement = Some("everyone");
        h.strict_detail = Some(true);
    });
    assert_eq!(r.unwrap_err(), vec![Block::BaseLockUnavailable]);
    let (r, _) = preview_of(|h| {
        h.protected = true;
        h.enforcement = Some("everyone");
        h.strict_detail = Some(false);
    });
    assert_eq!(r.unwrap().path, SquashPath::Direct);
}

#[test]
fn squash_gh_reponses_403_404_405_409_422_distinguees_jamais_fusionnee() {
    let cases: Vec<(u16, &str, Option<ForgeRefusal>)> = vec![
        (403, "Resource not accessible by integration", Some(ForgeRefusal::Forbidden)),
        (405, "Squash merges are not allowed on this repository.", Some(ForgeRefusal::SquashNotAllowed)),
        (405, "Changes must be made through the merge queue", Some(ForgeRefusal::QueueRequired)),
        (405, "Base branch was modified. Review and try the merge again.", Some(ForgeRefusal::BaseMismatch)),
        (405, "Pull Request is not mergeable", Some(ForgeRefusal::NotMergeable)),
        (409, "Head branch was modified. Review and try the merge again.", Some(ForgeRefusal::HeadMismatch)),
        (404, "Not Found", None),
        (422, "Validation Failed", None),
        (429, "Too many requests", None),
    ];
    for (code, message, expected) in cases {
        let hub = hub();
        let gh = forge(&hub);
        let consent = agreed(&gh);
        with(&hub, |h| h.put_answer = Some((code, message.into())));
        let result = run(&gh, &consent);
        let blocks = refused(&result);
        match &expected {
            Some(refusal) => assert_eq!(blocks, &[Block::Forge(refusal.clone())], "{code} {message}"),
            None => assert!(matches!(blocks, [Block::Forge(ForgeRefusal::Other(_))]), "{code} {message}: {blocks:?}"),
        }
        if code == 422 {
            assert!(blocks[0].text().contains("Validation Failed"));
        }
        assert!(!result.merged() && !result.unsettled());
        assert_eq!(writes(&hub), 1, "{code}");
        untouched(&hub);
        assert!(gh.spent().is_empty(), "{code} : refus certain");
    }
}

#[test]
fn squash_gh_interruption_apres_effet_a_verifier_puis_relecture_sans_repetition() {
    let hub = hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, |h| h.cut = Some(Cut::AfterEffect));
    let result = run(&gh, &consent);
    assert!(matches!(result, SquashResult::ToVerify { .. }), "{result:?}");
    assert!(!result.merged() && result.unsettled());
    // L'empreinte ne peut plus repartir, même appelée directement.
    assert_eq!(block_on(gh.merge_consented(&scope(), &consent)), Err(ForgeError::Unsupported(Block::MustReconcile.text())));
    // Rouverte : l'état distant est relu, la fusion est constatée une seule fois.
    let SquashResult::Merged(receipt) = block_on(reconcile(&gh, &consent, NOW + 1)) else { panic!() };
    assert_eq!(receipt.merged_commit, with(&hub, |h| h.tip().sha.clone()));
    assert!(receipt.source_kept, "aucune branche supprimée");
    let again = run(&gh, &consent);
    assert!(refused(&again).iter().any(|b| matches!(b, Block::AlreadyMerged { .. })));
    with(&hub, |h| assert_eq!((h.effects, h.writes.len(), h.target.len(), h.source_exists), (1, 1, 2, true)));
}

#[test]
fn squash_gh_interruption_avant_effet_relue_non_appliquee_sans_relance() {
    let hub = hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, |h| h.cut = Some(Cut::BeforeEffect));
    assert!(matches!(run(&gh, &consent), SquashResult::ToVerify { .. }));
    assert_eq!(block_on(reconcile(&gh, &consent, NOW + 1)), SquashResult::NotApplied);
    // Confirmer à nouveau le même récapitulatif sur ce transport : jamais renvoyé à l'aveugle.
    let again = run(&gh, &consent);
    assert_eq!(refused(&again), &[Block::Unsupported(Block::MustReconcile.text())]);
    assert_eq!(writes(&hub), 1);
    untouched(&hub);
}

#[test]
fn squash_gh_reponse_5xx_ou_illisible_a_verifier() {
    for answer in [(502, "Bad Gateway"), (201, "Created")] {
        let hub = hub();
        let gh = forge(&hub);
        let consent = agreed(&gh);
        with(&hub, |h| h.put_answer = Some((answer.0, answer.1.into())));
        let result = run(&gh, &consent);
        assert!(matches!(result, SquashResult::ToVerify { .. }), "{answer:?} {result:?}");
        assert!(gh.spent().contains(&consent.fingerprint));
        assert_eq!(block_on(reconcile(&gh, &consent, NOW)), SquashResult::NotApplied);
    }
}

#[test]
fn squash_gh_ecriture_refusee_sans_accord_exact_ni_garde_fraiche_meme_appelee_directement() {
    let hub = hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    let reads = with(&hub, |h| h.reads.len());
    // Une requête nue, sans consentement.
    assert_eq!(block_on(gh.merge_squash(&merge_request(&consent))), Err(ForgeError::Unsupported(needs_consent())));
    // Consentement modifié après l'aperçu.
    let mut tampered = consent.clone();
    tampered.rules_revision = "gh:autre".into();
    assert_eq!(block_on(gh.merge_consented(&scope(), &tampered)), Err(ForgeError::Unsupported(Block::FingerprintMismatch.text())));
    let mut tampered = consent.clone();
    tampered.strategy = "merge".into();
    assert_eq!(block_on(gh.merge_consented(&scope(), &tampered)), Err(ForgeError::Unsupported(Block::FingerprintMismatch.text())));
    // Autre portée (session).
    let other = SquashScope { session: "task-b".into(), ..scope() };
    assert_eq!(block_on(gh.merge_consented(&other, &consent)), Err(ForgeError::Unsupported(Block::ScopeChanged.text())));
    // Voie de file, même avec une empreinte recalculée.
    let mut queued = consent.clone();
    queued.path = SquashPath::Queue;
    queued.fingerprint = queued.digest();
    assert_eq!(block_on(gh.merge_consented(&scope(), &queued)), Err(ForgeError::Unsupported(Block::PathChanged.text())));
    assert_eq!(with(&hub, |h| h.reads.len()), reads, "refusé avant toute lecture");
    // Un envoi déjà en cours pour cette PR et ce compte.
    {
        let _flight = gh.take_flight(&scope().key()).unwrap();
        assert_eq!(block_on(gh.merge_consented(&scope(), &consent)), Err(ForgeError::Unsupported(Block::Busy.text())));
    }
    // Garde périmée : la tête a bougé, l'appel direct (sans `execute`) relit et refuse.
    let new_head = with(&hub, Hub::push_head);
    let Err(ForgeError::Unsupported(why)) = block_on(gh.merge_consented(&scope(), &consent)) else { panic!() };
    assert!(why.contains(&Block::HeadChanged { consented: consent.head_sha.clone(), current: new_head }.text()), "{why}");
    // File : jamais.
    assert!(matches!(block_on(gh.enqueue_consented(&scope(), &consent)), Err(ForgeError::Unsupported(_))));
    assert!(matches!(block_on(gh.enqueue_squash(&super::super::queue_request(&consent))), Err(ForgeError::Unsupported(_))));
    assert_eq!(writes(&hub), 0);
    untouched(&hub);
}

#[test]
fn squash_gh_profil_simule_lien_absent_ou_autre_n_ecrivent_jamais() {
    let hub = hub();
    let consent = agreed(&forge(&hub));
    // Profil simulé : refusé avant toute lecture.
    let simulated = forge_of(&hub, ForgeProfile::Simulated, Some(link()));
    let reads = with(&hub, |h| h.reads.len());
    assert_eq!(block_on(simulated.merge_consented(&scope(), &consent)), Err(ForgeError::Unsupported(simulated_refusal())));
    assert_eq!(with(&hub, |h| h.reads.len()), reads);
    // Sans lien : lectures possibles, aucune écriture.
    let unlinked = forge_of(&hub, ForgeProfile::Real, None);
    assert!(block_on(unlinked.observe(&scope())).is_ok(), "les lectures ne sont pas refusées");
    assert_eq!(refused(&run(&unlinked, &consent)), &[Block::Unsupported(unlinked_refusal())]);
    // Lien d'un autre compte ou d'une autre PR.
    let other = forge_of(&hub, ForgeProfile::Real, Some(LinkedPr { account: "autre".into(), ..link() }));
    assert_eq!(block_on(other.merge_consented(&scope(), &consent)), Err(ForgeError::Unsupported(link_mismatch())));
    let other = forge_of(&hub, ForgeProfile::Real, Some(LinkedPr { pr: PrRef::github("acme", "app", 13).unwrap(), ..link() }));
    assert_eq!(block_on(other.observe(&scope())), Err(ForgeError::Unsupported(link_mismatch())));
    // La PR vient maintenant d'une autre branche que celle du lien.
    with(&hub, |h| h.head_ref = "inser/autre".into());
    assert_eq!(block_on(forge(&hub).observe(&scope())), Err(ForgeError::Unsupported(link_mismatch())));
    assert_eq!(writes(&hub), 0);
    untouched(&hub);
}

#[test]
fn squash_gh_politiques_et_exigences_sans_preuve_refus_motives() {
    type Case = (fn(&mut Hub), Block);
    let cases: Vec<Case> = vec![
        (|h| h.delete_on_merge = Some(true), Block::SourceWouldBeDeleted),
        (|h| h.delete_on_merge = None, Block::SourceDeletionUnknown),
        (|h| h.auto_merge = true, Block::AutoMergeEnabled),
        (|h| h.rules.as_mut().unwrap().push(json!({"type": "workflows", "parameters": {}})), Block::RulesUnknown(vec!["workflows".into()])),
        (|h| h.rules = None, Block::RulesUnknown(vec![])),
        (|h| h.allow_squash = Some(false), Block::SquashForbidden),
        (|h| h.allow_squash = None, Block::SquashUnknown),
        (|h| h.rules.as_mut().unwrap()[0]["parameters"]["allowed_merge_methods"] = json!(["merge"]), Block::SquashForbidden),
        (|h| h.decision = json!("REVIEW_REQUIRED"), Block::ReviewsMissing),
        (|h| h.decision = json!("CHANGES_REQUESTED"), Block::ReviewsMissing),
        (|h| h.decision = Value::Null, Block::ReviewsUnknown),
        (|h| h.unresolved = 2, Block::ThreadsOpen),
        (|h| h.perms = Some((false, false, false)), Block::PermissionDenied),
        (|h| h.perms = None, Block::PermissionUnknown),
        (|h| h.check = Some("failure"), Block::ChecksFailing),
        (|h| h.check = None, Block::ChecksPending),
        (|h| (h.mergeable, h.merge_state) = (Value::Null, "unknown".into()), Block::MergeabilityUnknown),
        (|h| (h.mergeable, h.merge_state) = (json!(false), "dirty".into()), Block::Conflict),
        (|h| (h.draft, h.merge_state) = (true, "draft".into()), Block::Draft),
        (|h| h.merge_state = "blocked".into(), Block::MergeStateUnproven("blocked".into())),
        (|h| h.merge_state = "has_hooks".into(), Block::MergeStateUnproven("has_hooks".into())),
        (|h| h.queue_enabled = true, Block::QueueUnsupported),
        (|h| h.in_queue = true, Block::AlreadyQueued),
        (|h| (h.merge_state, h.admin_merge) = ("blocked".into(), true), Block::AdminBypassOnly),
        // Un administrateur ne passe que si tout est rempli : la raison manquante reste dite.
        (|h| (h.perms, h.check) = (Some((true, true, true)), None), Block::ChecksPending),
        (|h| (h.perms, h.check) = (Some((true, true, true)), Some("failure")), Block::BypassPossible),
        (|h| (h.perms, h.decision) = (Some((true, true, true)), json!("REVIEW_REQUIRED")), Block::BypassPossible),
        (|h| (h.perms, h.unresolved) = (Some((true, true, true)), 2), Block::BypassPossible),
        (|h| (h.perms, h.merge_state) = (Some((true, true, true)), "blocked".into()), Block::BypassPossible),
        (|h| (h.perms, h.merge_state) = (Some((true, true, true)), "has_hooks".into()), Block::BypassPossible),
        (|h| h.account = "intrus".into(), Block::AccountChanged { expected: "synth-user".into(), actual: "intrus".into() }),
    ];
    for (change, expected) in cases {
        // Dès l'aperçu : aucun consentement.
        let hub = hub();
        with(&hub, change);
        let gh = forge(&hub);
        let view = block_on(gh.observe(&scope())).unwrap();
        let blocks = preview(&scope(), &view, &gh.capabilities(), None).unwrap_err();
        assert!(blocks.contains(&expected), "{expected:?} absent de {blocks:?}");
        // Après l'aperçu : l'ancien récapitulatif s'arrête, rien n'est écrit, même si le double
        // (comme GitHub pour un compte qui peut contourner) aurait fusionné.
        let hub = self::hub();
        let gh = forge(&hub);
        let consent = agreed(&gh);
        with(&hub, change);
        let result = run(&gh, &consent);
        assert!(refused(&result).contains(&expected), "{expected:?} absent de {result:?}");
        assert_eq!(writes(&hub), 0, "{expected:?}");
        untouched(&hub);
    }
}

/// DEV-INS-145 : le propriétaire d'un dépôt en est l'administrateur. Quand toutes les règles sont
/// remplies, rien n'est contourné et sa fusion part, une fois, par la même requête.
#[test]
fn squash_gh_un_administrateur_fusionne_quand_toutes_les_regles_sont_remplies() {
    for admin_merge in [false, true] {
        let hub = hub();
        with(&hub, |h| (h.perms, h.protected, h.admin_merge) = (Some((true, true, true)), true, admin_merge));
        let gh = forge(&hub);
        let consent = agreed(&gh);
        let result = run(&gh, &consent);
        assert!(matches!(result, SquashResult::Merged(_)), "{result:?}");
        assert_eq!(writes(&hub), 1);
    }
    // Un contrôle relancé après le récapitulatif : rien ne part, GitHub aurait pourtant accepté.
    let hub = hub();
    with(&hub, |h| (h.perms, h.admin_merge) = (Some((true, true, true)), true));
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, |h| (h.check, h.merge_state) = (None, "blocked".into()));
    let result = run(&gh, &consent);
    let blocks = refused(&result);
    assert!(blocks.contains(&Block::ChecksPending) && blocks.contains(&Block::AdminBypassOnly), "{blocks:?}");
    assert_eq!(writes(&hub), 0);
}

#[test]
fn squash_gh_regles_illisibles_refus_exact_sans_contournement_suppose() {
    // GH2 : `rules/branches` en 403 ou 404, compte administrateur. Le refus a son vrai motif : rien ne
    // prouve une règle que ce compte contournerait.
    for refused_403 in [true, false] {
        let hub = hub();
        with(&hub, |h| {
            h.perms = Some((true, true, true));
            if refused_403 { h.rules_answer = Some(refusal(403, "Resource not accessible by integration")) } else { h.rules = None }
        });
        let gh = forge(&hub);
        let view = block_on(gh.observe(&scope())).unwrap();
        assert!(view.rules.unknown.contains(&Unproven::RulesUnreadable.marker()), "{:?}", view.rules.unknown);
        assert!(!view.rules.unknown.contains(&Unproven::BypassPossible.marker()), "{:?}", view.rules.unknown);
        let blocks = preview(&scope(), &view, &gh.capabilities(), None).unwrap_err();
        assert!(blocks.contains(&Block::RulesUnknown(vec![])), "{blocks:?}");
        assert!(!blocks.contains(&Block::BypassPossible), "{blocks:?}");
        assert_eq!(writes(&hub), 0);
    }
    // Une protection classique réellement lue reste contournable par un administrateur.
    let hub = hub();
    with(&hub, |h| (h.perms, h.rules_answer, h.protected) = (Some((true, true, true)), Some(refusal(403, PLAN)), true));
    let gh = forge(&hub);
    let view = block_on(gh.observe(&scope())).unwrap();
    let blocks = preview(&scope(), &view, &gh.capabilities(), None).unwrap_err();
    assert!(blocks.contains(&Block::BypassPossible) && blocks.contains(&Block::RulesUnknown(vec![])), "{blocks:?}");
    with_language(Language::French, || {
        assert_eq!(
            Block::RulesUnknown(vec![]).text(),
            "Inser ne peut pas lire les règles de la branche ; fusion refusée par prudence. Fusionne sur GitHub."
        );
    });
    with_language(Language::English, || {
        assert_eq!(
            Block::RulesUnknown(vec![]).text(),
            "Inser cannot read the branch rules, so the merge is refused as a precaution. Merge on GitHub instead."
        );
    });
}

/// Ce que GitHub répond à un dépôt privé sans offre payante, relevé le 31/12/2026.
const PLAN: &str = "Upgrade to GitHub Pro or make this repository public to enable this feature.";

fn refusal(code: u16, message: &str) -> ExecOutput {
    http(code, json!({"message": message, "status": code.to_string()}))
}

/// Un dépôt privé gratuit, compte propriétaire.
fn free_hub(change: impl FnOnce(&mut Hub)) -> Shared {
    let hub = hub();
    with(&hub, |h| {
        (h.private, h.perms, h.rules_answer, h.decision) = (Some(true), Some((true, true, true)), Some(refusal(403, PLAN)), Value::Null);
        change(h);
    });
    hub
}

fn hub_with(change: impl FnOnce(&mut Hub)) -> Shared {
    let hub = hub();
    with(&hub, change);
    hub
}

fn blocks_of(hub: &Shared) -> Vec<Block> {
    let gh = forge(hub);
    let view = block_on(gh.observe(&scope())).unwrap();
    preview(&scope(), &view, &gh.capabilities(), None).err().unwrap_or_default()
}

/// Décision de l'utilisateur, 31/12/2026 : là où aucune règle ne peut exister, la fusion reste possible. Elle le dit.
#[test]
fn squash_gh_une_offre_sans_regles_permet_la_fusion_et_le_dit() {
    let hub = free_hub(|_| {});
    let gh = forge(&hub);
    let consent = agreed(&gh);
    assert!(consent.said() == [Unproven::PlanWithoutRules] && consent.intact());
    let shown = SquashConsent { notices: vec![], ..consent.clone() };
    assert!(!shown.intact(), "ce qui a été montré fait partie de l'accord");
    assert!(matches!(run(&gh, &consent), SquashResult::Merged(_)));
    assert_eq!((writes(&hub), with(&hub, |h| h.effects)), (1, 1));
    // Un dépôt aux règles lisibles ne dit rien de tel, même sans aucune règle.
    let open = free_hub(|h| (h.rules_answer, h.rules) = (None, Some(vec![])));
    assert_eq!(agreed(&forge(&open)).said(), []);
}

#[test]
fn squash_gh_une_offre_sans_regles_laisse_leur_effet_aux_controles_et_a_github() {
    for (check, block) in [(Some("failure"), Block::ChecksFailing), (Some("running"), Block::ChecksPending), (None, Block::ChecksUnknown)] {
        let hub = free_hub(|h| h.check = check);
        assert!(blocks_of(&hub).contains(&block), "{check:?} : {:?}", blocks_of(&hub));
        assert_eq!(writes(&hub), 0);
    }
    let cases: [(fn(&mut Hub), Block); 3] = [
        (|h| h.decision = json!("REVIEW_REQUIRED"), Block::ReviewsMissing),
        (|h| h.queue_enabled = true, Block::QueueUnsupported),
        (|h| h.allow_squash = Some(false), Block::SquashForbidden),
    ];
    for (change, block) in cases {
        let blocks = blocks_of(&free_hub(change));
        assert!(blocks.contains(&block), "{block:?} : {blocks:?}");
    }
}

/// Le motif exact, et lui seul : tout autre refus garde celui d'aujourd'hui.
#[test]
fn squash_gh_tout_autre_refus_des_regles_arrete_la_fusion() {
    let raw = |code: u16, body: &str| ExecOutput { stdout: format!("HTTP/2.0 {code} X\r\n\r\n{body}").into_bytes(), code: Some(i32::from(code >= 300)), ..ExecOutput::default() };
    for (name, answer) in [
        ("403 de droits", refusal(403, "Resource not accessible by integration")),
        ("403 d'organisation", refusal(403, "Upgrade to GitHub Enterprise to enable this feature.")),
        ("403 qui cite le motif", refusal(403, &format!("Denied. {PLAN}"))),
        ("403 qui commence pareil", refusal(403, "Upgrade to GitHub Pro or make this repository public, or ask an owner of this organization.")),
        ("403 sans corps", raw(403, "")),
        ("403 en texte", raw(403, PLAN)),
        ("401", refusal(401, PLAN)),
        ("404", refusal(404, PLAN)),
        ("200 qui n'est pas une liste", raw(200, &json!({"message": PLAN}).to_string())),
    ] {
        let hub = free_hub(|h| h.rules_answer = Some(answer));
        assert!(blocks_of(&hub).contains(&Block::RulesUnknown(vec![])), "{name} : {:?}", blocks_of(&hub));
        assert_eq!(writes(&hub), 0);
    }
    for (name, answer) in [
        ("délai", lost()),
        ("200 illisible", raw(200, "<html>")),
        ("500", refusal(500, PLAN)),
        ("quota", http_with(403, &[("X-RateLimit-Remaining", "0".into())], json!({"message": PLAN}))),
    ] {
        let hub = free_hub(|h| h.rules_answer = Some(answer));
        assert!(block_on(forge(&hub).observe(&scope())).is_err(), "{name}");
        assert_eq!(writes(&hub), 0);
    }
}

/// Le message ne suffit pas : le dépôt doit se dire privé.
#[test]
fn squash_gh_un_depot_qui_ne_se_dit_pas_prive_garde_le_refus() {
    for private in [Some(false), None] {
        let hub = free_hub(|h| h.private = private);
        assert!(blocks_of(&hub).contains(&Block::RulesUnknown(vec![])), "{private:?} : {:?}", blocks_of(&hub));
        assert_eq!(writes(&hub), 0);
    }
}

/// GitHub dit la PR prête alors qu'un second workflow est invalide : aucun contrôle n'en parle.
#[test]
fn squash_gh_un_workflow_qui_n_a_pas_demarre_ne_passe_pas_sous_silence() {
    const BROKEN: (u64, &str, &str) = (42, ".github/workflows/casse.yml", "failure");
    let broken = Block::BrokenWorkflow("casse.yml".into());
    // Sans règles possibles, il compte comme un contrôle rouge, seul ou à côté d'un vert.
    for (check, conclusion) in [(Some("success"), "failure"), (Some("success"), "startup_failure"), (None, "failure")] {
        let hub = free_hub(|h| {
            h.check = check;
            h.actions.insert(0, (BROKEN.0, BROKEN.1, conclusion));
        });
        assert!(blocks_of(&hub).contains(&broken), "{check:?} : {:?}", blocks_of(&hub));
        assert_eq!(writes(&hub), 0);
    }
    // Règles lues, et aucune ne l'exige : la fusion reste possible, et l'accord porte ce qui a été dit.
    let hub = hub();
    with(&hub, |h| h.actions.insert(0, BROKEN));
    let gh = forge(&hub);
    let consent = agreed(&gh);
    assert_eq!(consent.said(), [Unproven::IdleWorkflow("casse.yml".into())]);
    assert!(!SquashConsent { notices: vec![], ..consent.clone() }.intact());
    assert!(matches!(run(&gh, &consent), SquashResult::Merged(_)));
}

#[test]
fn squash_gh_deux_workflows_avec_un_meme_nom_de_tache() {
    for conclusion in ["failure", "timed_out", "cancelled", "stale", "inconnu"] {
        let hub = free_hub(|_| {});
        let gh = forge(&hub);
        let consent = agreed(&gh);
        with(&hub, |h| {
            h.other_build = true;
            h.check = Some("failure");
            h.actions = vec![(42, "autre.yml", "success"), (41, "build.yml", conclusion)];
        });
        assert_eq!(refused(&run(&gh, &consent)), [Block::BrokenWorkflow("build.yml".into())], "{conclusion}");
        assert_eq!(writes(&hub), 0);
    }
    // Ses conditions ne le concernaient pas : GitHub ne retient pas la fusion non plus.
    for conclusion in ["skipped", "neutral"] {
        assert_eq!(blocks_of(&free_hub(|h| h.actions = vec![(42, "autre.yml", "success"), (41, "build.yml", conclusion)])), [], "{conclusion}");
    }
}

#[test]
fn squash_gh_le_dernier_run_de_chaque_workflow_fait_foi() {
    let quiet = |change: fn(&mut Hub)| blocks_of(&free_hub(change));
    let blocks = quiet(|h| (h.check, h.actions) = (Some("failure"), vec![(41, ".github/workflows/build.yml", "failure")]));
    assert!(blocks.contains(&Block::ChecksFailing) && blocks.contains(&Block::BrokenWorkflow("build.yml".into())));
    assert_eq!(quiet(|h| h.actions = vec![(43, ".github/workflows/a.yml", "success"), (42, ".github/workflows/a.yml", "failure")]), []);
    // En panne ou hors délai, rien ne se conclut.
    for answer in [lost(), refusal(502, "Bad gateway")] {
        let hub = free_hub(|h| h.actions_answer = Some(answer));
        assert!(block_on(forge(&hub).observe(&scope())).is_err());
    }
}

/// Un contrôle est vert, un second workflow n'a pas fini : en file ou retenu, il n'a encore aucun contrôle visible.
#[test]
fn squash_gh_un_workflow_non_termine_fait_attendre_la_fusion_sans_regles() {
    const BUILD: (u64, &str, &str) = (41, ".github/workflows/build.yml", "success");
    const SLOW: &str = ".github/workflows/lent.yml";
    let states = ["~queued", "~in_progress", "~waiting", "~pending", "~requested", "~etat-nouveau", "~completed", "action_required"];
    let missed: Vec<_> = states.into_iter().map(|state| (state, blocks_of(&free_hub(|h| h.actions = vec![(42, SLOW, state), BUILD]))))
        .filter(|(_, blocks)| *blocks != [Block::PendingWorkflow("lent.yml".into())]).collect();
    assert!(missed.is_empty(), "{missed:#?}");
    // Le dernier run de chaque workflow compte, dans un sens comme dans l'autre.
    assert_eq!(blocks_of(&free_hub(|h| h.actions = vec![(43, SLOW, "success"), (42, SLOW, "~queued"), BUILD])), []);
    assert_eq!(blocks_of(&free_hub(|h| h.actions = vec![(43, SLOW, "~queued"), (42, SLOW, "success"), BUILD])), [Block::PendingWorkflow("lent.yml".into())]);
    // `on: [push, pull_request]` : deux runs du même fichier sur la même tête, chacun fait foi pour son événement.
    const SLOW_PR: &str = ".github/workflows/lent.yml#pull_request";
    for (recent, older) in [((44, SLOW_PR, "success"), (43, SLOW, "~queued")), ((44, SLOW, "success"), (43, SLOW_PR, "~queued")), ((44, SLOW_PR, "~queued"), (43, SLOW, "~queued"))] {
        assert_eq!(blocks_of(&free_hub(|h| h.actions = vec![recent, older, BUILD])), [Block::PendingWorkflow("lent.yml".into())], "{recent:?} {older:?}");
    }
    // Relancé entre le récapitulatif et le clic : rien ne part.
    let hub = free_hub(|_| {});
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, |h| h.actions.insert(0, (42, SLOW, "~queued")));
    assert_eq!(refused(&run(&gh, &consent)), [Block::PendingWorkflow("lent.yml".into())]);
    assert_eq!(writes(&hub), 0);
    // Règles lues : elles disent ce qui est requis, rien ne change.
    assert_eq!(agreed(&forge(&hub_with(|h| h.actions = vec![(42, SLOW, "~queued"), BUILD]))).said(), []);
    for (language, expected) in [
        (Language::French, "Le workflow lent.yml n’est pas terminé sur cette révision. Attends sa fin, puis relis le récapitulatif."),
        (Language::English, "Workflow lent.yml has not finished on this revision. Wait for it, then review the summary again."),
    ] {
        with_language(language, || assert_eq!(Block::PendingWorkflow("lent.yml".into()).text(), expected));
    }
}

/// Des runs illisibles ou incomplets cacheraient un workflow en panne. Sans règles possibles, rien d'autre ne le
/// retiendrait : la fusion s'arrête. Règles lues, elle reste possible et le récapitulatif le dit.
#[test]
fn squash_gh_des_runs_non_lus_arretent_la_fusion_sans_regles_et_se_disent_sinon() {
    let cases: [(&str, fn(&mut Hub)); 4] = [
        ("403", |h| h.actions_answer = Some(refusal(403, "Resource not accessible by personal access token"))),
        ("404", |h| h.actions_answer = Some(refusal(404, "Not Found"))),
        ("101 runs, 1 lu", |h| h.actions_total = Some(101)),
        ("total absent", |h| h.actions_answer = Some(http(200, json!({"workflow_runs": []})))),
    ];
    let missed: Vec<_> = cases.iter().filter(|(_, change)| blocks_of(&free_hub(change)) != [Block::WorkflowsUnknown]).map(|(name, _)| name).collect();
    assert!(missed.is_empty(), "{missed:?}");
    for (name, change) in cases {
        let ruled = hub_with(change);
        let gh = forge(&ruled);
        let consent = agreed(&gh);
        assert_eq!(consent.said(), [Unproven::WorkflowsUnread], "{name}");
        assert!(matches!(run(&gh, &consent), SquashResult::Merged(_)), "{name}");
        assert_eq!(writes(&ruled), 1);
    }
}

/// Paru entre le récapitulatif et le clic, sur la même tête, un avertissement n'a pas été lu : rien ne part.
#[test]
fn squash_gh_un_avertissement_apparu_depuis_demande_un_nouveau_recapitulatif() {
    let cases: [fn(&mut Hub); 2] = [
        |h| h.actions.insert(0, (42, ".github/workflows/casse.yml", "failure")),
        |h| h.actions_total = Some(101),
    ];
    for change in cases {
        let hub = hub();
        let gh = forge(&hub);
        let consent = agreed(&gh);
        with(&hub, change);
        assert_eq!(refused(&run(&gh, &consent)), [Block::NoticesChanged]);
        // La garde du transport la relit aussi, quel que soit l'appelant.
        assert!(block_on(gh.merge_consented(&scope(), &consent)).is_err());
        assert_eq!(writes(&hub), 0);
        let again = agreed(&gh);
        assert_eq!(again.said().len(), 1);
        assert!(matches!(run(&gh, &again), SquashResult::Merged(_)));
    }
}

/// Un dépôt privé gratuit sans aucune CI.
fn bare_hub(change: impl FnOnce(&mut Hub)) -> Shared {
    free_hub(|h| {
        (h.check, h.actions, h.workflows) = (None, vec![], 0);
        change(h);
    })
}

/// Décision de l'utilisateur, 31/12/2026 : la fusion y est permise, et le récapitulatif dit que rien n'a vérifié ce code.
#[test]
fn squash_gh_sans_aucune_ci_la_fusion_est_permise_et_le_dit() {
    let hub = bare_hub(|_| {});
    let gh = forge(&hub);
    let consent = agreed(&gh);
    assert_eq!(consent.said(), [Unproven::PlanWithoutRules, Unproven::NoCi]);
    assert!(!SquashConsent { notices: vec![Unproven::PlanWithoutRules.marker()], ..consent.clone() }.intact());
    assert!(matches!(run(&gh, &consent), SquashResult::Merged(_)));
    assert_eq!((writes(&hub), with(&hub, |h| h.effects)), (1, 1));
}

/// Chaque condition est nécessaire : une seule en défaut, et le refus reste, avec son motif.
#[test]
fn squash_gh_sans_ci_prouvee_la_fusion_reste_refusee() {
    let cases: [(&str, fn(&mut Hub), Block); 14] = [
        ("dépôt public", |h| h.private = Some(false), Block::RulesUnknown(vec![])),
        ("autre 403", |h| h.rules_answer = Some(refusal(403, "Resource not accessible by integration")), Block::RulesUnknown(vec![])),
        ("règles lisibles", |h| (h.rules_answer, h.rules) = (None, Some(vec![])), Block::ChecksUnknown),
        ("workflows jamais lancés", |h| h.workflows = 2, Block::WorkflowsNotRun),
        ("workflows refusés", |h| h.workflows_answer = Some(refusal(403, "Resource not accessible by personal access token")), Block::WorkflowsUnknown),
        ("workflows introuvables", |h| h.workflows_answer = Some(refusal(404, "Not Found")), Block::WorkflowsUnknown),
        ("workflows sans total", |h| h.workflows_answer = Some(http(200, json!({"workflows": []}))), Block::WorkflowsUnknown),
        ("runs refusés", |h| h.actions_answer = Some(refusal(403, "Resource not accessible by personal access token")), Block::WorkflowsUnknown),
        ("runs incomplets", |h| h.actions_total = Some(1), Block::WorkflowsUnknown),
        ("un run sans contrôle", |h| h.actions = vec![(41, ".github/workflows/build.yml", "success")], Block::ChecksUnknown),
        ("contrôle en échec", |h| h.check = Some("failure"), Block::ChecksFailing),
        ("CI externe en attente", |h| h.status = Some("pending"), Block::ChecksPending),
        ("CI externe en échec", |h| h.status = Some("failure"), Block::ChecksFailing),
        ("GitHub voit un contrôle", |h| h.merge_state = "unstable".into(), Block::MergeStateUnproven("unstable".into())),
    ];
    let missed: Vec<_> = cases.into_iter().map(|(name, change, block)| (name, blocks_of(&bare_hub(change)), block))
        .filter(|(_, blocks, block)| !blocks.contains(block)).collect();
    assert!(missed.is_empty(), "{missed:#?}");
    // GitHub ne dit pas la PR prête : l'absence de CI ne l'explique pas.
    let hub = bare_hub(|h| h.merge_state = "blocked".into());
    assert!(!blocks_of(&hub).is_empty());
    for answer in [lost(), refusal(502, "Bad gateway")] {
        let hub = bare_hub(|h| h.workflows_answer = Some(answer));
        assert!(block_on(forge(&hub).observe(&scope())).is_err());
    }
}

/// Une CI apparue entre le récapitulatif et le clic, même déjà verte : la phrase montrée n'est plus vraie.
#[test]
fn squash_gh_une_ci_apparue_depuis_demande_un_nouveau_recapitulatif() {
    let cases: [fn(&mut Hub); 3] = [|h| (h.check, h.actions, h.workflows) = (Some("success"), vec![(41, ".github/workflows/build.yml", "success")], 1), |h| h.status = Some("success"), |h| h.workflows = 1];
    for change in cases {
        let hub = bare_hub(|_| {});
        let gh = forge(&hub);
        let consent = agreed(&gh);
        with(&hub, change);
        assert!(refused(&run(&gh, &consent)).contains(&Block::NoticesChanged));
        assert_eq!(writes(&hub), 0);
    }
}

/// Deux lectures, règles et protection classique : le refus de l'une n'efface pas ce que dit l'autre.
#[test]
fn squash_gh_une_offre_sans_regles_n_efface_pas_la_protection_classique() {
    // Règles refusées par l'offre, base pourtant protégée.
    let hub = free_hub(|h| h.protected = true);
    assert!(blocks_of(&hub).contains(&Block::RulesUnknown(vec![])), "{:?}", blocks_of(&hub));
    // L'inverse : règles lues, détail de la protection classique refusé par l'offre.
    let hub = free_hub(|h| {
        (h.rules_answer, h.protected, h.enforcement, h.strict_answer) = (None, true, Some("everyone"), Some(refusal(403, PLAN)));
        h.rules = Some(vec![json!({"type": "workflows"})]);
    });
    let blocks = blocks_of(&hub);
    assert!(blocks.contains(&Block::BaseLockUnknown) && blocks.contains(&Block::RulesUnknown(vec!["workflows".into()])), "{blocks:?}");
    assert_eq!(writes(&hub), 0);
}

#[test]
fn crs_a08_apercu_instable_signale_les_deux_tetes_sans_ecriture() {
    use super::super::ObservingForge;
    let hub = hub();
    let before = with(&hub, |h| {
        h.move_head_after_pulls = Some(1);
        h.head()
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let observing = ObservingForge::with_observations(Arc::new(forge(&hub)), Arc::new(move |signal| {
        if let ForgeObservation::Head(source, account, head) = signal {
            assert_eq!(source, pr());
            assert_eq!(account, "synth-user");
            log.lock().unwrap().push(head);
        }
    }));
    assert_eq!(block_on(observing.observe(&scope())), Err(changed_during_read()));
    let after = with(&hub, |h| h.head());
    assert_ne!(before, after);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.first(), Some(&before));
    assert_eq!(seen.last(), Some(&after));
    assert_eq!(writes(&hub), 0);
    reads_only_read(&hub);
}

#[test]
fn squash_gh_lecture_instable_ou_graphql_en_erreur_inutilisable() {
    let hub = hub();
    with(&hub, |h| h.move_head_after_pulls = Some(1));
    let gh = forge(&hub);
    assert_eq!(block_on(gh.observe(&scope())), Err(changed_during_read()));
    assert_eq!(super::super::read_error(changed_during_read()).text(), "The pull request changed while it was being read. Read it again.");
    let hub = self::hub();
    with(&hub, |h| h.gql_errors = true);
    assert!(matches!(block_on(forge(&hub).observe(&scope())), Err(ForgeError::Unavailable(_))));
    // Une lecture impossible avant l'écriture : rien ne part.
    let hub = self::hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    with(&hub, |h| h.gql_errors = true);
    assert!(matches!(block_on(gh.merge_consented(&scope(), &consent)), Err(ForgeError::Unavailable(_))));
    assert_eq!(writes(&hub), 0);
}

#[test]
fn squash_gh_gardes_de_lecture_et_d_ecriture_isolees() {
    let tools = ForgeTools::default();
    let get = gh_request(&tools, ["api", "--method", "GET", "--hostname", "github.com", "--include", "repos/acme/app"].map(String::from).to_vec());
    assert!(read_allowed(&tools, &get).is_ok());
    let gql = gh_request(&tools, graphql_args(&pr()));
    assert!(read_allowed(&tools, &gql).is_ok());
    assert!(read_only(&tools, &gql).is_err(), "la garde US11 n'est pas élargie");
    let mut other_query = graphql_args(&pr());
    other_query[6] = "query=mutation{mergePullRequest(input:{pullRequestId:\"x\"}){clientMutationId}}".into();
    assert!(read_allowed(&tools, &gh_request(&tools, other_query)).is_err());
    let mut with_stdin = get.clone();
    with_stdin.stdin = Some(b"{}".to_vec());
    assert!(read_allowed(&tools, &with_stdin).is_err());

    let hub = hub();
    let consent = agreed(&forge(&hub));
    let request = merge_request(&consent);
    let mut put = gh_request(&tools, merge_args(&pr()));
    put.stdin = Some(merge_body(&request));
    assert!(merge_only(&tools, &put, &request).is_ok());
    assert!(read_allowed(&tools, &put).is_err() && read_only(&tools, &put).is_err(), "l'écriture ne passe jamais par les lectures");
    assert!(merge_only(&tools, &get, &request).is_err(), "une lecture n'est pas l'écriture");
    let refuse = |change: &dyn Fn(&mut ExecRequest)| {
        let mut r = put.clone();
        change(&mut r);
        assert!(merge_only(&tools, &r, &request).is_err(), "{:?} {:?}", r.args, r.stdin.as_ref().map(|s| String::from_utf8_lossy(s).into_owned()));
    };
    refuse(&|r| r.stdin = Some(br#"{"sha":"x","merge_method":"merge"}"#.to_vec()));
    refuse(&|r| {
        let mut body: Value = serde_json::from_slice(r.stdin.as_ref().unwrap()).unwrap();
        body["delete_branch"] = json!(true);
        r.stdin = Some(serde_json::to_vec(&body).unwrap());
    });
    refuse(&|r| r.stdin = None);
    refuse(&|r| r.args[2] = "DELETE".into());
    refuse(&|r| r.args[6] = "repos/acme/app/pulls/13/merge".into());
    refuse(&|r| r.args.push("-f".into()));
    refuse(&|r| r.program = "git".into());
    let mut other = request.clone();
    other.merge_method = "merge";
    assert!(merge_only(&tools, &put, &other).is_err());
    let body: Value = serde_json::from_slice(&merge_body(&request)).unwrap();
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 4, "sha, merge_method, commit_title, commit_message : {keys:?}");
    assert!(!body.to_string().to_ascii_lowercase().contains("bypass") && !body.to_string().contains("delete"));
}

#[test]
fn squash_gh_profil_et_lien_demontres() {
    let real = ForgeTools::default();
    assert_eq!(ForgeProfile::detect_with(&real, None), ForgeProfile::Real);
    assert_eq!(ForgeProfile::detect_with(&real, Some("real")), ForgeProfile::Real);
    assert_eq!(ForgeProfile::detect_with(&real, Some("mock")), ForgeProfile::Simulated);
    let demo = ForgeTools { gh: "inser-test:gh".into(), git: "inser-test:git".into(), glab: Default::default() };
    assert_eq!(ForgeProfile::detect_with(&demo, None), ForgeProfile::Simulated);
    let snapshot = PrSnapshot {
        pr: pr(),
        title: "Session acme".into(),
        url: pr().url(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/task-a".into(),
        head_sha: sha(4, 'c'),
        observed_at_ms: NOW,
        account: "synth-user".into(),
    };
    let mut active = ActiveLink { pr: pr(), origin: LinkOrigin::Manual, saved: true, snapshot: Some(snapshot), fresh: true };
    assert_eq!(LinkedPr::from_active(&active), Some(link()));
    active.fresh = false;
    assert_eq!(LinkedPr::from_active(&active), None, "un état gardé n'autorise aucune écriture");
}

#[test]
fn squash_gh_motifs_en_anglais_et_en_francais() {
    with_language(Language::English, || {
        assert!(Block::SourceWouldBeDeleted.text().contains("Inser never deletes branches"));
        assert!(Block::BypassPossible.text().contains("never uses a bypass"));
        assert!(Block::BaseLockUnknown.text().starts_with("Whether this branch must be up to date is unknown"));
        assert!(Block::MergeStateUnproven("blocked".into()).text().contains("“blocked”"));
        assert!(unlinked_refusal().ends_with("Nothing was sent."));
        assert_eq!(simulated_refusal(), "Simulated profile: nothing is sent to GitHub.");
    });
    with_language(Language::French, || {
        assert!(Block::SourceWouldBeDeleted.text().contains("Inser ne supprime jamais de branche"));
        assert!(Block::AutoMergeEnabled.text().contains("fusion automatique"));
        assert!(Block::BypassPossible.text().contains("n’utilise jamais de contournement"));
        assert!(Block::MergeStateUnproven("blocked".into()).text().contains("« blocked »"));
        assert!(unlinked_refusal().ends_with("Rien n’a été envoyé."));
        assert_eq!(simulated_refusal(), "Profil simulé : rien n’est envoyé à GitHub.");
    });
}

// ---------- N1 : base de la PR et pointe de la cible ----------

/// La PR telle que la fiche la lie : la même réponse `pulls/12` que GitHub rend au lien.
fn linked_snapshot(hub: &Shared) -> PrSnapshot {
    let pull = with(hub, |h| h.pull());
    PrSnapshot::from_rest(&pull, "synth-user", NOW).expect("lien lu")
}

#[test]
fn squash_gh_n1_base_avancee_avant_le_recapitulatif_fusion_permise() {
    use super::super::summary_matches_link;
    // PR ouverte sur B0, puis une autre PR fusionnée dans main : la cible passe à B1.
    let hub = hub();
    let gh = forge(&hub);
    let b0 = with(&hub, |h| h.tip().sha.clone());
    let b1 = with(&hub, Hub::advance_base);
    let snapshot = linked_snapshot(&hub);
    let consent = agreed(&gh);
    assert_eq!(snapshot.base_sha.as_deref(), Some(b0.as_str()), "le lien garde la base enregistrée par la PR");
    assert_eq!(consent.base_sha, b1, "le récapitulatif lit la pointe actuelle de main");
    assert!(summary_matches_link(&snapshot, &consent), "même PR, même compte, même tête : le récapitulatif appartient au lien");
    let result = run(&gh, &consent);
    let SquashResult::Merged(receipt) = &result else { panic!("{result:?}") };
    assert_eq!(receipt.base_sha_before, b1, "squash posé sur la pointe relue");
    with(&hub, |h| {
        assert_eq!((h.writes.len(), h.effects), (1, 1));
        assert_eq!(h.tip().parents, vec![b1.clone()]);
    });
}

#[test]
fn squash_gh_n1_base_avancee_apres_le_recapitulatif_nouveau_recapitulatif_motif_exact() {
    use super::super::summary_matches_link;
    // Avant la confirmation : la relecture de `execute` voit la nouvelle pointe.
    let hub = hub();
    let gh = forge(&hub);
    let snapshot = linked_snapshot(&hub);
    let consent = agreed(&gh);
    let b1 = with(&hub, Hub::advance_base);
    assert!(summary_matches_link(&snapshot, &consent));
    let result = run(&gh, &consent);
    let blocks = refused(&result);
    assert_eq!(blocks, &[Block::BaseChanged { consented: consent.base_sha.clone(), current: b1.clone(), base_ref: "main".into() }]);
    assert_eq!(writes(&hub), 0, "rien n'est envoyé");
    let (was, now) = (&consent.base_sha[..7], &b1[..7]);
    with_language(Language::French, || {
        assert_eq!(blocks[0].text(), format!("La branche main a avancé depuis le récapitulatif ({was} → {now}) ; relis-le."));
    });
    with_language(Language::English, || {
        assert_eq!(blocks[0].text(), format!("Branch main moved since the summary ({was} → {now}); review it again."));
    });
    // Un reçu gardé avant que la branche y soit nommée se relit encore, avec un motif exact.
    let kept: Block = serde_json::from_value(json!({"BaseChanged": {"consented": consent.base_sha, "current": b1}})).expect("ancien reçu");
    assert_eq!(kept, Block::BaseChanged { consented: consent.base_sha.clone(), current: b1.clone(), base_ref: String::new() });
    with_language(Language::French, || assert_eq!(kept.text(), format!("La base a avancé depuis le récapitulatif ({was} → {now}) ; relis-le.")));
    with_language(Language::English, || assert_eq!(kept.text(), format!("The base moved since the summary ({was} → {now}); review it again.")));

    // Entre la relecture de `execute` et le PUT : la garde fraîche du transport arrête tout.
    let hub = self::hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    // `agreed` a fait une lecture complète : la cible avance après la dernière lecture de sa
    // branche par la relecture de `execute`, avant la garde relue juste avant le PUT.
    with(&hub, |h| h.advance_base_after_branches = Some(2 * h.branches));
    let result = with_language(Language::French, || run(&gh, &consent));
    let [Block::Unsupported(why)] = refused(&result) else { panic!("{result:?}") };
    assert_eq!(writes(&hub), 0, "aucun PUT");
    assert!(why.starts_with("Rien n’a été envoyé : La branche main a avancé depuis le récapitulatif"), "{why}");
    assert!(why.contains("; relis-le.") && !why.contains("autre dépôt"), "{why}");
    let hub = self::hub();
    let gh = forge(&hub);
    let consent = agreed(&gh);
    // `agreed` a fait une lecture complète : la cible avance après la dernière lecture de sa
    // branche par la relecture de `execute`, avant la garde relue juste avant le PUT.
    with(&hub, |h| h.advance_base_after_branches = Some(2 * h.branches));
    let result = with_language(Language::English, || run(&gh, &consent));
    let [Block::Unsupported(why)] = refused(&result) else { panic!("{result:?}") };
    assert_eq!(writes(&hub), 0, "aucun PUT");
    assert!(why.starts_with("Nothing was sent: Branch main moved since the summary"), "{why}");
    assert!(why.contains("; review it again.") && !why.contains("another repository"), "{why}");
}

#[test]
fn squash_gh_n1_identite_du_recapitulatif_toujours_stricte() {
    use super::super::summary_matches_link;
    let hub = hub();
    let gh = forge(&hub);
    with(&hub, Hub::advance_base);
    let snapshot = linked_snapshot(&hub);
    let consent = agreed(&gh);
    assert!(summary_matches_link(&snapshot, &consent));
    let other = |pr: PrRef| PrSnapshot { url: pr.url(), pr, ..snapshot.clone() };
    for changed in [
        other(PrRef::github("acme", "other", 12).unwrap()),
        other(PrRef::github("someone", "app", 12).unwrap()),
        other(PrRef::github("acme", "app", 13).unwrap()),
        PrSnapshot { account: "other-user".into(), ..snapshot.clone() },
        PrSnapshot { head_sha: sha(9, 'c'), ..snapshot.clone() },
        PrSnapshot { head_ref: "inser/task-b".into(), ..snapshot.clone() },
        PrSnapshot { base_ref: "release".into(), ..snapshot.clone() },
        PrSnapshot { state: "CLOSED".into(), ..snapshot.clone() },
        PrSnapshot { is_draft: true, ..snapshot.clone() },
        PrSnapshot { base_sha: None, ..snapshot.clone() },
    ] {
        assert!(!summary_matches_link(&changed, &consent), "{changed:?}");
    }
    // Session ou profil autres : refus d'identité, avant toute écriture.
    for other in [
        SquashScope::new(&pr(), "synth-user", "task-b", "profil-test").unwrap(),
        SquashScope::new(&pr(), "synth-user", "task-a", "autre-profil").unwrap(),
    ] {
        let result = block_on(execute(&gh, &other, &consent, NOW));
        assert!(refused(&result).contains(&Block::ScopeChanged), "{result:?}");
        with_language(Language::French, || assert_eq!(Block::ScopeChanged.text(), "Ce récapitulatif appartient à un autre dépôt, une autre session ou un autre profil"));
        with_language(Language::English, || assert_eq!(Block::ScopeChanged.text(), "This summary belongs to another repository, session or profile"));
    }
    assert_eq!(writes(&hub), 0);
}

#[test]
fn squash_gh_tete_poussee_entre_le_lien_et_le_recapitulatif_relire_le_lien_motif_exact() {
    use super::super::{summary_link_blocks, summary_matches_link};
    // Le lien lit la PR, puis de nouveaux commits sont poussés avant le récapitulatif.
    let hub = hub();
    let gh = forge(&hub);
    let snapshot = linked_snapshot(&hub);
    let read = snapshot.head_sha.clone();
    let pushed = with(&hub, Hub::push_head);
    let consent = agreed(&gh);
    assert_eq!(consent.head_sha, pushed);
    assert!(!summary_matches_link(&snapshot, &consent), "la tête du lien n'est plus celle du récapitulatif");
    let blocks = summary_link_blocks(&snapshot, &consent);
    assert_eq!(blocks, vec![Block::LinkHeadMoved { read: read.clone(), current: pushed.clone() }]);
    let (was, now) = (&read[..7], &pushed[..7]);
    with_language(Language::French, || {
        assert_eq!(blocks[0].text(), format!("La tête de la branche a changé depuis la lecture de la PR liée ({was} → {now}) ; relis-la."));
    });
    with_language(Language::English, || {
        assert_eq!(blocks[0].text(), format!("The branch head changed since the linked pull request was read ({was} → {now}); read it again."));
    });
    // Le lien relu porte la nouvelle tête : le récapitulatif lui appartient.
    assert!(summary_matches_link(&linked_snapshot(&hub), &consent));
    assert_eq!(writes(&hub), 0);

    // Une identité différente garde son refus et son texte, même si la tête a aussi changé.
    let other = |pr: PrRef| PrSnapshot { url: pr.url(), pr, ..snapshot.clone() };
    for changed in [
        other(PrRef::github("acme", "other", 12).unwrap()),
        other(PrRef::github("acme", "app", 13).unwrap()),
        PrSnapshot { account: "other-user".into(), ..snapshot.clone() },
        PrSnapshot { head_ref: "inser/task-b".into(), ..snapshot.clone() },
        PrSnapshot { state: "CLOSED".into(), ..snapshot.clone() },
    ] {
        assert_eq!(summary_link_blocks(&changed, &consent), vec![Block::ScopeChanged], "{changed:?}");
    }
}

/// DEV-INS-102 · La tête du lien a changé : des commits ajoutés, ou la branche revenue de force à
/// un commit antérieur. Même détection, même décision, et un motif exact dans les deux cas : il
/// dit que la tête a changé, sans affirmer d'ajout, en français et en anglais.
#[test]
fn squash_gh_tete_du_lien_changee_motif_exact_ajout_ou_retour_force() {
    use super::super::summary_link_blocks;
    // Ajout : le lien lit la PR, puis un commit est poussé.
    let hub = hub();
    let gh = forge(&hub);
    let read = linked_snapshot(&hub);
    let pushed = with(&hub, Hub::push_head);
    let added = summary_link_blocks(&read, &agreed(&gh));
    assert_eq!(added, vec![Block::LinkHeadMoved { read: read.head_sha.clone(), current: pushed.clone() }]);
    // Retour forcé : le lien lit la tête poussée, puis la branche revient de force à son parent.
    let read_after_push = linked_snapshot(&hub);
    let parent = with(&hub, |h| {
        h.source.pop();
        h.source.last().cloned().expect("parent")
    });
    let consent = agreed(&gh);
    assert_eq!(consent.head_sha, parent, "le récapitulatif porte le commit antérieur");
    let forced = summary_link_blocks(&read_after_push, &consent);
    assert_eq!(forced, vec![Block::LinkHeadMoved { read: pushed.clone(), current: parent.clone() }]);
    let cases = [(&added[0], &read.head_sha, &pushed), (&forced[0], &pushed, &parent)];
    for (block, was, now) in cases {
        let (was, now) = (&was[..7], &now[..7]);
        with_language(Language::French, || {
            assert_eq!(block.text(), format!("La tête de la branche a changé depuis la lecture de la PR liée ({was} → {now}) ; relis-la."));
        });
        with_language(Language::English, || {
            assert_eq!(block.text(), format!("The branch head changed since the linked pull request was read ({was} → {now}); read it again."));
        });
    }
    assert_eq!(writes(&hub), 0);
}

/// R1 (GH4) : une tête poussée après la lecture du lien, encore sans aucun statut de CI, sur un
/// dépôt sans contrôle requis. La forge refuse le récapitulatif (« contrôles inconnus ») ; la
/// lecture gardée par [`ObservingForge`] rapproche ce refus du lien : le motif « tête
/// changée » passe d'abord, le refus des contrôles reste, rien n'est écrit.
#[test]
fn squash_gh_r1_tete_poussee_sans_statut_le_motif_du_lien_prime_sur_les_controles_inconnus() {
    use super::super::{ObservingForge, link_blocks_first, observed_link_blocks};
    let hub = hub();
    with(&hub, |h| {
        // Aucune règle de contrôle requis, aucun statut sur la tête : le cas d'un dépôt sans CI.
        h.rules.as_mut().unwrap().retain(|r| r["type"] != "required_status_checks");
        h.check = None;
    });
    let snapshot = linked_snapshot(&hub);
    let read = snapshot.head_sha.clone();
    let pushed = with(&hub, Hub::push_head);
    let observing = ObservingForge::new(Arc::new(forge(&hub)));
    assert!(observing.last_view().is_none(), "rien lu avant la lecture");
    let view = block_on(observing.observe(&scope())).expect("lecture");
    let refused = preview(&scope(), &view, &observing.capabilities(), None).expect_err("refus de la forge");
    assert_eq!(refused, vec![Block::ChecksUnknown], "refus de la forge inchangé");
    let seen = observing.last_view().expect("lecture gardée");
    assert_eq!(seen, view, "la lecture gardée est celle rendue");
    let moved = Block::LinkHeadMoved { read: read.clone(), current: pushed.clone() };
    assert_eq!(observed_link_blocks(&snapshot, &seen), vec![moved.clone()]);
    let blocks = link_blocks_first(observed_link_blocks(&snapshot, &seen), refused.clone());
    assert_eq!(blocks, vec![moved.clone(), Block::ChecksUnknown], "le motif du lien prime, les contrôles inconnus restent");
    let (was, now) = (&read[..7], &pushed[..7]);
    with_language(Language::French, || {
        let texts: Vec<String> = blocks.iter().map(Block::text).collect();
        assert_eq!(texts, [format!("La tête de la branche a changé depuis la lecture de la PR liée ({was} → {now}) ; relis-la."), "Les contrôles requis sont inconnus".to_string()]);
    });
    with_language(Language::English, || {
        let texts: Vec<String> = blocks.iter().map(Block::text).collect();
        assert_eq!(texts, [format!("The branch head changed since the linked pull request was read ({was} → {now}); read it again."), "Required checks are unknown".to_string()]);
    });
    // Le lien relu porte la nouvelle tête : seul le refus de la forge reste.
    assert!(observed_link_blocks(&linked_snapshot(&hub), &seen).is_empty());
    assert_eq!(link_blocks_first(observed_link_blocks(&linked_snapshot(&hub), &seen), refused.clone()), vec![Block::ChecksUnknown]);
    // Une identité différente garde son refus, même si la tête a aussi changé.
    let other = |pr: PrRef| PrSnapshot { url: pr.url(), pr, ..snapshot.clone() };
    for changed in [
        other(PrRef::github("acme", "other", 12).unwrap()),
        other(PrRef::github("acme", "app", 13).unwrap()),
        PrSnapshot { head_ref: "inser/task-b".into(), ..snapshot.clone() },
        PrSnapshot { base_sha: None, ..snapshot.clone() },
    ] {
        assert_eq!(observed_link_blocks(&changed, &seen), vec![Block::ScopeChanged], "{changed:?}");
    }
    // Un doublon n'est pas répété.
    assert_eq!(link_blocks_first(vec![Block::ScopeChanged], vec![Block::ScopeChanged, Block::ChecksUnknown]), vec![Block::ScopeChanged, Block::ChecksUnknown]);
    // Une lecture en échec n'est pas gardée.
    with(&hub, |h| h.gql_errors = true);
    assert!(block_on(observing.observe(&scope())).is_err());
    assert!(observing.last_view().is_none(), "une lecture en échec efface la précédente");
    assert_eq!(writes(&hub), 0, "rien n'est envoyé");
}

/// Un titre de PR de `chars` caractères : mots longs, accents et texte de droite à gauche.
fn long_pr_title(chars: usize) -> String {
    let mut title = "Corriger le récapitulatif — مرحبا بالعالم — ".to_string();
    while title.chars().count() < chars {
        title.push_str("motlong ");
    }
    let title: String = title.chars().take(chars - 1).collect();
    format!("{title}z")
}

/// AC-66.2 · Un titre de PR de 300 caractères, puis un titre de squash à la borne d'Inser
/// (1 024, « (#12) » compris) : admis, montré et envoyé à l'identique, sans ellipse.
#[test]
fn us66_titre_de_300_caracteres_admis_montre_et_envoye_a_l_identique() {
    for chars in [300, TITLE_CHARS - " (#12)".len()] {
        let hub = hub();
        let title = long_pr_title(chars);
        with(&hub, |h| h.title = title.clone());
        let gh = forge(&hub);
        let consent = agreed(&gh);
        let expected = format!("{title} (#12)");
        assert_eq!(consent.message.title, expected, "{chars} : montré entier");
        assert!(!consent.message.title.contains('…'));
        let result = run(&gh, &consent);
        assert!(matches!(result, SquashResult::Merged(_)), "{chars} : {result:?}");
        with(&hub, |h| {
            assert_eq!(h.writes.len(), 1);
            let body: Value = serde_json::from_slice(&h.writes[0].1).unwrap();
            assert_eq!(body["commit_title"].as_str(), Some(expected.as_str()), "{chars} : envoyé tel que montré");
            assert_eq!(h.tip().message, format!("{expected}\n\nTrois commits relus"));
        });
    }
    assert_eq!(long_pr_title(300).chars().count(), 300);
    assert_eq!(format!("{} (#12)", long_pr_title(TITLE_CHARS - 6)).chars().count(), TITLE_CHARS);
    assert_eq!(TITLE_CHARS, 1_024);
}

/// AC-66.2 · Au-delà de la borne, un refus explicite avec la longueur et la borne, en anglais
/// et en français ; jamais de titre coupé, jamais d'écriture. Un titre relu trop long aussi.
#[test]
fn us66_titre_au_dela_de_la_borne_refuse_explicitement_jamais_coupe() {
    let hub = hub();
    let title = long_pr_title(TITLE_CHARS - 5);
    with(&hub, |h| h.title = title.clone());
    let gh = forge(&hub);
    let view = block_on(gh.observe(&scope())).expect("lecture");
    let too_long = Block::TitleTooLong { chars: TITLE_CHARS + 1, max: TITLE_CHARS };
    let blocks = preview(&scope(), &view, &gh.capabilities(), None).unwrap_err();
    assert_eq!(blocks, vec![too_long.clone()]);
    with_language(Language::English, || {
        assert_eq!(too_long.text(), "The squash title has 1025 characters, over Inser’s limit of 1024. Shorten the pull request title.");
    });
    with_language(Language::French, || {
        assert_eq!(too_long.text(), "Le titre du squash compte 1025 caractères, au-delà de la borne d’Inser (1024). Raccourcis le titre de la pull request.");
    });
    // Le titre lu n'est pas coupé : il garde sa longueur, sans ellipse.
    let checked = view.clone().checked().unwrap();
    assert_eq!(checked.message.title, format!("{title} (#12)"));
    // Un titre relu au-delà de la borne : même refus.
    let edited = SquashMessage { title: "é".repeat(TITLE_CHARS + 40), body: String::new(), configurable: true };
    let blocks = preview(&scope(), &view, &gh.capabilities(), Some(&edited)).unwrap_err();
    assert_eq!(blocks, vec![Block::TitleTooLong { chars: TITLE_CHARS + 40, max: TITLE_CHARS }]);
    // Vide : le refus existant ne change pas, et ne parle plus de longueur.
    let empty = SquashMessage { title: " \n\t ".into(), body: String::new(), configurable: true };
    assert_eq!(preview(&scope(), &view, &gh.capabilities(), Some(&empty)).unwrap_err(), vec![Block::MessageInvalid]);
    with_language(Language::English, || assert_eq!(Block::MessageInvalid.text(), "The squash title is empty"));
    with_language(Language::French, || assert_eq!(Block::MessageInvalid.text(), "Le titre du squash est vide"));
    assert_eq!(writes(&hub), 0);
    untouched(&hub);
}

/// Un corps au-delà de [`BODY_CHARS`] est refusé avec son propre motif, qui n'accuse pas le
/// titre ; un corps à la limite passe.
#[test]
fn us66_corps_trop_long_motif_du_corps_pas_du_titre() {
    let hub = hub();
    with(&hub, |h| h.body = "c".repeat(BODY_CHARS + 1));
    let gh = forge(&hub);
    let view = block_on(gh.observe(&scope())).expect("lecture");
    let too_long = Block::BodyTooLong { max: BODY_CHARS };
    assert_eq!(preview(&scope(), &view, &gh.capabilities(), None).unwrap_err(), vec![too_long.clone()]);
    with_language(Language::English, || {
        assert_eq!(too_long.text(), "The squash message is over Inser’s limit of 4000 characters. Shorten the pull request description.");
    });
    with_language(Language::French, || {
        assert_eq!(too_long.text(), "Le message du squash dépasse la borne d’Inser (4000 caractères). Raccourcis la description de la pull request.");
    });
    let edited = SquashMessage { title: "Titre".into(), body: "c".repeat(BODY_CHARS + 1), configurable: true };
    assert_eq!(preview(&scope(), &view, &gh.capabilities(), Some(&edited)).unwrap_err(), vec![too_long]);
    let edited = SquashMessage { title: "Titre".into(), body: "c".repeat(BODY_CHARS), configurable: true };
    assert!(preview(&scope(), &view, &gh.capabilities(), Some(&edited)).is_ok());
    assert_eq!(writes(&hub), 0);
}

/// AC-66.2 · GitHub refuse le titre à la fusion (une limite qui lui est propre) : son refus est
/// montré nettoyé, une seule écriture, aucun nouvel essai avec un titre modifié.
#[test]
fn us66_refus_de_la_forge_sur_le_titre_une_seule_ecriture_sans_nouvel_essai() {
    let cases = [
        (Language::English, "GitHub refused: invalid request (Validation Failed: commit_title is too long)"),
        (Language::French, "GitHub refuse : demande invalide (Validation Failed: commit_title is too long)"),
    ];
    for (language, expected) in cases {
        let hub = hub();
        let title = long_pr_title(300);
        with(&hub, |h| {
            h.title = title.clone();
            h.put_answer = Some((422, "Validation Failed: commit_title is too long".into()));
        });
        let gh = forge(&hub);
        let consent = agreed(&gh);
        let result = with_language(language, || run(&gh, &consent));
        let blocks = refused(&result);
        assert!(matches!(blocks, [Block::Forge(ForgeRefusal::Other(_))]), "{blocks:?}");
        assert_eq!(with_language(language, || blocks[0].text()), expected);
        assert!(!result.merged() && !result.unsettled());
        with(&hub, |h| {
            assert_eq!(h.writes.len(), 1, "aucun nouvel essai");
            let body: Value = serde_json::from_slice(&h.writes[0].1).unwrap();
            assert_eq!(body["commit_title"].as_str(), Some(format!("{title} (#12)").as_str()), "le titre montré");
        });
        untouched(&hub);
        assert!(gh.spent().is_empty(), "refus certain : rien n'est réservé");
    }
}

/// Les autres appelants de `clean_text` ne changent pas : références et règles inconnues
/// coupées avec « … » ; message de refus de GitHub nettoyé et coupé à 200. U+2028 et U+2029 ne
/// sont ni retirés ni remplacés, dans les références comme dans le message.
#[test]
fn us66_autres_textes_nettoyes_inchanges() {
    let reading = hub();
    let gh = forge(&reading);
    let mut view = block_on(gh.observe(&scope())).expect("lecture");
    view.head_ref = format!("{}\u{2028}x", "h".repeat(300));
    view.base_ref = "main\u{2029}b".into();
    view.rules.unknown = vec!["r".repeat(130)];
    view.message = SquashMessage { title: "Ligne A\u{2028}Ligne B\u{2029}fin".into(), body: "un\u{2028}deux\u{2029}trois".into(), configurable: true };
    let checked = view.checked().unwrap();
    assert_eq!(checked.head_ref, format!("{}…", "h".repeat(255)));
    assert_eq!(checked.base_ref, "main\u{2029}b");
    assert_eq!(checked.rules.unknown, vec![format!("{}…", "r".repeat(120))]);
    assert_eq!(checked.message.title, "Ligne A\u{2028}Ligne B\u{2029}fin");
    assert_eq!(checked.message.body, "un\u{2028}deux\u{2029}trois");
    let refusing = hub();
    with(&refusing, |h| h.put_answer = Some((422, format!("\u{202E}{}\n", "m".repeat(250)))));
    let gh = forge(&refusing);
    let consent = agreed(&gh);
    let result = run(&gh, &consent);
    let text = with_language(Language::English, || refused(&result)[0].text());
    assert_eq!(text, format!("GitHub refused: invalid request ({}…)", "m".repeat(200)));
}

// ---------- US66 · relecture légère de la tête ----------

/// Une réponse de `gh api --include` avec ses en-têtes.
fn http_with(code: u16, headers: &[(&str, String)], body: Value) -> ExecOutput {
    let mut out = http(code, body.clone());
    let head: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    out.stdout = format!("HTTP/2.0 {code} X\r\nContent-Type: application/json; charset=utf-8\r\n{head}\r\n{body}").into_bytes();
    out
}

/// `gh` sans réseau : aucune réponse HTTP, un message de connexion et le code 1.
fn offline() -> ExecOutput {
    ExecOutput {
        stdout: Vec::new(),
        stderr: b"error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com\n".to_vec(),
        code: Some(1),
        timed_out: false,
        cancelled: false,
    }
}

fn head_reads(hub: &Shared) -> Vec<Vec<String>> {
    with(hub, |h| h.reads.clone())
}

fn pull_get() -> Vec<String> {
    ["api", "--method", "GET", "--hostname", "github.com", "--include", "repos/acme/app/pulls/12"].map(String::from).to_vec()
}

/// Une seule requête : le GET de la PR, rien d'autre (ni compte, ni règles, ni contrôles, ni
/// GraphQL, ni écriture). La tête lue suit un push.
#[test]
fn us66_relecture_legere_un_seul_get_de_la_pr() {
    let hub = hub();
    let gh = forge(&hub);
    let read = block_on(gh.read_head(&scope())).expect("tête relue");
    let first = with(&hub, |h| h.head());
    assert_eq!(read, HeadRead { head_sha: first.clone(), head_ref: "inser/task-a".into(), base_ref: "main".into(), open: true, draft: false, wait_ms: None });
    assert_eq!(head_reads(&hub), vec![pull_get()], "un seul GET de la PR");
    let pushed = with(&hub, Hub::push_head);
    let again = block_on(gh.read_head(&scope())).expect("tête relue");
    assert_eq!(again.head_sha, pushed);
    assert_ne!(again.head_sha, first);
    assert_eq!(head_reads(&hub), vec![pull_get(), pull_get()]);
    assert_eq!(writes(&hub), 0);
    reads_only_read(&hub);
    // Profil simulé : la lecture est permise, toujours une seule requête.
    let simulated = self::hub();
    let gh = forge_of(&simulated, ForgeProfile::Simulated, None);
    assert!(block_on(gh.read_head(&scope())).is_ok());
    assert_eq!(head_reads(&simulated), vec![pull_get()]);
}

/// L'état et les branches relus : fermée, fusionnée, brouillon, cible changée.
#[test]
fn us66_relecture_legere_etat_et_branches_relus() {
    let hub = hub();
    with(&hub, |h| {
        h.draft = true;
        h.base_ref = "release".into();
    });
    let read = block_on(forge(&hub).read_head(&scope())).expect("lue");
    assert!(read.draft && read.open);
    assert_eq!(read.base_ref, "release");
    with(&hub, |h| h.merged = Some(sha(70, 'd')));
    assert!(!block_on(forge(&hub).read_head(&scope())).expect("lue").open, "fusionnée : plus ouverte");
    with(&hub, |h| {
        h.merged = None;
        h.open = false;
    });
    assert!(!block_on(forge(&hub).read_head(&scope())).expect("lue").open);
}

/// GitHub répond pour une autre PR (autre numéro, autre dépôt) : refus distinct d'une réponse
/// illisible, sans tête, en anglais et en français.
#[test]
fn us66_relecture_legere_identite_differente_refusee() {
    for other in [json!(13), json!(12)] {
        let hub = hub();
        let mut v = with(&hub, |h| h.pull());
        v["number"] = other.clone();
        if other == json!(12) {
            v["base"]["repo"]["owner"]["login"] = json!("autre");
        }
        with(&hub, |h| h.pull_answer = Some(http(200, v)));
        let err = block_on(forge(&hub).read_head(&scope())).expect_err("autre PR");
        assert_eq!(err.wait_ms, None);
        assert!(matches!(err.error, ForgeError::Unavailable(_)), "{err:?}");
        assert_eq!(err.error.reason(), other_pull());
        assert_eq!(with_language(Language::English, other_pull), "GitHub answered for another pull request than this summary");
        assert_eq!(with_language(Language::French, other_pull), "GitHub a répondu pour une autre pull request que ce récapitulatif");
        assert_eq!(head_reads(&hub).len(), 1);
    }
    // Une réponse incomplète (sans tête) n'est pas une autre PR.
    let hub = hub();
    let mut v = with(&hub, |h| h.pull());
    v["head"]["sha"] = json!("abc");
    with(&hub, |h| h.pull_answer = Some(http(200, v)));
    let err = block_on(forge(&hub).read_head(&scope())).expect_err("incomplète");
    assert_eq!(err.error, unexpected());
}

/// 429 avec `Retry-After: 120` : rien n'est lu, l'attente rendue est celle de GitHub, comptée à
/// la réception (relative, en millisecondes).
#[test]
fn us66_relecture_legere_429_retry_after_rend_l_attente() {
    let hub = hub();
    with(&hub, |h| h.pull_answer = Some(http_with(429, &[("Retry-After", "120".into())], json!({"message": "Too Many Requests"}))));
    let err = with_language(Language::English, || block_on(forge(&hub).read_head(&scope()))).expect_err("quota");
    assert_eq!(err.wait_ms, Some(120_000));
    assert_eq!(err.error.reason(), "GitHub read limit reached");
    assert_eq!(head_reads(&hub), vec![pull_get()]);
}

/// 403 de quota (`X-RateLimit-Remaining: 0`, remise à zéro dans 300 s) : l'attente court jusqu'à
/// la remise à zéro, depuis la réception. Un 403 de quota sans échéance attend une minute. Un
/// 403 ordinaire (droits) n'impose aucune attente.
#[test]
fn us66_relecture_legere_403_de_quota_avec_et_sans_echeance() {
    let hub = hub();
    let reset = now_ms() / 1000 + 300;
    with(&hub, |h| {
        h.pull_answer = Some(http_with(
            403,
            &[("X-RateLimit-Remaining", "0".into()), ("X-RateLimit-Reset", reset.to_string())],
            json!({"message": "API rate limit exceeded"}),
        ))
    });
    let err = block_on(forge(&hub).read_head(&scope())).expect_err("quota");
    let wait = err.wait_ms.expect("échéance");
    assert!((298_000..=300_000).contains(&wait), "{wait}");
    let hub = self::hub();
    with(&hub, |h| h.pull_answer = Some(http(403, json!({"message": "You have exceeded a secondary rate limit"}))));
    let err = block_on(forge(&hub).read_head(&scope())).expect_err("quota secondaire");
    assert_eq!(err.wait_ms, Some(LIMIT_WAIT_MS));
    assert_eq!(LIMIT_WAIT_MS, 60_000);
    let hub = self::hub();
    with(&hub, |h| h.pull_answer = Some(http(403, json!({"message": "Resource not accessible by integration"}))));
    let err = block_on(forge(&hub).read_head(&scope())).expect_err("droits");
    assert_eq!(err.wait_ms, None);
    assert!(matches!(err.error, ForgeError::Forbidden(_)));
}

/// Un 200 qui consomme le dernier crédit : la tête est rendue, avec l'attente jusqu'à la remise
/// à zéro.
#[test]
fn us66_relecture_legere_dernier_credit_rend_la_tete_et_l_attente() {
    let hub = hub();
    let v = with(&hub, |h| h.pull());
    let reset = now_ms() / 1000 + 500;
    with(&hub, |h| {
        h.pull_answer = Some(http_with(200, &[("X-RateLimit-Remaining", "0".into()), ("X-RateLimit-Reset", reset.to_string())], v))
    });
    let read = block_on(forge(&hub).read_head(&scope())).expect("lue");
    assert_eq!(read.head_sha, with(&hub, |h| h.head()));
    assert!(read.wait_ms.is_some_and(|w| (498_000..=500_000).contains(&w)), "{:?}", read.wait_ms);
}

/// Réseau coupé : indisponible, sans attente imposée, une seule tentative.
#[test]
fn us66_relecture_legere_reseau_coupe() {
    let hub = hub();
    with(&hub, |h| h.pull_answer = Some(offline()));
    let err = with_language(Language::French, || block_on(forge(&hub).read_head(&scope()))).expect_err("hors ligne");
    assert_eq!(err.wait_ms, None);
    assert!(matches!(err.error, ForgeError::Unavailable(_)));
    assert_eq!(err.error.reason(), "connexion à api.github.com impossible");
    assert_eq!(head_reads(&hub).len(), 1);
    let hub = self::hub();
    with(&hub, |h| h.pull_answer = Some(lost()));
    let err = block_on(forge(&hub).read_head(&scope())).expect_err("délai");
    assert_eq!(err.wait_ms, None);
    assert_eq!(head_reads(&hub).len(), 1);
}

/// Un lien d'une autre PR, ou un hôte autre que github.com : rien ne part.
#[test]
fn us66_relecture_legere_lien_ou_hote_autres_rien_ne_part() {
    let hub = hub();
    let other = LinkedPr { pr: PrRef::github("acme", "app", 13).unwrap(), ..link() };
    let err = block_on(forge_of(&hub, ForgeProfile::Real, Some(other)).read_head(&scope())).expect_err("autre lien");
    assert!(matches!(err.error, ForgeError::Unsupported(_)));
    assert!(head_reads(&hub).is_empty());
}

/// Recette RC57F-A01 (E2) : une coupure réseau se dit, au lieu de « gh : code 1 ». Le texte est
/// celui de gh 2.x ; la sortie d'erreur elle-même n'est jamais recopiée.
#[test]
fn coupure_reseau_nommee() {
    let cut = ExecOutput {
        stdout: vec![],
        stderr: b"error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com\n".to_vec(),
        code: Some(1),
        timed_out: false,
        cancelled: false,
    };
    for (lang, expected) in [(Language::English, "connection to api.github.com failed"), (Language::French, "connexion à api.github.com impossible")] {
        with_language(lang, || match judge(&cut, &Reply::parse(&cut.stdout)) {
            Err(Fail::Unavailable(reason)) => assert_eq!(reason, expected),
            other => panic!("indisponible attendu : {:?}", other.is_ok()),
        });
    }
}
