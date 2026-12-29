//! Banc de recette hors ligne MOB-02 : un hôte synthétique « Atelier · host-1 » à deux projets
//! (alpha et beta), une tablette déjà associée et un téléphone à associer par invitation. Le
//! banc n'existe qu'avec `--features automation`, `INSER_HARNESS=mock` **et**
//! `INSER_PAIR_RECIPE=mob02` ; sinon [`PairBench::open`] rend `None` et, hors de cette feature,
//! le type n'a aucune valeur possible. Aucun réseau, aucun secret réel, horloge simulée.

use super::super::client::LinkState;
use super::super::Code;

/// Déclencheur explicite du banc (avec `--features automation` et `INSER_HARNESS=mock`).
pub const RECIPE_ENV: &str = "INSER_PAIR_RECIPE";
/// Valeur attendue du déclencheur.
pub const RECIPE_VALUE: &str = "mob02";
/// Le téléphone synthétique, à associer en lecture seule au projet beta.
pub const PHONE_RECIPE: &str = "recipe-phone";
/// La tablette synthétique, associée dès l'ouverture aux deux projets.
pub const TABLET_RECIPE: &str = "recipe-tablet";

/// Le banc est demandé explicitement et compilé.
pub fn recipe_requested() -> bool {
    cfg!(feature = "automation")
        && std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
        && std::env::var(RECIPE_ENV).as_deref() == Ok(RECIPE_VALUE)
}

/// Un fil tel qu'un appareil le voit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadSeen {
    pub session: String,
    pub project: String,
    pub turn: u32,
    pub last: Option<String>,
}

/// Ce qu'un appareil synthétique voit de l'hôte, d'après sa dernière lecture.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceSide {
    pub state: Option<LinkState>,
    pub last_sync_ms: Option<i64>,
    pub sessions: Vec<String>,
    pub threads: Vec<ThreadSeen>,
}

#[cfg(any(test, feature = "automation"))]
pub use imp::PairBench;

#[cfg(not(any(test, feature = "automation")))]
pub use never::PairBench;

#[cfg(any(test, feature = "automation"))]
mod imp {
    use std::collections::BTreeSet;

    use super::super::super::client::Desk;
    use super::super::super::{
        Authority, Call, ClientKind, Command, DeviceView, Operation, Reply, Target, Transport, CONTRACT,
    };
    use super::super::double::Line;
    use super::super::{Enrollment, InvitationView, Offer, PairCode, Paired, RightsChange, Scope, Secret, Ticket};
    use super::{DeviceSide, ThreadSeen, PHONE_RECIPE, TABLET_RECIPE};
    use crate::harness::mobile::{Event, HostSource, JournalSource, ProjectSource, RequestSource, SessionSource};

    const HOST: &str = "host-1";
    const ACCOUNT: &str = "recipe-account";
    const SPARE: &str = "recipe-spare";
    const MIN: i64 = 60_000;
    const HOUR: i64 = 3_600_000;
    const SESSIONS: [&str; 2] = ["ses-a", "ses-b"];
    const READ: [Operation; 3] = [Operation::SessionsRead, Operation::ThreadRead, Operation::DiffRead];

    /// Le poste de la recette : un hôte, ses deux projets, deux appareils synthétiques.
    pub struct PairBench {
        line: Line,
        tablet: Desk,
        phone: Desk,
        ticket: Option<(String, Ticket)>,
        secrets: u32,
        probes: u32,
        work: u32,
    }

    fn session(id: &str, project: &str, witness: &str) -> SessionSource {
        SessionSource {
            id: id.into(),
            project: project.into(),
            title: format!("Fil {project}"),
            state: "running".into(),
            turn: 1,
            journal: JournalSource {
                epoch: format!("ep-{id}"),
                retained_from: 1,
                events: vec![Event {
                    seq: 1,
                    kind: "message".into(),
                    turn: Some(1),
                    request_id: None,
                    revision: None,
                    text: Some(witness.into()),
                }],
            },
        }
    }

