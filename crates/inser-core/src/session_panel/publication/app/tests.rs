//! Le parcours entier sans réseau : le vrai `git`, un dépôt distant local et un faux `gh` qui
//! répond d'après ce dépôt. `https://github.com/acme/app.git` n'est qu'un nom : `pushInsteadOf`
//! envoie les push au dépôt local.
#![cfg(unix)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;

use super::super::draft::{JournalLock, LockError};
use super::*;
use crate::backend::local::LocalBackend;
use crate::backend::{Backend, BackendError, CancelToken, ExecOutput, ExecRequest};
use crate::git::deliver::{Delivered, Order, deliver, outline};

const ISOLATED: [(&str, &str); 3] =
    [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_SYSTEM", "/dev/null")];

/// Partagé avec les essais de la fenêtre « Publier ».
const GH: &str = include_str!("gh-double.sh");

/// `git` et `gh` de l'essai, sans la configuration de l'utilisateur.
struct Isolated;

fn isolate(request: &ExecRequest) -> ExecRequest {
    let mut request = request.clone();
    request.env.extend(ISOLATED.map(|(k, v)| (k.into(), v.into())));
    request
}

#[async_trait]
impl ForgeRunner for Isolated {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        LocalBackend.exec(&isolate(request), CancelToken::default()).await
    }
}

#[derive(Default)]
struct Memory(Mutex<HashMap<String, String>>);

impl DraftJournal for Memory {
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

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").current_dir(dir).envs(ISOLATED).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

struct Lab {
    _dir: tempfile::TempDir,
    base: PathBuf,
    app: PathBuf,
    tools: ForgeTools,
    journal: Memory,
}

const REPO: &str = r#"{"full_name":"acme/app","fork":false,"archived":false,"private":true,"visibility":"private","default_branch":"main","permissions":{"push":true,"admin":true}}"#;

impl Lab {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let app = base.join("app");
        git(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        git(&base, &["init", "-q", "-b", "main", "app"]);
        let rewrite = format!("url.{}.pushInsteadOf", base.join("remote.git").display());
        for (key, value) in [
            ("user.name", "Essai"),
            ("user.email", "essai@example.invalid"),
            ("commit.gpgSign", "false"),
            (rewrite.as_str(), "https://github.com/acme/app.git"),
        ] {
            git(&app, &["config", key, value]);
        }
        std::fs::write(app.join("README.md"), "un\n").unwrap();
        git(&app, &["add", "."]);
        git(&app, &["commit", "-qm", "Départ"]);
        git(&app, &["remote", "add", "origin", "https://github.com/acme/app.git"]);
        git(&app, &["push", "-q", "-u", "origin", "main"]);
        let gh = base.join("gh");
        std::fs::write(&gh, GH).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(base.join("repo.json"), REPO).unwrap();
        let tools = ForgeTools { gh: gh.display().to_string(), git: "git".into(), glab: Default::default() };
        Self { _dir: dir, base, app, tools, journal: Memory::default() }
    }

    fn flag(&self, name: &str) {
        std::fs::write(self.base.join(name), "").unwrap();
    }

    fn posts(&self) -> usize {
        std::fs::read_to_string(self.base.join("gh.log")).unwrap_or_default().lines().filter(|l| l.contains("POST")).count()
    }

    async fn forge(&self, branch: Option<&str>) -> Forge {
        read_forge(&Isolated, &self.tools, self.app.clone(), "origin", branch, 1).await
    }

    /// Commit et push du README, comme l'écran les lance.
    async fn ship(&self, text: &str, new: Option<&str>) -> Delivered {
        std::fs::write(self.app.join("README.md"), text).unwrap();
        let backend = crate::git::deliver::tests::isolated();
        let o = outline(&backend, &self.app).await.unwrap();
        let order = Order {
            folder: self.app.clone(),
            branch: o.branch,
            head: o.head,
            new_branch: new.map(String::from),
            changes: o.changes,
            message: "Titre\n\nDétail".into(),
            remote: o.remote,
            seen: o.seen,
        };
        deliver(&backend, &order, &|_| {}).await.unwrap()
    }

