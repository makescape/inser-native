use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::super::github::{ForgeProfile, GhSquashForge, LinkedPr};
use super::super::{Block, SquashConsent, SquashForge as _, SquashResult, execute, preview, reconcile};
use super::*;
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::forge::glab::GlabTools;
use crate::session_panel::pr_link::LocalForge;

const HOST: &str = "gitlab.exemple.org";

fn tools(host: &str) -> ForgeTools {
    ForgeTools { gh: "gh".into(), git: "git".into(), glab: GlabTools { program: "glab".into(), hosts: vec![host.into()], off: vec![] } }
}

fn id(c: char) -> String {
    c.to_string().repeat(40)
}

struct World {
    head: String,
    status: &'static str,
    draft: bool,
    project: Value,
    commits: usize,
    /// Les tâches du pipeline 9, sur la tête, et du pipeline 8, sur le résultat fusionné. Vide : pas de pipeline.
    jobs: Value,
    result_jobs: Value,
    /// Un pipeline sans aucune tâche, 9 ou 8, dans cet état.
    bare: Option<(u64, &'static str)>,
    /// La liste des tâches du résultat fusionné ne finit pas.
    endless: bool,
    /// Le pipeline que GitLab rattache à la MR, s'il n'est aucun des deux.
    attached: Option<u64>,
    /// Un autre pipeline est lancé pendant la lecture des tâches.
    new_pipeline_while_reading: bool,
    merged: bool,
    puts: Vec<Value>,
    /// Un commit arrive entre les deux lectures de la MR.
    push_while_reading: bool,
    /// Un commit arrive juste avant l'écriture.
    push_before_put: bool,
    lose_reply: bool,
}

struct Double(Mutex<World>);

impl Double {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(World {
            head: id('d'), status: "mergeable", draft: false, merged: false, puts: vec![], push_while_reading: false, push_before_put: false, lose_reply: false, jobs: json!([]), result_jobs: json!([]), bare: None, endless: false,
            commits: 3, attached: None, new_pipeline_while_reading: false,
            project: json!({ "squash_option": "default_off", "merge_method": "merge", "merge_trains_enabled": null }),
        })))
    }
    fn with(self: &Arc<Self>, change: impl FnOnce(&mut World)) -> Arc<Self> {
        change(&mut self.0.lock().unwrap());
        self.clone()
    }
    fn puts(&self) -> Vec<Value> {
        self.0.lock().unwrap().puts.clone()
    }
}

