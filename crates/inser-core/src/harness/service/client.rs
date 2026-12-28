//! Un client du propriétaire : une fenêtre, les réglages ou un test. Il ne renvoie jamais une
//! commande : une rupture rend l'effet inconnu, invalide les capacités et suspend les mutations.
//! Le rattachement suivant relit l'état complet (`subscribe`) ou rattrape les événements manqués.
use super::owner::{peer_is_self, read_line};
use super::*;
use crate::harness::lock;
use serde_json::json;
use std::collections::HashMap;
use std::io::BufReader;
use std::os::unix::fs::FileTypeExt as _;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};

/// Ce qui reçoit les événements du Kernel à travers le propriétaire, puis `harnessLost` à la rupture.
pub type Subscriber = Box<dyn Fn(Value) + Send>;

/// Ce qu'un rattrapage a donné.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resumed {
    /// Les événements manqués ont été remis une fois, dans l'ordre ; le client est en direct.
    Replayed { events: u64, cursor: u64 },
    /// Trop anciens ou d'une autre génération : relire un instantané complet avec `subscribe`.
    Resync { cursor: u64 },
}

/// Une identité par client vivant et profil, conservée entre deux sockets.
pub struct Identity([u8; 32]);

impl Identity {
    pub fn new() -> Result<Self, String> {
        random_key().map(Self)
    }
}

/// Une fenêtre garde le rôle accordé, même si le contrôle du paquet ou
/// l'instantané échoue ensuite. Aucun droit ni curseur dans cette table.
#[derive(Default)]
pub(in crate::harness) struct Profiles(Mutex<HashMap<PathBuf, Arc<Profile>>>);

struct Profile {
    identity: Identity,
    role: Mutex<Role>,
}

impl Profiles {
    pub(in crate::harness) fn attach(&self, dir: &Path, path: &Path) -> Result<Arc<Attachment>, String> {
        let path = path.canonicalize().map_err(|e| unreadable(path, &e))?;
        let profile = {
            let mut profiles = lock(&self.0);
            if let Some(profile) = profiles.get(&path) {
                profile.clone()
            } else {
                let profile = Arc::new(Profile { identity: Identity::new()?, role: Mutex::new(Role::Writer) });
                profiles.insert(path.clone(), profile.clone());
                profile
            }
        };
        // Seuls l'accueil et une promotion du même profil se sérialisent.
        // Le lecteur du socket et la capture d'une décision ne prennent pas ce verrou.
        let mut role = lock(&profile.role);
        let mut client = Attachment::connect(dir, &path, *role, Limits::default(), &profile.identity, |writer| {
            *role = if writer { Role::Writer } else { Role::Reader };
        })?;
        drop(role);
        client.profile = Some(profile);
        Ok(Arc::new(client))
    }
}

/// L'instantané ou le rattrapage livré. Aucune autorisation avant application.
pub struct Delivery {
    feed: u64,
    receipt: String,
    pub cursor: u64,
}

#[derive(Clone)]
pub struct ResumeProof {
    generation: u64,
    key: String,
    cursor: u64,
}

impl ResumeProof {
    pub fn cursor(&self) -> u64 {
        self.cursor
    }
}

/// À capturer au moment de décider, avant toute mise en attente.
#[derive(Clone)]
pub struct Decision(String);

pub struct Applied {
    pub proof: ResumeProof,
    pub decision: Option<Decision>,
}

/// Numéro de l'événement à appliquer, absent pour harnessLost et serviceRevoked.
/// serviceRevoked impose une nouvelle lecture sur la même connexion.
/// La fonction remet les événements à la projection sans bloquer le lecteur.
pub type ProjectionEvents = Box<dyn Fn(Option<u64>, Value) + Send>;

struct Feed {
    id: u64,
    send: ProjectionEvents,
}

#[derive(Default)]
struct Access {
    feed: Option<u64>,
    effects: Option<Effects>,
    decision: Option<Arc<Decision>>,
}

