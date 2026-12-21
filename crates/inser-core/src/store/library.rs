//! Bibliothèque de projet (US46, FR-046) : des versions immuables de réponses, preuves et
//! documents, retrouvables indépendamment du fil qui les a produites.
//!
//! Une seule implémentation sur disque sert de bibliothèque locale et d'autorité de versions
//! commune : deux postes qui ouvrent la même racine (dossier partagé, ou deux `Library` dans
//! un test) se coordonnent par un verrou de projet et par la publication sans remplacement
//! d'un numéro de version (lien physique). Aucun réseau. Voir `docs/bibliotheque-projet.md`.
//!
//! Disposition sous la racine (dossiers `0700`, fichiers `0600` sous Unix) :
//!
//! ```text
//! profile.json                                    identité locale (opaque, aléatoire)
//! projects/<projet>/members.json                  droits explicites (jamais dérivés d'un nom)
//! projects/<projet>/objects/<aa>/<sha256>         contenus par empreinte, jamais supprimés
//! projects/<projet>/documents/<doc>/<n°>.json     versions publiées, immuables
//! projects/<projet>/staging/                      temporaires et reçus de pièces en attente
//! projects/<projet>/index.json                    cache reconstructible des versions
//! projects/<projet>/write.lock                    exclusion des écritures
//! ```
//!
//! Ordre d'une publication : droits, pièces vérifiées puis écrites en entier (temporaire,
//! `fsync`, lien), version parente attendue comparée sous verrou, manifeste lié sans
//! remplacement, puis index. Une panne avant le lien du manifeste laisse la version antérieure
//! active. L'index n'est qu'une projection reconstructible : versions, droits, titres et pièces
//! viennent toujours des manifestes validés et de `members.json`, et l'index est réécrit dès
//! qu'il en diffère. Un manifeste invalide (nom non canonique, identité en double, tailles ou
//! noms hors bornes) n'est pas une version ; son numéro n'est jamais repris.
//!
//! Un registre `members.json` absent dans un projet qui a déjà des données, ou illisible, n'est
//! jamais recréé : aucun propriétaire n'est élu par défaut. Une même identité de demande
//! rejouée avec un autre contenu est refusée (`RequestReused`), jamais confondue avec un succès.
//!
//! Chaque lecture, recherche, comparaison, export ou restauration relit `members.json` : un
//! accès retiré vaut dès l'opération suivante. Une version est privée par défaut ; une version
//! privée d'un autre auteur est introuvable pour le lecteur (ni recherche, ni lecture, ni
//! comparaison).

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ring::digest::{Context as Sha256, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// Sous-dossier de la bibliothèque locale dans le dossier de données de l'application.
pub const LIBRARY_DIR: &str = "library";
/// Version du format des manifestes, de `members.json` et de l'index.
pub const FORMAT: u32 = 1;
/// Bornes d'une version : pièces, taille d'une pièce, taille totale.
pub const MAX_PIECES: usize = 32;
pub const MAX_PIECE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_VERSION_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_TITLE: usize = 200;
pub const MAX_CATEGORY: usize = 80;
pub const MAX_PIECE_NAME: usize = 120;
pub const MAX_MEDIA: usize = 100;
/// Taille maximale d'un fichier de métadonnées (manifeste, membres, identité, reçu).
const MAX_META_BYTES: u64 = 1024 * 1024;
/// Taille maximale de l'index relu pour savoir s'il doit être réécrit.
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
/// Attente maximale du verrou d'écriture d'un projet.
const LOCK_WAIT: Duration = Duration::from_secs(5);
const CHUNK: usize = 64 * 1024;

pub type Result<T> = std::result::Result<T, LibraryError>;

// ---------- erreurs ----------

/// Motif d'un refus de droit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// Le profil n'est pas (ou plus) membre du projet.
    NotMember,
    /// Le profil peut lire mais pas publier.
    ReadOnly,
    /// Seul le propriétaire du projet gère ses membres.
    NotOwner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// La version devenue courante, si le profil peut la lire ; `None` : une version privée
    /// d'un autre auteur, dont rien n'est montré.
    pub head: Option<Version>,
    pub head_number: u32,
    /// Les pièces déjà vérifiées et écrites : à comparer, ou à publier sur `head` ou en variante.
    pub retry: Draft,
    pub staged: Vec<Piece>,
}

/// Les erreurs de la bibliothèque ; `kind()` donne un code stable. De nouveaux motifs peuvent
/// s'ajouter : les clients gardent un cas par défaut.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LibraryError {
    #[error("{}", denial_text(*.0))]
    Denied(Denial),
    #[error("{}", tr("This library item does not exist or is not readable.", "Cet élément de la bibliothèque n’existe pas ou n’est pas lisible."))]
    NotFound,
    #[error("{prefix}{0}", prefix = tr("Invalid library request: ", "Demande invalide pour la bibliothèque : "))]
    Invalid(String),
    #[error("{prefix}{list}", prefix = tr("Missing source files: ", "Fichiers source manquants : "), list = .0.join(", "))]
    MissingSources(Vec<String>),
    #[error("{prefix}{list}", prefix = tr("Content changed since it was shown: ", "Contenu modifié depuis son affichage : "), list = .0.join(", "))]
    Mismatch(Vec<String>),
    #[error("{prefix}{0}", prefix = tr("Too large for the library: ", "Trop volumineux pour la bibliothèque : "))]
    TooLarge(String),
    #[error("{}", tr("Someone saved a newer version first. Compare, or save yours as a variant.", "Une version plus récente a été enregistrée entre-temps. Compare, ou enregistre la tienne en variante."))]
    Conflict(Box<Conflict>),
    #[error("{}", tr("Storage is full. The previous version stays active.", "Le stockage est plein. La version précédente reste active."))]
    StorageFull,
    #[error("{}", tr("Saving was interrupted. The last complete version stays active.", "L’enregistrement a été interrompu. La dernière version complète reste active."))]
    Interrupted,
    #[error("{prefix}{list}", prefix = tr("Damaged or missing pieces: ", "Pièces endommagées ou absentes : "), list = .0.join(", "))]
    Damaged(Vec<String>),
    #[error("{prefix}{}", .0.display(), prefix = tr("Already exists, nothing was overwritten: ", "Existe déjà, rien n’a été écrasé : "))]
    Exists(PathBuf),
    #[error("{}", tr("The library is busy on another device. Try again.", "La bibliothèque est occupée sur un autre poste. Réessaie."))]
    Busy,
    #[error("{prefix}{0}", prefix = tr("Library storage: ", "stockage de la bibliothèque : "))]
    Io(String),
    /// La même identité de demande a déjà publié un autre contenu ou d'autres métadonnées.
    #[error("{}", tr("This save request was already used for different content. Nothing was saved.", "Cette demande d’enregistrement a déjà servi pour un autre contenu. Rien n’a été enregistré."))]
    RequestReused,
}

fn denial_text(d: Denial) -> &'static str {
    match d {
        Denial::NotMember => tr("You no longer have access to this project’s library.", "Tu n’as plus accès à la bibliothèque de ce projet."),
        Denial::ReadOnly => tr("You can read this library but not save to it.", "Tu peux lire cette bibliothèque mais pas y enregistrer."),
        Denial::NotOwner => tr("Only the project owner manages library access.", "Seul le propriétaire du projet gère l’accès à la bibliothèque."),
    }
}

