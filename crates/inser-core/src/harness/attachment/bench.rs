//! Banc de recette hors ligne US44 : deux hôtes synthétiques homonymes « Atelier » (A et B),
//! même projet, même fil, même demande, un poste et un client Web. Construit seulement avec
//! `--features automation` **et** `INSER_ATTACH_RECIPE=us44` ; sinon [`Bench::open`] rend `None`
//! et le type n'a aucune valeur possible. Aucune donnée réelle, aucun réseau.

use super::client::{Blocked, Desk};
use super::{Authority, Code, Decision, DeviceView, Receipt, Transport};

/// Déclencheur explicite du banc (avec `--features automation`).
pub const RECIPE_ENV: &str = "INSER_ATTACH_RECIPE";
/// Valeur attendue du déclencheur.
pub const RECIPE_VALUE: &str = "us44";

/// Le banc est demandé explicitement et compilé.
pub fn recipe_requested() -> bool {
    cfg!(feature = "automation")
        && std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
        && std::env::var(RECIPE_ENV).as_deref() == Ok(RECIPE_VALUE)
}

/// Le poste de la recette, ses deux hôtes et leurs propriétaires simulés.
pub struct Bench {
    desk: Desk,
    #[cfg(any(test, feature = "automation"))]
    double: super::double::Double,
    #[cfg(not(any(test, feature = "automation")))]
    never: std::convert::Infallible,
}

impl Bench {
    /// Le banc de recette, s'il est demandé et compilé.
    pub fn open(now_ms: i64) -> Option<Self> {
        if !recipe_requested() {
            return None;
        }
        #[cfg(any(test, feature = "automation"))]
        {
            Some(Self::sample(now_ms))
        }
        #[cfg(not(any(test, feature = "automation")))]
        {
            let _ = now_ms;
            None
        }
    }

