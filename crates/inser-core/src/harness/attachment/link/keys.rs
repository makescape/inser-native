//! La clé d'un hôte, d'un appareil ou d'un lecteur, et l'identifiant qui en découle.

use std::fmt;
#[cfg(feature = "host")]
use std::path::Path;
use std::sync::Arc;

use ring::signature::Ed25519KeyPair;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use zeroize::Zeroizing;

#[cfg(feature = "host")]
use crate::harness::private_files as files;
use crate::i18n::tr;

#[cfg(feature = "host")]
const KEY_MAX: u64 = 1024;
/// Une clé privée Ed25519 au format PKCS#8 (RFC 8410) : cet en-tête, puis la graine de 32 octets.
const SEED_HEADER: [u8; 16] = [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
/// La graine d'une clé.
pub const SEED: usize = 32;
/// `SubjectPublicKeyInfo` d'une clé Ed25519 (RFC 8410) : cet en-tête, puis 32 octets.
const SPKI_HEADER: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// Le rôle d'une clé. Il entre dans l'identifiant : une même clé ne vaut pas pour deux rôles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Device,
}

impl Role {
    fn prefix(self) -> &'static str {
        match self {
            Self::Host => "h",
            Self::Device => "d",
        }
    }

    #[cfg(feature = "host")]
    fn file(self) -> &'static str {
        match self {
            Self::Host => "host.key",
            Self::Device => "device.key",
        }
    }
}

/// Une identité et sa clé privée. `Debug` ne montre que l'identifiant.
#[derive(Clone)]
pub struct Keys {
    role: Role,
    id: String,
    certified: Arc<CertifiedKey>,
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Keys({})", self.id)
    }
}

impl Keys {
    /// La clé née de `seed`, gardée par l'appelant : rien n'est lu ni écrit ici.
    pub fn from_seed(role: Role, seed: &[u8; SEED]) -> Option<Self> {
        let mut der = Zeroizing::new(SEED_HEADER.to_vec());
        der.extend_from_slice(seed);
        Self::from_pkcs8(role, &der)
    }

    /// Lit la clé du dossier privé `dir`, ou en crée une. Une clé illisible est refusée et laissée
    /// en place : la remplacer changerait d'identité sans le dire.
    #[cfg(feature = "host")]
    pub fn load_or_create(dir: &Path, role: Role) -> Result<Self, String> {
        let path = dir.join(role.file());
        if let Some(bytes) = files::read(&path, KEY_MAX)? {
            return Self::from_pkcs8(role, &Zeroizing::new(bytes)).ok_or_else(|| {
                crate::tr_format!(
                    "Unreadable identity key: {}. It was left as it is.",
                    "Clé d'identité illisible : {}. Elle est restée telle quelle.",
                    path.display()
                )
            });
        }
        let der = generate()?;
        let keys = Self::from_pkcs8(role, &der).ok_or_else(no_key)?;
        files::write(dir, role.file(), &der)?;
        Ok(keys)
    }

    /// L'identifiant de la clé déjà écrite dans `dir`, sans en créer une.
    #[cfg(feature = "host")]
    pub(super) fn known_id(dir: &Path, role: Role) -> Option<String> {
        let der = Zeroizing::new(files::read(&dir.join(role.file()), KEY_MAX).ok()??);
        Self::from_pkcs8(role, &der).map(|keys| keys.id)
    }

    /// Une clé jetable, jamais écrite : celle d'un lecteur de fil partagé.
    pub fn ephemeral(role: Role) -> Result<Self, String> {
        Self::from_pkcs8(role, &generate()?).ok_or_else(no_key)
    }

    fn from_pkcs8(role: Role, der: &[u8]) -> Option<Self> {
        let signing = rustls::crypto::ring::sign::any_eddsa_type(&PrivatePkcs8KeyDer::from(der)).ok()?;
        let spki = signing.public_key()?.to_vec();
        let id = id_of(role, &spki)?;
        Some(Self { role, id, certified: Arc::new(CertifiedKey::new(vec![CertificateDer::from(spki)], signing)) })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub(super) fn certified(&self) -> Arc<CertifiedKey> {
        self.certified.clone()
    }
}

fn generate() -> Result<Zeroizing<Vec<u8>>, String> {
    let document = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).map_err(|_| no_key())?;
    Ok(Zeroizing::new(document.as_ref().to_vec()))
}

fn no_key() -> String {
    tr("Could not create an identity key.", "Création d’une clé d’identité impossible.").into()
}

/// L'identifiant d'une clé publique ; `None` si ce n'est pas une clé Ed25519 bien formée.
pub(super) fn id_of(role: Role, spki: &[u8]) -> Option<String> {
    let well_formed = spki.len() == SPKI_HEADER.len() + 32 && spki.starts_with(&SPKI_HEADER);
    well_formed.then(|| format!("{}-{}", role.prefix(), &crate::catalog::sha256_of_bytes(spki)[..40]))
}

/// Un identifiant court pour l'affichage ; l'identifiant entier reste la seule identité.
pub fn short(id: &str) -> &str {
    id.get(..10).unwrap_or(id)
}