impl LibraryError {
    /// Code stable (journaux expurgés, tests, futurs clients).
    pub fn kind(&self) -> &'static str {
        match self {
            LibraryError::Denied(_) => "denied",
            LibraryError::NotFound => "notFound",
            LibraryError::Invalid(_) => "invalid",
            LibraryError::MissingSources(_) => "missingSources",
            LibraryError::Mismatch(_) => "mismatch",
            LibraryError::TooLarge(_) => "tooLarge",
            LibraryError::Conflict(_) => "conflict",
            LibraryError::StorageFull => "storageFull",
            LibraryError::Interrupted => "interrupted",
            LibraryError::Damaged(_) => "damaged",
            LibraryError::Exists(_) => "exists",
            LibraryError::Busy => "busy",
            LibraryError::Io(_) => "io",
            LibraryError::RequestReused => "requestReused",
        }
    }
}

fn io_err(e: io::Error) -> LibraryError {
    if e.kind() == io::ErrorKind::StorageFull {
        LibraryError::StorageFull
    } else {
        LibraryError::Io(e.kind().to_string())
    }
}

// ---------- identités ----------

fn valid_id(s: &str) -> Result<()> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && s.as_bytes()[0].is_ascii_alphanumeric();
    if ok { Ok(()) } else { Err(LibraryError::Invalid(tr("identifier", "identifiant").into())) }
}

macro_rules! ident {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);
        impl $name {
            /// Une identité opaque : 1 à 64 caractères `[A-Za-z0-9_-]`, jamais un chemin.
            pub fn parse(s: &str) -> Result<Self> {
                valid_id(s).map(|()| Self(s.to_owned()))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl TryFrom<String> for $name {
            type Error = LibraryError;
            fn try_from(s: String) -> Result<Self> {
                valid_id(&s).map(|()| Self(s))
            }
        }
        impl From<$name> for String {
            fn from(v: $name) -> String {
                v.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

ident!(
    /// Un projet. L'identité ne confère aucun droit : ils viennent de `members.json`.
    ProjectId
);
ident!(
    /// Un profil (auteur, lecteur).
    ProfileId
);
ident!(
    /// Un document : la suite des versions d'un même contenu.
    DocumentId
);
ident!(
    /// L'identité immuable d'une version publiée.
    VersionId
);

impl ProjectId {
    /// La clé locale d'un dossier de projet : une empreinte du chemin, sans le chemin lui-même.
    pub fn for_folder(path: &str) -> ProjectId {
        let key = path.trim().trim_end_matches(['/', '\\']);
        ProjectId(format!("p{}", &hex(ring::digest::digest(&SHA256, key.as_bytes()).as_ref())[..32]))
    }
}

/// Une identité de demande stable pour une même intention (mêmes `parts`), valable comme
/// `Draft::request` : rejouée après une coupure, elle ne publie pas deux fois.
pub fn request_key(parts: &[&str]) -> String {
    let mut sha = Sha256::new(&SHA256);
    for p in parts {
        sha.update(&(p.len() as u64).to_le_bytes());
        sha.update(p.as_bytes());
    }
    format!("q{}", &hex(sha.finish().as_ref())[..40])
}

/// L'empreinte SHA-256 (hexadécimal minuscule) utilisée pour les pièces.
pub fn fingerprint(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&SHA256, bytes).as_ref())
}

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

fn fresh(rng: &SystemRandom, prefix: &str) -> Result<String> {
    let mut b = [0u8; 16];
    rng.fill(&mut b).map_err(|_| LibraryError::Io("rng".into()))?;
    Ok(format!("{prefix}{}", hex(&b)))
}

// ---------- modèle ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Reader,
    Writer,
    Owner,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub profile: ProfileId,
    pub role: Role,
}

/// Les droits d'un projet, décidés par son propriétaire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Members {
    pub format: u32,
    pub project: ProjectId,
    pub members: Vec<Member>,
}

impl Members {
    pub fn role_of(&self, who: &ProfileId) -> Option<Role> {
        self.members.iter().find(|m| &m.profile == who).map(|m| m.role)
    }
}

/// Qui peut lire une version. `Private` par défaut : l'auteur seul.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    #[default]
    Private,
    /// Tout membre du projet (lecteur, rédacteur, propriétaire).
    Project,
}

/// D'où vient une version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Origin {
    /// Une réponse d'un fil : sa session et son message.
    Thread { task: String, message: String },
    /// Une restauration : une copie additive d'une version antérieure du même document.
    Restore { from: VersionId, number: u32 },
    /// Une variante publiée après une collision, à partir d'un autre document.
    Variant { of: DocumentId, base: Option<VersionId> },
    /// Un fichier choisi hors d'un fil.
    Import,
}

/// Une pièce d'une version : son nom, son empreinte, sa taille, son type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Piece {
    pub name: String,
    pub sha256: String,
    pub size: u64,
    pub media: String,
}

/// Une version publiée : immuable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub format: u32,
    pub project: ProjectId,
    pub document: DocumentId,
    pub number: u32,
    pub id: VersionId,
    pub parent: Option<VersionId>,
    pub author: ProfileId,
    pub origin: Origin,
    pub title: String,
    pub category: String,
    pub access: Access,
    /// Millisecondes depuis l'époque Unix.
    pub created_ms: i64,
    pub pieces: Vec<Piece>,
    /// Identité de la demande : une même demande rejouée ne publie pas deux fois.
    pub request: String,
}

/// Une version et son état sur ce stockage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub version: Version,
    /// Toutes les pièces sont présentes avec leur taille (l'empreinte est vérifiée à la lecture).
    pub complete: bool,
}

/// Un document tel qu'un lecteur le voit : seules ses versions lisibles comptent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSummary {
    pub document: DocumentId,
    /// La dernière version lisible et complète.
    pub latest: Version,
    pub readable_versions: usize,
}

/// D'où lire une pièce à enregistrer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Bytes(Vec<u8>),
    /// Un fichier régulier (jamais un lien) ; `sha256` : l'empreinte annoncée par le fil.
    File { path: PathBuf, sha256: Option<String> },
    /// Un contenu déjà dans ce projet : lisible par l'auteur ou mis en attente par lui.
    Stored { sha256: String, size: u64 },
    /// Le fil connaît la pièce mais ne peut plus la fournir.
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftPiece {
    pub name: String,
    pub media: String,
    pub source: Source,
}

/// Une demande de publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub project: ProjectId,
    /// `None` : un nouveau document.
    pub document: Option<DocumentId>,
    /// La version courante attendue du document (`None` pour un nouveau document).
    pub parent: Option<VersionId>,
    pub title: String,
    pub category: String,
    pub access: Access,
    pub origin: Origin,
    pub pieces: Vec<DraftPiece>,
    /// 1 à 64 caractères `[A-Za-z0-9_-]`, stable pour une même intention de l'utilisateur.
    pub request: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub version: Version,
    /// La même demande était déjà publiée : rien de nouveau n'a été écrit.
    pub deduplicated: bool,
    /// L'index n'a pas pu être écrit ; il sera reconstruit à la prochaine lecture.
    pub index_current: bool,
}

/// État d'une pièce entre deux versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceChange {
    Same,
    Changed,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceDiff {
    pub name: String,
    pub change: PieceChange,
    pub left: Option<Piece>,
    pub right: Option<Piece>,
}

