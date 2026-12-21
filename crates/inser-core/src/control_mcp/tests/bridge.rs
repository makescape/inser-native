//! US89 · T408 : la commande que montre « Ouvrir la voie » démarre, seule, une session MCP stdio
//! complète (`initialize`, `tools/list`, `list_sessions`), sans outil externe, sur de **vrais
//! processus**.
//!
//! Ce binaire de test joue le rôle d'inser : lancé avec [`BRIDGE_ARG`] en premier argument, il
//! passe au pont avant que `main` (et donc le lanceur des tests) ne démarre, comme l'aiguillage
//! de `crates/inser-app/src/main.rs` passe avant GPUI ([`bridge_entry`]). Sa sortie standard ne
//! porte donc que ce que le pont y écrit. Le test ignoré [`pont_binaire_inser_reel`] rejoue les
//! mêmes scénarios sur le vrai exécutable d'inser.
//!
//! Le serveur, l'horloge et les données sont synthétiques ; la voie est une socket Unix éphémère
//! dans un dossier de test neuf dont le nom porte une espace et une apostrophe. Le pont tourne
//! avec un environnement vidé : `PATH` vide (aucun `nc` ni autre outil ne peut être trouvé),
//! `HOME`, `INSER_DATA_DIR` et `TMPDIR` dans un dossier vide qui doit le rester. `/bin/sh` ne sert
//! qu'à coller la commande telle qu'elle est affichée. Aucun réseau, profil ni programme réel.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::*;

/// Avant `main` : ce binaire de test se comporte comme inser lancé avec [`BRIDGE_ARG`].
#[cfg(target_os = "macos")]
#[used]
#[link_section = "__DATA,__mod_init_func"]
static BRIDGE_ENTRY: extern "C" fn() = bridge_entry;
#[cfg(target_os = "linux")]
#[used]
#[link_section = ".init_array"]
static BRIDGE_ENTRY: extern "C" fn() = bridge_entry;

extern "C" fn bridge_entry() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == BRIDGE_ARG) {
        std::process::exit(run_bridge_command(args));
    }
}

/// Le programme qui sert de pont : ce binaire de test, ou le vrai inser ([`pont_binaire_inser_reel`]).
fn this_program() -> PathBuf {
    std::env::current_exe().unwrap()
}

struct Lab {
    _dir: tempfile::TempDir,
    /// Le dossier des voies, privé, au nom difficile à citer.
    voies: PathBuf,
    /// `HOME`, `INSER_DATA_DIR` et `TMPDIR` du pont : il doit rester vide.
    profile: PathBuf,
    server: Arc<ControlMcp>,
    clock: Arc<ManualClock>,
}

fn lab() -> Lab {
    lab_with(tempfile::tempdir().unwrap())
}

fn lab_with(dir: tempfile::TempDir) -> Lab {
    let voies = dir.path().join("l'a b");
    let profile = dir.path().join("profil");
    std::fs::create_dir(&profile).unwrap();
    let (server, clock) = enabled();
    Lab { _dir: dir, voies, profile, server, clock }
}

impl Lab {
    /// Une voie ouverte pour un nouveau client en lecture sur `projects`.
    fn voie(&self, name: &str, projects: &[&str]) -> (ClientId, PathBuf) {
        let client = read_all(&self.server, name, projects);
        let path = self.server.listen_unix(&client, &self.voies).unwrap();
        (client, path)
    }

    /// Le pont lancé comme le ferait un client MCP : `program` et `args`, environnement vidé.
    fn spawn(&self, program: &Path, args: &[OsString]) -> Bridge {
        self.spawn_in(&self.profile, program, args)
    }

    /// [`Lab::spawn`] depuis le dossier courant `dir`.
    fn spawn_in(&self, dir: &Path, program: &Path, args: &[OsString]) -> Bridge {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .env_clear()
            .env("PATH", "")
            .env("HOME", &self.profile)
            .env("INSER_DATA_DIR", &self.profile)
            .env("TMPDIR", &self.profile)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take();
        let out = BufReader::new(child.stdout.take().unwrap());
        Bridge { child, stdin, out }
    }

    /// La commande affichée, collée telle quelle dans un shell.
    fn spawn_shell(&self, command: &str) -> Bridge {
        self.spawn_shell_in(&self.profile, command)
    }

    /// [`Lab::spawn_shell`] depuis le dossier courant `dir`.
    fn spawn_shell_in(&self, dir: &Path, command: &str) -> Bridge {
        self.spawn_in(dir, Path::new("/bin/sh"), &["-c".into(), command.into()])
    }

    /// La forme JSON de la configuration d'un client MCP : `command` et `args`, sans shell.
    fn spawn_json(&self, config: &str) -> Bridge {
        self.spawn_json_in(&self.profile, config)
    }

