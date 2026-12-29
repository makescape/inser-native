//! Le côté appareil d'`inser.attach/1` : un autre poste ou le client Web dédié.
//!
//! Règles tenues ici, quel que soit le transport :
//! - chaque hôte est rattaché explicitement et désigné par son identifiant stable, jamais par son
//!   libellé ; aucune commande n'est reportée sur un autre hôte ni sur le poste local ;
//! - l'autorisation (`hello`) est relue avant chaque mutation et à chaque synchronisation ;
//! - un fil se suit par curseur ; un trou, une autre époque ou une page incohérente imposent un
//!   instantané avant tout nouvel événement ;
//! - rien n'est mis en file : hors ligne, incompatible ou sans droit, l'envoi est refusé et le
//!   texte reste à l'appelant ;
//! - une réponse perdue laisse un seul effet incertain, rapproché par reçu, jamais renvoyé ;
//! - révocation, nouveau propriétaire ou échéance purgent les données de l'hôte.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    Call, ClientKind, Code, Command, Cursor, Decision, Failure, Operation, Receipt, Reply, SessionView, Target,
    Timeline, Transport, Welcome, CONTRACT, LIMITS,
};
use crate::harness::mobile::{Applied, RequestState};
use crate::i18n::tr;

/// Pages lues au plus par fil et par synchronisation ; la suite vient à la suivante.
pub const MAX_PAGES: usize = 20;

/// L'état d'un hôte rattaché, tel que l'appareil le connaît.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// Hôte jamais rattaché sur cet appareil.
    Unknown,
    /// Rattaché, jamais lu.
    Pending,
    Online,
    Offline,
    Incompatible,
    /// Aucun transport de rattachement dans cette version.
    Unavailable,
    /// Association absente ou d'un autre propriétaire : données purgées.
    Unpaired,
    Expired,
    Revoked,
}

impl LinkState {
    /// Plus aucun appel tant que le propriétaire n'a pas associé l'appareil à nouveau.
    pub fn closed(self) -> bool {
        matches!(self, Self::Unpaired | Self::Expired | Self::Revoked)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => tr("Not attached", "Non rattaché"),
            Self::Pending => tr("Not read yet", "Pas encore lu"),
            Self::Online => tr("Online", "En ligne"),
            Self::Offline => tr("Offline", "Hors ligne"),
            Self::Incompatible => tr("Incompatible version", "Version incompatible"),
            Self::Unavailable => tr("Unavailable in this build", "Indisponible dans cette version"),
            Self::Unpaired => tr("Not paired", "Non associé"),
            Self::Expired => tr("Access expired", "Accès expiré"),
            Self::Revoked => tr("Access revoked", "Accès retiré"),
        }
    }
}

/// Pourquoi une action n'est pas partie. Le texte reste toujours à l'appelant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    Link(LinkState),
    Operation(Operation),
    Refused(Code),
    /// Une mutation attend son reçu : rien d'autre ne part vers cet hôte.
    Uncertain,
    /// Texte vide.
    Empty,
}

impl Blocked {
    pub fn explain(self) -> String {
        match self {
            Self::Link(state) => match state {
                LinkState::Offline => Code::HostOffline.explain().into(),
                LinkState::Incompatible => Code::ContractIncompatible.explain().into(),
                LinkState::Unavailable => Code::TransportUnavailable.explain().into(),
                LinkState::Unpaired => Code::NotPaired.explain().into(),
                LinkState::Expired => Code::GrantExpired.explain().into(),
                LinkState::Revoked => Code::Revoked.explain().into(),
                LinkState::Unknown | LinkState::Pending | LinkState::Online => {
                    tr("This host is not attached on this device.", "Cet hôte n'est pas rattaché sur cet appareil.").into()
                }
            },
            Self::Operation(op) => crate::tr_format!(
                "Not allowed on this host: {}. Your text stays here.",
                "Non autorisé sur cet hôte : {}. Ton texte reste ici.",
                op.label()
            ),
            Self::Refused(code) => code.explain().into(),
            Self::Uncertain => tr(
                "The last action may or may not have reached the host. Check its receipt before anything else; it was not resent.",
                "La dernière action a peut-être atteint l'hôte. Vérifie son reçu avant toute autre action ; elle n'a pas été renvoyée.",
            )
            .into(),
            Self::Empty => tr("Nothing to send.", "Rien à envoyer.").into(),
        }
    }
}