/// Les pièces de `left` et `right` par nom, dans l'ordre de `left` puis les ajouts.
pub fn diff_pieces(left: &[Piece], right: &[Piece]) -> Vec<PieceDiff> {
    let mut out: Vec<PieceDiff> = left
        .iter()
        .map(|l| {
            let r = right.iter().find(|r| r.name == l.name);
            let change = match r {
                None => PieceChange::Removed,
                Some(r) if r.sha256 == l.sha256 => PieceChange::Same,
                Some(_) => PieceChange::Changed,
            };
            PieceDiff { name: l.name.clone(), change, left: Some(l.clone()), right: r.cloned() }
        })
        .collect();
    for r in right.iter().filter(|r| !left.iter().any(|l| l.name == r.name)) {
        out.push(PieceDiff { name: r.name.clone(), change: PieceChange::Added, left: None, right: Some(r.clone()) });
    }
    out
}

// ---------- pannes simulées ----------

/// Étape d'une publication où une panne est simulée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Piece,
    Manifest,
    Index,
}

/// Une panne à simuler, une seule fois, à la prochaine publication (tests, automation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Le disque refuse l'écriture (`ENOSPC`) : le temporaire est retiré.
    StorageFull(Stage),
    /// Le processus s'arrête : le temporaire reste, comme après une coupure.
    Interrupted(Stage),
}

// ---------- autorité ----------

/// Ce qu'attendent les vues, US47 (document rendu) et US48 (partage) d'une autorité de
/// versions : chaque appel nomme le profil et le projet et vérifie les droits de nouveau.
pub trait VersionAuthority: Send + Sync {
    fn members(&self, who: &ProfileId, project: &ProjectId) -> Result<Members>;
    fn documents(&self, who: &ProfileId, project: &ProjectId) -> Result<Vec<DocumentSummary>>;
    fn history(&self, who: &ProfileId, project: &ProjectId, document: &DocumentId) -> Result<Vec<Entry>>;
    fn search(&self, who: &ProfileId, project: &ProjectId, query: &str) -> Result<Vec<Entry>>;
    fn version(&self, who: &ProfileId, project: &ProjectId, id: &VersionId) -> Result<Version>;
    fn read_piece(&self, who: &ProfileId, project: &ProjectId, id: &VersionId, name: &str) -> Result<Vec<u8>>;
    fn publish(&self, who: &ProfileId, draft: Draft) -> Result<Published>;
    fn restore(&self, who: &ProfileId, project: &ProjectId, id: &VersionId, expected_head: &VersionId, request: &str) -> Result<Published>;
    fn compare(&self, who: &ProfileId, project: &ProjectId, left: &VersionId, right: &VersionId) -> Result<Vec<PieceDiff>>;
    fn export(&self, who: &ProfileId, project: &ProjectId, id: &VersionId, into: &Path) -> Result<PathBuf>;
}

/// La bibliothèque sur disque, locale ou commune à plusieurs postes.
pub struct Library {
    root: PathBuf,
    rng: SystemRandom,
    fault: Mutex<Option<Fault>>,
}

