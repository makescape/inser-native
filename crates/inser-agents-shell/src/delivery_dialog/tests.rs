//! « Publier » de bout en bout : la vraie fenêtre, le vrai `git`, un dépôt distant local et un faux
//! `gh`. Rien ne sort de la machine et la configuration Git de l'utilisateur n'est jamais lue : les
//! essais se rejouent dans un processus enfant à l'environnement vidé.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext};
use inser_agents::harness::core::{HarnessKind, Launched};
use inser_agents::review::delivery::{Tools, ToolsOverride};
use inser_core::backend::local::LocalBackend;
use inser_core::i18n::{Language, with_language};
use inser_core::backend::{BackendError, ExecOutput, ExecRequest};
use inser_core::session_panel::pr_link::{ForgeRunner, ForgeTools, LocalForge};
use inser_core::{Core, Paths};
use inser_ui::core::CoreHandle;

use super::*;
use crate::view::panel_tests::{FIRST, Fixture, SECOND};

const ISOLATED: &str = "INSER_DELIVERY_CHILD";
const GH: &str = include_str!("../../../inser-core/src/session_panel/publication/app/gh-double.sh");
const REPO: &str = r#"{"full_name":"acme/app","fork":false,"archived":false,"private":true,"visibility":"private","default_branch":"main","permissions":{"push":true,"admin":true}}"#;

