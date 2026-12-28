//! Contrat invité `inser.guest/1` (US48 · FR-048) : ce qu'un invité peut faire d'un lien vers
//! une version figée de la bibliothèque. Ce module ne contient que des types, la règle appliquée
//! à chaque opération et l'expurgation pure ; le stockage local est `store::guest`.
//!
//! Un accès invité n'est pas un rattachement (`attachment`, US44) : il ne désigne ni hôte, ni
//! appareil, ni session, ni projet, et aucune de ses méthodes ne reprend une opération
//! `inser.attach/1`. Il ne donne droit qu'à une projection expurgée d'une seule version, en
//! lecture ou en commentaire, jusqu'à son échéance ou sa révocation.
//!
//! Aucun service de partage public n'existe. Pour une version, seul [`Endpoint::Simulation`] est
//! servi, sur ce poste, par le lecteur simulé. [`Endpoint::Service`] est refusé (`noService`) ;
//! voir `docs/partage-version.md` pour le contrat attendu d'un futur service. Un fil se partage par
//! un autre contrat, `inser.thread/1` (`thread`).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::secrets;

/// Un lien révocable vers un seul fil (`inser.thread/1`), servi par le transport local.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod thread;

/// La seule version servie et acceptée. Indépendante de `inser.attach/1` et `inser.mobile/1`.
pub const CONTRACT: &str = "inser.guest/1";
const HOUR_MS: i64 = 3_600_000;
/// Échéance maximale d'un partage : 30 jours. Au-delà, le propriétaire partage de nouveau.
pub const SHARE_MAX_MS: i64 = 30 * 24 * HOUR_MS;
/// Les durées proposées : une heure, un jour, sept jours, trente jours.
pub const DURATIONS_MS: [i64; 4] = [HOUR_MS, 24 * HOUR_MS, 7 * 24 * HOUR_MS, SHARE_MAX_MS];
/// Bornes d'un commentaire et du nom donné à l'invité.
pub const MAX_COMMENT_CHARS: usize = 4_000;
pub const MAX_LABEL_CHARS: usize = 60;
/// Préfixe d'un lien de simulation : il ne s'ouvre que dans le lecteur simulé de ce poste.
pub const LINK_PREFIX: &str = "inser-simulation://guest/";
/// Ce qui remplace un passage expurgé.
pub const REDACTED: &str = "[…]";
const SHARE_HEX: usize = 32;
const TOKEN_HEX: usize = 64;

/// Le droit accordé par un lien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Right {
    Read,
    Comment,
}

impl Right {
    pub fn label(self) -> &'static str {
        match self {
            Right::Read => tr("Read only", "Lecture seule"),
            Right::Comment => tr("Read and comment", "Lecture et commentaire"),
        }
    }
}

/// Les seules méthodes servies à un invité. Aucune ne reprend un nom `harness_*` ni une
/// opération `inser.attach/1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    /// La page : titre, numéro, liste des pièces, commentaires admis sur ce lien.
    Open,
    /// Une pièce, une page ou une miniature de la version partagée.
    Piece,
    /// Un commentaire sur une zone de la version partagée.
    Comment,
}

impl Method {
    pub const ALL: [Method; 3] = [Method::Open, Method::Piece, Method::Comment];

    pub fn name(self) -> &'static str {
        match self {
            Method::Open => "guest.open",
            Method::Piece => "guest.piece",
            Method::Comment => "guest.comment",
        }
    }

    pub fn writes(self) -> bool {
        self == Method::Comment
    }
}

/// Ce qu'un lecteur invité peut tenter, y compris ce qui sort du partage, pour le refuser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Open,
    Piece(String),
    Comment,
    /// Une version désignée par son identité : seule celle du lien est admise.
    Version(String),
    /// Le projet, le fil ou les outils de l'espace de travail : jamais servis.
    Project,
    Thread,
    Tools,
}

impl Ask {
    /// La méthode servie, `None` pour une demande hors partage.
    pub fn method(&self) -> Option<Method> {
        match self {
            Ask::Open => Some(Method::Open),
            Ask::Piece(_) => Some(Method::Piece),
            Ask::Comment => Some(Method::Comment),
            Ask::Version(_) | Ask::Project | Ask::Thread | Ask::Tools => None,
        }
    }
}

/// L'état d'un partage à un instant donné.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    Expired,
    Revoked,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Active => tr("Active", "Actif"),
            State::Expired => tr("Expired", "Expiré"),
            State::Revoked => tr("Revoked", "Révoqué"),
        }
    }
}

/// Ce qui décide d'une opération invitée, relu à chaque opération.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessState {
    pub right: Right,
    pub expires_ms: i64,
    pub revoked_ms: Option<i64>,
}