impl fmt::Debug for Library {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Library")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileFile {
    format: u32,
    profile: ProfileId,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexFile {
    format: u32,
    slots: Vec<String>,
    versions: Vec<Version>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    author: ProfileId,
    digests: Vec<String>,
}

/// Rendu explicitement à sa fin (US50, `crate::file_lock`).
struct Lock(#[allow(dead_code)] crate::file_lock::Locked);

impl Library {
    /// Ouvre (ou crée, privée) la racine `root`. Une racine qui est un lien est refusée.
    pub fn open(root: &Path) -> Result<Library> {
        private_dir(root)?;
        Ok(Library { root: root.to_owned(), rng: SystemRandom::new(), fault: Mutex::new(None) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Simule une panne à la prochaine publication (`None` : aucune).
    #[doc(hidden)]
    pub fn inject(&self, fault: Option<Fault>) {
        *self.fault.lock().unwrap_or_else(|e| e.into_inner()) = fault;
    }

    fn fault_at(&self, stage: Stage) -> Option<Fault> {
        let mut slot = self.fault.lock().unwrap_or_else(|e| e.into_inner());
        match *slot {
            Some(f @ (Fault::StorageFull(s) | Fault::Interrupted(s))) if s == stage => {
                *slot = None;
                Some(f)
            }
            _ => None,
        }
    }

    /// L'identité locale de ce poste, créée une fois au hasard ; ne confère aucun droit.
    pub fn local_profile(&self) -> Result<ProfileId> {
        let path = self.root.join("profile.json");
        if let Some(text) = read_small(&path)? {
            let file: ProfileFile = serde_json::from_str(&text).map_err(|_| LibraryError::Damaged(vec!["profile.json".into()]))?;
            return Ok(file.profile);
        }
        let profile = ProfileId(fresh(&self.rng, "u")?);
        let text = serde_json::to_vec(&ProfileFile { format: FORMAT, profile: profile.clone() }).map_err(|e| LibraryError::Io(e.to_string()))?;
        match publish_new(&self.root, &path, &text, &self.rng) {
            Ok(()) => Ok(profile),
            // Un autre processus l'a créée : la sienne fait foi.
            Err(LibraryError::Exists(_)) => self.local_profile(),
            Err(e) => Err(e),
        }
    }

    fn project_dir(&self, project: &ProjectId) -> PathBuf {
        self.root.join("projects").join(project.as_str())
    }

    /// Crée la bibliothèque du projet avec `who` pour propriétaire si elle n'existe pas ; sinon
    /// ne change rien. Renvoie les membres si `who` en fait partie. Un projet qui a déjà des
    /// données mais plus de registre des membres est `Damaged` : personne n'est élu.
    pub fn ensure_project(&self, who: &ProfileId, project: &ProjectId) -> Result<Members> {
        let dir = self.project_dir(project);
        private_dir(&self.root.join("projects"))?;
        private_dir(&dir)?;
        let path = dir.join("members.json");
        if read_small(&path)?.is_none() {
            // Seules des étapes réservées aux membres créent ces entrées ; `write.lock` peut venir
            // d'un refus et ne compte pas.
            let existing = ["documents", "objects", "staging", "index.json"].iter().any(|n| fs::symlink_metadata(dir.join(n)).is_ok());
            if existing {
                return Err(LibraryError::Damaged(vec!["members.json".into()]));
            }
            let members = Members { format: FORMAT, project: project.clone(), members: vec![Member { profile: who.clone(), role: Role::Owner }] };
            let text = serde_json::to_vec(&members).map_err(|e| LibraryError::Io(e.to_string()))?;
            match publish_new(&dir, &path, &text, &self.rng) {
                Ok(()) | Err(LibraryError::Exists(_)) => {}
                Err(e) => return Err(e),
            }
        }
        self.role(who, project).and_then(|_| self.load_members(project))
    }

    fn load_members(&self, project: &ProjectId) -> Result<Members> {
        let path = self.project_dir(project).join("members.json");
        let text = read_small(&path)?.ok_or(LibraryError::Denied(Denial::NotMember))?;
        let damaged = || LibraryError::Damaged(vec!["members.json".into()]);
        let members: Members = serde_json::from_str(&text).map_err(|_| damaged())?;
        let mut seen = BTreeSet::new();
        let sane = members.project == *project
            && (1..=FORMAT).contains(&members.format)
            && members.members.iter().any(|m| m.role == Role::Owner)
            && members.members.iter().all(|m| seen.insert(&m.profile));
        if !sane {
            return Err(damaged());
        }
        Ok(members)
    }

    fn role(&self, who: &ProfileId, project: &ProjectId) -> Result<Role> {
        self.load_members(project)?.role_of(who).ok_or(LibraryError::Denied(Denial::NotMember))
    }

    fn writer(&self, who: &ProfileId, project: &ProjectId) -> Result<()> {
        match self.role(who, project)? {
            Role::Reader => Err(LibraryError::Denied(Denial::ReadOnly)),
            _ => Ok(()),
        }
    }

    /// Donne (ou change) le rôle de `profile` ; réservé au propriétaire.
    pub fn grant(&self, owner: &ProfileId, project: &ProjectId, profile: &ProfileId, role: Role) -> Result<()> {
        self.change_members(owner, project, |m| {
            m.members.retain(|x| &x.profile != profile);
            m.members.push(Member { profile: profile.clone(), role });
        })
    }

    /// Retire `profile` du projet ; effectif dès sa prochaine opération.
    pub fn revoke(&self, owner: &ProfileId, project: &ProjectId, profile: &ProfileId) -> Result<()> {
        if owner == profile {
            return Err(LibraryError::Invalid(tr("the owner cannot remove themselves", "le propriétaire ne peut pas se retirer").into()));
        }
        self.change_members(owner, project, |m| m.members.retain(|x| &x.profile != profile))
    }

    fn change_members(&self, owner: &ProfileId, project: &ProjectId, f: impl FnOnce(&mut Members)) -> Result<()> {
        // Un non-membre est refusé avant de créer quoi que ce soit ; relu sous verrou ensuite.
        self.role(owner, project)?;
        let _lock = self.lock(project)?;
        let mut members = self.load_members(project)?;
        if members.role_of(owner) != Some(Role::Owner) {
            return Err(LibraryError::Denied(if members.role_of(owner).is_some() { Denial::NotOwner } else { Denial::NotMember }));
        }
        f(&mut members);
        let text = serde_json::to_vec(&members).map_err(|e| LibraryError::Io(e.to_string()))?;
        replace_file(&self.project_dir(project), &self.project_dir(project).join("members.json"), &text, &self.rng)
    }

    fn lock(&self, project: &ProjectId) -> Result<Lock> {
        let dir = self.project_dir(project);
        private_dir(&dir)?;
        let path = dir.join("write.lock");
        refuse_link(&path)?;
        let file = private_open(OpenOptions::new().create(true).truncate(false).read(true).write(true), &path).map_err(io_err)?;
        let start = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Lock(crate::file_lock::Locked::held(file))),
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => std::thread::sleep(Duration::from_millis(20)),
                Err(fs::TryLockError::WouldBlock) => return Err(LibraryError::Busy),
                Err(fs::TryLockError::Error(e)) => return Err(io_err(e)),
            }
        }
    }

    /// Retire les temporaires laissés par une publication interrompue. Sous verrou : aucune
    /// publication n'est en cours. Ne touche jamais aux contenus (`objects/`).
    pub fn recover(&self, who: &ProfileId, project: &ProjectId) -> Result<usize> {
        self.writer(who, project)?;
        let _lock = self.lock(project)?;
        let dir = self.project_dir(project);
        let mut removed = 0;
        for folder in [dir.join("staging"), dir] {
            let Ok(items) = fs::read_dir(&folder) else { continue };
            for item in items.flatten() {
                let path = item.path();
                let is_tmp = path.extension().is_some_and(|e| e == "tmp");
                if is_tmp && item.file_type().is_ok_and(|t| t.is_file()) && fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    // ----- lecture -----

    fn slots(&self, project: &ProjectId) -> Result<Vec<(DocumentId, u32, PathBuf)>> {
        let docs = self.project_dir(project).join("documents");
        let mut out = vec![];
        let Ok(items) = fs::read_dir(&docs) else { return Ok(out) };
        for doc in items.flatten() {
            let Some(id) = doc.file_name().to_str().and_then(|s| DocumentId::parse(s).ok()) else { continue };
            if !doc.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(files) = fs::read_dir(doc.path()) else { continue };
            for f in files.flatten() {
                let name = f.file_name();
                let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".json")) else { continue };
                // Seul le nom canonique `{n:06}.json` occupe un numéro : `2.json` et `000002.json`
                // ne peuvent pas se disputer la version 2.
                let Some(n) = stem.parse::<u32>().ok().filter(|n| *n >= 1 && format!("{n:06}") == stem) else { continue };
                if f.file_type().is_ok_and(|t| t.is_file()) {
                    out.push((id.clone(), n, f.path()));
                }
            }
        }
        out.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        Ok(out)
    }

    fn slot_key(doc: &DocumentId, n: u32) -> String {
        format!("{doc}/{n}")
    }

    /// Toutes les versions publiées, toujours relues des manifestes validés : l'index n'est
    /// jamais l'autorité des versions, des droits, des titres ou des pièces. Il est réécrit
    /// s'il diffère. Aucun filtrage : usage interne seulement.
    fn all_versions(&self, project: &ProjectId) -> Result<Vec<Version>> {
        let slots = self.slots(project)?;
        let versions = self.read_manifests(project, &slots);
        // Projection seulement : un échec d'écriture n'empêche pas la lecture.
        let _ = self.sync_index(project, &slots, &versions, false);
        Ok(versions)
    }

    /// Les manifestes valides. Un manifeste illisible ou incohérent n'est pas une version ; une
    /// identité portée par plusieurs manifestes n'en désigne aucun (aucune copie ne fait foi).
    fn read_manifests(&self, project: &ProjectId, slots: &[(DocumentId, u32, PathBuf)]) -> Vec<Version> {
        let versions: Vec<Version> = slots
            .iter()
            .filter_map(|(doc, n, path)| {
                let text = read_small(path).ok()??;
                let v: Version = serde_json::from_str(&text).ok()?;
                sane_manifest(&v, project, doc, *n).then_some(v)
            })
            .collect();
        let mut seen = BTreeSet::new();
        let duplicated: BTreeSet<&VersionId> = versions.iter().filter(|v| !seen.insert(&v.id)).map(|v| &v.id).collect();
        if duplicated.is_empty() {
            return versions;
        }
        let duplicated: BTreeSet<VersionId> = duplicated.into_iter().cloned().collect();
        versions.into_iter().filter(|v| !duplicated.contains(&v.id)).collect()
    }

    /// Réécrit l'index s'il diffère de la projection des manifestes (`force` : toujours).
    fn sync_index(&self, project: &ProjectId, slots: &[(DocumentId, u32, PathBuf)], versions: &[Version], force: bool) -> Result<()> {
        let index = IndexFile { format: FORMAT, slots: slots.iter().map(|(d, n, _)| Self::slot_key(d, *n)).collect(), versions: versions.to_vec() };
        let text = serde_json::to_vec(&index).map_err(|e| LibraryError::Io(e.to_string()))?;
        let dir = self.project_dir(project);
        let path = dir.join("index.json");
        if !force && read_bounded(&path, MAX_INDEX_BYTES).ok().flatten().is_some_and(|stored| stored.as_bytes() == text.as_slice()) {
            return Ok(());
        }
        replace_file(&dir, &path, &text, &self.rng)
    }

    /// Reconstruit l'index depuis les manifestes (réservé aux membres).
    pub fn rebuild_index(&self, who: &ProfileId, project: &ProjectId) -> Result<usize> {
        self.role(who, project)?;
        let slots = self.slots(project)?;
        let versions = self.read_manifests(project, &slots);
        self.sync_index(project, &slots, &versions, true)?;
        Ok(versions.len())
    }

    fn can_read(who: &ProfileId, v: &Version) -> bool {
        match v.access {
            Access::Private => v.author == *who,
            Access::Project => true,
        }
    }

    /// Les versions que `who` peut lire, droits vérifiés avant tout le reste.
    fn readable(&self, who: &ProfileId, project: &ProjectId) -> Result<Vec<Entry>> {
        self.role(who, project)?;
        let all = self.all_versions(project)?;
        Ok(all
            .into_iter()
            .filter(|v| Self::can_read(who, v))
            .map(|v| {
                let complete = self.is_complete(project, &v);
                Entry { version: v, complete }
            })
            .collect())
    }

    fn object_path(&self, project: &ProjectId, sha: &str) -> PathBuf {
        self.project_dir(project).join("objects").join(&sha[..2]).join(sha)
    }

    fn is_complete(&self, project: &ProjectId, v: &Version) -> bool {
        v.pieces.iter().all(|p| {
            valid_sha(&p.sha256)
                && fs::symlink_metadata(self.object_path(project, &p.sha256)).is_ok_and(|m| m.is_file() && m.len() == p.size)
        })
    }

    fn find(&self, who: &ProfileId, project: &ProjectId, id: &VersionId) -> Result<Version> {
        self.role(who, project)?;
        self.all_versions(project)?
            .into_iter()
            .find(|v| &v.id == id && Self::can_read(who, v))
            .ok_or(LibraryError::NotFound)
    }

    fn read_object(&self, project: &ProjectId, piece: &Piece) -> Result<Vec<u8>> {
        let damaged = || LibraryError::Damaged(vec![piece.name.clone()]);
        if !valid_sha(&piece.sha256) || piece.size > MAX_PIECE_BYTES {
            return Err(damaged());
        }
        let path = self.object_path(project, &piece.sha256);
        let file = match open_regular(&path) {
            Ok(f) => f,
            Err(_) => return Err(damaged()),
        };
        let mut buf = Vec::with_capacity(piece.size as usize);
        file.take(piece.size + 1).read_to_end(&mut buf).map_err(|_| damaged())?;
        if buf.len() as u64 != piece.size || hex(ring::digest::digest(&SHA256, &buf).as_ref()) != piece.sha256 {
            return Err(damaged());
        }
        Ok(buf)
    }

    // ----- écriture -----

    fn stage_piece(&self, project: &ProjectId, piece: &DraftPiece, readable: &BTreeSet<String>, receipts: &BTreeSet<String>) -> Result<Piece> {
        let staging = self.project_dir(project).join("staging");
        private_dir(&staging)?;
        let (mut reader, expected): (Box<dyn Read>, Option<String>) = match &piece.source {
            Source::Bytes(b) => (Box::new(io::Cursor::new(b.clone())), None),
            Source::File { path, sha256 } => (Box::new(open_regular(path).map_err(|_| LibraryError::MissingSources(vec![piece.name.clone()]))?), sha256.clone()),
            Source::Stored { sha256, size } => {
                if !(readable.contains(sha256) || receipts.contains(sha256)) {
                    // Une empreinte devinée ne donne accès à rien.
                    return Err(LibraryError::NotFound);
                }
                let stored = Piece { name: piece.name.clone(), sha256: sha256.clone(), size: *size, media: piece.media.clone() };
                self.read_object(project, &stored).map_err(|_| LibraryError::MissingSources(vec![piece.name.clone()]))?;
                return Ok(stored);
            }
            Source::Absent => return Err(LibraryError::MissingSources(vec![piece.name.clone()])),
        };
        let tmp = staging.join(format!("{}.tmp", fresh(&self.rng, "o")?));
        let mut out = private_open(OpenOptions::new().write(true).create_new(true), &tmp).map_err(io_err)?;
        let mut sha = Sha256::new(&SHA256);
        let mut size = 0u64;
        let mut buf = vec![0u8; CHUNK];
        let copied: Result<()> = (|| {
            loop {
                let n = reader.read(&mut buf).map_err(|_| LibraryError::MissingSources(vec![piece.name.clone()]))?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > MAX_PIECE_BYTES {
                    return Err(LibraryError::TooLarge(piece.name.clone()));
                }
                sha.update(&buf[..n]);
                out.write_all(&buf[..n]).map_err(io_err)?;
            }
            match self.fault_at(Stage::Piece) {
                Some(Fault::StorageFull(_)) => return Err(LibraryError::StorageFull),
                Some(Fault::Interrupted(_)) => return Err(LibraryError::Interrupted),
                None => {}
            }
            out.sync_all().map_err(io_err)
        })();
        drop(out);
        if let Err(e) = copied {
            // Une coupure laisse son temporaire ; `recover` le retirera.
            if e != LibraryError::Interrupted {
                let _ = fs::remove_file(&tmp);
            }
            return Err(e);
        }
        let digest = hex(sha.finish().as_ref());
        if let Some(expected) = expected.filter(|e| !e.is_empty()) {
            if !expected.eq_ignore_ascii_case(&digest) {
                let _ = fs::remove_file(&tmp);
                return Err(LibraryError::Mismatch(vec![piece.name.clone()]));
            }
        }
        let target = self.object_path(project, &digest);
        let placed = private_dir(&self.project_dir(project).join("objects"))
            .and_then(|()| private_dir(target.parent().unwrap_or(&staging)))
            .and_then(|()| match fs::hard_link(&tmp, &target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let existing = Piece { name: piece.name.clone(), sha256: digest.clone(), size, media: String::new() };
                    if self.read_object(project, &existing).is_err() {
                        // Le contenu de cette empreinte était endommagé : on le répare.
                        fs::rename(&tmp, &target).map_err(io_err)
                    } else {
                        Ok(())
                    }
                }
                Err(e) => Err(io_err(e)),
            });
        let _ = fs::remove_file(&tmp);
        placed?;
        sync_dir(target.parent().unwrap_or(&staging));
        Ok(Piece { name: piece.name.clone(), sha256: digest, size, media: piece.media.clone() })
    }

    fn validate(draft: &Draft) -> Result<()> {
        let bad = |what: &str| Err(LibraryError::Invalid(what.to_owned()));
        let title = draft.title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || title.chars().any(char::is_control) {
            return bad(tr("name", "nom"));
        }
        if draft.category.chars().count() > MAX_CATEGORY || draft.category.chars().any(char::is_control) {
            return bad(tr("category", "catégorie"));
        }
        if valid_id(&draft.request).is_err() {
            return bad(tr("request", "demande"));
        }
        if draft.document.is_none() && draft.parent.is_some() {
            return bad(tr("parent version", "version parente"));
        }
        if draft.pieces.is_empty() || draft.pieces.len() > MAX_PIECES {
            return bad(tr("pieces", "pièces"));
        }
        let mut seen = BTreeSet::new();
        for p in &draft.pieces {
            if !valid_piece_name(&p.name) || !seen.insert(p.name.to_lowercase()) {
                return Err(LibraryError::Invalid(p.name.chars().take(MAX_PIECE_NAME).collect()));
            }
            if p.media.len() > MAX_MEDIA || p.media.chars().any(char::is_control) {
                return bad("media");
            }
        }
        Ok(())
    }

    fn receipts(&self, who: &ProfileId, project: &ProjectId, request: &str) -> BTreeSet<String> {
        let path = self.project_dir(project).join("staging").join(format!("{request}.receipt"));
        read_small(&path)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str::<Receipt>(&t).ok())
            .filter(|r| &r.author == who)
            .map(|r| r.digests.into_iter().collect())
            .unwrap_or_default()
    }

    /// `draft` décrit-il exactement la version `v` déjà publiée sous la même demande ? Rien n'est
    /// écrit. Une pièce dont le contenu ne peut plus être établi est une source manquante.
    fn same_request(draft: &Draft, v: &Version) -> Result<bool> {
        let same_meta = draft.document.as_ref().map_or(v.parent.is_none(), |d| d == &v.document)
            && draft.parent == v.parent
            && draft.title.trim() == v.title
            && draft.category.trim() == v.category
            && draft.access == v.access
            && draft.origin == v.origin
            && draft.pieces.len() == v.pieces.len()
            && draft.pieces.iter().zip(&v.pieces).all(|(d, p)| d.name == p.name && d.media == p.media);
        if !same_meta {
            return Ok(false);
        }
        for (d, p) in draft.pieces.iter().zip(&v.pieces) {
            let (sha, size) = digest_source(d)?;
            if sha != p.sha256 || size.is_some_and(|s| s != p.size) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn publish_locked(&self, who: &ProfileId, draft: Draft) -> Result<Published> {
        let project = draft.project.clone();
        self.writer(who, &project)?;
        Self::validate(&draft)?;
        let _lock = self.lock(&project)?;
        // Relu sous verrou : un retrait d'accès concurrent s'applique.
        self.writer(who, &project)?;
        let versions = self.all_versions(&project)?;
        if let Some(v) = versions.iter().find(|v| v.request == draft.request && v.author == *who) {
            // Rejouée, la demande ne vaut succès que pour la même intention et le même contenu.
            if !Self::same_request(&draft, v)? {
                return Err(LibraryError::RequestReused);
            }
            return Ok(Published { version: v.clone(), deduplicated: true, index_current: true });
        }
        // Les absences d'abord, toutes signalées ensemble, avant d'écrire quoi que ce soit.
        let missing: Vec<String> = draft
            .pieces
            .iter()
            .filter(|p| match &p.source {
                Source::Absent => true,
                Source::File { path, .. } => !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()),
                _ => false,
            })
            .map(|p| p.name.clone())
            .collect();
        if !missing.is_empty() {
            return Err(LibraryError::MissingSources(missing));
        }
        let readable: BTreeSet<String> =
            versions.iter().filter(|v| Self::can_read(who, v)).flat_map(|v| v.pieces.iter().map(|p| p.sha256.clone())).collect();
        let receipts = self.receipts(who, &project, &draft.request);
        let mut pieces = vec![];
        let mut total = 0u64;
        for p in &draft.pieces {
            let piece = self.stage_piece(&project, p, &readable, &receipts)?;
            total += piece.size;
            if total > MAX_VERSION_BYTES {
                return Err(LibraryError::TooLarge(draft.title.clone()));
            }
            pieces.push(piece);
        }
        // La version parente attendue doit être la courante.
        let docs_dir = self.project_dir(&project).join("documents");
        private_dir(&docs_dir)?;
        let (document, number) = match &draft.document {
            None => (DocumentId(fresh(&self.rng, "d")?), 1),
            Some(doc) => {
                let head = versions.iter().filter(|v| &v.document == doc).max_by_key(|v| v.number);
                let Some(head) = head else { return Err(LibraryError::NotFound) };
                // Un document sans aucune version lisible n'existe pas pour ce profil.
                if !versions.iter().any(|v| &v.document == doc && Self::can_read(who, v)) {
                    return Err(LibraryError::NotFound);
                }
                if draft.parent.as_ref() != Some(&head.id) {
                    return Err(self.conflict(who, &project, head, draft, pieces));
                }
                // Un numéro occupé par un manifeste illisible n'est jamais repris.
                let last = self.slots(&project)?.iter().filter(|(d, _, _)| d == doc).map(|(_, n, _)| *n).max().unwrap_or(0);
                (doc.clone(), last.max(head.number) + 1)
            }
        };
        let doc_dir = docs_dir.join(document.as_str());
        private_dir(&doc_dir)?;
        let version = Version {
            format: FORMAT,
            project: project.clone(),
            document: document.clone(),
            number,
            id: VersionId(fresh(&self.rng, "v")?),
            parent: draft.parent.clone(),
            author: who.clone(),
            origin: draft.origin.clone(),
            title: draft.title.trim().to_owned(),
            category: draft.category.trim().to_owned(),
            access: draft.access,
            created_ms: now_ms(),
            pieces,
            request: draft.request.clone(),
        };
        let text = serde_json::to_vec_pretty(&version).map_err(|e| LibraryError::Io(e.to_string()))?;
        let staging = self.project_dir(&project).join("staging");
        private_dir(&staging)?;
        let tmp = staging.join(format!("{}.tmp", fresh(&self.rng, "m")?));
        write_synced(&tmp, &text)?;
        match self.fault_at(Stage::Manifest) {
            Some(Fault::StorageFull(_)) => {
                let _ = fs::remove_file(&tmp);
                return Err(LibraryError::StorageFull);
            }
            Some(Fault::Interrupted(_)) => return Err(LibraryError::Interrupted),
            None => {}
        }
        let slot = doc_dir.join(format!("{number:06}.json"));
        let linked = fs::hard_link(&tmp, &slot);
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => sync_dir(&doc_dir),
            // Un autre poste a publié ce numéro sans passer par le verrou (racine partagée).
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let versions = self.all_versions(&project)?;
                let head = versions.iter().filter(|v| v.document == document).max_by_key(|v| v.number).cloned();
                let Some(head) = head else { return Err(LibraryError::Busy) };
                return Err(self.conflict(who, &project, &head, draft, version.pieces));
            }
            Err(e) => return Err(io_err(e)),
        }
        let _ = fs::remove_file(staging.join(format!("{}.receipt", draft.request)));
        let index_current = match self.fault_at(Stage::Index) {
            Some(Fault::StorageFull(_)) => false,
            Some(Fault::Interrupted(_)) => return Err(LibraryError::Interrupted),
            None => {
                let slots = self.slots(&project)?;
                let all = self.read_manifests(&project, &slots);
                self.sync_index(&project, &slots, &all, true).is_ok()
            }
        };
        Ok(Published { version, deduplicated: false, index_current })
    }

