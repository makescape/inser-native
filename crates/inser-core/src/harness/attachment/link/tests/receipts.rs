//! Ce que l'hôte dit d'une clé : jamais « rien n'a été pris » si c'est faux, jamais « admise » avant de
//! le savoir, et une clé dite inconnue ne sert plus.

use super::*;

const KIND: ClientKind = ClientKind::Desktop;

/// Un appareil qui choisit lui-même ses clés, comme une autre application le ferait.
pub(super) struct Raw {
    keys: Keys,
    socket: std::path::PathBuf,
    host_id: String,
    request: String,
}

impl Raw {
    pub(super) fn new(bed: &Bed, host: &Host, view: &super::super::super::RequestView) -> Self {
        Self {
            keys: Keys::load_or_create(&bed.profile(DEVICE).join(FOLDER), Role::Device).unwrap(),
            socket: host.socket(),
            host_id: host.id().into(),
            request: view.request_id.clone(),
        }
    }

    /// La réponse de l'hôte, telle qu'elle voyage.
    pub(super) fn tell(&self, grant_version: u32, command: Command) -> Tell {
        let target = Target { host_id: self.host_id.clone(), owner_generation: 1, grant_version };
        let ask = Ask::Call { contract: CONTRACT.into(), target, command };
        device::exchange(&self.keys, &Route::Here(self.socket.clone()), &self.host_id, Purpose::Attach(KIND), &ask).unwrap().1.unwrap()
    }

    fn call(&self, grant_version: u32, command: Command) -> Result<super::super::super::Reply, Code> {
        match self.tell(grant_version, command) {
            Tell::Reply(reply) => Ok(*reply),
            Tell::Refused(refusal) => Err(refusal.code),
            other => panic!("{other:?}"),
        }
    }

    fn decide(&self, grant: u32, key: &str) -> Result<Option<Decision>, Code> {
        let (session, request) = ("ses-1".to_owned(), self.request.clone());
        decision(self.call(grant, Command::Decide { session, request, revision: 1, decision: Decision::Allow, key: key.into() }))
    }

    fn receipt(&self, grant: u32, key: &str) -> Result<Option<Decision>, Code> {
        decision(self.call(grant, Command::Receipt { key: key.into() }))
    }
}

fn decision(answer: Result<super::super::super::Reply, Code>) -> Result<Option<Decision>, Code> {
    match answer? {
        super::super::super::Reply::Receipt(receipt) => Ok(receipt.decision),
        other => panic!("{other:?}"),
    }
}

pub(super) fn version(host: &Host) -> u32 {
    host.overview().devices[0].view.grant_version
}

#[test]
fn narrowed_rights_never_turn_an_admitted_action_into_nothing_taken() {
    for (fate, expected) in [(Fate::Applied, Ok(Some(Decision::Allow))), (Fate::LostBefore, Err(Code::Unknown))] {
        let bed = Bed::new();
        let (harness, host, device, view) = asked(&bed);
        let raw = Raw::new(&bed, &host, &view);
        harness.bench.lock().unwrap().fate = fate;
        let decided = raw.decide(version(&host), "k1");
        assert_eq!(decided, expected);
        // La réponse s'est perdue ; avant que l'appareil relise le reçu, le propriétaire réduit ses droits.
        host.restrict(device.id(), ["proj-1".to_owned()].into(), reading()).unwrap();
        assert_eq!(raw.receipt(version(&host), "k1"), expected, "{expected:?}");
    }
}

#[test]
fn a_receipt_read_while_the_action_starts_does_not_say_admitted() {
    let bed = Bed::new();
    let (harness, host, _device, view) = asked(&bed);
    let raw = Raw::new(&bed, &host, &view);
    let grant = version(&host);
    // Le poste répond juste avant : l'action de l'appareil sera refusée, après un moment.
    *harness.delay.lock().unwrap() = Duration::from_millis(500);
    let held = harness.gate.lock().unwrap();
    std::thread::scope(|s| {
        let decided = s.spawn(|| raw.decide(grant, "k1"));
        // L'action attend le harness, pas encore admise ; le reçu est demandé à ce moment.
        std::thread::sleep(Duration::from_millis(150));
        let read = s.spawn(|| raw.receipt(grant, "k1"));
        std::thread::sleep(Duration::from_millis(150));
        drop(held);
        std::thread::sleep(Duration::from_millis(100));
        assert!(harness.answer_here("card-1", Decision::Deny));
        assert_eq!(read.join().unwrap(), Err(Code::Unknown), "son issue n'était pas connue");
        assert_eq!(decided.join().unwrap(), Err(Code::RequestResolved));
    });
    assert_eq!(raw.receipt(grant, "k1"), Err(Code::ReceiptUnknown));
}

#[test]
fn a_key_the_host_declared_unknown_never_acts_afterwards() {
    let bed = Bed::new();
    let (harness, host, _device, view) = asked(&bed);
    let raw = Raw::new(&bed, &host, &view);
    let grant = version(&host);
    // L'appareil a cru sa réponse perdue et lit le reçu ; sa demande retardée arrive ensuite.
    assert_eq!(raw.receipt(grant, "late"), Err(Code::ReceiptUnknown));
    assert_eq!(raw.decide(grant, "late"), Err(Code::ReceiptUnknown));
    drop(host);
    let _host = bed.open_host(HOST, &harness);
    assert_eq!(raw.decide(grant, "late"), Err(Code::ReceiptUnknown), "une relance ne l'oublie pas");
    assert_eq!(harness.effects.load(Ordering::SeqCst), 0);
}

#[test]
fn a_promise_that_cannot_be_written_is_not_made() {
    let bed = Bed::new();
    let (_harness, host, _device, view) = asked(&bed);
    let raw = Raw::new(&bed, &host, &view);
    let grant = version(&host);
    let dir = bed.profile(HOST).join(FOLDER);
    let lock = |mode| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    lock(0o500);
    let read = raw.receipt(grant, "k1");
    lock(0o700);
    assert_eq!(read, Err(Code::Unknown), "après une relance, cette clé agirait encore");
    // L'écriture revient : la promesse aussi, et une autre clé agit normalement.
    assert_eq!(raw.receipt(grant, "k1"), Err(Code::ReceiptUnknown));
    assert_eq!(raw.decide(grant, "k1"), Err(Code::ReceiptUnknown));
    assert_eq!(raw.decide(grant, "k2"), Ok(Some(Decision::Allow)));
}

#[test]
fn an_approval_reserved_to_the_host_is_refused_even_from_an_application_that_ignores_it() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    pair(&host, &mut device);
    harness.ask("card-1", "+x");
    harness.bench.lock().unwrap().board.asked[0].deny_only = true;
    device.sync(host.id(), &["ses-1"]).unwrap();
    let view = device.request(host.id(), &open_request(&device, host.id())).unwrap();
    let raw = Raw::new(&bed, &host, &view);
    assert_eq!(raw.decide(version(&host), "k1"), Err(Code::DecideOnHost));
    assert_eq!(harness.effects.load(Ordering::SeqCst), 0);
    assert!(host.overview().uncertain.is_empty());
}
