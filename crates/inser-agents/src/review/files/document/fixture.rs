//! Recette US47 seulement : une bibliothèque jetable avec un rapport synthétique, dans un
//! dossier neuf. Aucun contenu réel, aucun profil réel. Refuse un dossier qui existe déjà et
//! n'est pas vide : rien n'est écrasé.
//!
//! Le rapport (`rapport-recette.json`) contient un tableau filtrable, une série, une image, deux
//! formulaires (outil et publication) et un bloc de type inconnu. La version 2 est d'un format
//! incompatible ; une troisième version n'est qu'une réponse texte (pas de document).

use std::path::Path;
use std::sync::Arc;

use inser_core::store::library::{Access, Draft, DraftPiece, Library, LibraryError, Origin, ProfileId, Role, Source, Version, VersionAuthority, request_key};

use super::super::library::{LibrarySession, REPLY_PIECE};
use crate::review::tabs::document::{MEDIA, PIECE};

/// La session fictive à laquelle le rapport est rattaché.
pub const TASK: &str = "desk-recette-us47";
/// Le message d'origine du rapport.
pub const MESSAGE: &str = "m-rapport";
/// Le rapport synthétique.
pub const SOURCE: &str = include_str!("rapport-recette.json");
/// Le second lecteur fictif.
pub const READER: &str = "u-lectrice-recette";
/// Un PNG 1×1 transparent.
pub const IMAGE: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06,
    0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D,
    0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];
/// Le dossier de projet fictif.
pub const FOLDER: &str = "/synthetic/inser-us47";

/// Ce que la recette prépare.
pub struct Seeded {
    /// Le propriétaire (profil local de la bibliothèque jetable).
    pub owner: LibrarySession,
    /// Un second lecteur, rôle lecteur.
    pub reader: LibrarySession,
    pub report: Version,
    pub incompatible: Version,
    pub reply_only: Version,
}

fn piece(name: &str, media: &str, bytes: Vec<u8>) -> DraftPiece {
    DraftPiece { name: name.into(), media: media.into(), source: Source::Bytes(bytes) }
}

/// Publie une version de document (recette et tests seulement : la vue n'écrit jamais).
pub fn publish(session: &LibrarySession, message: &str, title: &str, parent: Option<&Version>, pieces: Vec<DraftPiece>) -> Result<Version, LibraryError> {
    publish_for(session, TASK, message, title, parent, pieces)
}

fn publish_for(session: &LibrarySession, task: &str, message: &str, title: &str, parent: Option<&Version>, pieces: Vec<DraftPiece>) -> Result<Version, LibraryError> {
    let digest: Vec<String> = pieces
        .iter()
        .map(|p| match &p.source {
            Source::Bytes(b) => inser_core::store::library::fingerprint(b),
            _ => String::new(),
        })
        .collect();
    let mut parts = vec!["recette-us47", task, message, title];
    parts.extend(digest.iter().map(String::as_str));
    let draft = Draft {
        project: session.project().clone(),
        document: parent.map(|p| p.document.clone()),
        parent: parent.map(|p| p.id.clone()),
        title: title.into(),
        category: "recette".into(),
        access: Access::Project,
        origin: Origin::Thread { task: task.into(), message: message.into() },
        pieces,
        request: request_key(&parts),
    };
    session.library().publish(session.who(), draft).map(|p| p.version)
}

/// Le rapport et son image, tels que la recette les publie.
pub fn report_pieces(source: &str) -> Vec<DraftPiece> {
    vec![piece(PIECE, MEDIA, source.as_bytes().to_vec()), piece("courbe.png", "image/png", IMAGE.to_vec())]
}

/// Prépare la bibliothèque jetable sous `root` (absent ou vide), rattachée à [`TASK`] / [`MESSAGE`].
pub fn seed(root: &Path) -> Result<Seeded, LibraryError> {
    seed_for(root, TASK, MESSAGE)
}

/// La même recette, rattachée au message `message` de la session `task` (une session simulée
/// du binaire isolé, par exemple).
pub fn seed_for(root: &Path, task: &str, message: &str) -> Result<Seeded, LibraryError> {
    if root.exists() && root.read_dir().map_err(|e| LibraryError::Io(e.to_string()))?.next().is_some() {
        return Err(LibraryError::Exists(root.to_path_buf()));
    }
    let lib = Arc::new(Library::open(root)?);
    let owner = LibrarySession::open(lib.clone(), FOLDER)?;
    let reader_id = ProfileId::parse(READER)?;
    lib.grant(owner.who(), owner.project(), &reader_id, Role::Reader)?;
    let reader = LibrarySession::with_profile(lib, reader_id, owner.project().clone());
    let report = publish_for(&owner, task, message, "Rapport de mesures synthétique", None, report_pieces(SOURCE))?;
    let future = r#"{"format": 2, "title": "Rapport futur", "blocks": [{"id": "a", "type": "text", "text": "Texte relisible du format 2."}]}"#;
    let incompatible = publish_for(&owner, task, message, "Rapport de mesures synthétique", Some(&report), vec![piece(PIECE, MEDIA, future.as_bytes().to_vec())])?;
    let reply_only = publish_for(&owner, task, "m-texte", "Réponse simple", None, vec![piece(REPLY_PIECE, "text/markdown", b"# Note\nPas de document.".to_vec())])?;
    Ok(Seeded { owner, reader, report, incompatible, reply_only })
}
