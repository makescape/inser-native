//! Tests d'intégration contre le serveur SSH en mémoire de `test_server`.
//! Sans `sh`, les tests qui exécutent des commandes sont sautés (message affiché).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::agent::client::AgentClient;
use russh::keys::ssh_key::{Cipher, Kdf, LineEnding};
use russh::keys::PrivateKey;

use super::config::Resolved;
use super::connect::{AgentConnector, AgentFuture};
use super::known_hosts;
use super::test_server::{
    ed25519, eventually, posix, real_sh, Behavior, Log, SftpFault, SftpOp, SftpOptions, TestServer, GIT_ROOT,
};
use super::*;
use crate::backend::{
    Backend, BackendError, CancelToken, DiskState, DiskVersion, ExecRequest, PtyOptions, SaveBase, SaveOutcome,
    SearchQuery, WatchEvent,
};

struct Env {
    _dir: tempfile::TempDir,
    /// Dossier « distant » servi par le serveur (écrit en POSIX).
    root: String,
    root_path: PathBuf,
    home: PathBuf,
    paths: SshPaths,
}

impl Env {
    fn new(agent: Option<AgentConnector>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("local-home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let root_path = dir.path().join("remote");
        std::fs::create_dir_all(&root_path).unwrap();
        Self {
            root: posix(&root_path),
            root_path,
            paths: SshPaths {
                config: home.join(".ssh").join("config"),
                known_hosts: home.join(".ssh").join("known_hosts"),
                home: home.clone(),
                agent,
            },
            home,
            _dir: dir,
        }
    }

    fn behavior(&self) -> Behavior {
        Behavior {
            password: None,
            user_key: None,
            sh: real_sh(),
            home: self.root.clone(),
            log: Log::default(),
        }
    }

    fn resolved(&self, server: &TestServer, identity_files: Vec<PathBuf>) -> Resolved {
        Resolved {
            alias: "test".into(),
            host_name: "127.0.0.1".into(),
            port: server.addr.port(),
            user: "tester".into(),
            identity_files,
            identities_only: false,
            unsupported: Vec::new(),
        }
    }

    fn trust(&self, server: &TestServer) {
        known_hosts::append(&self.paths.known_hosts, "127.0.0.1", server.addr.port(), &server.host_key).unwrap();
    }

    fn write_key(&self, name: &str, key: &PrivateKey) -> PathBuf {
        let path = self.home.join(".ssh").join(name);
        std::fs::write(&path, key.to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
        path
    }
}

type Events = Arc<Mutex<Vec<SessionEvent>>>;

fn events() -> (EventFn, Events) {
    let events: Events = Arc::default();
    let sink = events.clone();
    (Arc::new(move |e| sink.lock().unwrap().push(e)), events)
}

/// Connexion directe par clé (cas courant des tests de backend).
async fn connected(env: &Env, server: &TestServer, key_file: PathBuf) -> (SshBackend, Events) {
    env.trust(server);
    let (on_event, events) = events();
    match connect(&env.paths, env.resolved(server, vec![key_file]), on_event).await {
        Ok(Step::Connected(backend)) => (backend, events),
        Ok(Step::UnknownHost(_)) => panic!("hôte inconnu"),
        Ok(Step::NeedSecret(_, prompt)) => panic!("secret demandé : {prompt:?}"),
        Err(e) => panic!("{e}"),
    }
}

async fn key_server(env: &Env) -> (TestServer, PathBuf) {
    let user_key = ed25519(10);
    let mut behavior = env.behavior();
    behavior.user_key = Some(user_key.public_key().clone());
    let server = TestServer::start(behavior, ed25519(1)).await;
    let key_file = env.write_key("id_test", &user_key);
    (server, key_file)
}

// --- Clé d'hôte et authentification -----------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn unknown_host_then_trusted_then_mismatch() {
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let resolved = env.resolved(&server, vec![key_file.clone()]);

    // Inconnu : empreinte présentée, rien n'est écrit.
    let (on_event, _) = events();
    let Ok(Step::UnknownHost(unknown)) = connect(&env.paths, resolved.clone(), on_event).await else {
        panic!("l'hôte inconnu doit être présenté");
    };
    assert_eq!(unknown.fingerprint, known_hosts::fingerprint(&server.host_key));
    assert_eq!(unknown.port, server.addr.port());
    assert!(!env.paths.known_hosts.exists());
    assert!(!server.log.has("auth-"), "aucune authentification avant confiance");

    // Approuvé : ajouté, la connexion suivante passe.
    known_hosts::append(&env.paths.known_hosts, &unknown.host, unknown.port, &unknown.key).unwrap();
    let (on_event, _) = events();
    let Ok(Step::Connected(backend)) = connect(&env.paths, resolved.clone(), on_event).await else {
        panic!("connexion attendue après approbation");
    };
    assert_eq!(backend.info().home, env.root);
    drop(backend);

    // Même adresse, autre clé : refus sans recours.
    let mut behavior = env.behavior();
    behavior.user_key = Some(ed25519(10).public_key().clone());
    let imposter = TestServer::start(behavior, ed25519(2)).await;
    let text = std::fs::read_to_string(&env.paths.known_hosts).unwrap();
    std::fs::write(
        &env.paths.known_hosts,
        text.replace(&format!("]:{} ", server.addr.port()), &format!("]:{} ", imposter.addr.port())),
    )
    .unwrap();
    let (on_event, _) = events();
    match connect(&env.paths, env.resolved(&imposter, vec![key_file]), on_event).await {
        Err(ConnectError::HostKeyMismatch { fingerprint, line, .. }) => {
            assert_eq!(fingerprint, known_hosts::fingerprint(&imposter.host_key));
            assert_eq!(line, 1);
        }
        Err(e) => panic!("refus attendu, reçu : {e}"),
        Ok(Step::UnknownHost(_)) => panic!("l'entrée known_hosts aurait dû s'appliquer"),
        Ok(_) => panic!("une clé différente ne doit jamais être acceptée"),
    }
    assert!(!imposter.log.has("auth-"));
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_and_unsupported_errors() {
    let env = Env::new(None);
    // Port fermé : on réserve puis libère un port.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let mut resolved = Resolved {
        alias: "nowhere".into(),
        host_name: "127.0.0.1".into(),
        port,
        user: "x".into(),
        identity_files: Vec::new(),
        identities_only: false,
        unsupported: Vec::new(),
    };
    let (on_event, _) = events();
    match connect(&env.paths, resolved.clone(), on_event).await {
        Err(ConnectError::Unreachable { message }) => assert!(message.contains("127.0.0.1"), "{message}"),
        Err(e) => panic!("hôte injoignable attendu : {e:?}"),
        Ok(_) => panic!("connexion inattendue"),
    }
    resolved.unsupported = vec!["ProxyJump".into()];
    let (on_event, _) = events();
    assert!(matches!(
        connect(&env.paths, resolved, on_event).await,
        Err(ConnectError::Unsupported { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_key_asks_passphrase_and_retries() {
    let env = Env::new(None);
    let user_key = ed25519(20);
    let mut behavior = env.behavior();
    behavior.user_key = Some(user_key.public_key().clone());
    let server = TestServer::start(behavior, ed25519(1)).await;
    env.trust(&server);
    let encrypted = user_key
        .encrypt_with(Cipher::Aes256Ctr, Kdf::Bcrypt { salt: vec![7; 16], rounds: 2 }, 42, "bonne phrase")
        .unwrap();
    let key_file = env.write_key("id_encrypted", &encrypted);

    let (on_event, _) = events();
    let Ok(Step::NeedSecret(pending, prompt)) =
        connect(&env.paths, env.resolved(&server, vec![key_file.clone()]), on_event).await
    else {
        panic!("phrase de passe attendue");
    };
    assert_eq!(prompt.kind, connect::SecretKind::Passphrase);
    assert_eq!(prompt.subject, key_file.display().to_string());
    assert!(!prompt.retry);

    let Ok(Step::NeedSecret(pending, prompt)) = pending.answer(Some(zeroize::Zeroizing::new("fausse".into()))).await
    else {
        panic!("nouvelle demande attendue après une phrase fausse");
    };
    assert!(prompt.retry);
    let Ok(Step::Connected(backend)) = pending.answer(Some(zeroize::Zeroizing::new("bonne phrase".into()))).await
    else {
        panic!("connexion attendue");
    };
    assert_eq!(backend.info().user, "tester");
}

#[tokio::test(flavor = "multi_thread")]
async fn password_auth_retry_and_failure() {
    let env = Env::new(None);
    let mut behavior = env.behavior();
    behavior.password = Some("s3cret ' $x".into());
    let server = TestServer::start(behavior, ed25519(1)).await;
    env.trust(&server);

    // Aucune clé (fichiers absents) : on passe au mot de passe.
    let missing = env.home.join(".ssh").join("absent");
    let (on_event, _) = events();
    let Ok(Step::NeedSecret(pending, prompt)) =
        connect(&env.paths, env.resolved(&server, vec![missing.clone()]), on_event).await
    else {
        panic!("mot de passe attendu");
    };
    assert_eq!(prompt.kind, connect::SecretKind::Password);
    assert_eq!(prompt.subject, "tester@127.0.0.1");
    let step = pending.answer(Some(zeroize::Zeroizing::new("faux".into()))).await;
    let Ok(Step::NeedSecret(pending, prompt)) = step else {
        panic!("nouvelle demande attendue : {:?}", step.err());
    };
    assert!(prompt.retry);
    let Ok(Step::Connected(_backend)) =
        pending.answer(Some(zeroize::Zeroizing::new("s3cret ' $x".into()))).await
    else {
        panic!("connexion attendue");
    };

    // Trois refus : échec d'authentification clair.
    let (on_event, _) = events();
    let mut step = connect(&env.paths, env.resolved(&server, vec![missing]), on_event).await;
    for _ in 0..3 {
        step = match step {
            Ok(Step::NeedSecret(pending, _)) => pending.answer(Some(zeroize::Zeroizing::new("non".into()))).await,
            other => other,
        };
    }
    match step {
        Err(ConnectError::AuthFailed { message }) => assert!(message.contains("tester@127.0.0.1")),
        Err(e) => panic!("échec d'authentification attendu : {e:?}"),
        Ok(_) => panic!("échec attendu"),
    }
}

#[derive(Clone)]
struct MemoryAgent;
impl russh::keys::agent::server::Agent for MemoryAgent {}

#[tokio::test(flavor = "multi_thread")]
async fn agent_key_is_used_first() {
    let user_key = ed25519(30);
    let agent_key = user_key.clone();
    let connector: AgentConnector = Arc::new(move || {
        let key = agent_key.clone();
        Box::pin(async move {
            let (client_side, server_side) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let listener = futures::stream::iter(vec![Ok::<_, std::io::Error>(server_side)]);
                let _ = russh::keys::agent::server::serve(listener, MemoryAgent).await;
            });
            let mut client = AgentClient::connect(client_side);
            client.add_identity(&key, &[]).await.ok()?;
            Some(client.dynamic())
        }) as AgentFuture
    });
    let env = Env::new(Some(connector));
    let mut behavior = env.behavior();
    behavior.user_key = Some(user_key.public_key().clone());
    let server = TestServer::start(behavior, ed25519(1)).await;
    env.trust(&server);
    let (on_event, _) = events();
    // Aucun fichier de clé : seul l'agent peut réussir, sans rien demander.
    let step = connect(&env.paths, env.resolved(&server, vec![env.home.join("none")]), on_event).await;
    assert!(matches!(step, Ok(Step::Connected(_))), "connexion par l'agent attendue");
    assert!(!server.log.has("auth-password"));
}

// --- Fichiers ---------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn sftp_read_write_list() {
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let root = Path::new(&env.root);

    std::fs::create_dir_all(env.root_path.join("src")).unwrap();
    std::fs::create_dir_all(env.root_path.join("Zdir")).unwrap();
    std::fs::write(env.root_path.join("b.txt"), "bonjour é\n").unwrap();
    std::fs::write(env.root_path.join("a.txt"), "").unwrap();
    std::fs::write(env.root_path.join("bin.dat"), [0xffu8, 0xfe, 0x00]).unwrap();

    let entries = backend.read_dir(root).await.unwrap();
    let names: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
    // Dossiers d'abord, puis ordre alphabétique sans casse.
    assert_eq!(
        names,
        vec![("src", true), ("Zdir", true), ("a.txt", false), ("b.txt", false), ("bin.dat", false)]
    );
    assert_eq!(entries[0].path, format!("{}/src", env.root));

    let file = PathBuf::from(format!("{}/b.txt", env.root));
    assert_eq!(backend.read_file(&file).await.unwrap(), "bonjour é\n");
    backend.write_file(&file, "réécrit\r\nligne 2").await.unwrap();
    assert_eq!(std::fs::read_to_string(env.root_path.join("b.txt")).unwrap(), "réécrit\r\nligne 2");
    let new_file = PathBuf::from(format!("{}/src/new.rs", env.root));
    backend.write_file(&new_file, "fn main() {}").await.unwrap();
    assert_eq!(backend.read_file(&new_file).await.unwrap(), "fn main() {}");

    assert!(matches!(
        backend.read_file(&PathBuf::from(format!("{}/bin.dat", env.root))).await,
        Err(BackendError::NotUtf8)
    ));
    let missing = backend.read_file(&PathBuf::from(format!("{}/nope.txt", env.root))).await;
    assert!(matches!(missing, Err(BackendError::Io(ref e)) if e.kind() == std::io::ErrorKind::NotFound));
    // `fs_exists_dir` : dossier absent et fichier se distinguent d'une panne.
    let missing = backend.read_dir(&PathBuf::from(format!("{}/nope", env.root))).await;
    assert!(matches!(missing, Err(BackendError::Io(ref e)) if e.kind() == std::io::ErrorKind::NotFound));
    let not_dir = backend.read_dir(&PathBuf::from(format!("{}/a.txt", env.root))).await;
    assert!(
        matches!(not_dir, Err(BackendError::Io(ref e)) if e.kind() == std::io::ErrorKind::NotADirectory),
        "{not_dir:?}"
    );

    // Limite de 20 Mo, comme en local.
    let big = env.root_path.join("big.log");
    let file_handle = std::fs::File::create(&big).unwrap();
    file_handle.set_len(21 * 1024 * 1024).unwrap();
    drop(file_handle);
    assert!(matches!(
        backend.read_file(&PathBuf::from(format!("{}/big.log", env.root))).await,
        Err(BackendError::TooLarge(21, 20))
    ));
}

// La taille annoncée est celle du petit fichier. Une croissance juste avant l'ouverture
// ne doit pas obliger l'éditeur à transférer toute la nouvelle version.
#[tokio::test(flavor = "multi_thread")]
async fn sftp_open_bounds_growth_after_metadata() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let env = Env::new(None);
    let local = env.root_path.join("growing.txt");
    std::fs::write(&local, "v1").unwrap();
    let target = posix(&local);
    let farthest = Arc::new(AtomicU64::new(0));
    let (observed, name) = (farthest.clone(), target.clone());
    let options = hooked(move |op| {
        match op {
            SftpOp::Open { path, .. } if *path == name => {
                std::fs::OpenOptions::new().write(true).open(&local).unwrap().set_len(32 * 1024 * 1024).unwrap();
            }
            SftpOp::Read { path, offset, len } if *path == name => {
                observed.fetch_max(*offset + u64::from(*len), Ordering::SeqCst);
            }
            _ => {}
        }
        SftpFault::Pass
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    assert!(matches!(backend.read_file(Path::new(&target)).await, Err(BackendError::TooLarge(_, 20))));
    // russh-sftp peut déjà avoir envoyé une fenêtre de lectures en avance.
    let cfg = russh_sftp::client::Config::default();
    let ahead = cfg.max_concurrent_reads as u64 * u64::from(cfg.max_packet_len);
    let end = farthest.load(Ordering::SeqCst);
    assert!(end > MAX_FILE_BYTES && end <= MAX_FILE_BYTES + 1 + ahead, "dernier octet demandé : {end}");
}

// --- Enregistrement sûr -------------------------------------------------------------

async fn sftp_server(env: &Env, options: SftpOptions) -> (TestServer, PathBuf) {
    let user_key = ed25519(10);
    let mut behavior = env.behavior();
    behavior.user_key = Some(user_key.public_key().clone());
    let server = TestServer::start_with(behavior, ed25519(1), options).await;
    let key_file = env.write_key("id_test", &user_key);
    (server, key_file)
}

fn hooked(hook: impl Fn(&SftpOp) -> SftpFault + Send + Sync + 'static) -> SftpOptions {
    SftpOptions { hook: Some(Arc::new(hook)), ..SftpOptions::default() }
}

fn is_temp(path: &str) -> bool {
    path.contains(".inser-save-")
}

/// Fichiers temporaires laissés dans `dir`.
fn leftovers(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".inser-"))
        .collect()
}

fn v(bytes: &[u8]) -> DiskVersion {
    DiskVersion::of(bytes)
}

/// Le fichier original n'a jamais été ouvert en troncature ni supprimé.
fn assert_never_truncated(log: &Log, target: &str) {
    for line in log.all(&format!("sftp-open:{target}:")) {
        let flags = u32::from_str_radix(line.rsplit(":0x").next().unwrap(), 16).unwrap();
        assert_eq!(flags & 0x10, 0, "original ouvert en troncature : {line}");
    }
    assert!(!log.has(&format!("sftp-remove:{target}")), "original supprimé");
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_creates_replaces_and_detects_changes() {
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let file = PathBuf::from(format!("{}/a.txt", env.root));
    let local = env.root_path.join("a.txt");

    // Création, puis seconde « création » : conflit, rien d'écrasé.
    let r = backend.save_file(&file, "v1\r\n", &SaveBase::Missing).await.unwrap();
    assert_eq!(r, SaveOutcome::Saved(v(b"v1\r\n")));
    assert_eq!(std::fs::read(&local).unwrap(), b"v1\r\n");
    let r = backend.save_file(&file, "x", &SaveBase::Missing).await.unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Present(v(b"v1\r\n"))));
    assert_eq!(std::fs::read(&local).unwrap(), b"v1\r\n");

    // Remplacement contrôlé : les fins de ligne comptent dans la version.
    let r = backend.save_file(&file, "v2", &SaveBase::Version(v(b"v1\n"))).await.unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Present(v(b"v1\r\n"))));
    let r = backend.save_file(&file, "v2", &SaveBase::Version(v(b"v1\r\n"))).await.unwrap();
    assert_eq!(r, SaveOutcome::Saved(v(b"v2")));
    assert_eq!(std::fs::read(&local).unwrap(), b"v2");
    assert!(server.log.has("sftp-posix-rename:"), "remplacement atomique attendu");

    // Changement extérieur (même binaire) : conflit, rien d'écrit.
    std::fs::write(&local, [0xffu8, 0x00, 0x01]).unwrap();
    let r = backend.save_file(&file, "moi", &SaveBase::Version(v(b"v2"))).await.unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Present(v(&[0xff, 0x00, 0x01]))));
    assert_eq!(std::fs::read(&local).unwrap(), [0xff, 0x00, 0x01]);

    // Supprimé : pas recréé en silence ; recréation explicite possible.
    std::fs::remove_file(&local).unwrap();
    let r = backend.save_file(&file, "moi", &SaveBase::Version(v(&[0xff, 0x00, 0x01]))).await.unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Missing));
    assert!(!local.exists());
    assert_eq!(backend.save_file(&file, "neuf", &SaveBase::Missing).await.unwrap(), SaveOutcome::Saved(v(b"neuf")));

    // `write_file` (contrat historique) : écrit quoi qu'il y ait, par le même chemin sûr.
    std::fs::write(&local, "externe").unwrap();
    backend.write_file(&file, "écrasé").await.unwrap();
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "écrasé");
    let fresh = PathBuf::from(format!("{}/sub/nouveau.txt", env.root));
    std::fs::create_dir(env.root_path.join("sub")).unwrap();
    backend.write_file(&fresh, "créé").await.unwrap();
    assert_eq!(std::fs::read_to_string(env.root_path.join("sub/nouveau.txt")).unwrap(), "créé");

    // Dossier absent, dossier à la place du fichier : erreurs, rien de créé.
    assert!(backend.save_file(&PathBuf::from(format!("{}/absent/x.txt", env.root)), "x", &SaveBase::Missing).await.is_err());
    let err = backend.save_file(&PathBuf::from(format!("{}/sub", env.root)), "x", &SaveBase::Any).await.unwrap_err();
    assert!(err.to_string().contains("is a folder"), "{err}");
    assert!(env.root_path.join("sub").is_dir());

    assert_never_truncated(&server.log, &posix(&local));
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
    assert!(leftovers(&env.root_path.join("sub")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_detects_changes_during_the_upload() {
    let env = Env::new(None);
    let local = env.root_path.join("a.txt");
    let fresh = env.root_path.join("neuf.txt");
    let (ext, ext_new) = (local.clone(), fresh.clone());
    // Écriture extérieure à la fermeture du temporaire, juste avant la dernière vérification.
    let options = hooked(move |op| {
        if let SftpOp::Close { path } = op {
            if is_temp(path) {
                if path.contains(".a.txt.") {
                    std::fs::write(&ext, "pendant").unwrap();
                } else {
                    std::fs::write(&ext_new, "apparu").unwrap();
                }
            }
        }
        SftpFault::Pass
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;

    std::fs::write(&local, "v1").unwrap();
    let r = backend.save_file(&PathBuf::from(posix(&local)), "moi", &SaveBase::Version(v(b"v1"))).await.unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Present(v(b"pendant"))));
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "pendant");

    let r = backend.save_file(&PathBuf::from(posix(&fresh)), "moi", &SaveBase::Missing).await.unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Present(v(b"apparu"))));
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "apparu");
    assert!(!server.log.has("sftp-posix-rename:"), "aucun remplacement après un conflit");
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_creation_never_clobbers_a_file_that_appears() {
    // Sans lien physique : le renommage simple (sans écrasement, comme OpenSSH) protège la
    // création contre un fichier apparu après la dernière vérification.
    let env = Env::new(None);
    let fresh = env.root_path.join("neuf.txt");
    let ext = fresh.clone();
    let mut options = hooked(move |op| {
        if let SftpOp::Rename { from, .. } = op {
            if is_temp(from) {
                std::fs::write(&ext, "apparu").unwrap();
            }
        }
        SftpFault::Pass
    });
    options.hardlink = false;
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let r = backend.save_file(&PathBuf::from(posix(&fresh)), "moi", &SaveBase::Missing).await.unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Present(v(b"apparu"))));
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "apparu");
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));

    // Sans course : la création passe par le renommage.
    let other = env.root_path.join("autre.txt");
    let r = backend.save_file(&PathBuf::from(posix(&other)), "ok", &SaveBase::Missing).await.unwrap();
    assert_eq!(r, SaveOutcome::Saved(v(b"ok")));
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "ok");
    assert!(server.log.has("sftp-rename:"));
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_refuses_to_replace_without_posix_rename() {
    let env = Env::new(None);
    let options = SftpOptions { posix_rename: false, ..SftpOptions::default() };
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let local = env.root_path.join("a.txt");
    std::fs::write(&local, "garde").unwrap();
    let file = PathBuf::from(posix(&local));

    for _ in 0..2 {
        let err = backend.save_file(&file, "perdu", &SaveBase::Version(v(b"garde"))).await.unwrap_err();
        assert!(err.to_string().contains("posix-rename@openssh.com"), "{err}");
        let err = backend.write_file(&file, "perdu").await.unwrap_err();
        assert!(err.to_string().contains("posix-rename@openssh.com"), "{err}");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "garde");
    }
    // Une fois l'absence connue, plus aucun envoi inutile.
    let uploads = server.log.all("sftp-open:").into_iter().filter(|l| is_temp(l)).count();
    assert_eq!(uploads, 1, "{:?}", server.log.all("sftp-open:"));
    crate::i18n::with_language(crate::i18n::Language::French, || {
        let msg = super::save::no_atomic_replace(&posix(&local)).to_string();
        assert!(msg.contains("rien n'a été écrit"), "{msg}");
    });

    // Créer reste possible (renommage sans écrasement).
    let fresh = PathBuf::from(format!("{}/neuf.txt", env.root));
    assert_eq!(backend.save_file(&fresh, "neuf", &SaveBase::Missing).await.unwrap(), SaveOutcome::Saved(v(b"neuf")));
    assert_never_truncated(&server.log, &posix(&local));
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_failures_keep_the_original_and_clean_the_temp() {
    let env = Env::new(None);
    let failing: Arc<Mutex<Option<&'static str>>> = Arc::default();
    let which = failing.clone();
    let options = hooked(move |op| {
        let step = *which.lock().unwrap();
        let hit = match (step, op) {
            (Some("write"), SftpOp::Write { path, offset, .. }) => is_temp(path) && *offset > 0,
            (Some("fsync"), SftpOp::Fsync { path }) => is_temp(path),
            (Some("setstat"), SftpOp::SetStat { path }) => is_temp(path),
            (Some("close"), SftpOp::Close { path }) => is_temp(path),
            (Some("replace"), SftpOp::PosixRename { from, .. }) => is_temp(from),
            _ => false,
        };
        if hit { SftpFault::Fail(StatusCode::Failure) } else { SftpFault::Pass }
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let local = env.root_path.join("a.txt");
    let file = PathBuf::from(posix(&local));
    let old: Vec<u8> = (0..300_000u32).map(|i| b'a' + (i % 26) as u8).collect();
    let new = "n".repeat(700_000);

    for step in ["write", "fsync", "setstat", "close", "replace"] {
        std::fs::write(&local, &old).unwrap();
        // Droits différents de ceux du temporaire (0o600) quel que soit l'umask : `setstat` a lieu.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(not(unix))]
        if step == "setstat" {
            continue;
        }
        *failing.lock().unwrap() = Some(step);
        for base in [SaveBase::Any, SaveBase::Version(v(&old))] {
            let r = backend.save_file(&file, &new, &base).await;
            assert!(r.is_err(), "{step}: {r:?}");
            assert!(std::fs::read(&local).unwrap() == old, "{step} : original modifié");
            assert!(leftovers(&env.root_path).is_empty(), "{step}: {:?}", leftovers(&env.root_path));
        }
    }
    *failing.lock().unwrap() = None;
    // La connexion reste utilisable et l'enregistrement passe ensuite.
    assert_eq!(backend.save_file(&file, &new, &SaveBase::Version(v(&old))).await.unwrap(), SaveOutcome::Saved(v(new.as_bytes())));
    assert_never_truncated(&server.log, &posix(&local));
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_network_cut_mid_upload_keeps_the_original_byte_for_byte() {
    let env = Env::new(None);
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let trigger = armed.clone();
    // Coupure franche au milieu de l'envoi du temporaire.
    let options = hooked(move |op| match op {
        SftpOp::Write { path, offset, .. }
            if is_temp(path) && *offset >= 256 * 1024 && trigger.swap(false, std::sync::atomic::Ordering::SeqCst) =>
        {
            SftpFault::CutBefore
        }
        _ => SftpFault::Pass,
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let local = env.root_path.join("a.txt");
    let file = PathBuf::from(posix(&local));
    let old: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&local, &old).unwrap();
    let new = "nouveau contenu\n".repeat(80_000);

    for base in [SaveBase::Any, SaveBase::Version(v(&old))] {
        armed.store(true, std::sync::atomic::Ordering::SeqCst);
        let (backend, events) = connected(&env, &server, key_file.clone()).await;
        let err = backend.save_file(&file, &new, &base).await.unwrap_err();
        assert!(err.to_string().contains(lost_message()), "{err}");
        assert!(std::fs::read(&local).unwrap() == old, "original modifié après la coupure");
        eventually("perte signalée", || !events.lock().unwrap().is_empty()).await;
        // Aucune opération ne repart : plus de connexion.
        assert!(backend.write_file(&file, "après").await.is_err());
        assert!(std::fs::read(&local).unwrap() == old);
    }
    // Le temporaire interrompu ne peut pas être retiré (connexion perdue) : il est seul à rester.
    for name in leftovers(&env.root_path) {
        assert!(name.starts_with(".a.txt.inser-save-"), "{name}");
    }

    // Reconnexion : l'enregistrement passe.
    let (backend, _) = connected(&env, &server, key_file).await;
    let r = backend.save_file(&file, &new, &SaveBase::Version(v(&old))).await.unwrap();
    assert_eq!(r, SaveOutcome::Saved(v(new.as_bytes())));
    assert_eq!(std::fs::read_to_string(&local).unwrap(), new);
    assert_never_truncated(&server.log, &posix(&local));
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_unconfirmed_replacement_is_reported_and_not_replayed() {
    let env = Env::new(None);
    let options = hooked(|op| match op {
        SftpOp::PosixRename { from, .. } if is_temp(from) => SftpFault::LateAfter(Duration::from_secs(3)),
        _ => SftpFault::Pass,
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    backend.session.sftp.set_timeout(1);
    let local = env.root_path.join("a.txt");
    std::fs::write(&local, "ancien").unwrap();
    let file = PathBuf::from(posix(&local));

    let err = backend.save_file(&file, "nouveau", &SaveBase::Version(v(b"ancien"))).await.unwrap_err();
    let text = err.to_string();
    assert!(text.contains("did not confirm") && text.contains("never a mix"), "{text}");
    // Un seul remplacement demandé, aucun nettoyage à l'aveugle.
    assert_eq!(server.log.all("sftp-posix-rename:").len(), 1);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(server.log.all("sftp-remove:").is_empty(), "{:?}", server.log.all("sftp-remove:"));
    // Le serveur a fini par remplacer : contenu entier, jamais mêlé.
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "nouveau");
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
    // La connexion reste utilisable.
    backend.session.sftp.set_timeout(30);
    assert_eq!(backend.read_file(&file).await.unwrap(), "nouveau");
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_concurrent_saves_are_serialized() {
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let local = env.root_path.join("a.txt");
    std::fs::write(&local, "v0").unwrap();
    let file = PathBuf::from(posix(&local));

    // Même version de départ : un seul enregistrement passe, les autres sont des conflits.
    let tasks: Vec<_> = (0..8)
        .map(|i| {
            let (backend, file) = (backend.clone(), file.clone());
            tokio::spawn(async move {
                backend.save_file(&file, &format!("version {i} ").repeat(5000), &SaveBase::Version(v(b"v0"))).await
            })
        })
        .collect();
    let mut saved = 0;
    for task in tasks {
        match task.await.unwrap().unwrap() {
            SaveOutcome::Saved(_) => saved += 1,
            SaveOutcome::Conflict(DiskState::Present(_)) => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(saved, 1);
    let text = std::fs::read_to_string(&local).unwrap();
    assert!((0..8).any(|i| text == format!("version {i} ").repeat(5000)));

    // Sans contrôle : chaque écriture est entière, jamais mêlée.
    let tasks: Vec<_> = (0..8)
        .map(|i| {
            let (backend, file) = (backend.clone(), file.clone());
            tokio::spawn(async move { backend.write_file(&file, &format!("libre {i} ").repeat(8000)).await })
        })
        .collect();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    let text = std::fs::read_to_string(&local).unwrap();
    assert!((0..8).any(|i| text == format!("libre {i} ").repeat(8000)));
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_keeps_permissions_links_and_refuses_special_files() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let at = |rel: &str| PathBuf::from(format!("{}/{rel}", env.root));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;

    // Droits repris, y compris quand ils diffèrent de ceux du temporaire.
    let script = env.root_path.join("script.sh");
    std::fs::write(&script, "#!/bin/sh\n").unwrap();
    for m in [0o751, 0o640, 0o600] {
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(m)).unwrap();
        let before = std::fs::read(&script).unwrap();
        let text = format!("#!/bin/sh\necho {m}\n");
        assert_eq!(backend.save_file(&at("script.sh"), &text, &SaveBase::Version(v(&before))).await.unwrap(), SaveOutcome::Saved(v(text.as_bytes())));
        assert_eq!(mode(&script), m);
    }

    // Lecture seule : refusé, intact (sauf superutilisateur, pour qui elle ne s'applique pas).
    let ro = env.root_path.join("ro.txt");
    std::fs::write(&ro, "garde").unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
    if std::fs::OpenOptions::new().write(true).open(&ro).is_err() {
        let err = backend.save_file(&at("ro.txt"), "perdu", &SaveBase::Version(v(b"garde"))).await.unwrap_err();
        assert!(matches!(&err, BackendError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied), "{err}");
        assert!(backend.write_file(&at("ro.txt"), "perdu").await.is_err());
        assert_eq!(std::fs::read_to_string(&ro).unwrap(), "garde");
        assert_eq!(mode(&ro), 0o444);
    }

    // Lien symbolique : la cible est remplacée, le lien reste un lien.
    std::fs::create_dir(env.root_path.join("vrai")).unwrap();
    std::fs::write(env.root_path.join("vrai/cible.txt"), "v1").unwrap();
    symlink("vrai/cible.txt", env.root_path.join("lien.txt")).unwrap();
    let r = backend.save_file(&at("lien.txt"), "v2", &SaveBase::Version(v(b"v1"))).await.unwrap();
    assert_eq!(r, SaveOutcome::Saved(v(b"v2")));
    assert!(std::fs::symlink_metadata(env.root_path.join("lien.txt")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(env.root_path.join("vrai/cible.txt")).unwrap(), "v2");
    // Lien cassé : création au travers du lien, qui reste un lien.
    symlink(env.root_path.join("vrai/nouveau.txt"), env.root_path.join("cassé.txt")).unwrap();
    backend.save_file(&at("cassé.txt"), "neuf", &SaveBase::Missing).await.unwrap();
    assert!(std::fs::symlink_metadata(env.root_path.join("cassé.txt")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(env.root_path.join("vrai/nouveau.txt")).unwrap(), "neuf");
    // Boucle de liens : erreur, rien d'écrit.
    symlink(env.root_path.join("b"), env.root_path.join("a")).unwrap();
    symlink(env.root_path.join("a"), env.root_path.join("b")).unwrap();
    let err = backend.save_file(&at("a"), "x", &SaveBase::Any).await.unwrap_err();
    assert!(err.to_string().contains("Too many symbolic links"), "{err}");

    // Fichier spécial (tube nommé) : refusé sans bloquer.
    let fifo = env.root_path.join("tube");
    if std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
        let r = tokio::time::timeout(crate::test_wait::PATIENCE, backend.write_file(&at("tube"), "x")).await;
        let err = r.expect("pas de blocage sur un tube").unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");
        assert!(!std::fs::symlink_metadata(&fifo).unwrap().file_type().is_file());
    } else {
        eprintln!("mkfifo indisponible : fichier spécial non testé");
    }
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
    assert!(leftovers(&env.root_path.join("vrai")).is_empty());
}

/// Droits ou groupe changés pendant l'envoi (à la fermeture du temporaire, qui porte ceux
/// relevés au départ) : le remplacement ne les écrase pas. `chmod` : reprise, contenu écrit et
/// nouveau mode gardé ; lecture seule : refus, original intact ; `chgrp` : groupe gardé.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_keeps_permissions_changed_during_the_upload() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let env = Env::new(None);
    let local = env.root_path.join("a.txt");
    // Action jouée une fois, à la fermeture du premier temporaire.
    type Action = Box<dyn FnOnce() + Send>;
    let action: Arc<Mutex<Option<Action>>> = Arc::default();
    let todo = action.clone();
    let options = hooked(move |op| {
        if let SftpOp::Close { path } = op {
            if is_temp(path) {
                if let Some(act) = todo.lock().unwrap().take() {
                    act();
                }
            }
        }
        SftpFault::Pass
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let file = PathBuf::from(posix(&local));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    let arm = |act: Action| assert!(action.lock().unwrap().replace(act).is_none());
    let chmod = |m: u32| -> Action {
        let ext = local.clone();
        Box::new(move || std::fs::set_permissions(&ext, std::fs::Permissions::from_mode(m)).unwrap())
    };

    for base in [SaveBase::Version(v(b"v1")), SaveBase::Any] {
        std::fs::write(&local, "v1").unwrap();
        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o644)).unwrap();
        arm(chmod(0o755));
        let r = backend.save_file(&file, "moi", &base).await.unwrap();
        assert_eq!(r, SaveOutcome::Saved(v(b"moi")), "{base:?}");
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "moi");
        assert_eq!(mode(&local), 0o755, "{base:?} : nouveau mode écrasé");
        assert!(action.lock().unwrap().is_none(), "action non jouée");

        // Passé en lecture seule pendant l'envoi : refus, rien d'écrit (sauf superutilisateur).
        std::fs::write(&local, "v1").unwrap();
        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o644)).unwrap();
        arm(chmod(0o444));
        let r = backend.save_file(&file, "perdu", &base).await;
        let root = std::fs::OpenOptions::new().write(true).open(&local).is_ok();
        if !root {
            let err = r.unwrap_err();
            assert!(matches!(&err, BackendError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied), "{base:?} : {err}");
            assert_eq!(std::fs::read_to_string(&local).unwrap(), "v1");
            assert_eq!(mode(&local), 0o444, "{base:?} : lecture seule écrasée");
        }
        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
    }

    // Groupe changé vers un autre groupe de l'utilisateur (sans privilège) ; sans second
    // groupe disponible, rien à vérifier.
    std::fs::write(&local, "v1").unwrap();
    let gid = std::fs::metadata(&local).unwrap().gid();
    // Groupes de l'utilisateur par `id -G` (`libc` n'est une dépendance que sous macOS).
    let groups = std::process::Command::new("id").arg("-G").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let other = groups.split_whitespace().filter_map(|g| g.parse::<u32>().ok()).find(|g| *g != gid && std::os::unix::fs::chown(&local, None, Some(*g)).is_ok());
    if let Some(other) = other {
        std::os::unix::fs::chown(&local, None, Some(gid)).unwrap();
        let ext = local.clone();
        arm(Box::new(move || std::os::unix::fs::chown(&ext, None, Some(other)).unwrap()));
        let r = backend.save_file(&file, "moi", &SaveBase::Version(v(b"v1"))).await.unwrap();
        assert_eq!(r, SaveOutcome::Saved(v(b"moi")));
        assert_eq!(std::fs::metadata(&local).unwrap().gid(), other, "groupe écrasé");
    } else {
        eprintln!("pas de second groupe : changement de groupe non testé");
    }
    assert_never_truncated(&server.log, &posix(&local));
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
}

/// Lien redirigé pendant l'envoi : l'ancienne destination n'est jamais modifiée, la nouvelle
/// est comparée à la version attendue (ou écrite sans contrôle) ; un lien qui ne cesse de
/// changer fait échouer sans rien écrire.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_follows_a_link_redirected_during_the_upload() {
    use std::os::unix::fs::symlink;

    let env = Env::new(None);
    let link = env.root_path.join("lien.txt");
    let (a, b) = (env.root_path.join("a.txt"), env.root_path.join("b.txt"));
    // Redirections restantes, chacune à la fermeture d'un temporaire.
    let flips: Arc<Mutex<usize>> = Arc::default();
    let (left, ext) = (flips.clone(), link.clone());
    let options = hooked(move |op| {
        if let SftpOp::Close { path } = op {
            let take = || {
                let mut n = left.lock().unwrap();
                let some = *n > 0;
                *n = n.saturating_sub(1);
                some
            };
            if is_temp(path) && take() {
                let next = if std::fs::read_link(&ext).unwrap() == Path::new("a.txt") { "b.txt" } else { "a.txt" };
                std::fs::remove_file(&ext).unwrap();
                symlink(next, &ext).unwrap();
            }
        }
        SftpFault::Pass
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let file = PathBuf::from(posix(&link));
    let reset = || {
        std::fs::write(&a, "v1").unwrap();
        std::fs::write(&b, "autre").unwrap();
        let _ = std::fs::remove_file(&link);
        symlink("a.txt", &link).unwrap();
    };

    let cases = [
        (SaveBase::Version(v(b"v1")), SaveOutcome::Conflict(DiskState::Present(v(b"autre")))),
        (SaveBase::Any, SaveOutcome::Saved(v(b"moi"))),
    ];
    for (base, expected) in cases {
        reset();
        *flips.lock().unwrap() = 1;
        let r = backend.save_file(&file, "moi", &base).await.unwrap();
        assert_eq!(r, expected, "{base:?}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1", "{base:?} : ancienne destination modifiée");
        // Ce que l'on lit par le lien est ce qui a été rapporté.
        let through = std::fs::read_to_string(&link).unwrap();
        assert_eq!(through, if matches!(r, SaveOutcome::Saved(_)) { "moi" } else { "autre" }, "{base:?}");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
    }

    // Redirigé à chaque tentative (deux destinations à la version attendue) : erreur
    // visible, rien d'écrit nulle part.
    for base in [SaveBase::Version(v(b"v1")), SaveBase::Any] {
        reset();
        std::fs::write(&b, "v1").unwrap();
        *flips.lock().unwrap() = 100;
        let err = backend.save_file(&file, "moi", &base).await.unwrap_err();
        assert!(err.to_string().contains("kept changing"), "{err}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "v1");
        assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
    }
    *flips.lock().unwrap() = 0;
    assert_never_truncated(&server.log, &posix(&a));
    assert_never_truncated(&server.log, &posix(&b));
}

/// Changements pendant la dernière lecture de la cible (par un descripteur ouvert, qui lit
/// toujours l'ancien fichier) : l'entrée est revue après la lecture, jamais de remplacement
/// par-dessus un fichier arrivé entre-temps ni de recréation d'un fichier supprimé. Les
/// lectures sont bornées : une cible qui grossit au-delà de la limite n'est pas téléchargée.
#[tokio::test(flavor = "multi_thread")]
async fn sftp_save_rechecks_the_entry_read_during_the_last_check() {
    const BIG: u64 = 21 * 1024 * 1024;
    const ODD: u64 = 20 * 1024 * 1024 + 1;
    let env = Env::new(None);
    let local = env.root_path.join("a.txt");
    let target = posix(&local);
    // Action extérieure, armée à la fermeture du temporaire, puis jouée pendant la dernière
    // lecture : à sa fermeture (« replace », « delete ») ou avant son ouverture (« grow »).
    let action: Arc<Mutex<Option<&'static str>>> = Arc::default();
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (which, trigger, ext, name) = (action.clone(), armed.clone(), local.clone(), target.clone());
    let options = hooked(move |op| {
        use std::sync::atomic::Ordering::SeqCst;
        let step = *which.lock().unwrap();
        match (step, op) {
            (Some("grow-upload"), SftpOp::Close { path }) if is_temp(path) => {
                std::fs::OpenOptions::new().write(true).open(&ext).unwrap().set_len(BIG).unwrap();
            }
            // Même chose d'un seul octet au-delà d'une borne non entière (20 Mio + 1).
            (Some("odd-upload"), SftpOp::Close { path }) if is_temp(path) => {
                std::fs::OpenOptions::new().write(true).open(&ext).unwrap().set_len(ODD + 1).unwrap();
            }
            (Some(_), SftpOp::Close { path }) if is_temp(path) => trigger.store(true, SeqCst),
            (Some("replace"), SftpOp::Close { path }) if *path == name && trigger.swap(false, SeqCst) => {
                let side = ext.with_file_name("remplaçant.tmp");
                std::fs::write(&side, "remplaçant plus long").unwrap();
                std::fs::rename(&side, &ext).unwrap();
            }
            (Some("delete"), SftpOp::Close { path }) if *path == name && trigger.swap(false, SeqCst) => {
                std::fs::remove_file(&ext).unwrap();
            }
            (Some("grow"), SftpOp::Open { path, flags }) if *path == name && flags & 0x2 == 0 && trigger.swap(false, SeqCst) => {
                std::fs::OpenOptions::new().write(true).open(&ext).unwrap().set_len(BIG).unwrap();
            }
            // Borne non entière (version attendue de 20 Mio + 1) dépassée d'un octet seulement à
            // la lecture, après des métadonnées encore dans la borne.
            (Some("odd-read"), SftpOp::Open { path, flags }) if *path == name && flags & 0x2 == 0 && trigger.swap(false, SeqCst) => {
                std::fs::OpenOptions::new().write(true).open(&ext).unwrap().set_len(ODD + 1).unwrap();
            }
            _ => {}
        }
        SftpFault::Pass
    });
    let (server, key_file) = sftp_server(&env, options).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let file = PathBuf::from(&target);
    let renames = || server.log.all("sftp-posix-rename:").len();

    for step in ["replace", "delete", "grow", "grow-upload"] {
        std::fs::write(&local, "v1").unwrap();
        armed.store(false, std::sync::atomic::Ordering::SeqCst);
        *action.lock().unwrap() = Some(step);
        let before = renames();
        let r = backend.save_file(&file, "moi", &SaveBase::Version(v(b"v1"))).await;
        *action.lock().unwrap() = None;
        match step {
            "replace" => {
                assert_eq!(r.unwrap(), SaveOutcome::Conflict(DiskState::Present(v("remplaçant plus long".as_bytes()))));
                assert_eq!(std::fs::read_to_string(&local).unwrap(), "remplaçant plus long");
            }
            "delete" => {
                assert_eq!(r.unwrap(), SaveOutcome::Conflict(DiskState::Missing));
                assert!(!local.exists(), "fichier supprimé recréé");
            }
            _ => {
                let err = r.unwrap_err().to_string();
                assert!(err.contains("larger than 20 MB") && err.contains("neither compared nor replaced"), "{step}: {err}");
                assert_eq!(std::fs::metadata(&local).unwrap().len(), BIG, "{step}");
            }
        }
        assert_eq!(renames(), before, "{step} : remplacement après un changement");
        assert!(leftovers(&env.root_path).is_empty(), "{step}: {:?}", leftovers(&env.root_path));
    }

    // Cible déjà trop grosse : rien n'est envoyé (ni lu au-delà de ses métadonnées).
    let uploads = || server.log.all("sftp-open:").into_iter().filter(|l| is_temp(l)).count();
    let sent = uploads();
    for base in [SaveBase::Version(v(b"v1")), SaveBase::Missing] {
        let err = backend.save_file(&file, "moi", &base).await.unwrap_err();
        assert!(err.to_string().contains("larger than 20 MB"), "{err}");
    }
    crate::i18n::with_language(crate::i18n::Language::French, || {
        let msg = super::save::too_large(&target, 20 * 1024 * 1024).to_string();
        assert!(msg.contains("dépasse 20 Mo") && msg.contains("ni comparé ni remplacé"), "{msg}");
    });
    assert_eq!(uploads(), sent);
    assert_eq!(std::fs::metadata(&local).unwrap().len(), BIG);

    // Une version attendue plus grande que la limite relève la borne d'autant.
    let bytes: Vec<u8> = (0..BIG as u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&local, &bytes).unwrap();
    let r = backend.save_file(&file, "petit", &SaveBase::Version(v(&bytes))).await.unwrap();
    assert_eq!(r, SaveOutcome::Saved(v(b"petit")));
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "petit");

    // Borne relevée à 20 Mio + 1 : le fichier qui grossit d'un octet est refusé, et le message
    // donne la borne exacte en octets (pas « 21 MB », que le fichier n'atteint pas).
    let odd = vec![0u8; ODD as usize];
    for step in ["odd-upload", "odd-read"] {
        std::fs::write(&local, &odd).unwrap();
        armed.store(false, std::sync::atomic::Ordering::SeqCst);
        *action.lock().unwrap() = Some(step);
        let before = renames();
        let r = backend.save_file(&file, "moi", &SaveBase::Version(v(&odd))).await;
        *action.lock().unwrap() = None;
        let err = r.unwrap_err().to_string();
        assert!(err.contains("larger than 20971521 bytes on the server") && err.contains("neither compared nor replaced"), "{step}: {err}");
        assert_eq!(std::fs::metadata(&local).unwrap().len(), ODD + 1, "{step}");
        assert_eq!(renames(), before, "{step} : remplacement après un changement");
        assert!(leftovers(&env.root_path).is_empty(), "{step}: {:?}", leftovers(&env.root_path));
    }
    crate::i18n::with_language(crate::i18n::Language::French, || {
        let msg = super::save::too_large(&target, ODD).to_string();
        assert!(msg.contains("dépasse 20971521 octets sur le serveur"), "{msg}");
    });
    // Sans contrôle, la cible n'est pas lue : un gros fichier reste remplaçable.
    std::fs::OpenOptions::new().write(true).open(&local).unwrap().set_len(BIG).unwrap();
    backend.write_file(&file, "libre").await.unwrap();
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "libre");
    assert_never_truncated(&server.log, &target);
    assert!(leftovers(&env.root_path).is_empty(), "{:?}", leftovers(&env.root_path));
}

// --- Commandes --------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn exec_codes_stdin_env_quoting_and_127() {
    if real_sh().is_none() {
        eprintln!("pas de sh : exec distant non testé");
        return;
    }
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let cwd = env.root_path.join("dossier 'à part'");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = posix(&cwd);

    // Arguments hostiles : arrivent intacts, sans interprétation.
    let tricky = ["a b", "$HOME", "`id`", "it's", "*", "x\ny", "; exit 9"];
    let out = backend
        .exec(&ExecRequest::new("printf", cwd.as_str()).args(["%s|"]).args(tricky), CancelToken::default())
        .await
        .unwrap();
    assert!(out.success(), "{}", out.stderr_text());
    assert_eq!(out.stdout_text(), "a b|$HOME|`id`|it's|*|x\ny|; exit 9|");

    // Dossier de travail et variables.
    let mut request = ExecRequest::new("sh", cwd.as_str()).args(["-c", "pwd; printf '%s' \"$INSER_VAR\""]);
    request.env = vec![("INSER_VAR".into(), "valeur 'quotée'".into())];
    let out = backend.exec(&request, CancelToken::default()).await.unwrap();
    assert!(out.stdout_text().contains("part"), "{}", out.stdout_text());
    assert!(out.stdout_text().ends_with("valeur 'quotée'"));

    // Codes de sortie et stderr.
    let out = backend
        .exec(&ExecRequest::new("sh", cwd.as_str()).args(["-c", "echo oops >&2; exit 3"]), CancelToken::default())
        .await
        .unwrap();
    assert_eq!(out.code, Some(3));
    assert_eq!(out.stderr_text().trim(), "oops");

    // Entrée standard.
    let mut request = ExecRequest::new("cat", cwd.as_str());
    request.stdin = Some("de l'entrée\nstandard é\n".as_bytes().to_vec());
    let out = backend.exec(&request, CancelToken::default()).await.unwrap();
    assert_eq!(out.stdout_text(), "de l'entrée\nstandard é\n");

    // Programme absent : 127 → ProgramNotFound (la découverte de Git en dépend).
    let err = backend
        .exec(&ExecRequest::new("inser-no-such-program-42", cwd.as_str()), CancelToken::default())
        .await
        .unwrap_err();
    assert!(matches!(err, BackendError::ProgramNotFound(ref p) if p == "inser-no-such-program-42"), "{err:?}");

    // Dossier absent : erreur d'E/S, pas « programme introuvable ».
    let err = backend
        .exec(&ExecRequest::new("true", format!("{}/nope", env.root)), CancelToken::default())
        .await
        .unwrap_err();
    assert!(matches!(err, BackendError::Io(_)), "{err:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn exec_cancel_and_timeout() {
    if real_sh().is_none() {
        eprintln!("pas de sh : annulation distante non testée");
        return;
    }
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;

    let cancel = CancelToken::default();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        trigger.cancel();
    });
    let started = std::time::Instant::now();
    let out = backend
        .exec(&ExecRequest::new("sleep", env.root.as_str()).args(["5"]), cancel)
        .await
        .unwrap();
    assert!(out.cancelled);
    assert_eq!(out.code, None);
    assert!(started.elapsed() < Duration::from_secs(4));
    eventually("signal relayé au serveur", || server.log.has("signal:KILL")).await;

    let mut request = ExecRequest::new("sleep", env.root.as_str()).args(["5"]);
    request.timeout = Some(Duration::from_millis(300));
    let out = backend.exec(&request, CancelToken::default()).await.unwrap();
    assert!(out.timed_out);
    assert_eq!(out.code, None);

    // La connexion reste utilisable.
    let out = backend
        .exec(&ExecRequest::new("printf", env.root.as_str()).args(["ok"]), CancelToken::default())
        .await
        .unwrap();
    assert_eq!(out.stdout_text(), "ok");
}

#[tokio::test(flavor = "multi_thread")]
async fn list_and_search_through_remote_tools() {
    if real_sh().is_none() {
        eprintln!("pas de sh : liste et recherche distantes non testées");
        return;
    }
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let root = env.root_path.clone();
    let write = |rel: &str, contents: &[u8]| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    };
    write("src/main.rs", "fn main() {\n    let café = \"😀 café\";\n}\n".as_bytes());
    write("src/deep/mod.rs", b"// rien\n");
    write("README.md", b"Cafe CAFE caf\xc3\xa9\n");
    write(".hidden/secret.txt", "café\n".as_bytes());
    write("blob.bin", b"caf\xc3\xa9\n\0\x01\x02");
    write("dir with space/f.txt", "un café\n".as_bytes());

    let list = backend.list_files(Path::new(&env.root), 1000).await.unwrap();
    assert_eq!(
        list.files,
        vec!["README.md", "blob.bin", "dir with space/f.txt", "src/deep/mod.rs", "src/main.rs"]
    );
    assert!(!list.truncated);
    let capped = backend.list_files(Path::new(&env.root), 2).await.unwrap();
    assert_eq!(capped.files.len(), 2);
    assert!(capped.truncated);
    assert!(matches!(
        backend.list_files(Path::new(&format!("{}/nope", env.root)), 10).await,
        Err(BackendError::Io(_))
    ));

    struct Collect(Mutex<Vec<FileMatches>>);
    impl SearchSink for Collect {
        fn file(&self, matches: FileMatches) {
            self.0.lock().unwrap().push(matches);
        }
    }
    let query = |pattern: &str| SearchQuery {
        pattern: pattern.into(),
        case_sensitive: false,
        whole_word: false,
        regex: false,
        max_matches: None,
    };
    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    let summary = backend
        .search(Path::new(&env.root), &query("café"), sink.clone(), CancelToken::default())
        .await
        .unwrap();
    let mut files = sink.0.lock().unwrap().clone();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
    // Caché et binaire exclus, comme en local.
    assert_eq!(paths, vec!["README.md", "dir with space/f.txt", "src/main.rs"]);
    let main = files.iter().find(|f| f.path == "src/main.rs").unwrap();
    let m = &main.matches[0];
    assert_eq!(m.line, 2);
    // Colonnes en UTF-16 : `    let ` = 8, « café » = 4 unités.
    assert_eq!((m.col, m.end_col), (9, 13));
    assert_eq!(m.preview, "let café = \"😀 café\";");
    assert_eq!(m.ranges, vec![[4, 8], [15, 19]]);
    assert_eq!(summary.matches, 2 + 1 + 1);
    assert_eq!(summary.files, 3);
    assert!(!summary.truncated && !summary.cancelled);

    // Sensible à la casse, mot entier, regex.
    let mut q = query("Cafe");
    q.case_sensitive = true;
    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    let summary = backend.search(Path::new(&env.root), &q, sink, CancelToken::default()).await.unwrap();
    assert_eq!(summary.matches, 1);
    let mut q = query(r"fn \w+\(");
    q.regex = true;
    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    let summary = backend.search(Path::new(&env.root), &q, sink, CancelToken::default()).await.unwrap();
    assert_eq!(summary.matches, 1);

    // Plafond : résultat tronqué.
    let mut q = query("caf");
    q.max_matches = Some(2);
    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    let summary = backend.search(Path::new(&env.root), &q, sink, CancelToken::default()).await.unwrap();
    assert!(summary.truncated);
    assert!(summary.matches >= 2);

    // Motif invalide : erreur immédiate, comme en local.
    let mut bad = query("(unclosed");
    bad.regex = true;
    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    assert!(matches!(
        backend.search(Path::new(&env.root), &bad, sink, CancelToken::default()).await,
        Err(BackendError::InvalidPattern(_))
    ));

    // Annulée d'avance.
    let cancel = CancelToken::default();
    cancel.cancel();
    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    let summary = backend.search(Path::new(&env.root), &query("café"), sink, cancel).await.unwrap();
    assert!(summary.cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn git_runs_unchanged_over_ssh() {
    if real_sh().is_none() || !Path::new(GIT_ROOT).join("cmd").join("git.exe").is_file() && cfg!(windows) {
        eprintln!("pas de sh ou de git : Git distant non testé");
        return;
    }
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let repo_path = env.root_path.join("repo");
    std::fs::create_dir_all(repo_path.join("sous dossier")).unwrap();
    let repo = PathBuf::from(posix(&repo_path));
    crate::git::init(&backend, &repo).await.unwrap();
    std::fs::write(repo_path.join("sous dossier").join("fichier é.txt"), "x\n").unwrap();

    let discovery = crate::git::discover(&backend, &repo).await;
    let crate::git::Discovery::Repos { repos } = discovery else {
        panic!("dépôt attendu : {discovery:?}");
    };
    assert_eq!(repos[0].root, posix(&repo_path));

    let status = crate::git::status(&backend, &repo).await.unwrap();
    let entry = status
        .entries
        .iter()
        .find(|e| e.entry.path == "sous dossier/fichier é.txt")
        .expect("fichier non suivi listé");
    // Chemin absolu POSIX, comme ceux de l'explorateur distant.
    assert_eq!(entry.abs_path, format!("{}/sous dossier/fichier é.txt", posix(&repo_path)));

    crate::git::stage(&backend, &repo, &["sous dossier/fichier é.txt".into()]).await.unwrap();
    let mut request = ExecRequest::new("git", repo.clone()).args([
        "-c", "user.name=Test", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false",
        "commit", "-q", "-F", "-",
    ]);
    request.stdin = Some("message « accentué » ' $HOME".as_bytes().to_vec());
    let out = backend.exec(&request, CancelToken::default()).await.unwrap();
    assert!(out.success(), "{}", out.stderr_text());
    let shown = crate::git::show(&backend, &repo, crate::git::Revision::Head, "sous dossier/fichier é.txt")
        .await
        .unwrap();
    assert_eq!(shown.as_deref(), Some("x\n"));
}

// --- Terminal ---------------------------------------------------------------------

#[derive(Default)]
struct PtyCollect {
    output: Mutex<Vec<u8>>,
    exit: Mutex<Option<Option<i32>>>,
}

impl PtySink for PtyCollect {
    fn output(&self, data: &[u8]) {
        self.output.lock().unwrap().extend_from_slice(data);
    }
    fn exit(&self, code: Option<i32>) {
        *self.exit.lock().unwrap() = Some(code);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_round_trip_resize_and_exit() {
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let sink = Arc::new(PtyCollect::default());
    let cwd = env.root_path.join("term dir");
    std::fs::create_dir_all(&cwd).unwrap();
    let pty = backend
        .spawn_pty(
            &PtyOptions {
                cwd: Some(PathBuf::from(posix(&cwd))),
                cols: 100,
                rows: 30,
                ..PtyOptions::default()
            },
            sink.clone(),
        )
        .await
        .unwrap();
    assert_eq!(pty.shell_name(), "bash");
    eventually("pseudo-terminal demandé", || server.log.has("pty:100x30:xterm-256color")).await;
    let exec = server.log.find("exec:cd -- ").expect("commande du terminal");
    assert!(exec.contains(&format!("cd -- '{}'", posix(&cwd))), "{exec}");
    assert!(exec.ends_with("exec \"${SHELL:-/bin/sh}\" -l"), "{exec}");

    pty.write("écho 😀\r".as_bytes()).await.unwrap();
    let text = || String::from_utf8_lossy(&sink.output.lock().unwrap()).into_owned();
    eventually("écho reçu", || text().contains("écho 😀")).await;
    pty.resize(120, 40).await.unwrap();
    eventually("redimensionnement relayé", || server.log.has("resize:120x40")).await;
    pty.write(b"exit\r").await.unwrap();
    eventually("fin du shell", || sink.exit.lock().unwrap().is_some()).await;
    assert_eq!(*sink.exit.lock().unwrap(), Some(Some(7)));

    // Dossier absent : refus, comme en local.
    let err = backend
        .spawn_pty(
            &PtyOptions {
                cwd: Some(PathBuf::from(format!("{}/nope", env.root))),
                cols: 80,
                rows: 24,
                ..PtyOptions::default()
            },
            Arc::new(PtyCollect::default()),
        )
        .await
        .err()
        .expect("erreur attendue");
    assert!(matches!(err, BackendError::Io(_)));
}

// --- Surveillance et perte de connexion ------------------------------------------

#[derive(Default)]
struct WatchCollect(Mutex<Vec<WatchEvent>>);

impl WatchSink for WatchCollect {
    fn event(&self, event: WatchEvent) {
        self.0.lock().unwrap().push(event);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn polling_watch_reports_changes() {
    if real_sh().is_none() {
        eprintln!("pas de sh : surveillance distante non testée");
        return;
    }
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    std::fs::create_dir_all(env.root_path.join("node_modules").join("pkg")).unwrap();
    std::fs::write(env.root_path.join("keep.txt"), "1").unwrap();
    let sink = Arc::new(WatchCollect::default());
    let handle = backend.watch(Path::new(&env.root), sink.clone()).await.unwrap();

    let seen = |path: String| {
        let sink = sink.clone();
        move || sink.0.lock().unwrap().iter().any(|e| e.paths.contains(&path))
    };
    std::fs::write(env.root_path.join("new file.txt"), "x").unwrap();
    std::fs::write(env.root_path.join("node_modules").join("pkg").join("i.js"), "x").unwrap();
    eventually("création vue", seen(format!("{}/new file.txt", env.root))).await;
    assert!(!seen(format!("{}/node_modules/pkg/i.js", env.root))());

    // Modification : taille différente pour ne pas dépendre de la précision des dates. Sans
    // GNU find sur l'hôte (macOS, BSD), le relevé ne porte que les chemins (`SNAPSHOT_SCRIPT`) :
    // créations et suppressions sont vues, pas les modifications.
    let gnu_find = std::process::Command::new("find")
        .args([".", "-maxdepth", "0", "-printf", ""])
        .env("PATH", super::test_server::shell_path())
        .current_dir(&env.root_path)
        .output()
        .is_ok_and(|out| out.status.success());
    if gnu_find {
        std::fs::write(env.root_path.join("keep.txt"), "12345").unwrap();
        eventually("modification vue", seen(format!("{}/keep.txt", env.root))).await;
    } else {
        eprintln!("find sans -printf : modification distante non testée");
    }

    std::fs::remove_file(env.root_path.join("new file.txt")).unwrap();
    sink.0.lock().unwrap().clear();
    eventually("suppression vue", seen(format!("{}/new file.txt", env.root))).await;

    drop(handle);
    sink.0.lock().unwrap().clear();
    std::fs::write(env.root_path.join("late.txt"), "x").unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(sink.0.lock().unwrap().is_empty(), "plus d'événement après l'arrêt");
}

#[test]
fn connection_loss_preserves_the_legacy_french_label() {
    assert_eq!(LOST, "connexion SSH perdue");
    assert_eq!(lost_message(), "SSH connection lost");
    crate::i18n::with_language(crate::i18n::Language::French, || assert_eq!(lost_message(), LOST));
}

#[tokio::test(flavor = "multi_thread")]
async fn connection_loss_is_reported_and_operations_fail_cleanly() {
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, events) = connected(&env, &server, key_file).await;
    let file = PathBuf::from(format!("{}/f.txt", env.root));
    backend.write_file(&file, "avant").await.unwrap();

    server.kill_connections();
    eventually("perte signalée", || !events.lock().unwrap().is_empty()).await;
    assert!(matches!(events.lock().unwrap()[0], SessionEvent::Lost { .. }));
    // Une seule alerte.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(events.lock().unwrap().len(), 1);

    let err = backend.write_file(&file, "après").await.unwrap_err();
    assert!(err.to_string().contains(lost_message()), "{err}");
    let err = backend
        .exec(&ExecRequest::new("true", env.root.as_str()), CancelToken::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains(lost_message()), "{err}");
    assert_eq!(std::fs::read_to_string(env.root_path.join("f.txt")).unwrap(), "avant");

    // Reconnexion : nouvelle session, l'écriture passe.
    let (again, again_events) = connected(&env, &server, env.home.join(".ssh").join("id_test")).await;
    again.write_file(&file, "après").await.unwrap();
    assert_eq!(std::fs::read_to_string(env.root_path.join("f.txt")).unwrap(), "après");

    // Fermeture voulue : pas d'alerte.
    again.close();
    drop(again);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(again_events.lock().unwrap().is_empty());
}

// --- Processus longs (serveurs de langage) -------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn spawn_process_streams_kills_and_bypasses_the_exec_limit() {
    use crate::backend::local_process::tests::Collect;
    use crate::backend::ProcessRequest;
    use crate::lsp::framing::{encode, Decoder};

    if real_sh().is_none() {
        eprintln!("pas de sh : processus distants non testés");
        return;
    }
    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (backend, _) = connected(&env, &server, key_file).await;
    let request = |program: &str, args: &[&str]| ProcessRequest {
        program: program.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        cwd: PathBuf::from(&env.root),
        env: vec![("INSER_VAR".into(), "valeur 'x'".into())],
    };

    // Aller-retour stdin → stdout, plusieurs écritures, puis fin de l'entrée.
    let sink = Arc::new(Collect::default());
    let cat = backend.spawn_process(&request("cat", &[]), sink.clone()).await.unwrap();
    cat.write("ligne é\n".as_bytes()).await.unwrap();
    assert!(sink.wait_out("ligne é\n").await, "sortie : {}", sink.out());
    cat.write(b"deux\n").await.unwrap();
    assert!(sink.wait_out("ligne é\ndeux\n").await);

    // Plus de processus que de canaux « exec » courts : aucun n'attend, et
    // les commandes courtes passent toujours.
    let mut others = Vec::new();
    for _ in 0..6 {
        let sink = Arc::new(Collect::default());
        let process = backend.spawn_process(&request("cat", &[]), sink.clone()).await.unwrap();
        process.write(b"ok\n").await.unwrap();
        others.push((process, sink));
    }
    for (_, sink) in &others {
        assert!(sink.wait_out("ok\n").await);
    }
    let out = backend
        .exec(&ExecRequest::new("printf", env.root.as_str()).args(["court"]), CancelToken::default())
        .await
        .unwrap();
    assert_eq!(out.stdout_text(), "court");
    drop(others);

    cat.close_stdin().await.unwrap();
    assert_eq!(sink.wait_exit().await, Some(Some(0)));

    // stderr, variables et code de sortie.
    let sink = Arc::new(Collect::default());
    let _sh = backend
        .spawn_process(&request("sh", &["-c", "printf '%s' \"$INSER_VAR\"; echo oops >&2; exit 3"]), sink.clone())
        .await
        .unwrap();
    assert_eq!(sink.wait_exit().await, Some(Some(3)));
    assert_eq!(sink.out(), "valeur 'x'");
    assert_eq!(sink.err().trim(), "oops");

    // Tuer : le signal part et la fin est notifiée.
    let sink = Arc::new(Collect::default());
    let sleeper = backend.spawn_process(&request("sleep", &["30"]), sink.clone()).await.unwrap();
    sleeper.kill().await.unwrap();
    assert!(sink.wait_exit().await.is_some(), "fin attendue après kill");
    eventually("signal relayé au serveur", || server.log.has("signal:KILL")).await;

    // Lâcher la poignée tue aussi.
    let sink = Arc::new(Collect::default());
    let sleeper = backend.spawn_process(&request("sleep", &["30"]), sink.clone()).await.unwrap();
    drop(sleeper);
    assert!(sink.wait_exit().await.is_some(), "fin attendue après lâcher");

    // Programme absent : refusé d'emblée.
    let err = backend
        .spawn_process(&request("inser-no-such-program-42", &[]), Arc::new(Collect::default()))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, BackendError::ProgramNotFound(_)), "{err:?}");
    assert!(backend.which("sh").await.unwrap().is_some());
    assert!(backend.which("inser-no-such-program-42").await.unwrap().is_none());
    // Trouvé dans le PATH non interactif : rien à ajouter au lancement.
    let sh = backend.locate("sh").await.unwrap().unwrap();
    assert!(sh.env.is_empty(), "{sh:?}");
    assert!(backend.locate("inser-no-such-program-42").await.unwrap().is_none());
    assert!(backend.is_remote());

    // Un vrai échange LSP (faux serveur) au travers du canal.
    let fake = posix(&crate::backend::fake_lsp_path());
    let sink = Arc::new(Collect::default());
    let lsp = backend.spawn_process(&request(&fake, &[]), sink.clone()).await.unwrap();
    let initialize = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"rootUri":null,"capabilities":{}}}"#;
    lsp.write(&encode(initialize)).await.unwrap();
    let mut response = None;
    crate::test_wait::until_async(Duration::from_millis(25), || {
        let mut decoder = Decoder::default();
        decoder.feed(&sink.stdout.lock().unwrap());
        if let Some(Ok(body)) = decoder.next_frame() {
            response = Some(serde_json::from_slice::<serde_json::Value>(&body).unwrap());
        }
        response.is_some()
    })
    .await;
    let response = response.expect("réponse à initialize");
    assert_eq!(response["id"], 1);
    assert!(response["result"]["capabilities"]["completionProvider"].is_object());
    lsp.write(&encode(br#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#)).await.unwrap();
    lsp.write(&encode(br#"{"jsonrpc":"2.0","method":"exit"}"#)).await.unwrap();
    assert_eq!(sink.wait_exit().await, Some(Some(0)));
}

// --- Machines du workspace ------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn one_connection_per_machine_and_release_or_replace_spare_local() {
    use crate::backend::local::LocalBackend;
    use crate::commands::{AppState, LOCAL};
    use crate::remote::{attach, release, replace, RemoteState};

    let env = Env::new(None);
    let (server, key_file) = key_server(&env).await;
    let (first, first_events) = connected(&env, &server, key_file.clone()).await;
    let (second, second_events) = connected(&env, &server, key_file.clone()).await;
    let state = AppState::with_remote(Arc::new(LocalBackend), RemoteState::with_paths(None));
    let root = PathBuf::from(&env.root);
    std::fs::write(env.root_path.join("a.txt"), "a").unwrap();

    // Même alias, utilisateur et port : une seule machine, une seule connexion.
    let key = attach(&state, first.clone());
    assert_eq!(key, format!("ssh:tester@test:{}", server.addr.port()));
    assert_eq!(attach(&state, second.clone()), key);
    eventually("doublon fermé", || second.session.handle.is_closed()).await;
    assert!(!first.session.handle.is_closed());
    let names = |entries: Vec<crate::backend::DirEntry>| entries.into_iter().map(|e| e.name).collect::<Vec<_>>();
    let listed = state.backend_for(&key).unwrap().read_dir(&root).await.unwrap();
    assert_eq!(names(listed), vec!["a.txt"]);

    // Perte puis reconnexion : la nouvelle connexion prend la même clé.
    server.kill_connections();
    eventually("perte signalée", || !first_events.lock().unwrap().is_empty()).await;
    assert!(state.backend_for(&key).unwrap().read_dir(&root).await.is_err());
    // La perte ne touche pas la machine locale.
    assert!(state.backend_for(LOCAL).unwrap().read_dir(&env.root_path).await.is_ok());
    let (third, _) = connected(&env, &server, key_file).await;
    replace(&state, &key, third.clone()).unwrap();
    let listed = state.backend_for(&key).unwrap().read_dir(&root).await.unwrap();
    assert_eq!(names(listed), vec!["a.txt"]);

    // Fermeture voulue : la connexion se ferme sans alerte, `local` reste.
    release(&state, &key);
    eventually("connexion fermée", || third.session.handle.is_closed()).await;
    let err = state.backend_for(&key).err().expect("machine retirée").to_string();
    assert!(err.contains("SSH connection closed"), "{err}");
    assert!(state.backend_for(LOCAL).is_ok());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(second_events.lock().unwrap().is_empty(), "un doublon fermé n'est pas une perte");
}
