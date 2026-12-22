//! Le lien de développement sur des paquets et des profils jetables : les daemons sont des
//! scripts `sh`, l'épingle « publiée » une archive servie par un faux réseau.
use super::super::package::testing::*;
use super::super::*;
use super::*;
use std::os::unix::fs::symlink;

const AVAILABLE: &str = r#""available":true"#;

/// Un Kernel qui se nomme `version` ; `available` : ce que dit son `harness_status`.
fn kernel(version: &str, available: &str) -> String {
    format!(
        r#"#!/bin/sh
data="$ORCHARNESS_KERNEL_DATA"
mkdir -p "$data"
printf '%s\n' "{version}" >> "$data/started"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in *'"server_shutdown_for_update"'*)
    [ -e "$data/hold" ] && : > "$data/asked"
    while [ -e "$data/hold" ]; do sleep 0.02; done
    [ -e "$data/busy" ] && {{ printf '{{"id":%s,"error":"sessions are working on this machine"}}\n' "$id"; continue; }}
    printf '{{"id":%s,"result":null}}\n' "$id"; exit 0 ;;
  esac
  printf '{{"id":%s,"result":{{"rpcProtocol":4,"version":"orcharness-kernel {version}",{available}}}}}\n' "$id"
done
"#
    )
}

struct Bench {
    work: tempfile::TempDir,
    root: PathBuf,
    fake: Arc<Fake>,
    state: Arc<HarnessState>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.state.shutdown();
    }
}

/// Les variables du développeur décideraient à la place du test.
fn skipped() -> bool {
    package::local() || [KERNEL_DATA, BASH_DATA].iter().any(|v| std::env::var_os(v).is_some())
}

/// Un inser qui épingle le Kernel 0.6.1, à côté d'un dossier de binaire de debug vide.
fn bench() -> Bench {
    bench_pinning(&kernel("0.6.1", AVAILABLE))
}

fn bench_pinning(program: &str) -> Bench {
    let work = tempfile::tempdir().unwrap();
    let root = work.path().join("local/codeharness");
    std::fs::create_dir_all(work.path().join("target/debug")).unwrap();
    let fake = Arc::new(Fake::default());
    let pin = kernel_pin(&fake, "0.6.1+7ce6881", program, None);
    let state = Arc::new(HarnessState::with_source(Some(root.clone()), pinned(&fake, &pin, false)));
    state.declare_dev_link(DevLink::at(work.path().join("target/debug")));
    Bench { work, root, fake, state }
}

impl Bench {
    fn debug(&self) -> PathBuf {
        self.work.path().join("target/debug")
    }

    /// Le paquet `build` du constructeur, dans son propre dossier, puis le lien dessus.
    fn build(&self, build: &str, program: &str) -> PathBuf {
        let dir = self.work.path().join("target").join(format!("orcharness-{build}"));
        orcharness_package(&dir, build, program, None);
        self.link(&dir);
        dir
    }

    fn link(&self, dir: &Path) {
        let part = self.debug().join("selection");
        symlink(dir, &part).unwrap();
        std::fs::rename(part, self.debug().join(LINK)).unwrap();
    }

    fn choose(&self, word: &str) {
        std::fs::write(self.debug().join(CHOICE), word).unwrap();
    }

    fn chosen(&self) -> Option<String> {
        std::fs::read_to_string(self.debug().join(CHOICE)).ok()
    }

    /// Ce que fait la confirmation : préparer, puis prendre ; rend si un paquet a été pris.
    fn take(&self, choice: HarnessSource) -> Result<bool, String> {
        let prepared = self.state.prepare_source(choice)?;
        prepared.as_ref().map_or(Ok(false), |p| self.state.commit_source(p))
    }

    fn restart(&self) -> String {
        self.state.stop().unwrap();
        self.start()
    }

    fn start(&self) -> String {
        self.state.daemon().unwrap();
        self.running()
    }

    fn running(&self) -> String {
        self.state.running().unwrap();
        lock(&self.state.package).as_ref().unwrap().build.clone()
    }

    fn status(&self) -> DevStatus {
        self.state.dev_status().unwrap()
    }