#[async_trait]
impl ForgeRunner for Double {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        let ok = |stdout: String| Ok(ExecOutput { stdout: stdout.into(), code: Some(0), ..Default::default() });
        if args[0] == "config" {
            return ok(match args[2] { "api_host" => HOST, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" }.into());
        }
        let found = |body: Value| ok(format!("HTTP/2.0 200 OK\n\n{body}"));
        let page = |body: Value, more: bool| ok(format!("HTTP/2.0 200 OK\nX-Next-Page: {}\n\n{body}", if more { "2" } else { "" }));
        let mut w = self.0.lock().unwrap();
        let mr = |w: &World| json!({
            "iid": 2, "state": if w.merged { "merged" } else { "opened" }, "title": "Ajoute la médiane", "description": "Corps.", "draft": w.draft, "sha": w.head, "target_branch": "main", "source_branch": "sujet/mediane",
            "source_project_id": 1, "target_project_id": 1, "web_url": format!("https://{HOST}/equipe/outils/app/-/merge_requests/2"), "detailed_merge_status": w.status, "user": { "can_merge": true },
            "merge_when_pipeline_succeeds": false, "squash_commit_sha": w.merged.then(|| id('5')), "merge_commit_sha": (w.merged && w.project["merge_method"] == "merge").then(|| id('6')),
            "head_pipeline": w.attached.or(w.bare.map(|(id, _)| id)).or((w.result_jobs != json!([])).then_some(8)).or((w.jobs != json!([])).then_some(9)).map(|id| json!({ "id": id })), "diff_refs": { "start_sha": id('b') },
        });
        let (path, query) = args.last().unwrap().split_once('?').unwrap_or((args.last().unwrap(), ""));
        let rest = path.strip_prefix("projects/equipe%2Foutils%2Fapp").unwrap_or(path);
        match (args[2], rest) {
            ("GET", "user") => found(json!({ "username": "dev.essai" })),
            ("GET", "") => found(w.project.clone()),
            ("GET", "/merge_requests/2") => found(mr(&w)),
            ("GET", "/merge_requests/2/commits") => {
                if w.push_while_reading {
                    w.head = id('e');
                }
                let at: usize = query.rsplit_once("&page=").map_or(1, |(_, n)| n.parse().unwrap());
                page(json!(vec![json!({}); w.commits.saturating_sub((at - 1) * 100).min(100)]), w.commits > at * 100)
            }
            ("GET", "/merge_requests/2/pipelines") => {
                let listed = |id: u64, sha: &str, kind: &str, jobs: &Value| {
                    let bare = w.bare.filter(|(bare, _)| *bare == id).map(|(_, status)| status);
                    (bare.is_some() || *jobs != json!([])).then(|| json!({
                        "id": id, "sha": sha, "ref": format!("refs/merge-requests/2/{kind}"), "status": bare.unwrap_or("running"), "web_url": format!("https://{HOST}/equipe/outils/app/-/pipelines/{id}"),
                    }))
                };
                found([listed(9, &w.head, "head", &w.jobs), listed(8, &id('c'), "merge", &w.result_jobs)].into_iter().flatten().collect())
            }
            ("GET", "/pipelines/9/jobs") => found(w.jobs.clone()),
            ("GET", "/pipelines/8/jobs") => page(w.result_jobs.clone(), w.endless),
            ("GET", "/pipelines/9/bridges" | "/pipelines/8/bridges") => {
                if w.new_pipeline_while_reading {
                    w.attached = Some(10);
                }
                found(json!([]))
            }
            ("GET", rest) if rest.ends_with("/statuses") => found(json!([])),
            ("GET", "/repository/branches/main") => found(json!({ "name": "main", "commit": { "id": id('b') } })),
            ("GET", "/repository/branches/sujet%2Fmediane") => found(json!({ "name": "sujet/mediane", "commit": { "id": w.head } })),
            // Le squash repose sur l'ancêtre commun, pas sur la pointe de la cible.
            ("GET", rest) if rest.starts_with("/repository/commits/") => found(json!({ "parent_ids": [id('a')] })),
            ("PUT", "/merge_requests/2/merge") => {
                let body: Value = serde_json::from_slice(request.stdin.as_ref().unwrap()).unwrap();
                w.puts.push(body.clone());
                if w.push_before_put {
                    w.head = id('e');
                }
                if body["sha"] != w.head {
                    return Ok(ExecOutput { stdout: "HTTP/2.0 409 Conflict\n\n{\"message\":\"SHA does not match HEAD of source branch\"}".into(), code: Some(1), ..Default::default() });
                }
                w.merged = true;
                if w.lose_reply { Ok(ExecOutput { timed_out: true, ..Default::default() }) } else { found(mr(&w)) }
            }
            other => panic!("{other:?}"),
        }
    }
}

fn scope(host: &str, number: u64) -> SquashScope {
    SquashScope::new(&PrRef::gitlab(host, "equipe/outils/app", number).unwrap(), "dev.essai", "s", "p").unwrap()
}

fn forge(runner: Arc<dyn ForgeRunner>, tools: ForgeTools, scope: &SquashScope, head_ref: &str) -> GhSquashForge {
    let link = LinkedPr { pr: scope.pr.clone(), account: scope.account.clone(), head_owner: None, head_ref: head_ref.into() };
    GhSquashForge::new(runner, tools, ForgeProfile::Real, Some(link))
}

async fn consent(forge: &GhSquashForge, scope: &SquashScope) -> Result<SquashConsent, Vec<Block>> {
    preview(scope, &forge.observe(scope).await.unwrap(), &forge.capabilities(), None)
}

/// AC-106.8 : le reçu nomme les commits créés.
#[tokio::test]
async fn une_fusion_nomme_ses_commits() {
    let scope = scope(HOST, 2);
    for (method, second) in [("merge", Some(id('6'))), ("ff", None)] {
        let double = Double::new().with(|w| w.project["merge_method"] = json!(method));
        let forge = forge(double.clone(), tools(HOST), &scope, "sujet/mediane");
        let consent = consent(&forge, &scope).await.unwrap();
        assert_eq!((consent.adds_merge, consent.commits, consent.message.title.as_str()), (second.is_some(), 3, "Ajoute la médiane (!2)"));
        assert!(consent.intact());
        let SquashResult::Merged(receipt) = execute(&forge, &scope, &consent, 5).await else { panic!() };
        assert_eq!((receipt.merged_commit, receipt.merge_commit, receipt.source_kept), (id('5'), second, true));
        assert_eq!(double.puts(), [json!({ "sha": id('d'), "squash": true, "should_remove_source_branch": false, "squash_commit_message": "Ajoute la médiane (!2)\n\nCorps." })]);
    }
}

/// GitLab a répondu, c'est la MR qui a bougé : le motif ne parle pas de panne, et relire suffit.
#[tokio::test]
async fn un_push_pendant_la_lecture_demande_de_relire() {
    let scope = scope(HOST, 2);
    let double = Double::new().with(|w| w.push_while_reading = true);
    let forge = forge(double.clone(), tools(HOST), &scope, "sujet/mediane");
    let moved = forge.observe(&scope).await.unwrap_err();
    assert_eq!(super::super::read_error(moved).text(), "The merge request changed during the check. Read it again.");
    double.with(|w| w.push_while_reading = false);
    assert_eq!(consent(&forge, &scope).await.unwrap().head_sha, id('e'));
}

/// Le même commit, un autre pipeline : ce qui vient d'être lu n'est plus ce que GitLab rattache à la MR.
#[tokio::test]
async fn un_pipeline_remplace_pendant_la_lecture_demande_de_relire() {
    let scope = scope(HOST, 2);
    let double = Double::new().with(|w| (w.jobs, w.new_pipeline_while_reading) = (tasks("success", false), true));
    let forge = forge(double, tools(HOST), &scope, "sujet/mediane");
    let moved = forge.observe(&scope).await.unwrap_err();
    assert_eq!(moved, ForgeError::Unsupported("The merge request changed during the check. Read it again.".into()));
}

/// Une seule tâche, dans cet état.
fn tasks(status: &str, optional: bool) -> Value {
    json!([{ "id": 1, "name": "t", "status": status, "allow_failure": optional }])
}

/// Le motif de refus, s'il y en a un.
async fn refusal(change: impl FnOnce(&mut World)) -> Vec<Block> {
    let scope = scope(HOST, 2);
    let forge = forge(Double::new().with(change), tools(HOST), &scope, "sujet/mediane");
    consent(&forge, &scope).await.err().unwrap_or_default()
}

/// Un projet peut accepter la fusion sans pipeline réussi : c'est la garde d'Inser qui retient.
#[tokio::test]
async fn le_resultat_fusionne_retient_comme_la_tete() {
    let cases = [
        ("running", false, Some(Block::ChecksPending)), ("un_statut_futur", false, Some(Block::ChecksPending)), ("failed", false, Some(Block::ChecksFailing)),
        ("success", false, None), ("running", true, None),
    ];
    for (status, optional, wanted) in cases {
        let wanted: Vec<Block> = wanted.into_iter().collect();
        assert_eq!(refusal(|w| w.result_jobs = tasks(status, optional)).await, wanted, "sans tâche sur la tête : {status}");
        assert_eq!(refusal(|w| (w.jobs, w.result_jobs) = (tasks("success", false), tasks(status, optional))).await, wanted, "tête verte : {status}");
    }
    assert_eq!(refusal(|w| (w.result_jobs, w.endless) = (tasks("success", false), true)).await, [Block::ChecksUnknown], "une liste coupée ne prouve rien");
}

/// Un `.gitlab-ci.yml` invalide n'a aucune tâche, et GitLab répond quand même `mergeable` : la fusion passait.
#[tokio::test]
async fn un_pipeline_sans_tache_retient_par_son_etat() {
    let cases = [
        ("failed", Some(Block::ChecksFailing)), ("canceled", Some(Block::ChecksFailing)), ("created", Some(Block::ChecksPending)), ("pending", Some(Block::ChecksPending)),
        ("running", Some(Block::ChecksPending)), ("un_statut_futur", Some(Block::ChecksUnknown)), ("success", None), ("skipped", None),
    ];
    for (status, wanted) in cases {
        let wanted: Vec<Block> = wanted.into_iter().collect();
        for id in [9, 8] {
            assert_eq!(refusal(|w| w.bare = Some((id, status))).await, wanted, "pipeline {id} : {status}");
        }
        assert_eq!(refusal(|w| (w.jobs, w.bare) = (tasks("success", false), Some((8, status)))).await, wanted, "tête verte, résultat fusionné : {status}");
    }
}

#[tokio::test]
async fn un_pipeline_annonce_mais_pas_lu_retient() {
    assert_eq!(refusal(|w| w.attached = Some(77)).await, [Block::ChecksUnknown]);
    assert_eq!(refusal(|_| {}).await, [], "sans pipeline, rien à attendre");
}

/// L'accord annonce ce nombre et le scelle : il est exact, ou il n'y a pas d'accord.
#[tokio::test]
async fn l_accord_compte_tous_les_commits() {
    let scope = scope(HOST, 2);
    for count in [1, 100, 101, 250, 1_000] {
        let forge = forge(Double::new().with(|w| w.commits = count), tools(HOST), &scope, "sujet/mediane");
        assert_eq!(consent(&forge, &scope).await.unwrap().commits as usize, count);
    }
    let forge = forge(Double::new().with(|w| w.commits = 1_001), tools(HOST), &scope, "sujet/mediane");
    assert_eq!(forge.observe(&scope).await.unwrap_err(), ForgeError::Unsupported("This merge request has more than 1000 commits. Use GitLab.".into()));
}

/// AC-106.7 : un commit arrive après la dernière relecture, GitLab refuse.
#[tokio::test]
async fn un_push_pendant_l_accord_refuse_la_fusion() {
    let scope = scope(HOST, 2);
    let double = Double::new();
    let forge = forge(double.clone(), tools(HOST), &scope, "sujet/mediane");
    let consent = consent(&forge, &scope).await.unwrap();
    double.with(|w| w.push_before_put = true);
    assert_eq!(execute(&forge, &scope, &consent, 5).await, SquashResult::Refused(vec![Block::Forge(ForgeRefusal::HeadMismatch)]));
    assert_eq!(double.puts().len(), 1);
    // Déjà arrivé : rien ne part.
    let SquashResult::Refused(blocks) = execute(&forge, &scope, &consent, 6).await else { panic!() };
    assert!(blocks.iter().any(|b| matches!(b, Block::HeadChanged { .. })), "{blocks:?}");
    assert_eq!(double.puts().len(), 1);
}

#[tokio::test]
async fn une_reponse_perdue_se_relit_sans_renvoyer() {
    let scope = scope(HOST, 2);
    let double = Double::new().with(|w| w.lose_reply = true);
    let forge = forge(double.clone(), tools(HOST), &scope, "sujet/mediane");
    let consent = consent(&forge, &scope).await.unwrap();
    assert!(matches!(execute(&forge, &scope, &consent, 5).await, SquashResult::ToVerify { .. }));
    let SquashResult::Merged(receipt) = reconcile(&forge, &consent, 6).await else { panic!("le squash est nommé par GitLab") };
    assert_eq!(receipt.merged_commit, id('5'));
    assert_eq!(double.puts().len(), 1);
}

#[tokio::test]
async fn chaque_empechement_donne_son_motif() {
    let scope = scope(HOST, 2);
    let said = |status: &str| merge_status(status).1.to_string();
    let job = |status: &str, optional: bool| json!([{ "id": 1, "name": "t", "status": status, "allow_failure": optional }]);
    type Change = Box<dyn FnOnce(&mut World)>;
    let cases: Vec<(Change, String)> = vec![
        (Box::new(|w| w.status = "discussions_not_resolved"), said("discussions_not_resolved")),
        (Box::new(|w| w.status = "checking"), said("checking")),
        (Box::new(|w| w.status = "un_statut_futur"), said("un_statut_futur")),
        (Box::new(|w| w.project["squash_option"] = json!("never")), Block::SquashForbidden.text()),
        (Box::new(|w| w.project["merge_trains_enabled"] = json!(true)), "This project merges through a train. Use GitLab.".into()),
        (Box::new(|w| { w.draft = true; w.status = "draft_status"; }), Block::Draft.text()),
        (Box::new(move |w| w.jobs = job("failed", false)), Block::ChecksFailing.text()),
        (Box::new(move |w| w.jobs = json!([{ "id": 1, "name": "t", "status": "running", "allow_failure": false }])), Block::ChecksPending.text()),
    ];
    for (change, wanted) in cases {
        let double = Double::new().with(change);
        let forge = forge(double.clone(), tools(HOST), &scope, "sujet/mediane");
        let blocks = consent(&forge, &scope).await.unwrap_err();
        assert_eq!(blocks.iter().map(Block::text).collect::<Vec<_>>(), [wanted]);
    }
    let fine = Double::new().with(|w| w.jobs = json!([{ "id": 1, "name": "t", "status": "failed", "allow_failure": true }]));
    let forge = forge(fine, tools(HOST), &scope, "sujet/mediane");
    assert!(consent(&forge, &scope).await.is_ok(), "un facultatif rouge n'arrête pas");
}

/// Le vrai `glab`. `INSER_GITLAB_PUSH` pousse un commit sur la branche juste avant l'écriture ; une réponse peut se
/// perdre.
struct Hostile {
    push: Option<String>,
    lose: bool,
}

#[async_trait]
impl ForgeRunner for Hostile {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let merging = request.args.last().is_some_and(|p| p.ends_with("/merge"));
        if let Some(branch) = self.push.as_ref().filter(|_| merging) {
            let script = std::env::var("INSER_GITLAB_PUSH").unwrap();
            assert!(std::process::Command::new("/usr/bin/env").args(["python3", &script, branch]).env("PATH", "/opt/homebrew/bin:/usr/bin:/bin").status().unwrap().success());
        }
        let out = LocalForge.exec(request).await?;
        Ok(if merging && self.lose { ExecOutput { timed_out: true, ..Default::default() } } else { out })
    }
}

