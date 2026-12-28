use super::*;

fn status(running: HarnessSource, build: &str) -> DevStatus {
    DevStatus {
        choice: running,
        active: running,
        build: Some("0.0.2+a161c85".into()),
        linked: true,
        builder: None,
        running: Some(DevRunning { source: running, build: build.into(), dirty: build.contains(".dirty") }),
        waiting: None,
        trouble: None,
    }
}

fn builder(state: BuildState) -> DevBuild {
    DevBuild {
        state,
        build: None,
        revision: "a161c85".into(),
        dirty: true,
        started_at: None,
        ended_at: None,
        package: None,
        error: None,
    }
}

#[test]
fn la_page_dit_la_build_le_constructeur_et_ce_qui_attend() {
    use inser_core::i18n::{Language, with_language};
    let mut s = status(HarnessSource::Dev, "0.0.2+a161c85.dirty.20261221T190000Z");
    assert_eq!(running_line(&s), "Running · Dev 0.0.2+a161c85.dirty.20261221T190000Z · built with local changes");
    assert_eq!((builder_line(&s), builder_error(&s), waiting_line(&s)), (None, None, None));
    s.builder = Some(builder(BuildState::Building));
    assert_eq!(builder_line(&s), Some(("Building a161c85 with local changes…".into(), false)));
    // L'heure du départ : une construction abandonnée se reconnaît.
    s.builder.as_mut().unwrap().started_at = Some(1_797_878_400_000);
    assert!(builder_line(&s).unwrap().0.starts_with("Building a161c85 with local changes since "));
    s.builder = Some(DevBuild { build: Some("0.0.2+a161c85".into()), dirty: false, ..builder(BuildState::Ready) });
    assert_eq!(builder_line(&s), Some(("Last build · 0.0.2+a161c85".into(), false)));
    let output = "error[E0308]: mismatched types\n\n --> kernel/a.rs  \n1\n2\n3\n4\n5\n6\n7\n";
    s.builder = Some(DevBuild { error: Some(output.into()), ..builder(BuildState::Failed) });
    let (line, failed) = builder_line(&s).unwrap();
    assert!(failed && line.contains("The last working package stays in use"), "{line}");
    assert_eq!(builder_error(&s).as_deref(), Some("error[E0308]: mismatched types\n --> kernel/a.rs\n1\n2\n3\n4\n5\n6\n…"));
    // Le dépôt voisin manque : ni révision, ni modifications.
    s.builder = Some(DevBuild { revision: String::new(), dirty: false, ..builder(BuildState::Failed) });
    assert!(builder_line(&s).unwrap().0.starts_with("Could not build the dev package."));
    with_language(Language::French, || assert!(builder_line(&s).unwrap().0.starts_with("Construction du paquet Dev impossible.")));

    s.waiting = Some(HarnessSource::Dev);
    assert_eq!(waiting_line(&s).as_deref(), Some("A new Dev build is ready: 0.0.2+a161c85."));
    assert_eq!(use_label(HarnessSource::Dev), "Use the new Dev build");
    s.waiting = Some(HarnessSource::Latest);
    with_language(Language::French, || {
        assert_eq!(waiting_line(&s).as_deref(), Some("Dernière est choisie pour le prochain démarrage."));
        assert!(running_line(&s).starts_with("En service · Dev ") && running_line(&s).ends_with("construit avec des modifications locales"));
    });
}

/// La première compilation dure une minute : Dernière tourne, jamais en silence.
#[test]
fn dev_choisi_sans_paquet_se_dit_et_dit_comment_en_construire_un() {
    let s = DevStatus { choice: HarnessSource::Dev, linked: false, build: None, ..status(HarnessSource::Latest, "0.0.2+0c89134") };
    assert!(missing_line(&s).unwrap().contains("Run make dev-harness"));
    let first = DevStatus { builder: Some(builder(BuildState::Building)), ..s.clone() };
    assert_eq!(missing_line(&first), Some("Latest runs until the first dev package is built. Then use the new Dev build."));
    let shown = badge(&first).unwrap();
    assert_eq!((shown.label, shown.warned), ("Latest", false));
    assert_eq!(shown.name, "Harness source: Dev is chosen, Latest 0.0.2+0c89134 still runs");
    assert!(shown.tip.contains("Building a161c85") && shown.tip.contains("until the first dev package"), "{}", shown.tip);
    // Un échec sans aucun paquet n'en promet pas un.
    let failed = DevStatus { builder: Some(builder(BuildState::Failed)), ..s.clone() };
    assert_eq!(builder_line(&failed), Some(("Could not build a161c85 with local changes.".into(), true)));
    assert!(missing_line(&failed).unwrap().contains("Run make dev-harness"));
    assert_eq!(missing_line(&DevStatus { choice: HarnessSource::Latest, ..s.clone() }), None);
    assert_eq!(missing_line(&DevStatus { linked: true, ..s.clone() }), None);
    // Lien retiré sous une build Dev qui tourne, ou harness arrêté : rien ne dit que Dernière tourne.
    let dev = DevStatus { running: Some(DevRunning { source: HarnessSource::Dev, build: "0.0.2+a161c85".into(), dirty: false }), ..s.clone() };
    assert_eq!(missing_line(&dev), None);
    assert_eq!(missing_line(&DevStatus { running: None, ..s }), None);
}

