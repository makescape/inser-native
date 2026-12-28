//! Le daemon termorcharness d'inser : `termorcharnessd --stdio`, un appel par ligne sur son
//! entrée, réponses et événements par ligne sur sa sortie, son journal sur stderr.
//!
//! Il vit tant que son entrée est ouverte : inser fermé (ou planté), il s'arrête et arrête
//! ses noyaux et ses moteurs ; le journal garde les tâches. Il est aussi rangé dans un Job
//! Object `KILL_ON_JOB_CLOSE`, que seul inser détient : même un arrêt brutal d'inser l'emporte.
//!
//! Sa sortie fermée (arrêt, plantage), la fenêtre abonnée reçoit `{"type":"harnessLost"}`,
//! un événement propre à inser, hors du contrat. Chaque daemon a son abonné : celui d'un daemon
//! relancé ne reçoit jamais les événements (ni l'arrêt) du précédent.
use crate::i18n::tr;
use crate::tr_format;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod write_checks;

/// Le plus long qu'un appel attende : un catalogue de moteur, une installation, une connexion.
const CALL_LIMIT: Duration = Duration::from_secs(300);
const LONG_LIMIT: Duration = Duration::from_secs(60 * 60);

type Answer = Sender<Result<Value, String>>;
/// Ce qui reçoit les événements d'un daemon.
pub type Subscriber = Box<dyn Fn(Value) + Send>;
/// Où vont les événements d'un daemon : la fenêtre abonnée à lui en dernier.
type Events = Arc<Mutex<Option<Subscriber>>>;

/// Début de la ligne écrite dans le journal avant chaque lancement.
pub const LAUNCH_MARK: &str = "--- inser : lancement de termorcharnessd";

