//! MOB-02 · DEV-INS-74 · associer un appareil et gérer ses droits depuis le poste.
//!
//! Extension de l'[`Authority`] US44, sans E/S :
//!
//! - **Invitation à usage unique** ([`Authority::invite`]) : le propriétaire choisit sur l'hôte le
//!   compte, le type de client, les projets, les opérations, la durée de l'accès et la durée de
//!   validité de l'invitation. L'hôte ne garde que l'empreinte SHA-256 du secret, jamais le secret.
//!   Le [`Ticket`] remis hors bande à l'appareil porte la destination complète et la portée.
//! - **Réclamation** ([`Authority::pair`]) : l'appareil présente l'invitation, son secret, la
//!   destination et la portée qu'il a lues. L'hôte vérifie à chaque geste le contrat, l'hôte, le
//!   secret, l'état de l'invitation, la génération du propriétaire, son horloge, le profil, le
//!   compte, le type de client, puis la portée **à l'identique** : ni plus ni moins que l'offre.
//!   Une invitation consommée, expirée, annulée, verrouillée ou d'une autre génération n'ajoute
//!   aucun appareil. Le même appareil qui relit (ou rejoue à l'identique) obtient le même reçu,
//!   sans nouvelle autorisation.
//! - **Côté appareil** ([`Enrollment`]) : un seul geste à la fois, aucun renvoi à l'aveugle. Une
//!   réponse perdue laisse l'association **incertaine** jusqu'à la relecture du reçu. Un reçu qui
//!   ne correspond pas exactement au ticket n'est jamais utilisé. Après reconnexion, les droits
//!   relus (`hello`) ne doivent jamais dépasser ceux du reçu ([`Enrollment::confirm`]).
//! - **Droits** : [`Authority::restrict`] ne peut que réduire, sans prolonger l'échéance. Élargir
//!   exige une nouvelle invitation, donc un nouveau consentement des deux côtés. Chaque
//!   changement (accord, restriction, retrait) laisse un [`RightsChange`] relisible, marqué pris
//!   en compte quand l'appareil relit la nouvelle version ou reçoit son refus.
//! - **Contrôle à chaque appel** : l'hôte relit l'autorisation en vigueur dans
//!   [`Authority::answer`]. Une copie de [`Grant::mobile_access`] ne sert jamais une requête.
//!
//! **Aucun transport ne relie un vrai téléphone** ([`pairing_availability`]). En développement, celui du
//! simulateur passe par la porte de `attachment::link`, réservée à cette machine. Le même domaine associe deux copies d'Inser d'une machine par `attachment::link`. Le double ([`double`]) et le banc de
//! recette ([`PairBench`], `INSER_PAIR_RECIPE=mob02`) ne sont compilés qu'en test ou sous la
//! feature `automation`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::client::Desk;
use super::{
    valid_id, Authority, ClientKind, Code, Consent, Failure, Grant, Operation, Refusal, Unavailable, Welcome, CONTRACT,
};
use crate::i18n::tr;

#[cfg(feature = "host")]
mod bench;
#[cfg(any(all(test, feature = "host"), feature = "automation"))]
pub mod double;
#[cfg(all(test, feature = "host"))]
mod tests;

#[cfg(feature = "host")]
pub use bench::{recipe_requested, DeviceSide, PairBench, ThreadSeen, PHONE_RECIPE, RECIPE_ENV, RECIPE_VALUE, TABLET_RECIPE};

/// Validité maximale d'une invitation : 15 minutes, jugée par l'horloge de l'hôte.
pub const INVITATION_MAX_MS: i64 = 15 * 60_000;
/// Longueur minimale du secret d'invitation, en octets ASCII visibles.
pub const SECRET_MIN_BYTES: usize = 32;
const SECRET_MAX_BYTES: usize = 256;
/// Secrets erronés tolérés avant le verrouillage définitif d'une invitation.
pub const MAX_ATTEMPTS: u8 = 5;
/// Invitations en attente au plus par hôte.
pub const MAX_PENDING: usize = 16;
const MAX_STORED: usize = 256;

/// Le secret d'une invitation. Effacé de la mémoire à la libération, jamais affiché, jamais
/// sérialisé. L'hôte n'en garde que l'empreinte.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Un secret de 32 à 256 caractères ASCII visibles, sans espace.
    pub fn new(value: &str) -> Option<Self> {
        let ok = (SECRET_MIN_BYTES..=SECRET_MAX_BYTES).contains(&value.len())
            && value.bytes().all(|b| b.is_ascii_graphic());
        ok.then(|| Self(Zeroizing::new(value.to_owned())))
    }

    /// Pour la remise hors bande (code ou QR) seulement.
    pub fn expose(&self) -> &str {
        &self.0
    }

    fn digest(&self) -> String {
        crate::catalog::sha256_of_bytes(self.0.as_bytes())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<masqué>)")
    }
}

/// Comparaison en temps constant de deux empreintes de même longueur.
fn same_digest(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Ce que l'accès couvre : projets, opérations et durée, toujours explicites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub projects: BTreeSet<String>,
    pub operations: BTreeSet<Operation>,
    pub duration_ms: i64,
}

/// À qui et où l'accès est donné : hôte, profil, génération du propriétaire, compte, client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    pub host_id: String,
    pub profile: String,
    pub owner_generation: u64,
    pub account: String,
    pub client: ClientKind,
}