    /// Les Kernels qui ont ouvert le profil, dans l'ordre.
    fn opened(&self) -> Vec<String> {
        let started = std::fs::read_to_string(self.work.path().join("local/orcharness/started")).unwrap_or_default();
        started.lines().map(str::to_owned).collect()
    }

    /// Les fichiers du dossier des paquets, journal et verrou exclus.
    fn installed(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.root)
            .map(|entries| entries.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.retain(|name| name != LOG && !name.starts_with('.'));
        names.sort();
        names
    }
}

const DEV: &str = "0.7.0+aaaaaaa.dirty.20261221T190000Z";

#[test]
fn the_choice_decides_and_without_it_the_link_does_as_before() {
    let b = bench();
    let link = DevLink::at(b.debug());
    // Rien : Dernière, et Dev demandé sans paquet construit ne laisse pas l'app sans harness.
    assert_eq!((link.choice(), link.selected()), (HarnessSource::Latest, Selected::Latest));
    b.choose("dev\n");
    assert_eq!((link.choice(), link.selected()), (HarnessSource::Dev, Selected::Latest));
    std::fs::remove_file(b.debug().join(CHOICE)).unwrap();
    let dir = b.build(DEV, "kernel");
    assert_eq!(link.selected(), Selected::Dev(dir.clone()));
    b.choose("latest");
    assert_eq!(link.selected(), Selected::Latest);
    // Un contenu inconnu, vide ou démesuré vaut l'absence de choix.
    for unreadable in ["", "stable", &"dev ".repeat(20_000)] {
        b.choose(unreadable);
        assert_eq!(link.selected(), Selected::Dev(dir.clone()), "{} octets", unreadable.len());
    }
    link.write(HarnessSource::Latest).unwrap();
    assert_eq!(b.chosen().as_deref(), Some("latest\n"));
    // Un lien relatif se lit depuis son dossier.
    b.choose("dev");
    b.link(Path::new("../ailleurs"));
    assert_eq!(link.selected(), Selected::Dev(b.debug().join("../ailleurs")));
}

#[test]
fn a_state_without_a_link_ignores_the_choice() {
    let work = tempfile::tempdir().unwrap();
    let state = Arc::new(HarnessState::new(Some(work.path().to_path_buf())));
    assert!(!state.offers_source() && state.dev_status().is_none());
    assert_eq!(state.fixed_package_reason(), fixed_package_reason());
    assert!(state.prepare_source(HarnessSource::Dev).unwrap_err().contains("no dev harness"));
    harness_source_watch(&state, Arc::new(|_| panic!("rien à suivre")));
}

#[test]
fn dev_then_latest_then_dev_share_the_profile_and_leave_no_package_behind() {
    if skipped() {
        return;
    }
    let b = bench();
    let dir = b.build(DEV, &kernel("0.7.0", AVAILABLE));
    b.choose("dev");
    assert_eq!(b.start(), DEV);
    let status = b.status();
    assert_eq!(status.running, Some(DevRunning { source: HarnessSource::Dev, build: DEV.into(), dirty: true }));
    assert_eq!((status.waiting, status.build.as_deref()), (None, Some(DEV)));
    assert!(b.installed().is_empty(), "le paquet Dev ne s'installe pas : {:?}", b.installed());
    assert!(lock(&b.state.status).out_of_catalog);
    // Le catalogue et les installations manuelles restent de côté tant que Dev est choisi.
    assert_eq!(b.state.prepare(true), Ok(None));
    assert!(b.state.can_change_package().unwrap_err().contains("Choose Latest under Harness source"));
    assert!(b.fake.asked().is_empty());

    // Dernière s'installe pendant que Dev tourne encore ; l'action redémarre ensuite dessus.
    let dev = b.state.running().unwrap();
    assert_eq!(b.take(HarnessSource::Latest), Ok(true));
    assert!(dev.is_alive() && Arc::ptr_eq(&dev, &b.state.running().unwrap()));
    assert_eq!((b.chosen().as_deref(), b.status().waiting), (Some("latest\n"), None));
    // Entre les deux, la version publiée n'est pas une mise à jour du harness Dev.
    assert_eq!(b.state.prepare(true), Ok(None));
    assert_eq!(b.restart(), "0.6.1+7ce6881");

    // Exactement ce qu'aurait un inser sans lien.
    let plain = bench();
    std::fs::remove_dir_all(plain.debug()).unwrap();
    *lock(&plain.state.dev) = None;
    assert_eq!(plain.start(), "0.6.1+7ce6881");
    // L'état des mises à jour entier, une fois le catalogue relu des deux côtés.
    let settled = |b: &Bench| (b.state.prepare(true), b.installed(), lock(&b.state.status).clone());
    assert_eq!(settled(&b), settled(&plain));
    assert_eq!(lock(&b.state.package).as_ref().unwrap().source, lock(&plain.state.package).as_ref().unwrap().source);
    assert_eq!(b.state.fixed_package_reason(), None);
    assert!(b.state.can_change_package().is_ok());

    // Retour à Dev, sur le même profil : aucun n'a perdu les données de l'autre.
    assert_eq!(b.take(HarnessSource::Dev), Ok(true));
    assert_eq!(b.restart(), DEV);
    assert_eq!(b.opened(), ["0.7.0", "0.6.1", "0.7.0"]);
    assert!(dir.join("harness.json").is_file());
}