    /// [`Lab::spawn_json`] depuis le dossier courant `dir`.
    fn spawn_json_in(&self, dir: &Path, config: &str) -> Bridge {
        let v: Value = serde_json::from_str(config).unwrap();
        let command = v["command"].as_str().unwrap();
        let args: Vec<OsString> = v["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().into()).collect();
        self.spawn_in(dir, Path::new(command), &args)
    }

    /// Le pont n'a rien lu ni écrit dans son profil, son dossier personnel ou ses temporaires.
    fn assert_profile_untouched(&self) {
        let left: Vec<_> = std::fs::read_dir(&self.profile).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(left.is_empty(), "le pont a écrit {left:?}");
    }
}

struct Bridge {
    child: Child,
    stdin: Option<ChildStdin>,
    out: BufReader<ChildStdout>,
}

/// Fin d'un pont : code de sortie, ce qui restait sur sa sortie standard, sa sortie d'erreur.
struct Ended {
    code: Option<i32>,
    rest: String,
    stderr: String,
}

impl Bridge {
    async fn send_raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let stdin = self.stdin.as_mut().expect("entrée ouverte");
        stdin.write_all(bytes).await?;
        stdin.flush().await
    }

    async fn send(&mut self, v: Value) {
        let mut line = v.to_string().into_bytes();
        line.push(b'\n');
        self.send_raw(&line).await.unwrap();
    }

    async fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(req(id, method, params)).await;
        let r = self.recv().await.expect("une réponse");
        assert_eq!(r["id"], json!(id), "{r}");
        r
    }

    async fn tool(&mut self, id: u64, name: &str, args: Value) -> Value {
        self.call(id, "tools/call", json!({ "name": name, "arguments": args })).await
    }

    /// La ligne suivante de la sortie standard, qui doit être un message JSON-RPC 2.0 ; `None` à
    /// la fin de la sortie.
    async fn recv(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = tokio::time::timeout(crate::test_wait::PATIENCE, self.out.read_line(&mut line)).await.expect("réponse du pont").unwrap();
        if n == 0 {
            return None;
        }
        let v: Value = serde_json::from_str(line.trim_end_matches('\n')).unwrap_or_else(|_| panic!("sortie standard hors MCP : {line:?}"));
        assert_eq!(v["jsonrpc"], "2.0", "sortie standard hors MCP : {line:?}");
        Some(v)
    }

    /// Ferme l'entrée standard (ou la garde ouverte) et attend la fin du processus.
    async fn end(mut self, close_stdin: bool) -> Ended {
        let keep = if close_stdin {
            drop(self.stdin.take());
            None
        } else {
            self.stdin.take()
        };
        let mut stderr = self.child.stderr.take().unwrap();
        let status = tokio::time::timeout(crate::test_wait::PATIENCE, self.child.wait()).await.expect("pont terminé").unwrap();
        let mut rest = String::new();
        self.out.read_to_string(&mut rest).await.unwrap();
        let mut err = String::new();
        stderr.read_to_string(&mut err).await.unwrap();
        drop(keep);
        Ended { code: status.code(), rest, stderr: err }
    }

    /// Initialisation complète : version négociée, puis notification `initialized`.
    async fn initialize(&mut self) -> Value {
        let r = self
            .call(0, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "assistant", "version": "1" } }))
            .await;
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18", "{r}");
        assert_eq!(r["result"]["serverInfo"]["name"], "inser-control", "{r}");
        self.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
        r
    }

    /// Les noms des projets lus.
    async fn project_names(&mut self, id: u64) -> Vec<String> {
        let r = self.tool(id, "list_projects", json!({})).await;
        ok(&r)["projects"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
    }
}

/// Les identifiants de session lus par le canal en mémoire du même client, pour comparer.
fn sessions_seen_directly(server: &Arc<ControlMcp>, client: &ClientId) -> BTreeSet<String> {
    let mut ch = ready(server, client);
    let (all, _) = every_session(&mut ch, 50);
    all.iter().map(|s| s["id"].as_str().unwrap().to_string()).collect()
}

// ---------- scénarios, joués par ce binaire de test et par le vrai inser ----------