/// Le choix du propriétaire sur l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub account: String,
    pub client: ClientKind,
    pub scope: Scope,
    /// Validité de l'invitation, de 1 ms à [`INVITATION_MAX_MS`].
    pub ttl_ms: i64,
}

/// L'état d'une invitation vu par le propriétaire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InvitationState {
    Pending,
    Consumed,
    Cancelled,
    Expired,
    /// Trop de secrets erronés : définitivement refusée.
    Locked,
    /// Émise par une génération de propriétaire précédente.
    Stale,
}

impl InvitationState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => tr("Waiting for the device", "En attente de l'appareil"),
            Self::Consumed => tr("Used", "Utilisée"),
            Self::Cancelled => tr("Cancelled", "Annulée"),
            Self::Expired => tr("Expired", "Expirée"),
            Self::Locked => tr("Locked after wrong codes", "Verrouillée après des codes erronés"),
            Self::Stale => tr("From a previous owner", "D'un ancien propriétaire"),
        }
    }
}

/// Une invitation telle que le propriétaire la relit. Ni secret ni empreinte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvitationView {
    pub id: String,
    pub destination: Destination,
    pub scope: Scope,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub state: InvitationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// Ce que l'appareil reçoit hors bande : la destination, la portée et le secret.
#[derive(Clone)]
pub struct Ticket {
    pub invitation: String,
    /// Libellé d'affichage de l'hôte ; jamais une identité.
    pub label: String,
    pub destination: Destination,
    pub scope: Scope,
    // L’heure du reçu et ces bornes proviennent du même hôte.
    issued_at_ms: i64,
    expires_at_ms: i64,
    secret: Secret,
}

impl Ticket {
    pub fn secret(&self) -> &Secret {
        &self.secret
    }

    /// Fin de validité de l'invitation, à l'horloge de l'hôte.
    pub fn expires_at_ms(&self) -> i64 {
        self.expires_at_ms
    }

    pub fn issued_at_ms(&self) -> i64 {
        self.issued_at_ms
    }

    /// Reconstruit un ticket reçu hors bande ([`super::link::code`]). Les bornes et la portée sont
    /// vérifiées par l'hôte à la réclamation, puis le reçu est comparé à ce ticket.
    pub fn received(
        invitation: String,
        label: String,
        destination: Destination,
        scope: Scope,
        validity: (i64, i64),
        secret: Secret,
    ) -> Option<Self> {
        let ok = valid_id(&invitation)
            && valid_id(&destination.host_id)
            && valid_id(&destination.profile)
            && valid_id(&destination.account)
            && validity.0 < validity.1;
        ok.then_some(Self {
            invitation,
            label,
            destination,
            scope,
            issued_at_ms: validity.0,
            expires_at_ms: validity.1,
            secret,
        })
    }
}

impl Ticket {
    /// Ce reçu est-il exactement celui de ce ticket, pour l'appareil `device` ?
    pub fn matches(&self, device: &str, r: &Paired) -> bool {
        let d = &self.destination;
        let projects: BTreeSet<String> = r.projects.iter().cloned().collect();
        let operations: BTreeSet<Operation> = r.operations.iter().copied().collect();
        r.invitation == self.invitation
            && r.host_id == d.host_id
            && r.profile == d.profile
            && r.owner_generation == d.owner_generation
            && r.account == d.account
            && r.client == d.client
            && r.device == device
            && r.grant_version > 0
            && (self.issued_at_ms..self.expires_at_ms).contains(&r.at_ms)
            && projects.len() == r.projects.len()
            && operations.len() == r.operations.len()
            && projects == self.scope.projects
            && operations == self.scope.operations
            && r.at_ms.checked_add(self.scope.duration_ms) == Some(r.expires_at_ms)
    }
}

impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticket")
            .field("invitation", &self.invitation)
            .field("label", &self.label)
            .field("destination", &self.destination)
            .field("scope", &self.scope)
            .field("secret", &self.secret)
            .finish()
    }
}

/// Une invitation émise : sa vue pour le propriétaire et le ticket à remettre une fois.
#[derive(Debug)]
pub struct Issued {
    pub view: InvitationView,
    pub ticket: Ticket,
}

/// Réclamer l'accès, ou relire le reçu d'une réclamation dont la réponse a été perdue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    Claim,
    /// Ne consomme rien et ne crée rien.
    Receipt,
}

/// Un geste d'association. Appareil, compte et type de client viennent de l'authentification
/// du transport ; destination et portée sont celles que l'appareil a lues sur le ticket.
#[derive(Clone)]
pub struct PairCall {
    pub contract: String,
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub invitation: String,
    pub secret: Secret,
    pub destination: Destination,
    pub scope: Scope,
    pub gesture: Gesture,
}

impl PairCall {
    pub fn new(ticket: &Ticket, device: &str, account: &str, client: ClientKind, gesture: Gesture) -> Self {
        Self {
            contract: CONTRACT.into(),
            device: device.into(),
            account: account.into(),
            client,
            invitation: ticket.invitation.clone(),
            secret: ticket.secret.clone(),
            destination: ticket.destination.clone(),
            scope: ticket.scope.clone(),
            gesture,
        }
    }

