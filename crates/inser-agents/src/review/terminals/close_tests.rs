//! US78 · défaut D1 : fermer un terminal du mode Agents arrête son shell, et libérer une session
//! rend la main une fois ses terminaux arrêtés.
//!
//! Vrai pty local ouvert par [`TaskTerminals::start`] sur un `Core` réel (le code de
//! l'application), vrai `/bin/zsh` interactif, vrai serveur TCP sur `127.0.0.1`. Le serveur est
//! ce binaire de test lui-même (rôle `serveur`) : il choisit son port (port 0, aucune course),
//! l'écrit dans un fichier, et finit seul quand son entrée se ferme ou au bout de
//! [`SERVER_LIFETIME`].
//!
//! Isolement : chaque scénario tourne dans une réexécution de ce binaire, environnement vidé
//! (`PATH` système, `HOME` et `ZDOTDIR` jetables avec un `.zshrc` vide, `SHELL=/bin/zsh`). Aucun
//! fichier de l'utilisateur n'est lu ni écrit.
//!
//! Aucun test n'envoie de signal : l'arrêt passe par la fermeture du terminal elle-même. Les PID
//! ne sont que lus (`ps`). Le shell vient de l'état du store, jamais d'une sortie.
//!
//! Échéances : [`NEVER`] ne sépare que « lent » de « jamais ». Après une fermeture, l'exécuteur
//! n'avance que tâche par tâche (`tick`), jamais par `run_until_parked`, qui avancerait l'horloge
//! simulée jusqu'à l'échéance de [`EXIT_WAIT_MS`] : ce qui est prouvé ici est la fin du shell, pas
//! l'expiration de l'attente.
#![cfg(target_os = "macos")]

use std::cell::Cell;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::TestAppContext;
use inser_core::{Core, Paths};

use super::*;
use crate::harness::Placement;
use crate::review::test_env::*;

const ROLE: &str = "INSER_US78_ROLE";
const DIR: &str = "INSER_US78_DIR";
const PORTFILE: &str = "INSER_US78_PORTFILE";
const SERVER_TEST: &str = "us78_role_serveur";
/// Au-delà, ce n'est plus lent : ça n'arrivera pas.
const NEVER: Duration = Duration::from_secs(30);
/// Un serveur de test finit seul au plus tard à ce terme, même si rien ne l'arrête.
const SERVER_LIFETIME: Duration = Duration::from_secs(120);

/// Le nom complet d'un test de ce module, pour `--exact`.
fn test_name(name: &str) -> String {
    let module = module_path!().split_once("::").map_or(module_path!(), |(_, rest)| rest);
    format!("{module}::{name}")
}

/// Rôle `serveur` : écoute un port choisi par le système, l'écrit dans `$INSER_US78_PORTFILE`,
/// puis accepte jusqu'à la fermeture de son entrée (terminal raccroché) ou [`SERVER_LIFETIME`].
/// Sans le rôle, ce test ne fait rien.
#[test]
fn us78_role_serveur() {
    if std::env::var(ROLE).as_deref() != Ok("serveur") {
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let file = PathBuf::from(std::env::var(PORTFILE).unwrap());
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, port.to_string()).unwrap();
    std::fs::rename(&tmp, &file).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
        }
    });
    std::thread::spawn(|| {
        std::thread::sleep(SERVER_LIFETIME);
        std::process::exit(3);
    });
    let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
    std::process::exit(0);
}