impl Access {
    // Conserver le dernier relevé jusqu'au suivant, même si la lecture échoue.
    fn replace(&mut self, feed: Option<u64>) {
        self.feed = feed;
        self.decision = None;
    }
}

pub struct Attachment {
    profile: Option<Arc<Profile>>,
    writer: AtomicBool,
    access: Arc<Mutex<Access>>,
    stream: UnixStream,
    output: Mutex<UnixStream>,
    welcome: Welcome,
    pending: Arc<Mutex<HashMap<u64, Sender<Value>>>>,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    events: Arc<Mutex<Option<Feed>>>,
    cursor: Arc<AtomicU64>,
    limits: Limits,
    reader: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Un départ voulu n'est pas annoncé comme une perte de l'hôte.
    leaving: Arc<AtomicBool>,
}

fn absent() -> String {
    tr("The background service is not running.", "Le service en arrière-plan ne tourne pas.").into()
}

fn lost() -> String {
    tr(
        "Connection to the background service lost. The command was not resent and its effect is unknown. Check the thread after reattaching.",
        "Connexion au service en arrière-plan perdue. La commande n'a pas été renvoyée et son effet est inconnu. Vérifie le fil après le rattachement.",
    )
    .into()
}

impl Attachment {
    /// Se rattache au propriétaire de `profile`. Le rôle d'écrivain n'est accordé qu'à un client
    /// à la fois ; sinon le client consulte ([`Welcome::writer`]).
    pub fn attach(dir: &Path, profile: &Path, role: Role, limits: Limits) -> Result<Self, String> {
        Self::attach_as(dir, profile, role, limits, &Identity::new()?)
    }

    pub fn attach_as(dir: &Path, profile: &Path, role: Role, limits: Limits, identity: &Identity) -> Result<Self, String> {
        Self::connect(dir, profile, role, limits, identity, |_| {})
    }

    fn connect(dir: &Path, profile: &Path, role: Role, limits: Limits, identity: &Identity, granted: impl FnOnce(bool)) -> Result<Self, String> {
        compatible()?;
        check_private(dir, true)?;
        let token_path = dir.join(TOKEN_FILE);
        let token = match read_small(&token_path)? {
            Some(bytes) => {
                check_private(&token_path, false)?;
                String::from_utf8(bytes).map_err(|_| absent())?
            }
            None => return Err(absent()),
        };
        let socket = socket_path(dir)?;
        match fs::symlink_metadata(&socket) {
            Ok(meta) if meta.file_type().is_socket() => check_private_socket(&socket)?,
            Ok(_) => return Err(absent()),
            Err(_) => return Err(absent()),
        }
        let stream = UnixStream::connect(&socket).map_err(|_| absent())?;
        if !peer_is_self(&stream) {
            return Err(tr("The service socket belongs to another user.", "Le socket du service appartient à un autre utilisateur.").into());
        }
        stream.set_read_timeout(Some(limits.hello)).map_err(|e| e.to_string())?;
        stream.set_write_timeout(Some(limits.hello)).map_err(|e| e.to_string())?;
        let profile = std::path::absolute(profile).map_err(|e| unreadable(profile, &e))?;
        let hello = json!({ "hello": {
            "serviceVersion": SERVICE_VERSION,
            "token": token,
            "profile": profile,
            "role": role,
            "client": identity.0,
        } });
        let mut line = serde_json::to_vec(&hello).map_err(|e| e.to_string())?;
        line.push(b'\n');
        (&stream).write_all(&line).map_err(|_| absent())?;
        let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
        let answer = read_line(&mut reader, limits.reply_bytes)
            .ok()
            .flatten()
            .and_then(|line| serde_json::from_slice::<Value>(&line).ok())
            .ok_or_else(absent)?;
        if let Some(refused) = answer.get("refused") {
            if refused["reason"] == "version" {
                return Err(incompatible_version());
            }
            return Err(refused.get("message").and_then(Value::as_str).map_or_else(absent, str::to_owned));
        }
        if answer.get("welcome").is_some_and(|w| w["serviceVersion"] != SERVICE_VERSION) {
            return Err(incompatible_version());
        }
        let welcome: Welcome = answer.get("welcome").cloned().and_then(|w| serde_json::from_value(w).ok()).ok_or_else(absent)?;
        if welcome.remote {
            return Err(absent());
        }
        granted(welcome.writer);
        stream.set_read_timeout(None).map_err(|e| e.to_string())?;
        let attachment = Self {
            profile: None,
            writer: AtomicBool::new(welcome.writer),
            access: Arc::default(),
            output: Mutex::new(stream.try_clone().map_err(|e| e.to_string())?),
            stream,
            cursor: Arc::new(AtomicU64::new(welcome.cursor)),
            welcome,
            pending: Arc::default(),
            next: AtomicU64::new(1),
            alive: Arc::new(AtomicBool::new(true)),
            events: Arc::default(),
            limits,
            reader: Mutex::default(),
            leaving: Arc::default(),
        };
        attachment.read_in_background(reader);
        Ok(attachment)
    }