/// `false` : l'essai vient d'être rejoué avec succès dans l'enfant.
fn in_child(test: &str) -> bool {
    if std::env::var_os(ISOLATED).is_some() {
        return true;
    }
    let home = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", &format!("delivery_dialog::tests::{test}"), "--test-threads=1"]).env_clear();
    for name in ["PATH", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            child.env(name, value);
        }
    }
    let out = child
        .env("HOME", home.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env(ISOLATED, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    false
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

/// Les lectures de la fiche, avec le faux `gh` ; sans `Core`, sur l'exécuteur des essais.
struct Card(PathBuf);

impl ForgeRunner for Card {
    fn exec<'a, 'b, 'c>(
        &'a self,
        request: &'b ExecRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ExecOutput, BackendError>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        let program = if request.program == "gh" { self.0.clone() } else { PathBuf::from(&request.program) };
        let out = std::process::Command::new(program)
            .args(&request.args)
            .current_dir(&request.cwd)
            .envs(request.env.iter().cloned())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let out = ExecOutput { stdout: out.stdout, stderr: out.stderr, code: out.status.code(), timed_out: false, cancelled: false };
        Box::pin(std::future::ready(Ok(out)))
    }
}

struct Env {
    app: Fixture,
    base: PathBuf,
    repo: PathBuf,
    core: Arc<Core>,
    _dir: tempfile::TempDir,
}

impl Env {
    /// La première session travaille dans un projet cloné, sur `main`, avec un fichier modifié, un
    /// nouveau et un `.env`.
    fn new(cx: &mut TestAppContext, bash: bool) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let repo = base.join("app");
        git(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        git(&base, &["init", "-q", "-b", "main", "app"]);
        let rewrite = format!("url.{}.pushInsteadOf", base.join("remote.git").display());
        for (key, value) in [
            ("user.name", "Essai"),
            ("user.email", "essai@example.invalid"),
            ("commit.gpgSign", "false"),
            (rewrite.as_str(), "https://github.com/acme/app.git"),
        ] {
            git(&repo, &["config", key, value]);
        }
        std::fs::write(repo.join("README.md"), "un\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "Départ"]);
        git(&repo, &["remote", "add", "origin", "https://github.com/acme/app.git"]);
        git(&repo, &["push", "-q", "-u", "origin", "main"]);
        std::fs::write(repo.join("README.md"), "deux\n").unwrap();
        std::fs::write(repo.join("neuf.txt"), "neuf\n").unwrap();
        std::fs::write(repo.join(".env"), "JETON=secret\n").unwrap();
        let gh = base.join("gh");
        std::fs::write(&gh, GH).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(base.join("repo.json"), REPO).unwrap();

        let core = Arc::new(Core::new(Paths { data_dir: Some(base.join("roaming")), local_data_dir: Some(base.join("local")) }).unwrap());
        let app = Fixture::new(cx, 1500., 900.);
        let folder = repo.display().to_string();
        let created = folder.clone();
        app.mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
            let events = if params["kind"] == "task.created" && params["taskId"] == FIRST {
                serde_json::json!([{"taskId": FIRST, "seq": 1, "tsMs": 1, "kind": "task.created", "payload": {"repo": created, "inPlace": true}}])
            } else {
                serde_json::json!([])
            };
            Box::pin(async { Ok(events) })
        })));
        // Bash nomme le dossier de la session dans ses changements.
        let place = folder.clone();
        app.mock.set_override("harness_changes", Some(Arc::new(move |_, _| {
            let changes = serde_json::json!({"state": "ready", "repo": place, "base": "", "truncated": false, "files": []});
            Box::pin(async { Ok(changes) })
        })));
        cx.update(|cx| {
            cx.set_global(CoreHandle(core.clone()));
            // Le journal des créations de PR exige un stockage qui survit au redémarrage.
            inser_agents::persist::set_storage(cx, inser_agents::persist::Storage::dir(base.join("stockage")));
            crate::session_panel::delivery::set_forge(cx, Arc::new(Card(gh.clone())));
            let forge = ForgeTools { gh: gh.display().to_string(), git: "git".into(), glab: Default::default() };
            cx.set_global(ToolsOverride(Tools { backend: Arc::new(LocalBackend), runner: Arc::new(LocalForge), forge }));
        });
        app.store.update(cx, |s, cx| {
            if bash {
                (s.bash, s.rpc_protocol) = (true, Some(4));
                s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
            }
            let task = s.tasks.get_mut(FIRST).unwrap();
            (task.repo, task.state) = (folder, inser_agents::harness::TaskState::Idle);
            cx.notify();
        });
        // La fiche était ouverte sur le dossier fictif du harness simulé : elle se rouvre sur le vrai.
        for id in [SECOND, FIRST] {
            app.store.update(cx, |s, cx| s.open_session(id, false, cx));
            app.settle(cx);
        }
        Self { app, base, repo, core, _dir: dir }
    }

    /// Git et le faux `gh` répondent depuis un autre fil : attendre l'écran voulu.
    fn until(&self, cx: &mut TestAppContext, what: &str, ready: impl Fn(&Self, &mut TestAppContext) -> bool) {
        for _ in 0..1500 {
            self.app.settle(cx);
            if ready(self, cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let seen: Vec<_> = ["delivery-status", "delivery-problem", "delivery-detail", "delivery-done", "agents-sp-push", "agents-sp-deliver"]
            .into_iter()
            .map(|id| (id, self.label(cx, id)))
            .collect();
        panic!("jamais prêt : {what} · {seen:?}");
    }

    fn label(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> Option<String> {
        let id = id.into();
        cx.update_window(self.app.window, |_, w, _| w.try_find(id).map(|n| n.label().unwrap_or_default().to_string())).unwrap()
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        let id = id.into();
        cx.update_window(self.app.window, |_, w, cx| w.click(id, cx)).unwrap();
        self.app.settle(cx);
    }

    fn open(&self, cx: &mut TestAppContext) {
        self.app.store.update(cx, |s, cx| s.open_delivery(FIRST, cx));
        self.until(cx, "le dossier et GitHub lus", |e, cx| {
            cx.update(|cx| Deliveries::global(cx).read(cx).get(FIRST).is_some_and(|d| !d.reading && !d.reading_forge && d.outline.is_some()))
                && e.label(cx, "delivery-confirm").is_some()
        });
    }

    fn form(&self, cx: &mut TestAppContext, edit: impl FnOnce(&mut inser_agents::review::delivery::Form)) {
        cx.update(|cx| Deliveries::global(cx).update(cx, |d, cx| d.edit(FIRST, edit, cx)));
        self.app.settle(cx);
    }

    fn tip(&self, branch: &str) -> Option<String> {
        let out = std::process::Command::new("git")
            .current_dir(&self.base)
            .args(["--git-dir=remote.git", "rev-parse", "-q", "--verify", &format!("refs/heads/{branch}")])
            .output()
            .unwrap();
        out.status.success().then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
    }

    fn sent(&self, what: &str) -> usize {
        std::fs::read_to_string(self.base.join("gh.log")).unwrap_or_default().lines().filter(|l| l.contains(what)).count()
    }

    fn posts(&self) -> usize {
        self.sent("POST")
    }

    fn title(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| Deliveries::global(cx).read(cx).get(FIRST).unwrap().form.title.clone())
    }

    fn left(&self, cx: &mut TestAppContext, id: &'static str) -> gpui_kit::Pixels {
        cx.update_window(self.app.window, |_, w, _| w.find(id).bounds().left()).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

/// Le parcours entier, identique sous les deux harness : rien ne part avant le clic, le `.env` reste
/// dans le dossier, `main` ne bouge pas, la PR est liée, puis « Pousser » envoie la suite.
fn parcours(cx: &mut TestAppContext, bash: bool) {
    let env = Env::new(cx, bash);
    let main = env.tip("main").unwrap();
    env.click(cx, "composer-field");
    env.open(cx);
    let files: Vec<_> = (0..3).map(|i| env.label(cx, ("delivery-file", i as usize)).unwrap()).collect();
    assert_eq!(files, [".env, added, private file", "README.md, modified", "neuf.txt, added"]);
    let chosen = cx.update(|cx| {
        let d = Deliveries::global(cx);
        let d = d.read(cx).get(FIRST).unwrap();
        [".env", "README.md", "neuf.txt"].map(|p| d.is_chosen(p))
    });
    assert_eq!(chosen, [false, true, true], "un fichier privé n'est jamais coché d'avance");
    env.form(cx, |f| (f.branch, f.title, f.body) = ("inser/essai".into(), "Essai de publication".into(), "Pourquoi".into()));
    assert_eq!(env.label(cx, "delivery-confirm").as_deref(), Some("Commit, push and open the draft"));
    assert_eq!(
        env.label(cx, "delivery-pull").as_deref(),
        Some("Opens a draft pull request into main on acme/app (private), as essai.")
    );
    assert_eq!((env.posts(), env.tip("inser/essai")), (0, None), "rien ne part avant le clic");
    assert_eq!(git(&env.repo, &["branch", "--show-current"]), "main");

    env.click(cx, "delivery-confirm");
    env.until(cx, "le reçu", |e, cx| e.label(cx, "delivery-done").is_some());
    let tip = env.tip("inser/essai").expect("branche poussée");
    assert_eq!(
        env.label(cx, "delivery-done"),
        Some(format!("{} pushed to origin/inser/essai · acme/app#7 opened as a draft", &tip[..7]))
    );
    assert_eq!(git(&env.repo, &["show", "-s", "--format=%B", &tip]).trim(), "Essai de publication\n\nPourquoi");
    assert_eq!(git(&env.repo, &["show", "--format=", "--name-only", &tip]), "README.md\nneuf.txt");
    assert_eq!(git(&env.repo, &["status", "--porcelain"]), "?? .env");
    assert_eq!((env.tip("main").as_ref(), env.posts()), (Some(&main), 1));
    let links = |cx: &mut TestAppContext| env.app.store.update(cx, |s, cx| s.pr_links(FIRST, cx).unwrap().links);
    let linked = links(cx);
    assert_eq!(linked.len(), 1, "la PR est liée à la session");
    // Le bouton cliqué a disparu : le clavier est sur l'action qui reste, Échap ferme, et la suite
    // s'écrit dans le message.
    let focused = |cx: &mut TestAppContext, id: &'static str| cx.update_window(env.app.window, |_, w, _| w.find(id).focused()).unwrap();
    assert_eq!(focused(cx, "delivery-open-pr"), Some(true));
    let press = |cx: &mut TestAppContext, key: &str| {
        cx.update_window(env.app.window, |_, w, cx| w.press(key, cx)).unwrap();
        env.app.settle(cx);
    };
    press(cx, "escape");
    assert_eq!(env.label(cx, "delivery-card"), None);
    cx.update_window(env.app.window, |_, w, cx| w.input("suite", cx)).unwrap();
    env.app.settle(cx);
    cx.update(|cx| {
        let drafts = inser_agents::compose::drafts::DraftsStore::global(cx);
        assert_eq!(drafts.read(cx).draft(FIRST).text, "suite", "le champ de message a retrouvé le clavier");
    });

    // Sous le brouillon, la fiche dit pourquoi rien ne se fusionne et comment le permettre. Ses
    // lignes partent toutes du même bord.
    env.until(cx, "le brouillon dans la fiche", |e, cx| e.label(cx, "agents-sp-ready-0").is_some());
    assert_eq!(
        env.label(cx, "agents-sp-pr-ready-note-0").as_deref(),
        Some("Draft: it can’t be merged until it is marked as ready for review.")
    );
    let row = env.left(cx, "agents-sp-ready-0");
    assert_eq!(env.left(cx, "agents-sp-disc0-read-label") - row, px(6. + 14. + 8.), "« Read discussions » suit le bord des autres lignes");

    // La PR que l'app vient d'ouvrir est suivie sans clic, et sa CI rouge se voit.
    env.until(cx, "les contrôles suivis d'office", |e, cx| e.label(cx, "agents-sp-ci-0-stop").is_some());
    std::fs::write(env.base.join("ci"), "failure").unwrap();
    let red = |e: &Env, cx: &mut TestAppContext| e.label(cx, "agents-sp-ci-0-verdict").is_some_and(|l| l == "Checks failing · test blocks this pull request");
    env.until(cx, "la CI rouge", red);
    // Un seul problème : il est coché d'avance, la demande se prépare en un clic.
    env.click(cx, "agents-sp-fix-0-open");
    env.until(cx, "le problème coché", |e, cx| e.label(cx, "agents-sp-fix-0-prepare").as_deref() == Some("Prepare request (1)"));
    assert_eq!(focused(cx, "agents-sp-fix-0-prepare"), Some(true), "lu : le clavier est sur l'action");
    press(cx, "enter");
    env.until(cx, "la relecture", |e, cx| e.label(cx, "agents-sp-fix-0-validate").is_some());
    assert_eq!(focused(cx, "agents-sp-fix-0-validate"), Some(true), "le bouton de l'étape d'avant a disparu, le clavier suit");
    press(cx, "escape");
    assert_eq!(env.label(cx, "agents-sp-fix-0-validate"), None, "Échap ferme, rien n'est parti");
    // Arrêté par l'utilisateur, le suivi le reste… jusqu'au prochain envoi.
    env.click(cx, "agents-sp-ci-0-stop");
    env.app.settle(cx);
    assert!(env.label(cx, "agents-sp-ci-0-stop").is_none() && env.label(cx, "agents-sp-ci-0-follow").is_some());

    // L'agent corrige et commite : la fiche propose le push, rien d'autre.
    std::fs::write(env.repo.join("neuf.txt"), "corrigé\n").unwrap();
    git(&env.repo, &["commit", "-qam", "Corrige la CI"]);
    assert_eq!(env.tip("inser/essai").as_ref(), Some(&tip));
    let shown = with_language(Language::French, || crate::session_panel::delivery::push_label(1));
    assert_eq!(shown, "Pousser 1 commit");
    cx.update_window(env.app.window, |_, _, cx| crate::session_panel::show_section(inser_agents::review::panel::Section::Changes, cx)).unwrap();
    // La lecture périodique (15 s), sans attendre son horloge.
    let card = cx.read(|cx| env.app.panel(cx));
    card.update(cx, |v, cx| v.read_glance(cx)).detach();
    env.until(cx, "« Pousser »", |e, cx| e.label(cx, "agents-sp-push").is_some());
    assert!(env.label(cx, "agents-sp-push").unwrap().starts_with("Push 1 commit"), "{:?}", env.label(cx, "agents-sp-push"));
    // GitHub montre encore l'ancienne tête aux premières lectures : l'en-tête suit quand même.
    std::fs::write(env.base.join("ancienne"), &tip).unwrap();
    std::fs::write(env.base.join("retard"), "2").unwrap();
    env.click(cx, "agents-sp-push");
    let head = git(&env.repo, &["rev-parse", "HEAD"]);
    env.until(cx, "le push", |e, _| e.tip("inser/essai").as_ref() == Some(&head));
    env.until(cx, "la fiche à jour", |e, cx| {
        let done = cx.update(|cx| Deliveries::global(cx).read(cx).get(FIRST).is_some_and(|d| d.work.is_none() && d.receipt.is_some()));
        done && e.label(cx, "agents-sp-push").is_none()
    });

    env.until(cx, "l'en-tête de la PR à jour", |e, cx| e.label(cx, "agents-sp-pr-active-note-2").is_some_and(|l| l.contains(&head[..7])));

    env.until(cx, "le suivi repris par le push", |e, cx| e.label(cx, "agents-sp-ci-0-stop").is_some());

    // Un nouveau fichier : la PR ouverte se montre et reçoit le commit.
    std::fs::write(env.repo.join("autre.txt"), "autre\n").unwrap();
    env.open(cx);
    assert_eq!(env.label(cx, "delivery-pull").as_deref(), Some("Adds to acme/app#7 into main."));
    // Le titre de la PR n'est pas celui de ce commit : le champ est vide, et le bouton l'attend.
    assert_eq!(env.title(cx), "");
    assert_eq!(env.label(cx, "delivery-status").as_deref(), Some("Enter a title."));
    assert_eq!(env.label(cx, "delivery-as-draft"), None, "rien à choisir pour une PR déjà ouverte");
    env.form(cx, |f| f.title = "La suite".into());
    assert_eq!(env.label(cx, "delivery-confirm").as_deref(), Some("Commit and push"));
    env.click(cx, "delivery-confirm");
    env.until(cx, "le second reçu", |e, cx| e.label(cx, "delivery-done").is_some_and(|l| l.ends_with("acme/app#7 updated")));
    assert_eq!(links(cx), linked, "la liaison d'origine reste");
    assert_eq!((env.tip("main"), env.posts()), (Some(main), 1), "aucune seconde PR");
    env.click(cx, "delivery-close");

    // Refusé d'abord, puis marquée prête : la ligne part, rien n'est fusionné.
    std::fs::write(env.base.join("interdit"), "").unwrap();
    env.click(cx, "agents-sp-ready-0");
    env.until(cx, "le refus", |e, cx| e.label(cx, "agents-sp-pr-ready-note-1").is_some());
    assert_eq!(env.label(cx, "agents-sp-pr-ready-note-1").as_deref(), Some("GitHub does not let essai change this pull request."));
    std::fs::remove_file(env.base.join("interdit")).unwrap();
    env.click(cx, "agents-sp-ready-0");
    env.until(cx, "prête", |e, cx| e.label(cx, "agents-sp-ready-0").is_none() && e.label(cx, "agents-sp-pr-ready-note-0").is_none());
    assert_eq!((env.sent("markPullRequestReadyForReview"), env.sent("PUT")), (2, 0));

    // Un commit poussé d'ailleurs, puis la fusion sur GitHub : le suivi les voit, l'en-tête et la
    // liste des sessions aussi, sans clic.
    std::fs::write(env.repo.join("ailleurs.txt"), "ailleurs\n").unwrap();
    git(&env.repo, &["add", "ailleurs.txt"]);
    git(&env.repo, &["commit", "-qm", "Ailleurs"]);
    git(&env.repo, &["push", "-q", "origin", "HEAD:refs/heads/inser/essai"]);
    let head = env.tip("inser/essai").unwrap();
    env.until(cx, "la tête poussée d'ailleurs", |e, cx| e.label(cx, "agents-sp-pr-active-note-2").is_some_and(|l| l.contains(&head[..7])));
    let work = ["agents-sp-ci-0", "agents-sp-disc0-read", "agents-sp-fix-0-open", "agents-sp-pr-active-note-3"];
    env.until(cx, "la fiche d'une PR ouverte", |e, cx| work.iter().all(|id| e.label(cx, *id).is_some()));
    std::fs::write(env.base.join("fusionnee"), "").unwrap();
    let mark = |cx: &mut TestAppContext| env.app.store.update(cx, |s, cx| s.pr_mark(FIRST, cx).map(|m| m.spoken()));
    env.until(cx, "la PR fusionnée", |_, cx| mark(cx).as_deref() == Some("PR #7 merged"));
    env.app.settle(cx);
    for id in work {
        assert_eq!(env.label(cx, id), None, "{id}");
    }
    assert!(env.label(cx, "agents-sp-pr-active-note-2").is_some_and(|l| l.contains("inser/essai")), "sans reçu, la source reste dite");
}

#[gpui_kit::test]
fn publier_puis_pousser_sous_kernel(cx: &mut TestAppContext) {
    if in_child("publier_puis_pousser_sous_kernel") {
        parcours(cx, false);
    }
}

#[gpui_kit::test]
fn publier_puis_pousser_sous_bash(cx: &mut TestAppContext) {
    if in_child("publier_puis_pousser_sous_bash") {
        parcours(cx, true);
    }
}

/// Un hook refuse : le motif s'affiche, le dossier et le texte restent, le réessai ne double rien.
/// Puis la réponse de GitHub se perd à la création : la PR est retrouvée, jamais recréée.
#[gpui_kit::test]
fn un_echec_garde_le_travail_et_se_reprend(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    if !in_child("un_echec_garde_le_travail_et_se_reprend") {
        return;
    }
    let env = Env::new(cx, true);
    let hook = env.repo.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho 'lint : 2 erreurs' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    env.open(cx);
    env.form(cx, |f| (f.branch, f.title) = ("inser/reprise".into(), "Reprise".into()));
    env.click(cx, "delivery-confirm");
    env.until(cx, "le refus du hook", |e, cx| {
        e.label(cx, "delivery-problem").is_some() && e.label(cx, "delivery-confirm").as_deref() == Some("Commit, push and open the draft")
    });
    assert!(env.label(cx, "delivery-detail").is_some_and(|d| d.contains("lint : 2 erreurs")));
    assert_eq!((env.tip("inser/reprise"), env.posts()), (None, 0));
    assert_eq!(std::fs::read_to_string(env.repo.join("README.md")).unwrap(), "deux\n");
    assert_eq!(env.title(cx), "Reprise");

    std::fs::remove_file(&hook).unwrap();
    std::fs::write(env.base.join("coupure"), "").unwrap();
    env.click(cx, "delivery-confirm");
    env.until(cx, "une issue", |e, cx| e.label(cx, "delivery-done").is_some() || e.label(cx, "delivery-problem").is_some());
    assert_eq!(env.posts(), 1);
    std::fs::remove_file(env.base.join("coupure")).unwrap();
    if env.label(cx, "delivery-done").is_none() {
        env.open(cx);
    }
    // Quoi qu'ait dit la première réponse, la PR se montre et rien n'est à recréer.
    env.until(cx, "la PR retrouvée", |e, cx| {
        e.label(cx, "delivery-done").or_else(|| e.label(cx, "delivery-pull")).is_some_and(|l| l.contains("acme/app#7"))
    });
    assert_eq!(env.posts(), 1, "une seule création");
    let head = git(&env.repo, &["rev-parse", "HEAD"]);
    assert_eq!(env.tip("inser/reprise"), Some(head));
}

/// Sans `gh` connecté, le push reste possible et la raison se lit. L'agent au travail retient tout.
#[gpui_kit::test]
fn sans_gh_ou_pendant_un_tour(cx: &mut TestAppContext) {
    if !in_child("sans_gh_ou_pendant_un_tour") {
        return;
    }
    let env = Env::new(cx, false);
    std::fs::write(env.base.join("deconnecte"), "").unwrap();
    env.open(cx);
    env.form(cx, |f| (f.branch, f.title) = ("inser/seul".into(), "Seul".into()));
    assert_eq!(env.label(cx, "delivery-confirm").as_deref(), Some("Commit and push"));
    assert!(env.label(cx, "delivery-pull").is_some_and(|l| l.contains("gh auth login")), "{:?}", env.label(cx, "delivery-pull"));
    let state = |s: inser_agents::harness::TaskState, cx: &mut TestAppContext| {
        env.app.store.update(cx, |store, cx| {
            store.tasks.get_mut(FIRST).unwrap().state = s;
            cx.notify();
        });
        env.app.settle(cx);
    };
    state(inser_agents::harness::TaskState::Running, cx);
    assert_eq!(env.label(cx, "delivery-status").as_deref(), Some("The agent is working. Wait until it finishes."));
    cx.update(|cx| Deliveries::global(cx).update(cx, |d, cx| d.confirm(FIRST, cx)));
    env.app.settle(cx);
    assert_eq!(env.tip("inser/seul"), None);
    state(inser_agents::harness::TaskState::Idle, cx);
    env.click(cx, "delivery-confirm");
    env.until(cx, "le reçu", |e, cx| e.label(cx, "delivery-done").is_some());
    assert!(env.tip("inser/seul").is_some());
    assert_eq!(env.posts(), 0);
}

/// Beaucoup de fichiers dans une petite fenêtre : la liste défile, le bouton reste visible et
/// cliquable, en français aussi. Échap ferme sans rien envoyer et garde ce qui était écrit.
#[gpui_kit::test]
fn tient_dans_une_petite_fenetre(cx: &mut TestAppContext) {
    if !in_child("tient_dans_une_petite_fenetre") {
        return;
    }
    let env = Env::new(cx, true);
    for i in 0..60 {
        std::fs::write(env.repo.join(format!("un-nom-de-fichier-plutot-long-pour-la-ligne-{i:02}.txt")), "x\n").unwrap();
    }
    cx.simulate_window_resize(env.app.window, gpui_kit::size(px(760.), px(480.)));
    env.open(cx);
    env.form(cx, |f| f.title = "Écrit avant de fermer".into());
    cx.update_window(env.app.window, |_, w, cx| {
        with_language(Language::French, || {
            cx.refresh_windows();
            w.render_frame(cx);
        });
        assert_eq!(w.find("delivery-confirm").label(), Some("Committer, pousser et ouvrir le brouillon"));
        let view = gpui_kit::Bounds { origin: Default::default(), size: w.viewport_size() };
        for id in ["delivery-card", "delivery-confirm", "delivery-close"] {
            let bounds = w.find(id).bounds();
            assert!(view.contains(&bounds.origin) && view.contains(&bounds.bottom_right()), "{id} : {bounds:?}");
        }
        let (files, card) = (w.find("delivery-files").bounds(), w.find("delivery-card").bounds());
        assert!(files.size.height <= px(FILES_HEIGHT + 1.) && files.size.width <= card.size.width, "{files:?} {card:?}");
        w.press("escape", cx);
    })
    .unwrap();
    env.app.settle(cx);
    assert_eq!(env.label(cx, "delivery-card"), None);
    assert_eq!((env.tip("inser/essai"), env.posts()), (None, 0));
    env.open(cx);
    assert_eq!(env.title(cx), "Écrit avant de fermer");
}

/// « Ready for review » dans la fenêtre : brouillon par défaut, et le bouton dit ce qui s'ouvrira.
#[gpui_kit::test]
fn ouvrir_prete_pour_la_revue(cx: &mut TestAppContext) {
    if !in_child("ouvrir_prete_pour_la_revue") {
        return;
    }
    let env = Env::new(cx, true);
    env.open(cx);
    assert!(!env.title(cx).is_empty(), "le titre de la session, pour une première PR");
    env.form(cx, |f| (f.branch, f.title) = ("inser/prete-fenetre".into(), "Prête".into()));
    let chosen = |cx: &mut TestAppContext| cx.update(|cx| Deliveries::global(cx).read(cx).get(FIRST).unwrap().form.ready);
    assert!(!chosen(cx), "brouillon par défaut");
    env.click(cx, "delivery-as-ready");
    assert!(chosen(cx));
    assert_eq!(env.label(cx, "delivery-confirm").as_deref(), Some("Commit, push and open the PR"));
    assert_eq!(
        env.label(cx, "delivery-pull").as_deref(),
        Some("Opens a pull request, ready for review, into main on acme/app (private), as essai.")
    );
    env.click(cx, "delivery-confirm");
    env.until(cx, "le reçu", |e, cx| e.label(cx, "delivery-done").is_some_and(|l| l.ends_with("acme/app#7 opened, ready for review")));
    assert!(std::fs::read_to_string(env.base.join("post.json")).unwrap().contains(r#""draft":false"#));
    env.click(cx, "delivery-close");
    env.until(cx, "la PR dans la fiche", |e, cx| e.label(cx, "agents-sp-pr-active-note-2").is_some());
    assert_eq!(env.label(cx, "agents-sp-ready-0"), None);
}

/// Le dossier supplémentaire de la session, tel que l'hôte le décrit : l'agent a écrit `README.md`,
/// et `suivi.txt` que quelqu'un a changé depuis.
fn extra_folder(env: &Env, cx: &mut TestAppContext, state: &'static str) {
    let file = |path: &str| serde_json::json!({"path": path, "status": "M", "add": 1, "del": 1, "binary": false, "lines": []});
    let changes = serde_json::json!({
        "state": "ready", "repo": env.base.join("api"), "base": "", "truncated": false, "files": [],
        "roots": [{
            "root": {"rootId": "x-app", "path": env.repo, "primary": false, "state": state},
            "files": [file("README.md"), file("suivi.txt")], "drifted": ["suivi.txt"],
            "truncated": false, "seq": 4, "restoring": false
        }]
    });
    env.app.mock.set_override("harness_changes", Some(Arc::new(move |_, _| {
        let changes = changes.clone();
        Box::pin(async { Ok(changes) })
    })));
    env.app.store.update(cx, |s, cx| s.load_changes(FIRST, cx)).detach();
    env.app.settle(cx);
}

/// DEV-INS-96 : un seul fil, deux dépôts. « Publier » d'un dossier supplémentaire ne part que de
/// lui, avec les seuls fichiers de l'agent. Le projet ne bouge pas et la fiche ne suit pas cette PR.
fn publier_un_dossier(cx: &mut TestAppContext, bash: bool) {
    let env = Env::new(cx, bash);
    // Le projet de la session est un autre dépôt, avec son propre travail en cours.
    let api = env.base.join("api");
    git(&env.base, &["init", "-q", "-b", "main", "api"]);
    git(&api, &["-c", "user.name=Essai", "-c", "user.email=essai@example.invalid", "commit", "-q", "--allow-empty", "-m", "Départ"]);
    std::fs::write(api.join("README.md"), "projet\n").unwrap();
    let project = |env: &Env| {
        let api = env.base.join("api");
        (git(&api, &["rev-parse", "HEAD"]), git(&api, &["branch", "--show-current"]), git(&api, &["status", "--porcelain"]))
    };
    let before = project(&env);
    env.app.store.update(cx, |s, _| s.tasks.get_mut(FIRST).unwrap().repo = api.display().to_string());
    std::fs::write(env.repo.join("suivi.txt"), "l'agent, puis moi\n").unwrap();
    extra_folder(&env, cx, "present");
    let main = env.tip("main").unwrap();
    let client = Source::folder(FIRST, "x-app");
    let read = |cx: &mut TestAppContext| {
        cx.update(|cx| Deliveries::global(cx).read(cx).get(&client).is_some_and(|d| !d.reading && !d.reading_forge && d.outline.is_some()))
    };

    env.app.store.update(cx, |s, cx| s.show_session_changes(FIRST, None, cx));
    env.until(cx, "« Publier » du dossier", |e, cx| e.label(cx, ("folder-publish", 0usize)).is_some());
    assert_eq!(env.label(cx, ("folder-publish", 0usize)).as_deref(), Some("Publish app"));
    env.click(cx, ("folder-publish", 0usize));
    env.until(cx, "le dossier et GitHub lus", |_, cx| read(cx));
    assert_eq!(env.label(cx, "delivery-card").as_deref(), Some("Publish · app"), "la fenêtre nomme le dossier");
    let files: Vec<_> = (0..4).map(|i| env.label(cx, ("delivery-file", i as usize)).unwrap()).collect();
    assert_eq!(files, [
        ".env, added, private file",
        "README.md, modified",
        "neuf.txt, added, not as the agent left it",
        "suivi.txt, added, not as the agent left it",
    ]);
    let chosen = cx.update(|cx| {
        let d = Deliveries::global(cx);
        let d = d.read(cx).get(&client).unwrap();
        [".env", "README.md", "neuf.txt", "suivi.txt"].map(|p| d.is_chosen(p))
    });
    assert_eq!(chosen, [false, true, false, false], "seul le fichier tel que l'agent l'a écrit est coché");
    assert!(env.label(cx, "delivery-folder").is_some_and(|l| l.contains("committed whole")));
    cx.update(|cx| Deliveries::global(cx).update(cx, |d, cx| {
        d.edit(&client, |f| (f.branch, f.title) = ("inser/client".into(), "Le client suit l'API".into()), cx);
    }));
    env.app.settle(cx);
    assert_eq!((env.posts(), env.tip("inser/client")), (0, None), "rien ne part avant le clic");

    env.click(cx, "delivery-confirm");
    env.until(cx, "le reçu", |e, cx| e.label(cx, "delivery-done").is_some());
    let tip = env.tip("inser/client").expect("branche poussée");
    let receipt = format!("{} pushed to origin/inser/client · acme/app#7 opened as a draft", &tip[..7]);
    assert_eq!(env.label(cx, "delivery-done").as_deref(), Some(receipt.as_str()));
    assert_eq!(git(&env.repo, &["show", "--format=", "--name-only", &tip]), "README.md");
    assert_eq!(git(&env.repo, &["status", "--porcelain"]), "?? .env\n?? neuf.txt\n?? suivi.txt");
    assert_eq!((env.tip("main"), env.posts()), (Some(main), 1));
    assert_eq!(project(&env), before, "le projet garde sa branche, son commit et son travail en cours");

    env.click(cx, "delivery-close");
    assert_eq!(env.label(cx, ("folder-published", 0usize)).as_deref(), Some(receipt.as_str()), "le reçu reste sur la ligne du dossier");
    assert!(env.label(cx, ("folder-open-pr", 0usize)).is_some());
    env.app.store.update(cx, |s, cx| assert!(s.pr_links(FIRST, cx).unwrap().links.is_empty(), "la fiche suit la PR du projet, pas celle-ci"));
    // Rouvrir la fenêtre, puis l'annuler, ne perd ni le reçu ni le lien.
    env.click(cx, ("folder-publish", 0usize));
    env.until(cx, "le dossier et GitHub relus", |_, cx| read(cx));
    assert_eq!(env.label(cx, "delivery-done"), None);
    env.click(cx, "delivery-close");
    assert_eq!(env.label(cx, ("folder-published", 0usize)).as_deref(), Some(receipt.as_str()));
    assert!(env.label(cx, ("folder-open-pr", 0usize)).is_some());
    cx.update(|cx| {
        let d = Deliveries::global(cx);
        let d = d.read(cx);
        assert!(d.get(FIRST).is_none_or(|d| d.receipt.is_none()) && d.watched_branch(FIRST).is_none());
    });
}

#[gpui_kit::test]
fn dev_ins_96_publier_un_dossier_sous_kernel(cx: &mut TestAppContext) {
    if in_child("dev_ins_96_publier_un_dossier_sous_kernel") {
        publier_un_dossier(cx, false);
    }
}

#[gpui_kit::test]
fn dev_ins_96_publier_un_dossier_sous_bash(cx: &mut TestAppContext) {
    if in_child("dev_ins_96_publier_un_dossier_sous_bash") {
        publier_un_dossier(cx, true);
    }
}

/// Un autre dossier prend le chemin, avant l'ouverture ou la fenêtre ouverte : rien n'est lu ni envoyé.
#[gpui_kit::test]
fn dev_ins_96_un_dossier_remplace_ne_se_publie_pas(cx: &mut TestAppContext) {
    if !in_child("dev_ins_96_un_dossier_remplace_ne_se_publie_pas") {
        return;
    }
    let env = Env::new(cx, true);
    let client = Source::folder(FIRST, "x-app");
    extra_folder(&env, cx, "present");
    env.app.store.update(cx, |s, cx| s.open_folder_delivery(FIRST, "x-app", cx));
    // Lue jusqu'au bout : ce qui a été lu avant le remplacement ne doit plus servir à rien.
    env.until(cx, "la fenêtre prête", |_, cx| cx.update(|cx| {
        let d = Deliveries::global(cx);
        d.read(cx).get(&client).is_some_and(|d| d.plan().is_ok())
    }));
    // L'hôte le voit remplacé : la relecture s'arrête et le bouton reste éteint.
    extra_folder(&env, cx, "replaced");
    cx.update(|cx| Deliveries::global(cx).update(cx, |d, cx| d.open(&client, cx)));
    env.until(cx, "le refus", |e, cx| e.label(cx, "delivery-problem").as_deref() == Some("Another folder is at this path."));
    cx.update(|cx| Deliveries::global(cx).update(cx, |d, cx| {
        d.confirm(&client, cx);
        // Un envoi part en arrière-plan : c'est ici qu'il se voit, pas au nombre de commits d'après.
        let d = d.get(&client).unwrap();
        assert!(d.plan().is_err() && d.work.is_none(), "rien n'est publiable, rien n'est parti");
    }));
    env.app.settle(cx);
    env.click(cx, "delivery-close");
    // Fermée, elle ne se rouvre pas ; un dossier inconnu non plus.
    for root in ["x-app", "x-autre", "primary"] {
        env.app.store.update(cx, |s, cx| {
            s.open_folder_delivery(FIRST, root, cx);
            assert_eq!(s.delivery, None, "{root}");
        });
    }
    env.app.store.update(cx, |s, cx| s.show_session_changes(FIRST, None, cx));
    env.app.settle(cx);
    assert_eq!(env.label(cx, ("folder-publish", 0usize)), None);
    assert_eq!((env.posts(), git(&env.repo, &["log", "--oneline"]).lines().count()), (0, 1), "aucun commit, aucun envoi");
}

/// Une copie fidèle prend la place du dossier pendant la relecture, sans que l'hôte l'ait encore vu :
/// le clic ne commite ni n'envoie rien, ni d'ici ni de l'original. « Relire » repart ensuite de zéro.
#[gpui_kit::test]
fn dev_ins_96_une_copie_fidele_ne_se_publie_pas_et_relire_repart_de_zero(cx: &mut TestAppContext) {
    if !in_child("dev_ins_96_une_copie_fidele_ne_se_publie_pas_et_relire_repart_de_zero") {
        return;
    }
    let env = Env::new(cx, true);
    let client = Source::folder(FIRST, "x-app");
    let ready = |cx: &mut TestAppContext| cx.update(|cx| Deliveries::global(cx).read(cx).get(&client).is_some_and(|d| d.plan().is_ok()));
    extra_folder(&env, cx, "present");
    env.app.store.update(cx, |s, cx| s.open_folder_delivery(FIRST, "x-app", cx));
    env.until(cx, "la fenêtre prête", |_, cx| ready(cx));
    let original = env.base.join("original");
    std::fs::rename(&env.repo, &original).unwrap();
    assert!(std::process::Command::new("cp").arg("-Rp").args([&original, &env.repo]).status().unwrap().success());
    env.click(cx, "delivery-confirm");
    env.until(cx, "le refus et la relecture", |e, cx| e.label(cx, "delivery-problem").is_some() && ready(cx));
    let problem = env.label(cx, "delivery-problem").unwrap();
    assert!(problem.starts_with("Another folder is at this path. Nothing was sent"), "{problem}");
    let commits = |dir: &Path| git(dir, &["rev-list", "--all", "--count"]);
    assert_eq!((commits(&original), commits(&env.repo), env.posts()), ("1".into(), "1".into(), 0));
    env.click(cx, "delivery-reread");
    env.until(cx, "la relecture", |_, cx| ready(cx));
    assert_eq!(env.label(cx, "delivery-problem"), None, "l'alerte d'avant ne reste pas au-dessus d'un bouton actif");
    // L'hôte le voit à son tour : le refus est seul à parler.
    extra_folder(&env, cx, "replaced");
    env.click(cx, "delivery-reread");
    env.until(cx, "le refus de l'hôte", |e, cx| e.label(cx, "delivery-problem").as_deref() == Some("Another folder is at this path."));
    assert_eq!(env.label(cx, "delivery-status").as_deref(), Some(""), "plus aucune lecture en cours");
}

/// Le commit est parti, la PR non, puis l'hôte refuse la relecture : le motif garde ce qui est parti.
#[gpui_kit::test]
fn dev_ins_96_le_motif_d_un_arret_survit_a_une_relecture_refusee(cx: &mut TestAppContext) {
    if !in_child("dev_ins_96_le_motif_d_un_arret_survit_a_une_relecture_refusee") {
        return;
    }
    let env = Env::new(cx, true);
    let client = Source::folder(FIRST, "x-app");
    extra_folder(&env, cx, "present");
    env.app.store.update(cx, |s, cx| s.open_folder_delivery(FIRST, "x-app", cx));
    env.until(cx, "la fenêtre prête", |_, cx| cx.update(|cx| Deliveries::global(cx).read(cx).get(&client).is_some_and(|d| d.plan().is_ok())));
    cx.update(|cx| Deliveries::global(cx).update(cx, |d, cx| d.edit(&client, |f| (f.branch, f.title) = ("inser/client".into(), "Client".into()), cx)));
    std::fs::write(env.base.join("sans-brouillon"), "").unwrap();
    extra_folder(&env, cx, "replaced");
    env.click(cx, "delivery-confirm");
    env.until(cx, "l'arrêt et la relecture", |e, cx| {
        e.label(cx, "delivery-problem").is_some()
            && cx.update(|cx| Deliveries::global(cx).read(cx).get(&client).is_some_and(|d| d.work.is_none() && !d.reading && d.outline.is_none()))
    });
    let problem = env.label(cx, "delivery-problem").unwrap();
    assert!(env.tip("inser/client").is_some() && problem.starts_with("inser/client is pushed, the pull request is not open."), "{problem}");
}

/// Sans PR à ouvrir et sans toucher un champ, le bouton cliqué disparaît avec l'envoi : Échap ferme
/// quand même la fenêtre, pour le projet comme pour un dossier supplémentaire.
#[gpui_kit::test]
fn echap_ferme_apres_un_envoi_sans_pr(cx: &mut TestAppContext) {
    if !in_child("echap_ferme_apres_un_envoi_sans_pr") {
        return;
    }
    let env = Env::new(cx, true);
    env.app.fall_back(cx);
    std::fs::write(env.base.join("deconnecte"), "").unwrap();
    git(&env.repo, &["switch", "-qc", "inser/suite"]);
    git(&env.repo, &["push", "-q", "-u", "origin", "inser/suite"]);
    for (round, folder) in [false, true].into_iter().enumerate() {
        std::fs::write(env.repo.join("README.md"), format!("tour {round}\n")).unwrap();
        if folder {
            extra_folder(&env, cx, "present");
            env.app.store.update(cx, |s, cx| s.show_session_changes(FIRST, None, cx));
            env.until(cx, "« Publier » du dossier", |e, cx| e.label(cx, ("folder-publish", 0usize)).is_some());
            env.click(cx, ("folder-publish", 0usize));
        } else {
            env.app.store.update(cx, |s, cx| s.open_delivery(FIRST, cx));
        }
        env.until(cx, "le bouton", |e, cx| {
            e.label(cx, "delivery-confirm").as_deref() == Some("Commit and push") && e.label(cx, "delivery-status").as_deref() == Some("")
        });
        env.click(cx, "delivery-confirm");
        env.until(cx, "le reçu", |e, cx| e.label(cx, "delivery-done").is_some());
        let focused = cx.update_window(env.app.window, |_, w, _| w.find("delivery-close").focused()).unwrap();
        assert_eq!(focused, Some(true), "dossier {folder} : le clavier est sur « Fermer »");
        cx.update_window(env.app.window, |_, w, cx| w.press("escape", cx)).unwrap();
        env.app.settle(cx);
        assert_eq!(env.label(cx, "delivery-card"), None, "dossier {folder}");
    }
}