/// Une nouvelle build attend son action : les redémarrages ordinaires (hôte, reconnexion) gardent
/// la sélection active. Le choix gardé dans les fichiers vaut au lancement suivant de l'app.
#[test]
fn a_new_build_waits_for_its_action_and_ordinary_restarts_keep_the_active_one() {
    if skipped() {
        return;
    }
    let b = bench();
    b.build("0.7.0+aaaaaaa", &kernel("0.7.0", AVAILABLE));
    b.start();
    let daemon = b.state.running().unwrap();
    b.build("0.7.0+bbbbbbb", &kernel("0.7.0", AVAILABLE));
    let status = b.status();
    assert_eq!((status.waiting, status.build.as_deref()), (Some(HarnessSource::Dev), Some("0.7.0+bbbbbbb")));
    assert_eq!(status.running.map(|r| (r.build, r.dirty)), Some(("0.7.0+aaaaaaa".into(), false)));
    assert!(daemon.is_alive());
    assert_eq!(b.restart(), "0.7.0+aaaaaaa", "un redémarrage ordinaire garde la sélection active");
    // Préparée puis annulée, Dernière ne laisse rien : ni choix, ni sélection, ni build oubliée.
    assert!(b.state.prepare_source(HarnessSource::Latest).unwrap().is_some());
    assert_eq!((b.restart(), b.chosen(), b.status().waiting), ("0.7.0+aaaaaaa".into(), None, Some(HarnessSource::Dev)));
    assert_eq!(b.take(HarnessSource::Dev), Ok(true));
    assert_eq!((b.restart(), b.status().waiting), ("0.7.0+bbbbbbb".into(), None));
    // Le lien retiré (`make dev-harness-off`) puis Dev choisi de nouveau : Dev reste, seul le choix
    // se garde, sans rien redémarrer.
    std::fs::remove_file(b.debug().join(LINK)).unwrap();
    b.choose("latest");
    assert_eq!((b.take(HarnessSource::Dev), b.chosen().as_deref()), (Ok(false), Some("dev\n")));
    let s = b.status();
    assert_eq!((s.choice, s.active, s.linked, s.waiting), (HarnessSource::Dev, HarnessSource::Dev, false, None));
    assert_eq!(b.restart(), "0.7.0+bbbbbbb");
    b.build("0.7.0+ccccccc", &kernel("0.7.0", AVAILABLE));
    assert_eq!(b.take(HarnessSource::Latest), Ok(true));
    b.state.shutdown();
    let again = Arc::new(HarnessState::with_source(Some(b.root.clone()), source(&b.fake)));
    again.declare_dev_link(DevLink::at(b.debug()));
    again.daemon().unwrap();
    assert_eq!(lock(&again.package).as_ref().unwrap().build, "0.6.1+7ce6881");
    again.shutdown();
}