    fn conflict(&self, who: &ProfileId, project: &ProjectId, head: &Version, draft: Draft, staged: Vec<Piece>) -> LibraryError {
        // Le reçu permet de republier ces pièces sans les relire depuis le fil.
        let receipt = Receipt { author: who.clone(), digests: staged.iter().map(|p| p.sha256.clone()).collect() };
        let staging = self.project_dir(project).join("staging");
        if let Ok(text) = serde_json::to_vec(&receipt) {
            let _ = replace_file(&staging, &staging.join(format!("{}.receipt", draft.request)), &text, &self.rng);
        }
        let mut retry = draft;
        retry.pieces = retry
            .pieces
            .iter()
            .zip(&staged)
            .map(|(p, s)| DraftPiece { name: p.name.clone(), media: p.media.clone(), source: Source::Stored { sha256: s.sha256.clone(), size: s.size } })
            .collect();
        let visible = Self::can_read(who, head).then(|| head.clone());
        LibraryError::Conflict(Box::new(Conflict { head: visible, head_number: head.number, retry, staged }))
    }
}

impl Conflict {
    /// Republier sur la version devenue courante, après comparaison.
    pub fn on_head(&self) -> Option<Draft> {
        let head = self.head.as_ref()?;
        let mut d = self.retry.clone();
        d.parent = Some(head.id.clone());
        Some(d)
    }

