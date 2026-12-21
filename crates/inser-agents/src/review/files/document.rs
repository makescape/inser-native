//! US47 · Le document interactif d'une version de la bibliothèque, vu du mode Agents.
//!
//! Lecture seule : tout passe par une [`LibrarySession`] (droits relus à chaque appel) et rien
//! n'est écrit dans la bibliothèque. Le modèle (blocs, état du lecteur, demandes) est dans
//! [`crate::review::tabs::document`] ; ici : ouvrir une version ([`open_version`]), retrouver
//! les versions nées d'un message ([`links_for_thread`]) et garder l'état privé de chaque lecteur
//! sur chaque version ([`ReaderBook`]), en mémoire.
//!
//! « Enregistrer l'export… » : [`prepare_save`] fige la vue du lecteur (version, filtres,
//! octets), [`confirm_save`] vérifie qu'elle n'a pas changé, [`write_export`] écrit via
//! `inser_core::store::document_export` vers la [`Destination`] choisie par l'utilisateur (jamais
//! par le document) : un nouveau fichier, ou le dossier d'exports privé de son profil annoncé par
//! [`private_destination`]. Rien d'autre n'est écrit, et jamais dans la bibliothèque.
//!
//! Contrat de raccord (bibliothèque → fil) : la fiche qui tient une `LibrarySession` prête la
//! passe à `inser_agents_ui::thread::timeline::document::ThreadDocuments::attach` pour la
//! session affichée ; le fil propose alors « Ouvrir le document » sous chaque message d'origine.
//! Sans session attachée, aucun document n'est proposé.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, AppContext, Entity, Global};
use inser_core::store::document_export::{self as export_io, ExportError};
use inser_core::store::library::{DocumentId, LibraryError, Origin, ProfileId, Version, VersionAuthority, VersionId};

use super::library::{LibrarySession, REPLY_PIECE};
use crate::review::tabs::document::{self as model, Diagnostic, Fallback, Meta, Parsed, ReaderState, Revision, SaveRefusal, SaveRequest};

#[cfg(test)]
mod export_tests;
pub mod fixture;
#[cfg(test)]
mod notes_tests;
#[cfg(test)]
mod tests;

/// Une image d'une version, lue et bornée, prête à être décodée par la vue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBytes {
    pub media: String,
    pub bytes: Arc<Vec<u8>>,
}

/// Une version ouverte : rendue en blocs, ou montrée en repli statique avec son diagnostic.
#[derive(Debug, Clone, PartialEq)]
pub enum Opening {
    Ready { revision: Revision, images: BTreeMap<String, ImageBytes> },
    Fallback(Fallback),
}

impl Opening {
    pub fn version(&self) -> &str {
        match self {
            Opening::Ready { revision, .. } => revision.version(),
            Opening::Fallback(f) => &f.version,
        }
    }
    pub fn revision(&self) -> Option<&Revision> {
        match self {
            Opening::Ready { revision, .. } => Some(revision),
            Opening::Fallback(_) => None,
        }
    }
    /// Le texte relisible de cette version, sans rendu interactif.
    pub fn static_text(&self) -> String {
        match self {
            Opening::Ready { revision, .. } => model::static_text(revision),
            Opening::Fallback(f) => model::fallback_text(f),
        }
    }
}

const RASTER: [&str; 5] = ["image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp"];

/// La pièce qui porte le document, s'il y en a une.
pub fn document_piece(v: &Version) -> Option<&inser_core::store::library::Piece> {
    v.pieces.iter().find(|p| p.name == model::PIECE && p.media == model::MEDIA)
}

pub fn is_document(v: &Version) -> bool {
    document_piece(v).is_some()
}

fn reply_preview(session: &LibrarySession, v: &Version) -> Option<String> {
    let piece = v.pieces.iter().find(|p| p.name == REPLY_PIECE && p.size <= model::MAX_SOURCE_BYTES)?;
    session.read_text(&v.id, &piece.name).ok().filter(|t| !t.trim().is_empty())
}

