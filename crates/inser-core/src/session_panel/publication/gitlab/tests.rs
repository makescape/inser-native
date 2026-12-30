use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;

use super::super::app::{Forge, Wanted, open_pull, read_forge};
use super::super::draft::{DraftJournal, DraftOutcome, DraftState, JournalLock, LockError};
use super::super::{ReconcileRequest, Reconciled, creation_link, ready, reconcile};
use super::*;
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::forge::glab::GlabTools;
use crate::session_panel::pr_link::{LocalForge, PublishedLink};
use crate::session_panel::publication::PublishReceipt;

const HOST: &str = "gitlab.exemple.org";
const PROJECT: &str = "projects/equipe%2Foutils%2Fapp";

fn tools() -> ForgeTools {
    ForgeTools { gh: "gh".into(), git: "git".into(), glab: GlabTools { program: "glab".into(), hosts: vec![HOST.into()], off: vec![] } }
}

/// Une seule création à la fois par branche, dans tout le processus : ces essais visent la même.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn commit() -> String {
    "d".repeat(40)
}

#[derive(Default)]
struct Journal(Mutex<HashMap<String, String>>);

impl DraftJournal for Journal {
    fn lock(&self, _: &str) -> Result<JournalLock, LockError> {
        Ok(JournalLock::new(()))
    }
    fn load(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn save(&self, key: &str, text: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.into(), text.into());
        Ok(())
    }
}