    impl PairBench {
        /// Le banc de recette, s'il est demandé et compilé.
        pub fn open(now_ms: i64) -> Option<Self> {
            super::recipe_requested().then(|| Self::sample(now_ms))
        }

        /// L'hôte synthétique et la tablette déjà associée par invitation.
        pub fn sample(now_ms: i64) -> Self {
            let source = HostSource {
                id: HOST.into(),
                label: "Atelier".into(),
                offered: Vec::new(),
                projects: vec![
                    ProjectSource {
                        id: "proj-a".into(),
                        label: "alpha".into(),
                    },
                    ProjectSource {
                        id: "proj-b".into(),
                        label: "beta".into(),
                    },
                ],
                sessions: vec![
                    session("ses-a", "proj-a", "witness A: apple"),
                    session("ses-b", "proj-b", "witness B: cherry"),
                ],
                requests: vec![RequestSource {
                    id: "req-b".into(),
                    session: "ses-b".into(),
                    turn: 1,
                    revision: 1,
                    effect: "run_code".into(),
                    summary: "Run the witness script".into(),
                    sensitive: false,
                    deny_only: false,
                    expires_at_ms: now_ms + HOUR,
                    diff: vec!["+ witness".into()],
                    resolution: None,
                }],
            };
            let host = Authority::new(source, "recipe-profile", 1, Operation::ALL, now_ms);
            let mut bench = Self {
                line: Line::new(vec![host]),
                tablet: Desk::new(TABLET_RECIPE, ACCOUNT, ClientKind::Mobile),
                phone: Desk::new(PHONE_RECIPE, ACCOUNT, ClientKind::Mobile),
                ticket: None,
                secrets: 0,
                probes: 0,
                work: 0,
            };
            let all: BTreeSet<Operation> = READ.into_iter().chain([Operation::DecisionOnce]).collect();
            let ticket = bench
                .issue(["proj-a", "proj-b"], all)
                .expect("invitation synthétique")
                .1;
            let mut tablet = Enrollment::new(ticket, TABLET_RECIPE, ACCOUNT, ClientKind::Mobile);
            tablet.claim(&mut bench.line).expect("association synthétique");
            tablet.attach(&mut bench.tablet);
            let now = bench.now();
            let _ = bench.tablet.sync(&mut bench.line, HOST, &SESSIONS, now);
            bench
        }

        fn host(&self) -> &Authority {
            self.line.authority(HOST).expect("hôte de recette")
        }

        fn host_mut(&mut self) -> &mut Authority {
            self.line.authority_mut(HOST).expect("hôte de recette")
        }

        fn now(&self) -> i64 {
            self.host().now_ms
        }

        fn issue<const N: usize>(
            &mut self,
            projects: [&str; N],
            operations: BTreeSet<Operation>,
        ) -> Result<(InvitationView, Ticket), PairCode> {
            self.secrets += 1;
            let secret = Secret::new(&format!("recipe-synthetic-secret-{:04}-not-a-credential", self.secrets))
                .ok_or(PairCode::InvalidParams)?;
            let offer = Offer {
                account: ACCOUNT.into(),
                client: ClientKind::Mobile,
                scope: Scope {
                    projects: projects.iter().map(|p| p.to_string()).collect(),
                    operations,
                    duration_ms: HOUR,
                },
                ttl_ms: 10 * MIN,
            };
            let issued = self.host_mut().invite(offer, secret)?;
            Ok((issued.view, issued.ticket))
        }

        pub fn host_id(&self) -> &str {
            HOST
        }

        pub fn host_label(&self) -> &str {
            self.host().label()
        }

        pub fn now_ms(&self) -> i64 {
            self.now()
        }

