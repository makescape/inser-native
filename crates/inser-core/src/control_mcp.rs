//! US42 et US43 · « Contrôler Inser » en lecture seule par défaut, distinct du client MCP
//! qui consomme des outils tiers (`harness_mcp_*`, réglages « Serveurs MCP »).
//!
//! - Éteint au départ ; il ne vit que le temps de l'application ([`ControlMcp::shutdown`] tout
//!   retire : autorisations, curseurs, voies locales, flux).
//! - Une autorisation par client nommé : projets admis, catégories de lecture, durée. Elle est
//!   vérifiée à **chaque** requête, page comprise. Retirer un client ne touche aucune session.
//! - Trois outils de lecture (`list_projects`, `list_sessions`, `get_session_status`), filtrés
//!   avant pagination. Identifiants opaques propres à chaque client, curseurs gardés côté
//!   serveur et liés au client et à la version de son autorisation.
//! - Aucune entrée RPC générale, aucun chemin, titre, transcript, sortie ni variable : Inser ne
//!   publie qu'un [`ControlSnapshot`] réduit, en mémoire ([`ControlMcp::publish`]).
//! - Une autorisation supplémentaire par projet et par action permet au client de déposer
//!   une demande. Seul l’utilisateur peut la valider depuis le Board. Voir § actions-mcp.md.
//! - Journal local des refus, borné et sans arguments ([`ControlMcp::refusals`]).
//!
//! L'identité d'un client vient du canal ([`ControlMcp::channel`], [`ControlMcp::serve`],
//! [`ControlMcp::listen_unix`]), jamais du contenu d'un message. Voir `docs/controle-mcp.md`.

mod actions;
mod bridge;
mod model;
mod protocol;
mod transport;

#[cfg(test)]
mod tests;

pub use actions::{
    ActionKind, ActionRightView, Admission, DecideError, RequestId, RequestRefusal, RequestState, RequestView, RightError, Settlement,
    ACTION_LIMIT_MAX, PENDING_PER_CLIENT, REQUESTS_PER_CLIENT, REQUEST_KEY_MAX, REQUEST_LOG_CAP, REQUEST_TTL_MS, STATUS_TOOL, TEXT_MAX,
};
pub use model::*;
pub use protocol::{
    Channel, CURSOR_TTL_MS, INVALID_PARAMS, INVALID_REQUEST, MAX_LINE, METHOD_NOT_FOUND, NOT_INITIALIZED, PAGE_MAX, PARSE_ERROR,
    PROTOCOL_VERSIONS, UNAUTHORIZED,
};
pub use bridge::{
    bridge_command_line, bridge_config_json, bridge_program, launch_dir, run_bridge_command, BRIDGE_ARG, EXIT_CLOSED, EXIT_DONE, EXIT_UNAVAILABLE, EXIT_USAGE,
};
#[cfg(unix)]
pub use transport::{bridge_unix, BridgeEnd};
pub use transport::{default_endpoint_dir, CONNECTIONS_PER_CLIENT, SOCKET_PATH_MAX};

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use ring::hmac;
use ring::rand::{SecureRandom as _, SystemRandom};

/// Entrées gardées dans le journal des refus.
pub const REFUSAL_LOG_CAP: usize = 200;
/// Clients retirés dont le nom reste connu du journal (le temps de l'application).
const RETIRED_CAP: usize = 64;

pub(crate) struct Grant {
    pub(crate) id: ClientId,
    pub(crate) name: String,
    pub(crate) projects: BTreeSet<String>,
    pub(crate) categories: BTreeSet<Category>,
    created_at_ms: i64,
    expires_at_ms: Option<i64>,
    /// Change à chaque autorisation : un curseur d'une autre version ne sert plus.
    pub(crate) version: u64,
    reads: u64,
    refusals: u64,
    last_read_at_ms: Option<i64>,
    /// US43 · droits d'action par projet et action ; vides à l'autorisation.
    pub(crate) rights: BTreeMap<(String, ActionKind), actions::Right>,
}