    /// L'identité du réclamant et ce qu'il a lu, sans le secret ni le geste.
    fn fingerprint(&self) -> String {
        let claimed = (
            &self.contract,
            &self.device,
            &self.account,
            self.client,
            &self.invitation,
            &self.destination,
            &self.scope,
        );
        serde_json::to_vec(&claimed)
            .map(|bytes| crate::catalog::sha256_of_bytes(&bytes))
            .unwrap_or_default()
    }
}

impl fmt::Debug for PairCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairCall")
            .field("contract", &self.contract)
            .field("device", &self.device)
            .field("account", &self.account)
            .field("client", &self.client)
            .field("invitation", &self.invitation)
            .field("secret", &self.secret)
            .field("destination", &self.destination)
            .field("scope", &self.scope)
            .field("gesture", &self.gesture)
            .finish()
    }
}

/// Le reçu d'une association admise. Le même réclamant le relit à l'identique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paired {
    pub invitation: String,
    pub host_id: String,
    pub profile: String,
    pub owner_generation: u64,
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub grant_version: u32,
    pub projects: Vec<String>,
    pub operations: Vec<Operation>,
    pub expires_at_ms: i64,
    pub at_ms: i64,
}

/// Codes stables de l'association. Un code inconnu (version future) se lit `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairCode {
    ContractIncompatible,
    WrongHost,
    InvalidParams,
    /// Invitation inconnue ou secret erroné, indistinctement.
    InvitationUnknown,
    InvitationExpired,
    InvitationUsed,
    InvitationCancelled,
    InvitationLimit,
    /// Profil, génération, compte ou type de client différents de l'invitation.
    DestinationMismatch,
    /// Projets, opérations ou durée différents de l'invitation.
    ScopeMismatch,
    /// L'appareil a déjà un accès actif : le retirer d'abord.
    AlreadyPaired,
    ConsentInvalid,
    GenerationChanged,
    Revoked,
    GrantExpired,
    /// Les droits ont changé depuis ce reçu : relire `hello`.
    Superseded,
    ReceiptUnknown,
    /// Côté appareil : le reçu ne correspond pas exactement au ticket.
    ReceiptMismatch,
    /// Côté appareil : une réclamation attend son reçu.
    Uncertain,
    /// Côté appareil : rien n'a été remis.
    HostOffline,
    /// Côté appareil : aucun transport d'association dans cette version.
    TransportUnavailable,
    #[serde(other)]
    Unknown,
}

impl PairCode {
    pub const KNOWN: [PairCode; 21] = [
        Self::ContractIncompatible,
        Self::WrongHost,
        Self::InvalidParams,
        Self::InvitationUnknown,
        Self::InvitationExpired,
        Self::InvitationUsed,
        Self::InvitationCancelled,
        Self::InvitationLimit,
        Self::DestinationMismatch,
        Self::ScopeMismatch,
        Self::AlreadyPaired,
        Self::ConsentInvalid,
        Self::GenerationChanged,
        Self::Revoked,
        Self::GrantExpired,
        Self::Superseded,
        Self::ReceiptUnknown,
        Self::ReceiptMismatch,
        Self::Uncertain,
        Self::HostOffline,
        Self::TransportUnavailable,
    ];

