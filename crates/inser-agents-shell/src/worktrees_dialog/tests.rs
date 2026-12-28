//! `/wt` sur un vrai dépôt : un projet jetable, le vrai `git`, le harness simulé.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext};
use inser_agents::harness::Placement;
use inser_agents::store::{DraftSlot, View};
use inser_core::{Core, Paths};

use crate::view::panel_tests::Fixture;

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
}

struct Env {
    app: Fixture,
    repo: PathBuf,
    core: Arc<Core>,
    _dir: tempfile::TempDir,
}

impl Env {
    /// Un projet avec un commit, choisi dans le brouillon affiché.
    fn new(cx: &mut TestAppContext) -> Self {
        // Git tourne sur le vrai runtime de `Core`.
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().canonicalize().unwrap().join("app");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "un\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "un"]);
        let core = Arc::new(Core::new(Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap());
        let app = Fixture::new(cx, 1200., 820.);
        cx.update(|cx| cx.set_global(CoreHandle(core.clone())));
        let env = Self { app, repo, core, _dir: dir };
        let folder = env.folder("");
        env.app.store.update(cx, |s, cx| s.new_session(Some(folder), cx));
        env.app.settle(cx);
        env
    }

    /// Un chemin du projet, ou de ses worktrees (« .worktrees/essai »).
    fn folder(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.repo.display())
    }

