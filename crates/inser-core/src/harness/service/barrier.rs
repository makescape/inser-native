//! Barrière de relecture d'une place du service, à manipuler sous le verrou du propriétaire.
//! Les poignées restent en mémoire côté propriétaire, sans sérialisation ni diagnostic.
//! Le transport doit retrouver la poignée de la décision, jamais la dernière du client.
use super::Role;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// Profil canonique et rôle effectif. L'incarnation est propre au démarrage, même si
/// le registre a été restauré. Le client vivant garde son identité entre deux sockets.
#[derive(Clone)]
pub(super) struct Scope {
    pub profile: PathBuf,
    pub generation: u64,
    pub incarnation: [u8; 32],
    pub client: [u8; 32],
    pub connection: u64,
    pub role: Role,
}

#[derive(Clone)]
pub(super) struct Subscription {
    scope: Arc<Scope>,
    epoch: u64,
}

impl Subscription {
    // Deux places successives peuvent avoir les mêmes numéros. Seules les
    // poignées issues de la même place partagent cette allocation.
    fn matches(&self, scope: &Arc<Scope>, epoch: u64) -> bool {
        self.epoch == epoch && Arc::ptr_eq(&self.scope, scope)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Read {
    Snapshot,
    Replay { after: u64 },
}

/// Uniquement après succès de l'instantané ou du rattrapage.
pub(super) struct Receipt {
    subscription: Subscription,
}

/// Dernière projection attestée par le client, distincte du curseur livré.
pub(super) struct Proof {
    subscription: Subscription,
    cursor: u64,
}

/// Témoin du propriétaire consommé à la reconnexion. Ne transporte aucun droit.
pub(super) struct Detached(Proof);

#[derive(Clone)]
pub(super) struct Permit(Subscription);

enum Phase {
    Required,
    Reading,
    Delivered,
    Applied(u64),
}

pub(super) struct Barrier {
    scope: Arc<Scope>,
    epoch: u64,
    through: u64,
    phase: Phase,
}

impl Barrier {
    pub(super) fn new(scope: Scope) -> Self {
        Self { scope: Arc::new(scope), epoch: 0, through: 0, phase: Phase::Required }
    }

    fn subscription(&self) -> Subscription {
        Subscription { scope: self.scope.clone(), epoch: self.epoch }
    }

    pub(super) fn current(&self, sub: &Subscription) -> bool {
        !matches!(self.phase, Phase::Required) && sub.matches(&self.scope, self.epoch)
    }

    /// Commence avant toute lecture asynchrone. Seul le premier abonnement d'une
    /// nouvelle connexion peut consommer le témoin de la précédente.
    pub(super) fn subscribe(
        &mut self,
        head: u64,
        resume: Option<(Detached, &Proof)>,
        journal: impl IntoIterator<Item = u64>,
    ) -> Option<(Subscription, Read)> {
        self.phase = Phase::Required;
        self.epoch = self.epoch.checked_add(1)?;
        let mut read = Read::Snapshot;
        if let Some((Detached(last), proof)) = resume {
            let previous = &last.subscription.scope;
            if self.epoch == 1 && proof.subscription.matches(previous, last.subscription.epoch)
                && proof.cursor == last.cursor && previous.connection != self.scope.connection
                && previous.profile == self.scope.profile && previous.generation == self.scope.generation
                && previous.incarnation == self.scope.incarnation && previous.client == self.scope.client
                && previous.role == self.scope.role && continuous(last.cursor, head, journal)
            {
                read = Read::Replay { after: last.cursor };
            }
        }
        self.through = head;
        self.phase = Phase::Reading;
        Some((self.subscription(), read))
    }

    /// Une perte en direct invalide la projection. Une réponse de l'ancien flux
    /// ne doit en revanche pas perturber le nouvel abonnement.
    pub(super) fn event(&mut self, sub: &Subscription, seq: u64) -> bool {
        if !self.current(sub) {
            return false;
        }
        if self.through.checked_add(1) != Some(seq) {
            self.phase = Phase::Required;
            return false;
        }
        self.through = seq;
        true
    }

    pub(super) fn delivered(&mut self, sub: &Subscription) -> Option<Receipt> {
        if !self.current(sub) || !matches!(self.phase, Phase::Reading) {
            return None;
        }
        self.phase = Phase::Delivered;
        Some(Receipt { subscription: sub.clone() })
    }

    /// Attestation explicite après application de la lecture et des événements
    /// concurrents. Un retard peut se résorber sans recommencer l'instantané.
    pub(super) fn applied(&mut self, receipt: &Receipt, cursor: u64) -> Option<(Proof, Option<Permit>)> {
        let sub = &receipt.subscription;
        if !self.current(sub) || !matches!(self.phase, Phase::Delivered) || cursor != self.through {
            return None;
        }
        self.phase = Phase::Applied(cursor);
        let permit = (self.scope.role == Role::Writer).then(|| Permit(sub.clone()));
        Some((Proof { subscription: sub.clone(), cursor }, permit))
    }

    pub(super) fn advance(&mut self, proof: &Proof, seq: u64) -> Option<Proof> {
        if !self.current(&proof.subscription) || !matches!(self.phase, Phase::Applied(at) if at == proof.cursor)
            || proof.cursor.checked_add(1) != Some(seq) || seq > self.through
        {
            return None;
        }
        self.phase = Phase::Applied(seq);
        Some(Proof { subscription: proof.subscription.clone(), cursor: seq })
    }

    /// Contrôle supplémentaire au point d'admission, après le contrôle de l'écrivain.
    pub(super) fn allows(&self, permit: &Permit) -> bool {
        self.scope.role == Role::Writer && matches!(self.phase, Phase::Applied(_)) && self.current(&permit.0)
    }

    pub(super) fn revoke(&mut self, sub: &Subscription) -> bool {
        if !self.current(sub) {
            return false;
        }
        self.phase = Phase::Required;
        true
    }

    /// Prise de main sur place, avec le champ writer de l'état verrouillé.
    pub(super) fn promote(&mut self, sub: &Subscription, writer: &mut Option<u64>) -> bool {
        if writer.is_some() || self.scope.role != Role::Reader || !self.revoke(sub) {
            return false;
        }
        *writer = Some(self.scope.connection);
        Arc::make_mut(&mut self.scope).role = Role::Writer;
        true
    }

    pub(super) fn detach(self) -> Option<Detached> {
        let Phase::Applied(cursor) = self.phase else { return None };
        Some(Detached(Proof { subscription: self.subscription(), cursor }))
    }
}

/// Le journal borné peut encore contenir le préfixe déjà appliqué.
fn continuous(after: u64, head: u64, journal: impl IntoIterator<Item = u64>) -> bool {
    let mut through = after;
    for seq in journal.into_iter().skip_while(|seq| *seq <= after) {
        if through.checked_add(1) != Some(seq) {
            return false;
        }
        through = seq;
    }
    through == head
}