impl Grant {
    fn expired(&self, now: i64) -> bool {
        self.expires_at_ms.is_some_and(|at| now >= at)
    }
}

/// Une page restante d'une liste de sessions, gardée côté serveur.
pub(crate) struct Cursor {
    pub(crate) client: ClientId,
    pub(crate) version: u64,
    /// Clés internes encore à rendre, figées à la première page (filtrées avant pagination).
    pub(crate) keys: Vec<String>,
    pub(crate) limit: usize,
    pub(crate) created_at_ms: i64,
}

pub(crate) struct Endpoint {
    pub(crate) path: PathBuf,
    pub(crate) task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct Inner {
    pub(crate) enabled: bool,
    /// Inser se ferme : plus rien ne se rallume.
    pub(crate) shut: bool,
    pub(crate) grants: Vec<Grant>,
    retired: VecDeque<(ClientId, String)>,
    next_version: u64,
    pub(crate) cursors: HashMap<String, Cursor>,
    refusals: VecDeque<RefusalEntry>,
    pub(crate) snapshot: ControlSnapshot,
    pub(crate) endpoints: HashMap<ClientId, Endpoint>,
    /// US43 · les demandes d'action et leurs reçus, bornés.
    pub(crate) requests: VecDeque<actions::ActionRequest>,
}

impl Inner {
    fn drop_client_state(&mut self, client: &ClientId) {
        self.cursors.retain(|_, c| &c.client != client);
        if let Some(ep) = self.endpoints.remove(client) {
            ep.task.abort();
            let _ = std::fs::remove_file(&ep.path);
        }
    }

    fn drop_all_endpoints(&mut self) {
        for (_, ep) in self.endpoints.drain() {
            ep.task.abort();
            let _ = std::fs::remove_file(&ep.path);
        }
    }
}

/// Le serveur de lecture d'Inser. Un seul par application (`Core::control_mcp`).
pub struct ControlMcp {
    pub(crate) inner: Mutex<Inner>,
    pub(crate) clock: Arc<dyn Clock>,
    key: hmac::Key,
    rng: SystemRandom,
    /// Avance à chaque extinction : les flux ouverts se ferment.
    pub(crate) closing: tokio::sync::watch::Sender<u64>,
    /// US43 · avance à chaque changement d'une demande ou d'un droit.
    pub(crate) changes: tokio::sync::watch::Sender<u64>,
}

impl Default for ControlMcp {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlMcp {
    /// Horloge du système, clé d'identifiants tirée au hasard pour cette exécution.
    pub fn new() -> Self {
        let rng = SystemRandom::new();
        let mut seed = [0u8; 32];
        // Sans aléa disponible, les identifiants restent opaques (HMAC) mais prévisibles d'une
        // exécution à l'autre ; ils ne donnent de toute façon aucun accès sans canal autorisé.
        let _ = rng.fill(&mut seed);
        Self::with_clock(Arc::new(SystemClock), seed)
    }

    /// Horloge et clé fournies : tests et fixtures.
    pub fn with_clock(clock: Arc<dyn Clock>, seed: [u8; 32]) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            clock,
            key: hmac::Key::new(hmac::HMAC_SHA256, &seed),
            rng: SystemRandom::new(),
            closing: tokio::sync::watch::Sender::new(0),
            changes: tokio::sync::watch::Sender::new(0),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn random_hex(&self, bytes: usize) -> String {
        let mut buf = vec![0u8; bytes];
        if self.rng.fill(&mut buf).is_err() {
            // Repli : dérivé de l'heure et d'un compteur, haché ; jamais réutilisé.
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tag = hmac::sign(&self.key, format!("fallback:{}:{n}", self.clock.now_ms()).as_bytes());
            buf.copy_from_slice(&tag.as_ref()[..bytes.min(32)]);
        }
        data_encoding::HEXLOWER.encode(&buf)
    }