    fn read_in_background(&self, mut reader: BufReader<UnixStream>) {
        let (pending, alive, events, cursor) =
            (Arc::clone(&self.pending), Arc::clone(&self.alive), Arc::clone(&self.events), Arc::clone(&self.cursor));
        let leaving = Arc::clone(&self.leaving);
        let access = self.access.clone();
        let max = self.limits.reply_bytes;
        *lock(&self.reader) = Some(std::thread::spawn(move || {
            let mut feed = None;
            let mut on_loss = None;
            let mut through = 0u64;
            while let Ok(Some(line)) = read_line(&mut reader, max) {
                let Ok(message) = serde_json::from_slice::<Value>(&line) else { break };
                if let Some(id) = message.get("id").and_then(Value::as_u64) {
                    if let Some(answer) = lock(&pending).remove(&id) {
                        let _ = answer.send(message);
                    }
                } else if let (Some(id), Some(after)) = (message["feed"].as_u64(), message["after"].as_u64()) {
                    // Cette borne sur le même flux sépare les événements encore
                    // en file du premier événement du nouvel abonnement.
                    on_loss = None;
                    feed = Some(id);
                    through = after;
                } else if message["service"] == "revoked" {
                    let revoked = {
                        let mut active = lock(&events);
                        if active.as_ref().is_some_and(|f| Some(f.id) == feed) {
                            active.take()
                        } else {
                            None
                        }
                    };
                    feed = None;
                    if let Some(active) = revoked {
                        let mut current = lock(&access);
                        if current.feed == Some(active.id) {
                            current.replace(None);
                        }
                        drop(current);
                        (active.send)(None, json!({ "type": "serviceRevoked" }));
                        // Seule l'annonce de rupture reste due avant la prochaine lecture.
                        on_loss = Some(active.send);
                    }
                } else if let (Some(seq), Some(event)) = (message["seq"].as_u64(), message.get("event")) {
                    if through.checked_add(1) != Some(seq) || feed.is_none() {
                        break;
                    }
                    through = seq;
                    cursor.store(seq, Ordering::SeqCst);
                    if let Some(active) = lock(&events).as_ref().filter(|f| Some(f.id) == feed) {
                        (active.send)(Some(seq), event.clone());
                    }
                } else {
                    break;
                }
            }
            let _ = reader.get_ref().shutdown(std::net::Shutdown::Both);
            // Capacités invalidées et mutations suspendues avant toute annonce.
            alive.store(false, Ordering::SeqCst);
            *lock(&access) = Access::default();
            lock(&pending).clear();
            // Une décision différée peut encore retenir le daemon fermé.
            // Libérer le destinataire dès la fin du lecteur, même dans ce cas.
            let active = lock(&events).take();
            if leaving.load(Ordering::SeqCst) {
                return;
            }
            // Le remplaçant peut déjà être installé avant sa borne sur le flux.
            let lost = json!({ "type": "harnessLost" });
            if let Some(active) = active {
                (active.send)(None, lost);
                return;
            }
            if let Some(send) = on_loss {
                send(None, lost);
            }
        }));
    }