/// La commande affichée, collée dans un shell : session complète, refus neutres, lignes
/// invalides ou trop longues sans plantage, fin propre quand l'entrée standard se ferme.
async fn session_complete(program: &Path) {
    let lab = lab();
    let (x, path) = lab.voie("Assistant X", &[ALPHA]);
    let command = bridge_command_line(program, &path).expect("commande affichable");
    assert!(!command.contains("nc "), "aucun outil externe : {command}");
    assert!(command.contains(BRIDGE_ARG), "{command}");
    let mut b = lab.spawn_shell(&command);

    b.initialize().await;
    let tools = b.call(1, "tools/list", json!({})).await;
    let names: BTreeSet<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, BTreeSet::from(["get_session_status", "list_projects", "list_sessions"]), "{tools}");
    for t in tools["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["annotations"]["readOnlyHint"], json!(true), "{t}");
    }
    assert_eq!(b.project_names(2).await, ["alpha"]);

    // Lecture paginée complète : exactement les sessions que le même client lit en mémoire.
    let mut seen = BTreeSet::new();
    let mut page = b.tool(3, "list_sessions", json!({ "limit": 2 })).await;
    let mut id = 4;
    loop {
        let content = ok(&page).clone();
        assert_minimal(&page.to_string());
        seen.extend(content["sessions"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()));
        let Some(cursor) = content["nextCursor"].as_str() else { break };
        page = b.tool(id, "list_sessions", json!({ "cursor": cursor })).await;
        id += 1;
    }
    assert!(seen.len() > 2, "plusieurs pages lues");
    assert_eq!(seen, sessions_seen_directly(&lab.server, &x));
    let one = seen.iter().next().unwrap().clone();
    let status = b.tool(20, "get_session_status", json!({ "session": one })).await;
    assert_eq!(ok(&status)["id"], json!(one));
    assert_minimal(&status.to_string());

    // Pas un droit de plus que la voie : projet exclu, mutation, historique.
    let out = b.tool(21, "list_sessions", json!({ "project": "p_0000000000000000" })).await;
    assert_eq!(tool_error(&out), "not_found");
    assert_eq!(rpc_error(&b.tool(22, "create_session", json!({ "project": "p_0000000000000000", "prompt": "x", "key": "k" })).await), INVALID_PARAMS);
    assert_eq!(rpc_error(&b.tool(23, "get_history", json!({ "session": one })).await), INVALID_PARAMS);

    // Lignes invalides ou trop longues : une erreur, la session continue.
    b.send_raw(b"{pas du json\n").await.unwrap();
    assert_eq!(rpc_error(&b.recv().await.unwrap()), PARSE_ERROR);
    let mut long = vec![b'a'; MAX_LINE + 10];
    long.push(b'\n');
    b.send_raw(&long).await.unwrap();
    assert_eq!(rpc_error(&b.recv().await.unwrap()), INVALID_REQUEST);
    b.send_raw(&[0xff, 0xfe, b'\n']).await.unwrap();
    assert_eq!(rpc_error(&b.recv().await.unwrap()), PARSE_ERROR);
    assert_eq!(b.project_names(24).await, ["alpha"]);
    let reasons: Vec<RefusalReason> = lab.server.refusals().iter().map(|e| e.reason).collect();
    assert!(reasons.contains(&RefusalReason::TooLarge) && reasons.contains(&RefusalReason::Malformed), "{reasons:?}");

    // L'entrée standard se ferme : fin ordinaire, rien d'autre sur la sortie, rien sur l'erreur.
    let end = b.end(true).await;
    assert_eq!(end.code, Some(EXIT_DONE), "{}", end.stderr);
    assert_eq!(end.rest, "");
    assert_eq!(end.stderr, "");
    lab.assert_profile_untouched();
    // La voie reste ouverte pour une autre session du même client.
    assert!(path.exists());
    lab.server.shutdown();
}

/// La forme JSON de la configuration d'un client MCP, sans shell ; retrait avec l'entrée
/// standard encore ouverte, puis la même commande refusée.
async fn retrait_entree_ouverte(program: &Path) {
    let lab = lab();
    let (x, path) = lab.voie("Assistant X", &[ALPHA]);
    let config = bridge_config_json(program, &path).expect("configuration JSON");
    let mut b = lab.spawn_json(&config);
    b.initialize().await;
    let first = b.tool(1, "list_sessions", json!({ "limit": 1 })).await;
    let cursor = ok(&first)["nextCursor"].as_str().unwrap().to_string();

    assert!(lab.server.revoke(&x));
    // Rien de plus n'arrive, et le pont s'arrête de lui-même, entrée standard toujours ouverte.
    assert!(b.recv().await.is_none(), "sortie close au retrait");
    let end = b.end(false).await;
    assert_eq!(end.code, Some(EXIT_CLOSED), "{}", end.stderr);
    assert_eq!(end.rest, "");
    assert!(end.stderr.starts_with("inser: ") && end.stderr.contains("closed"), "{}", end.stderr);
    assert!(!end.stderr.contains(&*path.to_string_lossy()), "aucun chemin sur la sortie d'erreur");

    // La même commande, relancée avec l'ancien curseur : refusée avant toute sortie.
    let mut again = lab.spawn_json(&config);
    let _ = again.send_raw(format!("{}\n", req(2, "tools/call", json!({ "name": "list_sessions", "arguments": { "cursor": cursor } }))).as_bytes()).await;
    let end = again.end(true).await;
    assert_eq!(end.code, Some(EXIT_UNAVAILABLE), "{}", end.stderr);
    assert_eq!(end.rest, "", "rien sur la sortie standard");
    assert!(end.stderr.starts_with("inser: "), "{}", end.stderr);
    lab.assert_profile_untouched();
    lab.server.shutdown();
}