    /// Publier en variante : un nouveau document qui garde la trace de sa base.
    pub fn as_variant(&self, title: String) -> Draft {
        let mut d = self.retry.clone();
        if let Some(of) = d.document.take() {
            d.origin = Origin::Variant { of, base: d.parent.take() };
        }
        d.parent = None;
        d.title = title;
        d
    }
}

impl VersionAuthority for Library {
    fn members(&self, who: &ProfileId, project: &ProjectId) -> Result<Members> {
        self.role(who, project)?;
        self.load_members(project)
    }

    fn documents(&self, who: &ProfileId, project: &ProjectId) -> Result<Vec<DocumentSummary>> {
        let entries = self.readable(who, project)?;
        let mut out: Vec<DocumentSummary> = vec![];
        for e in &entries {
            let doc = &e.version.document;
            if out.iter().any(|s| &s.document == doc) {
                continue;
            }
            let mine: Vec<&Entry> = entries.iter().filter(|x| &x.version.document == doc).collect();
            // Seule une version complète représente le document.
            let Some(latest) = mine.iter().filter(|x| x.complete).max_by_key(|x| x.version.number) else { continue };
            out.push(DocumentSummary { document: doc.clone(), latest: latest.version.clone(), readable_versions: mine.len() });
        }
        out.sort_by_key(|s| std::cmp::Reverse(s.latest.created_ms));
        Ok(out)
    }