    pub fn writer(&self) -> bool {
        self.writer.load(Ordering::SeqCst)
    }

    pub(in crate::harness) fn connection(&self) -> Connection {
        self.link(lock(&self.access).effects)
    }

    fn link(&self, effects: Option<Effects>) -> Connection {
        Connection {
            generation: self.welcome.generation,
            cursor: self.cursor(),
            writer: self.writer(),
            interrupted: effects.map_or(self.welcome.interrupted.is_some(), |e| e.interrupted),
            uncertain: effects.map_or(self.welcome.uncertain, |e| e.uncertain),
        }
    }

    pub(in crate::harness) fn capture(&self) -> Result<Arc<Decision>, String> {
        if !self.writer() {
            return Err(tr(
                "Read only. Take control of this profile before sending a command.",
                "Consultation seule. Prends la main sur ce profil avant toute commande.",
            ).into());
        }
        lock(&self.access).decision.clone().filter(|_| self.is_alive()).ok_or_else(reread)
    }

    pub(in crate::harness) fn holds(&self, decision: &Arc<Decision>) -> bool {
        self.is_alive() && lock(&self.access).decision.as_ref().is_some_and(|d| Arc::ptr_eq(d, decision))
    }

    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst) && !self.leaving.load(Ordering::SeqCst)
    }

    /// Les méthodes du Kernel de cette génération ; `None` après une rupture : à relire au
    /// prochain rattachement, jamais réutilisées.
    pub fn capabilities(&self) -> Option<&[String]> {
        self.is_alive().then_some(self.welcome.capabilities.as_slice())
    }

    /// Curseur de transport uniquement. Seul ResumeProof atteste une application.
    pub fn cursor(&self) -> u64 {
        self.cursor.load(Ordering::SeqCst)
    }

    /// Une requête et sa réponse complète. Jamais renvoyée : sans réponse, l'effet est inconnu.
    fn request(&self, message: Value) -> Result<Value, String> {
        self.request_within(message, self.limits.call + self.limits.hello)
    }

    fn request_within(&self, message: Value, timeout: Duration) -> Result<Value, String> {
        self.exchange(message, timeout, None)
    }

    fn exchange(&self, mut message: Value, timeout: Duration, events: Option<ProjectionEvents>) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        message["id"] = id.into();
        let (answer, received) = channel();
        let mut line = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let reading = events.is_some();
        {
            let mut output = lock(&self.output);
            // Le socket reste ouvert pour le seul détachement, y compris si
            // une autre requête attendait déjà ce verrou au moment du départ.
            if !self.alive.load(Ordering::SeqCst) || (self.leaving.load(Ordering::SeqCst) && message["service"] != "detach") {
                return Err(tr("Not attached. Nothing was sent.", "Non rattaché : rien n'a été envoyé.").into());
            }
            if let Some(send) = events {
                lock(&self.access).replace(Some(id));
                *lock(&self.events) = Some(Feed { id, send });
            }
            lock(&self.pending).insert(id, answer);
            if output.write_all(&line).is_err() {
                lock(&self.pending).remove(&id);
                self.disconnect();
                return Err(lost());
            }
        }
        let outcome = received.recv_timeout(timeout);
        lock(&self.pending).remove(&id);
        match outcome {
            Ok(_) if reading && !lock(&self.events).as_ref().is_some_and(|f| f.id == id) => Err(reread()),
            Ok(reply) => {
                // Seul le destinataire qui a dépilé la réponse confirme sa remise.
                // Le fil lecteur n'attend jamais la sortie pour cette confirmation.
                if let Some(key) = reply["delivery"].as_str() {
                    let notice = json!({ "id": id, "service": "received", "delivery": key });
                    let line = format!("{notice}\n");
                    let mut output = lock(&self.output);
                    if !self.is_alive() {
                        return Err(lost());
                    }
                    if output.write_all(line.as_bytes()).is_err() {
                        self.disconnect();
                        return Err(lost());
                    }
                }
                Ok(reply)
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                self.disconnect();
                Err(lost())
            }
        }
    }

    fn disconnect(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    fn result(reply: Value) -> Result<Value, String> {
        match reply.get("error") {
            Some(error) => Err(error.as_str().map_or_else(|| error.to_string(), str::to_owned)),
            None => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
        }
    }

    /// Un appel `harness_*` (ou `server_methods`) au Kernel. Une mutation d'un client consultant
    /// est refusée sans être envoyée.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        Self::result(self.request(json!({ "method": method, "params": params }))?)
    }

    pub fn decide(&self, decision: &Decision, method: &str, params: Value) -> Result<Value, String> {
        Self::result(self.request(json!({ "method": method, "params": params, "permit": decision.0 }))?)
    }

    pub(in crate::harness) fn flags(&self, decision: &Decision, name: String, on: Option<bool>, expected: Option<String>) -> Result<crate::harness::Written, String> {
        let reply = self.request(json!({ "service": "flags", "permit": decision.0, "name": name, "on": on, "expectedFile": expected }))?;
        serde_json::from_value(Self::result(reply)?).map_err(|e| e.to_string())
    }

    /// Les règles programmées de ce propriétaire, après `action` s'il y en a une. `None` : son
    /// Kernel n'offre pas l'admission par clé et aucune règle n'existe.
    pub fn rules(&self, decision: Option<&Decision>, action: Option<&crate::harness::schedule::Action>)
        -> Result<Option<crate::harness::schedule::RegistryView>, String>
    {
        let reply = self.request(json!({ "service": "rules", "permit": decision.map(|d| &d.0), "action": action }))?;
        serde_json::from_value(Self::result(reply)?).map_err(|e| e.to_string())
    }

    pub fn acknowledge_with(&self, decision: &Decision) -> Result<(), String> {
        Self::result(self.request(json!({ "service": "acknowledge", "permit": decision.0 }))?).map(|_| ())
    }

    pub(in crate::harness) fn ask(&self, method: &str, params: Value, limit: std::time::Duration) -> Result<Result<Value, String>, String> {
        let reply = self.request_within(json!({ "method": method, "params": params }), limit);
        if reply.is_err() && is_mutation(method) {
            // Le propriétaire garde l’admission si la réponse n'a pu être livrée.
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
        Ok(Self::result(reply?))
    }

    /// Relance volontaire hors du fil graphique. Le verrou de démarrage reste
    /// tenu jusqu'à la confirmation du retrait de la place par le propriétaire.
    pub(in crate::harness) fn leave(self: &Arc<Self>) -> Result<(), String> {
        if !self.is_alive() {
            return Ok(());
        }
        self.leaving.store(true, Ordering::SeqCst);
        let limit = self.limits.hello;
        let client = self.clone();
        let (sent, received) = channel();
        // La borne couvre aussi une écriture qui occuperait déjà la sortie.
        let worker = std::thread::Builder::new().spawn(move || {
            let reply = client.request_within(json!({ "service": "detach" }), limit);
            let _ = sent.send(reply);
        });
        let confirmed = worker.is_ok() && matches!(received.recv_timeout(limit),
            Ok(Ok(reply)) if reply["result"] == "detached" && reply.get("error").is_none());
        self.disconnect();
        if !confirmed {
            return Err(tr(
                "The service did not confirm disconnection. Check the threads before reconnecting.",
                "Le service n'a pas confirmé le détachement. Vérifie les fils avant de te reconnecter.",
            ).into());
        }
        Ok(())
    }

    pub(in crate::harness) fn close(&self) {
        self.leaving.store(true, Ordering::SeqCst);
        self.alive.store(false, Ordering::SeqCst);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    // Une réponse tardive ne peut pas mettre à jour le nouvel abonnement.
    fn record_effects(&self, feed: u64, reply: &Value) -> Result<(), String> {
        if reply.get("error").is_some() {
            return Ok(());
        }
        let effects = serde_json::from_value(reply["effects"].clone()).map_err(|_| reread())?;
        let mut access = lock(&self.access);
        if access.feed == Some(feed) {
            access.effects = Some(effects);
        }
        Ok(())
    }

    /// Compatibilité des lecteurs. Ce chemin ne donne aucun droit.
    pub fn subscribe(&self, on_event: Subscriber) -> Result<(Value, u64), String> {
        self.snapshot(Box::new(move |_, event| on_event(event))).map(|(value, delivery)| (value, delivery.cursor))
    }

    pub fn snapshot(&self, events: ProjectionEvents) -> Result<(Value, Delivery), String> {
        let reply = self.exchange(json!({ "method": "subscribe" }), self.limits.call + self.limits.hello, Some(events))?;
        let cursor = reply["cursor"].as_u64();
        let receipt = reply["receipt"].as_str().map(str::to_owned);
        let feed = reply["id"].as_u64().ok_or_else(reread)?;
        self.record_effects(feed, &reply)?;
        let snapshot = Self::result(reply)?;
        let cursor = cursor.ok_or_else(reread)?;
        self.cursor.fetch_max(cursor, Ordering::SeqCst);
        Ok((snapshot, Delivery { feed, cursor, receipt: receipt.ok_or_else(reread)? }))
    }

    /// Un curseur seul demande une resynchronisation, même sans événement manqué.
    pub fn resume(&self, generation: u64, after: u64, on_event: Subscriber) -> Result<Resumed, String> {
        let request = json!({ "service": "events", "after": after, "generation": generation });
        self.catch_up(request, Box::new(move |_, event| on_event(event))).map(|(result, _)| result)
    }

    pub fn replay(&self, proof: &ResumeProof, events: ProjectionEvents) -> Result<(Resumed, Option<Delivery>), String> {
        let request = json!({ "service": "events", "proof": proof.key, "generation": proof.generation });
        self.catch_up(request, events)
    }

    fn catch_up(&self, request: Value, events: ProjectionEvents) -> Result<(Resumed, Option<Delivery>), String> {
        let reply = self.exchange(request, self.limits.call + self.limits.hello, Some(events))?;
        let cursor = reply["cursor"].as_u64();
        let feed = reply["id"].as_u64().ok_or_else(reread)?;
        if reply["result"]["resync"] != true {
            self.record_effects(feed, &reply)?;
        }
        let result = Self::result(reply)?;
        let cursor = cursor.ok_or_else(reread)?;
        if result["resync"] == true {
            return Ok((Resumed::Resync { cursor }, None));
        }
        let events = result["replayed"].as_u64().ok_or_else(reread)?;
        let receipt = result["receipt"].as_str().ok_or_else(reread)?.to_owned();
        Ok((Resumed::Replayed { events, cursor }, Some(Delivery { feed, receipt, cursor })))
    }

    /// Seulement après application de la lecture ET des événements concurrents.
    pub fn applied(&self, delivery: &Delivery, cursor: u64) -> Result<Applied, String> {
        let reply = self.request(json!({ "service": "applied", "receipt": delivery.receipt, "cursor": cursor }))?;
        self.record_effects(delivery.feed, &reply)?;
        let result = Self::result(reply)?;
        let key = result["proof"].as_str().ok_or_else(reread)?.to_owned();
        Ok(Applied {
            proof: ResumeProof { key, generation: self.welcome.generation, cursor },
            decision: result["permit"].as_str().map(|s| Decision(s.to_owned())),
        })
    }

    pub fn advance(&self, delivery: &Delivery, proof: &ResumeProof, cursor: u64) -> Result<ResumeProof, String> {
        let result = Self::result(self.request(json!({
            "service": "advance", "receipt": delivery.receipt, "proof": proof.key, "cursor": cursor,
        }))?)?;
        let key = result["proof"].as_str().ok_or_else(reread)?.to_owned();
        Ok(ResumeProof { key, generation: self.welcome.generation, cursor })
    }

    pub fn revoke(&self, delivery: &Delivery) -> Result<(), String> {
        self.forget(delivery);
        Self::result(self.request(json!({ "service": "revoke", "receipt": delivery.receipt }))?).map(|_| ())
    }

    fn forget(&self, delivery: &Delivery) {
        let mut access = lock(&self.access);
        if access.feed == Some(delivery.feed) {
            access.replace(None);
        }
    }

    /// L'accueil reste historique. Après succès, relire sur cette connexion.
    pub fn promote(&self, delivery: &Delivery) -> Result<(), String> {
        let role = self.profile.as_ref().map(|p| lock(&p.role));
        let reply = self.request(json!({ "service": "promote", "receipt": delivery.receipt }))?;
        self.record_effects(delivery.feed, &reply)?;
        Self::result(reply)?;
        self.forget(delivery);
        self.writer.store(true, Ordering::SeqCst);
        if let Some(mut role) = role {
            *role = Role::Writer;
        }
        Ok(())
    }

    pub fn status(&self) -> Result<HostStatus, String> {
        let result = Self::result(self.request(json!({ "service": "status" }))?)?;
        serde_json::from_value(result).map_err(|e| e.to_string())
    }

    /// L'arrêt explicite, avec la décision sur les travaux vus. Refusé si elle ne correspond plus.
    pub fn stop(&self, decision: &StopDecision) -> Result<(), String> {
        Self::result(self.request(json!({ "service": "stop", "decision": decision }))?).map(|_| ())
    }

    /// Sans décision capturée, le propriétaire refuse cet ancien chemin.
    pub fn acknowledge(&self) -> Result<(), String> {
        Self::result(self.request(json!({ "service": "acknowledge" }))?).map(|_| ())
    }

    /// Se détache : le Kernel continue. Rend le numéro du dernier événement remis à l'abonné,
    /// sans attester son application.
    pub fn detach(self) -> u64 {
        self.leaving.store(true, Ordering::SeqCst);
        let _ = self.request(json!({ "service": "detach" }));
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        if let Some(reader) = lock(&self.reader).take() {
            let _ = reader.join();
        }
        self.cursor()
    }
}

impl std::fmt::Debug for Attachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attachment").field("welcome", &self.welcome).field("alive", &self.is_alive()).finish_non_exhaustive()
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

fn check_private_socket(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|e| unreadable(path, &e))?;
    // SAFETY : lecture de l'identité du processus.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(tr("The service socket belongs to another user.", "Le socket du service appartient à un autre utilisateur.").into());
    }
    Ok(())
}