        /// Le propriétaire invite le téléphone en lecture seule sur beta, pour dix minutes.
        pub fn invite_phone(&mut self) -> Result<InvitationView, PairCode> {
            let (view, ticket) = self.issue(["proj-b"], READ.into_iter().collect())?;
            self.ticket = Some((view.id.clone(), ticket));
            Ok(view)
        }

        /// Le téléphone présente l'invitation, rattache l'hôte s'il est associé et le lit.
        pub fn claim_phone(&mut self) -> Result<Paired, PairCode> {
            let (_, ticket) = self.ticket.clone().ok_or(PairCode::InvitationUnknown)?;
            let mut phone = Enrollment::new(ticket, PHONE_RECIPE, ACCOUNT, ClientKind::Mobile);
            let receipt = phone.claim(&mut self.line)?;
            phone.attach(&mut self.phone);
            let now = self.now();
            let _ = self.phone.sync(&mut self.line, HOST, &SESSIONS, now);
            if let Some(w) = self.phone.remote(HOST).and_then(|r| r.welcome()) {
                phone.confirm(w)?;
            }
            Ok(receipt)
        }

        /// Un autre appareil du même compte présente la dernière invitation.
        pub fn reuse_invitation(&mut self) -> Result<Paired, PairCode> {
            let (_, ticket) = self.ticket.clone().ok_or(PairCode::InvitationUnknown)?;
            Enrollment::new(ticket, SPARE, ACCOUNT, ClientKind::Mobile).claim(&mut self.line)
        }

        pub fn cancel_invitation(&mut self) -> bool {
            let Some((id, _)) = self.ticket.clone() else {
                return false;
            };
            self.host_mut().cancel_invitation(&id)
        }

        /// Avance l'horloge simulée de l'hôte. L'horloge du système n'est jamais touchée.
        pub fn advance_clock(&mut self, ms: i64) {
            let host = self.host_mut();
            host.now_ms = host.now_ms.saturating_add(ms);
        }

        pub fn revoke(&mut self, device: &str) -> bool {
            self.host_mut().revoke(device)
        }

        /// Lecture seule sur beta : réduit l'accès sans prolonger son échéance.
        pub fn restrict_read_only(&mut self, device: &str) -> Result<(), super::Code> {
            self.host_mut()
                .restrict(device, ["proj-b".to_string()].into(), READ.into_iter().collect())
                .map(|_| ())
                .map_err(|r| r.code)
        }

        /// Le travail de l'hôte avance, puis chaque appareil relit l'hôte.
        pub fn sync_devices(&mut self) {
            self.work += 1;
            let n = self.work;
            for s in SESSIONS {
                self.host_mut().work(s, &format!("host work {n} on {s}"));
            }
            let now = self.now();
            let _ = self.tablet.sync(&mut self.line, HOST, &SESSIONS, now);
            let _ = self.phone.sync(&mut self.line, HOST, &SESSIONS, now);
        }

        /// Un envoi brut au nom de l'appareil, avec ses droits relus : seul l'hôte tranche.
        /// `None` si l'hôte l'a admis.
        pub fn probe_write(&mut self, device: &str) -> Option<super::Code> {
            self.probes += 1;
            let host = self.host();
            let grant = host.devices().into_iter().find(|d| d.device == device);
            let turn = host.session("ses-b").map_or(1, |s| s.turn);
            let call = Call {
                contract: CONTRACT.into(),
                device: device.into(),
                account: ACCOUNT.into(),
                client: ClientKind::Mobile,
                target: Target {
                    host_id: HOST.into(),
                    owner_generation: host.owner_generation(),
                    grant_version: grant.map_or(0, |g| g.grant_version),
                },
                command: Command::Send {
                    session: "ses-b".into(),
                    turn,
                    text: "recipe write probe".into(),
                    key: format!("probe-{}", self.probes),
                },
            };
            match self.line.call(&call) {
                Ok(Ok(Reply::Receipt(_))) => None,
                Ok(Ok(_)) => Some(super::Code::Unknown),
                Ok(Err(refusal)) => Some(refusal.code),
                Err(_) => Some(super::Code::HostOffline),
            }
        }