    fn history(&self, who: &ProfileId, project: &ProjectId, document: &DocumentId) -> Result<Vec<Entry>> {
        let mut out: Vec<Entry> = self.readable(who, project)?.into_iter().filter(|e| &e.version.document == document).collect();
        if out.is_empty() {
            return Err(LibraryError::NotFound);
        }
        out.sort_by_key(|e| e.version.number);
        Ok(out)
    }

    fn search(&self, who: &ProfileId, project: &ProjectId, query: &str) -> Result<Vec<Entry>> {
        // Filtré par droit d'abord : un résultat privé d'un autre n'est jamais comparé.
        let entries = self.readable(who, project)?;
        let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut out: Vec<Entry> = entries
            .into_iter()
            .filter(|e| {
                let v = &e.version;
                let hay = format!(
                    "{} {} v{} {} {}",
                    v.title.to_lowercase(),
                    v.category.to_lowercase(),
                    v.number,
                    v.document,
                    v.pieces.iter().map(|p| p.name.to_lowercase()).collect::<Vec<_>>().join(" ")
                );
                terms.iter().all(|t| hay.contains(t.as_str()))
            })
            .collect();
        out.sort_by(|a, b| (&a.version.document, a.version.number).cmp(&(&b.version.document, b.version.number)));
        Ok(out)
    }

    fn version(&self, who: &ProfileId, project: &ProjectId, id: &VersionId) -> Result<Version> {
        self.find(who, project, id)
    }

    fn read_piece(&self, who: &ProfileId, project: &ProjectId, id: &VersionId, name: &str) -> Result<Vec<u8>> {
        let v = self.find(who, project, id)?;
        let piece = v.pieces.iter().find(|p| p.name == name).ok_or(LibraryError::NotFound)?;
        self.read_object(project, piece)
    }

    fn publish(&self, who: &ProfileId, draft: Draft) -> Result<Published> {
        self.publish_locked(who, draft)
    }

    fn restore(&self, who: &ProfileId, project: &ProjectId, id: &VersionId, expected_head: &VersionId, request: &str) -> Result<Published> {
        let source = self.find(who, project, id)?;
        let damaged: Vec<String> = source.pieces.iter().filter(|p| self.read_object(project, p).is_err()).map(|p| p.name.clone()).collect();
        if !damaged.is_empty() {
            return Err(LibraryError::Damaged(damaged));
        }
        let draft = Draft {
            project: project.clone(),
            document: Some(source.document.clone()),
            parent: Some(expected_head.clone()),
            title: source.title.clone(),
            category: source.category.clone(),
            // Une restauration reste privée jusqu'à une nouvelle décision.
            access: Access::Private,
            origin: Origin::Restore { from: source.id.clone(), number: source.number },
            pieces: source
                .pieces
                .iter()
                .map(|p| DraftPiece { name: p.name.clone(), media: p.media.clone(), source: Source::Stored { sha256: p.sha256.clone(), size: p.size } })
                .collect(),
            request: request.to_owned(),
        };
        self.publish_locked(who, draft)
    }

    fn compare(&self, who: &ProfileId, project: &ProjectId, left: &VersionId, right: &VersionId) -> Result<Vec<PieceDiff>> {
        let l = self.find(who, project, left)?;
        let r = self.find(who, project, right)?;
        Ok(diff_pieces(&l.pieces, &r.pieces))
    }

    fn export(&self, who: &ProfileId, project: &ProjectId, id: &VersionId, into: &Path) -> Result<PathBuf> {
        let v = self.find(who, project, id)?;
        // Toutes les pièces relues et vérifiées avant d'écrire quoi que ce soit.
        let mut contents = vec![];
        let mut damaged = vec![];
        for p in &v.pieces {
            match self.read_object(project, p) {
                Ok(bytes) => contents.push((p, bytes)),
                Err(_) => damaged.push(p.name.clone()),
            }
        }
        if !damaged.is_empty() {
            return Err(LibraryError::Damaged(damaged));
        }
        let meta = fs::symlink_metadata(into).map_err(|_| LibraryError::NotFound)?;
        if !meta.is_dir() {
            return Err(LibraryError::Invalid(tr("export folder", "dossier d’export").into()));
        }
        let dir = into.join(format!("{}-v{}", slug(&v.title), v.number));
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(LibraryError::Exists(dir)),
            Err(e) => return Err(io_err(e)),
        }
        let written: Result<()> = contents.iter().try_for_each(|(p, bytes)| {
            let path = dir.join(&p.name);
            let mut f = OpenOptions::new().write(true).create_new(true).open(&path).map_err(io_err)?;
            f.write_all(bytes).map_err(io_err)?;
            f.sync_all().map_err(io_err)?;
            drop(f);
            // Relu après écriture : l'export garde l'empreinte de la version.
            let back = fs::read(&path).map_err(io_err)?;
            if hex(ring::digest::digest(&SHA256, &back).as_ref()) != p.sha256 {
                return Err(LibraryError::Damaged(vec![p.name.clone()]));
            }
            Ok(())
        });
        if let Err(e) = written {
            // Seuls les fichiers créés par cet export, dans le dossier qu'il vient de créer.
            for (p, _) in &contents {
                let _ = fs::remove_file(dir.join(&p.name));
            }
            let _ = fs::remove_dir(&dir);
            return Err(e);
        }
        sync_dir(&dir);
        Ok(dir)
    }
}