impl AccessState {
    /// La révocation l'emporte sur l'échéance ; l'échéance est atteinte à `expires_ms`.
    pub fn state(&self, now_ms: i64) -> State {
        if self.revoked_ms.is_some() {
            State::Revoked
        } else if now_ms >= self.expires_ms {
            State::Expired
        } else {
            State::Active
        }
    }
}

/// Un refus. Aucun motif ne porte de chemin, d'identifiant de session, de lien ni de contenu.
/// De nouveaux motifs peuvent s'ajouter : les clients gardent un cas par défaut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// Lien inconnu, secret faux ou élément absent : rien ne les distingue.
    #[error("{}", tr("This link does not open anything.", "Ce lien n’ouvre rien."))]
    NotFound,
    #[error("{}", tr("This link is read-only. Comments are not accepted.", "Ce lien est en lecture seule. Les commentaires ne sont pas acceptés."))]
    ReadOnly,
    #[error("{}", tr("This link has expired. Nothing new is accepted.", "Ce lien a expiré. Plus rien n’est accepté."))]
    Expired,
    #[error("{}", tr("This link was revoked. Nothing new is accepted.", "Ce lien a été révoqué. Plus rien n’est accepté."))]
    Revoked,
    #[error("{}", tr("Only the shared version can be opened from this link.", "Seule la version partagée s’ouvre depuis ce lien."))]
    Outside,
    #[error("{}", tr("Invalid request.", "Demande invalide."))]
    Invalid,
    #[error("{}", tr("This request was already used for a different comment. Nothing was added.", "Cette demande a déjà servi pour un autre commentaire. Rien n’a été ajouté."))]
    RequestReused,
    #[error("{}", tr("No sharing service is configured. Only the local simulation is available.", "Aucun service de partage n’est configuré. Seule la simulation locale est disponible."))]
    NoService,
    #[error("{}", tr("Sharing is busy. Try again.", "Le partage est occupé. Réessaie."))]
    Busy,
    #[error("{}", tr("The shared copy is unavailable.", "La copie partagée est indisponible."))]
    Unavailable,
}

impl Refusal {
    pub const ALL: [Refusal; 10] = [
        Refusal::NotFound,
        Refusal::ReadOnly,
        Refusal::Expired,
        Refusal::Revoked,
        Refusal::Outside,
        Refusal::Invalid,
        Refusal::RequestReused,
        Refusal::NoService,
        Refusal::Busy,
        Refusal::Unavailable,
    ];

    /// Code stable (tests, journaux expurgés, futurs clients).
    pub fn code(self) -> &'static str {
        match self {
            Refusal::NotFound => "notFound",
            Refusal::ReadOnly => "readOnly",
            Refusal::Expired => "expired",
            Refusal::Revoked => "revoked",
            Refusal::Outside => "outside",
            Refusal::Invalid => "invalid",
            Refusal::RequestReused => "requestReused",
            Refusal::NoService => "noService",
            Refusal::Busy => "busy",
            Refusal::Unavailable => "unavailable",
        }
    }
}

/// La règle d'une opération invitée : relue à chaque lecture de page, de pièce, de miniature
/// et à chaque commentaire, jamais mise en cache.
pub fn check(access: &AccessState, method: Method, now_ms: i64) -> Result<(), Refusal> {
    match access.state(now_ms) {
        State::Revoked => Err(Refusal::Revoked),
        State::Expired => Err(Refusal::Expired),
        State::Active if method.writes() && access.right != Right::Comment => Err(Refusal::ReadOnly),
        State::Active => Ok(()),
    }
}

/// Une durée de partage acceptable : strictement positive et au plus [`SHARE_MAX_MS`].
pub fn valid_duration(duration_ms: i64) -> Result<(), Refusal> {
    if duration_ms > 0 && duration_ms <= SHARE_MAX_MS { Ok(()) } else { Err(Refusal::Invalid) }
}

/// Le nom donné à l'invité par le propriétaire : 1 à 60 caractères, sans contrôle.
pub fn valid_label(label: &str) -> Result<String, Refusal> {
    let label = label.trim();
    let n = label.chars().count();
    if n == 0 || n > MAX_LABEL_CHARS || label.chars().any(char::is_control) {
        return Err(Refusal::Invalid);
    }
    Ok(label.to_owned())
}

/// Un commentaire acceptable : non vide, borné, sans caractère de contrôle hors retour à la
/// ligne et tabulation.
pub fn valid_comment(body: &str) -> Result<String, Refusal> {
    let body = body.trim();
    let n = body.chars().count();
    if n == 0 || n > MAX_COMMENT_CHARS || body.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(Refusal::Invalid);
    }
    Ok(body.to_owned())
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// L'identité opaque d'un partage : `s` suivi de 32 chiffres hexadécimaux.
pub fn valid_share_id(s: &str) -> bool {
    s.strip_prefix('s').is_some_and(|h| is_hex(h, SHARE_HEX))
}