/// Ouvre `id` pour le profil de la session. Un refus d'accès est une erreur ; tout le reste
/// (pas de document, source trop grande ou abîmée, format inconnu) donne un repli statique.
/// Une source au-delà de [`model::MAX_SOURCE_BYTES`] n'est jamais lue.
pub fn open_version(session: &LibrarySession, id: &VersionId) -> Result<Opening, LibraryError> {
    let lib = session.library();
    let v = lib.version(session.who(), session.project(), id)?;
    let meta = Meta { version: v.id.as_str(), number: v.number, title: &v.title };
    let Some(piece) = document_piece(&v) else {
        return Ok(Opening::Fallback(meta.fallback(Diagnostic::NotADocument, reply_preview(session, &v))));
    };
    if piece.size > model::MAX_SOURCE_BYTES {
        return Ok(Opening::Fallback(meta.fallback(Diagnostic::TooLarge { size: piece.size }, reply_preview(session, &v))));
    }
    let bytes = match lib.read_piece(session.who(), session.project(), id, &piece.name) {
        Ok(b) => b,
        Err(e @ LibraryError::Denied(_)) => return Err(e),
        Err(e) => return Ok(Opening::Fallback(meta.fallback(Diagnostic::Unreadable(e.to_string()), reply_preview(session, &v)))),
    };
    match model::parse(&meta, &bytes) {
        Parsed::Fallback(f) => {
            let preview = f.preview.clone().or_else(|| reply_preview(session, &v));
            Ok(Opening::Fallback(Fallback { preview, ..f }))
        }
        Parsed::Ready(revision) => {
            let mut images = BTreeMap::new();
            for b in revision.blocks() {
                let model::Body::Image { piece: name, .. } = &b.body else { continue };
                let Some(p) = v.pieces.iter().find(|p| &p.name == name) else { continue };
                if p.size > model::MAX_IMAGE_BYTES || !RASTER.contains(&p.media.as_str()) || images.contains_key(name) {
                    continue;
                }
                // Une image abîmée laisse son texte de remplacement ; le document reste lisible.
                if let Ok(bytes) = lib.read_piece(session.who(), session.project(), id, name) {
                    images.insert(name.clone(), ImageBytes { media: p.media.clone(), bytes: Arc::new(bytes) });
                }
            }
            Ok(Opening::Ready { revision, images })
        }
    }
}

/// Une version de document née d'un message du fil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentLink {
    pub document: DocumentId,
    pub version: VersionId,
    pub number: u32,
    pub title: String,
}

/// Les versions de document lisibles et complètes nées des messages de `task`, par message,
/// de la plus ancienne à la plus récente.
pub fn links_for_thread(session: &LibrarySession, task: &str) -> Result<BTreeMap<String, Vec<DocumentLink>>, LibraryError> {
    let mut out: BTreeMap<String, Vec<DocumentLink>> = BTreeMap::new();
    for doc in session.documents()? {
        for entry in session.history(&doc.document)? {
            let v = entry.version;
            let Origin::Thread { task: t, message } = &v.origin else { continue };
            if t != task || !entry.complete || !is_document(&v) {
                continue;
            }
            out.entry(message.clone()).or_default().push(DocumentLink { document: v.document.clone(), version: v.id.clone(), number: v.number, title: v.title.clone() });
        }
    }
    for links in out.values_mut() {
        links.sort_by(|a, b| (a.document.as_str(), a.number).cmp(&(b.document.as_str(), b.number)));
    }
    Ok(out)
}

/// L'état privé de chaque lecteur sur chaque version : un lecteur ne voit jamais celui d'un autre,
/// une version ne reprend pas celui d'une autre. Gardé en mémoire tant que l'application vit.
#[derive(Debug, Default)]
pub struct ReaderBook {
    states: HashMap<(String, String), ReaderState>,
}

impl ReaderBook {
    /// L'état de `reader` sur `version` ; jamais ouvert : l'état neuf.
    pub fn get(&self, reader: &str, version: &str) -> ReaderState {
        self.states.get(&(reader.to_owned(), version.to_owned())).cloned().unwrap_or_default()
    }

