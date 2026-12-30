//! AC-15.3 · SC-015 · La seule création du brouillon, sur une forge GitHub simulée en mémoire et un
//! journal en mémoire. Aucune commande réelle, aucun réseau, aucun profil : chaque appel est gardé.

use super::super::super::pr_link::read_only;
use super::super::Reconciled;
use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use crate::session_panel::pr_link::PublishedLink;

const NOW: i64 = 1_800_000_000_000;
const FOLDER: &str = "/synth/worktrees/task-p";
const COMMIT: &str = "c0ffee1234567890c0ffee1234567890c0ffee12";
const BASE: &str = "4f1c2a90d3e7";
const BRANCH: &str = "orcharness/remise";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Post {
    /// Crée la PR et répond.
    Create,
    /// Crée la PR, puis la réponse se perd (délai dépassé).
    CreateLost,
    /// Rien n'est créé et la réponse se perd.
    Lost,
    /// Refus net de GitHub.
    Refuse(&'static str),
    /// Crée une PR prête (non brouillon) : jamais demandé, toujours vérifié.
    CreateReady,
}

struct World {
    account: String,
    remotes: Vec<(&'static str, &'static str)>,
    repo: Value,
    branches: Vec<(String, String)>,
    merge_base: String,
    status: &'static str,
    ahead_by: u64,
    prs: Vec<Value>,
    post: Post,
    down_search: bool,
    calls: Vec<(String, Vec<String>)>,
    posts: Vec<Value>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<World>>);

fn pr_json(number: u64, head_ref: &str, sha: &str, state: &str, draft: bool, base_ref: &str) -> Value {
    let repo = json!({"name": "app", "owner": {"login": "acme"}});
    json!({
        "number": number, "title": format!("PR {number}"),
        "html_url": format!("https://github.com/acme/app/pull/{number}"),
        "state": state, "draft": draft, "merged_at": null,
        "base": {"ref": base_ref, "sha": "b0b0b0b", "repo": repo},
        "head": {"ref": head_ref, "sha": sha, "repo": repo}
    })
}

fn out(code: i32, stdout: &str, stderr: &str) -> ExecOutput {
    ExecOutput { stdout: stdout.into(), stderr: stderr.into(), code: Some(code), timed_out: false, cancelled: false }
}

fn lost() -> ExecOutput {
    ExecOutput { stdout: Vec::new(), stderr: Vec::new(), code: None, timed_out: true, cancelled: false }
}

fn decode(text: &str) -> String {
    let (raw, mut bytes, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < raw.len() {
        if raw[i] == b'%' {
            bytes.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).unwrap()
}

fn world() -> Fake {
    Fake(Arc::new(Mutex::new(World {
        account: "synth-user".into(),
        remotes: vec![("origin", "https://github.com/acme/app.git")],
        repo: json!({"full_name": "acme/app", "fork": false, "archived": false, "private": true,
            "visibility": "private", "default_branch": "main", "permissions": {"push": true, "admin": false}}),
        branches: vec![(BRANCH.into(), COMMIT.into()), ("main".into(), "9999999999999999999999999999999999999999".into())],
        merge_base: format!("{BASE}0000000000000000000000000000"),
        status: "ahead",
        ahead_by: 1,
        prs: Vec::new(),
        post: Post::Create,
        down_search: false,
        calls: Vec::new(),
        posts: Vec::new(),
    })))
}

impl Fake {
    fn with(&self, f: impl FnOnce(&mut World)) -> &Self {
        f(&mut self.0.lock().unwrap());
        self
    }
    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.0.lock().unwrap().calls.clone()
    }
    fn posts(&self) -> Vec<Value> {
        self.0.lock().unwrap().posts.clone()
    }
    fn prs(&self) -> Vec<Value> {
        self.0.lock().unwrap().prs.clone()
    }
    /// Hors de l'unique création admise, toutes les commandes sont des lectures d'US11. Aucune
    /// commande Git autre que `remote -v` : ni commit, ni push, ni branche, ni fichier.
    fn assert_no_other_write(&self) {
        let tools = ForgeTools::default();
        for (program, args) in self.calls() {
            if args.iter().any(|a| a == "POST") {
                assert_eq!(&args[..], ["api", "--method", "POST", "--hostname", "github.com", "repos/acme/app/pulls", "--input", "-"]);
                continue;
            }
            let request = ExecRequest::new(program.clone(), "/").args(args.clone());
            assert_eq!(read_only(&tools, &request), Ok(()), "{args:?}");
            if program == "git" {
                assert_eq!(&args[2..], ["remote", "-v"]);
            }
            assert!(!args.iter().any(|a| ["PATCH", "PUT", "DELETE", "push", "commit", "checkout", "reset", "harness_publish_changes"].contains(&a.as_str())));
        }
    }
}

#[async_trait]
impl ForgeRunner for Fake {
    async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let mut w = self.0.lock().unwrap();
        w.calls.push((r.program.clone(), r.args.clone()));
        let args: Vec<&str> = r.args.iter().map(String::as_str).collect();
        match (r.program.as_str(), args.as_slice()) {
            ("git", ["-C", folder, "remote", "-v"]) if *folder == FOLDER => Ok(out(
                0,
                &w.remotes.iter().map(|(n, u)| format!("{n}\t{u} (fetch)\n{n}\t{u} (push)\n")).collect::<String>(),
                "",
            )),
            ("git", _) => Ok(out(128, "", "fatal: not a git repository")),
            ("gh", ["api", "--method", "POST", "--hostname", "github.com", "repos/acme/app/pulls", "--input", "-"]) => {
                let body: Value = serde_json::from_slice(r.stdin.as_deref().unwrap_or_default()).unwrap();
                w.posts.push(body.clone());
                let number = 41 + w.prs.len() as u64;
                let head = body["head"].as_str().unwrap().to_string();
                let sha = w.branches.iter().find(|(b, _)| *b == head).map(|(_, s)| s.clone()).unwrap();
                let created = pr_json(number, &head, &sha, "open", w.post != Post::CreateReady, body["base"].as_str().unwrap());
                match w.post {
                    Post::Create | Post::CreateReady => {
                        w.prs.push(created.clone());
                        Ok(out(0, &created.to_string(), ""))
                    }
                    Post::CreateLost => {
                        w.prs.push(created);
                        Ok(lost())
                    }
                    Post::Lost => Ok(lost()),
                    Post::Refuse(e) => Ok(out(1, "", e)),
                }
            }
            ("gh", ["api", "--method", "GET", "--hostname", "github.com", endpoint]) => {
                let endpoint = *endpoint;
                if endpoint == "user" {
                    return Ok(out(0, &json!({"login": w.account}).to_string(), ""));
                }
                if endpoint == "repos/acme/app" {
                    return Ok(out(0, &w.repo.to_string(), ""));
                }
                if let Some(name) = endpoint.strip_prefix("repos/acme/app/branches/") {
                    return Ok(match w.branches.iter().find(|(b, _)| b == name) {
                        Some((b, sha)) => out(0, &json!({"name": b, "commit": {"sha": sha}}).to_string(), ""),
                        None => out(1, "", "gh: Branch not found (HTTP 404)"),
                    });
                }
                if let Some(range) = endpoint.strip_prefix("repos/acme/app/compare/") {
                    let (base, head) = range.split_once("...").unwrap();
                    return Ok(if decode(base) == "main" && head == COMMIT {
                        out(0, &json!({"status": w.status, "ahead_by": w.ahead_by, "behind_by": 0,
                            "merge_base_commit": {"sha": w.merge_base}}).to_string(), "")
                    } else {
                        out(1, "", "gh: Not Found (HTTP 404)")
                    });
                }
                if let Some(query) = endpoint.strip_prefix("repos/acme/app/pulls?") {
                    if w.down_search {
                        return Ok(out(1, "", "error connecting to api.github.com"));
                    }
                    let head = decode(query.split('&').find_map(|kv| kv.strip_prefix("head=")).unwrap());
                    let (owner, reference) = head.split_once(':').unwrap();
                    if query.contains("state=open") {
                    assert!(query.contains("per_page=1"));
                    let list: Vec<_> = w.prs.iter()
                        .filter(|p| owner == "acme" && p["head"]["ref"] == reference && p["state"] == "open")
                        .take(1)
                        .collect();
                    return Ok(out(0, &json!(list).to_string(), ""));
                }
                assert!(query.contains("state=all"), "la recherche compte aussi les PR fermées");
                    let list: Vec<Value> = w.prs.iter().filter(|p| owner == "acme" && p["head"]["ref"] == reference).cloned().collect();
                    return Ok(out(0, &Value::Array(list).to_string(), ""));
                }
                if let Some(number) = endpoint.strip_prefix("repos/acme/app/pulls/") {
                    let number: u64 = number.parse().unwrap();
                    return Ok(match w.prs.iter().find(|p| p["number"] == number) {
                        Some(p) => out(0, &p.to_string(), ""),
                        None => out(1, "", "gh: Not Found (HTTP 404)"),
                    });
                }
                Ok(out(1, "", "gh: Not Found (HTTP 404)"))
            }
            (other, _) => Err(BackendError::ProgramNotFound(other.into())),
        }
    }
}

/// Le journal du profil, en mémoire et partagé : il survit au « rechargement » d'un test.
#[derive(Clone, Default)]
struct MemJournal {
    map: Arc<Mutex<HashMap<String, String>>>,
    locked: Arc<Mutex<HashSet<String>>>,
    fail_save: Arc<Mutex<bool>>,
    no_disk: Arc<Mutex<bool>>,
    saves: Arc<Mutex<Vec<DraftState>>>,
}

struct Unlock(Arc<Mutex<HashSet<String>>>, String);

impl Drop for Unlock {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

impl DraftJournal for MemJournal {
    fn lock(&self, key: &str) -> Result<JournalLock, LockError> {
        if *self.no_disk.lock().unwrap() {
            return Err(LockError::Unavailable("no durable storage".into()));
        }
        if !self.locked.lock().unwrap().insert(key.into()) {
            return Err(LockError::Busy);
        }
        Ok(JournalLock::new(Unlock(self.locked.clone(), key.into())))
    }
    fn load(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.map.lock().unwrap().get(key).cloned())
    }
    fn save(&self, key: &str, text: &str) -> Result<(), String> {
        if *self.fail_save.lock().unwrap() {
            return Err("disk full".into());
        }
        let record: DraftRecord = serde_json::from_str(text).unwrap();
        self.saves.lock().unwrap().push(record.state);
        self.map.lock().unwrap().insert(key.into(), text.into());
        Ok(())
    }
}

impl MemJournal {
    fn state(&self, plan: &DraftPlan) -> Option<DraftState> {
        read_record(self, plan).unwrap().map(|r| r.state)
    }
}

fn receipt() -> PublishReceipt {
    PublishReceipt {
        seq: 7,
        ts_ms: NOW - 60_000,
        task_id: "desk-p".into(),
        branch: BRANCH.into(),
        commit: COMMIT.into(),
        base: BASE.into(),
        checkpoint: "aaaaaaa1111".into(),
        remote: "origin".into(),
        files: 2,
        link: PublishedLink::Failed("gh: HTTP 502".into()),
    }
}

fn request() -> DraftRequest {
    DraftRequest {
        folder: Some(FOLDER.into()),
        receipt: receipt(),
        account: "synth-user".into(),
        title: "Remise des exports".into(),
        body: "Brouillon ouvert depuis Inser.".into(),
        ready: false,
    }
}

/// Le verrou de processus vaut pour le couple, quel que soit le test : les tests qui créent
/// passent l'un après l'autre.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn plan(forge: &Fake, request: &DraftRequest) -> Result<DraftPlan, DraftRefusal> {
    futures::executor::block_on(plan_draft(forge, &ForgeTools::default(), request))
}