        pub fn devices(&self) -> Vec<DeviceView> {
            self.host().devices()
        }

        pub fn active_devices(&self) -> Vec<String> {
            self.devices()
                .into_iter()
                .filter(|d| d.state == super::super::super::DeviceState::Active)
                .map(|d| d.device)
                .collect()
        }

        pub fn invitations(&self) -> Vec<InvitationView> {
            self.host().invitations()
        }

        pub fn last_seen(&self, device: &str) -> Option<i64> {
            self.host().last_seen(device)
        }

        pub fn rights_receipt(&self, device: &str) -> Option<RightsChange> {
            self.host().rights_receipt(device).cloned()
        }

        /// Ce que voit l'appareil synthétique de ce nom, d'après sa dernière lecture.
        pub fn seen_by(&self, device: &str) -> DeviceSide {
            let desk = if device == PHONE_RECIPE { &self.phone } else { &self.tablet };
            let Some(remote) = desk.remote(HOST).filter(|_| desk.device() == device) else {
                return DeviceSide::default();
            };
            DeviceSide {
                state: Some(remote.state()),
                last_sync_ms: remote.last_sync_ms(),
                sessions: remote.sessions().iter().map(|s| s.session_id.clone()).collect(),
                threads: remote
                    .sessions()
                    .iter()
                    .map(|s| ThreadSeen {
                        session: s.session_id.clone(),
                        project: s.project_label.clone(),
                        turn: s.turn,
                        last: remote
                            .timeline(&s.session_id)
                            .and_then(|t| t.events().iter().rev().find_map(|e| e.text.clone())),
                    })
                    .collect(),
            }
        }
    }
}

#[cfg(not(any(test, feature = "automation")))]
mod never {
    use super::super::super::DeviceView;
    use super::super::{InvitationView, PairCode, Paired, RightsChange};
    use super::{Code, DeviceSide};

    /// Sans la feature `automation`, aucun banc ne peut exister.
    pub enum PairBench {}

    impl PairBench {
        pub fn open(_: i64) -> Option<Self> {
            None
        }
        pub fn host_id(&self) -> &str {
            match *self {}
        }
        pub fn host_label(&self) -> &str {
            match *self {}
        }
        pub fn now_ms(&self) -> i64 {
            match *self {}
        }
        pub fn invite_phone(&mut self) -> Result<InvitationView, PairCode> {
            match *self {}
        }
        pub fn claim_phone(&mut self) -> Result<Paired, PairCode> {
            match *self {}
        }
        pub fn reuse_invitation(&mut self) -> Result<Paired, PairCode> {
            match *self {}
        }
        pub fn cancel_invitation(&mut self) -> bool {
            match *self {}
        }
        pub fn advance_clock(&mut self, _: i64) {
            match *self {}
        }
        pub fn revoke(&mut self, _: &str) -> bool {
            match *self {}
        }
        pub fn restrict_read_only(&mut self, _: &str) -> Result<(), Code> {
            match *self {}
        }
        pub fn sync_devices(&mut self) {
            match *self {}
        }
        pub fn probe_write(&mut self, _: &str) -> Option<Code> {
            match *self {}
        }
        pub fn devices(&self) -> Vec<DeviceView> {
            match *self {}
        }
        pub fn active_devices(&self) -> Vec<String> {
            match *self {}
        }
        pub fn invitations(&self) -> Vec<InvitationView> {
            match *self {}
        }
        pub fn last_seen(&self, _: &str) -> Option<i64> {
            match *self {}
        }
        pub fn rights_receipt(&self, _: &str) -> Option<RightsChange> {
            match *self {}
        }
        pub fn seen_by(&self, _: &str) -> DeviceSide {
            match *self {}
        }
    }
}
