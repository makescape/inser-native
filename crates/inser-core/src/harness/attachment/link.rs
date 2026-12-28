//! Le transport authentifié d'`inser.attach/1` et d'`inser.thread/1` : deux copies d'Inser du **même
//! utilisateur**, par un socket Unix privé de l'hôte. L'appareil est sur la même machine, ou sur une
//! autre dont l'utilisateur a **déjà** un accès SSH à ce compte ([`tunnel`]).
//!
//! # Ce qui est ouvert
//!
//! Rien par défaut. [`host::Host::start`], sur un geste du propriétaire, crée un socket `0600` dans
//! un dossier `0700` du profil. Aucun port, aucune adresse, aucune annonce, aucun relais. Le socket
//! disparaît à la fermeture.
//!
//! D'un ordinateur à l'autre, OpenSSH relie un socket privé de l'appareil à celui de l'hôte. Il ne fait
//! que transporter : pour l'hôte, c'est une connexion de son utilisateur, qui doit prouver sa clé comme
//! toute autre. Un fil partagé, lui, ne se lit que sur l'ordinateur de l'hôte.
//!
//! # Qui parle
//!
//! TLS 1.3 mutuel (rustls, fournisseur `ring`) avec des clés publiques brutes Ed25519 (RFC 7250) : ni
//! autorité, ni certificat, ni TLS 1.2. Chaque côté prouve qu'il possède sa clé. L'identifiant d'un
//! hôte ou d'un appareil **est** l'empreinte de sa clé ([`keys::Keys::id`]) :
//!
//! - l'appareil n'accepte que la clé dont l'empreinte est l'hôte du ticket ;
//! - l'hôte ne lit ni nom d'appareil, ni compte dans un message : l'appareil vient de la clé, le
//!   compte de l'utilisateur du processus pair, le type de client du protocole négocié pendant la
//!   poignée de main, puis figé par l'association.
//!
//! Une clé inconnue peut seulement présenter une invitation. Un lecteur de fil partagé utilise une clé
//! jetable et un protocole séparé : il n'atteint aucune méthode d'appareil, et un appareil n'atteint
//! aucun fil partagé par son association.
//!
//! # Remis ou pas
//!
//! L'hôte parle le premier ([`wire::Ready`]). Avant cette trame, rien d'utile n'est parti : un échec
//! est [`super::Failure::Unreachable`]. Dès qu'un octet de la demande a pu partir, un échec est
//! [`super::Failure::Lost`].
//!
//! # Ce que cela ne protège pas
//!
//! Un programme malveillant du même utilisateur peut lire les clés du profil : la frontière est celle
//! du compte du système, accès SSH compris. Un téléphone, un navigateur et un lien public restent hors de
//! cette version.

use std::sync::Arc;

use crate::i18n::tr;

pub mod code;
pub mod device;
pub mod host;
pub mod keys;
pub mod reader;
mod tls;
pub mod tunnel;
mod wire;

#[cfg(test)]
mod tests;

pub use wire::Ready;

/// L'empreinte SHA-256 d'un contenu : identifiants opaques et marques de lignes.
pub fn fingerprint(content: &str) -> String {
    crate::catalog::sha256_of_bytes(content.as_bytes())
}

/// L'heure en ms UTC, injectée par les essais.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Le sous-dossier du profil qui contient clés, droits, partages et socket.
pub const FOLDER: &str = "nearby";
const SOCKET: &str = "s";
/// `sun_path` fait 104 octets sous macOS : marge pour le zéro final.
const SOCKET_MAX: usize = 100;

/// Le transport est-il servi par cette version ? Oui sur macOS et Linux, fermé par défaut.
pub fn availability() -> Result<(), String> {
    Ok(())
}

/// Qui peut suivre cette copie, dit en toutes lettres là où l'accès se règle.
pub fn reach() -> &'static str {
    tr(
        "Another copy of Inser of the same user: on this computer, or on another one that already has SSH access to this account. A code is always needed and Inser opens no port. No phone, browser or public link can connect in this version.",
        "Une autre copie d’Inser du même utilisateur : sur cet ordinateur, ou sur un autre qui a déjà un accès SSH à ce compte. Un code est toujours nécessaire et Inser n’ouvre aucun port. Aucun téléphone, navigateur ni lien public ne peut se connecter dans cette version.",
    )
}

/// Qui peut lire un fil partagé par lien : cet ordinateur seulement, SSH ou non.
pub fn thread_reach() -> &'static str {
    tr(
        "This computer only: another copy of Inser opened by the same user. The link opens on no other computer, phone or browser in this version.",
        "Cet ordinateur seulement : une autre copie d’Inser ouverte par le même utilisateur. Le lien ne s’ouvre sur aucun autre ordinateur, téléphone ni navigateur dans cette version.",
    )
}

/// L'horloge du système.
pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    })
}

/// Le compte d'un processus : son utilisateur, tel que le système l'atteste.
fn account(uid: u32) -> String {
    format!("uid-{uid}")
}

/// Le compte de ce processus.
pub fn own_account() -> String {
    account(crate::harness::private_files::euid())
}

/// Remplit `bytes` avec le générateur du système.
pub(crate) fn random(bytes: &mut [u8]) -> bool {
    use ring::rand::SecureRandom as _;
    ring::rand::SystemRandom::new().fill(bytes).is_ok()
}

fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buffer = vec![0u8; bytes];
    if !random(&mut buffer) {
        return Err(tr("The system gave no random data.", "Le système n’a pas fourni d’aléa.").into());
    }
    Ok(buffer.iter().map(|b| format!("{b:02x}")).collect())
}