fn create(forge: &Fake, journal: &MemJournal, request: &DraftRequest, plan: &DraftPlan) -> DraftOutcome {
    futures::executor::block_on(create_draft(forge, &ForgeTools::default(), journal, request, plan, NOW))
}

#[test]
fn l_apercu_relit_destination_compte_visibilite_et_tete_sans_rien_ecrire() {
    let forge = world();
    let p = plan(&forge, &request()).expect("aperçu");
    assert_eq!((p.owner.as_str(), p.repo.as_str(), p.head.as_str(), p.base.as_str()), ("acme", "app", BRANCH, "main"));
    assert_eq!((p.commit.as_str(), p.ahead_by, p.files), (COMMIT, 1, 2));
    assert_eq!((p.account.as_str(), p.visibility.as_str()), ("synth-user", "private"));
    assert_eq!((p.task_id.as_str(), p.receipt_seq), ("desk-p", 7));
    assert_eq!(p.payload(), json!({"title": "Remise des exports", "head": BRANCH, "base": "main", "body": "Brouillon ouvert depuis Inser.", "draft": true}));
    assert_eq!(p.identity(), "github.com/acme/app:orcharness/remise");
    assert_eq!(p.key().len(), 16);
    assert!(forge.posts().is_empty());
    forge.assert_no_other_write();
}

