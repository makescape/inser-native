use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::json;

use super::*;
use crate::session_panel::forge::glab::GlabTools;
use crate::session_panel::pr_link::LocalForge;

const HOST: &str = "gitlab.exemple.org";

fn tools() -> ForgeTools {
    ForgeTools { gh: "gh".into(), git: "git".into(), glab: GlabTools { program: "glab".into(), hosts: vec![HOST.into(), "gitlab.com".into()], off: vec![] } }
}

fn head() -> String {
    "d".repeat(40)
}

fn target(host: &str) -> CiTarget {
    CiTarget::new(&PrRef::gitlab(host, "equipe/outils/app", 2).unwrap(), "dev.essai", &head()).unwrap()
}

/// Les réponses par chemin, sans le préfixe du projet. Un chemin absent rend une 404.
struct Double {
    host: &'static str,
    answers: BTreeMap<String, Value>,
    /// La MR à partir de sa seconde lecture, si elle a changé.
    then: Option<Value>,
    trace: Option<String>,
    limited: bool,
    asked: Mutex<Vec<String>>,
}

fn mr(sha: &str, pipeline: Option<u64>) -> Value {
    json!({
        "iid": 2, "state": "opened", "target_branch": "main", "sha": sha, "web_url": format!("https://{HOST}/equipe/outils/app/-/merge_requests/2"),
        "diff_refs": { "start_sha": "b".repeat(40) }, "head_pipeline": pipeline.map(|id| json!({ "id": id })),
    })
}

fn job(id: u64, name: &str, status: &str, optional: bool) -> Value {
    json!({ "id": id, "name": name, "status": status, "allow_failure": optional, "stage": "test", "failure_reason": (status == "failed").then_some("script_failure"), "web_url": format!("https://{HOST}/equipe/outils/app/-/jobs/{id}"), "finished_at": "2026-12-30T13:13:46.827Z" })
}

/// Un pipeline du commit courant, avec les champs que GitLab 19.7.0 donne dans la liste d'une MR.
fn pipeline(status: &str, kind: &str, sha: &str) -> Value {
    json!({
        "id": 9, "iid": 6, "project_id": 1, "sha": sha, "ref": format!("refs/merge-requests/2/{kind}"), "status": status, "source": "merge_request_event",
        "created_at": "2026-12-31T09:17:46.120Z", "updated_at": "2026-12-31T09:17:46.120Z", "web_url": format!("https://{HOST}/equipe/outils/app/-/pipelines/9"),
    })
}

impl Double {
    /// Le pipeline 9 du commit courant, avec ces tâches.
    fn new(jobs: Vec<Value>) -> Self {
        let mut answers = BTreeMap::new();
        answers.insert("merge_requests/2".into(), mr(&head(), Some(9)));
        answers.insert("merge_requests/2/pipelines".into(), json!([pipeline("failed", "head", &head())]));
        answers.insert("pipelines/9/statuses".into(), Value::Array(jobs.clone()));
        answers.insert("pipelines/9/jobs".into(), Value::Array(jobs));
        answers.insert("pipelines/9/bridges".into(), json!([]));
        Self { host: HOST, answers, then: None, trace: None, limited: false, asked: Mutex::default() }
    }
    fn traces(&self) -> usize {
        self.asked.lock().unwrap().iter().filter(|a| *a == "graphql").count()
    }
}