    /// Git répond depuis un autre fil : attendre l'écran voulu.
    fn until(&self, cx: &mut TestAppContext, what: &str, ready: impl Fn(&Self, &mut TestAppContext) -> bool) {
        for _ in 0..600 {
            self.app.settle(cx);
            if ready(self, cx) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("jamais prêt : {what}");
    }

    fn here(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        cx.update_window(self.app.window, |_, w, _| w.try_find(id).is_some()).unwrap()
    }

    fn label(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> String {
        let id = id.into();
        cx.update_window(self.app.window, |_, w, _| w.find(id).label().map(|l| l.to_string()).unwrap_or_default()).unwrap()
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        let id = id.into();
        cx.update_window(self.app.window, |_, w, cx| w.click(id, cx)).unwrap();
        self.app.settle(cx);
    }

    fn press(&self, cx: &mut TestAppContext, keys: &str) {
        cx.update_window(self.app.window, |_, w, cx| w.press(keys, cx)).unwrap();
        self.app.settle(cx);
    }

    fn open(&self, cx: &mut TestAppContext) {
        self.app.store.update(cx, |s, cx| {
            let folder = s.draft_project(DraftSlot::Primary).cloned().unwrap();
            s.open_worktrees(folder, Some(DraftSlot::Primary), cx)
        });
        self.until(cx, "la liste", |e, cx| e.here(cx, "worktrees-list"));
    }

    fn draft_folder(&self, cx: &mut TestAppContext) -> Option<String> {
        self.app.store.read_with(cx, |s, _| s.draft_project(DraftSlot::Primary).cloned())
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

#[test]
fn le_nom_propose_vient_du_message() {
    assert_eq!(suggested_name("Répare la barre latérale, puis les tests"), "repare-la-barre-laterale");
    assert_eq!(suggested_name("  \n ?? "), "try");
}

#[test]
fn la_confirmation_dit_tout_ce_qui_part() {
    assert_eq!(what_is_lost(2, 0), "2 files aren’t committed and will be lost.");
    assert_eq!(what_is_lost(1, 3), "1 file isn’t committed and will be lost. 3 commits are on no branch and will be lost.");
    assert_eq!(what_is_lost(0, 1), "1 commit is on no branch and will be lost.");
}

/// Le parcours entier : la commande, le nom, l'envoi. Rien n'est créé avant l'envoi, et la session
/// travaille sur place dans le worktree, rangée sous son projet.
#[gpui_kit::test]
fn wt_annonce_puis_cree_a_l_envoi(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    cx.update_window(env.app.window, |_, w, cx| {
        w.input("Mon essai /wt", cx);
    })
    .unwrap();
    env.app.settle(cx);
    // Écrite en entier, la commande s'ouvre d'un Entrée : elle ne part pas comme un message.
    env.press(cx, "enter");
    env.until(cx, "la liste", |e, cx| e.here(cx, "worktrees-list"));
    assert_eq!(env.label(cx, ("worktree", 0usize)), "app, current, main");
    env.click(cx, "worktree-create");
    assert!(!env.here(cx, "worktrees-list"));
    let path = PathBuf::from(env.folder(".worktrees/mon-essai"));
    assert!(!path.exists(), "rien avant l'envoi");
    assert_eq!(env.label(cx, "quick-start-announce"), "Sending creates worktree mon-essai from app, on branch wt/mon-essai.");

    // Le clavier est revenu au message : Entrée l'envoie.
    env.press(cx, "enter");
    let folder = path.display().to_string();
    env.until(cx, "la session", |e, cx| {
        e.app.store.read_with(cx, |s, _| s.tasks.values().any(|t| t.repo == folder))
    });
    assert!(path.join("a.txt").exists());
    env.app.store.read_with(cx, |s, _| {
        let task = s.tasks.values().find(|t| t.repo == folder).unwrap();
        assert_eq!(s.meta[&task.task_id].placement, Some(Placement::Folder));
        assert_eq!(inser_agents::search::project_key(&task.task_id, &task.repo), inser_agents::search::path_key(&env.folder("")));
        assert_eq!(s.staged_worktree(DraftSlot::Primary), None);
    });
}

/// Un worktree qui contient du travail ne part qu'après l'avoir montré ; le brouillon revient alors
/// dans le projet.
#[gpui_kit::test]
fn supprimer_montre_ce_qui_serait_perdu(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    git(&env.repo, &["worktree", "add", "-q", "-b", "wt/essai", &env.folder(".worktrees/essai")]);
    let path = PathBuf::from(env.folder(".worktrees/essai"));
    std::fs::write(path.join("neuf.txt"), "neuf\n").unwrap();

    env.open(cx);
    // Le clavier : le champ, puis les copies ; Entrée y travaille.
    env.press(cx, "down");
    env.press(cx, "down");
    env.press(cx, "enter");
    assert_eq!(env.draft_folder(cx), Some(env.folder(".worktrees/essai")));
    env.open(cx);
    assert_eq!(env.label(cx, ("worktree", 1usize)), "essai, current, wt/essai");

    env.click(cx, ("worktree-remove", 1usize));
    env.until(cx, "la confirmation", |e, cx| e.here(cx, "worktree-unfinished"));
    assert!(env.label(cx, "worktree-unfinished").starts_with("1 file isn’t committed"));
    env.press(cx, "escape");
    assert!(env.here(cx, "worktrees-list") && path.join("neuf.txt").exists(), "Échap garde tout");

    env.click(cx, ("worktree-remove", 1usize));
    env.until(cx, "la confirmation", |e, cx| e.here(cx, "worktree-unfinished"));
    env.click(cx, "worktree-discard");
    env.until(cx, "la suppression", |e, cx| e.here(cx, "worktrees-list") && !e.here(cx, ("worktree", 1usize)));
    assert!(!path.exists());
    assert_eq!(env.draft_folder(cx), Some(env.folder("")));
    env.press(cx, "escape");
    assert!(!env.here(cx, "worktrees-list"));
    // Le clavier est revenu au message, sans clic.
    cx.update_window(env.app.window, |_, w, cx| w.input("suite", cx)).unwrap();
    env.app.settle(cx);
    cx.update(|cx| assert!(DraftsStore::global(cx).read(cx).draft(DraftSlot::Primary.key()).text.ends_with("suite")));
}

#[gpui_kit::test]
fn dev_ins_243_copie_kernel_d_un_autre_profil_non_proposee(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let copy = env.folder(".worktrees/kernel-desk-1798224300000-169797603a7c");
    git(&env.repo, &["worktree", "add", "-q", "--detach", &copy]);
    let ordinary = env.folder(".worktrees/kernel-outils");
    git(&env.repo, &["worktree", "add", "-q", "-b", "wt/kernel-outils", &ordinary]);
    env.open(cx);
    assert!(env.label(cx, ("worktree", 1usize)).contains("kernel-outils"));
    assert!(!env.here(cx, ("worktree", 2usize)));
    assert!(env.label(cx, "worktrees-agent-copies").contains("Kernel"));
}

#[gpui_kit::test]
fn dev_ins_214_copie_bash_de_travailleur_non_proposee(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let copy = env.folder(".worktrees/bash-0f3c1a52-7c1e-4d5b-9a8e-2b6f0c9d1e34-2");
    git(&env.repo, &["worktree", "add", "-q", "--detach", &copy]);
    let ordinary = env.folder(".worktrees/bash-outils-1");
    git(&env.repo, &["worktree", "add", "-q", "-b", "wt/bash-outils-1", &ordinary]);
    env.open(cx);
    assert!(env.label(cx, ("worktree", 1usize)).contains("bash-outils-1"));
    assert!(!env.here(cx, ("worktree", 2usize)));
    assert!(env.label(cx, "worktrees-agent-copies").contains("Bash"));
}

/// Une copie peut devenir réservée entre la lecture de la liste et la décision.
#[gpui_kit::test]
fn dev_ins_214_recontrole_au_choix_et_a_la_confirmation(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    // Un nom hors de l’espace réservé desk-* reste libre jusqu’au rattachement.
    let id = "legacy-214".to_owned();
    env.app.store.update(cx, |s, _| {
        let mut task = s.tasks.values().next().unwrap().clone();
        task.task_id = id.clone();
        task.repo = env.folder("");
        s.tasks.insert(id.clone(), task);
    });
    let copy = env.folder(&format!(".worktrees/kernel-{id}"));
    git(&env.repo, &["worktree", "add", "-q", "--detach", &copy]);
    let file = Path::new(&copy).join("neuf.txt");
    std::fs::write(&file, "à garder").unwrap();
    let reserve = |cx: &mut TestAppContext, taken: bool| {
        env.app.store.update(cx, |s, _| {
            s.tasks.get_mut(&id).unwrap().repo = if taken { copy.clone() } else { env.folder("") };
        });
    };
    env.open(cx);
    reserve(cx, true);
    env.press(cx, "down");
    env.press(cx, "down");
    env.press(cx, "enter");
    assert_eq!(env.draft_folder(cx), Some(env.folder("")));
    assert!(env.here(cx, "worktrees-error"));
    env.press(cx, "escape");
    reserve(cx, false);
    env.open(cx);
    env.click(cx, ("worktree-remove", 1usize));
    env.until(cx, "la confirmation", |e, cx| e.here(cx, "worktree-unfinished"));
    reserve(cx, true);
    env.click(cx, "worktree-discard");
    assert!(env.here(cx, "worktrees-error") && !env.here(cx, "worktree-unfinished"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "à garder");
}

/// Une session au travail retient son worktree, et l'écran prévient du partage d'un dossier.
#[gpui_kit::test]
fn une_session_au_travail_retient_son_dossier(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let copy = env.folder(".worktrees/essai");
    git(&env.repo, &["worktree", "add", "-q", "-b", "wt/essai", &copy]);
    assert!(!env.here(cx, "quick-start-working"));
    env.app.store.update(cx, |s, cx| {
        let id = s.tasks.keys().next().unwrap().clone();
        let task = s.tasks.get_mut(&id).unwrap();
        (task.repo, task.state) = (copy.clone(), TaskState::Running);
        s.meta.entry(id).or_default().placement = Some(Placement::Folder);
        s.set_draft_project(DraftSlot::Primary, Some(copy.clone()), cx);
    });
    env.until(cx, "l'avertissement", |e, cx| e.here(cx, "quick-start-working"));
    assert!(env.label(cx, "quick-start-working").contains("already working in this folder"));
    env.click(cx, "quick-start-worktree");
    env.until(cx, "la liste", |e, cx| e.here(cx, "worktrees-list"));
    env.click(cx, ("worktree-remove", 1usize));
    assert!(env.label(cx, "worktrees-error").contains("Stop it first"));
    assert!(Path::new(&copy).exists());
}

/// Depuis une session, `/wt` ouvre un brouillon dans la copie choisie ; sans dépôt, il dit pourquoi.
#[gpui_kit::test]
fn depuis_une_session_et_sans_depot(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let folder = env.folder("");
    env.app.store.update(cx, |s, cx| {
        let id = s.tasks.keys().next().unwrap().clone();
        s.tasks.get_mut(&id).unwrap().repo = folder.clone();
        s.open_session(&id, false, cx);
        s.open_worktrees(folder.clone(), None, cx);
    });
    env.until(cx, "la liste", |e, cx| e.here(cx, "worktrees-list"));
    env.click(cx, ("worktree", 0usize));
    env.app.store.read_with(cx, |s, _| assert!(s.view == View::Sessions && s.panes.is_empty()));
    assert_eq!(env.draft_folder(cx), Some(folder));

    let plain = env.repo.with_file_name("plain");
    std::fs::create_dir(&plain).unwrap();
    env.app.store.update(cx, |s, cx| s.open_worktrees(plain.display().to_string(), None, cx));
    env.until(cx, "la raison", |e, cx| e.here(cx, "worktrees-unavailable"));
    assert!(env.label(cx, "worktrees-unavailable").contains("is not in a Git repository"));
}

/// L'envoi approuve un message : retouché pendant que git crée le worktree, il attend un nouvel envoi.
#[gpui_kit::test]
fn un_message_retouche_pendant_la_creation_ne_part_pas(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let started = |env: &Env| env.app.mock.calls_to("harness_start").len();
    let before = started(&env);
    let drafts = cx.update(DraftsStore::global);
    let write = |cx: &mut TestAppContext, text: &str| {
        drafts.update(cx, |d, cx| d.set_draft(DraftSlot::Primary.key(), inser_agents::compose::drafts::Draft::text(text), cx));
    };
    write(cx, "Premier message");
    env.app.store.update(cx, |s, cx| s.stage_worktree(DraftSlot::Primary, Some("essai".into()), cx));
    env.app.settle(cx);
    cx.update_window(env.app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    write(cx, "Autre message");
    let folder = env.folder(".worktrees/essai");
    env.until(cx, "le worktree", |e, cx| e.draft_folder(cx) == Some(folder.clone()) && e.here(cx, "goal-refusal"));
    assert!(env.label(cx, "goal-refusal").contains("the draft changed"), "{}", env.label(cx, "goal-refusal"));
    for _ in 0..20 {
        env.app.settle(cx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(started(&env), before);
    // Relu, il part dans le worktree déjà prêt : aucun second n'est créé.
    env.press(cx, "enter");
    env.until(cx, "la session", |e, _| started(e) == before + 1);
    assert!(!Path::new(&env.folder(".worktrees/essai-2")).exists());
}

/// Fermer la fenêtre n'annule pas git : le brouillon revient quand même dans le projet.
#[gpui_kit::test]
fn fermer_pendant_le_retrait_ne_perd_pas_le_brouillon(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let copy = env.folder(".worktrees/essai");
    git(&env.repo, &["worktree", "add", "-q", "-b", "wt/essai", &copy]);
    env.app.store.update(cx, |s, cx| s.set_draft_project(DraftSlot::Primary, Some(copy.clone()), cx));
    env.open(cx);
    cx.update_window(env.app.window, |_, w, cx| {
        w.click(("worktree-remove", 1usize), cx);
        w.press("escape", cx);
    })
    .unwrap();
    env.until(cx, "le retour au projet", |e, cx| e.draft_folder(cx) == Some(e.folder("")));
    assert!(!Path::new(&copy).exists() && !env.here(cx, "worktrees-list"));
}

/// Depuis une session, un brouillon déjà écrit pour un autre projet garde son texte et sa place.
#[gpui_kit::test]
fn depuis_une_session_un_brouillon_ecrit_reste_intact(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(DraftSlot::Primary.key(), inser_agents::compose::drafts::Draft::text("pour atelier"), cx));
    let folder = env.folder("");
    env.app.store.update(cx, |s, cx| {
        s.set_draft_project(DraftSlot::Primary, Some("/dev/atelier".into()), cx);
        s.open_worktrees(folder.clone(), None, cx);
    });
    env.until(cx, "la liste", |e, cx| e.here(cx, "worktrees-list"));
    env.click(cx, ("worktree", 0usize));
    env.app.store.read_with(cx, |s, _| {
        assert_eq!(s.draft_project(DraftSlot::Primary).map(String::as_str), Some("/dev/atelier"));
        let other = DraftSlot::ALL.into_iter().find(|slot| s.draft_project(*slot) == Some(&folder)).unwrap();
        assert!(other != DraftSlot::Primary && s.keeps_draft(other));
    });
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(DraftSlot::Primary.key()).text), "pour atelier");
}

/// La raison d'un refus se ferme au clavier, comme la liste.
#[gpui_kit::test]
fn un_dossier_sans_depot_se_referme_au_clavier(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    env.app.store.update(cx, |s, cx| s.open_worktrees("/nulle/part".into(), Some(DraftSlot::Primary), cx));
    env.until(cx, "la raison", |e, cx| e.here(cx, "worktrees-unavailable"));
    env.press(cx, "escape");
    assert!(!env.here(cx, "worktrees-unavailable"));
}

/// Un projet trop gros pour le Kernel, confié depuis le Board : la session part dans une copie,
/// comme depuis l'écran « nouvelle session », au lieu d'être refusée au démarrage.
#[gpui_kit::test]
fn un_gros_projet_confie_depuis_le_board_part_dans_une_copie(cx: &mut TestAppContext) {
    use inser_agents::backlog::{DelegateOutcome, DelegationChoice};
    let env = Env::new(cx);
    env.app.mock.set_override("harness_folder_kind", Some(Arc::new(|_, _| {
        Box::pin(async { Ok(serde_json::json!({ "kind": "worktree", "branch": "main" })) })
    })));
    let mut delegate = |env: &Env, title: &str| {
        let project = env.folder("");
        let store = &env.app.store;
        let task = store.update(cx, |s, cx| s.add_backlog_task(&project, title, "", cx)).unwrap();
        let wait = |cx: &mut TestAppContext, what: &str, ready: &dyn Fn() -> bool| env.until(cx, what, |_, _| ready());
        let preview = std::rc::Rc::new(std::cell::RefCell::new(None));
        store.update(cx, |s, cx| {
            let (reading, preview) = (s.prepare_delegation(&task, Some("claude".into()), cx), preview.clone());
            cx.spawn(async move |_, _| *preview.borrow_mut() = Some(reading.await)).detach();
        });
        wait(cx, "l'aperçu", &|| preview.borrow().is_some());
        let preview = preview.take().unwrap().unwrap();
        let outcome = std::rc::Rc::new(std::cell::RefCell::new(None));
        store.update(cx, |s, cx| {
            let (starting, outcome) = (s.confirm_delegation(preview, DelegationChoice::default(), cx), outcome.clone());
            cx.spawn(async move |_, _| *outcome.borrow_mut() = Some(starting.await)).detach();
        });
        wait(cx, "le départ", &|| outcome.borrow().is_some());
        assert!(matches!(outcome.take(), Some(DelegateOutcome::Started(_))));
        env.app.mock.calls_to("harness_start").last().unwrap()["placement"].clone()
    };
    assert_eq!(delegate(&env, "Petit projet"), "folder");
    std::fs::File::create(env.repo.join("lourd.bin")).unwrap().set_len(3 << 30).unwrap();
    assert_eq!(delegate(&env, "Gros projet"), "worktree");
}

/// L'avis de taille suit le projet : sans projet, il n'a plus de sens.
#[gpui_kit::test]
fn l_avis_de_taille_part_avec_le_projet(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    env.app.mock.set_override("harness_folder_kind", Some(Arc::new(|_, _| {
        Box::pin(async { Ok(serde_json::json!({ "kind": "worktree", "branch": "main" })) })
    })));
    std::fs::File::create(env.repo.join("lourd.bin")).unwrap().set_len(3 << 30).unwrap();
    let copy = env.folder("/");
    env.app.store.update(cx, |s, cx| s.set_draft_project(DraftSlot::Primary, Some(copy), cx));
    env.until(cx, "l'avis", |e, cx| e.label(cx, "quick-start-announce").contains("too large"));
    env.app.store.update(cx, |s, cx| s.set_draft_project(DraftSlot::Primary, None, cx));
    env.app.settle(cx);
    assert!(!env.label(cx, "quick-start-announce").contains("too large"));
}

/// Sur un hôte distant, rien ne crée de worktree d'ici : l'avis prévient sans proposer `/wt`.
#[cfg(not(target_os = "linux"))]
#[gpui_kit::test]
fn sur_un_hote_distant_l_avis_ne_propose_pas_wt(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let folder = env.folder("");
    let share = |cx: &mut TestAppContext, remote: bool| {
        env.app.store.update(cx, |s, cx| {
            let id = s.tasks.keys().next().unwrap().clone();
            let task = s.tasks.get_mut(&id).unwrap();
            (task.repo, task.state) = (folder.clone(), TaskState::Running);
            s.meta.entry(id).or_default().placement = Some(Placement::Folder);
            (s.rpc_protocol, s.bash, s.harness_launch) = (Some(4), remote, None);
            s.set_draft_project(DraftSlot::Primary, Some(folder.clone()), cx);
            cx.notify();
        });
        env.until(cx, "l'avertissement", |e, cx| e.here(cx, "quick-start-working"));
        (env.label(cx, "quick-start-working").contains("Use a worktree"), env.here(cx, "quick-start-worktree"))
    };
    assert_eq!(share(cx, false), (true, true));
    assert_eq!(share(cx, true), (false, false));
}

/// Un autre dossier choisi pendant la lecture du worktree neuf : le message n'y part pas.
#[gpui_kit::test]
fn un_autre_dossier_choisi_entre_temps_ne_recoit_pas_le_message(cx: &mut TestAppContext) {
    let env = Env::new(cx);
    let other = env.folder(".worktrees/ancien");
    git(&env.repo, &["worktree", "add", "-q", "-b", "wt/ancien", &other]);
    let before = env.app.mock.calls_to("harness_start").len();
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(DraftSlot::Primary.key(), inser_agents::compose::drafts::Draft::text("Message"), cx));
    env.app.store.update(cx, |s, cx| s.stage_worktree(DraftSlot::Primary, Some("essai".into()), cx));
    env.app.settle(cx);
    cx.update_window(env.app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    // Dès que le brouillon passe dans le worktree neuf, un autre est choisi.
    let made = env.folder(".worktrees/essai");
    let moved = std::rc::Rc::new(std::cell::Cell::new(false));
    let _watch = cx.update(|cx| {
        let (moved, made, other) = (moved.clone(), made.clone(), other.clone());
        cx.observe(&env.app.store, move |store, cx| {
            if !moved.get() && store.read(cx).draft_project(DraftSlot::Primary) == Some(&made) {
                moved.set(true);
                store.update(cx, |s, cx| s.set_draft_project(DraftSlot::Primary, Some(other.clone()), cx));
            }
        })
    });
    env.until(cx, "le changement", |_, _| moved.get());
    for _ in 0..40 {
        env.app.settle(cx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(env.app.mock.calls_to("harness_start").len(), before);
    assert_eq!(env.draft_folder(cx), Some(other));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(DraftSlot::Primary.key()).text), "Message");
}