#[test]
fn l_apercu_refuse_tout_ce_qui_sort_du_cas_sur() {
    type Case = (&'static str, fn(&mut World), fn(&mut DraftRequest));
    let none = |_: &mut DraftRequest| {};
    let cases: Vec<Case> = vec![
        ("second dépôt GitHub", |w| w.remotes.push(("upstream", "git@github.com:mother/app.git")), none),
        ("fork", |w| w.repo["fork"] = json!(true), none),
        ("archivé", |w| w.repo["archived"] = json!(true), none),
        ("sans droit d'écriture", |w| w.repo["permissions"]["push"] = json!(false), none),
        ("droits inconnus", |w| { w.repo.as_object_mut().unwrap().remove("permissions"); }, none),
        ("dépôt renommé", |w| w.repo["full_name"] = json!("acme/app-v2"), none),
        ("visibilité inconnue", |w| { let o = w.repo.as_object_mut().unwrap(); o.remove("visibility"); o.remove("private"); }, none),
        ("branche avancée ailleurs", |w| w.branches[0].1 = "deadbeef00000000000000000000000000000000".into(), none),
        ("branche absente", |w| { w.branches.remove(0); }, none),
        ("destination inconnue", |w| w.merge_base = "1111111111111111111111111111111111111111".into(), none),
        ("rien à proposer", |w| w.ahead_by = 0, none),
        ("source en retard", |w| w.status = "behind", none),
        ("source = destination", |w| w.repo["default_branch"] = json!(BRANCH), none),
        ("titre vide", |_| {}, |r| r.title = "   ".into()),
        ("titre avec contrôle", |_| {}, |r| r.title = "a\u{7}b".into()),
        ("corps trop long", |_| {}, |r| r.body = "x".repeat(BODY_MAX + 1)),
        ("commit abrégé", |_| {}, |r| r.receipt.commit = COMMIT[..12].into()),
        ("branche douteuse", |_| {}, |r| r.receipt.branch = "--upload-pack=x".into()),
        ("sans dossier", |_| {}, |r| r.folder = None),
        ("sans compte prouvé", |_| {}, |r| r.account = String::new()),
        ("remote du reçu inconnu", |_| {}, |r| r.receipt.remote = "upstream".into()),
    ];
    for (name, change_world, change_request) in cases {
        let forge = world();
        forge.with(change_world);
        let mut r = request();
        change_request(&mut r);
        let refusal = plan(&forge, &r).expect_err(name);
        assert!(matches!(refusal, DraftRefusal::Unsafe(_)), "{name}: {refusal:?}");
        assert!(forge.posts().is_empty(), "{name}");
        forge.assert_no_other_write();
    }
    // Un doublon, même fermé : retrouver, jamais créer.
    let forge = world();
    forge.with(|w| w.prs.push(pr_json(9, BRANCH, COMMIT, "closed", true, "main")));
    assert_eq!(plan(&forge, &request()), Err(DraftRefusal::Exists(1)));
    // Un autre compte que celui de la preuve.
    let forge = world();
    forge.with(|w| w.account = "other-user".into());
    assert_eq!(plan(&forge, &request()), Err(DraftRefusal::AccountChanged { expected: "synth-user".into(), actual: "other-user".into() }));
    // Une recherche incomplète ne prouve rien.
    let forge = world();
    forge.with(|w| w.down_search = true);
    assert!(matches!(plan(&forge, &request()), Err(DraftRefusal::Unknown(_))));
    assert!(forge.posts().is_empty());
}

/// AC-15.3 · Seule la création part, une fois, et n'est annoncée qu'après relecture.
#[test]
fn ac153_seule_la_creation_part_une_fois_et_est_relue() {
    let _serial = serial();
    let (forge, journal) = (world(), MemJournal::default());
    let r = request();
    let p = plan(&forge, &r).unwrap();
    let outcome = create(&forge, &journal, &r, &p);
    let DraftOutcome::Created(s) = &outcome else { panic!("{outcome:?}") };
    assert_eq!((s.pr.label(), s.is_draft, s.head_sha.as_str(), s.base_ref.as_str()), ("acme/app#41".into(), true, COMMIT, "main"));
    assert_eq!((s.state.as_str(), s.account.as_str(), s.head_ref.as_str()), ("OPEN", "synth-user", BRANCH));
    // Exactement les champs relus, en brouillon.
    assert_eq!(forge.posts(), vec![p.payload()]);
    assert_eq!(journal.state(&p), Some(DraftState::Created));
    // L'intention a atteint le journal avant l'envoi.
    assert_eq!(*journal.saves.lock().unwrap(), vec![DraftState::Sending, DraftState::Created]);
    forge.assert_no_other_write();
    // Un second clic ne renvoie rien : la PR est relue et rendue.
    let again = create(&forge, &journal, &r, &p);
    assert!(matches!(&again, DraftOutcome::Found(s) if s.pr.number == 41), "{again:?}");
    assert_eq!(forge.posts().len(), 1);
    assert_eq!(forge.prs().len(), 1);
}

/// L'aperçu vaut pour l'état vu : tout changement avant le clic n'envoie rien.
#[test]
fn un_changement_entre_apercu_et_clic_n_envoie_rien() {
    let _serial = serial();
    type Change = fn(&mut World);
    let changes: [(&str, Change); 5] = [
        ("visibilité", |w| { w.repo["visibility"] = json!("public"); w.repo["private"] = json!(false); }),
        ("compte", |w| w.account = "other-user".into()),
        ("tête", |w| w.branches[0].1 = "deadbeef00000000000000000000000000000000".into()),
        ("destination", |w| w.repo["default_branch"] = json!("trunk")),
        ("PR apparue", |w| w.prs.push(pr_json(50, BRANCH, COMMIT, "open", true, "main"))),
    ];
    for (name, change) in changes {
        let (forge, journal) = (world(), MemJournal::default());
        let r = request();
        let p = plan(&forge, &r).unwrap();
        forge.with(change);
        let outcome = create(&forge, &journal, &r, &p);
        assert!(matches!(outcome, DraftOutcome::Changed(_)), "{name}: {outcome:?}");
        assert!(forge.posts().is_empty(), "{name}");
        assert_eq!(journal.state(&p), None, "{name}");
    }
    // Le contenu confirmé n'est plus celui de la demande : rien.
    let (forge, journal) = (world(), MemJournal::default());
    let p = plan(&forge, &request()).unwrap();
    let edited = DraftRequest { title: "Autre titre".into(), ..request() };
    assert!(matches!(create(&forge, &journal, &edited, &p), DraftOutcome::Changed(_)));
    // Basculement d'outils (double → réel) entre aperçu et clic : aucun appel.
    let (forge, journal) = (world(), MemJournal::default());
    let mut p = plan(&forge, &request()).unwrap();
    p.tools = ForgeTools { gh: "inser-test:gh".into(), git: "inser-test:git".into(), glab: Default::default() };
    let before = forge.calls().len();
    assert!(matches!(create(&forge, &journal, &request(), &p), DraftOutcome::Refused(_)));
    assert_eq!(forge.calls().len(), before);
    assert!(forge.posts().is_empty());
}

/// SC-015 · Coupure entre l'envoi et la réponse : rien n'est affirmé ni renvoyé. Au rechargement,
/// la reprise cherche la PR du couple avant tout envoi et la retrouve : une branche, un commit,
/// une seule PR vérifiée, en brouillon.
#[test]
fn sc015_une_reponse_perdue_puis_la_reprise_retrouve_l_unique_brouillon() {
    let _serial = serial();
    let (forge, journal) = (world(), MemJournal::default());
    forge.with(|w| w.post = Post::CreateLost);
    let r = request();
    let p = plan(&forge, &r).unwrap();
    // La réponse est perdue et la recherche d'après est indisponible.
    let first = {
        let forge2 = forge.clone();
        let outcome = futures::executor::block_on(async {
            struct DownAfterPost(Fake);
            #[async_trait]
            impl ForgeRunner for DownAfterPost {
                async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
                    let posted = !self.0.posts().is_empty();
                    if posted {
                        self.0.with(|w| w.down_search = true);
                    }
                    self.0.exec(r).await
                }
            }
            create_draft(&DownAfterPost(forge2), &ForgeTools::default(), &journal, &r, &p, NOW).await
        });
        outcome
    };
    assert!(matches!(first, DraftOutcome::Uncertain(_)), "{first:?}");
    assert_eq!(journal.state(&p), Some(DraftState::Sending));
    assert_eq!(forge.posts().len(), 1);
    // Rechargement : la forge répond de nouveau ; le journal a survécu.
    forge.with(|w| {
        w.down_search = false;
        w.post = Post::Create;
    });
    let resumed = create(&forge, &journal, &r, &p);
    let DraftOutcome::Found(s) = &resumed else { panic!("{resumed:?}") };
    assert_eq!((s.pr.number, s.is_draft, s.head_sha.as_str()), (41, true, COMMIT));
    assert_eq!(journal.state(&p), Some(DraftState::Exists));
    // Compteurs d'effets : aucun commit, aucun push, un seul envoi, une seule PR, jamais prête.
    let calls = forge.calls();
    assert_eq!(calls.iter().filter(|(p, _)| p == "git").filter(|(_, a)| !a.ends_with(&["remote".into(), "-v".into()])).count(), 0);
    assert_eq!(forge.posts().len(), 1);
    assert_eq!(forge.prs().len(), 1);
    assert!(forge.prs().iter().all(|p| p["draft"] == json!(true)));
    forge.assert_no_other_write();
    // La lecture de la fiche voit la même unique PR.
    let reconciled = futures::executor::block_on(super::super::reconcile(
        &forge,
        &ForgeTools::default(),
        &super::super::ReconcileRequest { folder: Some(FOLDER.into()), receipt: receipt(), account: None },
        NOW,
    ));
    assert!(matches!(reconciled, Reconciled::Verified { ref snapshot, .. } if snapshot.pr.number == 41 && snapshot.is_draft));
}