    fn from_refusal(refusal: Refusal) -> Self {
        match refusal.code {
            Code::WrongHost => Self::WrongHost,
            Code::InvalidParams => Self::InvalidParams,
            Code::GenerationChanged => Self::GenerationChanged,
            _ => Self::ConsentInvalid,
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Self::ContractIncompatible => tr(
                "This host speaks another version of pairing. Nothing was sent.",
                "Cet hôte parle une autre version de l'association. Rien n'a été envoyé.",
            ),
            Self::WrongHost => tr(
                "This invitation is for another machine. Nothing was paired.",
                "Cette invitation vise une autre machine. Rien n'a été associé.",
            ),
            Self::InvalidParams => tr("Missing or invalid value.", "Valeur absente ou invalide."),
            Self::InvitationUnknown => tr(
                "Unknown invitation or wrong code. Several wrong codes lock it.",
                "Invitation inconnue ou code erroné. Plusieurs codes erronés la verrouillent.",
            ),
            Self::InvitationExpired => tr(
                "This invitation is outside its validity window on the host. Ask for a new one.",
                "Cette invitation est hors de sa période de validité sur l'hôte. Demande-en une nouvelle.",
            ),
            Self::InvitationUsed => tr(
                "This invitation was already used. No device was added.",
                "Cette invitation a déjà servi. Aucun appareil n'a été ajouté.",
            ),
            Self::InvitationCancelled => tr(
                "This invitation was cancelled or locked on the host. No device was added.",
                "Cette invitation a été annulée ou verrouillée sur l'hôte. Aucun appareil n'a été ajouté.",
            ),
            Self::InvitationLimit => tr(
                "Too many invitations are waiting. Cancel one or let it expire.",
                "Trop d'invitations attendent. Annule-en une ou laisse-la expirer.",
            ),
            Self::DestinationMismatch => tr(
                "Host profile, owner, account or device type differ from the invitation. Nothing was paired.",
                "Le profil, le propriétaire, le compte ou le type d'appareil diffèrent de l'invitation. Rien n'a été associé.",
            ),
            Self::ScopeMismatch => tr(
                "Projects, actions or duration differ from what was agreed. Rights are never extended automatically.",
                "Les projets, actions ou la durée diffèrent de ce qui a été accepté. Les droits ne sont jamais étendus automatiquement.",
            ),
            Self::AlreadyPaired => tr(
                "This device already has access. Change or revoke it from the host first.",
                "Cet appareil a déjà un accès. Modifie-le ou retire-le d'abord depuis l'hôte.",
            ),
            Self::ConsentInvalid => tr(
                "This host cannot grant these projects or actions to this device type.",
                "Cet hôte ne peut pas accorder ces projets ou actions à ce type d'appareil.",
            ),
            Self::GenerationChanged => tr(
                "The host has a new owner. Earlier invitations no longer apply.",
                "L'hôte a changé de propriétaire. Les invitations antérieures ne valent plus.",
            ),
            Self::Revoked => tr(
                "Access was revoked by the host owner.",
                "L'accès a été retiré par le propriétaire de l'hôte.",
            ),
            Self::GrantExpired => tr(
                "Access expired. Ask the host owner for a new invitation.",
                "L'accès a expiré. Demande une nouvelle invitation au propriétaire de l'hôte.",
            ),
            Self::Superseded => tr(
                "The rights changed since this pairing. Read the host again.",
                "Les droits ont changé depuis cette association. Relis l'hôte.",
            ),
            Self::ReceiptUnknown => tr(
                "The host has not paired this device with this invitation.",
                "L'hôte n'a pas associé cet appareil avec cette invitation.",
            ),
            Self::ReceiptMismatch => tr(
                "The host's receipt does not match the invitation. It was not used.",
                "Le reçu de l'hôte ne correspond pas à l'invitation. Il n'a pas été utilisé.",
            ),
            Self::Uncertain => tr(
                "Pairing may or may not have happened. Read its receipt before anything else; nothing was resent.",
                "L'association a peut-être eu lieu. Lis son reçu avant toute autre action ; rien n'a été renvoyé.",
            ),
            Self::HostOffline => tr(
                "The host is not answering. Nothing was delivered.",
                "L'hôte ne répond pas. Rien n'a été remis.",
            ),
            Self::TransportUnavailable => tr(
                "This build has no pairing transport. Nothing was sent.",
                "Cette version n'a pas de transport d'association. Rien n'a été envoyé.",
            ),
            Self::Unknown => tr(
                "The outcome is unknown. Read the receipt before anything else.",
                "Le résultat est inconnu. Lis le reçu avant toute autre action.",
            ),
        }
    }
}

/// L'association est-elle servie ? Jamais dans cette version : la raison est montrée.
pub fn pairing_availability() -> Result<(), String> {
    Err(tr(
        "No transport serves pairing for inser.attach/1 in this build: no invitation can be delivered and no phone or tablet can join.",
        "Aucun transport ne sert l'association inser.attach/1 dans cette version : aucune invitation ne peut être remise et aucun téléphone ni tablette ne peut rejoindre ce poste.",
    )
    .into())
}

/// Ce qui porte un geste d'association jusqu'à l'hôte de la destination, et seulement lui.
pub trait PairTransport {
    fn pair(&mut self, call: &PairCall) -> Result<Result<Paired, PairCode>, Failure>;
}

impl PairTransport for Unavailable {
    fn pair(&mut self, _: &PairCall) -> Result<Result<Paired, PairCode>, Failure> {
        Err(Failure::NoTransport)
    }
}

// ---------- reçus de droits ----------

/// La nature d'un changement de droits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Granted,
    Restricted,
    Revoked,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Granted => tr("Access granted", "Accès accordé"),
            Self::Restricted => tr("Access reduced", "Accès réduit"),
            Self::Revoked => tr("Access revoked", "Accès retiré"),
        }
    }
}

/// Le reçu du dernier changement de droits d'un appareil, relu par le propriétaire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RightsChange {
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub host_id: String,
    pub profile: String,
    pub owner_generation: u64,
    pub kind: ChangeKind,
    pub grant_version: u32,
    pub projects: Vec<String>,
    pub operations: Vec<Operation>,
    pub expires_at_ms: i64,
    pub at_ms: i64,
    /// L'appareil a relu cette version (ou reçu son refus) à cet instant de l'hôte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at_ms: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claimed {
    device: String,
    fingerprint: String,
    receipt: Paired,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invitation {
    id: String,
    destination: Destination,
    scope: Scope,
    issued_at_ms: i64,
    expires_at_ms: i64,
    secret_sha256: String,
    cancelled: bool,
    attempts: u8,
    claim: Option<Claimed>,
}

impl Invitation {
    fn state(&self, now_ms: i64, generation: u64) -> InvitationState {
        if self.claim.is_some() {
            InvitationState::Consumed
        } else if self.attempts >= MAX_ATTEMPTS {
            InvitationState::Locked
        } else if self.cancelled {
            InvitationState::Cancelled
        } else if self.destination.owner_generation != generation {
            InvitationState::Stale
        } else if now_ms < self.issued_at_ms || now_ms >= self.expires_at_ms {
            InvitationState::Expired
        } else {
            InvitationState::Pending
        }
    }

    fn view(&self, now_ms: i64, generation: u64) -> InvitationView {
        InvitationView {
            id: self.id.clone(),
            destination: self.destination.clone(),
            scope: self.scope.clone(),
            issued_at_ms: self.issued_at_ms,
            expires_at_ms: self.expires_at_ms,
            state: self.state(now_ms, generation),
            device: self.claim.as_ref().map(|c| c.device.clone()),
        }
    }
}