#[test]
fn a_refused_package_keeps_the_running_harness_and_says_how_to_go_on() {
    if skipped() {
        return;
    }
    let b = bench();
    b.build("0.7.0+aaaaaaa", &kernel("0.7.0", AVAILABLE));
    b.start();
    let daemon = b.state.running().unwrap();
    let refused = |expected: &str| {
        let error = b.take(HarnessSource::Dev).unwrap_err();
        assert!(error.contains(expected) && error.contains("choose Latest"), "{expected} : {error}");
        assert!(daemon.is_alive() && b.status().waiting == Some(HarnessSource::Dev));
    };
    // Un fichier modifié après la construction.
    let altered = b.build("0.7.0+bbbbbbb", &kernel("0.7.0", AVAILABLE));
    std::fs::write(altered.join("bin/orcharness-kerneld"), "autre").unwrap();
    refused("does not match its checksum");
    // Un protocole plus récent que celui de cette version d'inser.
    let newer = b.build("0.8.0+ccccccc", "kernel");
    let manifest = std::fs::read_to_string(newer.join("harness.json")).unwrap();
    std::fs::write(newer.join("harness.json"), manifest.replace(r#""rpcProtocol":4"#, r#""rpcProtocol":5"#)).unwrap();
    refused("uses RPC protocol 5");
    // Un programme qui contredit son manifeste.
    b.build("0.8.0+ddddddd", &protocol_answer("2"));
    refused("answers RPC protocol 2");
    // Un dossier disparu.
    std::fs::remove_dir_all(b.build("0.8.0+eeeeeee", "kernel")).unwrap();
    refused("harness.json");
    // Un paquet réparé passe.
    b.build("0.7.0+fffffff", &kernel("0.7.0", AVAILABLE));
    assert_eq!(b.take(HarnessSource::Dev), Ok(true));
    assert!(daemon.is_alive());
}

#[test]
fn a_broken_package_at_startup_offers_latest_which_then_starts() {
    if skipped() {
        return;
    }
    let b = bench();
    std::fs::remove_dir_all(b.build(DEV, "kernel")).unwrap();
    let error = b.state.daemon().err().unwrap();
    assert!(error.contains("The dev package cannot be used") && error.contains("choose Latest"), "{error}");
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let diagnosis = runtime.block_on(harness_diagnose(&b.state)).unwrap();
    assert!(diagnosis.local, "rien à réinstaller");
    let package = &diagnosis.steps[0];
    assert_eq!((package.status, package.detail.as_deref()), (StepStatus::Failed, Some("the dev package cannot be used")));
    assert!(package.excerpt.as_deref().is_some_and(|e| e == error && !e.contains("INSER_HARNESS_PACKAGE")));
    // Le même paquet ne se représente pas de lui-même ; Dernière, elle, change ce qui démarrerait.
    assert_eq!(b.status().waiting, None);
    assert_eq!(b.take(HarnessSource::Latest), Ok(true));
    assert_eq!(b.start(), "0.6.1+7ce6881");
    // Dernière choisie, une build arrivée ensuite ne change rien, pas même au redémarrage.
    b.build("0.7.0+ccccccc", &kernel("0.7.0", AVAILABLE));
    assert_eq!((b.status().waiting, b.restart()), (None, "0.6.1+7ce6881".into()));
}

#[test]
fn an_unreachable_release_leaves_the_choice_and_the_dev_harness() {
    if skipped() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let b = bench();
    b.build(DEV, &kernel("0.7.0", AVAILABLE));
    // Un inser qui n'a encore rien installé, sans réseau.
    let state = Arc::new(HarnessState::with_source(Some(work.path().join("local/codeharness")), source(&Arc::new(Fake::default()))));
    state.declare_dev_link(DevLink::at(b.debug()));
    let daemon = state.daemon().unwrap();
    let error = state.prepare_source(HarnessSource::Latest).unwrap_err();
    assert!(error.starts_with("The published harness cannot be used: "), "{error}");
    assert!(daemon.is_alive() && b.chosen().is_none());
    assert_eq!(state.dev_status().unwrap().waiting, None);
    state.shutdown();
}

/// Un journal écrit par une version plus récente : le vrai Kernel s'arrête au démarrage en le
/// disant, sans y toucher. La fenêtre propose alors de revenir à Dev.
#[test]
fn a_profile_written_by_a_newer_harness_is_said_not_touched() {
    if skipped() {
        return;
    }
    let b = bench_pinning("#!/bin/sh\necho 'orcharness-kerneld 0.6.1: stdio (sandbox: seatbelt)' >&2\necho 'orcharness-kerneld: journal schema 2 is newer than this version' >&2\nexit 1\n");
    b.build(DEV, &kernel("0.7.0", AVAILABLE));
    b.start();
    assert_eq!(b.status().trouble, None);
    b.take(HarnessSource::Latest).unwrap();
    b.state.stop().unwrap();
    assert!(b.state.daemon().is_err());
    let newer = Trouble::NewerProfile("journal schema 2 is newer than this version".into());
    assert_eq!((b.status().trouble, b.status().running), (Some((HarnessSource::Latest, newer)), None));
    // Un Dev qui échoue ensuite sans rien écrire n'hérite pas du refus du lancement d'avant.
    b.build("0.7.0+bbbbbbb", "#!/bin/sh\n[ \"$1\" = --rpc-protocol ] && { echo 4; exit 0; }\nexit 1\n");
    assert_eq!(b.take(HarnessSource::Dev), Ok(true));
    assert!(b.state.daemon().is_err());
    assert_eq!(b.status().trouble, None);
    b.build(DEV, &kernel("0.7.0", AVAILABLE));
    assert_eq!(b.take(HarnessSource::Dev), Ok(true));
    b.start();
    assert_eq!(b.status().trouble, None);
}

/// Un téléchargement publié qui finit après le démarrage de Dev ne montre rien : ni progression,
/// ni version prête.
#[test]
fn a_download_finishing_under_dev_shows_nothing() {
    if skipped() {
        return;
    }
    let b = bench();
    b.start();
    b.state.shutdown();
    let newer = kernel_pin(&b.fake, "0.6.2+bbbbbbb", &kernel("0.6.2", AVAILABLE), None);
    let state = Arc::new(HarnessState::with_source(Some(b.root.clone()), pinned(&b.fake, &newer, false)));
    state.declare_dev_link(DevLink::at(b.debug()));
    *lock(&b.fake.stall) = Some(newer.url.clone());
    state.daemon().unwrap();
    let wait = |done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "{:?}", lock(&state.status));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&|| matches!(lock(&state.status).phase, Phase::Downloading { .. }));
    b.build(DEV, &kernel("0.7.0", AVAILABLE));
    assert_eq!(state.commit_source(&state.prepare_source(HarnessSource::Dev).unwrap().unwrap()), Ok(true));
    state.stop().unwrap();
    state.daemon().unwrap();
    let dev = || UpdateStatus { channel: Channel::Stable, installed: Some(DEV.into()), out_of_catalog: true, ..UpdateStatus::default() };
    assert_eq!(*lock(&state.status), dev());
    // Dernière préparée pendant le téléchargement : la confirmation nomme la version installée.
    let latest = state.prepare_source(HarnessSource::Latest).unwrap().unwrap();
    assert_eq!(latest.build, "0.6.1+7ce6881");
    *lock(&b.fake.stall) = None;
    wait(&|| package::current_name(&b.root).as_deref() == Some("0.6.2_bbbbbbb"));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(*lock(&state.status), dev());
    // Puis la suivante a pris sa place : le clic ne prend rien, la préparation la nomme.
    assert_eq!(state.commit_source(&latest), Ok(false));
    assert_eq!((state.active().map(|s| s.source()), b.chosen().as_deref()), (Some(HarnessSource::Dev), Some("dev\n")));
    assert_eq!(state.prepare_source(HarnessSource::Latest).unwrap().unwrap().build, "0.6.2+bbbbbbb");
    // Seuls les rappels du catalogue se taisent : un retour arrière d'un démarrage se dit.
    let rollback = Rollback { failed: "0.6.2+bbbbbbb".into(), restored: "0.6.1+7ce6881".into(), reason: "x".into(), tail: None };
    state.report(|s| s.rollback = Some(rollback.clone()));
    assert_eq!(lock(&state.status).rollback, Some(rollback));
    state.shutdown();
}

