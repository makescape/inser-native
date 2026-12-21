//! Double en mémoire de plusieurs hôtes `inser.attach/1`. Compilé pour les tests et sous la
//! feature `automation` seulement : aucun réseau, port, secret, profil ni machine réels. Il
//! achemine un appel vers l'[`Authority`] désignée par `target.hostId`, et seulement elle, et
//! simule la coupure, la version incompatible, la disparition et la réponse perdue.

use super::{Authority, Call, Event, Failure, Refusal, Reply, Transport};
use crate::harness::mobile::SessionSource;

/// L'état du lien vers un hôte du double.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostLink {
    Online,
    /// Rien n'est remis.
    Offline,
    /// L'hôte parle une autre version : tout appel est refusé `contract_incompatible`.
    Incompatible,
}

struct Host {
    authority: Authority,
    link: HostLink,
    /// La prochaine réponse à une mutation est perdue après admission.
    lose_next: bool,
}

pub struct Double {
    hosts: Vec<Host>,
}

impl Double {
    pub fn new(authorities: Vec<Authority>) -> Self {
        Self {
            hosts: authorities
                .into_iter()
                .map(|authority| Host {
                    authority,
                    link: HostLink::Online,
                    lose_next: false,
                })
                .collect(),
        }
    }

    fn host(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|h| !id.is_empty() && h.authority.id() == id)
    }

    fn host_mut(&mut self, id: &str) -> Option<&mut Host> {
        self.hosts.iter_mut().find(|h| !id.is_empty() && h.authority.id() == id)
    }

    pub fn authority(&self, id: &str) -> Option<&Authority> {
        self.host(id).map(|h| &h.authority)
    }

    pub fn authority_mut(&mut self, id: &str) -> Option<&mut Authority> {
        self.host_mut(id).map(|h| &mut h.authority)
    }

    pub fn authorities(&self) -> impl Iterator<Item = &Authority> {
        self.hosts.iter().map(|h| &h.authority)
    }

    pub fn set_link(&mut self, id: &str, link: HostLink) {
        if let Some(host) = self.host_mut(id) {
            host.link = link;
        }
    }

    /// L'hôte disparaît : ses appels deviennent injoignables, aucun autre ne les reprend.
    pub fn remove(&mut self, id: &str) {
        self.hosts.retain(|h| h.authority.id() != id);
    }

    /// La prochaine réponse à une mutation sera perdue, après son admission par l'hôte.
    pub fn lose_next_answer(&mut self, id: &str) {
        if let Some(host) = self.host_mut(id) {
            host.lose_next = true;
        }
    }
}

impl Transport for Double {
    fn call(&mut self, call: &Call) -> Result<Result<Reply, Refusal>, Failure> {
        let host = self.host_mut(&call.target.host_id).ok_or(Failure::Unreachable)?;
        match host.link {
            HostLink::Offline => Err(Failure::Unreachable),
            HostLink::Incompatible => Ok(Err(Refusal {
                supported: Some(vec!["inser.attach/2".into()]),
                ..Refusal::new(super::Code::ContractIncompatible)
            })),
            HostLink::Online => {
                let answer = host.authority.answer(call);
                let write = call.command.needs().is_some_and(|op| op.writes());
                if write && host.lose_next {
                    host.lose_next = false;
                    return Err(Failure::Lost);
                }
                Ok(answer)
            }
        }
    }
}

/// Le travail local de l'hôte, hors de tout appareil : réponses, purge du journal, nouvelle
/// époque, nouvelle session. Réservé au double.
impl Authority {
    pub fn work(&mut self, session: &str, text: &str) {
        let turn = self.session(session).map(|s| s.turn);
        self.source.append(
            session,
            Event {
                seq: 0,
                kind: "message".into(),
                turn,
                request_id: None,
                revision: None,
                text: Some(text.into()),
            },
        );
    }

    /// Ne garde que les événements à partir de `retained_from`.
    pub fn compact(&mut self, session: &str, retained_from: u64) {
        if let Some(s) = self.source.sessions.iter_mut().find(|s| s.id == session) {
            s.journal.events.retain(|e| e.seq >= retained_from);
            s.journal.retained_from = retained_from;
        }
    }

    /// Nouvelle époque du journal (`ep-x` → `ep-x-2` → `ep-x-3`) : tout curseur antérieur tombe.
    pub fn new_epoch(&mut self, session: &str) {
        if let Some(s) = self.source.sessions.iter_mut().find(|s| s.id == session) {
            let epoch = &s.journal.epoch;
            let (base, n) = match epoch.rsplit_once('-') {
                Some((base, n)) if n.parse::<u32>().is_ok() => (base.to_owned(), n.parse::<u32>().unwrap_or(1)),
                _ => (epoch.clone(), 1),
            };
            s.journal.epoch = format!("{base}-{}", n + 1);
        }
    }

    pub fn insert_session(&mut self, session: SessionSource) {
        self.source.sessions.push(session);
    }
}