#[async_trait]
impl ForgeRunner for Double {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        if args[0] == "config" {
            let value = match args[2] { "api_host" => self.host, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" };
            return Ok(ExecOutput { stdout: value.into(), code: Some(0), ..Default::default() });
        }
        let path = args.last().unwrap();
        self.asked.lock().unwrap().push(path.to_string());
        let short = path.strip_prefix("projects/equipe%2Foutils%2Fapp/").unwrap_or(path);
        let (bare, query) = short.split_once('?').unwrap_or((short, ""));
        let key = match bare.strip_prefix("repository/commits/") {
            Some(_) => format!("pipelines/{}/statuses", query.split(['=', '&']).nth(1).unwrap()),
            None => bare.to_string(),
        };
        let body = match key.as_str() {
            "user" => Some(json!({ "username": "dev.essai" })),
            "graphql" => self.trace.as_ref().map(|t| json!({ "data": { "project": { "job": { "trace": { "htmlSummary": t } } } } })),
            "merge_requests/2" if self.then.is_some() && self.asked.lock().unwrap().iter().filter(|a| a.ends_with("/merge_requests/2")).count() > 1 => self.then.clone(),
            key => self.answers.get(key).cloned(),
        };
        let (code, stdout) = match body {
            _ if self.limited && key != "user" => (1, "HTTP/2.0 429 Too Many Requests\nRetry-After: 60\n\n".into()),
            Some(body) => (0, format!("HTTP/2.0 200 OK\n\n{body}").replace(HOST, self.host)),
            None => (1, "HTTP/2.0 404 Not Found\n\n{\"message\":\"404 Not found\"}".to_string()),
        };
        Ok(ExecOutput { stdout: stdout.into(), code: Some(code), ..Default::default() })
    }
}

async fn observed(double: &Double, logs: bool) -> Observation {
    match read(double, &tools(), &target(double.host), 1, 1_000, logs, &|_| {}).await.outcome {
        CiOutcome::Observed(o) => o,
        other => panic!("{other:?}"),
    }
}

fn summary(o: Observation) -> CiSummary {
    let mut history = CiHistory::new(target(HOST));
    history.apply(&CiReading { target: target(HOST), seq: 1, read_at_ms: 1_000, outcome: CiOutcome::Observed(o), not_before_ms: None });
    history.summary()
}

fn names(list: &[CiCheck]) -> Vec<&str> {
    list.iter().map(|c| c.name.as_str()).collect()
}

/// Les quatre états relevés sur une vraie instance.
#[tokio::test]
async fn un_job_facultatif_ne_bloque_pas() {
    let double = Double::new(vec![job(4, "manuel", "manual", true), job(3, "reussi", "success", false), job(2, "facultatif", "failed", true), job(1, "requis", "failed", false)]);
    let s = summary(observed(&double, false).await);
    assert_eq!((names(&s.blocking), names(&s.failing_optional), names(&s.passed)), (vec!["requis"], vec!["facultatif"], vec!["manuel", "reussi"]));
    assert_eq!((s.verdict, s.merge_ready), (Verdict::Failing, false));
    assert_eq!(s.blocking[0].url, format!("https://{HOST}/equipe/outils/app/-/jobs/1"));

    let green = Double::new(vec![job(2, "facultatif", "failed", true), job(1, "requis", "success", false)]);
    assert!(summary(observed(&green, false).await).merge_ready, "seul un facultatif est rouge");
    let waiting = Double::new(vec![job(1, "accord", "manual", false)]);
    assert_eq!(summary(observed(&waiting, false).await).verdict, Verdict::Pending, "une tâche manuelle obligatoire retient le pipeline");
}

#[tokio::test]
async fn un_ancien_commit_ne_bloque_pas() {
    let mut double = Double::new(vec![job(1, "requis", "success", false)]);
    double.answers.insert("merge_requests/2/pipelines".into(), json!([
        { "id": 9, "sha": head(), "ref": "refs/merge-requests/2/head" }, { "id": 8, "sha": head(), "ref": "refs/merge-requests/2/head" }, { "id": 7, "sha": "a".repeat(40), "ref": "refs/merge-requests/2/head" },
    ]));
    let o = observed(&double, false).await;
    assert_eq!((o.revisions.len(), o.revisions[0].checks.len()), (1, 1));
    assert!(double.asked.lock().unwrap().iter().all(|a| !a.contains("pipelines/8/") && !a.contains("pipelines/7/")));
}