/// Après une coupure sans PR, rien n'est renvoyé sans nouvel accord ; le nouvel accord crée une
/// seule PR.
#[test]
fn apres_incident_sans_pr_rien_n_est_renvoye_sans_nouvel_accord() {
    let _serial = serial();
    let (forge, journal) = (world(), MemJournal::default());
    forge.with(|w| w.post = Post::Lost);
    let r = request();
    let p = plan(&forge, &r).unwrap();
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Uncertain(_)));
    assert_eq!(journal.state(&p), Some(DraftState::Sending));
    // La reprise cherche d'abord ; l'absence prouvée ne renvoie rien.
    forge.with(|w| w.post = Post::Create);
    let resumed = create(&forge, &journal, &r, &p);
    assert!(matches!(resumed, DraftOutcome::NotCreated(_)), "{resumed:?}");
    assert_eq!(forge.posts().len(), 1);
    assert_eq!(journal.state(&p), Some(DraftState::Cleared));
    // Nouvel aperçu et nouvel accord : une seule création.
    let p2 = plan(&forge, &r).unwrap();
    assert!(matches!(create(&forge, &journal, &r, &p2), DraftOutcome::Created(_)));
    assert_eq!((forge.posts().len(), forge.prs().len()), (2, 1));
    let record = read_record(&journal, &p2).unwrap().unwrap();
    assert_eq!((record.attempts, record.number, record.state), (2, Some(41), DraftState::Created));
}