/// L'heure UTC en ISO 8601 à la seconde (`2026-12-04T09:12:03Z`), sans dépendance de plus.
fn iso_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Jours depuis 1970 → date civile (algorithme de H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// Capturé avant la mise en attente. Un appel lié n'a pas de permis de service.
#[derive(Clone, Default)]
pub(super) struct Permission {
    #[cfg(target_os = "macos")]
    decision: Option<Arc<super::service::Decision>>,
}

pub struct Daemon {
    #[cfg(any(test, feature = "automation"))]
    pub(super) test_profile: Mutex<super::e2e_profile::Observation>,
    events: Events,
    writes: Mutex<HashMap<String, Arc<write_checks::Pending>>>,
    /// Les lignes à écrire sur son entrée, par un fil d'écriture à lui : un appel ne reste
    /// jamais bloqué sur un daemon qui ne lit plus (il attend sa réponse, borné par
    /// `CALL_LIMIT`). `None` une fois fermée : le fil se termine, l'entrée se ferme et le
    /// daemon s'arrête de lui-même.
    input: Mutex<Option<Sender<Vec<u8>>>>,
    next: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, Answer>>>,
    alive: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
    #[cfg(target_os = "macos")]
    attachment: Option<Arc<super::service::Attachment>>,
    #[cfg(windows)]
    _job: job::Job,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Daemon {
    /// Lance `command`, son stderr dans `log` ; `subscriber` reçoit ses événements dès le
    /// départ (sinon, à partir de [`Daemon::subscribe`]).
    pub fn start(
        command: &mut Command,
        log: &Path,
        subscriber: Option<Subscriber>,
    ) -> Result<Self, String> {
        // Limité à l’enfant. Ne modifier ni le processus de la fenêtre, ni la configuration
        // d’un autre client. Seul un refus explicite désactive la protection des outils.
        const KEY: &str = "ORCHARNESS_MASK_HOST";
        let masked = match command.get_envs().find(|(k, _)| *k == KEY) {
            Some((_, value)) => value != Some(std::ffi::OsStr::new("0")),
            None => std::env::var(KEY).as_deref() != Ok("0"),
        };
        command.env(KEY, if masked { "1" } else { "0" });
        let events: Events = Arc::new(Mutex::new(subscriber));
        if let Some(dir) = log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut errors = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .map_err(|e| format!("{} : {e}", log.display()))?;
        // Le journal s'allonge d'un lancement à l'autre : un repère sépare celui-ci des précédents
        // (le diagnostic ne lit que ce qui suit le dernier).
        let _ = writeln!(errors, "{LAUNCH_MARK} {} ---", iso_now());
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(errors));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .spawn()
            .map_err(|e| tr_format!("Could not start the harness: {e}", "Impossible de démarrer le harness : {e}"))?;
        #[cfg(windows)]
        let job = job::Job::holding(&child).map_err(|e| {
            let _ = child.kill();
            tr_format!("Could not assign the harness to its Job Object: {e}", "Impossible d’associer le harness à son Job Object : {e}")
        })?;
        let input = child
            .stdin
            .take()
            .ok_or(tr("Harness input unavailable", "Entrée du harness indisponible"))?;
        let output = child
            .stdout
            .take()
            .ok_or(tr("Harness output unavailable", "Sortie du harness indisponible"))?;
        let pending: Arc<Mutex<HashMap<u64, Answer>>> = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let (reader_pending, reader_alive) = (Arc::clone(&pending), Arc::clone(&alive));
        let reader_events = Arc::clone(&events);
        std::thread::spawn(move || {
            let events = reader_events;
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(event) = message.get("event") {
                    if let Some(send) = lock(&events).as_ref() {
                        send(event.clone());
                    }
                } else if let Some(id) = message.get("id").and_then(Value::as_u64) {
                    if let Some(answer) = lock(&reader_pending).remove(&id) {
                        let outcome = match message.get("error").and_then(Value::as_str) {
                            Some(error) => Err(error.to_owned()),
                            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = answer.send(outcome);
                    }
                }
            }
            // À l'abonné de ce daemon seulement : celui d'un daemon relancé ne l'entend pas.
            if let Some(send) = lock(&events).as_ref() {
                send(json!({ "type": "harnessLost" }));
            }
            reader_alive.store(false, Ordering::SeqCst);
            for (_, answer) in lock(&reader_pending).drain() {
                let _ = answer.send(Err(
                    tr("The harness stopped (see termorcharnessd.log)", "Le harness s'est arrêté (voir termorcharnessd.log)").into()
                ));
            }
        });
        let (lines, to_write) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut input: ChildStdin = input;
            // Fin de la file (arrêt) ou écriture refusée (daemon parti) : l'entrée se ferme.
            for line in to_write {
                if input.write_all(&line).and_then(|()| input.flush()).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            events,
            #[cfg(any(test, feature = "automation"))]
            test_profile: Mutex::default(),
            writes: Mutex::default(),
            input: Mutex::new(Some(lines)),
            next: AtomicU64::new(1),
            pending,
            alive,
            child: Mutex::new(Some(child)),
            #[cfg(target_os = "macos")]
            attachment: None,
            #[cfg(windows)]
            _job: job,
        })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn attach_service(profiles: &super::service::Profiles, dir: &Path, profile: &Path, manifest: &str) -> Result<Self, String> {
        let attachment = profiles.attach(dir, profile)?;
        if attachment.welcome().manifest != manifest {
            attachment.close();
            return Err(tr(
                "The background service uses another package. Stop it in Settings before changing versions.",
                "Le service en arrière-plan utilise un autre paquet. Arrête-le dans Réglages avant de changer de version.",
            ).into());
        }
        Ok(Self {
            events: Arc::default(),
            #[cfg(any(test, feature = "automation"))]
            test_profile: Mutex::default(),
            writes: Mutex::default(),
            input: Mutex::default(),
            next: AtomicU64::new(1),
            pending: Arc::default(),
            alive: Arc::default(),
            child: Mutex::default(),
            attachment: Some(attachment),
        })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn service_status(&self) -> Option<Result<super::service::HostStatus, String>> {
        self.attachment.as_ref().map(|client| client.status())
    }

    pub(super) fn connection(&self) -> Option<super::service::Connection> {
        #[cfg(target_os = "macos")]
        if let Some(client) = &self.attachment {
            return Some(client.connection());
        }
        None
    }

    pub fn is_alive(&self) -> bool {
        #[cfg(target_os = "macos")]
        if let Some(client) = &self.attachment {
            return client.is_alive();
        }
        self.alive.load(Ordering::SeqCst)
    }

    /// Son code de sortie s'il s'est terminé (lu sans attendre ; `None` tant qu'il tourne, si
    /// le système n'en donne pas, ou pendant un arrêt qui tient le processus).
    pub fn exit_code(&self) -> Option<i32> {
        let mut child = self.child.try_lock().ok()?;
        child.as_mut()?.try_wait().ok().flatten().and_then(|status| status.code())
    }

    /// Ses événements vont désormais à `subscriber` (un rechargement de la fenêtre remplace
    /// l'abonné précédent).
    pub fn subscribe(&self, subscriber: Subscriber) {
        *lock(&self.events) = Some(subscriber);
    }

    #[cfg(target_os = "macos")]
    pub(super) fn project(&self, proof: Option<&super::service::ResumeProof>, events: super::service::ProjectionEvents)
        -> Result<super::service::Projection, String>
    {
        let client = self.attachment.as_ref().ok_or_else(super::service::reread)?;
        super::service::Reading::begin(client, proof, events)
    }

    pub(super) fn capture(&self) -> Result<Permission, String> {
        #[cfg(target_os = "macos")]
        let decision = self.attachment.as_ref()
            .map(|client| client.capture()).transpose()?;
        Ok(Permission {
            #[cfg(target_os = "macos")]
            decision,
        })
    }

    /// Écarter une décision déjà révoquée avant la lecture du compte.
    /// Le propriétaire reste seul juge de l'admission après cette attente.
    pub(super) fn check_permission(&self, permission: &Permission) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        if let Some(decision) = &permission.decision {
            if !self.attachment.as_ref().is_some_and(|client| client.holds(decision)) {
                return Err(super::service::reread());
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = permission;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn service_flags(&self, permission: Permission, name: String, on: Option<bool>, expected: Option<String>) -> Result<super::Written, String> {
        let client = self.attachment.as_ref().ok_or_else(super::service::reread)?;
        let decision = permission.decision.ok_or_else(super::service::reread)?;
        client.flags(&decision, name, on, expected)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn service_rules(&self, permission: Option<Permission>, action: Option<super::schedule::Action>) -> Result<Option<super::schedule::RegistryView>, String> {
        let client = self.attachment.as_ref().ok_or_else(super::service::reread)?;
        let decision = permission.and_then(|p| p.decision);
        if action.is_some() && decision.is_none() {
            return Err(super::service::reread());
        }
        client.rules(decision.as_deref(), action.as_ref())
    }

    pub(super) fn call_captured(&self, permission: Permission, method: &str, params: Value) -> Result<Value, String> {
        #[cfg(target_os = "macos")]
        if let Some(decision) = permission.decision {
            let client = self.attachment.as_ref().ok_or_else(super::service::reread)?;
            if method == "harness_answer" {
                self.check_write(&params)?;
            }
            return client.decide(&decision, method, params);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = permission;
        self.call(method, params)
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        if method == "harness_answer" {
            self.check_write(&params)?;
        }
        self.ask(method, params, CALL_LIMIT)?
    }

    /// Un appel qui peut durer (un outil MCP) : borné par celui qui l'a demandé, et annulé par lui.
    pub fn call_long(&self, method: &str, params: Value) -> Result<Value, String> {
        self.ask(method, params, LONG_LIMIT)?
    }

    /// Un appel du propriétaire de profil (`service`), borné par `limit`. `Err` : aucune réponse
    /// (délai passé, daemon parti), l'effet est inconnu. `Ok(Err)` : refusé, rien n'a été fait,
    /// y compris par la vérification d'écriture d'inser avant `harness_answer`.
    pub(in crate::harness) fn call_within(&self, method: &str, params: Value, limit: Duration) -> Result<Result<Value, String>, String> {
        if method == "harness_answer" {
            if let Err(refused) = self.check_write(&params) {
                return Ok(Err(refused));
            }
        }
        match self.ask(method, params, limit) {
            // Le lecteur rend une erreur aux appels en attente quand le daemon part : ce n'est
            // pas un refus, l'effet est inconnu. Une réponse arrivée juste avant reste prudente.
            Ok(Err(stopped)) if !self.is_alive() => Err(stopped),
            other => other,
        }
    }

    /// Orcharness annonce son protocole sur le fil : le comparer au manifeste avant tout
    /// abonnement, et rendre ce `harness_status`. Les anciens daemons peuvent ignorer
    /// `server_version` et n'annoncent pas tous leur protocole : une réponse, même d'erreur,
    /// suffisait pour eux (`None`). `name` : le daemon tel que les erreurs le nomment
    /// (`orcharness-bash`) ; sans lui, celui du protocole.
    pub fn answers(&self, name: Option<&str>, rpc_protocol: u64, limit: Duration) -> Result<Option<Value>, String> {
        let orcharness = rpc_protocol == super::package::ORCHARNESS_RPC;
        let daemon = name.unwrap_or(if orcharness { "orcharness-kerneld" } else { "termorcharnessd" });
        let method = if orcharness { "harness_status" } else { "server_version" };
        match self.ask(method, Value::Null, limit) {
            Ok(result) if orcharness && self.is_alive() => {
                let status = result.map_err(|e| tr_format!("harness_status: {e}", "harness_status : {e}"))?;
                let reported = status.get("rpcProtocol").and_then(Value::as_u64)
                    .ok_or(tr("Missing or invalid daemon RPC protocol", "protocole RPC du daemon absent ou illisible"))?;
                if reported != rpc_protocol {
                    return Err(tr_format!(
                        "Daemon RPC {reported} is incompatible with the package (RPC {rpc_protocol})",
                        "protocole RPC {reported} du daemon incompatible avec le paquet (RPC {rpc_protocol})"
                    ));
                }
                Ok(Some(status))
            }
            Ok(_) if self.is_alive() => Ok(None),
            Ok(_) => Err(match self.exit_code() {
                Some(code) => tr_format!("{daemon} stopped during startup (exit code {code})", "{daemon} s'est arrêté au démarrage (code de sortie {code})"),
                None => tr_format!("{daemon} stopped during startup", "{daemon} s'est arrêté au démarrage"),
            }),
            Err(_) if !self.is_alive() => Err(tr_format!("{daemon} stopped during startup", "{daemon} s'est arrêté au démarrage")),
            Err(_) => Err(tr_format!("{daemon} did not respond within {} s", "{daemon} ne répond pas après {} s", limit.as_secs())),
        }
    }

    /// Un appel et sa réponse, en `limit` au plus : `Err` si la réponse n'arrive pas (entrée
    /// fermée, délai passé), sinon la réponse du daemon, résultat ou erreur.
    fn ask(&self, method: &str, params: Value, limit: Duration) -> Result<Result<Value, String>, String> {
        #[cfg(target_os = "macos")]
        if let Some(client) = &self.attachment {
            if method == "subscribe" {
                let events = Arc::clone(&self.events);
                // Après une fermeture complète, le client n'a plus de projection fiable.
                // L'instantané rétablit les décisions et le journal durable rétablit le fil.
                return client.subscribe(Box::new(move |event| {
                    if let Some(send) = lock(&events).as_ref() {
                        send(event);
                    }
                })).map(|(snapshot, _)| Ok(snapshot));
            }
            if method == "server_methods" {
                let methods = client.capabilities().ok_or_else(|| tr("Service disconnected.", "Service déconnecté.").to_owned())?;
                return Ok(Ok(Value::Array(methods.iter()
                    .filter(|method| client.writer() || !super::service::is_mutation(method))
                    .map(|name| json!({"name": name})).collect())));
            }
            if !client.writer() && super::service::is_mutation(method) {
                return Ok(Err(tr(
                    "Read only. Another client controls this profile. Nothing was sent.",
                    "Consultation seule. Un autre client contrôle ce profil. Rien n'a été envoyé.",
                ).into()));
            }
            return client.ask(method, params, limit);
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (answer, received) = channel();
        lock(&self.pending).insert(id, answer);
        let mut line = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))
            .map_err(|e| e.to_string())?;
        line.push(b'\n');
        let queued = match lock(&self.input).as_ref() {
            Some(lines) => lines.send(line).is_ok(),
            None => false,
        };
        if !queued || !self.is_alive() {
            lock(&self.pending).remove(&id);
            return Err(crate::i18n::tr("Harness unreachable because its input is closed", "Harness injoignable : son entrée est fermée").into());
        }
        let outcome = received
            .recv_timeout(limit)
            .map_err(|_| crate::tr_format!("The harness did not respond to {method}", "Le harness n'a pas répondu à {method}"));
        lock(&self.pending).remove(&id);
        outcome
    }

    /// La relance réutilise la même identité, contrairement à la fermeture de l'application.
    pub(super) fn stop_for_restart(&self, grace: Duration) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        if let Some(client) = &self.attachment {
            return client.leave();
        }
        self.stop(grace);
        Ok(())
    }

    /// Ferme son entrée : il s'arrête de lui-même, ses agents avec lui ; tué après `grace`.
    /// Rien n'écrit sous ce verrou : l'arrêt n'attend jamais une écriture bloquée (un daemon
    /// qui ne lit plus), il le tue après `grace`, ce qui la débloque.
    pub fn stop(&self, grace: Duration) {
        #[cfg(target_os = "macos")]
        if let Some(client) = &self.attachment {
            client.close();
            return;
        }
        drop(lock(&self.input).take());
        let mut held = lock(&self.child);
        let Some(child) = held.as_mut() else { return };
        let deadline = std::time::Instant::now() + grace;
        while std::time::Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// Un Job Object anonyme qui tue ses processus quand son dernier handle se ferme.
    pub struct Job(HANDLE);

    // Le handle n'est que fermé, une fois, au drop.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn holding(child: &std::process::Child) -> std::io::Result<Self> {
            // SAFETY: appels Win32 sur un handle créé ici et sur celui du processus enfant,
            // vivant tant que `child` l'est ; la structure est initialisée à zéro.
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let job = Self(handle);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    std::ptr::addr_of!(limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                    || AssignProcessToJobObject(handle, child.as_raw_handle() as HANDLE) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: handle possédé, fermé une seule fois.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn protection_hote_active_par_defaut_sauf_choix_explicite() {
        const KEY: &str = "ORCHARNESS_MASK_HOST";
        let work = tempfile::tempdir().unwrap();
        for (requested, expected) in [(None, "1"), (Some("0"), "0"), (Some("1"), "1"), (Some(""), "1")] {
            let mut command = Command::new(work.path().join("missing-daemon"));
            command.env_remove(KEY);
            if let Some(value) = requested {
                command.env(KEY, value);
            }
            assert!(Daemon::start(&mut command, &work.path().join("test.log"), None).is_err());
            let actual = command.get_envs().find(|(k, _)| *k == KEY).and_then(|(_, v)| v);
            assert_eq!(actual, Some(std::ffi::OsStr::new(expected)));
        }
    }

    #[test]
    fn launch_errors_do_not_assume_a_specific_daemon() {
        let work = tempfile::tempdir().unwrap();
        let error = || {
            let mut command = Command::new(work.path().join("missing-daemon"));
            Daemon::start(&mut command, &work.path().join("test.log"), None).err().unwrap()
        };
        assert!(error().starts_with("Could not start the harness: "));
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert!(error().starts_with("Impossible de démarrer le harness : "));
        });
    }

    #[cfg(unix)]
    #[test]
    fn orcharness_must_confirm_its_protocol_before_subscribing() {
        let work = tempfile::tempdir().unwrap();
        let probe = |result: &str| {
            let script = format!(
                r#"read -r line
case "$line" in
    *harness_status*) printf '%s\n' '{{"id":1,{result}}}' ;;
    *) printf '%s\n' '{{"id":1,"error":"méthode inattendue"}}' ;;
esac
read -r end"#
            );
            let daemon = Daemon::start(
                Command::new("/bin/sh").arg("-c").arg(script),
                &work.path().join("test.log"),
                None,
            ).unwrap();
            let answer = daemon.answers(None, 4, Duration::from_secs(2));
            daemon.stop(Duration::from_secs(2));
            answer
        };
        assert!(probe(r#""result":{"rpcProtocol":4}"#).is_ok());
        assert!(probe(r#""result":{"rpcProtocol":2}"#).unwrap_err().contains("RPC 2"));
        assert!(probe(r#""result":{}"#).unwrap_err().contains("Missing or invalid daemon RPC protocol"));
        assert!(probe(r#""error":"unknown method""#).unwrap_err().contains("unknown method"));
    }

    #[test]
    fn a_daemon_that_ends_tells_the_subscriber() {
        let log = std::env::temp_dir().join(format!("inser-daemon-{}.log", std::process::id()));
        let (sent, received) = mpsc::channel();
        let events: Option<Subscriber> = Some(Box::new(move |event| {
            let _ = sent.send(event);
        }));
        // Un programme qui se termine aussitôt, sortie fermée sans un mot.
        #[cfg(windows)]
        let (program, args) = (Path::new("cmd"), ["/C".to_owned(), "exit".to_owned()]);
        #[cfg(not(windows))]
        let (program, args) = (Path::new("true"), [] as [String; 0]);
        let daemon = Daemon::start(Command::new(program).args(&args), &log, events).unwrap();
        let event = received.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(event, json!({ "type": "harnessLost" }));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while daemon.is_alive() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!daemon.is_alive());
        // Le code de sortie se lit sans attendre une fois le processus fini.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut code = daemon.exit_code();
        while code.is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            code = daemon.exit_code();
        }
        assert_eq!(code, Some(0));
        daemon.stop(Duration::from_secs(1));
        let _ = std::fs::remove_file(&log);
    }

    /// Un daemon qui ne lit plus son entrée : les appels n'y restent pas bloqués, l'arrêt
    /// non plus, et ceux en attente reçoivent une erreur une fois le daemon tué.
    #[cfg(windows)]
    #[test]
    fn a_daemon_that_reads_nothing_blocks_neither_calls_nor_stop() {
        let log =
            std::env::temp_dir().join(format!("inser-daemon-sourd-{}.log", std::process::id()));
        // Vivant une minute, sans jamais lire son entrée.
        let args = ["-n".to_owned(), "60".to_owned(), "127.0.0.1".to_owned()];
        let daemon = Arc::new(Daemon::start(Command::new("ping").args(&args), &log, None).unwrap());
        let big = Value::String("x".repeat(256 * 1024));
        let calls: Vec<_> = (0..3)
            .map(|_| {
                let (daemon, big) = (Arc::clone(&daemon), big.clone());
                std::thread::spawn(move || daemon.call("harness_status", big))
            })
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        let started = std::time::Instant::now();
        daemon.stop(Duration::from_secs(1));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        for call in calls {
            assert!(call.join().unwrap().is_err());
        }
        let _ = std::fs::remove_file(&log);
    }
}