/// Ce que l'hôte garde de l'association : invitations (empreintes seulement), dernier reçu de
/// droits et dernière synchronisation par appareil.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Ledger {
    invitations: Vec<Invitation>,
    issued: u64,
    changes: BTreeMap<String, RightsChange>,
    seen: BTreeMap<String, i64>,
    /// Le nom que chaque appareil s'est donné. Affiché, jamais comparé.
    names: BTreeMap<String, String>,
}

impl Ledger {
    /// Un retrait efface aussi le nom.
    pub(super) fn unname(&mut self, device: Option<&str>) {
        match device {
            Some(device) => drop(self.names.remove(device)),
            None => self.names.clear(),
        }
    }

    pub(super) fn changed(&mut self, grant: &Grant, kind: ChangeKind, at_ms: i64) {
        self.changes.insert(
            grant.device.clone(),
            RightsChange {
                device: grant.device.clone(),
                account: grant.account.clone(),
                client: grant.client,
                host_id: grant.host_id.clone(),
                profile: grant.profile.clone(),
                owner_generation: grant.owner_generation,
                kind,
                grant_version: grant.grant_version,
                projects: grant.projects.iter().cloned().collect(),
                operations: grant.operations.iter().copied().collect(),
                expires_at_ms: grant.expires_at_ms,
                at_ms,
                applied_at_ms: None,
            },
        );
    }

    /// Un appel servi sous cette version : dernière synchronisation, reçu pris en compte.
    pub(super) fn seen(&mut self, grant: &Grant, now_ms: i64) {
        self.seen.insert(grant.device.clone(), now_ms);
        if let Some(change) = self.changes.get_mut(&grant.device) {
            if change.kind != ChangeKind::Revoked
                && change.grant_version == grant.grant_version
                && change.owner_generation == grant.owner_generation
                && change.applied_at_ms.is_none()
            {
                change.applied_at_ms = Some(now_ms);
            }
        }
    }

    /// Le refus `revoked` a été remis à l'appareil.
    pub(super) fn told_revoked(&mut self, grant: &Grant, now_ms: i64) {
        if let Some(change) = self.changes.get_mut(&grant.device) {
            if change.kind == ChangeKind::Revoked
                && change.grant_version == grant.grant_version
                && change.applied_at_ms.is_none()
            {
                change.applied_at_ms = Some(now_ms);
            }
        }
    }

    fn retag(&mut self, device: &str, kind: ChangeKind) {
        if let Some(change) = self.changes.get_mut(device) {
            change.kind = kind;
        }
    }
}

// ---------- côté hôte ----------

impl Authority {
    /// L'autorisation en vigueur d'un appareil, telle que l'hôte la relit à chaque appel.
    pub fn grant(&self, device: &str) -> Option<&Grant> {
        self.grants.get(device)
    }

    /// Le dernier appel servi à cet appareil, à l'heure de l'hôte.
    pub fn last_seen(&self, device: &str) -> Option<i64> {
        self.pairing.seen.get(device).copied()
    }

    /// Le nom que cet appareil s'est donné. Il ne prouve rien : deux appareils peuvent porter le même.
    pub fn name_of(&self, device: &str) -> Option<&str> {
        self.pairing.names.get(device).map(String::as_str)
    }

    /// Retient le nom d'un appareil. `false` : rien n'a changé.
    #[cfg(feature = "host")]
    pub(super) fn rename(&mut self, device: &str, name: &str) -> bool {
        let known = self.grants.get(device).is_some_and(|g| !g.revoked);
        known && self.pairing.names.insert(device.into(), name.into()).as_deref() != Some(name)
    }

    /// Le reçu du dernier changement de droits de cet appareil.
    pub fn rights_receipt(&self, device: &str) -> Option<&RightsChange> {
        self.pairing.changes.get(device)
    }

    pub fn invitations(&self) -> Vec<InvitationView> {
        self.pairing
            .invitations
            .iter()
            .map(|i| i.view(self.now_ms, self.owner_generation))
            .collect()
    }