#[test]
fn un_refus_net_de_github_n_annonce_aucune_pr() {
    let _serial = serial();
    let (forge, journal) = (world(), MemJournal::default());
    forge.with(|w| w.post = Post::Refuse("gh: Resource not accessible by integration (HTTP 403)"));
    let r = request();
    let p = plan(&forge, &r).unwrap();
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::NotCreated(_)));
    assert_eq!(journal.state(&p), Some(DraftState::NotCreated));
    assert!(forge.prs().is_empty());
    // 422 « existe déjà » : quelqu'un l'a créée entre-temps ; la recherche la retrouve.
    let (forge, journal) = (world(), MemJournal::default());
    let p = plan(&forge, &r).unwrap();
    forge.with(|w| w.post = Post::Refuse("gh: Validation Failed (HTTP 422)"));
    let concurrent = forge.clone();
    struct OtherWindow(Fake);
    #[async_trait]
    impl ForgeRunner for OtherWindow {
        async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
            if r.args.iter().any(|a| a == "POST") {
                self.0.with(|w| w.prs.push(pr_json(77, BRANCH, COMMIT, "open", true, "main")));
            }
            self.0.exec(r).await
        }
    }
    let outcome = futures::executor::block_on(create_draft(&OtherWindow(concurrent), &ForgeTools::default(), &journal, &r, &p, NOW));
    assert!(matches!(&outcome, DraftOutcome::Found(s) if s.pr.number == 77), "{outcome:?}");
    assert_eq!(journal.state(&p), Some(DraftState::Exists));
}