    /// Identifiant opaque d'un objet pour un client : stable pendant l'exécution, propre au
    /// client (deux clients ne partagent aucun identifiant), non réversible.
    pub(crate) fn opaque(&self, client: &ClientId, kind: char, key: &str) -> String {
        let mut ctx = hmac::Context::with_key(&self.key);
        ctx.update(client.as_str().as_bytes());
        ctx.update(&[0x1f, kind as u8, 0x1f]);
        ctx.update(key.as_bytes());
        let tag = ctx.sign();
        format!("{kind}_{}", data_encoding::HEXLOWER.encode(&tag.as_ref()[..8]))
    }

    /// Deux voies du même client peuvent observer des tours différents. Le client
    /// rend la preuve de sa propre lecture, sans recevoir les clés ni le journal.
    fn stop_observation(&self, inner: &Inner, grant: usize, s: &SessionRecord) -> Option<(ObservedTurn, String)> {
        let g = &inner.grants[grant];
        let right = g.rights.get(&(s.project.clone(), ActionKind::StopTurn))?;
        let profile = inner.snapshot.profile.as_deref().filter(|p| inner.snapshot.complete && !p.is_empty())?;
        let turn = s.observed_stop()?;
        let mut ctx = hmac::Context::with_key(&self.key);
        ctx.update(b"stop_turn\0");
        for field in [g.id.as_str(), profile, &s.project, &s.key] {
            ctx.update(&(field.len() as u64).to_be_bytes());
            ctx.update(field.as_bytes());
        }
        ctx.update(&right.revision.to_be_bytes());
        ctx.update(&turn.generation.to_be_bytes());
        ctx.update(&turn.created_seq.to_be_bytes());
        ctx.update(&turn.created_ms.to_be_bytes());
        ctx.update(&turn.turn.to_be_bytes());
        ctx.update(&turn.started_seq.to_be_bytes());
        Some((turn, data_encoding::HEXLOWER.encode(ctx.sign().as_ref())))
    }

    /// L'heure du serveur (expirations, journal) : celle que les réglages affichent.
    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    // ---------- marche, arrêt ----------

    pub fn enabled(&self) -> bool {
        let inner = self.lock();
        inner.enabled && !inner.shut
    }

    /// Les seuls projets dont le bureau a besoin de lire les débuts de tour pour
    /// le contrôle MCP. Un droit au plafond peut avoir un arrêt déjà approuvé.
    pub fn stop_projects(&self) -> BTreeSet<String> {
        let now = self.clock.now_ms();
        let inner = self.lock();
        if !inner.enabled || inner.shut {
            return BTreeSet::new();
        }
        inner.grants.iter().filter(|g| !g.expired(now) && g.categories.contains(&Category::Sessions))
            .flat_map(|g| g.rights.keys())
            .filter(|(_, action)| *action == ActionKind::StopTurn)
            .map(|(project, _)| project.clone())
            .collect()
    }

    /// Allume ou éteint le serveur. Éteindre ferme les flux, retire les voies locales et
    /// invalide les curseurs ; les autorisations restent, inactives. Les sessions d'Inser ne
    /// sont jamais touchées. Une organisation peut l'interdire : il reste alors éteint
    /// ([`crate::policy::remote`] dit pourquoi).
    pub fn set_enabled(&self, on: bool) {
        let on = on && crate::policy::remote().is_ok();
        let mut inner = self.lock();
        if inner.shut {
            return;
        }
        let starting = on && !inner.enabled;
        inner.enabled = on;
        if !on {
            inner.cursors.clear();
            inner.drop_all_endpoints();
            // US43 · rien de ce qui attend ne sera admis serveur éteint.
            inner.withdraw(RequestRefusal::ServerOff, |_| true);
            drop(inner);
            self.closing.send_modify(|g| *g += 1);
            self.notify_requests();
        } else if starting {
            drop(inner);
            self.notify_requests();
        }
    }

    /// Fermeture d'Inser : plus aucune autorisation, voie, curseur ni flux. Plusieurs appels
    /// sont sans danger.
    pub fn shutdown(&self) {
        self.clear_profile(true);
    }

    /// Ne pas transmettre les demandes, leur texte ou leur provenance au profil suivant.
    /// Vider tous les états sous un même verrou avant la publication suivante.
    pub fn forget_profile(&self) {
        self.clear_profile(false);
    }