    /// Émet une invitation à usage unique pour exactement cette portée. Rien n'est accordé
    /// avant la réclamation. Le secret doit être neuf ; seule son empreinte est gardée.
    pub fn invite(&mut self, offer: Offer, secret: Secret) -> Result<Issued, PairCode> {
        if !valid_id(&offer.account) || offer.ttl_ms <= 0 || offer.ttl_ms > INVITATION_MAX_MS {
            return Err(PairCode::InvalidParams);
        }
        if self.owner_generation == 0 {
            return Err(PairCode::GenerationChanged);
        }
        self.admissible(
            offer.client,
            &offer.scope.projects,
            &offer.scope.operations,
            offer.scope.duration_ms,
        )
        .map_err(PairCode::from_refusal)?;
        let digest = secret.digest();
        if self
            .pairing
            .invitations
            .iter()
            .any(|i| same_digest(&i.secret_sha256, &digest))
        {
            return Err(PairCode::InvalidParams);
        }
        let (now, generation) = (self.now_ms, self.owner_generation);
        // Les invitations closes sans association ne servent plus à rien : leur place est libérée.
        self.pairing.invitations.retain(|i| {
            i.claim.is_some() || i.state(now, generation) == InvitationState::Pending
        });
        let pending = self
            .pairing
            .invitations
            .iter()
            .filter(|i| i.state(now, generation) == InvitationState::Pending)
            .count();
        if pending >= MAX_PENDING || self.pairing.invitations.len() >= MAX_STORED {
            return Err(PairCode::InvitationLimit);
        }
        let expires = now.checked_add(offer.ttl_ms).ok_or(PairCode::InvalidParams)?;
        self.pairing.issued = self
            .pairing
            .issued
            .checked_add(1)
            .ok_or(PairCode::InvitationLimit)?;
        let destination = Destination {
            host_id: self.source.id.clone(),
            profile: self.profile.clone(),
            owner_generation: generation,
            account: offer.account,
            client: offer.client,
        };
        let invitation = Invitation {
            id: format!("inv-{}", self.pairing.issued),
            destination: destination.clone(),
            scope: offer.scope.clone(),
            issued_at_ms: now,
            expires_at_ms: expires,
            secret_sha256: digest,
            cancelled: false,
            attempts: 0,
            claim: None,
        };
        let view = invitation.view(now, generation);
        self.pairing.invitations.push(invitation);
        Ok(Issued {
            ticket: Ticket {
                invitation: view.id.clone(),
                label: self.source.label.clone(),
                destination,
                scope: offer.scope,
                issued_at_ms: now,
                expires_at_ms: expires,
                secret,
            },
            view,
        })
    }

    /// Annule une invitation encore inutilisée. Une invitation consommée ne s'annule pas :
    /// retirer l'appareil.
    pub fn cancel_invitation(&mut self, id: &str) -> bool {
        match self.pairing.invitations.iter_mut().find(|i| i.id == id) {
            Some(i) if i.claim.is_none() && !i.cancelled && i.attempts < MAX_ATTEMPTS => {
                i.cancelled = true;
                true
            }
            _ => false,
        }
    }

    /// Sert un geste d'association. L'ordre des contrôles : version, hôte, paramètres,
    /// invitation et secret, réclamation déjà faite, annulation, génération, horloge, profil,
    /// compte et client, portée, accès déjà actif, puis le consentement.
    pub fn pair(&mut self, call: &PairCall) -> Result<Paired, PairCode> {
        if call.contract != CONTRACT {
            return Err(PairCode::ContractIncompatible);
        }
        if call.destination.host_id != self.source.id {
            return Err(PairCode::WrongHost);
        }
        if !valid_id(&call.device)
            || !valid_id(&call.account)
            || !valid_id(&call.invitation)
            || !valid_id(&call.destination.profile)
            || !valid_id(&call.destination.account)
        {
            return Err(PairCode::InvalidParams);
        }
        let (now, generation) = (self.now_ms, self.owner_generation);
        let digest = call.secret.digest();
        let index = self
            .pairing
            .invitations
            .iter()
            .position(|i| i.id == call.invitation)
            .ok_or(PairCode::InvitationUnknown)?;
        let invitation = &mut self.pairing.invitations[index];
        let fingerprint = call.fingerprint();
        let known = same_digest(&invitation.secret_sha256, &digest);
        // Une association faite se relit toujours par son appareil : le verrou des secrets faux, qu'un
        // autre a pu déclencher, ne l'annule pas après coup.
        let own = |c: &Claimed| c.device == call.device && same_digest(&c.fingerprint, &fingerprint);
        if invitation.attempts >= MAX_ATTEMPTS && !(known && invitation.claim.as_ref().is_some_and(own)) {
            return Err(PairCode::InvitationCancelled);
        }
        if !known {
            invitation.attempts += 1;
            return Err(PairCode::InvitationUnknown);
        }
        if let Some(claimed) = &invitation.claim {
            if claimed.device != call.device || !same_digest(&claimed.fingerprint, &fingerprint) {
                return Err(PairCode::InvitationUsed);
            }
            let receipt = claimed.receipt.clone();
            return self.still_current(receipt);
        }
        match invitation.state(now, generation) {
            InvitationState::Cancelled | InvitationState::Locked => return Err(PairCode::InvitationCancelled),
            InvitationState::Stale => return Err(PairCode::GenerationChanged),
            InvitationState::Expired => return Err(PairCode::InvitationExpired),
            InvitationState::Consumed | InvitationState::Pending => {}
        }
        if call.gesture == Gesture::Receipt {
            return Err(PairCode::ReceiptUnknown);
        }
        if call.destination.owner_generation != generation {
            return Err(PairCode::GenerationChanged);
        }
        if call.destination != invitation.destination
            || call.account != invitation.destination.account
            || call.client != invitation.destination.client
        {
            return Err(PairCode::DestinationMismatch);
        }
        if call.scope != invitation.scope {
            return Err(PairCode::ScopeMismatch);
        }
        let consent = Consent {
            device: call.device.clone(),
            account: call.account.clone(),
            client: call.client,
            host_id: invitation.destination.host_id.clone(),
            profile: invitation.destination.profile.clone(),
            owner_generation: generation,
            projects: invitation.scope.projects.clone(),
            operations: invitation.scope.operations.clone(),
            duration_ms: invitation.scope.duration_ms,
        };
        let id = invitation.id.clone();
        if self.active(&call.device) {
            return Err(PairCode::AlreadyPaired);
        }
        let grant = self.consent(consent).map_err(PairCode::from_refusal)?;
        let receipt = Paired {
            invitation: id,
            host_id: grant.host_id.clone(),
            profile: grant.profile.clone(),
            owner_generation: grant.owner_generation,
            device: grant.device.clone(),
            account: grant.account.clone(),
            client: grant.client,
            grant_version: grant.grant_version,
            projects: grant.projects.iter().cloned().collect(),
            operations: grant.operations.iter().copied().collect(),
            expires_at_ms: grant.expires_at_ms,
            at_ms: now,
        };
        self.pairing.invitations[index].claim = Some(Claimed {
            device: call.device.clone(),
            fingerprint,
            receipt: receipt.clone(),
        });
        Ok(receipt)
    }

