//! Un téléphone face à un hôte : ce qu'il demande, et ce qui peut être affirmé de la réponse.
//!
//! Quatre issues, jamais un code nu ([`Outcome`]). Une écriture n'est `done` que si le reçu correspond en
//! tout point à la preuve préparée **avant** l'envoi. Sinon elle est peut-être admise, et seul un reçu le dira.

use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::harness::attachment::link::code::{read_phone, BadCode, Endpoint, PhoneTicket};
use crate::harness::attachment::link::keys::{Keys, Role, SEED};
use crate::harness::attachment::link::line::{self, Cancel, Follow, Signal, Told, Why};
use crate::harness::attachment::link::wire::{Ask, Tell};
use crate::harness::attachment::live::Unserved;
use crate::harness::attachment::pairing::{Gesture, PairCode, Paired};
use crate::harness::attachment::{ClientKind, Code, Command, Decision, Operation, Receipt, Refusal, Reply, Target, CONTRACT};

const CLIENT: ClientKind = ClientKind::Mobile;

/// L'issue d'un échange.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// La réponse de l'hôte, contrôlée.
    Done { value: Value, #[serde(skip_serializing_if = "Option::is_none")] unserved: Option<Unserved> },
    /// Un refus certain : rien n'a été fait.
    Refused { reason: Value, #[serde(skip_serializing_if = "Option::is_none")] unserved: Option<Unserved> },
    /// Aucun octet de la demande n'est parti.
    NotSent { why: Why },
    /// La demande est partie, ou a pu partir : seul un reçu dira ce qu'elle est devenue.
    MaybeSent { why: Why },
    /// La demande elle-même n'a pas de sens, ou son identifiant est fermé. Rien n'est parti.
    Invalid { what: &'static str },
}

pub(crate) const MALFORMED: Outcome = Outcome::Invalid { what: "request" };

fn done(value: &impl Serialize, unserved: Option<Unserved>) -> Outcome {
    match serde_json::to_value(value) {
        Ok(value) => Outcome::Done { value, unserved },
        Err(_) => Outcome::MaybeSent { why: Why::Unreadable },
    }
}

fn refused(reason: &impl Serialize, unserved: Option<Unserved>) -> Outcome {
    Outcome::Refused { reason: serde_json::to_value(reason).unwrap_or_default(), unserved }
}

fn named(code: &str) -> Outcome {
    Outcome::Refused { reason: json!({ "code": code }), unserved: None }
}

/// Où et à qui parler.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadAsk {
    endpoint: Endpoint,
    target: Target,
    command: Command,
    /// Le reçu de l'association : les droits relus par `hello` ne doivent jamais le dépasser.
    #[serde(default)]
    paired: Option<Paired>,
}

/// Ce que l'application savait quand l'utilisateur a agi.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WriteAsk {
    target: Target,
    account: String,
    profile: String,
    project_id: String,
    /// Le tour de la demande lue. Un message porte déjà le sien.
    #[serde(default)]
    turn: Option<u32>,
    command: Command,
}

/// Ce qui permet de reconnaître le reçu d'une écriture, sans son texte. À garder avant l'envoi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proof {
    pub key: String,
    pub target: Target,
    pub command_sha256: String,
    operation: Operation,
    account: String,
    profile: String,
    project_id: String,
    session_id: String,
    turn: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<Asked>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Asked {
    id: String,
    revision: u32,
    decision: Decision,
}

impl Proof {
    /// Ce reçu est-il celui de cette écriture, faite par `device` ? La version d'autorisation est celle de
    /// l'écriture : elle peut être plus ancienne que celle d'aujourd'hui.
    fn confirms(&self, device: &str, r: &Receipt) -> bool {
        r.key == self.key
            && r.command_sha256 == self.command_sha256
            && r.host_id == self.target.host_id
            && (r.owner_generation, r.grant_version) == (self.target.owner_generation, self.target.grant_version)
            && r.device == device
            && r.client == CLIENT
            && r.account == self.account
            && r.profile == self.profile
            && r.project_id == self.project_id
            && r.session_id == self.session_id
            && r.operation == self.operation
            && r.turn == self.turn
            && r.request_id.as_ref() == self.request.as_ref().map(|q| &q.id)
            && r.revision == self.request.as_ref().map(|q| q.revision)
            && r.decision == self.request.as_ref().map(|q| q.decision)
    }
}