/// Une PR créée mais différente de l'aperçu (prête) n'est jamais annoncée comme le brouillon créé.
#[test]
fn une_pr_differente_de_l_apercu_n_est_pas_un_succes() {
    let _serial = serial();
    let (forge, journal) = (world(), MemJournal::default());
    forge.with(|w| w.post = Post::CreateReady);
    let r = request();
    let p = plan(&forge, &r).unwrap();
    let outcome = create(&forge, &journal, &r, &p);
    assert!(matches!(&outcome, DraftOutcome::Found(s) if !s.is_draft), "{outcome:?}");
    assert_eq!(journal.state(&p), Some(DraftState::Exists));
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Found(_)));
    assert_eq!(forge.posts().len(), 1);
}

#[test]
fn deux_clics_concurrents_un_seul_envoi() {
    let _serial = serial();
    let (forge, journal) = (world(), MemJournal::default());
    let r = request();
    let p = plan(&forge, &r).unwrap();
    // Une autre fenêtre ou un autre processus tient le verrou du couple.
    let held = journal.lock(&p.key()).unwrap();
    let before = forge.calls().len();
    assert_eq!(create(&forge, &journal, &r, &p), DraftOutcome::Busy);
    assert_eq!(forge.calls().len(), before);
    drop(held);
    // Dans le même processus, une création en cours bloque la seconde avant tout appel.
    let held = claim(&p.key()).unwrap();
    assert!(claim(&p.key()).is_none());
    assert_eq!(create(&forge, &journal, &r, &p), DraftOutcome::Busy);
    drop(held);
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Created(_)));
    assert_eq!(forge.posts().len(), 1);
}