#[tokio::test]
async fn un_resultat_fusionne_n_est_pas_la_tete() {
    let mut double = Double::new(vec![]);
    let merged = "c".repeat(40);
    double.answers.insert("merge_requests/2/pipelines".into(), json!([{ "id": 9, "sha": merged, "ref": "refs/merge-requests/2/merge" }]));
    double.answers.insert("pipelines/9/jobs".into(), json!([job(1, "requis", "success", false)]));
    double.answers.insert("pipelines/9/statuses".into(), json!([]));
    let o = observed(&double, false).await;
    assert_eq!(o.head, head());
    assert_eq!(o.revisions.iter().map(|r| (r.tested, r.sha.clone(), r.checks.len())).collect::<Vec<_>>(), [(Tested::Head, head(), 0), (Tested::Merge, merged.clone(), 1)]);
    // Celui d'une tête passée n'est plus rattaché par GitLab : il ne compte pas.
    double.answers.insert("merge_requests/2".into(), mr(&head(), None));
    assert_eq!(observed(&double, false).await.revisions.len(), 1);
}

/// Le même commit, un autre pipeline : les tâches lues sont celles de l'ancien.
#[tokio::test]
async fn un_pipeline_remplace_pendant_la_lecture_n_est_pas_montre() {
    for (before, after) in [(Some(9), Some(10)), (None, Some(10)), (Some(9), None)] {
        let mut double = Double::new(vec![job(1, "requis", "success", false)]);
        double.answers.insert("merge_requests/2".into(), mr(&head(), before));
        double.then = Some(mr(&head(), after));
        let reading = read(&double, &tools(), &target(HOST), 1, 1_000, false, &|_| {}).await;
        assert_eq!(reading.outcome, CiOutcome::Unavailable("The pipeline changed during the check. Read it again.".into()), "{before:?} {after:?}");
    }
    // Un commit arrivé se dit par la tête, comme avant.
    let mut double = Double::new(vec![job(1, "requis", "success", false)]);
    double.then = Some(mr(&"e".repeat(40), Some(10)));
    assert_eq!(observed(&double, false).await.head, "e".repeat(40));
}

/// Hors des vingt derniers, d'un commit précédent ou d'un train de fusion : GitLab annonce un pipeline, rien ne l'a lu.
#[tokio::test]
async fn un_pipeline_annonce_mais_pas_lu_n_est_pas_une_absence() {
    let listed = |sha: String, r: &str| json!([{ "id": 9, "sha": sha, "ref": r }]);
    let unread = [json!([]), listed("a".repeat(40), "refs/merge-requests/2/head"), listed("c".repeat(40), "refs/merge-requests/2/train"), listed("court".into(), "refs/merge-requests/2/merge")];
    for list in unread {
        let mut double = Double::new(vec![]);
        double.answers.insert("merge_requests/2/pipelines".into(), list.clone());
        let o = observed(&double, false).await;
        assert_eq!((o.revisions.len(), o.revisions[0].checks.len(), o.revisions[0].complete), (1, 0, false), "{list}");
        assert_eq!(summary(o).verdict, Verdict::Unknown);
    }
    let mut none = Double::new(vec![]);
    none.answers.insert("merge_requests/2".into(), mr(&head(), None));
    none.answers.insert("merge_requests/2/pipelines".into(), json!([]));
    assert!(observed(&none, false).await.revisions[0].complete, "aucun pipeline annoncé : la lecture est entière");
}