/// Refusé au départ, sans rien écrire sur la sortie standard : voie inexistante, inser qui ne
/// tourne plus, voie d'un profil quitté, usage incorrect.
async fn refus_au_depart(program: &Path) {
    let lab = lab();
    let (_x, path) = lab.voie("Assistant X", &[ALPHA]);
    let refused = |code: i32, end: Ended, what: &str| {
        assert_eq!(end.code, Some(code), "{what} : {}", end.stderr);
        assert_eq!(end.rest, "", "{what} : rien sur la sortie standard");
        assert!(end.stderr.starts_with("inser: ") && end.stderr.ends_with('\n'), "{what} : {:?}", end.stderr);
        end.stderr
    };
    let run = |socket: &Path| bridge_config_json(program, socket).unwrap();

    // Une voie jamais ouverte.
    let missing = path.with_file_name("0000000000000000.sock");
    let err = refused(EXIT_UNAVAILABLE, lab.spawn_json(&run(&missing)).end(true).await, "voie inexistante");
    assert!(err.contains("closed"), "{err}");

    // Inser ne tourne plus : la socket est restée, personne n'écoute.
    let stale = path.with_file_name("1111111111111111.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    let err = refused(EXIT_UNAVAILABLE, lab.spawn_json(&run(&stale)).end(true).await, "inser arrêté");
    assert!(err.contains("not running"), "{err}");

    // Le profil a changé : la voie de l'ancien profil a disparu.
    lab.server.forget_profile();
    lab.server.publish(snapshot());
    lab.server.set_enabled(true);
    assert!(!path.exists());
    refused(EXIT_UNAVAILABLE, lab.spawn_json(&run(&path)).end(true).await, "autre profil");

    // Usage : aucun chemin, deux chemins.
    let arg = |s: &str| OsString::from(s);
    for args in [vec![arg(BRIDGE_ARG)], vec![arg(BRIDGE_ARG), path.clone().into(), path.clone().into()]] {
        let err = refused(EXIT_USAGE, lab.spawn(program, &args).end(true).await, "usage");
        assert!(err.contains(BRIDGE_ARG), "{err}");
    }
    // Un chemin relatif est accepté (comme `nc -U`) et résolu contre le dossier courant du pont :
    // aucune voie à ce chemin depuis ce dossier, donc indisponible.
    let err = refused(EXIT_UNAVAILABLE, lab.spawn(program, &[arg(BRIDGE_ARG), arg("voie.sock")]).end(true).await, "chemin relatif");
    assert!(err.contains("relative"), "{err}");
    lab.assert_profile_untouched();
    lab.server.shutdown();
}

/// Une autorisation expirée : la demande suivante reçoit un refus neutre, puis la voie se ferme.
async fn expiration_entree_ouverte(program: &Path) {
    let lab = lab();
    let x = grant(&lab.server, "Assistant X", &[ALPHA], &[Category::Sessions], GrantDuration::Minutes(15));
    let path = lab.server.listen_unix(&x, &lab.voies).unwrap();
    let mut b = lab.spawn_json(&bridge_config_json(program, &path).unwrap());
    b.initialize().await;
    // Un aller-retour : la notification `initialized` est servie avant l'échéance.
    b.call(1, "tools/list", json!({})).await;
    lab.clock.advance(16 * MINUTE);
    b.send(req(2, "tools/call", json!({ "name": "list_projects", "arguments": {} }))).await;
    assert_eq!(rpc_error(&b.recv().await.unwrap()), UNAUTHORIZED);
    assert!(b.recv().await.is_none(), "voie fermée après le refus");
    assert_eq!(lab.server.refusals().last().unwrap().reason, RefusalReason::Expired);
    let end = b.end(false).await;
    assert_eq!(end.code, Some(EXIT_CLOSED), "{}", end.stderr);
    assert_eq!(end.rest, "");
    lab.server.shutdown();
}

/// Deux ponts sur la même voie : le même client, avec les mêmes identifiants et pas plus ; au
/// plus [`CONNECTIONS_PER_CLIENT`] connexions, la suivante est fermée aussitôt ; le retrait
/// arrête les deux.
async fn deux_ponts_meme_voie(program: &Path) {
    let lab = lab();
    let (x, path) = lab.voie("Assistant X", &[ALPHA]);
    let config = bridge_config_json(program, &path).unwrap();
    let mut one = lab.spawn_json(&config);
    let mut two = lab.spawn_json(&config);
    one.initialize().await;
    two.initialize().await;
    let ids = |r: &Value| -> BTreeSet<String> { ok(r)["sessions"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect() };
    let a = one.tool(1, "list_sessions", json!({ "limit": 50 })).await;
    let b = two.tool(1, "list_sessions", json!({ "limit": 50 })).await;
    assert_eq!(ids(&a), ids(&b));
    assert_eq!(ids(&a), sessions_seen_directly(&lab.server, &x));
    assert_eq!(two.project_names(2).await, ["alpha"]);

    // Deux places de plus prises : le cinquième pont est fermé dès sa connexion.
    let mut held = Vec::new();
    for _ in 2..CONNECTIONS_PER_CLIENT {
        let (r, mut w) = tokio::net::UnixStream::connect(&path).await.unwrap().into_split();
        let mut r = tokio::io::BufReader::new(r);
        send(&mut w, req(0, "initialize", json!({}))).await;
        assert!(recv(&mut r).await.is_some());
        held.push((r, w));
    }
    let fifth = lab.spawn_json(&config).end(false).await;
    assert_eq!(fifth.code, Some(EXIT_CLOSED), "{}", fifth.stderr);
    assert_eq!(fifth.rest, "");
    assert_eq!(lab.server.refusals().last().unwrap().reason, RefusalReason::TooManyConnections);

    lab.server.revoke(&x);
    for b in [one, two] {
        let end = b.end(false).await;
        assert_eq!(end.code, Some(EXIT_CLOSED), "{}", end.stderr);
        assert_eq!(end.rest, "");
    }
    lab.server.shutdown();
}

/// Deux clients sur des projets disjoints, chacun par son pont : aucune donnée croisée ; le
/// retrait du premier pendant sa lecture paginée refuse sa page suivante, le second lit encore.
async fn projets_disjoints_retrait_pendant_pagination(program: &Path) {
    let lab = lab();
    let (x, px) = lab.voie("Assistant X", &[ALPHA]);
    let (y, py) = lab.voie("Assistant Y", &[BETA]);
    let mut a = lab.spawn_shell(&bridge_command_line(program, &px).unwrap());
    let mut b = lab.spawn_json(&bridge_config_json(program, &py).unwrap());
    a.initialize().await;
    b.initialize().await;
    assert_eq!(a.project_names(1).await, ["alpha"]);
    assert_eq!(b.project_names(1).await, ["beta"]);
    let pa = a.tool(2, "list_sessions", json!({ "limit": 1 })).await;
    let pb = b.tool(2, "list_sessions", json!({ "limit": 1 })).await;
    let (ca, cb) = (ok(&pa)["nextCursor"].as_str().unwrap().to_string(), ok(&pb)["nextCursor"].as_str().unwrap().to_string());
    let xs = sessions_seen_directly(&lab.server, &x);
    let ys = sessions_seen_directly(&lab.server, &y);
    assert!(xs.is_disjoint(&ys));
    // Un curseur de l'autre client : refusé sans rien dire de plus.
    assert_eq!(tool_error(&a.tool(3, "list_sessions", json!({ "cursor": cb })).await), "invalid_cursor");

    assert!(lab.server.revoke(&x));
    let _ = a.send_raw(format!("{}\n", req(4, "tools/call", json!({ "name": "list_sessions", "arguments": { "cursor": ca } }))).as_bytes()).await;
    assert!(a.recv().await.is_none(), "page suivante refusée : voie fermée");
    let end = a.end(false).await;
    assert_eq!(end.code, Some(EXIT_CLOSED), "{}", end.stderr);
    assert_eq!(end.rest, "");

    let next = b.tool(4, "list_sessions", json!({ "cursor": cb })).await;
    for s in ok(&next)["sessions"].as_array().unwrap() {
        assert!(ys.contains(s["id"].as_str().unwrap()), "{next}");
    }
    let end = b.end(true).await;
    assert_eq!(end.code, Some(EXIT_DONE), "{}", end.stderr);
    lab.assert_profile_untouched();
    lab.server.shutdown();
}

/// Revue RU89-R01, constat 1 : plusieurs réponses en vol quand inser ferme la voie pendant que le
/// client écrit encore. Un serveur de test joue inser : il reçoit une requête, écrit
/// [`EN_VOL`] réponses complètes (bien plus que ce que gardent la socket et le tube), puis ferme
/// la voie sans lire le reste ; le client, lui, n'arrête pas d'écrire, si bien que l'écriture du
/// pont vers la voie échoue pendant que des réponses restent à transmettre. Tout ce que le
/// serveur a écrit avant de fermer arrive, ligne par ligne, chaque ligne entière ; le pont finit
/// sur « voie fermée ».
async fn reponses_en_vol_a_la_fermeture(program: &Path) {
    let lab = lab();
    let sock = lab.voies.with_file_name("serveur.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let mut b = lab.spawn_json(&bridge_config_json(program, &sock).unwrap());
    let (stream, _) = tokio::time::timeout(crate::test_wait::PATIENCE, listener.accept()).await.expect("pont connecté").unwrap();
    let (from_bridge, mut to_bridge) = stream.into_split();
    let mut from_bridge = BufReader::new(from_bridge);
    b.send(req(0, "tools/list", json!({}))).await;
    let mut first = String::new();
    tokio::time::timeout(crate::test_wait::PATIENCE, from_bridge.read_line(&mut first)).await.expect("requête relayée").unwrap();
    assert_eq!(serde_json::from_str::<Value>(&first).unwrap()["id"], json!(0));

    // Le client écrit sans relâche jusqu'à ce que le pont ne lise plus son entrée.
    let mut stdin = b.stdin.take().unwrap();
    let ask = format!("{}\n", req(1, "tools/call", json!({ "name": "list_projects", "arguments": {} })));
    let client = tokio::spawn(async move { while stdin.write_all(ask.as_bytes()).await.is_ok() {} });
    // Inser : les réponses en vol, puis la voie fermée sans lire ce que le client a encore envoyé.
    let sent: Vec<String> = (1..=EN_VOL).map(|i| json!({ "jsonrpc": "2.0", "id": i, "result": { "pad": "x".repeat(4000 + i as usize % 97) } }).to_string()).collect();
    let lines = sent.clone();
    let server = tokio::spawn(async move {
        for line in &lines {
            to_bridge.write_all(line.as_bytes()).await.unwrap();
            to_bridge.write_all(b"\n").await.unwrap();
        }
        drop(to_bridge);
        drop(from_bridge);
    });

    let mut got = Vec::new();
    loop {
        let mut line = String::new();
        let n = tokio::time::timeout(crate::test_wait::PATIENCE, b.out.read_line(&mut line)).await.expect("sortie du pont").unwrap();
        if n == 0 {
            break;
        }
        assert!(line.ends_with('\n'), "ligne coupée sur la sortie standard : {} octets", line.len());
        got.push(line.trim_end_matches('\n').to_string());
    }
    server.await.unwrap();
    assert_eq!(got.len(), sent.len(), "réponses perdues");
    assert!(got == sent, "réponses altérées");
    let end = b.end(false).await;
    tokio::time::timeout(crate::test_wait::PATIENCE, client).await.expect("le client cesse d'écrire").unwrap();
    assert_eq!(end.code, Some(EXIT_CLOSED), "{}", end.stderr);
    assert_eq!(end.rest, "");
    lab.assert_profile_untouched();
    lab.server.shutdown();
}

/// Réponses en vol de [`reponses_en_vol_a_la_fermeture`] : environ 1,6 Mo.
const EN_VOL: u64 = 400;

// ---------- ce binaire de test comme inser ----------

/// La commande affichée : le programme d'inser, l'argument du pont et la voie, chacun cité pour
/// un shell POSIX ; la forme JSON porte les mêmes mots, sans citation.
#[test]
fn commande_affichee_citee_pour_le_shell_et_le_json() {
    let program = Path::new("/Applications/Mon inser.app/Contents/MacOS/inser");
    let socket = Path::new("/tmp/l'a b/0123456789abcdef.sock");
    assert_eq!(
        bridge_command_line(program, socket).unwrap(),
        r"'/Applications/Mon inser.app/Contents/MacOS/inser' --control-mcp-bridge '/tmp/l'\''a b/0123456789abcdef.sock'"
    );
    let plain = bridge_command_line(Path::new("/opt/inser"), Path::new("/tmp/inser-control/ab.sock")).unwrap();
    assert_eq!(plain, "/opt/inser --control-mcp-bridge /tmp/inser-control/ab.sock");
    let config: Value = serde_json::from_str(&bridge_config_json(program, socket).unwrap()).unwrap();
    assert_eq!(config, json!({ "command": program.to_str().unwrap(), "args": [BRIDGE_ARG, socket.to_str().unwrap()] }));
    // Un chemin qui ne s'écrit pas en texte n'est jamais montré déformé.
    use std::os::unix::ffi::OsStrExt as _;
    let odd = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff.sock"));
    assert_eq!(bridge_command_line(program, odd), None);
    assert_eq!(bridge_config_json(program, odd), None);
    assert_eq!(bridge_program(), std::env::current_exe().ok());
}

#[tokio::test]
async fn pont_session_complete_par_la_commande_affichee() {
    session_complete(&this_program()).await;
}

#[tokio::test]
async fn pont_retrait_avec_entree_ouverte_puis_refus() {
    retrait_entree_ouverte(&this_program()).await;
}

#[tokio::test]
async fn pont_refus_au_depart_sans_sortie_standard() {
    refus_au_depart(&this_program()).await;
}

#[tokio::test]
async fn pont_expiration_avec_entree_ouverte() {
    expiration_entree_ouverte(&this_program()).await;
}

#[tokio::test]
async fn pont_deux_ponts_sur_la_meme_voie() {
    deux_ponts_meme_voie(&this_program()).await;
}

#[tokio::test]
async fn pont_projets_disjoints_retrait_pendant_pagination() {
    projets_disjoints_retrait_pendant_pagination(&this_program()).await;
}

#[tokio::test]
async fn pont_reponses_en_vol_remises_entieres_a_la_fermeture() {
    reponses_en_vol_a_la_fermeture(&this_program()).await;
}

/// Revue RU89-R01, constat 1, sur le relais lui-même et sans course : la voie a déjà tout envoyé
/// et l'écriture vers elle échoue ; la sortie du client n'accepte que 5 octets tant que cet
/// échec n'a pas eu lieu. Le relais doit remettre toutes les lignes, entières, avant de rendre
/// « voie fermée ».
#[tokio::test]
async fn relais_remet_tout_quand_l_ecriture_vers_la_voie_echoue() {
    use std::pin::Pin;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;
    use std::task::{Context, Poll};

    /// La voie, côté écriture : refuse tout, et le note.
    struct Refused(Arc<AtomicBool>);
    impl tokio::io::AsyncWrite for Refused {
        fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[u8]) -> Poll<std::io::Result<usize>> {
            self.0.store(true, Ordering::SeqCst);
            Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
    /// La sortie du client : 5 octets, puis en attente tant que la voie n'a rien refusé.
    struct Slow {
        got: Arc<Mutex<Vec<u8>>>,
        refused: Arc<AtomicBool>,
    }
    impl tokio::io::AsyncWrite for Slow {
        fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
            let mut got = self.got.lock().unwrap();
            let n = if self.refused.load(Ordering::SeqCst) { buf.len() } else { buf.len().min(5usize.saturating_sub(got.len())) };
            if n == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            got.extend_from_slice(&buf[..n]);
            Poll::Ready(Ok(n))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    let sent: String = (1..=3).map(|i| format!("{}\n", json!({ "jsonrpc": "2.0", "id": i, "result": {} }))).collect();
    let refused = Arc::new(AtomicBool::new(false));
    let got = Arc::new(Mutex::new(Vec::new()));
    let input = format!("{}\n", req(4, "tools/list", json!({})));
    let out = Slow { got: got.clone(), refused: refused.clone() };
    let end = super::super::transport::relay(sent.as_bytes(), Refused(refused.clone()), input.as_bytes(), out).await.unwrap();
    assert!(refused.load(Ordering::SeqCst), "l'écriture vers la voie a bien échoué");
    let got = String::from_utf8(got.lock().unwrap().clone()).unwrap();
    assert_eq!(got, sent, "tout ce que la voie a envoyé, lignes entières");
    assert_eq!(end, BridgeEnd::ChannelClosed);
}

/// US89 · décision U89-B01 (option A) : la commande d'une voie au chemin relatif est affichée
/// seule, sans `cd`, sans `exec` ni parenthèses, exactement comme celle d'une voie absolue.
#[test]
fn commande_affichee_pour_une_voie_relative() {
    let program = Path::new("/opt/inser");
    let socket = Path::new("./tmp/inser-control/0123456789abcdef.sock");
    let command = bridge_command_line(program, socket).unwrap();
    assert_eq!(command, "/opt/inser --control-mcp-bridge ./tmp/inser-control/0123456789abcdef.sock");
    assert!(!command.contains("cd ") && !command.contains("exec") && !command.contains('(') && !command.contains(')'), "{command}");
    // Voie absolue : la commande de U89-A03, octet pour octet.
    let absolute = Path::new("/tmp/inser-control/ab.sock");
    assert_eq!(bridge_command_line(program, absolute).unwrap(), "/opt/inser --control-mcp-bridge /tmp/inser-control/ab.sock");
    // La forme JSON porte le chemin tel quel (le format commun de `mcpServers` n'a pas de dossier).
    let config: Value = serde_json::from_str(&bridge_config_json(program, socket).unwrap()).unwrap();
    assert_eq!(config, json!({ "command": "/opt/inser", "args": [BRIDGE_ARG, "./tmp/inser-control/0123456789abcdef.sock"] }));
}

/// Revue RU89-R02 : en développement, `TMPDIR=./tmp` et pas de `XDG_RUNTIME_DIR` absolu, dans
/// un dossier **profond** (le chemin absolu de la voie dépasserait la limite d'une socket). La
/// voie s'ouvre comme sur `main`, au chemin relatif. La commande affichée (forme shell, sans
/// `cd`) lancée telle quelle depuis le dossier de lancement annoncé ([`launch_dir`]) mène une
/// session MCP, et échoue proprement (code 2, sortie standard vide) depuis un autre ; de même
/// pour la forme JSON. Ce binaire est
/// relancé dans ce dossier, avec cet environnement, pour n'y jouer que [`enfant_voie_relative`] :
/// le dossier courant du processus de test reste celui des autres tests.
#[tokio::test]
async fn voie_ouverte_sous_un_dossier_temporaire_relatif() {
    let dir = tempfile::tempdir().unwrap();
    let deep = dir.path().join("un dossier de développement").join("l'arbre profond").join("inser-native-lots").join("trees").join("U89");
    std::fs::create_dir_all(&deep).unwrap();
    let mut cmd = Command::new(this_program());
    cmd.args(["--exact", "control_mcp::tests::bridge::enfant_voie_relative", "--ignored", "--test-threads=1"])
        .current_dir(&deep)
        .env("INSER_TEST_VOIE_RELATIVE", "1")
        .env("TMPDIR", "./tmp")
        .env_remove("XDG_RUNTIME_DIR")
        .kill_on_drop(true);
    let out = tokio::time::timeout(crate::test_wait::PATIENCE, cmd.output()).await.expect("enfant terminé").unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("test result: ok. 1 passed"), "le test enfant a bien tourné : {stdout}");
}

/// Joué seulement par [`voie_ouverte_sous_un_dossier_temporaire_relatif`], dans son dossier.
#[tokio::test]
#[ignore = "lancé par voie_ouverte_sous_un_dossier_temporaire_relatif, dans son propre dossier courant"]
async fn enfant_voie_relative() {
    assert!(std::env::var_os("INSER_TEST_VOIE_RELATIVE").is_some(), "lancé par voie_ouverte_sous_un_dossier_temporaire_relatif");
    let relative = default_endpoint_dir();
    assert_eq!(relative, Path::new("./tmp/inser-control"), "le cas du développement");
    let cwd = std::env::current_dir().unwrap();
    let lab = lab_with(tempfile::tempdir_in(&cwd).unwrap());
    let client = read_all(&lab.server, "Assistant X", &[ALPHA]);
    let path = lab.server.listen_unix(&client, &relative).unwrap();
    // Comme sur `main` : le chemin tel qu'ouvert, relatif, alors que l'absolu serait trop long.
    assert_eq!(path.parent(), Some(relative.as_path()), "{}", path.display());
    assert!(path.as_os_str().len() <= SOCKET_PATH_MAX);
    assert!(cwd.join(&path).as_os_str().len() > SOCKET_PATH_MAX, "dossier assez profond : {}", cwd.display());
    let program = this_program();

    // La forme shell, sans `cd` ni `exec`, lancée telle quelle depuis le dossier annoncé sous la
    // commande (le dossier de lancement d'Inser) : une session MCP complète.
    assert_eq!(launch_dir().as_deref(), Some(cwd.as_path()), "le dossier annoncé est celui de lancement");
    let command = bridge_command_line(&program, &path).unwrap();
    // Le programme d'abord, la voie ensuite, rien d'autre : le chemin du programme, lui, peut
    // contenir n'importe quel mot.
    let absolute = bridge_command_line(&program, Path::new("/v")).unwrap();
    assert_eq!(command, format!("{}{}", absolute.strip_suffix("/v").unwrap(), path.display()));
    let mut b = lab.spawn_shell_in(&cwd, &command);
    b.initialize().await;
    let tools = b.call(1, "tools/list", json!({})).await;
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 3, "{tools}");
    assert_eq!(b.project_names(2).await, ["alpha"]);
    let listed = b.tool(3, "list_sessions", json!({})).await;
    let seen: BTreeSet<String> = ok(&listed)["sessions"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect();
    assert!(!seen.is_empty(), "{listed}");
    assert_eq!(seen, sessions_seen_directly(&lab.server, &client), "les sessions que voit ce client, et elles seules");
    let end = b.end(true).await;
    assert_eq!(end.code, Some(EXIT_DONE), "{}", end.stderr);
    assert_eq!(end.rest, "");

    // La même commande lancée d'ailleurs (`lab.profile`) : code 2, rien sur la sortie standard.
    let end = lab.spawn_shell(&command).end(true).await;
    assert_eq!(end.code, Some(EXIT_UNAVAILABLE), "{}", end.stderr);
    assert_eq!(end.rest, "", "rien sur la sortie standard");
    assert!(end.stderr.starts_with("inser: ") && end.stderr.contains("relative"), "{}", end.stderr);
    assert!(!end.stderr.contains("inser-control"), "aucun chemin sur la sortie d'erreur : {}", end.stderr);

    // Le pont avec le chemin relatif (forme JSON) : depuis le dossier d'Inser, il se connecte.
    let config = bridge_config_json(&program, &path).unwrap();
    let mut b = lab.spawn_json_in(&cwd, &config);
    b.initialize().await;
    assert_eq!(b.project_names(1).await, ["alpha"]);
    let end = b.end(true).await;
    assert_eq!(end.code, Some(EXIT_DONE), "{}", end.stderr);

    // Depuis un autre dossier : échec propre, rien sur la sortie standard, aucun chemin dit.
    let end = lab.spawn_json(&config).end(true).await;
    assert_eq!(end.code, Some(EXIT_UNAVAILABLE), "{}", end.stderr);
    assert_eq!(end.rest, "", "rien sur la sortie standard");
    assert!(end.stderr.starts_with("inser: ") && end.stderr.contains("relative"), "{}", end.stderr);
    assert!(!end.stderr.contains("inser-control"), "aucun chemin sur la sortie d'erreur : {}", end.stderr);
    lab.assert_profile_untouched();

    // Client retiré, depuis le bon dossier : le message dit aussi que la voie peut être fermée.
    lab.server.revoke(&client);
    let end = lab.spawn_shell_in(&cwd, &command).end(true).await;
    assert_eq!(end.code, Some(EXIT_UNAVAILABLE), "{}", end.stderr);
    assert!(end.stderr.contains("this channel is closed"), "{}", end.stderr);
    lab.server.shutdown();
}

/// Les mêmes scénarios sur le vrai exécutable d'inser (`INSER_CONTROL_BRIDGE_EXE`, chemin absolu
/// d'un `inser` construit) : prouve l'aiguillage de `main.rs` avant GPUI, la migration et le
/// profil. Lancé à la main : `INSER_CONTROL_BRIDGE_EXE=… cargo test -p inser-core --lib
/// pont_binaire_inser_reel -- --ignored`.
#[tokio::test]
#[ignore = "demande le chemin d'un exécutable inser construit (INSER_CONTROL_BRIDGE_EXE)"]
async fn pont_binaire_inser_reel() {
    let program = PathBuf::from(std::env::var_os("INSER_CONTROL_BRIDGE_EXE").expect("INSER_CONTROL_BRIDGE_EXE : chemin de l'exécutable inser"));
    assert!(program.is_absolute() && program.is_file(), "{}", program.display());
    session_complete(&program).await;
    retrait_entree_ouverte(&program).await;
    refus_au_depart(&program).await;
    expiration_entree_ouverte(&program).await;
    deux_ponts_meme_voie(&program).await;
    projets_disjoints_retrait_pendant_pagination(&program).await;
    reponses_en_vol_a_la_fermeture(&program).await;
}