#[test]
fn un_journal_illisible_plus_recent_ou_en_echec_bloque_l_envoi() {
    let _serial = serial();
    let r = request();
    for text in ["{", &json!({"version": DRAFT_JOURNAL_VERSION + 1, "identity": "x"}).to_string()] {
        let (forge, journal) = (world(), MemJournal::default());
        let p = plan(&forge, &r).unwrap();
        journal.map.lock().unwrap().insert(p.key(), text.into());
        assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Refused(_)), "{text}");
        assert!(forge.posts().is_empty());
        // Jamais réécrit.
        assert_eq!(journal.map.lock().unwrap().get(&p.key()).map(String::as_str), Some(text));
    }
    // Une autre identité sous la même clé : jamais confondue.
    let (forge, journal) = (world(), MemJournal::default());
    let p = plan(&forge, &r).unwrap();
    let alien = DraftRecord { version: 1, identity: "github.com/x/y:z".into(), task_id: "t".into(), receipt_seq: 1, commit: COMMIT.into(),
        state: DraftState::Cleared, number: None, attempts: 0, updated_ms: 0 };
    journal.map.lock().unwrap().insert(p.key(), serde_json::to_string(&alien).unwrap());
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Refused(_)));
    // Pas de stockage durable : refusé (et non « en cours »), aucun appel.
    let (forge, journal) = (world(), MemJournal::default());
    let p = plan(&forge, &r).unwrap();
    *journal.no_disk.lock().unwrap() = true;
    let before = forge.calls().len();
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Refused(e) if e == "no durable storage"));
    assert_eq!(forge.calls().len(), before);
    // L'intention ne peut pas être écrite : rien ne part.
    let (forge, journal) = (world(), MemJournal::default());
    let p = plan(&forge, &r).unwrap();
    *journal.fail_save.lock().unwrap() = true;
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Refused(_)));
    assert!(forge.posts().is_empty());
    // Trop de tentatives : plus d'envoi.
    let (forge, journal) = (world(), MemJournal::default());
    let p = plan(&forge, &r).unwrap();
    let tired = DraftRecord { identity: p.identity(), state: DraftState::NotCreated, attempts: MAX_ATTEMPTS, ..alien };
    journal.map.lock().unwrap().insert(p.key(), serde_json::to_string(&tired).unwrap());
    assert!(matches!(create(&forge, &journal, &r, &p), DraftOutcome::Refused(_)));
    assert!(forge.posts().is_empty());
}

/// La garde d'écriture n'admet que le brouillon de l'aperçu ; la garde de lecture d'US11 refuse
/// toujours tout envoi.
#[test]
fn la_garde_d_ecriture_n_admet_que_le_brouillon_de_l_apercu() {
    let forge = world();
    let p = plan(&forge, &request()).unwrap();
    let tools = ForgeTools::default();
    let args = ["api", "--method", "POST", "--hostname", "github.com", "repos/acme/app/pulls", "--input", "-"];
    let make = |args: &[&str], body: Value| {
        let mut r = ExecRequest::new("gh", "/").args(args.iter().copied());
        r.stdin = Some(serde_json::to_vec(&body).unwrap());
        r
    };
    assert_eq!(draft_write_only(&tools, &make(&args, p.payload()), &p), Ok(()));
    assert!(read_only(&tools, &make(&args, p.payload())).is_err(), "US11 reste en lecture seule");
    let mut ready = p.payload();
    ready["draft"] = json!(false);
    let mut extra = p.payload();
    extra["maintainer_can_modify"] = json!(true);
    let mut other_head = p.payload();
    other_head["head"] = json!("main");
    for body in [ready, extra, other_head, json!(null)] {
        assert!(draft_write_only(&tools, &make(&args, body.clone()), &p).is_err(), "{body}");
    }
    let mut no_stdin = make(&args, p.payload());
    no_stdin.stdin = None;
    assert!(draft_write_only(&tools, &no_stdin, &p).is_err());
    for bad in [
        &["api", "--method", "POST", "--hostname", "github.com", "repos/other/app/pulls", "--input", "-"][..],
        &["api", "--method", "PATCH", "--hostname", "github.com", "repos/acme/app/pulls/41", "--input", "-"][..],
        &["api", "--method", "POST", "--hostname", "github.example", "repos/acme/app/pulls", "--input", "-"][..],
        &["api", "--method", "POST", "--hostname", "github.com", "repos/acme/app/pulls", "-F", "draft=true"][..],
        &["pr", "create", "--draft"][..],
    ] {
        assert!(draft_write_only(&tools, &make(bad, p.payload()), &p).is_err(), "{bad:?}");
    }
    let git = ExecRequest::new("git", "/").args(["push"]);
    assert!(draft_write_only(&tools, &git, &p).is_err());
}