#[test]
fn le_repere_ne_parait_que_si_le_harness_de_developpement_est_en_jeu() {
    let dev = status(HarnessSource::Dev, "0.0.2+a161c85");
    let shown = badge(&dev).unwrap();
    assert_eq!((shown.name.as_str(), shown.tip.as_str(), shown.warned), ("Harness source: Dev 0.0.2+a161c85", "Running · Dev 0.0.2+a161c85", false));
    assert_eq!(badge(&status(HarnessSource::Latest, "0.0.2+0c89134")), None);
    let waiting = DevStatus { choice: HarnessSource::Latest, waiting: Some(HarnessSource::Latest), ..dev.clone() };
    assert!(badge(&waiting).unwrap().tip.contains("Latest is chosen for the next start."));
    assert_eq!(badge(&DevStatus { running: None, ..dev.clone() }), None);
    // Une compilation en cours ne crie pas ; un échec, un refus ou un profil illisible, si.
    assert!(!badge(&DevStatus { builder: Some(builder(BuildState::Building)), ..dev.clone() }).unwrap().warned);
    for warned in [
        DevStatus { builder: Some(builder(BuildState::Failed)), ..dev.clone() },
        DevStatus { trouble: Some((HarnessSource::Dev, Trouble::Unavailable("sandbox unavailable".into()))), ..dev },
    ] {
        assert!(badge(&warned).unwrap().warned, "{warned:?}");
    }
}

/// La mise à jour d'un moteur compte dès sa demande, avant que la réponse ne le dise.
#[gpui_kit::test]
fn une_mise_a_jour_de_moteur_compte_des_sa_demande(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| {
        crate::persist::set_storage(cx, crate::persist::Storage::memory());
        let store = AgentsStore::global(cx);
        store.update(cx, |s, _| {
            assert!(!engine_updating(s));
            s.setup.insert("claude".into(), crate::store::EngineSetup { op: Some(EngineOp::Update), ..Default::default() });
            assert!(engine_updating(s));
        });
    });
}

#[test]
fn un_profil_ecrit_par_une_version_plus_recente_renvoie_a_l_autre_source() {
    let newer = Trouble::NewerProfile("journal schema 2 is newer than this version".into());
    let stopped = DevStatus {
        running: None,
        trouble: Some((HarnessSource::Latest, newer.clone())),
        ..status(HarnessSource::Latest, "0.0.2+0c89134")
    };
    assert_eq!(trouble_line(&status(HarnessSource::Latest, "0.0.2+0c89134")), None);
    assert_eq!(
        trouble_line(&stopped).as_deref(),
        Some("Latest cannot open these sessions: journal schema 2 is newer than this version. They are unchanged. Choose Dev to use them.")
    );
    // Sans paquet Dev, rien à proposer.
    let alone = DevStatus { linked: false, ..stopped.clone() };
    assert!(other_source(&alone).is_none() && trouble_line(&alone).unwrap().ends_with("They are unchanged."));
    let dev = DevStatus { trouble: Some((HarnessSource::Dev, newer)), ..status(HarnessSource::Dev, "0.0.2+a161c85") };
    assert!(trouble_line(&dev).unwrap().ends_with("Choose Latest to use them."));
    assert_eq!(other_source(&dev), Some(HarnessSource::Latest));
    // Sous Bash, le Kernel des réglages ne ferme pas les sessions : changer de source n'est pas la sortie.
    let settings = DevStatus { trouble: Some((HarnessSource::Latest, Trouble::Settings("journal schema 2 is newer than this version".into()))), ..stopped.clone() };
    let line = trouble_line(&settings).unwrap();
    assert!(line.starts_with("Bash sessions work, but the Kernel beside them") && !line.contains("Choose"), "{line}");
    // Une compilation en échec ne parle du paquet en service que s'il est celui choisi.
    let failed = DevStatus { builder: Some(builder(BuildState::Failed)), ..stopped };
    assert_eq!(builder_line(&failed), Some(("Could not build a161c85 with local changes.".into(), true)));
}