/// Seul le store sait quand sa projection et sa file ont réellement été relues.
/// Ces transitions bloquantes restent liées au socket qui a livré la lecture.
pub struct Reading {
    client: std::sync::Weak<Attachment>,
    delivery: Delivery,
}

pub enum Projection {
    Bound(Value),
    Snapshot(Value, Reading),
    Replayed { events: u64, reading: Reading },
    Resync,
}

impl Reading {
    pub(in crate::harness) fn begin(client: &Arc<Attachment>, proof: Option<&ResumeProof>, events: ProjectionEvents) -> Result<Projection, String> {
        let reading = |delivery| Self { client: Arc::downgrade(client), delivery };
        if let Some(proof) = proof {
            return match client.replay(proof, events)? {
                (Resumed::Resync { .. }, None) => Ok(Projection::Resync),
                (Resumed::Replayed { events, .. }, Some(delivery)) => Ok(Projection::Replayed { events, reading: reading(delivery) }),
                _ => Err(reread()),
            };
        }
        let (snapshot, delivery) = client.snapshot(events)?;
        Ok(Projection::Snapshot(snapshot, reading(delivery)))
    }

    #[cfg(test)]
    pub(super) fn cut_socket(&self) {
        self.current().unwrap().stream.shutdown(std::net::Shutdown::Both).unwrap();
    }