    /// Un accès en vigueur : ni retiré, ni d'un ancien propriétaire, ni échu.
    fn active(&self, device: &str) -> bool {
        self.grants.get(device).is_some_and(|g| {
            !g.revoked
                && g.owner_generation == self.owner_generation
                && self.now_ms >= g.granted_at_ms
                && self.now_ms < g.expires_at_ms
        })
    }

    /// Le reçu d'une association ne se relit que tant que l'autorisation qu'il a créée vaut.
    fn still_current(&self, receipt: Paired) -> Result<Paired, PairCode> {
        let grant = self.grants.get(&receipt.device).ok_or(PairCode::GenerationChanged)?;
        if grant.revoked {
            return Err(PairCode::Revoked);
        }
        if grant.owner_generation != self.owner_generation || receipt.owner_generation != self.owner_generation {
            return Err(PairCode::GenerationChanged);
        }
        if grant.grant_version != receipt.grant_version {
            return Err(PairCode::Superseded);
        }
        if self.now_ms < grant.granted_at_ms || self.now_ms >= grant.expires_at_ms {
            return Err(PairCode::GrantExpired);
        }
        Ok(receipt)
    }

    /// Réduit l'accès d'un appareil, sur l'hôte. Ne peut que retirer des projets ou des
    /// opérations et ne prolonge jamais l'échéance. Élargir exige une nouvelle invitation.
    pub fn restrict(
        &mut self,
        device: &str,
        projects: BTreeSet<String>,
        operations: BTreeSet<Operation>,
    ) -> Result<Grant, Refusal> {
        let grant = self.grants.get(device).cloned().ok_or(Refusal::new(Code::NotPaired))?;
        if grant.revoked {
            return Err(Refusal::new(Code::Revoked));
        }
        if grant.owner_generation != self.owner_generation {
            return Err(Refusal::new(Code::GenerationChanged));
        }
        if self.now_ms < grant.granted_at_ms || self.now_ms >= grant.expires_at_ms {
            return Err(Refusal::new(Code::GrantExpired));
        }
        if projects.is_empty()
            || operations.is_empty()
            || !projects.is_subset(&grant.projects)
            || !operations.is_subset(&grant.operations)
        {
            return Err(Refusal::new(Code::ConsentInvalid));
        }
        if projects == grant.projects && operations == grant.operations {
            return Ok(grant);
        }
        let restricted = self.consent(Consent {
            device: grant.device.clone(),
            account: grant.account.clone(),
            client: grant.client,
            host_id: grant.host_id.clone(),
            profile: grant.profile.clone(),
            owner_generation: grant.owner_generation,
            projects,
            operations,
            duration_ms: grant.expires_at_ms - self.now_ms,
        })?;
        self.pairing.retag(device, ChangeKind::Restricted);
        Ok(restricted)
    }
}

// ---------- côté appareil ----------

/// Où en est l'association sur l'appareil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnrollState {
    /// Rien n'a été admis : une réclamation explicite peut partir.
    Ready,
    /// La réponse a été perdue : relire le reçu, ne rien renvoyer.
    Uncertain,
    Paired,
    /// Refus définitif de l'hôte ou reçu non conforme : plus rien ne part.
    Refused(PairCode),
}

/// L'association d'un appareil à partir d'un ticket, un geste à la fois.
#[derive(Debug, Clone)]
pub struct Enrollment {
    ticket: Ticket,
    device: String,
    account: String,
    client: ClientKind,
    state: EnrollState,
    receipt: Option<Paired>,
}

impl Enrollment {
    /// `device`, `account` et `client` : l'identité authentifiée de cet appareil.
    pub fn new(ticket: Ticket, device: &str, account: &str, client: ClientKind) -> Self {
        Self {
            ticket,
            device: device.into(),
            account: account.into(),
            client,
            state: EnrollState::Ready,
            receipt: None,
        }
    }

    pub fn state(&self) -> EnrollState {
        self.state
    }

    pub fn receipt(&self) -> Option<&Paired> {
        self.receipt.as_ref()
    }

    pub fn ticket(&self) -> &Ticket {
        &self.ticket
    }

    /// Reprend après un redémarrage une réclamation dont la réponse n'est pas connue : seul son
    /// reçu se relit, rien ne repart.
    pub fn resumed_uncertain(ticket: Ticket, device: &str, account: &str, client: ClientKind) -> Self {
        Self {
            state: EnrollState::Uncertain,
            ..Self::new(ticket, device, account, client)
        }
    }

    fn call(&self, gesture: Gesture) -> PairCall {
        PairCall::new(&self.ticket, &self.device, &self.account, self.client, gesture)
    }