/// La mutation dont la réponse a été perdue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub key: String,
    pub operation: Operation,
    /// Vide pour une création : l'identifiant vient du reçu.
    pub session_id: String,
    pub since_ms: i64,
    grant: (u64, u32),
    profile: String,
    project: String,
    turn: u32,
    request: Option<(String, u32, Decision)>,
    fingerprint: String,
}

impl Pending {
    fn same_scope(&self, w: &Welcome) -> bool {
        self.grant == (w.owner_generation, w.grant_version)
            && self.profile == w.profile
            && w.projects.contains(&self.project)
            && w.allows(self.operation)
    }

    fn confirms(&self, w: &Welcome, r: &Receipt) -> bool {
        self.same_scope(w)
            && self.key == r.key
            && self.operation == r.operation
            && w.host.id == r.host_id
            && w.device == r.device
            && w.client == r.client
            && w.account == r.account
            && self.grant == (r.owner_generation, r.grant_version)
            && self.profile == r.profile
            && self.project == r.project_id
            && self.fingerprint == r.command_sha256
            && super::valid_id(&r.session_id)
            && (self.session_id.is_empty() || r.session_id == self.session_id)
            && self.turn == r.turn
            && r.at_ms < w.expires_at_ms
            && r.request_id.as_ref() == self.request.as_ref().map(|q| &q.0)
            && r.revision == self.request.as_ref().map(|q| q.1)
            && r.decision == self.request.as_ref().map(|q| q.2)
    }
}

/// Un message prêt à partir, tel que l'utilisateur l'a préparé.
#[derive(Debug, Clone, Copy)]
pub struct Draft<'a> {
    pub session: &'a str,
    pub text: &'a str,
    /// Clé d'idempotence stable pour ce brouillon.
    pub key: &'a str,
    /// Le tour lu ; `None` : le dernier tour connu de l'appareil.
    pub turn: Option<u32>,
    /// `(génération, version d'autorisation)` lues ; `None` : la dernière relecture.
    pub grant: Option<(u64, u32)>,
}

/// Ce qu'un appareil garde d'un hôte rattaché. Rien n'est partagé entre deux hôtes.
#[derive(Debug, Clone)]
pub struct Remote {
    host_id: String,
    label: String,
    state: LinkState,
    last_code: Option<Code>,
    last_sync_ms: Option<i64>,
    welcome: Option<Welcome>,
    sessions: Vec<SessionView>,
    timelines: BTreeMap<String, Timeline>,
    uncertain: Option<Pending>,
}

impl Remote {
    fn new(host_id: &str, label: &str) -> Self {
        Self {
            host_id: host_id.into(),
            label: label.into(),
            state: LinkState::Pending,
            last_code: None,
            last_sync_ms: None,
            welcome: None,
            sessions: Vec::new(),
            timelines: BTreeMap::new(),
            uncertain: None,
        }
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    /// Le libellé affiché ; deux hôtes peuvent le partager, jamais leur identifiant.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn state(&self) -> LinkState {
        self.state
    }

    pub fn last_code(&self) -> Option<Code> {
        self.last_code
    }

    pub fn last_sync_ms(&self) -> Option<i64> {
        self.last_sync_ms
    }

    pub fn welcome(&self) -> Option<&Welcome> {
        self.welcome.as_ref()
    }

    pub fn sessions(&self) -> &[SessionView] {
        &self.sessions
    }

    pub fn timeline(&self, session: &str) -> Option<&Timeline> {
        self.timelines.get(session)
    }

    pub fn uncertain(&self) -> Option<&Pending> {
        self.uncertain.as_ref()
    }

    /// Le dernier tour montré ici : celui du fil suivi, sinon celui de la liste des sessions.
    pub fn shown_turn(&self, session: &str) -> Option<u32> {
        let read = self.timelines.get(session).and_then(|t| t.events().iter().filter_map(|e| e.turn).max());
        read.or_else(|| self.sessions.iter().find(|s| s.session_id == session).map(|s| s.turn))
    }

    /// Envoyer est-il possible maintenant, d'après la dernière lecture ?
    pub fn can(&self, operation: Operation) -> bool {
        self.state == LinkState::Online
            && self.uncertain.is_none()
            && self.welcome.as_ref().is_some_and(|w| w.allows(operation))
    }

    /// Les données privées de l'hôte sont effacées ; l'effet incertain reste visible.
    fn purge(&mut self, state: LinkState) {
        self.state = state;
        self.welcome = None;
        self.sessions.clear();
        self.timelines.clear();
    }
}