/// Rôle parent : relance `name` seul dans un environnement vidé et jetable, attend sa fin (bornée)
/// et rend sa sortie.
fn run_isolated(name: &str) {
    let lab = tempfile::tempdir().unwrap();
    let home = lab.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    // `.zshrc` vide : ni assistant de premier lancement, ni réglage de l'utilisateur.
    std::fs::write(home.join(".zshrc"), "").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test_name(name), "--nocapture", "--test-threads=1"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", &home)
        .env("ZDOTDIR", &home)
        .env("SHELL", "/bin/zsh")
        .env("TMPDIR", lab.path())
        .env("INSER_HARNESS", "mock")
        .env(ROLE, "scenario")
        .env(DIR, lab.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || std::io::read_to_string(out).unwrap_or_default());
    let err = std::thread::spawn(move || std::io::read_to_string(err).unwrap_or_default());
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > 4 * NEVER {
            // Notre propre enfant, par sa poignée (jamais un PID lu).
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let (out, err) = (out.join().unwrap(), err.join().unwrap());
    eprintln!("--- {name} (réexécution isolée)\n{out}{err}");
    assert!(status.is_some(), "{name} : réexécution arrêtée après {:?}", 4 * NEVER);
    assert!(status.unwrap().success(), "{name} : réexécution en échec");
}

fn scenario() -> bool {
    std::env::var(ROLE).as_deref() == Ok("scenario")
}

/// En vie : `ps` le voit, pas zombie. Lecture seule.
fn alive(pid: u32) -> bool {
    let out = Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().expect("ps");
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        // `ps` sans processus : code 1, rien sur stdout ni stderr. Tout autre échec est une erreur.
        assert!(stat.is_empty() && out.stderr.is_empty(), "ps -p {pid} : {}", String::from_utf8_lossy(&out.stderr));
        return false;
    }
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Les `zsh` vivants enfants de ce processus (le scénario n'en lance pas d'autre). Lecture seule.
fn live_shells() -> Vec<String> {
    let me = std::process::id().to_string();
    let out = Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid=,stat=,comm="]).output().expect("ps");
    assert!(out.status.success(), "ps -A : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            cols.len() >= 4 && cols[1] == me && !cols[2].starts_with('Z') && cols[3].ends_with("zsh")
        })
        .map(str::to_string)
        .collect()
}

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).is_ok()
}

/// Un drapeau levé quand `task` finit.
fn finished(task: Task<()>, cx: &mut TestAppContext) -> Rc<Cell<bool>> {
    let flag = Rc::new(Cell::new(false));
    let set = flag.clone();
    cx.update(|cx| {
        cx.spawn(async move |_| {
            task.await;
            set.set(true);
        })
        .detach()
    });
    flag
}