    fn current(&self) -> Result<Arc<Attachment>, String> {
        self.client.upgrade().filter(|c| c.is_alive() && lock(&c.access).feed == Some(self.delivery.feed)).ok_or_else(reread)
    }

    /// État du socket de cette lecture, jamais de son éventuel remplaçant.
    pub fn connection(&self) -> Result<Connection, String> {
        let client = self.client.upgrade().ok_or_else(reread)?;
        let access = lock(&client.access);
        if !client.is_alive() || access.feed != Some(self.delivery.feed) {
            return Err(reread());
        }
        Ok(client.link(access.effects))
    }

    /// Dernier relevé de cette lecture, actualisé à l'application. Si une commande
    /// était encore en cours, une nouvelle lecture doit en confirmer l'issue.
    pub fn effects(&self) -> Result<Effects, String> {
        let client = self.client.upgrade().ok_or_else(reread)?;
        let access = lock(&client.access);
        access.effects.filter(|_| client.is_alive() && access.feed == Some(self.delivery.feed)).ok_or_else(reread)
    }

    /// Condition nécessaire à la reprise automatique. La file doit aussi avoir
    /// été relue par le store, qui reste seul juge de chaque message.
    pub fn can_resume_queue(&self) -> bool {
        let Some(client) = self.client.upgrade() else { return false };
        let access = lock(&client.access);
        client.is_alive() && access.feed == Some(self.delivery.feed) && access.decision.is_some()
            && matches!(access.effects, Some(Effects { interrupted: false, uncertain: 0, commands_in_progress: 0 }))
    }