/// Un `.gitlab-ci.yml` invalide : GitLab garde un pipeline en échec, sans aucune tâche (relevé sur 19.7.0).
#[tokio::test]
async fn un_pipeline_sans_tache_compte_par_son_etat() {
    let read = |status: &str, kind: &str, sha: String| {
        let mut double = Double::new(vec![]);
        double.answers.insert("merge_requests/2/pipelines".into(), json!([pipeline(status, kind, &sha)]));
        futures::executor::block_on(observed(&double, true))
    };
    let failed = summary(read("failed", "head", head()));
    assert_eq!((names(&failed.blocking), failed.verdict), (vec!["pipeline"], Verdict::Failing));
    assert_eq!(failed.blocking[0].url, format!("https://{HOST}/equipe/outils/app/-/pipelines/9"));
    assert_eq!(failed.blocking[0].excerpt.as_deref(), Some("GitLab created no job. Check .gitlab-ci.yml."));
    let canceled = summary(read("canceled", "head", head()));
    assert_eq!((names(&canceled.blocking), canceled.blocking[0].excerpt.as_deref()), (vec!["pipeline"], None), "annulé n'accuse pas le fichier");
    for status in ["created", "waiting_for_resource", "preparing", "waiting_for_callback", "pending", "running", "scheduled", "manual", "canceling"] {
        let s = summary(read(status, "head", head()));
        assert_eq!((names(&s.pending), s.verdict, s.merge_ready), (vec!["pipeline"], Verdict::Pending, false), "{status}");
    }
    for status in ["success", "skipped"] {
        assert!(summary(read(status, "head", head())).merge_ready, "{status}");
    }
    let future = read("un_statut_futur", "head", head());
    assert_eq!((future.revisions[0].checks.len(), future.revisions[0].complete), (0, false), "un état inconnu n'est ni une réussite ni une attente");
    assert_eq!(summary(future).verdict, Verdict::Unknown);
    // Le résultat fusionné, de la même façon.
    let merged = read("failed", "merge", "c".repeat(40));
    assert_eq!(merged.revisions.iter().map(|r| (r.tested, names(&r.checks))).collect::<Vec<_>>(), [(Tested::Head, vec![]), (Tested::Merge, vec!["pipeline"])]);
}

/// Une entrée sans identifiant n'est ni un doublon ni un contrôle : la lecture est incomplète, et le pipeline ne parle
/// pas à sa place. Un statut externe, lui, se lit avec le peu que GitLab en donne depuis toujours.
#[tokio::test]
async fn un_statut_illisible_rend_la_lecture_incomplete() {
    let with = |status: Value| {
        let mut double = Double::new(vec![]);
        double.answers.insert("merge_requests/2/pipelines".into(), json!([pipeline("success", "head", &head())]));
        double.answers.insert("pipelines/9/statuses".into(), json!([status]));
        futures::executor::block_on(observed(&double, false))
    };
    let o = with(json!({ "name": "audit", "status": "failed" }));
    assert_eq!((names(&o.revisions[0].checks), o.revisions[0].complete), (vec![], false));
    assert!(!summary(o).merge_ready);
    let external = |status: &str| with(json!({ "id": 70, "sha": head(), "ref": "sujet/mediane", "name": "audit", "status": status, "target_url": "https://audit.exemple.org/1", "description": null }));
    assert!(summary(external("success")).merge_ready);
    assert_eq!(names(&summary(external("failed")).blocking), ["audit"]);
}

/// Dès qu'une tâche existe, elle seule parle : un facultatif rouge ne retient pas, même si GitLab dit le pipeline en échec.
#[tokio::test]
async fn un_pipeline_avec_une_tache_ne_s_ajoute_pas() {
    let o = observed(&Double::new(vec![job(2, "facultatif", "failed", true)]), false).await;
    assert_eq!(names(&o.revisions[0].checks), ["facultatif"]);
}

#[tokio::test]
async fn un_statut_pose_par_un_autre_outil_compte() {
    let mut double = Double::new(vec![job(1, "requis", "success", false)]);
    let mut other = job(50, "couverture", "failed", false);
    other["web_url"] = json!("https://piege.exemple.org/x");
    double.answers.insert("pipelines/9/statuses".into(), json!([job(1, "requis", "success", false), other]));
    double.answers.insert("pipelines/9/bridges".into(), json!([job(60, "aval", "running", false)]));
    let s = summary(observed(&double, false).await);
    assert_eq!((names(&s.blocking), names(&s.pending)), (vec!["couverture"], vec!["aval"]));
    assert_eq!(s.blocking[0].url, format!("https://{HOST}/equipe/outils/app/-/merge_requests/2/pipelines"), "une adresse étrangère n'est pas montrée");
}