    fn clear_profile(&self, shutdown: bool) {
        let mut inner = self.lock();
        inner.shut |= shutdown;
        inner.enabled = false;
        inner.snapshot = ControlSnapshot::default();
        inner.refusals.clear();
        inner.grants.clear();
        inner.retired.clear();
        inner.cursors.clear();
        inner.requests.clear();
        inner.drop_all_endpoints();
        drop(inner);
        self.closing.send_modify(|g| *g += 1);
        self.notify_requests();
    }

    // ---------- données publiées par Inser ----------

    /// Remplace ce que le serveur peut lire. Les noms de projet sont réduits à leur dernier
    /// segment, sans caractère de contrôle, 64 caractères au plus.
    pub fn publish(&self, mut snapshot: ControlSnapshot) {
        for p in &mut snapshot.projects {
            p.label = project_label(&p.label);
        }
        self.lock().snapshot = snapshot;
    }

    /// Ce qui est publié (tel que réduit).
    pub fn published(&self) -> ControlSnapshot {
        self.lock().snapshot.clone()
    }

    // ---------- autorisations ----------

    pub fn grant(&self, req: GrantRequest) -> Result<ClientId, GrantError> {
        let now = self.clock.now_ms();
        let mut inner = self.lock();
        if inner.shut {
            return Err(GrantError::Closed);
        }
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(GrantError::EmptyName);
        }
        if name.chars().count() > NAME_MAX || name.chars().any(char::is_control) {
            return Err(GrantError::NameTooLong);
        }
        if inner.grants.iter().any(|g| g.name.to_lowercase() == name.to_lowercase()) {
            return Err(GrantError::DuplicateName);
        }
        if req.projects.is_empty() {
            return Err(GrantError::NoProject);
        }
        if !req.projects.iter().all(|k| inner.snapshot.projects.iter().any(|p| &p.key == k)) {
            return Err(GrantError::UnknownProject);
        }
        if req.categories.is_empty() {
            return Err(GrantError::NoCategory);
        }
        let expires_at_ms = match req.duration {
            GrantDuration::UntilClose => None,
            GrantDuration::Minutes(m) if (1..=MAX_GRANT_MINUTES).contains(&m) => Some(now + i64::from(m) * 60_000),
            GrantDuration::Minutes(_) => return Err(GrantError::InvalidDuration),
        };
        inner.next_version += 1;
        let version = inner.next_version;
        let id = ClientId::from_raw(&format!("x_{}", self.random_hex(16)));
        inner.grants.push(Grant {
            id: id.clone(),
            name,
            projects: req.projects,
            categories: req.categories,
            created_at_ms: now,
            expires_at_ms,
            version,
            reads: 0,
            refusals: 0,
            last_read_at_ms: None,
            rights: BTreeMap::new(),
        });
        Ok(id)
    }

    /// Retire un client : ses curseurs et sa voie disparaissent, ses flux ouverts n'obtiennent
    /// plus que des refus. `false` s'il n'était pas autorisé.
    pub fn revoke(&self, client: &ClientId) -> bool {
        let mut inner = self.lock();
        let Some(i) = inner.grants.iter().position(|g| &g.id == client) else { return false };
        let grant = inner.grants.remove(i);
        if inner.retired.len() >= RETIRED_CAP {
            inner.retired.pop_front();
        }
        inner.retired.push_back((grant.id, grant.name));
        inner.drop_client_state(client);
        // US43 · ses demandes en attente ou approuvées non admises expirent ; leurs reçus
        // restent consultables sur le bureau.
        inner.withdraw(RequestRefusal::Revoked, |r| &r.client == client);
        drop(inner);
        // Les flux ouverts du client revérifient leur autorisation et se ferment.
        self.closing.send_modify(|g| *g += 1);
        self.notify_requests();
        true
    }