#[test]
fn us18_publication_attend_la_pile_si_la_destination_devient_une_couche() {
    let _serial = serial();
    let (forge, journal) = (world(), MemJournal::default());
    let r = request();
    let preview = plan(&forge, &r).unwrap();
    // Une PR de main vers stable apparaît après la préparation du brouillon.
    forge.with(|w| w.prs.push(pr_json(77, "main", COMMIT, "open", false, "stable")));
    let out = create(&forge, &journal, &r, &preview);
    assert!(forge.posts().is_empty(), "autorisation de création enfant requise");
    assert!(matches!(out, DraftOutcome::Changed(_)), "{out:?}");
    assert!(matches!(plan(&forge, &r), Err(DraftRefusal::Unsafe(_))));
    forge.with(|w| w.prs[0]["state"] = json!("closed"));
    assert!(plan(&forge, &r).is_ok(), "une ancienne PR fermée depuis main ne bloque pas une publication ordinaire");
}

// ---------- US75 : valeurs littérales pour `gh api` ----------

/// Ce que `gh api` réécrirait dans un chemin (constaté sur gh 2.106.1).
fn rewritten_by_gh(endpoint: &str) -> bool {
    [":owner", ":repo", ":branch", "{owner}", "{repo}", "{branch}"].iter().any(|p| endpoint.contains(p))
}

/// La recherche « la destination est-elle la source d'une couche ? » pour une branche par défaut.
fn stack_search_of(default_branch: &str) -> Vec<String> {
    let forge = world();
    forge.with(|w| w.repo["default_branch"] = json!(default_branch));
    let _ = plan(&forge, &request());
    let calls = forge.calls().into_iter().filter_map(|(_, args)| args.last().cloned());
    calls.filter(|a| a.contains("?head=") && a.contains("state=open")).collect()
}

/// US75 · Pour une branche par défaut ordinaire, GitHub reçoit la même requête qu'avant.
#[test]
fn us75_la_recherche_de_pile_d_une_destination_ordinaire_est_inchangee() {
    let _serial = serial();
    for (base, before) in [
        ("main", "repos/acme/app/pulls?head=acme:main&state=open&per_page=1"),
        ("release/2.0", "repos/acme/app/pulls?head=acme:release%2F2.0&state=open&per_page=1"),
    ] {
        let sent = stack_search_of(base);
        assert_eq!(sent.len(), 1, "{base}: {sent:?}");
        assert_eq!(decode(&sent[0]), decode(before), "{base}");
    }
    // UTF-8 et accolades : destination inconnue, refus avant toute recherche, comme avant.
    for base in ["été", "x{repo}"] {
        assert!(stack_search_of(base).is_empty(), "{base}");
    }
    assert!(plan(&world(), &request()).is_ok());
}

/// US75 · Une branche par défaut nommée `branch`, `owner` ou `repo` part littérale.
#[test]
fn us75_la_recherche_de_pile_d_une_destination_au_nom_piege_reste_litterale() {
    let _serial = serial();
    for base in ["branch", "owner", "repo"] {
        let sent = stack_search_of(base);
        assert_eq!(sent.len(), 1, "{base}: {sent:?}");
        assert!(!rewritten_by_gh(&sent[0]), "{base}: {}", sent[0]);
        assert!(!sent[0].contains([':', '{', '}']), "{base}: {}", sent[0]);
        assert_eq!(sent[0], format!("repos/acme/app/pulls?head=acme%3A{base}&state=open&per_page=1"));
    }
}