/// Le vrai harness d'`inser-core` sur des paquets jetables : le moment du redémarrage.
#[cfg(unix)]
mod launched {
    use super::*;
    use crate::harness::core::{CoreTransport, TARGET};
    use crate::harness::{HarnessClient, set_harness_client};
    use crate::persist::{Storage, set_storage};
    use crate::store::{AgentsStore, HarnessLink};
    use gpui_kit::TestAppContext;
    use inser_core::Core;
    use inser_core::harness::dev_link::DevLink;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    /// Un Kernel qui note chaque ouverture de son profil.
    fn package(dir: &Path, build: &str) {
        let version = build.split('+').next().unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let program = format!(
            r#"#!/bin/sh
wait_unheld() {{
  [ -e "$1" ] || return 0
  : > "$1.waiting" || exit 1
  while [ -e "$1" ]; do
    [ "$PPID" -gt 1 ] && kill -0 "$PPID" 2>/dev/null || exit 1
    sleep 0.02
  done
}}
[ "$1" = "--rpc-protocol" ] && {{ wait_unheld "$(dirname "$0")/../../hold"; printf '4\n'; exit 0; }}
data="$ORCHARNESS_KERNEL_DATA"
mkdir -p "$data" && printf '%s\n' "{build}" >> "$data/started"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"harness_status"'*) printf '{{"id":%s,"result":{{"rpcProtocol":4,"version":"orcharness-kernel {version}","available":true,"dataDir":"%s"}}}}\n' "$id" "$data" ;;
    *'"server_shutdown_for_update"'*)
      [ -e "$data/hold" ] && : > "$data/asked"
      wait_unheld "$data/hold"
      if [ -e "$data/busy" ]; then printf '{{"id":%s,"error":"sessions are working on this machine"}}\n' "$id"
      else printf '{{"id":%s,"result":null}}\n' "$id"; exit 0; fi ;;
    *'"subscribe"'*) printf '{{"id":%s,"result":{{"tasks":[],"cards":[],"questions":[]}}}}\n' "$id" ;;
    *) printf '{{"id":%s,"result":[]}}\n' "$id" ;;
  esac