    /// Les clients autorisés, dans l'ordre d'autorisation.
    pub fn clients(&self) -> Vec<ClientView> {
        let now = self.clock.now_ms();
        let inner = self.lock();
        inner
            .grants
            .iter()
            .map(|g| ClientView {
                id: g.id.clone(),
                name: g.name.clone(),
                projects: g.projects.iter().cloned().collect(),
                categories: g.categories.iter().copied().collect(),
                created_at_ms: g.created_at_ms,
                expires_at_ms: g.expires_at_ms,
                status: if g.expired(now) { ClientStatus::Expired } else { ClientStatus::Active },
                reads: g.reads,
                refusals: g.refusals,
                last_read_at_ms: g.last_read_at_ms,
                endpoint: inner.endpoints.get(&g.id).map(|e| e.path.clone()),
                rights: g
                    .rights
                    .iter()
                    .map(|((project, action), r)| ActionRightView { project: project.clone(), action: *action, limit: r.limit, used: r.used })
                    .collect(),
            })
            .collect()
    }

    /// Les projets publiés, pour choisir le périmètre d'un client (réglages, locaux).
    pub fn projects(&self) -> Vec<ProjectRecord> {
        self.lock().snapshot.projects.clone()
    }

    /// Le journal local des refus, du plus ancien au plus récent.
    pub fn refusals(&self) -> Vec<RefusalEntry> {
        self.lock().refusals.iter().cloned().collect()
    }

    pub fn clear_refusals(&self) {
        self.lock().refusals.clear();
    }

    // ---------- vérification à chaque requête ----------

    /// L'index de l'autorisation valide du client, ou la raison du refus.
    pub(crate) fn authorize(&self, inner: &mut Inner, client: &ClientId, now: i64) -> Result<usize, RefusalReason> {
        if inner.shut || !inner.enabled {
            return Err(RefusalReason::ServerOff);
        }
        let Some(i) = inner.grants.iter().position(|g| &g.id == client) else {
            return Err(if inner.retired.iter().any(|(id, _)| id == client) { RefusalReason::Revoked } else { RefusalReason::UnknownClient });
        };
        if inner.grants[i].expired(now) {
            inner.drop_client_state(client);
            return Err(RefusalReason::Expired);
        }
        Ok(i)
    }

    pub(crate) fn client_active(&self, client: &ClientId) -> bool {
        let now = self.clock.now_ms();
        let mut inner = self.lock();
        self.authorize(&mut inner, client, now).is_ok()
    }

    /// Consigne un refus hors d'une demande (connexion refusée sur une voie).
    pub(crate) fn note_refusal(&self, client: &ClientId, reason: RefusalReason) {
        let now = self.clock.now_ms();
        let mut inner = self.lock();
        Self::refuse(&mut inner, now, client, None, reason);
    }

    pub(crate) fn note_read(inner: &mut Inner, grant: usize, now: i64) {
        let g = &mut inner.grants[grant];
        g.reads += 1;
        g.last_read_at_ms = Some(now);
    }

    /// Consigne un refus : nom local du client, outil connu, raison. Rien d'autre.
    pub(crate) fn refuse(inner: &mut Inner, now: i64, client: &ClientId, tool: Option<&'static str>, reason: RefusalReason) {
        let name = match inner.grants.iter_mut().find(|g| &g.id == client) {
            Some(g) => {
                g.refusals += 1;
                g.name.clone()
            }
            None => inner.retired.iter().find(|(id, _)| id == client).map(|(_, n)| n.clone()).unwrap_or_default(),
        };
        if inner.refusals.len() >= REFUSAL_LOG_CAP {
            inner.refusals.pop_front();
        }
        inner.refusals.push_back(RefusalEntry { at_ms: now, client: name, tool, reason });
    }
}

impl Drop for ControlMcp {
    fn drop(&mut self) {
        self.lock().drop_all_endpoints();
    }
}

/// Le nom montré d'un projet : dernier segment, sans contrôle, 64 caractères au plus.
pub(crate) fn project_label(label: &str) -> String {
    let last = label.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last.chars().filter(|c| !c.is_control()).take(NAME_MAX).collect();
    let clean = clean.trim().to_string();
    if clean.is_empty() { "project".into() } else { clean }
}