/// Contre une vraie instance : `INSER_GITLAB_MR` et `INSER_GITLAB_BRANCH`, puis `INSER_GITLAB_MODE` = `push` ou `lost`.
#[tokio::test]
#[ignore = "vraie instance GitLab, fusionne"]
async fn une_vraie_fusion() {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let host = var("INSER_GITLAB_HOST");
    let tools = ForgeTools { glab: GlabTools { hosts: vec![host.clone()], ..GlabTools::local() }, ..tools(&host) };
    let scope = scope(&host, var("INSER_GITLAB_MR").parse().unwrap());
    let branch = var("INSER_GITLAB_BRANCH");
    let hostile = Hostile { push: (var("INSER_GITLAB_MODE") == "push").then(|| branch.clone()), lose: var("INSER_GITLAB_MODE") == "lost" };
    let forge = forge(Arc::new(hostile), tools, &scope, &branch);
    let mut agreed = consent(&forge, &scope).await;
    // GitLab calcule encore l'état d'une MR neuve.
    for _ in 0..10 {
        if agreed.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        agreed = consent(&forge, &scope).await;
    }
    let consent = agreed.unwrap();
    println!("accord : tête {} · deux commits {}", &consent.head_sha[..8], consent.adds_merge);
    let result = execute(&forge, &scope, &consent, 5).await;
    println!("résultat : {result:?}");
    if matches!(result, SquashResult::ToVerify { .. }) {
        println!("relu : {:?}", reconcile(&forge, &consent, 6).await);
    }
}
