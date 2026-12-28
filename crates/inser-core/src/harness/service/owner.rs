//! Le processus propriétaire : il tient `owner.lock`, lance le Kernel en stdio et le sert à ses
//! clients par un socket Unix privé. Chaque client a ses identifiants de requête, sa file de
//! sortie et ses réponses ; un seul est écrivain. Les événements du Kernel sont numérotés et
//! gardés en nombre et en taille bornés pour rattraper un client qui revient.
use super::*;
use crate::harness::{lock, package, Daemon, KERNEL_DATA};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex, Weak};

mod rules;
mod seat;
use seat::{Seat, Witness};

type Line = Arc<Vec<u8>>;

/// La dernière ligne ferme le flux, même si d'autres producteurs ont encore un émetteur.
struct Outgoing {
    line: Line,
    terminal: bool,
}

impl From<Line> for Outgoing {
    fn from(line: Line) -> Self {
        Self { line, terminal: false }
    }
}

/// Une écriture réussie peut rester dans le tampon d'un lecteur déjà parti.
/// Cette référence éphémère ne confirme que le dépilage d'une réponse.
struct Awaiting {
    admitted: u64,
    key: String,
    since: std::time::Instant,
}

impl Awaiting {
    fn expired(&self, limits: Limits) -> bool {
        self.since.elapsed() >= limits.call.saturating_add(limits.hello)
    }
}

fn encode(value: &Value) -> Line {
    let mut line = serde_json::to_vec(value).unwrap_or_default();
    line.push(b'\n');
    Arc::new(line)
}

/// Une réponse trop longue détacherait le client et interromprait les autres appels.
/// Le lot est rendu entier ou refusé sous le même identifiant avant sa mise en file.
fn read_reply(method: Option<&str>, answer: &Value, max: usize) -> Line {
    if method != Some("harness_turn_attachments") {
        return encode(answer);
    }
    let refused = || encode(&json!({
        "id": answer["id"],
        "error": {
            "code": TURN_ATTACHMENTS_TOO_LARGE,
            "message": tr(
                "The attachments are too large for the background service. Switch to bound mode to retrieve them.",
                "Pièces trop volumineuses pour le service en arrière-plan. Passe au mode lié pour les récupérer.",
            ),
        },
    }));
    // Éviter de recopier les données si le base64 seul remplit déjà toute la ligne.
    let mut remaining = max;
    if let Some(files) = answer["result"].as_array() {
        for file in files {
            remaining = remaining.saturating_sub(file["base64"].as_str().map_or(0, str::len));
            if remaining == 0 {
                return refused();
            }
        }
    }
    // Les noms échappés, tailles et identifiants comptent aussi, sauf le saut de ligne.
    let line = encode(answer);
    if line.len() > max.saturating_add(1) { refused() } else { line }
}

/// Une ligne d'au plus `max` octets ; `None` en fin de flux. Au-delà : erreur, la connexion se ferme.
pub(super) fn read_line(reader: &mut impl BufRead, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = reader.take(max as u64 + 1).read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long or truncated"));
    }
    line.pop();
    Ok(Some(line))
}

/// Le pair connecté est-il cet utilisateur ?
pub(super) fn peer_is_self(stream: &UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY : descripteur valide tant que `stream` vit ; deux entiers de sortie.
    let ok = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0;
    // SAFETY : lecture de l'identité du processus.
    ok && uid == unsafe { libc::geteuid() }
}

fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn second_owner() -> String {
    tr(
        "Another background service already holds this profile. Nothing was started.",
        "Un autre service en arrière-plan tient déjà ce profil. Rien n'a démarré.",
    )
    .into()
}

fn uncertain_message() -> String {
    tr(
        "No answer from the harness. The command was not resent and its effect is unknown. Check the thread before trying again.",
        "Pas de réponse du harness. La commande n'a pas été renvoyée et son effet est inconnu. Vérifie le fil avant de réessayer.",
    )
    .into()
}

struct Slot {
    out: SyncSender<Outgoing>,
    stream: UnixStream,
    seat: Seat,
    calls: Arc<AtomicUsize>,
    awaiting: Vec<Awaiting>,
}