/// Une écriture prête à partir : la preuve à garder, et la demande elle-même.
pub struct Prepared {
    pub proof: Proof,
    pub ask: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sealed {
    target: Target,
    command: Command,
}

pub fn prepare(ask: WriteAsk) -> Option<Prepared> {
    let WriteAsk { target, account, profile, project_id, turn, command } = ask;
    if !command.bounded() || target.owner_generation == 0 || target.grant_version == 0 {
        return None;
    }
    let (session_id, turn, request) = match &command {
        Command::Send { session, turn, .. } => (session.clone(), turn.checked_add(1)?, None),
        Command::Decide { session, request, revision, decision, .. } => {
            (session.clone(), turn?, Some(Asked { id: request.clone(), revision: *revision, decision: *decision }))
        }
        _ => return None,
    };
    let proof = Proof {
        key: command.key()?.to_owned(),
        target: target.clone(),
        command_sha256: command.fingerprint().ok()?,
        operation: command.needs()?,
        account,
        profile,
        project_id,
        session_id,
        turn,
        request,
    };
    Some(Prepared { proof, ask: serde_json::to_vec(&Sealed { target, command }).ok()? })
}

/// Le contenu d'un code, sans son secret, pour le consentement.
pub fn view(code: &PhoneTicket) -> Value {
    let t = &code.ticket;
    json!({
        "endpoint": code.endpoint,
        "host": { "id": t.destination.host_id, "label": t.label },
        "account": t.destination.account,
        "profile": t.destination.profile,
        "ownerGeneration": t.destination.owner_generation,
        "invitation": t.invitation,
        "projects": code.projects,
        "operations": t.scope.operations,
        "durationMs": t.scope.duration_ms,
        "issuedAtMs": t.issued_at_ms(),
        "expiresAtMs": t.expires_at_ms(),
    })
}

/// Lit un code pour un téléphone, sans réseau. Un code d'ordinateur qui viserait un autre client est refusé.
pub fn read_code(text: &str) -> Result<PhoneTicket, BadCode> {
    read_phone(text).and_then(|code| if code.ticket.destination.client == CLIENT { Ok(code) } else { Err(BadCode::ForAComputer) })
}

/// L'identité de ce téléphone.
pub struct Device {
    keys: Keys,
}

impl Device {
    pub fn open(seed: &[u8; SEED]) -> Option<Self> {
        Keys::from_seed(Role::Device, seed).map(|keys| Self { keys })
    }

    pub fn id(&self) -> &str {
        self.keys.id()
    }

    fn call(&self, endpoint: &Endpoint, target: Target, command: Command, until: Instant, cancel: &Cancel) -> Told {
        let host_id = target.host_id.clone();
        let ask = Ask::Call { contract: CONTRACT.into(), target, command };
        line::exchange(&self.keys, endpoint, &host_id, CLIENT, &ask, until, cancel)
    }

    /// Réclame l'accès d'un code, ou relit le reçu d'une réclamation perdue.
    pub fn pair(&self, code: &PhoneTicket, gesture: Gesture, until: Instant, cancel: &Cancel) -> Outcome {
        let t = &code.ticket;
        let ask = Ask::Pair {
            contract: CONTRACT.into(),
            invitation: t.invitation.clone(),
            secret: t.secret().expose().to_owned(),
            destination: t.destination.clone(),
            scope: t.scope.clone(),
            gesture,
        };
        match line::exchange(&self.keys, &code.endpoint, &t.destination.host_id, CLIENT, &ask, until, cancel) {
            Told::NotSent(why) => Outcome::NotSent { why },
            Told::MaybeSent(why) => Outcome::MaybeSent { why },
            Told::Answer(ready, told) => match *told {
                Tell::Paired(paired) if t.matches(self.id(), &paired) => done(&paired, ready.unserved),
                Tell::PairRefused(PairCode::Unknown) => Outcome::MaybeSent { why: Why::Unknown },
                Tell::PairRefused(code) => refused(&json!({ "code": code }), ready.unserved),
                _ => Outcome::MaybeSent { why: Why::Unreadable },
            },
        }
    }

