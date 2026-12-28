//! Un message envoyé depuis un appareil : une seule remise, à la suite de ce qu'il a lu, ou rien.

use super::*;

const TEXT: &str = "Ajoute un essai sur la réglisse";

/// Un hôte et un appareil qui a lu son fil, avec ces droits.
fn followed(bed: &Bed, operations: std::collections::BTreeSet<super::super::super::Operation>) -> (Arc<FakeHarness>, Host, device::Device) {
    let harness = FakeHarness::new("cerise");
    harness.bench.lock().unwrap().offer = Ok(everything());
    let host = bed.open_host(HOST, &harness);
    let mut device = bed.device(DEVICE);
    device.join(&host.invite(invite(operations)).unwrap().code).unwrap();
    device.sync(host.id(), &["ses-1"]).unwrap();
    (harness, host, device)
}

fn posts(harness: &FakeHarness) -> Vec<(u32, String)> {
    harness.bench.lock().unwrap().posts.iter().map(|(post, text)| (post.turn, text.clone())).collect()
}

fn kept(bed: &Bed) -> String {
    std::fs::read_to_string(bed.profile(HOST).join(FOLDER).join("host.json")).unwrap()
}

#[test]
fn a_message_goes_once_after_the_turn_the_device_shows() {
    let bed = Bed::new();
    let (harness, host, mut device) = followed(&bed, sending());
    let receipt = device.send(host.id(), "ses-1", TEXT).unwrap();
    assert_eq!((receipt.session_id.as_str(), receipt.request_id), ("ses-1", None));
    assert_eq!(posts(&harness), [(1, TEXT.to_owned())]);
    // Pas encore relu, le fil montré ici est celui d'avant : un second message ne part pas à l'aveugle.
    assert_eq!(device.send(host.id(), "ses-1", "Encore"), Err(Blocked::Refused(Code::TurnChanged)));
    device.sync(host.id(), &["ses-1"]).unwrap();
    assert_eq!(texts(&device, host.id(), "ses-1"), ["cerise", TEXT]);
    device.send(host.id(), "ses-1", "Encore").unwrap();
    assert_eq!(posts(&harness), [(1, TEXT.to_owned()), (2, "Encore".to_owned())]);
    // L'hôte garde le reçu, jamais le texte.
    assert!(!kept(&bed).contains("réglisse") && host.overview().uncertain.is_empty());
}

#[test]
fn nothing_goes_when_the_thread_moved_the_agent_works_or_the_right_is_missing() {
    let bed = Bed::new();
    let (harness, host, mut device) = followed(&bed, sending());
    let id = host.id().to_owned();
    let refused = |device: &mut device::Device, session: &str, text: &str| device.send(&id, session, text).unwrap_err();
    // L'agent travaille, ou attend une réponse.
    for state in ["starting", "running", "waiting"] {
        harness.state("ses-1", state);
        assert_eq!(refused(&mut device, "ses-1", TEXT), Blocked::Refused(Code::AgentBusy), "{state}");
    }
    // Une session fermée ou en échec se rouvre avec le message : c'est au harness de le dire.
    harness.state("ses-1", "closed");
    // Le fil a avancé sur l'hôte sans que l'appareil l'ait lu.
    harness.say_at("ses-1", 2, "Fait sur l'hôte");
    assert_eq!(refused(&mut device, "ses-1", TEXT), Blocked::Refused(Code::TurnChanged));
    assert_eq!(refused(&mut device, "ses-1", "  \n"), Blocked::Empty);
    assert_eq!(refused(&mut device, "ses-9", TEXT), Blocked::Refused(Code::NotFound), "hors des projets accordés");
    let long = "a".repeat(super::super::super::MAX_MESSAGE_BYTES + 1);
    device.sync(&id, &["ses-1"]).unwrap();
    assert_eq!(refused(&mut device, "ses-1", &long), Blocked::Refused(Code::InvalidParams));
    assert!(posts(&harness).is_empty() && device.remote(&id).unwrap().uncertain().is_none());
    // Rien n'est resté en travers : le même message part une fois le fil relu.
    device.send(&id, "ses-1", TEXT).unwrap();
    assert_eq!(posts(&harness), [(2, TEXT.to_owned())]);

    // Répondre aux demandes ne donne pas le droit d'écrire.
    let bed = Bed::new();
    let (harness, host, mut device) = followed(&bed, answering());
    let missing = device.send(host.id(), "ses-1", TEXT);
    assert_eq!(missing, Err(Blocked::Operation(super::super::super::Operation::TurnSend)));
    assert!(posts(&harness).is_empty());
}

