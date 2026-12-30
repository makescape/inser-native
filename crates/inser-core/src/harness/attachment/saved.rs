//! Ce qu'un hôte réel garde de son [`Authority`] d'un lancement à l'autre, et ce qu'il y rafraîchit.
//!
//! Les données de travail (projets, sessions, journaux, demandes) ne sont **jamais** gardées ici :
//! elles viennent de la source vivante à chaque appel ([`Authority::refresh`]). Seuls les droits,
//! les reçus et le registre des invitations persistent. Le secret d'une invitation n'y figure pas,
//! seulement son empreinte.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{mobile, pairing, Authority, Grant, Operation, Receipt, SessionSource, MAX_RECEIPTS};

/// Appareils gardés au plus. Au-delà, le plus ancien accès sans effet cède sa place.
pub const MAX_DEVICES: usize = 64;

/// Les droits, reçus et invitations d'un hôte, tels qu'ils sont écrits.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAuthority {
    owner_generation: u64,
    next_grant: u32,
    admitted: u32,
    grants: Vec<Grant>,
    receipts: Vec<Receipt>,
    /// Absent d'un fichier écrit avant que l'hôte les garde.
    #[serde(default)]
    spent: Vec<SpentKey>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    forgot: BTreeMap<String, i64>,
    pairing: pairing::Ledger,
}

/// Une clé dite inconnue à son appareil : elle n'agit plus.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpentKey {
    device: String,
    key: String,
    at_ms: i64,
}

impl Authority {
    pub fn save(&self) -> SavedAuthority {
        SavedAuthority {
            owner_generation: self.owner_generation,
            next_grant: self.next_grant,
            admitted: self.admitted,
            grants: self.grants.values().cloned().collect(),
            receipts: self.receipts.values().cloned().collect(),
            spent: self
                .spent
                .iter()
                .map(|((device, key), at_ms)| SpentKey { device: device.clone(), key: key.clone(), at_ms: *at_ms })
                .collect(),
            forgot: self.forgot.clone(),
            pairing: self.pairing.clone(),
        }
    }

    /// Reprend les droits gardés pour **ce même** hôte et ce même profil. `None` : le fichier ne
    /// se tient pas (autre hôte, version d'autorisation en avance, doublon, trop de reçus). Mieux
    /// vaut alors ne rien servir que servir à moitié.
    pub fn restore(id: &str, label: &str, profile: &str, saved: SavedAuthority, now_ms: i64) -> Option<Self> {
        let SavedAuthority { owner_generation, next_grant, admitted, grants, receipts, spent, forgot, pairing } = saved;
        let devices: BTreeSet<&str> = grants.iter().map(|g| g.device.as_str()).collect();
        let coherent = owner_generation > 0
            && devices.len() == grants.len()
            && receipts.len() <= MAX_RECEIPTS
            && grants.iter().all(|g| {
                g.host_id == id
                    && g.profile == profile
                    && g.owner_generation <= owner_generation
                    && (1..=next_grant).contains(&g.grant_version)
            })
            && receipts.iter().all(|r| r.host_id == id && devices.contains(r.device.as_str()))
            && spent.iter().all(|s| devices.contains(s.device.as_str()))
            && forgot.keys().all(|device| devices.contains(device.as_str()));
        if !coherent {
            return None;
        }
        let mut authority = Self::new(empty(id, label), profile, owner_generation, [], now_ms);
        authority.next_grant = next_grant;
        authority.admitted = admitted;
        authority.grants = grants.into_iter().map(|g| (g.device.clone(), g)).collect();
        authority.receipts = receipts
            .into_iter()
            .map(|r| ((r.device.clone(), r.key.clone()), r))
            .collect();
        authority.spent = spent.into_iter().map(|s| ((s.device, s.key), s.at_ms)).collect();
        authority.forgot = forgot;
        authority.pairing = pairing;
        Some(authority)
    }

    /// Un hôte neuf, sans donnée : la première génération de son propriétaire.
    pub fn fresh(id: &str, label: &str, profile: &str, now_ms: i64) -> Self {
        Self::new(empty(id, label), profile, 1, [], now_ms)
    }

    /// Remplace la projection par ce que la source vivante sert maintenant.
    pub fn refresh(
        &mut self,
        offered: BTreeSet<Operation>,
        projects: Vec<mobile::ProjectSource>,
        sessions: Vec<SessionSource>,
        requests: Vec<mobile::RequestSource>,
    ) {
        self.offered = offered;
        self.source.projects = projects;
        self.source.sessions = sessions;
        self.source.requests = requests;
    }

    pub fn set_label(&mut self, label: &str) {
        self.source.label = label.into();
    }

    /// Les projets qu'un appareil peut lire maintenant. `None` : aucun accès en vigueur.
    pub fn projects_of(&self, device: &str) -> Option<&BTreeSet<String>> {
        let grant = self.grants.get(device)?;
        let valid = !grant.revoked
            && grant.owner_generation == self.owner_generation
            && (grant.granted_at_ms..grant.expires_at_ms).contains(&self.now_ms);
        valid.then_some(&grant.projects)
    }

    /// Le reçu gardé d'une clé, sans contrôle d'accès : pour l'hôte lui-même.
    pub fn receipt_of(&self, device: &str, key: &str) -> Option<&Receipt> {
        self.receipts.get(&(device.to_owned(), key.to_owned()))
    }

    /// Retire un reçu dont l'effet n'a **pas** eu lieu : la source a refusé avant d'agir.
    pub fn retract(&mut self, device: &str, key: &str) -> bool {
        let gone = self.receipts.remove(&(device.to_owned(), key.to_owned())).is_some();
        if gone {
            self.admitted = self.admitted.saturating_sub(1);
        }
        gone
    }

    /// Libère ce qui ne peut plus servir : les plus anciens accès sans effet au-delà de
    /// [`MAX_DEVICES`], avec leurs reçus et leurs clés. Un accès échu ou retiré qui est encore là garde
    /// les siens : s'il revient, l'hôte peut lui dire ce que ses actions sont devenues.
    pub fn tidy(&mut self) {
        let live: BTreeSet<String> = self
            .grants
            .keys()
            .filter(|d| self.projects_of(d).is_some())
            .cloned()
            .collect();
        let mut idle: BTreeMap<u32, String> = self
            .grants
            .values()
            .filter(|g| !live.contains(&g.device))
            .map(|g| (g.grant_version, g.device.clone()))
            .collect();
        while self.grants.len() > MAX_DEVICES {
            let Some((_, device)) = idle.pop_first() else { break };
            self.grants.remove(&device);
        }
        self.receipts.retain(|(device, _), _| self.grants.contains_key(device));
        self.spent.retain(|(device, _), _| self.grants.contains_key(device));
        self.forgot.retain(|device, _| self.grants.contains_key(device));
    }
}

fn empty(id: &str, label: &str) -> mobile::HostSource {
    mobile::HostSource {
        id: id.into(),
        label: label.into(),
        offered: Vec::new(),
        projects: Vec::new(),
        sessions: Vec::new(),
        requests: Vec::new(),
    }
}