    /// Une lecture : `hello`, `sessions`, `snapshot`, `events` ou `request`.
    pub fn read(&self, ask: ReadAsk, until: Instant, cancel: &Cancel) -> Outcome {
        let ReadAsk { endpoint, target, command, paired } = ask;
        if command.key().is_some() || matches!(command, Command::Receipt { .. }) || !command.bounded() {
            return MALFORMED;
        }
        let host_id = target.host_id.clone();
        match self.call(&endpoint, target, command.clone(), until, cancel) {
            Told::NotSent(why) => Outcome::NotSent { why },
            Told::MaybeSent(why) => Outcome::MaybeSent { why },
            Told::Answer(ready, told) => match *told {
                Tell::Reply(reply) if !self.fits(&host_id, &command, &reply) => named("wrong_host"),
                Tell::Reply(reply) => match (&*reply, &paired) {
                    // Des droits plus larges que ceux de l'association ne viennent pas d'elle.
                    (Reply::Welcome(w), Some(p)) if p.covers(w).is_err() => named("not_paired"),
                    _ => done(&reply, ready.unserved),
                },
                Tell::Refused(refusal) => refused(&refusal, ready.unserved),
                _ => Outcome::MaybeSent { why: Why::Unreadable },
            },
        }
    }

    /// La réponse est-elle celle de cette lecture, de cet hôte ?
    fn fits(&self, host_id: &str, command: &Command, reply: &Reply) -> bool {
        match (command, reply) {
            (Command::Hello, Reply::Welcome(w)) => {
                w.contract == CONTRACT && w.host.id == host_id && w.device == self.id() && w.client == CLIENT
            }
            (Command::Sessions, Reply::Sessions(s)) => s.host.id == host_id && s.sessions.iter().all(|v| v.host_id == host_id),
            (Command::Snapshot { session }, Reply::Snapshot(s)) => s.host.id == host_id && s.session_id == *session,
            (Command::Events { session, .. }, Reply::Page(p)) => p.host.id == host_id && p.session_id == *session,
            (Command::Request { request }, Reply::Request(v)) => v.host_id == host_id && v.request_id == *request,
            _ => false,
        }
    }

    /// Envoie une écriture préparée, une fois. `proof` doit être celle de `ask`, et déjà gardée.
    pub fn write(&self, endpoint: &Endpoint, proof: &Proof, ask: &[u8], until: Instant, cancel: &Cancel) -> Outcome {
        let Ok(Sealed { target, command }) = serde_json::from_slice(ask) else { return MALFORMED };
        let same = command.fingerprint().is_ok_and(|sha| sha == proof.command_sha256)
            && command.key() == Some(proof.key.as_str())
            && target == proof.target;
        if !same {
            return MALFORMED;
        }
        self.settle(proof, self.call(endpoint, target, command, until, cancel))
    }

    /// Relit ce qu'une écriture est devenue. `target` : l'autorisation d'aujourd'hui.
    pub fn receipt(&self, endpoint: &Endpoint, target: Target, proof: &Proof, until: Instant, cancel: &Cancel) -> Outcome {
        if target.host_id != proof.target.host_id {
            return MALFORMED;
        }
        let command = Command::Receipt { key: proof.key.clone() };
        self.settle(proof, self.call(endpoint, target, command, until, cancel))
    }

    fn settle(&self, proof: &Proof, told: Told) -> Outcome {
        match told {
            Told::NotSent(why) => Outcome::NotSent { why },
            Told::MaybeSent(why) => Outcome::MaybeSent { why },
            Told::Answer(ready, told) => match *told {
                Tell::Reply(reply) => match *reply {
                    Reply::Receipt(receipt) if proof.confirms(self.id(), &receipt) => {
                        done(&Reply::Receipt(receipt), ready.unserved)
                    }
                    _ => Outcome::MaybeSent { why: Why::Unreadable },
                },
                Tell::Refused(Refusal { code: Code::Unknown, .. }) => Outcome::MaybeSent { why: Why::Unknown },
                Tell::Refused(refusal) => refused(&refusal, ready.unserved),
                _ => Outcome::MaybeSent { why: Why::Unreadable },
            },
        }
    }

    /// Suit l'hôte jusqu'à la fin de la ligne ; rend le dernier signe, déjà remis à `on`.
    pub fn watch(&self, to: &Endpoint, host_id: &str, name: Option<&str>, cancel: &Cancel, mut on: impl FnMut(&Signal)) -> Signal {
        const GREETING: std::time::Duration = std::time::Duration::from_secs(5);
        let asked = Follow { to, host_id, client: CLIENT, name };
        let end = line::watch(&self.keys, &asked, GREETING, cancel, |signal| on(&signal));
        on(&end);
        end
    }
}