    fn wanted(&self, done: &Delivered, repository: Repository) -> Wanted {
        Wanted {
            task_id: "desk-1".into(),
            folder: self.app.clone(),
            remote: "origin".into(),
            branch: done.branch.clone(),
            commit: done.commit.clone(),
            files: 1,
            repository,
            title: "Titre".into(),
            body: "Détail".into(),
            ready: false,
        }
    }
}

fn ready(forge: Forge) -> (Repository, Option<PrSnapshot>) {
    match forge {
        Forge::Ready { repository, pr } => (repository, pr),
        Forge::Unavailable(why) => panic!("{why}"),
    }
}

#[tokio::test]
async fn commit_push_et_brouillon_puis_la_meme_pr_au_reessai() {
    let lab = Lab::new();
    let (repository, pr) = ready(lab.forge(None).await);
    assert_eq!((repository.label().as_str(), repository.default.as_str(), repository.visibility.as_str()), ("acme/app", "main", "private"));
    assert_eq!((repository.account.as_str(), pr), ("essai", None));
    let done = lab.ship("un\ndeux\n", Some("inser/essai")).await;
    let wanted = lab.wanted(&done, repository.clone());
    let DraftOutcome::Created(pr) = open_pull(&Isolated, &lab.tools, &lab.journal, &wanted, 2).await else { panic!("créée") };
    assert_eq!((pr.pr.number, pr.is_draft, pr.head_sha.as_str(), pr.base_ref.as_str()), (7, true, done.commit.as_str(), "main"));
    let sent: serde_json::Value = serde_json::from_slice(&std::fs::read(lab.base.join("post.json")).unwrap()).unwrap();
    assert_eq!(sent, serde_json::json!({"title": "Titre", "body": "Détail", "head": "inser/essai", "base": "main", "draft": true}));
    // Un second clic montre la même PR.
    assert!(matches!(open_pull(&Isolated, &lab.tools, &lab.journal, &wanted, 3).await, DraftOutcome::Found(s) if s.pr.number == 7));
    // Un autre profil, sans journal, non plus.
    assert!(matches!(open_pull(&Isolated, &lab.tools, &Memory::default(), &wanted, 3).await, DraftOutcome::Found(s) if s.pr.number == 7));
    assert_eq!(lab.posts(), 1);
    // Une correction poussée ensuite met la PR à jour, sans en ouvrir une autre.
    assert_eq!(ready(lab.forge(Some("inser/essai")).await).1.unwrap().pr.number, 7);
    let fixed = lab.ship("un\ndeux\ntrois\n", None).await;
    assert_eq!(ready(lab.forge(Some("inser/essai")).await).1.unwrap().head_sha, fixed.commit);
    assert_eq!(lab.posts(), 1);
    // Fusionnée : la lecture le dit, l'écran demandera une nouvelle branche.
    lab.flag("fusionnee");
    assert_eq!(ready(lab.forge(Some("inser/essai")).await).1.unwrap().state, "MERGED");
}

#[tokio::test]
async fn une_reponse_perdue_a_la_creation_se_cherche_avant_tout_nouvel_envoi() {
    let lab = Lab::new();
    let (repository, _) = ready(lab.forge(None).await);
    let done = lab.ship("deux\n", Some("inser/coupure")).await;
    let wanted = lab.wanted(&done, repository);
    lab.flag("coupure");
    let first = open_pull(&Isolated, &lab.tools, &lab.journal, &wanted, 2).await;
    assert!(matches!(&first, DraftOutcome::Created(s) | DraftOutcome::Found(s) if s.pr.number == 7), "{first:?}");
    let again = open_pull(&Isolated, &lab.tools, &lab.journal, &wanted, 3).await;
    assert!(matches!(again, DraftOutcome::Found(s) if s.pr.number == 7));
    assert_eq!(lab.posts(), 1);
}

#[tokio::test]
async fn sans_gh_sans_compte_ou_hors_de_github_la_raison_dit_quoi_faire() {
    let lab = Lab::new();
    let why = |forge: Forge| match forge {
        Forge::Unavailable(why) => why,
        other => panic!("{other:?}"),
    };
    let absent = ForgeTools { gh: lab.base.join("absent").display().to_string(), git: "git".into(), glab: Default::default() };
    assert!(why(read_forge(&Isolated, &absent, lab.app.clone(), "origin", None, 1).await).contains("install GitHub CLI"));
    lab.flag("deconnecte");
    assert!(why(lab.forge(None).await).contains("gh auth login"));
    std::fs::remove_file(lab.base.join("deconnecte")).unwrap();
    std::fs::write(lab.base.join("repo.json"), REPO.replace(r#""push":true"#, r#""push":false"#)).unwrap();
    assert!(why(lab.forge(None).await).contains("cannot write"));
    std::fs::write(lab.base.join("repo.json"), REPO.replace(r#""fork":false"#, r#""fork":true"#)).unwrap();
    assert!(why(lab.forge(None).await).contains("is a fork"));
    git(&lab.app, &["remote", "set-url", "origin", "https://gitlab.exemple.invalid/acme/app.git"]);
    assert!(why(lab.forge(None).await).contains("Install GitLab CLI"));
    git(&lab.app, &["remote", "set-url", "origin", "/srv/depot.git"]);
    assert!(why(lab.forge(None).await).contains("not a github.com repository"));
    assert_eq!(lab.posts(), 0);
}

/// Le dépôt montré n'est plus le même au moment d'ouvrir : la branche reste, aucune PR ne part.
#[tokio::test]
async fn un_depot_devenu_public_n_ouvre_rien() {
    let lab = Lab::new();
    let (repository, _) = ready(lab.forge(None).await);
    let done = lab.ship("deux\n", Some("inser/essai")).await;
    std::fs::write(lab.base.join("repo.json"), REPO.replace("private\",\"default", "public\",\"default")).unwrap();
    let outcome = open_pull(&Isolated, &lab.tools, &lab.journal, &lab.wanted(&done, repository), 2).await;
    assert!(matches!(outcome, DraftOutcome::Changed(_)), "{outcome:?}");
    assert_eq!(lab.posts(), 0);
}

#[test]
fn un_message_colle_se_nettoie() {
    let (title, body) = clean_message(" Corrige\nla\tCI ", "a\r\n\tb\u{7}\n\n");
    assert_eq!((title.as_str(), body.as_str()), ("Corrige la CI", "a\n    b"));
}

/// Le choix de l'utilisateur : la PR s'ouvre prête, ou en brouillon puis passe en prête d'un clic.
#[tokio::test]
async fn brouillon_ou_prete_pour_la_revue() {
    use super::super::ready::{ReadyOutcome, mark_ready};
    let lab = Lab::new();
    let (repository, _) = ready(lab.forge(None).await);
    let done = lab.ship("deux\n", Some("inser/prete")).await;
    let open = Wanted { ready: true, ..lab.wanted(&done, repository.clone()) };
    let outcome = open_pull(&Isolated, &lab.tools, &lab.journal, &open, 2).await;
    assert!(matches!(&outcome, DraftOutcome::Created(s) if !s.is_draft), "{outcome:?}");
    let sent = std::fs::read_to_string(lab.base.join("post.json")).unwrap();
    assert!(sent.contains(r#""draft":false"#), "{sent}");

    let lab = Lab::new();
    let done = lab.ship("deux\n", Some("inser/pret")).await;
    // Un dépôt qui refuse les brouillons dit quoi choisir ; rien n'est créé.
    lab.flag("sans-brouillon");
    let refused = open_pull(&Isolated, &lab.tools, &lab.journal, &lab.wanted(&done, repository.clone()), 2).await;
    assert!(matches!(&refused, DraftOutcome::NotCreated(why) if why.contains("choose “Ready for review”")), "{refused:?}");
    std::fs::remove_file(lab.base.join("sans-brouillon")).unwrap();
    let DraftOutcome::Created(draft) = open_pull(&Isolated, &lab.tools, &lab.journal, &lab.wanted(&done, repository), 3).await else { panic!() };
    assert!(draft.is_draft);
    let mutations = || std::fs::read_to_string(lab.base.join("gh.log")).unwrap().lines().filter(|l| l.contains("graphql")).count();
    // Un autre compte que celui de la fiche : rien ne part.
    let other = PrSnapshot { account: "autre".into(), ..draft.clone() };
    assert!(matches!(mark_ready(&Isolated, &lab.tools, &other, 4).await, ReadyOutcome::Refused(why) if why.contains("account changed")));
    assert_eq!(mutations(), 0);
    lab.flag("interdit");
    assert!(matches!(mark_ready(&Isolated, &lab.tools, &draft, 4).await, ReadyOutcome::Refused(why) if why.contains("does not let essai")));
    std::fs::remove_file(lab.base.join("interdit")).unwrap();
    // La réponse se perd après l'effet : la relecture le dit, et recommencer n'envoie plus rien.
    lab.flag("coupure");
    let read = mark_ready(&Isolated, &lab.tools, &draft, 5).await;
    assert!(matches!(&read, ReadyOutcome::Ready(s) if !s.is_draft && s.pr.number == 7), "{read:?}");
    assert!(matches!(mark_ready(&Isolated, &lab.tools, &draft, 6).await, ReadyOutcome::Ready(_)));
    assert_eq!(mutations(), 2);
    lab.flag("fusionnee");
    assert!(matches!(mark_ready(&Isolated, &lab.tools, &draft, 7).await, ReadyOutcome::Refused(why) if why.contains("no longer open")));
}

/// DEV-INS-313, AC-106.11 : GitLab n'a rien changé à ce que `gh` reçoit pour ouvrir une PR. La fusion
/// (`pr_ci/squash/github/tests.rs`) et les contrôles (`pr_ci/tests.rs`) figent déjà les leurs.
#[tokio::test]
async fn les_commandes_gh_sont_inchangees() {
    use super::super::ready::{ReadyOutcome, mark_ready};
    let lab = Lab::new();
    let said = |commit: &str| {
        let log = std::fs::read_to_string(lab.base.join("gh.log")).unwrap_or_default();
        let _ = std::fs::remove_file(lab.base.join("gh.log"));
        log.lines().map(|line| if commit.is_empty() { line.to_string() } else { line.replace(commit, "COMMIT") }).collect::<Vec<_>>()
    };
    let (repository, _) = ready(lab.forge(None).await);
    let default = said("");
    // Sa propre branche : un autre essai du même programme qui ouvre la sienne au même moment retiendrait celle-ci.
    let done = lab.ship("deux\n", Some("inser/commandes")).await;
    let outcome = open_pull(&Isolated, &lab.tools, &lab.journal, &lab.wanted(&done, repository), 2).await;
    let DraftOutcome::Created(draft) = outcome else { panic!("{outcome:?}") };
    let opened = said(&done.commit);
    assert_eq!(ready(lab.forge(Some("inser/commandes")).await).1.map(|p| p.pr.number), Some(7));
    let branch = said("");
    assert!(matches!(mark_ready(&Isolated, &lab.tools, &draft, 3).await, ReadyOutcome::Ready(_)));
    let marked = said("");
    assert_eq!([default, opened, branch, marked].map(|lines| lines.join("\n")), GH_COMMANDS);
}

/// Lecture du dépôt, ouverture du brouillon, relecture de la branche, passage en prête.
const GH_COMMANDS: [&str; 4] = [
    "api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app",
    "api --method GET --hostname github.com repos/acme/app/compare/main...COMMIT\n\
     api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app\n\
     api --method GET --hostname github.com repos/acme/app/pulls?head=acme%3Amain&state=open&per_page=1\n\
     api --method GET --hostname github.com repos/acme/app/branches/inser/commandes\n\
     api --method GET --hostname github.com repos/acme/app/compare/main...COMMIT\n\
     api --method GET --hostname github.com repos/acme/app/pulls?head=acme%3Ainser%2Fcommandes&state=all&per_page=20\n\
     api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app\n\
     api --method GET --hostname github.com repos/acme/app/pulls?head=acme%3Amain&state=open&per_page=1\n\
     api --method GET --hostname github.com repos/acme/app/branches/inser/commandes\n\
     api --method GET --hostname github.com repos/acme/app/compare/main...COMMIT\n\
     api --method GET --hostname github.com repos/acme/app/pulls?head=acme%3Ainser%2Fcommandes&state=all&per_page=20\n\
     api --method POST --hostname github.com repos/acme/app/pulls --input -\n\
     api --method GET --hostname github.com repos/acme/app/pulls?head=acme%3Ainser%2Fcommandes&state=all&per_page=20\n\
     api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app/pulls/7",
    "api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app\n\
     api --method GET --hostname github.com repos/acme/app/pulls?head=acme%3Ainser%2Fcommandes&state=all&per_page=20\n\
     api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app/pulls/7",
    "api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app/pulls/7\n\
     api --method GET --hostname github.com repos/acme/app/pulls/7\n\
     api graphql --hostname github.com -f query=mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{isDraft}}} -f id=PR_essai7\n\
     api --method GET --hostname github.com user\n\
     api --method GET --hostname github.com repos/acme/app/pulls/7",
];