#[test]
fn the_same_message_twice_is_one_and_another_under_its_key_is_refused() {
    let bed = Bed::new();
    let (harness, host, device) = followed(&bed, everything());
    let keys = Keys::load_or_create(&bed.profile(DEVICE).join(FOLDER), Role::Device).unwrap();
    let grant = host.overview().devices[0].view.grant_version;
    let send = |text: &str| {
        let command = Command::Send { session: "ses-1".into(), turn: 1, text: text.into(), key: "k1".into() };
        let target = Target { host_id: host.id().into(), owner_generation: 1, grant_version: grant };
        let ask = Ask::Call { contract: CONTRACT.into(), target, command };
        device::exchange(&keys, &Route::Here(host.socket()), host.id(), Purpose::Attach(ClientKind::Desktop), &ask).unwrap().1.unwrap()
    };
    let receipt = |told| match told {
        Tell::Reply(reply) => serde_json::to_string(&reply).unwrap(),
        other => panic!("{other:?}"),
    };
    let first = receipt(send(TEXT));
    // Même après l'avancée du fil, même pendant le tour : c'est le même message, déjà pris.
    harness.state("ses-1", "running");
    assert_eq!(receipt(send(TEXT)), first);
    assert!(matches!(send("Autre chose"), Tell::Refused(r) if r.code == Code::KeyConflict));
    assert_eq!(posts(&harness).len(), 1);
    drop(device);
}

#[test]
fn a_message_without_an_answer_stays_uncertain_until_a_proof_or_the_owner() {
    for (fate, evidence, expected, sent) in [
        (Fate::AppliedThenLost, Some(true), Ok(()), 1),
        (Fate::LostBefore, Some(false), Err(Blocked::Refused(Code::ReceiptUnknown)), 0),
    ] {
        let bed = Bed::new();
        let (harness, host, mut device) = followed(&bed, everything());
        harness.bench.lock().unwrap().fate = fate;
        assert_eq!(device.send(host.id(), "ses-1", TEXT), Err(Blocked::Uncertain));
        // Rien d'autre ne part vers cet hôte, et rien n'est renvoyé.
        assert_eq!(device.send(host.id(), "ses-1", "Autre"), Err(Blocked::Uncertain));
        assert!(!kept(&bed).contains("réglisse"));
        let id = host.id().to_owned();
        drop((host, device));
        let host = bed.open_host(HOST, &harness);
        let mut device = bed.device(DEVICE);
        device.sync(&id, &["ses-1"]).unwrap();
        assert!(matches!(&host.overview().uncertain[..], [super::super::super::live::Act::Message(p)] if p.session == "ses-1" && p.turn == 1));
        assert_eq!(device.reconcile(&id), Some(Err(Blocked::Uncertain)));
        harness.bench.lock().unwrap().evidence = evidence;
        assert_eq!(device.reconcile(&id).unwrap().map(drop), expected);
        assert!(host.overview().uncertain.is_empty());
        assert_eq!(posts(&harness).len(), sent);
    }
    // Sans aucune preuve, le propriétaire relit son fil et tranche.
    let bed = Bed::new();
    let (harness, host, mut device) = followed(&bed, everything());
    harness.bench.lock().unwrap().fate = Fate::AppliedThenLost;
    assert_eq!(device.send(host.id(), "ses-1", TEXT), Err(Blocked::Uncertain));
    let act = host.overview().uncertain[0].clone();
    assert_eq!(host.settle(act.device(), act.key(), true), Ok(true));
    assert!(device.reconcile(host.id()).unwrap().is_ok());
    assert_eq!(posts(&harness).len(), 1);
}