    /// Les deux hôtes synthétiques. Le poste est associé aux deux (toutes opérations), le
    /// client Web à B seulement, en lecture et envoi.
    #[cfg(any(test, feature = "automation"))]
    pub fn sample(now_ms: i64) -> Self {
        use super::{ClientKind, Consent, Operation};
        use crate::harness::mobile::{Event, HostSource, JournalSource, ProjectSource, RequestSource, SessionSource};
        const HOUR: i64 = 3_600_000;
        let event = |seq: u64, kind: &str, request: Option<&str>, text: Option<&str>| Event {
            seq,
            kind: kind.into(),
            turn: Some(1),
            request_id: request.map(Into::into),
            revision: request.map(|_| 1),
            text: text.map(Into::into),
        };
        let host = |id: &str, witness: &str| {
            let source = HostSource {
                id: id.into(),
                label: "Atelier".into(),
                offered: Vec::new(),
                projects: vec![ProjectSource {
                    id: "proj-1".into(),
                    label: "demo".into(),
                }],
                sessions: vec![SessionSource {
                    id: "ses-1".into(),
                    project: "proj-1".into(),
                    title: "Fil témoin".into(),
                    state: "waiting".into(),
                    turn: 1,
                    journal: JournalSource {
                        epoch: format!("ep-{id}"),
                        retained_from: 1,
                        events: vec![
                            event(1, "turn.started", None, None),
                            event(2, "message", None, Some(witness)),
                            event(3, "request.opened", Some("req-1"), None),
                        ],
                    },
                }],
                requests: vec![RequestSource {
                    id: "req-1".into(),
                    session: "ses-1".into(),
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
            Authority::new(source, "recipe-profile", 1, Operation::ALL, now_ms)
        };
        let consent = |on: &Authority, device: &str, client: ClientKind, operations: &[Operation]| Consent {
            device: device.into(),
            account: "recipe-account".into(),
            client,
            host_id: on.id().into(),
            profile: on.profile().into(),
            owner_generation: on.owner_generation(),
            projects: ["proj-1".to_string()].into(),
            operations: operations.iter().copied().collect(),
            duration_ms: HOUR,
        };
        let mut a = host("host-a", "witness A: apple");
        let mut b = host("host-b", "witness B: pear");
        for h in [&mut a, &mut b] {
            let c = consent(h, "recipe-desk", ClientKind::Desktop, &Operation::ALL);
            h.consent(c).expect("consentement synthétique");
        }
        let web = consent(
            &b,
            "recipe-web",
            ClientKind::Web,
            &[Operation::SessionsRead, Operation::ThreadRead, Operation::TurnSend],
        );
        b.consent(web).expect("consentement synthétique");
        let mut desk = Desk::new("recipe-desk", "recipe-account", ClientKind::Desktop);
        desk.attach("host-a", "Atelier");
        desk.attach("host-b", "Atelier");
        let mut bench = Self {
            desk,
            double: super::double::Double::new(vec![a, b]),
        };
        for h in ["host-a", "host-b"] {
            let _ = bench.sync(h, now_ms);
        }
        bench
    }

    #[cfg(any(test, feature = "automation"))]
    fn parts(&mut self) -> (&mut Desk, &mut dyn Transport) {
        (&mut self.desk, &mut self.double)
    }

    #[cfg(not(any(test, feature = "automation")))]
    fn parts(&mut self) -> (&mut Desk, &mut dyn Transport) {
        match self.never {}
    }

    #[cfg(any(test, feature = "automation"))]
    fn owner(&self, host_id: &str) -> Option<&Authority> {
        self.double.authority(host_id)
    }

    #[cfg(not(any(test, feature = "automation")))]
    fn owner(&self, _: &str) -> Option<&Authority> {
        match self.never {}
    }

    #[cfg(any(test, feature = "automation"))]
    fn owner_mut(&mut self, host_id: &str) -> Option<&mut Authority> {
        self.double.authority_mut(host_id)
    }

    #[cfg(not(any(test, feature = "automation")))]
    fn owner_mut(&mut self, _: &str) -> Option<&mut Authority> {
        match self.never {}
    }

    /// Accès limité au double local de ce banc. Aucun appel de service n’est possible.
    pub fn transport(&mut self) -> &mut dyn Transport {
        self.parts().1
    }

    /// Une vue détachée du même poste, sans son cache ni ses intentions.
    pub fn desktop(&self) -> Desk {
        let mut client = Desk::new(self.desk.device(), "recipe-account", super::ClientKind::Desktop);
        for remote in self.desk.remotes() {
            client.attach(remote.host_id(), remote.label());
        }
        client
    }

    pub fn desk(&self) -> &Desk {
        &self.desk
    }

    /// Les appareils tels que le propriétaire de l'hôte les voit.
    pub fn devices(&self, host_id: &str) -> Vec<DeviceView> {
        self.owner(host_id).map(Authority::devices).unwrap_or_default()
    }

    pub fn sync(&mut self, host_id: &str, now_ms: i64) -> Result<(), Code> {
        let (desk, t) = self.parts();
        desk.sync(t, host_id, &["ses-1"], now_ms)
    }

    pub fn send(&mut self, host_id: &str, session: &str, text: &str, now_ms: i64) -> Result<Receipt, Blocked> {
        let (desk, t) = self.parts();
        desk.send(t, host_id, session, text, now_ms)
    }

    pub fn revoke(&mut self, host_id: &str, device: &str) -> bool {
        self.owner_mut(host_id).is_some_and(|a| a.revoke(device))
    }

    /// Le propriétaire répond sur l'hôte (« décision traitée sur le poste principal »).
    pub fn resolve_on_host(&mut self, host_id: &str, request: &str, decision: Decision) -> bool {
        self.owner_mut(host_id)
            .is_some_and(|a| a.resolve_here(request, decision))
    }

    /// Coupe ou rétablit le lien simulé vers un hôte.
    #[cfg(any(test, feature = "automation"))]
    pub fn set_online(&mut self, host_id: &str, online: bool) {
        use super::double::HostLink;
        self.double
            .set_link(host_id, if online { HostLink::Online } else { HostLink::Offline });
    }

    #[cfg(not(any(test, feature = "automation")))]
    pub fn set_online(&mut self, _: &str, _: bool) {
        match self.never {}
    }
}