/// Un appareil : son identité authentifiée et ses hôtes rattachés.
#[derive(Debug, Clone)]
pub struct Desk {
    device: String,
    account: String,
    /// Le compte de cet appareil chez un hôte d'un autre ordinateur : celui qu'il y ouvre et que cet
    /// hôte atteste. Absent : le compte d'ici.
    accounts: BTreeMap<String, String>,
    client: ClientKind,
    remotes: BTreeMap<String, Remote>,
    keys: u64,
    /// Propre à chaque lancement d'un client durable : deux lancements ne partagent aucune clé.
    run: String,
}

type Exchange = Result<Result<Reply, super::Refusal>, Failure>;

impl Desk {
    pub fn new(device: &str, account: &str, client: ClientKind) -> Self {
        Self {
            device: device.into(),
            account: account.into(),
            accounts: BTreeMap::new(),
            client,
            remotes: BTreeMap::new(),
            keys: 0,
            run: String::new(),
        }
    }

    /// Un nom de lancement aléatoire, ajouté à chaque clé d'idempotence.
    pub fn with_run(mut self, run: &str) -> Self {
        self.run = run.into();
        self
    }

    /// Retrouve un hôte gardé par un client durable. Aucune donnée privée n'est rendue : le cache
    /// se relit depuis l'hôte, l'effet incertain et une association refermée restent.
    pub fn restore(&mut self, host_id: &str, label: &str, last_sync_ms: Option<i64>, uncertain: Option<Pending>, closed: Option<Code>) {
        if !super::valid_id(host_id) {
            return;
        }
        let mut remote = Remote::new(host_id, label);
        remote.last_sync_ms = last_sync_ms;
        remote.uncertain = uncertain;
        self.remotes.insert(host_id.into(), remote);
        if let Some(code) = closed {
            self.refused(host_id, code);
        }
    }

    /// L'utilisateur a relu le fil sur l'hôte et lève lui-même un effet que l'hôte ne peut plus
    /// attester. Rien n'est renvoyé. Jamais appelé sans ce geste.
    pub fn verified(&mut self, host_id: &str) -> Option<Pending> {
        self.remotes.get_mut(host_id)?.uncertain.take()
    }

    /// Sous quel compte `host_id` connaît cet appareil ; `None` : celui d'ici. L'hôte le tire de la
    /// connexion : le dire ici ne donne aucun droit, et permet seulement de vérifier ses réponses.
    pub fn known_as(&mut self, host_id: &str, account: Option<&str>) {
        match account {
            Some(account) => self.accounts.insert(host_id.into(), account.into()),
            None => self.accounts.remove(host_id),
        };
    }