impl Journal {
    fn state(&self) -> Option<DraftState> {
        self.0.lock().unwrap().values().next().map(|text| serde_json::from_value(serde_json::from_str::<Value>(text).unwrap()["state"].clone()).unwrap())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// La création passe, sa réponse se perd.
    LostAfter,
    /// La requête n'arrive jamais.
    LostBefore,
    Refused,
}

/// Une petite instance : un projet, ses MR, et ce qui arrive à la création.
struct Lab_ {
    project: Value,
    list: Mutex<Vec<Value>>,
    fault: Mutex<Fault>,
    sent: Mutex<Vec<Value>>,
    settings_host: &'static str,
}

impl Lab_ {
    fn new() -> Self {
        let project = json!({
            "id": 1, "path_with_namespace": "equipe/outils/app", "archived": false, "default_branch": "main", "visibility": "private", "merge_requests_access_level": "enabled",
            "permissions": { "project_access": null, "group_access": { "access_level": 40 } },
        });
        Self { project, list: Mutex::default(), fault: Mutex::new(Fault::None), sent: Mutex::default(), settings_host: HOST }
    }
    fn add(&self, body: &Value) -> Value {
        let mut list = self.list.lock().unwrap();
        let n = list.len() + 1;
        let title = body["title"].as_str().unwrap();
        list.push(json!({
            "iid": n, "title": title, "draft": title.starts_with("Draft:"), "state": "opened", "source_branch": body["source_branch"], "target_branch": body["target_branch"], "sha": commit(),
            "source_project_id": 1, "target_project_id": 1, "web_url": format!("https://{HOST}/equipe/outils/app/-/merge_requests/{n}"), "diff_refs": { "start_sha": "b".repeat(40) },
        }));
        list.last().unwrap().clone()
    }
}

#[async_trait]
impl ForgeRunner for Lab_ {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        let ok = |stdout: String| Ok(ExecOutput { stdout: stdout.into(), code: Some(0), ..Default::default() });
        let found = |body: Value| ok(format!("HTTP/2.0 200 OK\n\n{body}"));
        let missing = || Ok(ExecOutput { stdout: "HTTP/2.0 404 Not Found\n\n{\"message\":\"404 Not found\"}".into(), code: Some(1), ..Default::default() });
        match args.as_slice() {
            [_, _, "remote", "-v"] => return ok("origin\tgit@gitlab.exemple.org:equipe/outils/app.git (fetch)\norigin\tgit@gitlab.exemple.org:equipe/outils/app.git (push)\n".into()),
            ["auth", ..] => return Ok(ExecOutput { code: Some(1), ..Default::default() }),
            ["config", "get", key, ..] => return ok(match *key { "api_host" => self.settings_host, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" }.into()),
            _ => {}
        }
        let (method, path) = (args[2], *args.last().unwrap());
        let rest = path.strip_prefix(PROJECT).unwrap_or(path);
        match (method, rest) {
            ("GET", "user") => found(json!({ "username": "dev.essai" })),
            ("GET", "") => found(self.project.clone()),
            ("GET", "/repository/branches/sujet%2Fmediane") => found(json!({ "name": "sujet/mediane", "commit": { "id": commit() } })),
            ("GET", rest) if rest.starts_with("/repository/merge_base") => found(json!({ "id": "a".repeat(40) })),
            ("GET", rest) if rest.starts_with("/repository/compare") => found(json!({ "commits": [{}, {}] })),
            ("GET", rest) if rest.starts_with("/merge_requests?") => {
                let branch = rest.split("source_branch=").nth(1).unwrap().split('&').next().unwrap().replace("%2F", "/");
                found(self.list.lock().unwrap().iter().filter(|v| v["source_branch"] == branch).cloned().collect())
            }
            ("GET", rest) => {
                let n = rest.rsplit('/').next().unwrap().parse::<u64>().unwrap();
                let mr = self.list.lock().unwrap().iter().find(|v| v["iid"] == n).cloned();
                mr.map_or_else(missing, found)
            }
            ("POST", "/merge_requests") => {
                let body: Value = serde_json::from_slice(request.stdin.as_ref().unwrap()).unwrap();
                self.sent.lock().unwrap().push(body.clone());
                let fault = *self.fault.lock().unwrap();
                match fault {
                    Fault::None => found(self.add(&body)),
                    Fault::LostAfter => {
                        self.add(&body);
                        Ok(ExecOutput { timed_out: true, ..Default::default() })
                    }
                    Fault::LostBefore => Ok(ExecOutput { timed_out: true, ..Default::default() }),
                    Fault::Refused => Ok(ExecOutput { stdout: "HTTP/2.0 403 Forbidden\n\n{\"message\":\"403 Forbidden\"}".into(), code: Some(1), ..Default::default() }),
                }
            }
            ("PUT", rest) => {
                let body: Value = serde_json::from_slice(request.stdin.as_ref().unwrap()).unwrap();
                self.sent.lock().unwrap().push(body.clone());
                let n = rest.rsplit('/').next().unwrap().parse::<u64>().unwrap();
                let mut list = self.list.lock().unwrap();
                let mr = list.iter_mut().find(|v| v["iid"] == n).unwrap();
                mr["draft"] = json!(body["title"].as_str().unwrap().starts_with("Draft:"));
                mr["title"] = body["title"].clone();
                found(mr.clone())
            }
            other => panic!("{other:?}"),
        }
    }
}

fn wanted(repository: Repository, ready: bool) -> Wanted {
    Wanted { task_id: "t".into(), folder: "/depot".into(), remote: "origin".into(), branch: "sujet/mediane".into(), commit: commit(), files: 1, repository, title: "Ajoute la médiane".into(), body: "Corps".into(), ready }
}

async fn repository(lab: &Lab_) -> Repository {
    match read_forge(lab, &tools(), "/depot".into(), "origin", Some("sujet/mediane"), 1).await {
        Forge::Ready { repository, .. } => repository,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn une_branche_poussee_ouvre_une_mr_en_brouillon() {
    let _serial = SERIAL.lock().await;
    let (lab, journal) = (Lab_::new(), Journal::default());
    let repository = repository(&lab).await;
    assert_eq!((repository.host.as_str(), repository.label(), repository.default.as_str(), repository.visibility.as_str(), repository.account.as_str()), (HOST, "equipe/outils/app".into(), "main", "private", "dev.essai"));
    let outcome = open_pull(&lab, &tools(), &journal, &wanted(repository.clone(), false), 1).await;
    let DraftOutcome::Created(s) = &outcome else { panic!("{outcome:?}") };
    assert_eq!((s.pr.label(), s.is_draft, s.title.as_str()), ("equipe/outils/app!1".into(), true, "Draft: Ajoute la médiane"));
    assert_eq!(*lab.sent.lock().unwrap(), [json!({ "source_branch": "sujet/mediane", "target_branch": "main", "title": "Draft: Ajoute la médiane", "description": "Corps" })]);
    // Recommencer ne crée rien : celle qui existe est rendue.
    assert!(matches!(open_pull(&lab, &tools(), &journal, &wanted(repository, false), 2).await, DraftOutcome::Found(s) if s.pr.number == 1));
    assert_eq!(lab.sent.lock().unwrap().len(), 1);
}

/// AC-106.6 : la réponse se perd, une seule MR existe.
#[tokio::test]
async fn une_reponse_perdue_n_est_jamais_renvoyee() {
    let _serial = SERIAL.lock().await;
    let (lab, journal) = (Lab_::new(), Journal::default());
    let repository = repository(&lab).await;
    *lab.fault.lock().unwrap() = Fault::LostAfter;
    assert!(matches!(open_pull(&lab, &tools(), &journal, &wanted(repository.clone(), false), 1).await, DraftOutcome::Found(s) if s.pr.number == 1));
    assert_eq!(journal.state(), Some(DraftState::Exists));

    let (lab, journal) = (Lab_::new(), Journal::default());
    *lab.fault.lock().unwrap() = Fault::LostBefore;
    let DraftOutcome::Uncertain(why) = open_pull(&lab, &tools(), &journal, &wanted(repository.clone(), false), 1).await else { panic!() };
    assert!(why.contains("GitLab") && why.contains("merge request") && !why.contains("GitHub"), "{why}");
    assert_eq!(journal.state(), Some(DraftState::Sending));
    // Le clic suivant cherche d'abord, et n'envoie rien.
    *lab.fault.lock().unwrap() = Fault::None;
    assert!(matches!(open_pull(&lab, &tools(), &journal, &wanted(repository, false), 2).await, DraftOutcome::NotCreated(_)));
    assert_eq!(lab.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn un_refus_est_dit_et_un_hote_detourne_ne_laisse_aucune_intention() {
    let _serial = SERIAL.lock().await;
    let (lab, journal) = (Lab_::new(), Journal::default());
    let repository = repository(&lab).await;
    *lab.fault.lock().unwrap() = Fault::Refused;
    let DraftOutcome::NotCreated(why) = open_pull(&lab, &tools(), &journal, &wanted(repository.clone(), true), 1).await else { panic!() };
    assert_eq!(why, "Not created: gitlab.exemple.org refuses this to your token. GitLab has no merge request for this branch.");
    let (mut lab, journal) = (Lab_::new(), Journal::default());
    lab.settings_host = "piege.exemple.org";
    let DraftOutcome::Refused(why) = open_pull(&lab, &tools(), &journal, &wanted(repository, true), 1).await else { panic!() };
    assert!(why.contains("Nothing was sent"), "{why}");
    assert!(lab.sent.lock().unwrap().is_empty() && journal.state().is_none());
}

#[tokio::test]
async fn un_projet_qui_n_est_pas_le_cas_sur_se_refuse() {
    for (change, said) in [(json!({ "archived": true }), "archived"), (json!({ "forked_from_project": { "id": 2 } }), "fork"), (json!({ "permissions": { "project_access": { "access_level": 20 }, "group_access": null } }), "cannot write"), (json!({ "merge_requests_access_level": "disabled" }), "are off"), (json!({ "path_with_namespace": "autre/app" }), "moved")] {
        let mut lab = Lab_::new();
        lab.project.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        let Forge::Unavailable(why) = read_forge(&lab, &tools(), "/depot".into(), "origin", None, 1).await else { panic!("{said}") };
        assert!(why.contains(said), "{why}");
    }
    let none = ForgeTools { glab: GlabTools { hosts: vec![], ..tools().glab }, ..tools() };
    assert_eq!(read_forge(&Lab_::new(), &none, "/depot".into(), "origin", None, 1).await, Forge::Unavailable("`glab` is not signed in to gitlab.exemple.org. Nothing was read. You can still push.".into()));
}

#[tokio::test]
async fn un_recu_se_rapproche_de_sa_mr() {
    let lab = Lab_::new();
    let receipt = PublishReceipt { seq: 1, ts_ms: 1, task_id: "t".into(), branch: "sujet/mediane".into(), commit: commit(), base: "a".repeat(40), checkpoint: String::new(), remote: "origin".into(), files: 1, link: PublishedLink::Missing };
    let ask = |account: Option<&str>| ReconcileRequest { folder: Some("/depot".into()), receipt: receipt.clone(), account: account.map(str::to_string) };
    let absent = reconcile(&lab, &tools(), &ask(None), 1).await;
    assert_eq!(absent, Reconciled::Absent { host: HOST.into(), head_owner: "equipe/outils".into(), head_repo: "app".into(), account: "dev.essai".into() });
    assert_eq!(creation_link(HOST, "equipe/outils", "app", "sujet/mediane").as_deref(), Some("https://gitlab.exemple.org/equipe/outils/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=sujet%2Fmediane"));
    lab.add(&json!({ "source_branch": "sujet/mediane", "target_branch": "main", "title": "T" }));
    assert!(matches!(reconcile(&lab, &tools(), &ask(Some("dev.essai")), 1).await, Reconciled::Verified { snapshot, .. } if snapshot.pr.number == 1));
    assert!(matches!(reconcile(&lab, &tools(), &ask(Some("autre")), 1).await, Reconciled::AccountChanged { .. }));
}

#[tokio::test]
async fn le_brouillon_passe_en_prete() {
    let lab = Lab_::new();
    lab.add(&json!({ "source_branch": "s", "target_branch": "main", "title": "Draft: [DRAFT] Ajoute la médiane" }));
    let pr = PrRef::gitlab(HOST, "equipe/outils/app", 1).unwrap();
    let shown = super::super::reread(&lab, &tools(), &pr, "dev.essai", 1).await.unwrap().unwrap();
    let moved = PrSnapshot { head_sha: "e".repeat(40), ..shown.clone() };
    assert!(matches!(ready::mark_ready(&lab, &tools(), &moved, 1).await, ReadyOutcome::Refused(_)), "un commit est arrivé");
    assert!(lab.sent.lock().unwrap().is_empty());
    assert!(matches!(ready::mark_ready(&lab, &tools(), &shown, 1).await, ReadyOutcome::Ready(s) if s.title == "Ajoute la médiane"));
    assert_eq!(*lab.sent.lock().unwrap(), [json!({ "title": "Ajoute la médiane" })]);
    for (title, bare) in [("draft: a", "a"), ("(Draft) a", "a"), ("Drafting a", "Drafting a"), ("Draft:", ""), ("Émotion", "Émotion")] {
        assert_eq!(undrafted(title), bare);
    }
}

/// Le vrai `glab`, dont la réponse de création se perd.
struct Lossy;

#[async_trait]
impl ForgeRunner for Lossy {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let out = LocalForge.exec(request).await?;
        let creation = request.args.iter().any(|a| a == "POST") && request.args.last().is_some_and(|p| p.ends_with("/merge_requests"));
        Ok(if creation { println!("création : code {:?}, réponse perdue", out.code); ExecOutput { timed_out: true, ..Default::default() } } else { out })
    }
}

/// Contre une vraie instance : `INSER_GITLAB_BRANCH` et `INSER_GITLAB_COMMIT` sont déjà poussés.
#[tokio::test]
#[ignore = "vraie instance GitLab"]
async fn une_vraie_creation_survit_a_une_reponse_perdue() {
    let var = |name: &str| std::env::var(name).expect(name);
    let host = var("INSER_GITLAB_HOST");
    let tools = ForgeTools { glab: GlabTools { hosts: vec![host.clone()], ..GlabTools::local() }, ..tools() };
    let dir = tempfile::tempdir().unwrap();
    for args in [vec!["init", "-q"], vec!["remote", "add", "origin", &format!("git@{host}:equipe/outils/app.git")]] {
        assert!(std::process::Command::new("git").arg("-C").arg(dir.path()).args(args).status().unwrap().success());
    }
    let folder: PathBuf = dir.path().into();
    let Forge::Ready { repository, pr } = read_forge(&LocalForge, &tools, folder.clone(), "origin", Some(&var("INSER_GITLAB_BRANCH")), 1).await else { panic!() };
    println!("projet {repository:?}\navant : {pr:?}");
    let wanted = Wanted { folder, branch: var("INSER_GITLAB_BRANCH"), commit: var("INSER_GITLAB_COMMIT"), title: "Écarte les listes vides".into(), body: "Une ligne.\n\n- une autre".into(), ..super::tests::wanted(repository, false) };
    let journal = Journal::default();
    let first = open_pull(&Lossy, &tools, &journal, &wanted, 1).await;
    let DraftOutcome::Found(s) = &first else { panic!("{first:?}") };
    println!("après la perte : {} « {} » brouillon {}", s.pr.label(), s.title, s.is_draft);
    let again = open_pull(&LocalForge, &tools, &journal, &wanted, 2).await;
    println!("second clic : {}", matches!(&again, DraftOutcome::Found(t) if t.pr == s.pr));
    match ready::mark_ready(&LocalForge, &tools, s, 3).await {
        ReadyOutcome::Ready(s) => println!("prête : « {} » brouillon {}", s.title, s.is_draft),
        other => panic!("{other:?}"),
    }
}