impl Slot {
    fn end(&self, line: &Line) {
        if self.out.try_send(Outgoing { line: Line::clone(line), terminal: true }).is_err() {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

struct State {
    record: Record,
    /// Une restauration non confirmée interdit toute nouvelle écriture, même à la fermeture.
    frozen: Option<String>,
    /// Règlements non persistés. Les appels restent en vol sur disque pour la reprise,
    /// mais seuls ceux sans réponse empêchent encore l'arrêt.
    settled: HashMap<u64, Option<Cause>>,
    next_client: u64,
    clients: HashMap<u64, Slot>,
    detached: VecDeque<Witness>,
    writer: Option<u64>,
    journal: VecDeque<(u64, Line)>,
    journal_bytes: usize,
    cursor: u64,
    next_call: u64,
    /// Commandes des règles programmées sans réponse, consignées dans leur propre registre.
    own_calls: usize,
    ended: Option<Ended>,
    /// Un arrêt est examiné : aucune mutation n'est plus admise.
    stopping: bool,
}

impl State {
    fn freeze(&mut self, reason: String) -> String {
        let message = tr_format!(
            "Service state indeterminate. Writes blocked. Check {RECORD_FILE}, {RECOVERY_FILE} and {PENDING_FILE}. {reason}",
            "État du service indéterminé. Écritures bloquées. Vérifie {RECORD_FILE}, {RECOVERY_FILE} et {PENDING_FILE}. {reason}"
        );
        self.frozen = Some(message.clone());
        message
    }

    fn uncertain(&self) -> Vec<Uncertain> {
        let mut warnings = self.record.uncertain.clone();
        for call in &self.record.inflight {
            if let Some(Some(cause)) = self.settled.get(&call.id) {
                warnings.push(Uncertain {
                    generation: self.record.generation, method: call.method.clone(), task_id: call.task_id.clone(), cause: *cause,
                });
            }
        }
        warnings
    }

    fn effects(&self) -> Effects {
        Effects {
            interrupted: self.record.interrupted.is_some(),
            uncertain: self.record.uncertain.len() + self.settled.values().flatten().count(),
            commands_in_progress: self.pending(),
        }
    }

    fn pending(&self) -> usize {
        self.record.inflight.len() - self.settled.len() + self.own_calls
    }
}

struct Host {
    manifest: String,
    dir: PathBuf,
    profile: PathBuf,
    token: String,
    incarnation: [u8; 32],
    limits: Limits,
    daemon: Arc<Daemon>,
    capabilities: Vec<String>,
    runtime: tokio::runtime::Runtime,
    state: Mutex<State>,
    rules: Mutex<rules::Rules>,
    ending: AtomicBool,
}

pub(super) fn run(dir: &Path, launch: &Launch) -> Result<Ended, String> {
    let dir = prepare_dir(dir)?;
    let lock_path = dir.join(LOCK_FILE);
    let held = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&lock_path)
        .map_err(|e| unreadable(&lock_path, &e))?;
    check_private(&lock_path, false)?;
    if !held.metadata().is_ok_and(|info| info.is_file()) {
        return Err(tr("Invalid service lock.", "Verrou du service incorrect.").into());
    }
    match held.try_lock() {
        Ok(()) => {}
        // Le refus n'écrit rien : l'état du propriétaire en place reste le seul.
        Err(fs::TryLockError::WouldBlock) => return Err(second_owner()),
        Err(fs::TryLockError::Error(e)) => return Err(unreadable(&lock_path, &e)),
    }
    // Ce processus est désormais le seul écrivain de `owner.json`. Un état illisible n'est pas
    // remplacé : il pourrait garder des effets incertains.
    check_recovery(&dir)?;
    let previous = read_record(&dir)?;
    let profile = launch.profile.canonicalize().map_err(|e| unreadable(&launch.profile, &e))?;
    let mut record = Record::next(previous.as_ref(), &profile);
    let checked = (|| {
        if read_mode(&dir, &profile)? != Mode::Persistent {
            return Err(tr(
                "Background mode is not chosen for this profile. Nothing was started.",
                "Le mode en arrière-plan n'est pas choisi pour ce profil. Rien n'a démarré.",
            )
            .to_owned());
        }
        match probe(&profile.join(KERNEL_LOCK)) {
            Held::Free => {}
            Held::Taken => {
                return Err(tr(
                    "A Kernel is already running on this profile. Quit it before starting the background service.",
                    "Un Kernel tourne déjà sur ce profil. Quitte-le avant de démarrer le service en arrière-plan.",
                )
                .to_owned())
            }
            Held::Unknown(reason) => return Err(reason),
        }
        socket_path(&dir)
    })();
    let socket = match checked {
        Ok(socket) => socket,
        Err(reason) => return Err(failed(&dir, &mut record, reason)),
    };
    write_record(&dir, &record)?;
    let (daemon, capabilities, status) = match start_kernel(launch, &profile) {
        Ok(started) => started,
        Err(reason) => return Err(failed(&dir, &mut record, reason)),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            daemon.stop(launch.limits.stop_grace);
            return Err(failed(&dir, &mut record, e.to_string()));
        }
    };
    let (token, incarnation) = match new_token().and_then(|token| random_key().map(|incarnation| (token, incarnation))) {
        Ok(token) => token,
        Err(reason) => {
            daemon.stop(launch.limits.stop_grace);
            return Err(failed(&dir, &mut record, reason));
        }
    };
    let host = Arc::new(Host {
        dir: dir.clone(),
        profile,
        token,
        incarnation,
        manifest: launch.manifest.clone(),
        limits: launch.limits,
        daemon: Arc::clone(&daemon),
        capabilities,
        runtime,
        state: Mutex::new(State {
            record,
            frozen: None,
            settled: HashMap::new(),
            next_client: 1,
            clients: HashMap::new(),
            detached: VecDeque::new(),
            writer: None,
            journal: VecDeque::new(),
            journal_bytes: 0,
            cursor: 0,
            next_call: 1,
            own_calls: 0,
            ended: None,
            stopping: false,
        }),
        rules: Mutex::default(),
        ending: AtomicBool::new(false),
    });
    let listener = match host.open(&socket) {
        Ok(listener) => listener,
        Err(reason) => {
            daemon.stop(launch.limits.stop_grace);
            let mut record = lock(&host.state).record.clone();
            return Err(failed(&dir, &mut record, reason));
        }
    };
    host.open_rules(&status);
    let programmed = {
        let host = Arc::clone(&host);
        std::thread::spawn(move || host.run_rules())
    };
    while !host.ending.load(Ordering::SeqCst) {
        host.expire_replies();
        match listener.accept() {
            Ok((stream, _)) => {
                let host = Arc::clone(&host);
                std::thread::spawn(move || host.serve(stream));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    drop(listener);
    let _ = fs::remove_file(&socket);
    let _ = fs::remove_file(dir.join(TOKEN_FILE));
    daemon.stop(launch.limits.stop_grace);
    // Le registre des règles est rendu avant `owner.lock` : la génération suivante l'ouvre aussitôt.
    let _ = programmed.join();
    lock(&host.rules).close();
    let ended = host.finish();
    drop(held);
    ended
}

/// Consigne un démarrage refusé, sans perdre l'interruption ni les effets incertains hérités.
fn failed(dir: &Path, record: &mut Record, reason: String) -> String {
    record.state = RecordState::Failed;
    record.reason = Some(reason.clone());
    match write_record(dir, record) {
        Ok(()) => reason,
        Err(error) => format!("{reason} {}", String::from(error)),
    }
}

fn new_token() -> Result<String, String> {
    Ok(data_encoding::HEXLOWER.encode(&random_key()?))
}

/// Le Kernel sur `profile`, en stdio : RPC 4, disponible, sur ce dossier de données, et ses
/// méthodes lues. Sinon il est arrêté et la raison rendue.
fn start_kernel(launch: &Launch, profile: &Path) -> Result<(Arc<Daemon>, Vec<String>, Value), String> {
    let mut command = std::process::Command::new(&launch.program);
    command.args(&launch.args).env(KERNEL_DATA, profile);
    let daemon = Daemon::start(&mut command, &launch.log, None)?;
    let checked = (|| {
        let status = daemon
            .answers(None, package::ORCHARNESS_RPC, launch.limits.probe)?
            .ok_or_else(|| tr("Missing or invalid daemon RPC protocol", "protocole RPC du daemon absent ou illisible").to_owned())?;
        let version = status.get("version").and_then(Value::as_str).unwrap_or_default();
        if version.split_whitespace().next() == Some(crate::harness::BASH_DAEMON) {
            return Err(tr("Bash cannot run as a background service.", "Bash ne peut pas tourner comme service en arrière-plan.").to_owned());
        }
        if status.get("available").and_then(Value::as_bool) != Some(true) {
            return Err(tr("The Kernel says it is unavailable.", "Le Kernel se dit indisponible.").to_owned());
        }
        let data = status.get("dataDir").and_then(Value::as_str).and_then(|d| Path::new(d).canonicalize().ok());
        if data.as_deref() != Some(profile) {
            return Err(tr(
                "The Kernel did not open the chosen profile. It was stopped.",
                "Le Kernel n'a pas ouvert le profil choisi : il a été arrêté.",
            )
            .to_owned());
        }
        let listed = daemon.call_within("server_methods", Value::Null, launch.limits.probe)??;
        let names = listed
            .as_array()
            .ok_or(tr("Unreadable response to server_methods", "réponse illisible à server_methods"))?
            .iter()
            .filter_map(|m| m.get("name").and_then(Value::as_str))
            .filter(|name| relayed(name))
            .map(str::to_owned)
            .collect();
        Ok((names, status))
    })();
    match checked {
        Ok((names, status)) => Ok((Arc::new(daemon), names, status)),
        Err(reason) => {
            daemon.stop(launch.limits.stop_grace);
            Err(reason)
        }
    }
}

impl Host {
    /// Abonne le propriétaire au Kernel, lit l'instantané initial, ouvre le socket et écrit le
    /// jeton. Le profil n'est annoncé prêt qu'ensuite.
    fn open(self: &Arc<Self>, socket: &Path) -> Result<UnixListener, String> {
        let host = Arc::downgrade(self);
        self.daemon.subscribe(Box::new(move |event| {
            if let Some(host) = host.upgrade() {
                host.on_event(event);
            }
        }));
        let snapshot = self.daemon.call_within("subscribe", Value::Null, self.limits.probe)??;
        self.watch_cards(&snapshot);
        // Seul le détenteur du verrou arrive ici : un socket resté d'une génération morte est retiré.
        if fs::symlink_metadata(socket).is_ok() {
            fs::remove_file(socket).map_err(|e| unreadable(socket, &e))?;
        }
        let listener = UnixListener::bind(socket).map_err(|e| unreadable(socket, &e))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        write_private(&self.dir, TOKEN_FILE, self.token.as_bytes())?;
        let mut state = lock(&self.state);
        let mut running = state.record.clone();
        running.state = RecordState::Running;
        write_record(&self.dir, &running)?;
        state.record = running;
        Ok(listener)
    }

    fn watch_cards(&self, snapshot: &Value) {
        if let Some(cards) = snapshot.get("cards").and_then(Value::as_array) {
            for card in cards {
                self.daemon.watch_write(card, self.runtime.handle());
            }
        }
    }

    fn on_event(&self, event: Value) {
        if event.get("type").and_then(Value::as_str) == Some("harnessLost") {
            let mut state = lock(&self.state);
            self.ending.store(true, Ordering::SeqCst);
            // Un arrêt demandé ferme lui-même l'entrée du Kernel : ce n'est pas une perte.
            if state.ended.is_some() {
                return;
            }
            state.ended = Some(Ended::Lost);
            let line = encode(&json!({ "service": "lost" }));
            for slot in state.clients.values() {
                slot.end(&line);
            }
            return;
        }
        self.daemon.observe_write(&event, self.runtime.handle());
        let mut state = lock(&self.state);
        state.cursor += 1;
        let seq = state.cursor;
        let line = encode(&json!({ "seq": seq, "event": event }));
        state.journal_bytes += line.len();
        state.journal.push_back((seq, Line::clone(&line)));
        while state.journal.len() > self.limits.backlog_events || state.journal_bytes > self.limits.backlog_bytes {
            match state.journal.pop_front() {
                Some((_, old)) => state.journal_bytes -= old.len(),
                None => break,
            }
        }
        let lagging: Vec<u64> = state
            .clients
            .iter_mut()
            .filter_map(|(id, slot)| (!slot.seat.publish(seq, &line, &slot.out)).then_some(*id))
            .collect();
        for id in lagging {
            self.drop_client(&mut state, id);
        }
    }

    /// Détache un client : sa file se ferme, son socket aussi ; il devra se resynchroniser.
    fn drop_client(&self, state: &mut State, id: u64) {
        self.abandon_replies(state, id);
        if let Some(slot) = state.clients.remove(&id) {
            state.detached.retain(|w| w.client != slot.seat.client);
            let _ = slot.stream.shutdown(std::net::Shutdown::Both);
        }
        if state.writer == Some(id) {
            state.writer = None;
        }
    }

    fn check_writer(&self, state: &State, client: u64, permit: Option<&str>) -> Result<(), String> {
        if state.stopping || self.ending.load(Ordering::SeqCst) {
            return Err(tr("The service is stopping. Nothing was sent.", "Le service s'arrête. Rien n'a été envoyé.").into());
        }
        if !state.clients.contains_key(&client) || state.writer != Some(client) {
            return Err(tr(
                "This connection can no longer write. Nothing was sent.",
                "Cette connexion ne peut plus écrire. Rien n'a été envoyé.",
            ).into());
        }
        if !state.clients[&client].seat.allows(permit) {
            return Err(reread());
        }
        Ok(())
    }

    fn guard_backup(&self) -> io::Result<()> {
        #[cfg(test)]
        super::tests::fault(RECORD_FILE, "link")?;
        fs::hard_link(self.dir.join(RECOVERY_FILE), self.dir.join(PENDING_FILE))
    }

    fn remove_backup(&self, guarded: bool) -> Result<(), String> {
        let remove = || -> io::Result<()> {
            #[cfg(test)]
            super::tests::fault(RECORD_FILE, "cleanup")?;
            match fs::remove_file(self.dir.join(RECOVERY_FILE)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                result => result?,
            }
            #[cfg(test)]
            super::tests::fault(RECORD_FILE, "cleanup-sync")?;
            File::open(&self.dir)?.sync_all()?;
            if guarded {
                // L'accusé ou sa restauration est durable. Si ce dernier lien réapparaît
                // après une coupure, check_recovery impose une vérification prudente.
                #[cfg(test)]
                super::tests::fault(RECORD_FILE, "unlink")?;
                fs::remove_file(self.dir.join(PENDING_FILE))?;
            }
            Ok(())
        };
        remove().map_err(|e| tr_format!(
            "Could not clear the recovery files ({RECOVERY_FILE}, {PENDING_FILE}): {e}",
            "Impossible de retirer les fichiers de reprise ({RECOVERY_FILE}, {PENDING_FILE}) : {e}"
        ))
    }

    /// Ne publier la copie qu'après synchronisation. Avant d'effacer des avertissements,
    /// conserver une copie privée au cas où le disque refuserait aussi la restauration.
    fn persist(&self, state: &mut State, next: Record) -> Result<(), String> {
        if let Some(reason) = &state.frozen {
            return Err(reason.clone());
        }
        let clearing = (state.record.interrupted.is_some() && next.interrupted.is_none())
            || (!state.record.uncertain.is_empty() && next.uncertain.is_empty());
        let backup = || -> Result<(), String> {
            let bytes = serde_json::to_vec_pretty(&state.record).map_err(|e| e.to_string())?;
            write_private(&self.dir, RECOVERY_FILE, &bytes).map_err(String::from)
        };
        if clearing {
            check_recovery(&self.dir)?;
        }
        let mut guarded = false;
        let mut save = || {
            if clearing {
                backup().map_err(WriteFailure::BeforeRename)?;
                // La synchronisation du dossier par write_record rend aussi ce lien durable
                // avant de retirer owner.recovery. Une panne après suppression ne peut donc
                // pas effacer le dernier exemplaire des avertissements.
                self.guard_backup().map_err(|e| WriteFailure::BeforeRename(tr_format!(
                    "Could not preserve {RECOVERY_FILE}: {e}", "Impossible de conserver {RECOVERY_FILE} : {e}"
                )))?;
                guarded = true;
            }
            write_record(&self.dir, &next)?;
            if clearing {
                self.remove_backup(guarded).map_err(WriteFailure::AfterRename)?;
            }
            Ok(())
        };
        let reason = match save() {
            Ok(()) => {
                state.record = next;
                return Ok(());
            }
            Err(WriteFailure::BeforeRename(reason)) => reason,
            Err(WriteFailure::AfterRename(reason)) => {
                if let Err(error) = write_record(&self.dir, &state.record) {
                    let mut details = String::from(error);
                    if matches!(self.dir.join(RECOVERY_FILE).try_exists(), Ok(false)) {
                        if let Err(e) = backup() {
                            details = format!("{details} {e}");
                        }
                    }
                    return Err(state.freeze(tr_format!(
                        "{reason} Restoration failed: {details}", "{reason} Restauration impossible : {details}"
                    )));
                }
                reason
            }
        };
        if clearing {
            if let Err(e) = self.remove_backup(guarded) {
                return Err(state.freeze(format!("{reason} {e}")));
            }
        }
        Err(reason)
    }

    fn finish(&self) -> Result<Ended, String> {
        let mut state = lock(&self.state);
        let ended = *state.ended.get_or_insert(Ended::Lost);
        let mut next = state.record.clone();
        let generation = next.generation;
        for call in std::mem::take(&mut next.inflight) {
            next.remember(Uncertain { generation, method: call.method, task_id: call.task_id, cause: Cause::HostLost });
        }
        next.state = if ended == Ended::Stopped { RecordState::Stopped } else { RecordState::Lost };
        let saved = self.persist(&mut state, next);
        if let Err(reason) = &saved {
            // Les fils de réponse peuvent survivre à la libération de owner.lock.
            state.frozen = Some(reason.clone());
        }
        let line = encode(&json!({ "service": if ended == Ended::Stopped { "stopped" } else { "lost" } }));
        for (_, slot) in state.clients.drain() {
            slot.end(&line);
            let _ = slot.stream.shutdown(std::net::Shutdown::Read);
        }
        saved.map(|()| ended)
    }

    /// Un client, de sa présentation à son départ.
    fn serve(self: Arc<Self>, stream: UnixStream) {
        // Sous macOS, un socket accepté hérite du mode non bloquant de l'écouteur.
        if !peer_is_self(&stream) || stream.set_nonblocking(false).is_err() {
            return;
        }
        let _ = stream.set_read_timeout(Some(self.limits.hello));
        let _ = stream.set_write_timeout(Some(self.limits.hello));
        let Ok(read_half) = stream.try_clone() else { return };
        let mut reader = BufReader::new(read_half);
        let hello = match read_line(&mut reader, self.limits.request_bytes) {
            Ok(Some(line)) => serde_json::from_slice::<Value>(&line).ok(),
            _ => None,
        };
        let Some(hello) = hello.as_ref().and_then(|h| h.get("hello")) else { return };
        let Some((id, out)) = self.admit_client(hello, &stream) else { return };
        let _ = stream.set_read_timeout(None);
        loop {
            let line = match read_line(&mut reader, self.limits.request_bytes) {
                Ok(Some(line)) => line,
                Ok(None) => {
                    self.leave(id);
                    return;
                }
                Err(_) => {
                    let _ = out.try_send(encode(&json!({ "error": tr("Request too large or unreadable.", "Requête trop grande ou illisible.") })).into());
                    break;
                }
            };
            let Ok(request) = serde_json::from_slice::<Value>(&line) else { break };
            let Some(call) = request.get("id").and_then(Value::as_u64) else { break };
            match request.get("service").and_then(Value::as_str) {
                Some("received") => {
                    if let Some(key) = request["delivery"].as_str() {
                        self.received(id, key);
                    }
                    continue;
                }
                Some("detach") => {
                    self.leave(id);
                    let _ = out.try_send(encode(&json!({ "id": call, "result": "detached" })).into());
                    return;
                }
                Some("events") => {
                    self.replay(id, call, &request, &out);
                    continue;
                }
                Some(action @ ("applied" | "advance" | "revoke" | "promote")) => {
                    self.transition(id, call, action, &request, &out);
                    continue;
                }
                _ => {}
            }
            self.dispatch(id, call, request, &out);
        }
        let mut state = lock(&self.state);
        self.drop_client(&mut state, id);
    }

    /// Vérifie la présentation, inscrit le client et lui envoie l'accueil. Un seul écrivain.
    fn admit_client(self: &Arc<Self>, hello: &Value, stream: &UnixStream) -> Option<(u64, SyncSender<Outgoing>)> {
        let refuse = |reason: &str, message: String| {
            let line = encode(&json!({ "refused": { "reason": reason, "message": message, "serviceVersion": SERVICE_VERSION } }));
            let _ = (&*stream).write_all(&line);
            None
        };
        if hello.get("serviceVersion").and_then(Value::as_u64) != Some(u64::from(SERVICE_VERSION)) {
            return refuse("version", incompatible_version());
        }
        let token = hello.get("token").and_then(Value::as_str).unwrap_or_default();
        if !same_secret(token, &self.token) {
            return refuse("token", tr("This client is not allowed to attach.", "Ce client n'est pas autorisé à se rattacher.").into());
        }
        let profile = hello.get("profile").and_then(Value::as_str).map(Path::new);
        if !profile.is_some_and(|p| p.canonicalize().is_ok_and(|p| p == self.profile)) {
            return refuse("profile", tr("This service holds another profile.", "Ce service tient un autre profil.").into());
        }
        let Ok(client) = serde_json::from_value::<[u8; 32]>(hello["client"].clone()) else {
            return refuse("client", reread());
        };
        let Ok(role) = serde_json::from_value::<Role>(hello["role"].clone()) else {
            return refuse("role", reread());
        };
        let wants_writer = role == Role::Writer;
        let (out, lines) = sync_channel::<Outgoing>(self.limits.queue);
        let mut state = lock(&self.state);
        if self.ending.load(Ordering::SeqCst) || state.stopping {
            drop(state);
            return refuse("ending", tr("The service is stopping.", "Le service s'arrête.").into());
        }
        if let Some(slot) = state.clients.values_mut().find(|s| s.seat.client == client) {
            slot.revoke_feed();
            state.detached.retain(|w| w.client != client);
            drop(state);
            return refuse("duplicate", reread());
        }
        if state.clients.len() >= self.limits.clients {
            drop(state);
            return refuse("busy", tr("Too many clients are attached.", "Trop de clients sont rattachés.").into());
        }
        let Ok(write_half) = stream.try_clone() else { return None };
        let Ok(handle) = stream.try_clone() else { return None };
        let id = state.next_client;
        state.next_client = id.checked_add(1)?;
        let writer = wants_writer && state.writer.is_none();
        if writer {
            state.writer = Some(id);
        }
        let welcome = Welcome {
            manifest: self.manifest.clone(),
            service_version: SERVICE_VERSION,
            generation: state.record.generation,
            writer,
            cursor: state.cursor,
            capabilities: self.capabilities.clone(),
            remote: false,
            interrupted: state.record.interrupted,
            uncertain: state.effects().uncertain,
        };
        let _ = out.try_send(encode(&json!({ "welcome": welcome })).into());
        let seat = Seat::new(barrier::Scope {
            client, profile: self.profile.clone(), generation: state.record.generation, incarnation: self.incarnation,
            connection: id, role: if writer { Role::Writer } else { Role::Reader },
        });
        state.clients.insert(id, Slot { out: out.clone(), stream: handle, seat, calls: Arc::default(), awaiting: Vec::new() });
        drop(state);
        // Le propriétaire détient l'émetteur dont ce fil attend la fermeture.
        let host = Arc::downgrade(self);
        std::thread::spawn(move || Self::write_lines(host, id, write_half, lines));
        Some((id, out))
    }

    fn write_lines(host: Weak<Self>, id: u64, mut stream: UnixStream, lines: Receiver<Outgoing>) {
        for item in lines {
            if stream.write_all(&item.line).is_err() {
                // Retirer la place tant que le récepteur vit. Sinon la publication
                // suivante confondrait la coupure avec une file saturée.
                if let Some(host) = host.upgrade() {
                    host.leave(id);
                }
            } else if !item.terminal {
                continue;
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
            break;
        }
    }

    fn dispatch(self: &Arc<Self>, client: u64, call: u64, request: Value, out: &SyncSender<Outgoing>) {
        let reply = |value: Value| {
            let _ = out.try_send(encode(&value).into());
        };
        let service = request.get("service").and_then(Value::as_str).map(str::to_owned);
        let method = request.get("method").and_then(Value::as_str).map(str::to_owned);
        let permit = request.get("permit").and_then(Value::as_str).map(str::to_owned);
        let (writer, calls, reading) = {
            let mut state = lock(&self.state);
            let Some(slot) = state.clients.get(&client) else { return };
            let calls = Arc::clone(&slot.calls);
            let awaiting = slot.awaiting.len();
            // Révoquer en ordre de réception, avant tout départ asynchrone,
            // y compris si la limite d'appels va refuser cette souscription.
            let reading = if service.is_none() && method.as_deref() == Some("subscribe") {
                match state.begin(self, client, call, &request) {
                    Ok((sub, _)) => Some((sub, state.cursor)),
                    Err(reason) => return reply(json!({ "id": call, "error": reason })),
                }
            } else {
                None
            };
            if calls.load(Ordering::SeqCst) + awaiting >= self.limits.calls_per_client {
                if reading.is_some() {
                    if let Some(slot) = state.clients.get_mut(&client) {
                        slot.seat.reset();
                    }
                }
                return reply(json!({ "id": call, "error": tr("Too many commands in progress.", "Trop de commandes en cours.") }));
            }
            (state.writer == Some(client), calls, reading)
        };
        #[cfg(test)]
        admission::interleave(self);
        match (service.as_deref(), method.as_deref()) {
            (Some("status" | "stop" | "rules"), _) => {}
            (Some("flags"), _) => {
                // Le profil vient du propriétaire. La décision reste sous le
                // verrou de l'admission jusqu'au remplacement du fichier.
                let state = lock(&self.state);
                let result = self.check_writer(&state, client, permit.as_deref()).and_then(|()| {
                    let name = request["name"].as_str().ok_or_else(reread)?;
                    let on = match request.get("on") {
                        Some(Value::Bool(on)) => Some(*on),
                        Some(Value::Null) => None,
                        _ => return Err(reread()),
                    };
                    let expected = match request.get("expectedFile") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(path)) => Some(path.as_str()),
                        _ => return Err(reread()),
                    };
                    crate::harness::flags_file::set_confirmed(&self.profile, name, on, expected)
                });
                return reply(match result {
                    Ok(written) => json!({ "id": call, "result": written }),
                    Err(reason) => json!({ "id": call, "error": reason }),
                });
            }
            (Some("acknowledge" | "acknowledge_review"), _) if writer => {
                let seen = (service.as_deref() == Some("acknowledge_review")).then_some(&request);
                return reply(match self.acknowledge_seen(client, permit.as_deref(), seen) {
                    Ok(()) => json!({ "id": call, "result": "acknowledged" }),
                    Err(e) => json!({ "id": call, "error": e }),
                });
            }
            (None, Some(method)) if relayed(method) && (writer || !is_mutation(method)) => {}
            (None, Some(method)) if relayed(method) => {
                return reply(json!({ "id": call, "error": tr(
                    "Read-only: another window writes to this profile. Nothing was sent.",
                    "Consultation seule : une autre fenêtre écrit dans ce profil. Rien n'a été envoyé.",
                ) }));
            }
            _ => return reply(json!({ "id": call, "error": tr("Request refused by the background service.", "Requête refusée par le service en arrière-plan.") })),
        }
        calls.fetch_add(1, Ordering::SeqCst);
        let host = Arc::clone(self);
        let out = out.clone();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let decision = request.get("decision").cloned();
        let action = request.get("action").cloned().filter(|a| !a.is_null());
        std::thread::spawn(move || {
            let mut answer = match (service.as_deref(), method.as_deref(), reading) {
                (Some("status"), _, _) => host.status(call),
                (Some("stop"), _, _) => host.stop(call, decision),
                (Some("rules"), _, _) => host.rules_view(client, call, action, permit.as_deref()),
                (_, _, Some((sub, cursor))) => host.snapshot(client, call, sub, cursor, params),
                (_, Some(method), _) => host.relay(client, call, method, params, permit.as_deref()),
                _ => json!({ "id": call, "error": "?" }),
            };
            let admitted = answer.as_object_mut().and_then(|a| a.remove("admitted")).and_then(|a| a.as_u64());
            let uncertain = answer.get("uncertain").and_then(|c| serde_json::from_value(c.clone()).ok());
            if let Some(id) = admitted {
                return host.send_admitted(client, id, uncertain, answer, &out);
            }
            if out.try_send(read_reply(method.as_deref(), &answer, host.limits.reply_bytes).into()).is_err() {
                host.drop_client(&mut lock(&host.state), client);
            }
            calls.fetch_sub(1, Ordering::SeqCst);
        });
    }

    fn send_admitted(&self, client: u64, admitted: u64, uncertain: Option<Cause>, mut answer: Value, out: &SyncSender<Outgoing>) {
        let key = if uncertain.is_none() {
            let Ok(key) = new_token() else {
                let mut state = lock(&self.state);
                self.drop_client(&mut state, client);
                self.settle(&mut state, admitted, None, false);
                return;
            };
            answer["delivery"] = json!(key);
            Some(key)
        } else {
            None
        };
        let line = encode(&answer);
        let mut state = lock(&self.state);
        if state.ended.is_some() {
            return; // finish conserve toute admission encore en vol.
        }
        let Some(slot) = state.clients.get_mut(&client) else {
            return self.settle(&mut state, admitted, uncertain, false);
        };
        // L'attente de confirmation occupe la place de l'appel, sans retenir son fil.
        slot.calls.fetch_sub(1, Ordering::SeqCst);
        if let Some(key) = key {
            slot.awaiting.push(Awaiting { admitted, key, since: std::time::Instant::now() });
        } else {
            self.settle(&mut state, admitted, uncertain, false);
        }
        if out.try_send(line.into()).is_err() {
            self.drop_client(&mut state, client);
        }
    }

    fn received(&self, client: u64, key: &str) {
        let mut state = lock(&self.state);
        if state.ended.is_some() {
            return;
        }
        let Some(slot) = state.clients.get_mut(&client) else { return };
        let Some(index) = slot.awaiting.iter().position(|a| same_secret(key, &a.key)) else { return };
        if slot.awaiting[index].expired(self.limits) {
            return self.drop_client(&mut state, client);
        }
        let reply = slot.awaiting.swap_remove(index);
        self.settle(&mut state, reply.admitted, None, true);
    }

    fn leave(&self, client: u64) {
        #[cfg(test)]
        if self.profile.join("hold-leave").exists() {
            fs::write(self.profile.join("leaving"), []).unwrap();
            assert!(super::tests::wait_until(Duration::from_secs(15), || !self.profile.join("hold-leave").exists()));
        }
        let mut state = lock(&self.state);
        self.abandon_replies(&mut state, client);
        state.leave(client, self.limits.clients);
    }

    fn abandon_replies(&self, state: &mut State, client: u64) {
        if state.ended.is_some() {
            return;
        }
        let Some(slot) = state.clients.get_mut(&client) else { return };
        for reply in std::mem::take(&mut slot.awaiting) {
            self.settle(state, reply.admitted, None, false);
        }
    }

    // Le pair muet ne doit pas empêcher indéfiniment un arrêt confirmé.
    // La boucle d'écoute examine au plus clients × calls_per_client réponses.
    fn expire_replies(&self) {
        let Ok(mut state) = self.state.try_lock() else { return };
        let expired: Vec<_> = state.clients.iter().filter_map(|(&id, slot)| {
            slot.awaiting.iter().any(|a| a.expired(self.limits)).then_some(id)
        }).collect();
        for client in expired {
            self.drop_client(&mut state, client);
        }
    }

    /// Transmet `method` au Kernel. Une mutation est écrite dans `owner.json` avant l'envoi.
    fn relay(&self, client: u64, call: u64, method: &str, params: Value, permit: Option<&str>) -> Value {
        let mutation = is_mutation(method);
        let admitted = if mutation {
            let task_id = params.get("taskId").and_then(Value::as_str).map(str::to_owned);
            match self.admit(client, method, task_id, permit) {
                Ok(admitted) => Some(admitted),
                Err(reason) => return json!({ "id": call, "error": reason }),
            }
        } else {
            None
        };
        let outcome = self.daemon.call_within(method, params, self.limits.call);
        let mut answer = match outcome {
            Ok(Ok(result)) => {
                // Déplacer la valeur fournie par le Kernel sans dupliquer les pièces.
                let mut reply = json!({ "id": call });
                reply["result"] = if method == "server_methods" { filter_methods(result) } else { result };
                reply
            }
            Ok(Err(error)) => json!({ "id": call, "error": error }),
            Err(_) if mutation => {
                let cause = if self.daemon.is_alive() { Cause::NoAnswer } else { Cause::HostLost };
                json!({ "id": call, "error": uncertain_message(), "uncertain": cause })
            }
            Err(error) => json!({ "id": call, "error": error }),
        };
        if let Some(admitted) = admitted {
            answer["admitted"] = admitted.into();
        }
        answer
    }

    #[cfg(test)]
    fn acknowledge(&self, client: u64, permit: Option<&str>) -> Result<(), String> {
        self.acknowledge_seen(client, permit, None)
    }

    fn acknowledge_seen(&self, client: u64, permit: Option<&str>, seen: Option<&Value>) -> Result<(), String> {
        let mut state = lock(&self.state);
        self.check_writer(&state, client, permit)?;
        if seen.is_some_and(|seen| state.pending() != 0 || seen["generation"] != state.record.generation
                || seen["pid"] != state.record.pid || seen["revision"] != state.next_call
                || seen["interrupted"] != json!(state.record.interrupted) || seen["uncertain"] != json!(state.uncertain()))
        {
            return Err(reread());
        }
        let mut next = state.record.clone();
        next.interrupted = None;
        next.uncertain.clear();
        self.persist(&mut state, next)
    }

    fn admit(&self, client: u64, method: &str, task_id: Option<String>, permit: Option<&str>) -> Result<u64, String> {
        let mut state = lock(&self.state);
        self.check_writer(&state, client, permit)?;
        let id = state.next_call;
        let mut next = state.record.clone();
        next.inflight.push(Inflight { id, method: method.to_owned(), task_id });
        if let Err(reason) = self.persist(&mut state, next) {
            return Err(tr_format!("Could not record the command, so nothing was sent: {reason}", "Commande non consignée, rien n'a été envoyé : {reason}"));
        }
        state.next_call += 1;
        Ok(id)
    }

    /// Retire la commande admise ; son effet reste signalé s'il est incertain ou si la réponse
    /// n'a pas pu être remise.
    fn settle(&self, state: &mut State, admitted: u64, uncertain: Option<Cause>, delivered: bool) {
        if state.ended.is_some() || state.settled.contains_key(&admitted) {
            return;
        }
        let Some(position) = state.record.inflight.iter().position(|c| c.id == admitted) else { return };
        let mut next = state.record.clone();
        let call = next.inflight.remove(position);
        let cause = uncertain.or((!delivered).then_some(Cause::ClientLeft));
        if let Some(cause) = cause {
            let generation = state.record.generation;
            next.remember(Uncertain { generation, method: call.method, task_id: call.task_id, cause });
        }
        if let Err(reason) = self.persist(state, next) {
            state.frozen = Some(reason);
            state.settled.insert(admitted, cause);
        }
    }

    fn jobs(&self) -> Option<(Vec<String>, Vec<String>)> {
        let snapshot = self.daemon.call_within("subscribe", Value::Null, self.limits.call).ok()?.ok()?;
        self.watch_cards(&snapshot);
        jobs_of(&snapshot)
    }

    fn status(&self, call: u64) -> Value {
        let jobs = self.jobs();
        let state = lock(&self.state);
        let status = HostStatus {
            revision: state.next_call,
            service_version: SERVICE_VERSION,
            generation: state.record.generation,
            pid: state.record.pid,
            clients: state.clients.len(),
            writer_attached: state.writer.is_some(),
            cursor: state.cursor,
            active: jobs.as_ref().map(|(active, _)| active.clone()),
            blocking: jobs.map(|(_, blocking)| blocking),
            commands_in_progress: state.pending(),
            interrupted: state.record.interrupted,
            uncertain: state.uncertain(),
        };
        json!({ "id": call, "result": status })
    }

    /// L'arrêt explicite : aucune commande en cours, travaux lisibles, et décision portant
    /// exactement sur les travaux et décisions présents. Sinon refus, rien n'est arrêté.
    fn stop(&self, call: u64, decision: Option<Value>) -> Value {
        let Some(decision) = decision.and_then(|d| serde_json::from_value::<StopDecision>(d).ok()) else {
            return json!({ "id": call, "error": tr("Review the current work before stopping.", "Relis les travaux en cours avant d’arrêter.") });
        };
        {
            let mut state = lock(&self.state);
            if state.stopping || self.ending.load(Ordering::SeqCst) {
                return json!({ "id": call, "error": tr("The service is already stopping.", "Le service s'arrête déjà.") });
            }
            if state.pending() != 0 {
                return json!({ "id": call, "error": tr(
                    "A command is still waiting for the harness. Try again when it has answered.",
                    "Une commande attend encore le harness. Réessaie quand elle aura répondu.",
                ) });
            }
            state.stopping = true;
        }
        let refuse = |error: Value| {
            lock(&self.state).stopping = false;
            error
        };
        let Some((active, blocking)) = self.jobs() else {
            return refuse(json!({ "id": call, "error": tr(
                "The harness could not list its work, so nothing was stopped. Try again.",
                "Le harness n'a pas pu lister ses travaux : rien n'a été arrêté. Réessaie.",
            ) }));
        };
        let sorted = |mut ids: Vec<String>| {
            ids.sort();
            ids.dedup();
            ids
        };
        let mut state = lock(&self.state);
        let current = !self.ending.load(Ordering::SeqCst)
            && decision.generation == state.record.generation && decision.revision == state.next_call;
        if !current || sorted(decision.active) != active || sorted(decision.blocking) != blocking {
            state.stopping = false;
            return json!({
                "id": call,
                "error": tr(
                    "Active work changed or was not confirmed. Nothing was stopped.",
                    "Les travaux actifs ont changé ou n'ont pas été confirmés. Rien n'a été arrêté.",
                ),
                "active": active,
                "blocking": blocking,
            });
        }
        if state.frozen.is_none() {
            let mut next = state.record.clone();
            next.state = RecordState::Stopping;
            if let Err(reason) = self.persist(&mut state, next) {
                // Si le remplacement est indéterminé, les Réglages peuvent déjà voir
                // Stopping. Honorer la décision validée, sans réécrire à la fermeture.
                if state.frozen.is_none() {
                    state.stopping = false;
                    return json!({ "id": call, "error": reason });
                }
            }
        }
        state.ended = Some(Ended::Stopped);
        self.ending.store(true, Ordering::SeqCst);
        json!({ "id": call, "result": { "stopping": true } })
    }
}

/// La liste de `server_methods` sans ce que le service ne transmet pas (serveur, mobile).
fn filter_methods(listed: Value) -> Value {
    match listed {
        Value::Array(methods) => Value::Array(
            methods
                .into_iter()
                .filter(|m| m.get("name").and_then(Value::as_str).is_some_and(relayed))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod admission {
    use super::*;
    use super::super::tests::{fail_at, lab, launch, limits, persistent};

    #[test]
    fn turn_attachments_48_mib_keep_the_next_reply_readable() {
        let method = Some("harness_turn_attachments");
        let max = Limits::default().reply_bytes;
        // 48 Mio deviennent 64 Mio en base64, avant même le nom et l’enveloppe.
        let mut large = json!({"id": 41, "result": [{"name": "large.bin", "size": 48 * 1024 * 1024}]});
        large["result"][0]["base64"] = Value::String("A".repeat(64 * 1024 * 1024));
        let first = read_reply(method, &large, max);
        drop(large);
        let small = json!({"id": 42, "result": [{"name": "note.txt", "size": 2, "base64": "aGk="}]});
        let second = read_reply(method, &small, max);
        let mut reader = first.as_slice().chain(second.as_slice());
        let mut next = || serde_json::from_slice::<Value>(&read_line(&mut reader, max).unwrap().unwrap()).unwrap();
        let refused = next();
        assert_eq!(refused["id"], 41);
        assert_eq!(refused["error"]["code"], TURN_ATTACHMENTS_TOO_LARGE);
        assert!(refused.get("result").is_none());
        assert_eq!(next(), small);
    }

    #[test]
    fn turn_attachments_include_the_json_envelope_in_the_limit() {
        let method = Some("harness_turn_attachments");
        let reply = json!({"id": u64::MAX, "result": [{"name": "é".repeat(110), "size": 0, "base64": ""}]});
        let line = encode(&reply);
        let max = line.len() - 1; // La fin de ligne ne compte pas.
        assert_eq!(read_reply(method, &reply, max), line);
        let shorter = read_reply(method, &reply, max - 1);
        let refused = read_line(&mut shorter.as_slice(), max - 1).unwrap().unwrap();
        let refused: Value = serde_json::from_slice(&refused).unwrap();
        assert_eq!(refused["id"], u64::MAX);
        assert_eq!(refused["error"]["code"], TURN_ATTACHMENTS_TOO_LARGE);
        assert_eq!(read_reply(Some("harness_turn_history"), &reply, max - 1), line);
    }

    type Change = fn(&Arc<Host>);

    thread_local! {
        static BETWEEN: std::cell::Cell<Option<Change>> = const { std::cell::Cell::new(None) };
    }

    pub(super) fn interleave(host: &Arc<Host>) {
        if let Some(change) = BETWEEN.take() {
            change(host);
        }
    }

    fn apply_projection(host: &Host, client: u64) -> Value {
        let (sub, _) = lock(&host.state).begin(host, client, 1, &Value::Null).unwrap();
        let reply = host.snapshot(client, 1, sub, 0, Value::Null);
        let request = json!({ "receipt": reply["receipt"], "cursor": 0 });
        lock(&host.state).change(client, "applied", &request).unwrap()
    }

    fn applied(host: &Host, client: u64) -> String {
        apply_projection(host, client)["permit"].as_str().unwrap().to_owned()
    }

    fn with_writer(check: impl FnOnce(&Arc<Host>, Option<&str>)) {
        let lab = lab();
        persistent(&lab);
        let (daemon, capabilities, _) = start_kernel(&launch(&lab, limits()), &lab.profile).unwrap();
        let mut record = Record::next(None, &lab.profile);
        record.state = RecordState::Running;
        record.generation = 2;
        record.interrupted = Some(1);
        record.remember(Uncertain { generation: 1, method: "harness_send".into(), task_id: Some("t".into()), cause: Cause::HostInterrupted });
        write_record(&lab.dir, &record).unwrap();
        let (stream, _peer) = UnixStream::pair().unwrap();
        let (out, incoming) = sync_channel(1);
        let seat = Seat::new(barrier::Scope {
            client: [1; 32], profile: lab.profile.clone(), generation: 2, incarnation: [2; 32], connection: 1, role: Role::Writer,
        });
        let slot = Slot { out, stream, seat, calls: Arc::default(), awaiting: Vec::new() };
        let host = Arc::new(Host {
            manifest: "test".into(), token: String::new(), incarnation: [2; 32], limits: limits(),
            dir: lab.dir.clone(), profile: lab.profile.clone(), daemon, capabilities,
            runtime: tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap(),
            state: Mutex::new(State {
                record, detached: VecDeque::new(), frozen: None, settled: HashMap::new(), next_client: 2, clients: HashMap::from([(1, slot)]), writer: Some(1),
                journal: VecDeque::new(), journal_bytes: 0, cursor: 0, next_call: 1, own_calls: 0, ended: None, stopping: false,
            }),
            rules: Mutex::default(),
            ending: AtomicBool::new(false),
        });
        let permit = applied(&host, 1);
        incoming.try_recv().unwrap();
        check(&host, Some(&permit));
        host.daemon.stop(host.limits.stop_grace);
    }

    // Le pair reste ouvert et peut même lire les octets après la perte.
    // Seule la confirmation du destinataire permet de lever l'incertitude.
    fn crossed_reply(loss_first: bool) {
        with_writer(|host, _| {
            host.drop_client(&mut lock(&host.state), 1);
            let (stream, peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let hello = json!({ "serviceVersion": SERVICE_VERSION, "profile": host.profile, "role": "writer", "client": random_key().unwrap() });
            let (id, out) = host.admit_client(&hello, &stream).unwrap();
            let mut reader = BufReader::new(peer);
            let mut read = || -> Option<Value> {
                read_line(&mut reader, 1 << 20).unwrap().map(|line| serde_json::from_slice(&line).unwrap())
            };
            assert_eq!(read().unwrap()["welcome"]["writer"], true);
            let permit = applied(host, id);
            assert_eq!(read().unwrap()["feed"], 1);

            // Retenir la réponse positive entre le retour du Kernel et la file du socket.
            let (hold, replies) = sync_channel(1);
            let request = json!({ "method": "harness_start", "permit": permit, "params": { "taskId": "unique" } });
            host.dispatch(id, 2, request, &hold);
            let reply = replies.recv_timeout(Duration::from_secs(5)).unwrap();
            let answer: Value = serde_json::from_slice(&reply.line).unwrap();
            assert_eq!(answer["result"]["taskId"], "unique");
            let lost = || host.on_event(json!({ "type": "harnessLost" }));
            if loss_first {
                lost();
            }
            let _ = out.try_send(reply);
            // Cette borne permet de constater le passage de l'écrivain sans temporisation.
            let _ = out.try_send(encode(&json!({ "barrier": true })).into());
            if !loss_first {
                assert_eq!(read().unwrap()["id"], 2);
                assert_eq!(read().unwrap()["barrier"], true);
                lost();
            }
            assert_eq!(read().unwrap()["service"], "lost");
            let key = answer["delivery"].as_str().unwrap();
            host.received(id, key);
            assert!(read().is_none(), "aucune réponse après lost");
            assert_eq!(read_record(&host.dir).unwrap().unwrap().inflight.len(), 1);
            assert_eq!(host.finish().unwrap(), Ended::Lost);
            let saved = read_record(&host.dir).unwrap().unwrap();
            assert!(saved.inflight.is_empty());
            assert_eq!(saved.uncertain.len(), 2, "l'admission sans remise confirmée doit rester signalée");
            assert_eq!(saved.uncertain[1].task_id.as_deref(), Some("unique"));
            assert_eq!(saved.uncertain[1].cause, Cause::HostLost);
            host.received(id, key);
            host.leave(id);
            assert_eq!(read_record(&host.dir).unwrap().unwrap(), saved);
            assert_eq!(Record::next(Some(&saved), &host.profile).uncertain, saved.uncertain);
            assert_eq!(fs::read_to_string(host.profile.join("starts.log")).unwrap(), "unique\n");
        });
    }

    #[test]
    fn v2_loss_before_positive_reply_is_terminal() {
        crossed_reply(true);
    }

    #[test]
    fn v2_positive_reply_without_confirmation_before_loss_stays_uncertain() {
        crossed_reply(false);
    }

    #[test]
    fn v2_kernel_answer_after_loss_cannot_escape_or_erase_the_call() {
        with_writer(|host, permit| {
            let (out, replies) = sync_channel(1);
            let request = json!({ "method": "harness_send", "permit": permit, "params": { "taskId": "late", "hold": true } });
            host.dispatch(1, 2, request, &out);
            drop(out);
            let held = host.profile.join("held.log");
            assert!(super::super::tests::wait_until(Duration::from_secs(5), || held.exists()));
            host.on_event(json!({ "type": "harnessLost" }));
            fs::write(host.profile.join("release"), []).unwrap();
            assert!(matches!(replies.recv_timeout(Duration::from_secs(5)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected)));
            assert_eq!(read_record(&host.dir).unwrap().unwrap().inflight.len(), 1);
            assert_eq!(host.finish().unwrap(), Ended::Lost);
            let saved = read_record(&host.dir).unwrap().unwrap();
            assert_eq!(saved.uncertain.len(), 2);
            assert_eq!(saved.uncertain[1].task_id.as_deref(), Some("late"));
            assert_eq!(saved.uncertain[1].cause, Cause::HostLost);
            assert_eq!(fs::read_to_string(held).unwrap(), "admitted\n");
        });
    }

    #[test]
    fn v2_receipt_is_single_use_and_scoped_to_its_connection() {
        with_writer(|host, permit| {
            let send = |task| request(host, permit, json!({ "method": "harness_start", "params": { "taskId": task } }));
            let first = send("a");
            let second = send("b");
            let key = first["delivery"].as_str().unwrap();
            let saved = || read_record(&host.dir).unwrap().unwrap();
            assert!(!fs::read_to_string(host.dir.join(RECORD_FILE)).unwrap().contains(key));
            assert_ne!(second["delivery"], key);
            host.received(2, key);
            host.received(1, permit.unwrap());
            assert_eq!(saved().inflight.len(), 2);
            host.received(1, key);
            host.received(1, key);
            assert_eq!(saved().inflight.len(), 1);
            assert_eq!(saved().inflight[0].task_id.as_deref(), Some("b"));
            host.received(1, second["delivery"].as_str().unwrap());
            assert!(saved().inflight.is_empty());
            host.on_event(json!({ "type": "harnessLost" }));
            assert_eq!(host.finish().unwrap(), Ended::Lost);
            assert_eq!(saved().uncertain.len(), 1);
            assert_eq!(fs::read_to_string(host.profile.join("starts.log")).unwrap(), "a\nb\n");
        });
    }

    #[test]
    fn v2_silent_recipient_expires_once_and_cannot_clear_the_warning() {
        with_writer(|host, permit| {
            let reply = request(host, permit, json!({ "method": "harness_start" }));
            let key = reply["delivery"].as_str().unwrap();
            host.expire_replies();
            {
                let mut state = lock(&host.state);
                let slot = state.clients.get_mut(&1).unwrap();
                slot.awaiting[0].since -= host.limits.call + host.limits.hello;
            }
            host.expire_replies();
            host.expire_replies();
            host.received(1, key);
            host.leave(1);
            assert!(lock(&host.state).clients.is_empty());
            let saved = read_record(&host.dir).unwrap().unwrap();
            assert!(saved.inflight.is_empty());
            assert_eq!(saved.uncertain.len(), 2);
            assert_eq!(saved.uncertain[1].cause, Cause::ClientLeft);
            assert_eq!(fs::read_to_string(host.profile.join("starts.log")).unwrap(), "t7\n");
        });
    }

    #[test]
    fn v2_failed_finish_keeps_the_unconfirmed_admission_for_recovery() {
        with_writer(|host, permit| {
            let reply = request(host, permit, json!({ "method": "harness_start" }));
            let key = reply["delivery"].as_str().unwrap();
            let before = read_record(&host.dir).unwrap().unwrap();
            assert_eq!(before.inflight.len(), 1);
            host.on_event(json!({ "type": "harnessLost" }));
            fail_at(&["rename"]);
            assert!(host.finish().unwrap_err().contains("panne rename"));
            host.received(1, key);
            host.leave(1);
            assert_eq!(read_record(&host.dir).unwrap().unwrap(), before);
            let recovered = Record::next(Some(&before), &host.profile);
            assert_eq!(recovered.uncertain.len(), 2);
            assert_eq!(recovered.uncertain[1].cause, Cause::HostInterrupted);
            assert_eq!(fs::read_to_string(host.profile.join("starts.log")).unwrap(), "t7\n");
        });
    }

    fn interrupted_feed(overflow: bool) {
        use std::sync::mpsc::{TryRecvError, TrySendError};

        with_writer(|host, _| {
            let (stream, _peer) = UnixStream::pair().unwrap();
            let (out, lines) = sync_channel(1);
            {
                let mut state = lock(&host.state);
                let slot = state.clients.get_mut(&1).unwrap();
                slot.stream = stream.try_clone().unwrap();
                slot.out = out.clone();
            }
            let old = apply_projection(host, 1);
            lines.try_recv().unwrap(); // Borne de souscription.
            let permit = old["permit"].as_str();
            let reply = request(host, permit, json!({ "method": "harness_start", "params": { "taskId": "unique" } }));
            let key = reply["delivery"].as_str().unwrap();
            assert_eq!(read_record(&host.dir).unwrap().unwrap().inflight.len(), 1);
            let event = |step| json!({ "type": "progress", "step": step });
            // Pas de serve ici : le traitement de la fin de flux reste en attente.
            host.on_event(event(1));
            if overflow {
                assert!(matches!(out.try_send(encode(&Value::Null).into()), Err(TrySendError::Full(_))));
                host.on_event(event(2));
                assert!(lines.try_recv().is_ok());
                assert!(matches!(lines.try_recv(), Err(TryRecvError::Empty)));
            } else {
                // L'écriture doit échouer même si un autre processus hérite
                // brièvement d'un descripteur du pair pendant son lancement.
                stream.shutdown(std::net::Shutdown::Write).unwrap();
                let owner = Arc::downgrade(host);
                let writer = std::thread::spawn(move || Host::write_lines(owner, 1, stream, lines));
                assert!(super::super::tests::wait_until(Duration::from_secs(5), || writer.is_finished()));
                writer.join().unwrap();
                assert!(matches!(out.try_send(encode(&Value::Null).into()), Err(TrySendError::Disconnected(_))));
                host.on_event(event(2));
            }
            assert!(lock(&host.state).clients.is_empty());
            if overflow {
                assert!(lock(&host.state).detached.is_empty());
            }
            assert!(host.admit(1, "harness_start", None, permit).is_err());
            host.leave(1);
            host.received(1, key);
            let saved = read_record(&host.dir).unwrap().unwrap();
            assert!(saved.inflight.is_empty());
            assert_eq!(saved.uncertain.len(), 2); // Dont un avertissement de la génération précédente.
            assert_eq!(saved.uncertain[1].task_id.as_deref(), Some("unique"));
            assert_eq!(saved.uncertain[1].cause, Cause::ClientLeft);

            let (stream, peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let hello = json!({ "serviceVersion": SERVICE_VERSION, "profile": host.profile, "role": "writer", "client": ([1u8; 32]) });
            let (id, out) = host.admit_client(&hello, &stream).unwrap();
            let mut reader = BufReader::new(peer);
            let mut read = || -> Value {
                serde_json::from_slice(&read_line(&mut reader, 4096).unwrap().unwrap()).unwrap()
            };
            assert_eq!(read()["welcome"]["generation"], 2);
            host.leave(1); // Même un EOF tardif ne peut retirer le remplaçant.
            assert_eq!(lock(&host.state).writer, Some(id));
            host.replay(id, 3, &json!({ "service": "events", "generation": 2, "proof": old["proof"] }), &out);
            let feed = read();
            assert_eq!(feed["feed"], 3);
            if overflow {
                assert_eq!(feed["after"], 2);
                assert_eq!(read(), json!({ "id": 3, "cursor": 2, "result": { "resync": true } }));
            } else {
                assert_eq!(feed["after"], 0);
                for step in 1..=2 {
                    assert_eq!(read(), json!({ "seq": step, "event": event(step) }));
                }
                let reply = read();
                assert_eq!(reply["result"]["replayed"], 2);
                assert!(host.admit(id, "harness_start", None, permit).is_err());
                let apply = json!({ "receipt": reply["result"]["receipt"], "cursor": 2 });
                host.transition(id, 4, "applied", &apply, &out);
                assert!(read()["result"]["permit"].is_string());
            }
            assert!(host.admit(id, "harness_start", None, permit).is_err());
            assert!(host.admit(1, "harness_start", None, permit).is_err());
            assert_eq!(read_record(&host.dir).unwrap().unwrap(), saved);
            assert_eq!(fs::read_to_string(host.profile.join("starts.log")).unwrap(), "unique\n");
            host.leave(id);
        });
    }

    #[test]
    fn v2_write_failure_preserves_contiguous_replay() {
        interrupted_feed(false);
    }

    #[test]
    fn v2_live_full_queue_requires_resync() {
        interrupted_feed(true);
    }

    #[test]
    fn v2_full_queue_closes_the_revoked_stream() {
        with_writer(|host, permit| {
            let (stream, peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            {
                let mut state = lock(&host.state);
                let slot = state.clients.get_mut(&1).unwrap();
                slot.stream = stream;
                slot.out.try_send(encode(&Value::Null).into()).unwrap();
                slot.revoke_feed();
                assert!(!slot.seat.allows(permit));
            }
            assert!(read_line(&mut BufReader::new(peer), 1024).unwrap().is_none());
        });
    }

    fn request(host: &Arc<Host>, permit: Option<&str>, mut request: Value) -> Value {
        // La sonde reçoit aussi la réponse du fil dont le client s'est détaché.
        let (out, incoming) = sync_channel(1);
        request["permit"] = json!(permit);
        host.dispatch(1, 7, request, &out);
        let reply = incoming.recv_timeout(Duration::from_secs(5)).unwrap();
        serde_json::from_slice(&reply.line).unwrap()
    }

    fn unchanged(host: &Host, before: &Record) {
        let state = lock(&host.state);
        assert_eq!(state.next_call, 1);
        assert_eq!(&state.record, before);
        assert_eq!(&read_record(&host.dir).unwrap().unwrap(), before);
        assert!(!host.profile.join("starts.log").try_exists().unwrap());
    }

    fn lost_rights(request_value: Value) {
        let changes: [Change; 7] = [
            |host| { applied(host, 1); },
            |host| {
                host.drop_client(&mut lock(&host.state), 1);
                let (stream, _peer) = UnixStream::pair().unwrap();
                let hello = json!({ "serviceVersion": SERVICE_VERSION, "profile": host.profile, "role": "writer", "client": random_key().unwrap() });
                let (id, _) = host.admit_client(&hello, &stream).unwrap();
                assert_eq!(lock(&host.state).writer, Some(id));
            },
            |host| { lock(&host.state).clients.remove(&1); },
            |host| lock(&host.state).writer = None,
            |host| {
                let mut state = lock(&host.state);
                let slot = state.clients.get_mut(&1).unwrap();
                slot.out.try_send(encode(&Value::Null).into()).unwrap();
                drop(state);
                host.on_event(json!({ "type": "progress" }));
                assert!(!lock(&host.state).clients.contains_key(&1));
            },
            |host| lock(&host.state).stopping = true,
            |host| host.on_event(json!({ "type": "harnessLost" })),
        ];
        for change in changes {
            with_writer(|host, permit| {
                let before = lock(&host.state).record.clone();
                BETWEEN.set(Some(change));
                let reply = request(host, permit, request_value.clone());
                assert!(reply["error"].is_string(), "{reply}");
                unchanged(host, &before);
            });
        }
    }

    #[test]
    fn recheck_writer_before_relay() {
        lost_rights(json!({ "method": "harness_start" }));
    }

    #[test]
    fn recheck_writer_before_acknowledgement() {
        lost_rights(json!({ "service": "acknowledge" }));
    }

    #[test]
    fn failed_acknowledgement_preserves_both_warnings() {
        with_writer(|host, permit| {
            let before = lock(&host.state).record.clone();
            for step in ["rename", "sync"] {
                fail_at(&[step]);
                let reply = request(host, permit, json!({ "service": "acknowledge" }));
                assert!(reply["error"].as_str().unwrap().contains(step), "{reply}");
                unchanged(host, &before);
            }
            assert_eq!(request(host, permit, json!({ "service": "acknowledge" }))["result"], "acknowledged");
            let saved = read_record(&host.dir).unwrap().unwrap();
            assert_eq!(saved, lock(&host.state).record);
            assert!(saved.interrupted.is_none() && saved.uncertain.is_empty());
        });
    }

    #[test]
    fn failed_admission_does_not_create_an_uncertain_call() {
        with_writer(|host, permit| {
            let before = lock(&host.state).record.clone();
            for step in ["sync", "rename"] {
                fail_at(&[step]);
                let reply = host.relay(1, 7, "harness_start", Value::Null, permit);
                assert!(reply["error"].as_str().unwrap().contains(step), "{reply}");
                unchanged(host, &before);
            }
            let reply = host.relay(1, 8, "harness_start", Value::Null, permit);
            assert_eq!(reply["admitted"], 1);
            assert_eq!(fs::read_to_string(host.profile.join("starts.log")).unwrap(), "t7\n");
        });
    }

    #[test]
    fn backup_failure_never_commits_an_acknowledgement() {
        with_writer(|host, permit| {
            let before = lock(&host.state).record.clone();
            fail_at(&["backup"]);
            assert!(host.acknowledge(1, permit).unwrap_err().contains("panne backup"));
            unchanged(host, &before);
            assert!(!host.dir.join(RECOVERY_FILE).try_exists().unwrap());
            fail_at(&["cleanup"]);
            assert!(host.acknowledge(1, permit).unwrap_err().contains("panne cleanup"));
            unchanged(host, &before);
            assert!(!host.dir.join(RECOVERY_FILE).try_exists().unwrap());
            host.acknowledge(1, permit).unwrap();
        });
    }

    fn status(host: &Host) -> HostStatus {
        serde_json::from_value(host.status(1)["result"].clone()).unwrap()
    }

    #[test]
    fn validated_stop_survives_failed_restore_of_stopping() {
        with_writer(|host, _| {
            let before = lock(&host.state).record.clone();
            let decision = StopDecision::of(&status(host)).unwrap();
            let mut stale = decision.clone();
            stale.revision += 1;
            fail_at(&["sync", "rename"]);
            assert!(host.stop(1, Some(json!(stale)))["error"].is_string());
            assert!(!host.ending.load(Ordering::SeqCst));
            unchanged(host, &before);

            assert_eq!(host.stop(2, Some(json!(decision)))["result"]["stopping"], true);
            assert!(host.ending.load(Ordering::SeqCst));
            assert_eq!(lock(&host.state).ended, Some(Ended::Stopped));
            let mut replaced = before.clone();
            replaced.state = RecordState::Stopping;
            assert_eq!(read_record(&host.dir).unwrap().unwrap(), replaced);
            assert!(host.finish().unwrap_err().contains("panne rename"));
            assert_eq!(read_record(&host.dir).unwrap().unwrap(), replaced);
            let bytes = fs::read(host.dir.join(RECOVERY_FILE)).unwrap();
            assert_eq!(serde_json::from_slice::<Record>(&bytes).unwrap(), before);
            assert!(matches!(inspect(&host.dir, &host.profile).owner, Owner::Indeterminate(_)));
        });
    }

    #[test]
    fn recoverable_stop_failure_allows_a_new_decision() {
        with_writer(|host, _| {
            let before = lock(&host.state).record.clone();
            for step in ["rename", "sync"] {
                fail_at(&[step]);
                let decision = StopDecision::of(&status(host)).unwrap();
                assert!(host.stop(1, Some(json!(decision)))["error"].as_str().unwrap().contains(step));
                assert!(!host.ending.load(Ordering::SeqCst));
                unchanged(host, &before);
            }
            let decision = StopDecision::of(&status(host)).unwrap();
            assert_eq!(host.stop(2, Some(json!(decision)))["result"]["stopping"], true);
            assert_eq!(host.finish().unwrap(), Ended::Stopped);
        });
    }

    #[test]
    fn failed_settlement_reports_each_lost_answer_once_until_restart() {
        with_writer(|host, permit| {
            let first = host.admit(1, "harness_send", Some("a".into()), permit).unwrap();
            let second = host.admit(1, "harness_send", Some("b".into()), permit).unwrap();
            let delivered = host.admit(1, "harness_send", Some("c".into()), permit).unwrap();
            let before = lock(&host.state).record.clone();
            host.drop_client(&mut lock(&host.state), 1);
            fail_at(&["rename"]);
            host.settle(&mut lock(&host.state), first, None, false);
            let partial = status(host);
            assert_eq!(partial.commands_in_progress, 2);
            assert_eq!(partial.uncertain.len(), 2);
            assert_eq!(partial.uncertain[1].cause, Cause::ClientLeft);
            assert!(host.stop(2, Some(json!(StopDecision::of(&partial).unwrap())))["error"].is_string());
            host.settle(&mut lock(&host.state), first, Some(Cause::HostLost), false);
            host.settle(&mut lock(&host.state), second, Some(Cause::NoAnswer), false);
            host.settle(&mut lock(&host.state), delivered, None, true);

            let (stream, peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let hello = json!({ "serviceVersion": SERVICE_VERSION, "profile": host.profile, "role": "writer", "client": random_key().unwrap() });
            let (writer, _out) = host.admit_client(&hello, &stream).unwrap();
            // Garder le pair connecté pendant la souscription qui suit l'accueil.
            let line = read_line(&mut BufReader::new(&peer), 1 << 20).unwrap().unwrap();
            let greeting: Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(greeting["welcome"]["uncertain"], 3);
            let new = applied(host, writer);
            assert!(host.acknowledge(writer, Some(&new)).is_err());
            assert!(host.admit(writer, "harness_start", None, Some(&new)).is_err());
            let current = status(host);
            assert_eq!(current.commands_in_progress, 0);
            let mut expected = before.uncertain.clone();
            for (id, cause) in [("a", Cause::ClientLeft), ("b", Cause::NoAnswer)] {
                expected.push(Uncertain { generation: 2, method: "harness_send".into(), task_id: Some(id.into()), cause });
            }
            assert_eq!(current.uncertain, expected);
            assert_eq!(lock(&host.state).record, before);
            assert_eq!(host.stop(3, Some(json!(StopDecision::of(&current).unwrap())))["result"]["stopping"], true);
            assert!(host.finish().unwrap_err().contains("panne rename"));
            assert_eq!(read_record(&host.dir).unwrap().unwrap(), before);
            let recovered = inspect(&host.dir, &host.profile);
            assert_eq!(recovered.interrupted, Some(2));
            assert_eq!(recovered.uncertain.len(), 4);
            for (call, warning) in before.inflight.iter().zip(&recovered.uncertain[1..]) {
                assert_eq!(warning.task_id, call.task_id);
                assert_eq!(warning.cause, Cause::HostInterrupted);
            }
        });
    }

    #[test]
    fn failed_backup_link_changes_never_acknowledge() {
        with_writer(|host, permit| {
            let before = lock(&host.state).record.clone();
            for step in ["link", "unlink"] {
                fail_at(&[step]);
                let reason = host.acknowledge(1, permit).unwrap_err();
                assert!(reason.contains(step), "{reason}");
                unchanged(host, &before);
                check_recovery(&host.dir).unwrap();
            }
            host.acknowledge(1, permit).unwrap();
            check_recovery(&host.dir).unwrap();
        });
    }

    #[test]
    fn failed_cleanup_sync_can_be_retried_after_restoration() {
        with_writer(|host, permit| {
            let before = lock(&host.state).record.clone();
            fail_at(&["cleanup-sync"]);
            assert!(host.acknowledge(1, permit).unwrap_err().contains("panne cleanup-sync"));
            unchanged(host, &before);
            check_recovery(&host.dir).unwrap();
            host.acknowledge(1, permit).unwrap();
            check_recovery(&host.dir).unwrap();
            let saved = read_record(&host.dir).unwrap().unwrap();
            assert!(saved.interrupted.is_none() && saved.uncertain.is_empty());
        });
    }

    #[test]
    fn failed_cleanup_and_restore_block_restart_with_the_original_warnings() {
        for step in ["cleanup-sync", "cleanup"] {
            with_writer(|host, permit| {
                let before = lock(&host.state).record.clone();
                if step == "cleanup-sync" {
                    fail_at(&[step, "rename", "recreate"]);
                } else {
                    fail_at(&[step, "rename"]);
                }
                let reason = host.acknowledge(1, permit).unwrap_err();
                assert!(reason.contains(step) && reason.contains("panne rename"), "{reason}");
                assert_eq!(lock(&host.state).record, before);
                let replaced = read_record(&host.dir).unwrap().unwrap();
                assert!(replaced.interrupted.is_none() && replaced.uncertain.is_empty());
                assert!(host.finish().is_err());
                assert_eq!(read_record(&host.dir).unwrap().unwrap(), replaced);
                if step == "cleanup-sync" {
                    assert!(reason.contains("panne recreate"), "{reason}");
                }
                let Owner::Indeterminate(reason) = inspect(&host.dir, &host.profile).owner else {
                    panic!("redémarrage autorisé malgré la perte des avertissements");
                };
                assert!(reason.contains("indeterminate") && reason.contains("owner.recovery"), "{reason}");
                assert!(write_mode(&host.dir, &host.profile, Mode::Bound).is_err());
                let name = if step == "cleanup-sync" {
                    assert!(!host.dir.join(RECOVERY_FILE).try_exists().unwrap());
                    PENDING_FILE
                } else {
                    RECOVERY_FILE
                };
                let retry = Launch {
                    profile: host.profile.clone(), manifest: "test".into(), limits: limits(),
                    program: host.dir.join("absent"), args: Vec::new(), log: host.dir.join("retry.log"),
                };
                let refusal = crate::i18n::with_language(crate::i18n::Language::French, || run_owner(&host.dir, &retry).unwrap_err());
                assert!(refusal.contains("indéterminé") && refusal.contains(name), "{refusal}");
                assert_eq!(read_record(&host.dir).unwrap().unwrap(), replaced);
                let bytes = fs::read(host.dir.join(name)).unwrap();
                assert_eq!(serde_json::from_slice::<Record>(&bytes).unwrap(), before);
            });
        }
    }

    #[test]
    fn oversized_record_is_refused_before_replacement() {
        with_writer(|host, permit| {
            let before = lock(&host.state).record.clone();
            assert!(host.admit(1, "harness_send", Some("x".repeat(FILE_MAX as usize)), permit).unwrap_err().contains("too large"));
            unchanged(host, &before);
        });
    }

    #[test]
    fn failed_restore_preserves_the_unacknowledged_record_through_shutdown() {
        with_writer(|host, permit| {
            let id = host.admit(1, "harness_send", Some("prior".into()), permit).unwrap();
            let before = lock(&host.state).record.clone();
            fail_at(&["sync", "rename"]);
            let reason = crate::i18n::with_language(crate::i18n::Language::French, || host.acknowledge(1, permit).unwrap_err());
            assert!(reason.contains("indéterminé") && reason.contains("panne rename"), "{reason}");
            assert_eq!(lock(&host.state).record, before);
            let backup = host.dir.join(RECOVERY_FILE);
            let saved = fs::read(&backup).unwrap();
            assert_eq!(serde_json::from_slice::<Record>(&saved).unwrap(), before);
            let replaced = read_record(&host.dir).unwrap().unwrap();
            assert!(replaced.uncertain.is_empty() && replaced.interrupted.is_none());
            assert!(host.acknowledge(1, permit).is_err());
            assert!(host.relay(1, 8, "harness_start", Value::Null, permit)["error"].is_string());
            assert!(!host.profile.join("starts.log").try_exists().unwrap());
            assert_eq!(host.relay(1, 9, "harness_status", Value::Null, permit)["result"]["available"], true);
            let decision = || {
                let status: HostStatus = serde_json::from_value(host.status(1)["result"].clone()).unwrap();
                serde_json::to_value(StopDecision::of(&status).unwrap()).unwrap()
            };
            assert!(host.stop(2, Some(decision()))["error"].is_string());
            host.settle(&mut lock(&host.state), id, None, false);
            assert!(host.stop(3, None)["error"].is_string());
            assert_eq!(host.stop(4, Some(decision()))["result"]["stopping"], true);
            assert!(host.finish().is_err());
            assert_eq!(read_record(&host.dir).unwrap().unwrap(), replaced);
            assert_eq!(fs::read(&backup).unwrap(), saved);
            assert!(matches!(inspect(&host.dir, &host.profile).owner, Owner::Indeterminate(_)));
            assert!(write_mode(&host.dir, &host.profile, Mode::Bound).is_err());
        });
    }

    #[test]
    fn uncertain_restore_blocks_later_changes() {
        with_writer(|host, permit| {
            let before = lock(&host.state).record.clone();
            fail_at(&["sync", "sync"]);
            let reply = host.relay(1, 7, "harness_start", Value::Null, permit);
            assert!(reply["error"].as_str().unwrap().contains("indeterminate"), "{reply}");
            unchanged(host, &before);
            assert!(host.relay(1, 8, "harness_start", Value::Null, permit)["error"].is_string());
            assert!(request(host, permit, json!({ "service": "acknowledge" }))["error"].is_string());
            assert!(host.finish().is_err());
            unchanged(host, &before);
        });
    }
}
