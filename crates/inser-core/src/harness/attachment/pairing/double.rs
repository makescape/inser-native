//! Double en mémoire de la ligne entre des appareils et plusieurs hôtes, pour l'association et
//! les appels `inser.attach/1`. Compilé pour les tests et sous la feature `automation`
//! seulement : aucun réseau, port, secret, profil ni machine réels. Un geste d'association est
//! acheminé vers l'hôte de sa destination, et seulement lui. La coupure et la réponse perdue
//! sont simulées.

use std::collections::BTreeSet;

use super::super::double::Double;
use super::super::{Authority, Call, Failure, Refusal, Reply, Transport};
use super::{PairCall, PairCode, PairTransport, Paired};

pub struct Line {
    hosts: Double,
    offline: BTreeSet<String>,
    lose: BTreeSet<String>,
}

impl Line {
    pub fn new(authorities: Vec<Authority>) -> Self {
        Self {
            hosts: Double::new(authorities),
            offline: BTreeSet::new(),
            lose: BTreeSet::new(),
        }
    }

    pub fn authority(&self, id: &str) -> Option<&Authority> {
        self.hosts.authority(id)
    }

    pub fn authority_mut(&mut self, id: &str) -> Option<&mut Authority> {
        self.hosts.authority_mut(id)
    }

    /// Coupe ou rétablit le lien vers un hôte : rien n'est remis tant qu'il est coupé.
    pub fn set_online(&mut self, id: &str, online: bool) {
        if online {
            self.offline.remove(id);
        } else {
            self.offline.insert(id.to_owned());
        }
    }

    pub fn is_online(&self, id: &str) -> bool {
        !self.offline.contains(id)
    }

    /// La prochaine réponse à un geste d'association sera perdue, après son traitement par l'hôte.
    pub fn lose_next_pairing(&mut self, id: &str) {
        self.lose.insert(id.to_owned());
    }
}

impl PairTransport for Line {
    fn pair(&mut self, call: &PairCall) -> Result<Result<Paired, PairCode>, Failure> {
        let id = call.destination.host_id.clone();
        if self.offline.contains(&id) {
            return Err(Failure::Unreachable);
        }
        let host = self.hosts.authority_mut(&id).ok_or(Failure::Unreachable)?;
        let answer = host.pair(call);
        if self.lose.remove(&id) {
            return Err(Failure::Lost);
        }
        Ok(answer)
    }
}

impl Transport for Line {
    fn call(&mut self, call: &Call) -> Result<Result<Reply, Refusal>, Failure> {
        if self.offline.contains(&call.target.host_id) {
            return Err(Failure::Unreachable);
        }
        self.hosts.call(call)
    }
}