/// Avance tâche par tâche (sans toucher à l'horloge simulée) jusqu'à `done`, en temps réel borné.
fn step_until(cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) -> Duration {
    let start = Instant::now();
    loop {
        if done(cx) {
            return start.elapsed();
        }
        assert!(start.elapsed() < NEVER, "{what} : toujours pas après {NEVER:?} ; zsh vivants : {:?}", live_shells());
        if !cx.executor().tick() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Un scénario : `Core` réel, session « sur place » dans un dossier jetable.
struct Lab {
    dir: PathBuf,
    store: Entity<AgentsStore>,
    terms: Entity<TaskTerminals>,
    task: String,
    _core: Arc<Core>,
}

impl Lab {
    async fn new(cx: &mut TestAppContext) -> Lab {
        cx.executor().allow_parking();
        let dir = PathBuf::from(std::env::var(DIR).expect("rôle scénario sans dossier"));
        let store = fresh_with(cx, options());
        cx.update(TaskTerminals::init);
        let folder = dir.join("session");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = std::fs::canonicalize(&folder).unwrap().display().to_string();
        let core = Arc::new(Core::new(Paths { data_dir: Some(dir.join("roaming")), local_data_dir: Some(dir.join("local")) }).unwrap());
        cx.update(|cx| cx.set_global(inser_ui::core::CoreHandle(core.clone())));
        let task = session(&store, cx, &folder, Placement::Folder).await;
        let terms = cx.update(TaskTerminals::global);
        Lab { dir, store, terms, task, _core: core }
    }

    /// Ouvre un terminal et attend son shell ; rend son numéro et le PID du shell (lu dans le store).
    fn open(&self, cx: &mut TestAppContext) -> (u64, u32) {
        let id = cx.update(ReviewTabs::global).update(cx, |t, cx| t.open_terminal(&self.task, cx));
        let task = self.task.clone();
        self.terms.update(cx, |t, cx| t.start(id, &task, 80, 24, cx));
        let start = Instant::now();
        loop {
            settle(cx);
            let state = self.terms.read_with(cx, |t, _| (t.views.get(&id).cloned(), t.sessions.get(&id).and_then(|s| s.process)));
            if let (Some(TermView::Running { shell: Some(_), .. }), Some((pid, _))) = &state {
                assert!(alive(*pid), "shell {pid} lancé puis disparu");
                return (id, *pid);
            }
            assert!(start.elapsed() < NEVER, "shell non lancé : {state:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Lance au premier plan du terminal `id` un serveur ; rend son port, une fois qu'il écoute.
    fn serve(&self, id: u64, cx: &mut TestAppContext) -> u16 {
        let portfile = self.dir.join(format!("port-{id}"));
        let line = format!(
            "{ROLE}=serveur {PORTFILE}='{}' '{}' --exact {} --nocapture --test-threads=1\n",
            portfile.display(),
            std::env::current_exe().unwrap().display(),
            test_name(SERVER_TEST)
        );
        self.terms.update(cx, |t, cx| t.write(id, line, cx));
        let start = Instant::now();
        loop {
            settle(cx);
            if let Some(port) = std::fs::read_to_string(&portfile).ok().and_then(|p| p.trim().parse::<u16>().ok())
                && listening(port)
            {
                return port;
            }
            assert!(start.elapsed() < NEVER, "serveur absent ; zsh vivants : {:?}", live_shells());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Plus rien du terminal `id` : ni session, ni vue, ni onglet, ni serveur détenu.
    fn assert_gone(&self, id: u64, cx: &mut TestAppContext) {
        let task = self.task.clone();
        let left = self.terms.read_with(cx, |t, _| (t.sessions.contains_key(&id), t.views.get(&id).cloned(), t.server_owners(&task)));
        assert_eq!(left, (false, None, vec![]), "terminal {id} encore tenu");
        let tabs = cx.update(ReviewTabs::global);
        assert!(!tabs.read_with(cx, |t, _| t.tabs(&task).open.contains(&ReviewTab::Terminal { id })), "onglet {id} encore ouvert");
    }
}

/// D1 : la croix de l'onglet (`close_terminal`, appelée par `ContextPanel::change`) sur un
/// terminal dont le shell porte un serveur au premier plan. Le shell finit, le port se libère, et
/// les deux fermetures (la croix cliquée deux fois) rendent la main.
#[gpui_kit::test]
async fn us78_fermer_l_onglet_arrete_le_shell_et_libere_le_port(cx: &mut TestAppContext) {
    if !scenario() {
        return run_isolated("us78_fermer_l_onglet_arrete_le_shell_et_libere_le_port");
    }
    let lab = Lab::new(cx).await;
    let (id, shell) = lab.open(cx);
    let port = lab.serve(id, cx);

    // Une seule fermeture : sur la base, une seconde fermeture contournait l'attente et masquait D1.
    let close = lab.terms.update(cx, |t, cx| t.close_terminal(id, cx));
    let closed = finished(close, cx);
    let took = step_until(cx, "fermeture de l'onglet", |_| closed.get() && !alive(shell) && !listening(port));
    eprintln!("us78 · onglet : shell {shell} fini, port {port} libre, fermeture rendue en {took:?}");
    lab.assert_gone(id, cx);
    // La croix cliquée une seconde fois, après coup : rien à attendre.
    let again = lab.terms.update(cx, |t, cx| t.close_terminal(id, cx));
    let again = finished(again, cx);
    step_until(cx, "seconde fermeture", |_| again.get());
    lab.assert_gone(id, cx);
}

/// Libérer la session (`AgentsStore::release_session`, attendu avant la suppression, la libération
/// de la copie, la restauration, l'annulation et le rebasage) rend la main et arrête ses
/// terminaux. Sur la base, elle attendait la fin d'un shell que personne n'arrêtait.
#[gpui_kit::test]
async fn us78_liberer_la_session_rend_la_main_et_arrete_ses_terminaux(cx: &mut TestAppContext) {
    if !scenario() {
        return run_isolated("us78_liberer_la_session_rend_la_main_et_arrete_ses_terminaux");
    }
    let lab = Lab::new(cx).await;
    let (a, shell_a) = lab.open(cx);
    let port = lab.serve(a, cx);
    let (b, shell_b) = lab.open(cx);

    let task = lab.task.clone();
    let release = lab.store.update(cx, |s, cx| s.release_session(&task, cx));
    let released = finished(release, cx);
    let took = step_until(cx, "libération de la session", |_| released.get());
    assert!(!alive(shell_a) && !alive(shell_b), "libération rendue avec un shell vivant : {:?}", live_shells());
    step_until(cx, "port libéré", |_| !listening(port));
    eprintln!("us78 · session : rendue en {took:?}, shells {shell_a} et {shell_b} finis, port {port} libre");
    lab.assert_gone(a, cx);
    lab.assert_gone(b, cx);
    assert!(lab.terms.read_with(cx, |t, _| t.terminals_of(&task).is_empty()));
}

/// Fermer pendant le lancement, puis libérer aussitôt la session. La fermeture part entre la
/// résolution du dossier et la naissance du shell (à l'affichage de `Running { shell: None }`) :
/// le shell naît après elle et doit être arrêté dès qu'il existe, et la libération ne rend pas la
/// main avant. Une fois la libération rendue, l'exécuteur ne tourne plus : un shell encore vivant
/// à ce moment ne serait plus arrêté par personne dans cette fenêtre d'observation.
#[gpui_kit::test]
async fn us78_fermer_pendant_le_lancement_puis_liberer(cx: &mut TestAppContext) {
    if !scenario() {
        return run_isolated("us78_fermer_pendant_le_lancement_puis_liberer");
    }
    let lab = Lab::new(cx).await;
    let id = cx.update(ReviewTabs::global).update(cx, |t, cx| t.open_terminal(&lab.task, cx));
    let closed = Rc::new(Cell::new(false));
    let released = Rc::new(Cell::new(false));
    let triggered = Rc::new(Cell::new(false));
    let _subscription = {
        let (store, task) = (lab.store.clone(), lab.task.clone());
        let (closed, released, triggered) = (closed.clone(), released.clone(), triggered.clone());
        cx.update(|cx| {
            cx.subscribe(&lab.terms, move |terms, event: &TaskTerminalsEvent, cx| {
                let TaskTerminalsEvent::View { id: seen } = event else { return };
                let launching = matches!(terms.read(cx).views.get(seen), Some(TermView::Running { shell: None, .. }));
                if *seen != id || !launching || triggered.replace(true) {
                    return;
                }
                let close = terms.update(cx, |t, cx| t.close_terminal(id, cx));
                let release = store.update(cx, |s, cx| s.release_session(&task, cx));
                let (closed, released) = (closed.clone(), released.clone());
                cx.spawn(async move |_| {
                    close.await;
                    closed.set(true);
                })
                .detach();
                cx.spawn(async move |_| {
                    release.await;
                    released.set(true);
                })
                .detach();
            })
        })
    };
    let task = lab.task.clone();
    lab.terms.update(cx, |t, cx| t.start(id, &task, 80, 24, cx));
    // Jusqu'à la fermeture, le mock avance et l'horloge aussi ; ensuite, tâche par tâche.
    let start = Instant::now();
    while !triggered.get() {
        if !cx.executor().tick() {
            mock(cx).settle();
            cx.executor().advance_clock(Duration::from_millis(5));
        }
        assert!(start.elapsed() < NEVER, "dossier jamais résolu : {:?}", lab.terms.read_with(cx, |t, _| t.views.get(&id).cloned()));
    }
    let took = step_until(cx, "libération après fermeture pendant le lancement", |_| released.get());
    // L'exécuteur ne tourne plus : un shell né et pas encore arrêté resterait visible ici.
    let watch = Instant::now();
    while watch.elapsed() < Duration::from_secs(2) {
        let shells = live_shells();
        assert!(shells.is_empty(), "libération rendue {took:?} après la fermeture, avec un shell vivant : {shells:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    step_until(cx, "fermeture rendue", |_| closed.get());
    eprintln!("us78 · lancement : libération rendue en {took:?}, aucun shell vivant ensuite");
    lab.assert_gone(id, cx);
}