    pub fn cursor(&self) -> u64 {
        self.delivery.cursor
    }

    pub fn applied(&self, cursor: u64) -> Result<ResumeProof, String> {
        let client = self.current()?;
        let applied = client.applied(&self.delivery, cursor).inspect_err(|_| {
            let mut access = lock(&client.access);
            if access.feed == Some(self.delivery.feed) {
                access.decision = None;
            }
        })?;
        let mut access = lock(&client.access);
        if access.feed != Some(self.delivery.feed) || !client.is_alive() {
            return Err(reread());
        }
        access.decision = applied.decision.map(Arc::new);
        Ok(applied.proof)
    }

    pub fn advance(&self, proof: &ResumeProof, cursor: u64) -> Result<ResumeProof, String> {
        let client = self.current()?;
        client.advance(&self.delivery, proof, cursor).inspect_err(|_| client.forget(&self.delivery))
    }

    pub fn revoke(&self) -> Result<(), String> {
        self.current()?.revoke(&self.delivery)
    }

    /// Ne jamais acquitter un relevé plus récent que celui affiché.
    pub fn acknowledge_review(&self, seen: &HostStatus) -> Result<(), String> {
        let client = self.current()?;
        let decision = {
            let access = lock(&client.access);
            access.decision.clone().filter(|_| access.feed == Some(self.delivery.feed)).ok_or_else(reread)?
        };
        let reply = client.request(json!({
            "service": "acknowledge_review", "permit": decision.0,
            "generation": seen.generation, "revision": seen.revision, "pid": seen.pid,
            "interrupted": seen.interrupted, "uncertain": seen.uncertain,
        }))?;
        Attachment::result(reply).map(|_| ())
    }

    /// Geste explicite. Après succès, refaire une lecture sur le même socket.
    pub fn promote(&self) -> Result<(), String> {
        self.current()?.promote(&self.delivery)
    }
}