done
"#
        );
        std::fs::write(dir.join("bin/orcharness-kerneld"), &program).unwrap();
        std::fs::set_permissions(dir.join("bin/orcharness-kerneld"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let sum = std::process::Command::new("shasum").args(["-a", "256"]).arg(dir.join("bin/orcharness-kerneld")).output()
            .or_else(|_| std::process::Command::new("sha256sum").arg(dir.join("bin/orcharness-kerneld")).output())
            .unwrap();
        let sum = String::from_utf8(sum.stdout).unwrap();
        let sum = sum.split_whitespace().next().unwrap();
        std::fs::write(dir.join("harness.json"), format!(
            r#"{{"format":1,"id":"orcharness","name":"Orcharness","version":"{build}","target":"{TARGET}",
            "launch":{{"protocol":1,"program":"bin/orcharness-kerneld","args":["--stdio"]}},"rpcProtocol":4,
            "files":{{"bin/orcharness-kerneld":{{"sha256":"{sum}","executable":true}}}}}}"#
        )).unwrap();
    }

    struct Bench {
        work: tempfile::TempDir,
        core: Arc<Core>,
        store: Entity<AgentsStore>,
        model: Entity<HarnessSourceModel>,
    }

    impl Bench {
        fn debug(&self) -> PathBuf {
            self.work.path().join("debug")
        }

        fn build(&self, build: &str) {
            let dir = self.work.path().join(format!("orcharness-{build}"));
            package(&dir, build);
            self.link(&dir);
        }

        fn link(&self, dir: &Path) {
            let part = self.debug().join("selection");
            std::os::unix::fs::symlink(dir, &part).unwrap();
            std::fs::rename(part, self.debug().join("orcharness-dev")).unwrap();
        }

        fn chosen(&self) -> Option<String> {
            std::fs::read_to_string(self.debug().join("orcharness-source")).ok()
        }

        fn started(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self.work.path().join("local/orcharness/started")).unwrap_or_default();
            text.lines().map(str::to_owned).collect()
        }

        /// Fait passer le temps jusqu'à `done`, en attendant les vrais daemons.
        fn settle(&self, cx: &mut TestAppContext, what: &str, done: impl Fn(&HarnessSourceModel, &AgentsStore) -> bool) {
            let reached = crate::test_wait::until(Duration::from_millis(25), || {
                cx.executor().advance_clock(Duration::from_secs(1));
                cx.run_until_parked();
                cx.read(|cx| done(self.model.read(cx), self.store.read(cx)))
            });
            assert!(reached, "{what} : {:?}", cx.read(|cx| (self.model.read(cx).status.clone(), self.store.read(cx).link.clone())));
        }

        /// Le harness `build` tourne, et la fenêtre l'a rejoint.
        fn runs(&self, build: &str, cx: &mut TestAppContext) {
            self.settle(cx, build, |m, s| {
                !m.switching && s.link == HarnessLink::Ready
                    && m.status.as_ref().is_some_and(|s| s.waiting.is_none() && s.running.as_ref().is_some_and(|r| r.build == build))
            });
        }

        /// Assez de temps pour qu'un redémarrage de trop ait eu lieu.
        fn stays(&self, cx: &mut TestAppContext) {
            for _ in 0..30 {
                cx.executor().advance_clock(Duration::from_secs(1));
                cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }

    /// Dev lié sur 0.6.0, à côté d'un paquet « publié » 0.5.5 ; `None` si le poste décide à la
    /// place du test.
    fn bench(cx: &mut TestAppContext) -> Option<Bench> {
        if ["INSER_HARNESS_PACKAGE", "ORCHARNESS_KERNEL_DATA", "ORCHARNESS_BASH_DATA"].iter().any(|v| std::env::var_os(v).is_some()) {
            return None;
        }
        cx.executor().allow_parking();
        let work = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::create_dir_all(work.path().join("debug")).unwrap();
        let core = Arc::new(Core::new(inser_core::Paths {
            data_dir: Some(work.path().join("data")),
            local_data_dir: Some(work.path().join("local")),
        }).unwrap());
        let published = work.path().join("published");
        package(&published, "0.5.5+abcdef0");
        core.runtime().block_on(inser_core::harness::harness_package_install(&core.harness, published)).unwrap();
        core.harness.declare_dev_link(DevLink::at(work.path().join("debug")));
        let (store, model) = cx.update(|cx| {
            set_storage(cx, Storage::dir(work.path().join("data/agents")));
            crate::compose::storage::set_local_store(cx, crate::compose::storage::LocalStore::memory());
            cx.set_global(inser_ui::core::CoreHandle(core.clone()));
            set_harness_client(cx, Some(HarnessClient::new(CoreTransport::new(core.clone()))));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            (store, HarnessSourceModel::global(cx))
        });
        let bench = Bench { work, core, store, model };
        bench.build("0.6.0+aaaaaaa");
        Some(bench)
    }

    /// La seule action qui change de source, comme le choix de l'hôte : une nouvelle build attend
    /// son clic, puis Dev, Dernière et Dev de nouveau ; à la fin, l'état entier.
    #[gpui_kit::test]
    async fn dev_puis_derniere_puis_dev_par_l_action(cx: &mut TestAppContext) {
        let Some(b) = bench(cx) else { return };
        b.store.update(cx, |s, cx| s.connect(cx)).detach();
        b.runs("0.6.0+aaaaaaa", cx);
        b.build("0.6.1+bbbbbbb");
        b.settle(cx, "une nouvelle build", |m, _| m.status.as_ref().is_some_and(|s| s.waiting == Some(HarnessSource::Dev)));
        b.stays(cx);
        assert_eq!(b.started(), ["0.6.0+aaaaaaa"]);
        for (source, build) in [(HarnessSource::Dev, "0.6.1+bbbbbbb"), (HarnessSource::Latest, "0.5.5+abcdef0"), (HarnessSource::Dev, "0.6.1+bbbbbbb")] {
            cx.update(|cx| HarnessSourceModel::choose(source, cx));
            b.settle(cx, build, |m, _| m.ready.as_ref().is_some_and(|r| r.prepared.build == build && r.turns == 0));
            let question = b.model.read_with(cx, |m, _| ready_line(m.ready.as_ref().unwrap()));
            assert_eq!(question, format!("{} {build} is ready. Switch now?", source.name()));
            b.stays(cx);
            cx.update(|cx| HarnessSourceModel::answer(true, cx));
            b.runs(build, cx);
        }
        assert_eq!(b.started(), ["0.6.0+aaaaaaa", "0.6.1+bbbbbbb", "0.5.5+abcdef0", "0.6.1+bbbbbbb"]);
        assert_eq!(b.chosen().as_deref(), Some("dev\n"));
        let running = Some(DevRunning { source: HarnessSource::Dev, build: "0.6.1+bbbbbbb".into(), dirty: false });
        let expected = DevStatus {
            choice: HarnessSource::Dev, active: HarnessSource::Dev, build: Some("0.6.1+bbbbbbb".into()), linked: true, builder: None, running, waiting: None, trouble: None,
        };
        b.model.read_with(cx, |m, _| assert_eq!((m.status.clone(), m.error.clone()), (Some(expected), None)));
        b.core.shutdown();
    }

    /// Un tour commence pendant que le paquet se vérifie : la confirmation, ouverte ensuite, le
    /// compte. Il finit avant le clic : la confirmation se met à jour au lieu d'agir. Annuler ne
    /// laisse rien ; confirmer de nouveau prend la build.
    #[gpui_kit::test]
    async fn un_tour_commence_pendant_la_verification_n_est_pas_arrete(cx: &mut TestAppContext) {
        let Some(b) = bench(cx) else { return };
        b.store.update(cx, |s, cx| s.connect(cx)).detach();
        b.runs("0.6.0+aaaaaaa", cx);
        b.build("0.6.1+bbbbbbb");
        b.settle(cx, "une nouvelle build", |m, _| m.status.as_ref().is_some_and(|s| s.waiting == Some(HarnessSource::Dev)));
        let hold = b.work.path().join("hold");
        std::fs::write(&hold, "").unwrap();
        cx.update(|cx| HarnessSourceModel::choose(HarnessSource::Dev, cx));
        let task = crate::harness::TaskView {
            task_id: "desk-tour".into(), repo: "/tmp".into(), engine: "claude".into(), account: None,
            instance: "claude".into(), isolation: None, state: crate::harness::TaskState::Running, error: None,
        };
        b.store.update(cx, |s, cx| {
            s.tasks.insert(task.task_id.clone(), task.clone());
            cx.notify();
        });
        std::fs::remove_file(&hold).unwrap();
        b.settle(cx, "la confirmation", |m, _| m.ready.as_ref().is_some_and(|r| r.turns == 1));
        b.stays(cx);
        assert_eq!(b.started(), ["0.6.0+aaaaaaa"]);
        b.store.update(cx, |s, cx| {
            s.tasks.clear();
            cx.notify();
        });
        cx.update(|cx| HarnessSourceModel::answer(true, cx));
        b.model.read_with(cx, |m, _| assert_eq!(m.ready.as_ref().map(|r| r.turns), Some(0), "mise à jour, sans agir"));
        cx.update(|cx| HarnessSourceModel::answer(false, cx));
        b.stays(cx);
        assert_eq!(b.started(), ["0.6.0+aaaaaaa"]);
        b.model.read_with(cx, |m, _| assert!(m.ready.is_none() && m.status.as_ref().unwrap().waiting == Some(HarnessSource::Dev)));
        // Ouverte sans tour, puis un tour et une mise à jour de moteur commencent : chacun met la
        // confirmation à jour au lieu d'agir ; le clic suivant, averti, prend la build.
        cx.update(|cx| HarnessSourceModel::choose(HarnessSource::Dev, cx));
        b.settle(cx, "la confirmation", |m, _| m.ready.as_ref().is_some_and(|r| r.turns == 0));
        let ready = |cx: &mut gpui_kit::TestAppContext| b.model.read_with(cx, |m, _| m.ready.as_ref().map(|r| r.turns));
        b.store.update(cx, |s, cx| {
            s.tasks.insert(task.task_id.clone(), task.clone());
            s.setup.insert("claude".into(), crate::store::EngineSetup { op: Some(EngineOp::Update), ..Default::default() });
            cx.notify();
        });
        cx.update(|cx| HarnessSourceModel::answer(true, cx));
        assert_eq!(ready(cx), Some(1));
        cx.update(|cx| HarnessSourceModel::answer(true, cx));
        assert_eq!(ready(cx), Some(1), "une mise à jour de moteur retient le changement");
        b.store.update(cx, |s, _| s.setup.clear());
        b.stays(cx);
        assert_eq!(b.started(), ["0.6.0+aaaaaaa"]);
        cx.update(|cx| HarnessSourceModel::answer(true, cx));
        b.runs("0.6.1+bbbbbbb", cx);
        b.core.shutdown();
    }

    /// Le propriétaire lancé par le test, et son Kernel, finissent avec lui. Le test tué net, il le
    /// voit de lui-même (`service_tests::ends_with`).
    #[cfg(all(target_os = "macos", debug_assertions))]
    struct Owner(u32);

    #[cfg(all(target_os = "macos", debug_assertions))]
    impl Drop for Owner {
        fn drop(&mut self) {
            crate::harness::core::bash_launch_tests::service_tests::end_service(self.0);
        }
    }

    /// Le test tué net laisse le fichier qui retient la sonde. Elle doit finir même dans ce cas.
    #[cfg(all(target_os = "macos", debug_assertions))]
    #[test]
    fn la_sonde_bloquee_ne_survit_pas_a_son_test() {
        use std::os::unix::process::CommandExt as _;
        let work = tempfile::tempdir().unwrap();
        let dir = work.path().join("essai");
        package(&dir, "0.6.0+aaaaaaa");
        std::fs::write(work.path().join("hold"), "").unwrap();
        let mut test = std::process::Command::new("/bin/sh").args(["-c", r#""$0" --rpc-protocol & wait"#])
            .arg(dir.join("bin/orcharness-kerneld")).process_group(0).spawn().unwrap();
        let group = Owner(test.id());
        assert!(crate::test_wait::until(Duration::from_millis(10), || work.path().join("hold.waiting").exists()));
        test.kill().unwrap();
        test.wait().unwrap();
        assert!(crate::harness::core::bash_launch_tests::service_tests::service_gone(group.0));
    }

    /// Service en arrière-plan sur A, B construit, arrêt, démarrage : B démarre. Le propriétaire est
    /// un vrai processus, qui lit lui-même le lien à côté de son binaire.
    #[cfg(all(target_os = "macos", debug_assertions))]
    #[gpui_kit::test]
    async fn un_service_arrete_redemarre_sur_le_paquet_reconstruit(cx: &mut TestAppContext) {
        use inser_core::harness::service;
        let Some(b) = bench(cx) else { return };
        let harness = &b.core.harness;
        let exe = b.debug().join("inser");
        let this = std::env::current_exe().unwrap();
        std::fs::hard_link(&this, &exe).or_else(|_| std::fs::copy(&this, &exe).map(|_| ())).unwrap();
        harness.declare_service_entry(crate::harness::core::bash_launch_tests::service_tests::owner_command(exe, &b.core));
        std::fs::create_dir_all(harness.service_paths().unwrap().1).unwrap();
        harness.set_service_mode(service::Mode::Persistent).unwrap();
        let first = Owner(harness.start_service().unwrap().pid);
        b.store.update(cx, |s, cx| s.connect(cx)).detach();
        b.runs("0.6.0+aaaaaaa", cx);
        // Le service en marche garde son paquet ; le nouveau, il le prendra à son prochain départ.
        b.build("0.6.1+bbbbbbb");
        b.settle(cx, "une nouvelle build", |m, _| m.status.as_ref().is_some_and(|s| s.waiting == Some(HarnessSource::Dev)));
        b.stays(cx);
        assert_eq!(b.started(), ["0.6.0+aaaaaaa"]);
        let stop = |owner: Owner| {
            let host = harness.service_summary().unwrap().host.unwrap().unwrap();
            harness.stop_service(&service::StopDecision::of(&host).unwrap()).unwrap();
            assert!(crate::test_wait::until(Duration::from_millis(10), || harness.service_summary().unwrap().view.owner == service::Owner::Absent));
            assert!(crate::harness::core::bash_launch_tests::service_tests::service_gone(owner.0));
        };
        stop(first);
        b.settle(cx, "la fenêtre a perdu le service", |_, s| matches!(s.link, HarnessLink::Lost { .. }));
        let second = Owner(harness.start_service().unwrap().pid);
        b.store.update(cx, |s, cx| s.connect(cx)).detach();
        b.runs("0.6.1+bbbbbbb", cx);
        assert_eq!(b.started(), ["0.6.0+aaaaaaa", "0.6.1+bbbbbbb"]);
        b.core.shutdown();
        stop(second);
    }
}