    /// Ce que l'appareil sait déjà avant d'envoyer : son identité correspond-elle au ticket ?
    fn local_check(&self) -> Result<(), PairCode> {
        let d = &self.ticket.destination;
        if !valid_id(&self.device) || !valid_id(&d.host_id) || !valid_id(&self.ticket.invitation) {
            return Err(PairCode::InvalidParams);
        }
        if self.account != d.account || self.client != d.client {
            return Err(PairCode::DestinationMismatch);
        }
        Ok(())
    }

    fn settled(&self) -> Option<Result<Paired, PairCode>> {
        match self.state {
            EnrollState::Ready => None,
            EnrollState::Uncertain => Some(Err(PairCode::Uncertain)),
            EnrollState::Paired => Some(self.receipt.clone().ok_or(PairCode::Unknown)),
            EnrollState::Refused(code) => Some(Err(code)),
        }
    }

    /// Réclame l'accès une fois. Hors ligne ou sans transport, rien n'est remis et l'appareil
    /// reste prêt ; une réponse perdue rend l'association incertaine.
    pub fn claim(&mut self, t: &mut dyn PairTransport) -> Result<Paired, PairCode> {
        if let Some(settled) = self.settled() {
            return settled;
        }
        self.local_check()?;
        match t.pair(&self.call(Gesture::Claim)) {
            Err(Failure::Unreachable) => Err(PairCode::HostOffline),
            Err(Failure::NoTransport) => Err(PairCode::TransportUnavailable),
            Err(Failure::Lost) | Ok(Err(PairCode::Unknown)) => {
                self.state = EnrollState::Uncertain;
                Err(PairCode::Uncertain)
            }
            Ok(Ok(receipt)) => self.accept(receipt),
            Ok(Err(code)) => {
                self.state = EnrollState::Refused(code);
                Err(code)
            }
        }
    }

    /// Relit le reçu d'une réclamation incertaine. `receipt_unknown` : rien n'a été admis, une
    /// nouvelle réclamation explicite redevient possible.
    pub fn reconcile(&mut self, t: &mut dyn PairTransport) -> Result<Paired, PairCode> {
        match self.state {
            EnrollState::Uncertain => {}
            EnrollState::Ready => return Err(PairCode::ReceiptUnknown),
            _ => return self.settled().unwrap_or(Err(PairCode::Unknown)),
        }
        match t.pair(&self.call(Gesture::Receipt)) {
            Err(Failure::Unreachable | Failure::Lost) => Err(PairCode::HostOffline),
            Err(Failure::NoTransport) => Err(PairCode::TransportUnavailable),
            Ok(Ok(receipt)) => self.accept(receipt),
            Ok(Err(PairCode::ReceiptUnknown)) => {
                self.state = EnrollState::Ready;
                Err(PairCode::ReceiptUnknown)
            }
            Ok(Err(PairCode::Unknown)) => Err(PairCode::Uncertain),
            Ok(Err(code)) => {
                self.state = EnrollState::Refused(code);
                Err(code)
            }
        }
    }

    /// Un reçu n'est utilisé que s'il correspond exactement au ticket et à cet appareil.
    fn accept(&mut self, r: Paired) -> Result<Paired, PairCode> {
        if !self.ticket.matches(&self.device, &r) {
            self.state = EnrollState::Refused(PairCode::ReceiptMismatch);
            return Err(PairCode::ReceiptMismatch);
        }
        self.state = EnrollState::Paired;
        self.receipt = Some(r.clone());
        Ok(r)
    }

    /// Rattache l'hôte du reçu sur ce poste, et seulement après une association conforme.
    pub fn attach(&self, desk: &mut Desk) -> bool {
        let Some(r) = self.receipt.as_ref().filter(|_| self.state == EnrollState::Paired) else {
            return false;
        };
        if desk.device() != self.device || desk.client() != self.client || desk.account_on(&r.host_id) != self.account {
            return false;
        }
        desk.attach(&r.host_id, &self.ticket.label);
        desk.remote(&r.host_id).is_some()
    }

    /// Après reconnexion : les droits relus ne dépassent jamais ceux du reçu, sur la même
    /// destination. Une version plus récente peut seulement réduire.
    pub fn confirm(&self, w: &Welcome) -> Result<(), PairCode> {
        let r = self
            .receipt
            .as_ref()
            .filter(|_| self.state == EnrollState::Paired)
            .ok_or(PairCode::ReceiptUnknown)?;
        r.covers(w)
    }
}

impl Paired {
    /// Les droits relus ne dépassent jamais ceux de ce reçu, sur la même destination.
    pub fn covers(&self, w: &Welcome) -> Result<(), PairCode> {
        let r = self;
        if w.contract != CONTRACT {
            return Err(PairCode::ContractIncompatible);
        }
        if w.host.id != r.host_id
            || w.profile != r.profile
            || w.owner_generation != r.owner_generation
            || w.device != r.device
            || w.account != r.account
            || w.client != r.client
            || w.grant_version < r.grant_version
        {
            return Err(PairCode::DestinationMismatch);
        }
        let wider = !w.projects.iter().all(|p| r.projects.contains(p))
            || !w.operations.iter().all(|o| r.operations.contains(o))
            || w.expires_at_ms > r.expires_at_ms;
        if wider {
            return Err(PairCode::ScopeMismatch);
        }
        Ok(())
    }
}
