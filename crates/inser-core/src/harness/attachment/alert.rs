//! US45 · AC-45.4 · la notification minimale d'une demande, **construite et jamais envoyée**.
//!
//! La charge est exactement celle du contrat mobile (`{ "contract", "alert" }`) : un identifiant
//! aléatoire, par appareil et par demande. Ni titre, ni chemin, ni texte, ni nom d'hôte, ni
//! identifiant de session ou de demande. Le lien entre l'alerte et la demande reste sur l'hôte et
//! n'est rendu qu'à l'appareil qui y a encore droit, sans action.
//!
//! Aucun service de notification n'est configuré : [`AlertBook::prepare`] range la charge sur
//! l'hôte, rien ne la transmet.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use super::{Authority, Code, Refusal};
use crate::harness::mobile::{AlertPayload, AlertRef, CONTRACT};

/// Alertes gardées au plus ; la plus ancienne cède sa place.
pub const MAX_ALERTS: usize = 256;
const ID_BYTES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Prepared {
    alert: String,
    device: String,
    request: String,
}

/// Les alertes préparées par un hôte.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AlertBook(VecDeque<Prepared>);

impl AlertBook {
    /// La charge d'une demande pour un appareil. La même demande garde la même alerte. `random`
    /// remplit l'identifiant ; un échec ne prépare rien.
    pub fn prepare(&mut self, device: &str, request: &str, random: impl FnOnce(&mut [u8]) -> bool) -> Option<AlertPayload> {
        if let Some(known) = self.0.iter().find(|p| p.device == device && p.request == request) {
            return Some(payload(&known.alert));
        }
        let mut bytes = [0u8; ID_BYTES];
        if !random(&mut bytes) {
            return None;
        }
        let alert: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        if self.0.len() >= MAX_ALERTS {
            self.0.pop_front();
        }
        self.0.push_back(Prepared { alert: alert.clone(), device: device.into(), request: request.into() });
        Some(payload(&alert))
    }

    /// Les charges préparées pour un appareil, de la plus ancienne à la plus récente.
    pub fn of(&self, device: &str) -> Vec<AlertPayload> {
        self.0.iter().filter(|p| p.device == device).map(|p| payload(&p.alert)).collect()
    }

    /// Un appareil retiré ne garde aucune alerte.
    pub fn forget(&mut self, device: &str) {
        self.0.retain(|p| p.device != device);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Ouvre une alerte : la référence de la demande, relue sous les droits en vigueur. Une alerte
    /// d'un autre appareil, inconnue ou hors périmètre reçoit la même réponse. Rien n'est exécuté.
    pub fn open(&self, on: &Authority, device: &str, alert: &str) -> Result<AlertRef, Refusal> {
        let missing = || Refusal::new(Code::NotFound);
        let known = self.0.iter().find(|p| p.device == device && p.alert == alert).ok_or_else(missing)?;
        on.projects_of(device).ok_or_else(missing)?;
        let grant = on.grant(device).ok_or_else(missing)?;
        on.source()
            .alert_target(&on.access(grant), &known.request)
            .map_err(Refusal::from_mobile)
    }
}

fn payload(alert: &str) -> AlertPayload {
    AlertPayload { contract: CONTRACT.into(), alert: alert.into() }
}

#[cfg(test)]
mod tests {
    use super::super::{ClientKind, Consent, Operation, SessionSource};
    use super::*;
    use crate::harness::mobile::{JournalSource, ProjectSource, RequestSource};

    const NOW: i64 = 1_800_000_000_000;

    fn host() -> Authority {
        let mut a = Authority::fresh("h-1", "Atelier de Kevin", "profil", NOW);
        let session = |id: &str, project: &str| SessionSource {
            id: id.into(),
            project: project.into(),
            title: "Corriger la paie".into(),
            state: "running".into(),
            turn: 1,
            journal: JournalSource { epoch: "e".into(), retained_from: 1, events: Vec::new() },
        };
        let request = |id: &str, session: &str| RequestSource {
            id: id.into(),
            session: session.into(),
            turn: 1,
            revision: 1,
            effect: "fs.write".into(),
            summary: "/Users/moi/paie.rs".into(),
            sensitive: true,
            deny_only: false,
            expires_at_ms: NOW + 1_000,
            diff: vec!["+secret".into()],
            resolution: None,
        };
        a.refresh(
            Operation::ALL.into(),
            ["p-1", "p-2"].map(|id| ProjectSource { id: id.into(), label: "paie".into() }).into(),
            vec![session("s-1", "p-1"), session("s-2", "p-2")],
            vec![request("r-1", "s-1"), request("r-2", "s-2")],
        );
        for device in ["phone", "tablet"] {
            a.consent(Consent {
                device: device.into(),
                account: "uid-501".into(),
                client: ClientKind::Mobile,
                host_id: "h-1".into(),
                profile: "profil".into(),
                owner_generation: 1,
                projects: ["p-1".to_owned()].into(),
                operations: [Operation::SessionsRead].into(),
                duration_ms: 10_000,
            })
            .unwrap();
        }
        a
    }

    fn fill(seed: u8) -> impl Fn(&mut [u8]) -> bool {
        move |bytes| {
            bytes.fill(seed);
            true
        }
    }

    #[test]
    fn the_payload_is_the_mobile_contract_with_an_opaque_name_only() {
        let mut book = AlertBook::default();
        let payload = book.prepare("phone", "r-1", fill(7)).unwrap();
        let json = serde_json::to_string(&payload).unwrap();
        assert_eq!(json, format!(r#"{{"contract":"inser.mobile/1","alert":"{}"}}"#, "07".repeat(16)));
        assert_eq!(book.prepare("phone", "r-1", fill(9)).unwrap(), payload);
        assert!(book.prepare("phone", "r-3", |_| false).is_none(), "sans aléa, rien n'est préparé");
        assert_eq!(serde_json::from_str::<AlertBook>(&serde_json::to_string(&book).unwrap()).unwrap(), book);
    }

    #[test]
    fn an_alert_opens_the_request_for_its_device_under_its_current_rights_and_acts_on_nothing() {
        let mut on = host();
        let mut book = AlertBook::default();
        let mine = book.prepare("phone", "r-1", fill(1)).unwrap().alert;
        let hidden = book.prepare("phone", "r-2", fill(2)).unwrap().alert;
        let target = book.open(&on, "phone", &mine).unwrap();
        assert_eq!((target.session_id.as_str(), target.request_id.as_str()), ("s-1", "r-1"));
        let refused = |book: &AlertBook, on: &Authority, device: &str, alert: &str| book.open(on, device, alert).unwrap_err().code;
        // Un autre appareil, un nom inconnu et un projet hors des droits se ressemblent.
        assert_eq!(refused(&book, &on, "tablet", &mine), Code::NotFound);
        assert_eq!(refused(&book, &on, "phone", "00"), Code::NotFound);
        assert_eq!(refused(&book, &on, "phone", &hidden), Code::NotFound);
        assert_eq!(on.admitted(), 0);
        on.revoke("phone");
        assert_eq!(refused(&book, &on, "phone", &mine), Code::NotFound);
        book.forget("phone");
        assert!(book.of("phone").is_empty());
        for n in 0..=MAX_ALERTS {
            book.prepare("tablet", &format!("r{n}"), |b| { b[..8].copy_from_slice(&(n as u64).to_be_bytes()); true });
        }
        assert_eq!(book.of("tablet").len(), MAX_ALERTS);
    }
}