/// Un lien invité : l'identité du partage et son secret. Le secret n'est jamais écrit dans un
/// journal ; `Debug` et [`GuestLink::masked`] le cachent.
#[derive(Clone, PartialEq, Eq)]
pub struct GuestLink {
    share: String,
    token: String,
}

impl GuestLink {
    pub fn new(share: &str, token: &str) -> Result<Self, Refusal> {
        if !valid_share_id(share) || !is_hex(token, TOKEN_HEX) {
            return Err(Refusal::NotFound);
        }
        Ok(GuestLink { share: share.to_owned(), token: token.to_owned() })
    }

    /// Lit un lien collé. Tout autre format (session, projet, chemin) n'ouvre rien.
    pub fn parse(text: &str) -> Result<Self, Refusal> {
        let rest = text.trim().strip_prefix(LINK_PREFIX).ok_or(Refusal::NotFound)?;
        let (share, token) = rest.split_once('#').ok_or(Refusal::NotFound)?;
        GuestLink::new(share, token)
    }

    pub fn share(&self) -> &str {
        &self.share
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// Le lien complet, secret compris : à montrer seulement sur demande explicite du propriétaire.
    pub fn url(&self) -> String {
        format!("{LINK_PREFIX}{}#{}", self.share, self.token)
    }

    /// Le lien sans son secret, pour l'affichage par défaut.
    pub fn masked(&self) -> String {
        format!("{LINK_PREFIX}{}#••••••••", self.share)
    }
}

impl fmt::Debug for GuestLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}

/// Où remettre la projection invitée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Endpoint {
    /// Le lecteur simulé de ce poste : rien ne sort de la machine.
    Simulation,
    /// Un service de partage réel : aucun n'est configuré.
    Service,
}

/// Seule la simulation locale est disponible ; un partage réel sans service est refusé.
pub fn endpoint(e: Endpoint) -> Result<(), Refusal> {
    match e {
        Endpoint::Simulation => Ok(()),
        Endpoint::Service => Err(Refusal::NoService),
    }
}

const PATH_STARTS: [&str; 8] = ["file://", "/Users/", "/home/", "/root/", "/private/", "/var/folders/", "~/", "C:\\Users\\"];

fn path_boundary(c: char) -> bool {
    c.is_whitespace() || "\"'`([<{=:,;*|".contains(c)
}

fn path_end(c: char) -> bool {
    c.is_whitespace() || "\"'`)]>},;".contains(c)
}

/// Un texte expurgé, prêt à être montré puis partagé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expurgated {
    pub text: String,
    /// Valeurs qui se lisaient comme des secrets, remplacées par [`REDACTED`].
    pub secrets: usize,
    /// Chemins personnels et valeurs privées connues, remplacés de même.
    pub passages: usize,
}

/// Expurge les textes d'un même partage, dans l'ordre. Le seul passage vers un partage : un secret
/// reconnu dans l'un est retiré de tous.
pub fn expurgate(texts: &[&str], private: &[&str]) -> Vec<Expurgated> {
    // Un code de couleur au milieu d'un jeton le cacherait au masqueur. Sans lui, le texte est
    // gardé tel quel, fins de ligne comprises.
    let hidden = |c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
    let clean: Vec<String> =
        texts.iter().map(|t| if t.contains(hidden) { secrets::strip_controls(t) } else { (*t).to_owned() }).collect();
    let clean: Vec<&str> = clean.iter().map(String::as_str).collect();
    secrets::mask_together(&clean, REDACTED)
        .into_iter()
        .map(|(text, secrets)| {
            let (text, passages) = redact_text(&text, private);
            Expurgated { text, secrets, passages }
        })
        .collect()
}

/// Expurge un texte avant partage : chaque valeur de `private` (dossier du projet, identifiants
/// de session ou de profil, au moins 4 caractères) puis tout chemin personnel absolu sont
/// remplacés par [`REDACTED`]. Renvoie le texte et le nombre de passages remplacés.
fn redact_text(text: &str, private: &[&str]) -> (String, usize) {
    let mut count = 0;
    let mut s = text.to_owned();
    let mut list: Vec<&str> = private.iter().map(|p| p.trim()).filter(|p| p.chars().count() >= 4).collect();
    list.sort_by_key(|p| std::cmp::Reverse(p.len()));
    list.dedup();
    for p in list {
        let n = s.matches(p).count();
        if n > 0 {
            count += n;
            s = s.replace(p, REDACTED);
        }
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if out.chars().last().is_none_or(path_boundary) && PATH_STARTS.iter().any(|p| rest.starts_with(p)) {
            let len = rest.char_indices().find(|(_, c)| path_end(*c)).map_or(rest.len(), |(j, _)| j);
            out.push_str(REDACTED);
            count += 1;
            i += len;
            continue;
        }
        let Some(c) = rest.chars().next() else { break };
        out.push(c);
        i += c.len_utf8();
    }
    (out, count)
}

#[cfg(test)]
mod tests;