#[tokio::test]
async fn le_journal_garde_la_fin_du_script() {
    let mut double = Double::new(vec![job(101, "requis", "failed", false), job(102, "facultatif", "failed", true)]);
    double.trace = Some(include_str!("trace.html").into());
    let o = observed(&double, true).await;
    let text = o.revisions[0].checks[0].excerpt.clone().unwrap();
    assert!(text.ends_with("AssertionError la médiane d'une liste paire est fausse\n$ exit 1"), "{text}");
    assert!(text.starts_with("[") && text.contains("ligne 30") && !text.contains("Preparing") && !text.contains("Cleaning") && !text.contains('<'), "{text}");
    assert!(text.lines().count() <= LOG_LINES && text.contains("$ echo \"AssertionError"));
    let before = double.traces();
    observed(&double, true).await;
    assert_eq!(double.traces(), before, "le journal d'une tâche finie ne se relit pas");
}

#[test]
fn un_journal_hostile_reste_du_texte() {
    let text = tail("<span>&lt;script&gt;alert(1)&lt;/script&gt; &amp;lt; \u{202e}x\u{1b}[31mrouge</span><br/><span").unwrap();
    assert_eq!(text, "<script>alert(1)</script> &lt; xrouge");
    assert_eq!(tail("<span><br/></span>"), None);
}

#[tokio::test]
async fn deux_instances_ne_partagent_pas_un_journal() {
    for (host, said) in [(HOST, "premier"), ("gitlab.com", "second")] {
        let mut double = Double::new(vec![job(201, "requis", "failed", false)]);
        double.host = host;
        double.trace = Some(format!("<span class=\"js-s-step-script\">{said}</span>"));
        assert_eq!(observed(&double, true).await.revisions[0].checks[0].excerpt.as_deref(), Some(said));
    }
}

#[tokio::test]
async fn le_quota_gitlab_est_respecte() {
    let mut double = Double::new(vec![]);
    double.limited = true;
    let reading = read(&double, &tools(), &target(HOST), 1, 1_000, true, &|_| {}).await;
    assert!(matches!(reading.outcome, CiOutcome::Limited(_)), "{:?}", reading.outcome);
    assert_eq!(reading.not_before_ms, Some(61_000));
    assert_eq!(double.asked.lock().unwrap().len(), 2, "rien n'est redemandé");
}

/// Contre une vraie instance : le pipeline de la MR 2 de `equipe/outils/app`.
#[tokio::test]
#[ignore = "vraie instance GitLab"]
async fn un_vrai_pipeline_se_lit() {
    let host = std::env::var("INSER_GITLAB_HOST").expect("INSER_GITLAB_HOST");
    let tools = ForgeTools { glab: GlabTools { hosts: vec![host.clone()], ..GlabTools::local() }, ..tools() };
    let CiOutcome::Observed(o) = read_with_logs(&LocalForge, &tools, &target(&host), 1, 0, &|_| {}).await.outcome else { panic!() };
    for c in &o.revisions[0].checks {
        println!("{} {:?} requis {:?} {}", c.name, c.outcome, c.required, c.url);
    }
    println!("{}", o.revisions[0].checks.iter().find(|c| c.name == "requis").and_then(|c| c.excerpt.clone()).unwrap_or_default());
}

/// La taille vient du diff, sans compter les en-têtes ni un fichier trop gros pour être rendu.
#[tokio::test]
async fn la_taille_se_lit_dans_le_diff() {
    let mut double = Double::new(vec![]);
    double.answers.insert("merge_requests/2/diffs".into(), json!([
        { "new_path": "a.rs", "diff": "@@ -1,2 +1,3 @@\n un\n-deux\n+DEUX\n+trois\n" },
        { "new_path": "gros.bin", "diff": "", "too_large": true },
    ]));
    let read = |double: &Double| futures::executor::block_on(super::read_size(double, &tools(), &target(HOST), 1));
    assert_eq!(read(&double), Some(PrSize { files: 2, added: 2, removed: 1, rules: false }));
    double.answers.insert("repository/files/REVIEW.md".into(), json!({ "file_name": "REVIEW.md" }));
    assert!(read(&double).unwrap().rules);
}