    pub fn put(&mut self, reader: &str, version: &str, state: ReaderState) {
        self.states.insert((reader.to_owned(), version.to_owned()), state);
    }

    /// Un profil retiré ou déconnecté : ses états disparaissent.
    pub fn forget_reader(&mut self, reader: &str) {
        self.states.retain(|(r, _), _| r != reader);
    }

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}

// ---------- « Enregistrer l'export… » ----------

/// L'export de ce que `state` montre de `opening` : la vue filtrée, ou le repli et son aperçu.
pub fn view_export(opening: &Opening, state: &ReaderState) -> model::ViewExport {
    match opening {
        Opening::Ready { revision, .. } => model::export_view(revision, state),
        Opening::Fallback(f) => model::export_fallback(f),
    }
}

/// Fige la vue de `reader` à cet instant : rien n'est écrit.
pub fn prepare_save(reader: &str, opening: &Opening, state: &ReaderState) -> SaveRequest {
    let filters = opening.revision().map(|r| state.filter_summary(r)).unwrap_or_default();
    SaveRequest::new(reader, opening.version(), filters, state.view_key(), view_export(opening, state))
}

/// La demande vaut-elle encore pour ce que `reader` voit maintenant ?
pub fn confirm_save(request: &SaveRequest, reader: &str, opening: &Opening, state: &ReaderState) -> Result<(), SaveRefusal> {
    request.check(reader, opening.version(), &state.view_key())
}

/// Où écrire, décidé par l'utilisateur : un nouveau fichier choisi dans le sélecteur standard,
/// ou le chemin annoncé dans le dossier d'exports privé de son profil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Chosen(PathBuf),
    Private { dir: PathBuf, path: PathBuf },
}

impl Destination {
    pub fn path(&self) -> &Path {
        match self {
            Destination::Chosen(p) => p,
            Destination::Private { path, .. } => path,
        }
    }
}

/// Le dossier racine des exports privés : `<données>/exports`.
pub fn default_exports_root() -> Option<PathBuf> {
    inser_ui::core::paths().data_dir.map(|d| d.join(export_io::EXPORTS_DIR))
}

/// Le chemin à annoncer dans le dossier d'exports privé du lecteur de `request`, sous `root`.
/// Lecture seule : rien n'est créé avant confirmation.
pub fn private_destination(root: &Path, request: &SaveRequest) -> Result<Destination, ExportError> {
    let who = ProfileId::parse(&request.reader).map_err(|_| ExportError::InvalidFolder)?;
    let dir = export_io::profile_exports_dir(root, &who);
    let path = export_io::propose_in(&dir, &request.export.file_name)?;
    Ok(Destination::Private { dir, path })
}

/// L'effet, après confirmation : écrit la vue figée, sans écraser ni sortir de la destination.
/// Un dossier privé qui n'est pas celui du lecteur de la demande est refusé.
pub fn write_export(request: &SaveRequest, destination: &Destination) -> Result<PathBuf, ExportError> {
    match destination {
        Destination::Chosen(path) => export_io::save_new(path, request.bytes()),
        Destination::Private { dir, path } => {
            if dir.file_name().and_then(|n| n.to_str()) != Some(request.reader.as_str()) {
                return Err(ExportError::InvalidFolder);
            }
            export_io::save_private(dir, path, request.bytes())
        }
    }
}

struct ReaderBookGlobal(Entity<ReaderBook>);
impl Global for ReaderBookGlobal {}

impl ReaderBook {
    /// Le carnet global de la fenêtre d'application (créé au besoin).
    pub fn global(cx: &mut App) -> Entity<ReaderBook> {
        if cx.try_global::<ReaderBookGlobal>().is_none() {
            let book = cx.new(|_| ReaderBook::default());
            cx.set_global(ReaderBookGlobal(book));
        }
        cx.global::<ReaderBookGlobal>().0.clone()
    }
}