// ---------- fichiers ----------

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn valid_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Contrôle sommaire d'un manifeste lu au numéro `n` du document `doc` : identité, filiation,
/// textes, pièces et tailles dans les bornes d'une publication.
fn sane_manifest(v: &Version, project: &ProjectId, doc: &DocumentId, n: u32) -> bool {
    let text_ok = |s: &str, max: usize| s.chars().count() <= max && !s.chars().any(char::is_control);
    let header = (1..=FORMAT).contains(&v.format)
        && v.project == *project
        && v.document == *doc
        && v.number == n
        // Une première version n'a pas de parent ; les suivantes en ont un, qui n'est pas elles.
        && (n == 1) == v.parent.is_none()
        && v.parent.as_ref() != Some(&v.id)
        && !v.title.trim().is_empty()
        && text_ok(&v.title, MAX_TITLE)
        && text_ok(&v.category, MAX_CATEGORY)
        && valid_id(&v.request).is_ok()
        && (1..=MAX_PIECES).contains(&v.pieces.len());
    if !header {
        return false;
    }
    let mut names = BTreeSet::new();
    let pieces_ok = v.pieces.iter().all(|p| {
        valid_piece_name(&p.name)
            && names.insert(p.name.to_lowercase())
            && valid_sha(&p.sha256)
            && p.size <= MAX_PIECE_BYTES
            && p.media.len() <= MAX_MEDIA
            && !p.media.chars().any(char::is_control)
    });
    pieces_ok && v.pieces.iter().map(|p| p.size).sum::<u64>() <= MAX_VERSION_BYTES
}

/// L'empreinte et la taille d'une pièce à publier, sans rien écrire. Un fichier disparu est
/// reconnu par l'empreinte annoncée (taille inconnue) ; sans elle, c'est une source manquante.
fn digest_source(piece: &DraftPiece) -> Result<(String, Option<u64>)> {
    let missing = || LibraryError::MissingSources(vec![piece.name.clone()]);
    match &piece.source {
        Source::Bytes(b) => Ok((fingerprint(b), Some(b.len() as u64))),
        Source::Stored { sha256, size } => Ok((sha256.clone(), Some(*size))),
        Source::Absent => Err(missing()),
        Source::File { path, sha256 } => {
            let announced = sha256.as_deref().filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
            let Ok(mut file) = open_regular(path) else {
                return announced.filter(|a| valid_sha(a)).map(|a| (a, None)).ok_or_else(missing);
            };
            let mut sha = Sha256::new(&SHA256);
            let mut size = 0u64;
            let mut buf = vec![0u8; CHUNK];
            loop {
                let n = file.read(&mut buf).map_err(|_| missing())?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > MAX_PIECE_BYTES {
                    return Err(LibraryError::TooLarge(piece.name.clone()));
                }
                sha.update(&buf[..n]);
            }
            let digest = hex(sha.finish().as_ref());
            if announced.is_some_and(|a| a != digest) {
                return Err(LibraryError::Mismatch(vec![piece.name.clone()]));
            }
            Ok((digest, Some(size)))
        }
    }
}

/// Un nom de pièce sûr comme nom de fichier sur toutes les plateformes.
pub fn valid_piece_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PIECE_NAME
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// Un nom de dossier d'export lisible et sûr, dérivé du titre.
pub fn slug(title: &str) -> String {
    let s: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let s: String = s.chars().take(60).collect();
    if s.is_empty() { "document".into() } else { s }
}

fn refuse_link(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(LibraryError::Invalid(tr("link", "lien").into())),
        _ => Ok(()),
    }
}

/// Crée `dir` (privé) ou vérifie qu'il est un vrai dossier ; un lien est refusé.
fn private_dir(dir: &Path) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(LibraryError::Invalid(tr("library folder", "dossier de bibliothèque").into())),
        Err(_) => {
            let mut b = fs::DirBuilder::new();
            b.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b.create(dir).map_err(io_err)?;
            match fs::symlink_metadata(dir) {
                Ok(m) if m.is_dir() => Ok(()),
                _ => Err(LibraryError::Invalid(tr("library folder", "dossier de bibliothèque").into())),
            }
        }
    }
}

fn private_open(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options.open(path)
}

/// Ouvre un fichier régulier sans suivre de lien ; l'identité lue avant et après l'ouverture
/// doit être la même (un remplacement entre-temps est refusé).
fn open_regular(path: &Path) -> io::Result<File> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    let file = File::open(path)?;
    let after = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.ino() != after.ino() || before.dev() != after.dev() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "replaced while opening"));
        }
    }
    if !after.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

/// Lit un petit fichier de métadonnées (1 Mio au plus). `None` : absent.
fn read_small(path: &Path) -> Result<Option<String>> {
    read_bounded(path, MAX_META_BYTES)
}

/// Lit un fichier texte d'au plus `limit` octets. Plus long ou non UTF-8 : `Damaged`, jamais
/// tronqué silencieusement. `None` : absent.
fn read_bounded(path: &Path, limit: u64) -> Result<Option<String>> {
    let file = match open_regular(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(e)),
    };
    let damaged = || LibraryError::Damaged(vec![path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()]);
    let mut buf = Vec::new();
    file.take(limit + 1).read_to_end(&mut buf).map_err(io_err)?;
    if buf.len() as u64 > limit {
        return Err(damaged());
    }
    String::from_utf8(buf).map(Some).map_err(|_| damaged())
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = private_open(OpenOptions::new().write(true).create_new(true), path).map_err(io_err)?;
    let res = f.write_all(bytes).and_then(|()| f.sync_all());
    if let Err(e) = res {
        drop(f);
        let _ = fs::remove_file(path);
        return Err(io_err(e));
    }
    Ok(())
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn temp_in(dir: &Path, rng: &SystemRandom) -> Result<PathBuf> {
    Ok(dir.join(format!(".{}.tmp", fresh(rng, "t")?)))
}

/// Écrit `path` seulement s'il n'existe pas (lien sans remplacement).
fn publish_new(dir: &Path, path: &Path, bytes: &[u8], rng: &SystemRandom) -> Result<()> {
    let tmp = temp_in(dir, rng)?;
    write_synced(&tmp, bytes)?;
    let res = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match res {
        Ok(()) => {
            sync_dir(dir);
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(LibraryError::Exists(path.to_owned())),
        Err(e) => Err(io_err(e)),
    }
}

/// Remplace un fichier d'état mutable (droits, index, reçu) par renommage atomique.
fn replace_file(dir: &Path, path: &Path, bytes: &[u8], rng: &SystemRandom) -> Result<()> {
    private_dir(dir)?;
    refuse_link(path)?;
    let tmp = temp_in(dir, rng)?;
    write_synced(&tmp, bytes)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(io_err(e));
    }
    sync_dir(dir);
    Ok(())
}

#[cfg(test)]
mod tests;