    pub(super) fn account_on(&self, host_id: &str) -> &str {
        self.accounts.get(host_id).unwrap_or(&self.account)
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn client(&self) -> ClientKind {
        self.client
    }

    /// Rattache explicitement un hôte. Sans effet s'il l'est déjà, sauf après une association
    /// refermée (retrait, échéance, nouveau propriétaire) : il repart de zéro.
    pub fn attach(&mut self, host_id: &str, label: &str) {
        if !super::valid_id(host_id) {
            return;
        }
        let fresh = self.remotes.get(host_id).is_none_or(|r| r.state.closed());
        if fresh {
            let uncertain = self.remotes.remove(host_id).and_then(|r| r.uncertain);
            let mut remote = Remote::new(host_id, label);
            remote.uncertain = uncertain;
            self.remotes.insert(host_id.into(), remote);
        }
    }

    /// Oublie un hôte et tout ce qui en vient.
    pub fn detach(&mut self, host_id: &str) -> bool {
        self.accounts.remove(host_id);
        self.remotes.remove(host_id).is_some()
    }

    pub fn remote(&self, host_id: &str) -> Option<&Remote> {
        self.remotes.get(host_id)
    }

    pub fn remotes(&self) -> impl Iterator<Item = &Remote> {
        self.remotes.values()
    }

    fn call(&self, host_id: &str, command: Command) -> Call {
        let (owner_generation, grant_version) = self
            .remotes
            .get(host_id)
            .and_then(|r| r.welcome.as_ref())
            .map_or((0, 0), |w| (w.owner_generation, w.grant_version));
        Call {
            contract: CONTRACT.into(),
            device: self.device.clone(),
            account: self.account_on(host_id).into(),
            client: self.client,
            target: Target {
                host_id: host_id.into(),
                owner_generation,
                grant_version,
            },
            command,
        }
    }

    fn remote_mut(&mut self, host_id: &str) -> &mut Remote {
        self.remotes.get_mut(host_id).expect("hôte rattaché")
    }

    fn failed(&mut self, host_id: &str, failure: Failure) -> Code {
        let remote = self.remote_mut(host_id);
        let (state, code) = match failure {
            Failure::Unreachable | Failure::Lost => (LinkState::Offline, Code::HostOffline),
            Failure::NoTransport => (LinkState::Unavailable, Code::TransportUnavailable),
        };
        remote.state = state;
        remote.last_code = Some(code);
        code
    }

    /// Applique un refus de l'hôte à l'état local ; rend le code.
    pub(super) fn refused(&mut self, host_id: &str, code: Code) -> Code {
        let remote = self.remote_mut(host_id);
        remote.last_code = Some(code);
        match code {
            Code::Revoked => remote.purge(LinkState::Revoked),
            Code::GenerationChanged | Code::NotPaired => remote.purge(LinkState::Unpaired),
            Code::GrantExpired => remote.purge(LinkState::Expired),
            Code::ContractIncompatible | Code::WrongHost | Code::Unknown => remote.state = LinkState::Incompatible,
            // Les droits ont changé : relire `hello` avant toute action.
            Code::GrantChanged => remote.purge(LinkState::Pending),
            Code::MoreEvents => remote.state = LinkState::Pending,
            _ => {}
        }
        code
    }

    fn blocked(&self, host_id: &str, code: Code) -> Blocked {
        match self.remotes.get(host_id).map(|r| r.state) {
            Some(LinkState::Online) | None => Blocked::Refused(code),
            Some(state) => Blocked::Link(state),
        }
    }

    /// Relit l'autorisation. Un changement de droits ou de propriétaire efface les fils suivis :
    /// ils seront relus depuis un instantané dans le nouveau périmètre.
    fn refresh(&mut self, t: &mut dyn Transport, host_id: &str) -> Result<Welcome, Code> {
        let remote = self.remotes.get(host_id).ok_or(Code::NotPaired)?;
        if remote.state.closed() {
            return Err(remote.last_code.unwrap_or(Code::NotPaired));
        }
        match t.call(&self.call(host_id, Command::Hello)) {
            Err(failure) => Err(self.failed(host_id, failure)),
            Ok(Err(refusal)) => Err(self.refused(host_id, refusal.code)),
            Ok(Ok(Reply::Welcome(w)))
                if w.contract == CONTRACT
                    && w.host.id == host_id
                    && w.device == self.device
                    && w.account == self.account_on(host_id)
                    && w.client == self.client
                    && super::valid_id(&w.profile)
                    && w.owner_generation > 0
                    && w.grant_version > 0
                    && w.limits == LIMITS
                    && !w.projects.is_empty()
                    && w.projects.iter().all(|p| super::valid_id(p))
                    && w.operations
                        .iter()
                        .all(|op| w.offered.contains(op) && op.requires().iter().all(|r| w.operations.contains(r))) =>
            {
                let remote = self.remote_mut(host_id);
                if let Some(old) = remote.welcome.as_ref() {
                    if w.owner_generation != old.owner_generation || w.profile != old.profile {
                        return Err(self.refused(host_id, Code::GenerationChanged));
                    }
                    if w.grant_version < old.grant_version
                        || (w.grant_version == old.grant_version
                            && (w.projects != old.projects || w.expires_at_ms != old.expires_at_ms))
                    {
                        return Err(self.refused(host_id, Code::ContractIncompatible));
                    }
                }
                let changed = remote.welcome.as_ref().is_some_and(|old| {
                    (old.owner_generation, old.grant_version, &old.projects, &old.operations)
                        != (w.owner_generation, w.grant_version, &w.projects, &w.operations)
                });
                if changed {
                    remote.sessions.clear();
                    remote.timelines.clear();
                }
                // Le libellé suit l'hôte : un profil protégé depuis ne laisse pas son ancien nom ici.
                if super::valid_id(&w.host.label) {
                    remote.label.clone_from(&w.host.label);
                }
                remote.welcome = Some(w.clone());
                remote.state = LinkState::Online;
                remote.last_code = None;
                Ok(w)
            }
            Ok(Ok(_)) => Err(self.refused(host_id, Code::WrongHost)),
        }
    }

    /// Relit l'hôte : autorisation, sessions accordées, puis chaque fil demandé par curseur.
    /// En cas d'échec, l'état et la dernière synchronisation restent lisibles.
    pub fn sync(&mut self, t: &mut dyn Transport, host_id: &str, sessions: &[&str], now_ms: i64) -> Result<(), Code> {
        let welcome = self.refresh(t, host_id)?;
        if welcome.allows(Operation::SessionsRead) {
            match t.call(&self.call(host_id, Command::Sessions)) {
                Err(failure) => return Err(self.failed(host_id, failure)),
                Ok(Err(refusal)) => return Err(self.refused(host_id, refusal.code)),
                Ok(Ok(Reply::Sessions(list))) if list.host.id == host_id => {
                    let remote = self.remote_mut(host_id);
                    let mut listed = BTreeMap::new();
                    for entry in &list.sessions {
                        if entry.host_id != host_id
                            || !welcome.projects.contains(&entry.project_id)
                            || !super::valid_id(&entry.session_id)
                            || listed
                                .insert(entry.session_id.as_str(), entry.project_id.as_str())
                                .is_some()
                        {
                            remote.sessions.clear();
                            remote.timelines.clear();
                            return Err(self.refused(host_id, Code::ContractIncompatible));
                        }
                    }
                    // Ne réutiliser aucun curseur si l’identifiant change de projet.
                    remote.timelines.retain(|id, _| {
                        remote.sessions.iter().any(|old| {
                            old.session_id == *id && listed.get(id.as_str()) == Some(&old.project_id.as_str())
                        })
                    });
                    remote.sessions = list.sessions;
                }
                Ok(Ok(_)) => return Err(self.refused(host_id, Code::WrongHost)),
            }
        } else {
            let remote = self.remote_mut(host_id);
            remote.sessions.clear();
            remote.timelines.clear();
        }
        for &session in sessions {
            let listed = self.remotes[host_id].sessions.iter().any(|s| s.session_id == session);
            if !listed || !welcome.allows(Operation::ThreadRead) {
                self.remote_mut(host_id).timelines.remove(session);
                continue;
            }
            self.follow(t, host_id, session)?;
        }
        let remote = self.remote_mut(host_id);
        remote.state = LinkState::Online;
        remote.last_sync_ms = Some(now_ms);
        Ok(())
    }

    /// Reprend un fil par curseur, ou depuis un instantané s'il n'y a pas de curseur ou un trou.
    fn follow(&mut self, t: &mut dyn Transport, host_id: &str, session: &str) -> Result<(), Code> {
        for _ in 0..MAX_PAGES {
            let cursor: Option<Cursor> = self.remotes[host_id]
                .timelines
                .get(session)
                .and_then(|tl| tl.cursor().cloned());
            let Some(after) = cursor else {
                return self.snapshot(t, host_id, session);
            };
            let command = Command::Events {
                session: session.into(),
                after,
                limit: u64::from(LIMITS.events_per_page),
            };
            match t.call(&self.call(host_id, command)) {
                Err(failure) => return Err(self.failed(host_id, failure)),
                Ok(Err(refusal)) if refusal.code == Code::CursorGap => return self.snapshot(t, host_id, session),
                Ok(Err(refusal)) if matches!(refusal.code, Code::NotFound | Code::OperationMissing) => {
                    self.remote_mut(host_id).timelines.remove(session);
                    return Ok(());
                }
                Ok(Err(refusal)) => return Err(self.refused(host_id, refusal.code)),
                Ok(Ok(Reply::Page(page))) => {
                    let more = page.more;
                    let timeline = self
                        .remote_mut(host_id)
                        .timelines
                        .entry(session.into())
                        .or_insert_with(|| Timeline::new(host_id, session));
                    match timeline.apply_page(&page) {
                        Applied::Applied { .. } if more => continue,
                        Applied::Applied { .. } | Applied::Replaced => return Ok(()),
                        Applied::NeedSnapshot => return self.snapshot(t, host_id, session),
                        Applied::OtherSource => return Err(self.refused(host_id, Code::WrongHost)),
                    }
                }
                Ok(Ok(_)) => return Err(self.refused(host_id, Code::WrongHost)),
            }
        }
        Err(self.refused(host_id, Code::MoreEvents))
    }

    fn snapshot(&mut self, t: &mut dyn Transport, host_id: &str, session: &str) -> Result<(), Code> {
        match t.call(&self.call(
            host_id,
            Command::Snapshot {
                session: session.into(),
            },
        )) {
            Err(failure) => Err(self.failed(host_id, failure)),
            Ok(Err(refusal)) if matches!(refusal.code, Code::NotFound | Code::OperationMissing) => {
                self.remote_mut(host_id).timelines.remove(session);
                Ok(())
            }
            Ok(Err(refusal)) => Err(self.refused(host_id, refusal.code)),
            Ok(Ok(Reply::Snapshot(snapshot))) => {
                if !self.remotes[host_id]
                    .sessions
                    .iter()
                    .any(|v| v.session_id == session && v.project_id == snapshot.project_id)
                {
                    self.remote_mut(host_id).timelines.remove(session);
                    return Err(self.refused(host_id, Code::ContractIncompatible));
                }
                let timelines = &mut self.remote_mut(host_id).timelines;
                let timeline = timelines
                    .entry(session.into())
                    .or_insert_with(|| Timeline::new(host_id, session));
                match timeline.apply_snapshot(&snapshot) {
                    Applied::Replaced => Ok(()),
                    Applied::OtherSource => Err(self.refused(host_id, Code::WrongHost)),
                    // Instantané plus ancien ou incohérent : rien n'est montré plutôt qu'un trou.
                    _ => {
                        self.remote_mut(host_id).timelines.remove(session);
                        Err(self.refused(host_id, Code::ContractIncompatible))
                    }
                }
            }
            Ok(Ok(_)) => Err(self.refused(host_id, Code::WrongHost)),
        }
    }

    /// Avant une mutation : hôte rattaché, aucun effet incertain, association ouverte, droits
    /// relus, opération accordée.
    fn before_write(&mut self, t: &mut dyn Transport, host_id: &str, op: Operation) -> Result<Welcome, Blocked> {
        let remote = self.remotes.get(host_id).ok_or(Blocked::Link(LinkState::Unknown))?;
        if remote.uncertain.is_some() {
            return Err(Blocked::Uncertain);
        }
        if remote.state.closed() {
            return Err(Blocked::Link(remote.state));
        }
        if remote.last_code == Some(Code::MoreEvents) {
            return Err(Blocked::Refused(Code::MoreEvents));
        }
        let previous = remote.welcome.as_ref().map(|w| (w.owner_generation, w.grant_version));
        let welcome = self.refresh(t, host_id).map_err(|code| self.blocked(host_id, code))?;
        if previous.is_some_and(|scope| scope != (welcome.owner_generation, welcome.grant_version)) {
            return Err(Blocked::Refused(Code::GrantChanged));
        }
        if !welcome.allows(op) {
            return Err(Blocked::Operation(op));
        }
        Ok(welcome)
    }

    fn next_key(&mut self, now_ms: i64) -> String {
        self.keys += 1;
        if self.run.is_empty() {
            return format!("{}:{now_ms}:{}", self.device, self.keys);
        }
        format!("{}:{}:{now_ms}:{}", self.device, self.run, self.keys)
    }

    fn write(
        &mut self,
        t: &mut dyn Transport,
        host_id: &str,
        now_ms: i64,
        command: Command,
    ) -> Result<Receipt, Blocked> {
        let invalid = Blocked::Refused(Code::InvalidParams);
        if !command.bounded() {
            return Err(invalid);
        }
        let remote = &self.remotes[host_id];
        let w = remote.welcome.as_ref().ok_or(Blocked::Refused(Code::NotPaired))?;
        let listed = |id: &str| {
            remote
                .sessions
                .iter()
                .find(|s| s.session_id == id)
                .ok_or(Blocked::Refused(Code::NotFound))
        };
        let (project, session_id, turn, request) = match &command {
            Command::Send { session, turn, .. } => (
                listed(session)?.project_id.clone(),
                session.clone(),
                turn.checked_add(1).ok_or(invalid)?,
                None,
            ),
            Command::Decide {
                session,
                request,
                revision,
                decision,
                ..
            } => {
                let view = listed(session)?;
                (
                    view.project_id.clone(),
                    session.clone(),
                    view.turn,
                    Some((request.clone(), *revision, *decision)),
                )
            }
            Command::Create { project, .. } => (project.clone(), String::new(), 1, None),
            _ => return Err(invalid),
        };
        let pending = Pending {
            key: command.key().ok_or(invalid)?.into(),
            operation: command.needs().ok_or(invalid)?,
            session_id,
            since_ms: now_ms,
            grant: (w.owner_generation, w.grant_version),
            profile: w.profile.clone(),
            project,
            turn,
            request,
            fingerprint: command.fingerprint().map_err(Blocked::Refused)?,
        };
        if let Err(failure) = t.before_write(host_id, &pending) {
            let code = self.failed(host_id, failure);
            return Err(self.blocked(host_id, code));
        }
        let w = self.remotes[host_id].welcome.as_ref().ok_or(Blocked::Refused(Code::NotPaired))?;
        let answer: Exchange = t.call(&self.call(host_id, command));
        match answer {
            Ok(Ok(Reply::Receipt(receipt))) if pending.confirms(w, &receipt) => {
                self.settled(host_id, &receipt);
                Ok(receipt)
            }
            Ok(Err(refusal)) if refusal.code != Code::Unknown => {
                let code = self.refused(host_id, refusal.code);
                Err(self.blocked(host_id, code))
            }
            Err(failure @ (Failure::Unreachable | Failure::NoTransport)) => {
                let code = self.failed(host_id, failure);
                Err(self.blocked(host_id, code))
            }
            // Réponse perdue, illisible ou étrangère : l'effet est incertain, rien n'est renvoyé.
            _ => {
                self.remote_mut(host_id).uncertain = Some(pending);
                Err(Blocked::Uncertain)
            }
        }
    }

    fn settled(&mut self, host_id: &str, receipt: &Receipt) {
        let remote = self.remote_mut(host_id);
        if let Some(view) = remote.sessions.iter_mut().find(|s| s.session_id == receipt.session_id) {
            view.turn = view.turn.max(receipt.turn);
        }
    }

    /// Poursuit le fil `session` de l'hôte `host_id`, à la suite du dernier tour montré ici.
    pub fn send(
        &mut self,
        t: &mut dyn Transport,
        host_id: &str,
        session: &str,
        text: &str,
        now_ms: i64,
    ) -> Result<Receipt, Blocked> {
        let key = self.next_key(now_ms);
        let draft = Draft {
            session,
            text,
            key: &key,
            turn: self.remotes.get(host_id).and_then(|r| r.shown_turn(session)),
            grant: None,
        };
        self.send_draft(t, host_id, draft, now_ms)
    }

    /// Envoie un brouillon avec sa clé : un double envoi du même brouillon rend le même reçu.
    /// `turn` et `grant` sont ceux que l'utilisateur avait sous les yeux ; s'ils ont changé, rien
    /// ne part et il faut relire.
    pub fn send_draft(
        &mut self,
        t: &mut dyn Transport,
        host_id: &str,
        draft: Draft<'_>,
        now_ms: i64,
    ) -> Result<Receipt, Blocked> {
        if draft.text.trim().is_empty() || draft.key.trim().is_empty() {
            return Err(Blocked::Empty);
        }
        let welcome = self.before_write(t, host_id, Operation::TurnSend)?;
        if let Some((generation, version)) = draft.grant {
            if generation != welcome.owner_generation {
                return Err(Blocked::Refused(Code::GenerationChanged));
            }
            if version != welcome.grant_version {
                return Err(Blocked::Refused(Code::GrantChanged));
            }
        }
        let known = self.remotes[host_id]
            .sessions
            .iter()
            .find(|s| s.session_id == draft.session)
            .map(|s| s.turn)
            .ok_or(Blocked::Refused(Code::NotFound))?;
        let turn = draft.turn.unwrap_or(known);
        let command = Command::Send {
            session: draft.session.into(),
            turn,
            text: draft.text.into(),
            key: draft.key.into(),
        };
        self.write(t, host_id, now_ms, command)
    }

    /// Crée un fil. `key` vient du brouillon : un double appui rend le même reçu.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &mut self,
        t: &mut dyn Transport,
        host_id: &str,
        project: &str,
        title: &str,
        text: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Receipt, Blocked> {
        if text.trim().is_empty() || title.trim().is_empty() || key.trim().is_empty() {
            return Err(Blocked::Empty);
        }
        let welcome = self.before_write(t, host_id, Operation::SessionCreate)?;
        if !welcome.projects.iter().any(|p| p == project) {
            return Err(Blocked::Refused(Code::NotFound));
        }
        let command = Command::Create {
            project: project.into(),
            title: title.into(),
            text: text.into(),
            key: key.into(),
        };
        self.write(t, host_id, now_ms, command)
    }

    /// Répond une fois à une demande après l'avoir relue à la révision attendue.
    #[allow(clippy::too_many_arguments)]
    pub fn decide(
        &mut self,
        t: &mut dyn Transport,
        host_id: &str,
        session: &str,
        request: &str,
        revision: u32,
        decision: Decision,
        now_ms: i64,
    ) -> Result<Receipt, Blocked> {
        self.before_write(t, host_id, Operation::DecisionOnce)?;
        let view = match t.call(&self.call(
            host_id,
            Command::Request {
                request: request.into(),
            },
        )) {
            Err(failure) => {
                let code = self.failed(host_id, failure);
                return Err(self.blocked(host_id, code));
            }
            Ok(Err(refusal)) => {
                let code = self.refused(host_id, refusal.code);
                return Err(self.blocked(host_id, code));
            }
            Ok(Ok(Reply::Request(view)))
                if view.host_id == host_id && view.session_id == session && view.request_id == request =>
            {
                view
            }
            Ok(Ok(_)) => return Err(Blocked::Refused(Code::NotFound)),
        };
        match view.state {
            RequestState::Resolved => return Err(Blocked::Refused(Code::RequestResolved)),
            RequestState::Expired => return Err(Blocked::Refused(Code::RequestExpired)),
            RequestState::Open => {}
        }
        let current = self.remotes[host_id]
            .sessions
            .iter()
            .find(|s| s.session_id == session && s.project_id == view.project_id)
            .ok_or(Blocked::Refused(Code::NotFound))?;
        if current.turn != view.turn {
            return Err(Blocked::Refused(Code::TurnChanged));
        }
        if view.resolution.is_some() {
            return Err(Blocked::Refused(Code::RequestResolved));
        }
        if view.revision != revision {
            return Err(Blocked::Refused(Code::RevisionChanged));
        }
        if view.sensitive && view.diff.truncated {
            return Err(Blocked::Refused(Code::DiffIncomplete));
        }
        if view.deny_only && decision == Decision::Allow {
            return Err(Blocked::Refused(Code::DecideOnHost));
        }
        let key = self.next_key(now_ms);
        let command = Command::Decide {
            session: session.into(),
            request: request.into(),
            revision,
            decision,
            key,
        };
        self.write(t, host_id, now_ms, command)
    }

    /// Rapproche l'effet incertain par son reçu. `None` s'il n'y en a pas. `receipt_unknown`
    /// signifie que rien n'a été admis et que cette clé ne sert plus : relire avant un nouvel essai
    /// explicite, sous une autre clé.
    pub fn reconcile(&mut self, t: &mut dyn Transport, host_id: &str) -> Option<Result<Receipt, Blocked>> {
        let pending = self.remotes.get(host_id)?.uncertain.clone()?;
        let welcome = match self.refresh(t, host_id) {
            Ok(w) if pending.same_scope(&w) => w,
            Ok(_) => return Some(Err(Blocked::Uncertain)),
            Err(code) => return Some(Err(self.blocked(host_id, code))),
        };
        let answer: Exchange = t.call(&self.call(
            host_id,
            Command::Receipt {
                key: pending.key.clone(),
            },
        ));
        Some(match answer {
            Ok(Ok(Reply::Receipt(r))) if pending.confirms(&welcome, &r) => {
                self.remote_mut(host_id).uncertain = None;
                self.settled(host_id, &r);
                Ok(r)
            }
            // L'hôte n'en connaît pas l'issue non plus : la question reste posée, le lien reste bon.
            Ok(Err(refusal)) if refusal.code == Code::Unknown => Err(Blocked::Uncertain),
            Ok(Err(refusal)) if refusal.code == Code::ReceiptUnknown => {
                self.remote_mut(host_id).uncertain = None;
                Err(Blocked::Refused(Code::ReceiptUnknown))
            }
            Ok(Err(refusal)) => {
                let code = self.refused(host_id, refusal.code);
                match self.blocked(host_id, code) {
                    Blocked::Refused(_) => Err(Blocked::Uncertain),
                    other => Err(other),
                }
            }
            Err(failure) => {
                let code = self.failed(host_id, failure);
                Err(self.blocked(host_id, code))
            }
            Ok(Ok(_)) => Err(Blocked::Uncertain),
        })
    }
}