/// Un Kernel qui répond sans pouvoir servir n'accuse pas le profil.
#[test]
fn an_unavailable_harness_gives_its_own_reason() {
    if skipped() {
        return;
    }
    let b = bench();
    b.build(DEV, &kernel("0.7.0", r#""available":false,"reason":"sandbox unavailable""#));
    b.start();
    assert_eq!(b.status().trouble, Some((HarnessSource::Dev, Trouble::Unavailable("sandbox unavailable".into()))));
}

/// Sous Bash, un Kernel qui refuse le journal prive des réglages, pas des sessions.
#[test]
fn a_kernel_refused_beside_bash_only_costs_the_settings() {
    if skipped() {
        return;
    }
    let b = bench();
    let kernel = "#!/bin/sh\necho 'orcharness-kerneld: journal schema 2 is newer than this version' >&2\nexit 1\n";
    let bash = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  printf '{"id":%s,"result":{"rpcProtocol":4,"version":"orcharness-bash 0.7.0","available":true}}\n' "$id"
done
"#;
    let dir = b.work.path().join("target/orcharness-bash");
    orcharness_package(&dir, DEV, kernel, Some(bash));
    b.link(&dir);
    b.state.set_kind(HarnessKind::Bash);
    assert_eq!(b.start(), DEV);
    assert_eq!(b.state.launched().map(|l| l.kind), Some(HarnessKind::Bash));
    assert_eq!(b.status().trouble, Some((HarnessSource::Dev, Trouble::Settings("journal schema 2 is newer than this version".into()))));
}

/// Un service en arrière-plan garde le paquet qui l'a lancé : le choix ne change pas sous lui.
#[test]
fn a_background_service_keeps_its_package_and_the_choice() {
    if skipped() {
        return;
    }
    let b = bench();
    b.build(DEV, &kernel("0.7.0", AVAILABLE));
    b.start();
    let (dir, _) = b.state.service_paths().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    // Un propriétaire dont l'état ne se lit pas n'est jamais tenu pour absent.
    std::fs::write(dir.join("owner.json"), "illisible").unwrap();
    assert!(b.take(HarnessSource::Latest).is_err());
    // « Continuer » choisi : pas de changement de source non plus.
    std::fs::remove_dir_all(&dir).unwrap();
    super::super::service::write_mode(&dir, &b.state.service_paths().unwrap().1, super::super::service::Mode::Persistent).unwrap();
    assert!(b.take(HarnessSource::Latest).unwrap_err().contains("Keep running is chosen"));
    assert_eq!(b.chosen(), None);
    assert_eq!(b.running(), DEV);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(b.take(HarnessSource::Latest), Ok(true));
}

#[test]
fn the_window_follows_the_builder_and_the_choice() {
    if skipped() {
        return;
    }
    let b = bench();
    b.build(DEV, &kernel("0.7.0", AVAILABLE));
    b.start();
    let seen: Arc<Mutex<Vec<DevStatus>>> = Arc::default();
    let sink = Arc::clone(&seen);
    harness_source_watch(&b.state, Arc::new(move |status| lock(&sink).push(status)));
    assert_eq!(lock(&seen).len(), 1, "l'état tout de suite");
    let until = |done: &dyn Fn(&DevStatus) -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !lock(&seen).last().is_some_and(done) {
            assert!(std::time::Instant::now() < deadline, "{:?}", lock(&seen).last());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let builder = |text: &str| std::fs::write(b.debug().join(BUILD), text).unwrap();
    builder(r#"{"state":"building","build":null,"revision":"bbbbbbb","dirty":true,"startedAt":1797878400000,"endedAt":null,"package":null,"error":null}"#);
    until(&|s| s.builder.as_ref().is_some_and(|b| b.state == BuildState::Building && b.dirty && b.revision == "bbbbbbb"));
    builder(r#"{"state":"failed","build":null,"revision":"bbbbbbb","dirty":true,"startedAt":1,"endedAt":2,"package":null,"error":"error[E0308]"}"#);
    until(&|s| s.builder.as_ref().is_some_and(|b| b.error.as_deref() == Some("error[E0308]")));
    // Un échec n'a rien changé à ce qui tourne ; un fichier illisible n'est pas un état.
    assert_eq!(b.status().waiting, None);
    builder("{");
    until(&|s| s.builder.is_none());
    b.choose("latest");
    until(&|s| s.choice == HarnessSource::Latest && s.waiting == Some(HarnessSource::Latest));
    let count = lock(&seen).len();
    std::thread::sleep(POLL * 2);
    assert_eq!(lock(&seen).len(), count, "rien n'est renvoyé sans changement");
}
