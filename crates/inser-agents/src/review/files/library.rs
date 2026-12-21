//! US46 · La bibliothèque de projet vue du mode Agents : ce qu'une réponse du fil devient
//! une fois enregistrée, la reprise d'une collision, la comparaison et les messages FR/EN.
//!
//! Les E/S et les droits sont dans `inser_core::store::library` ; ici, rien ne touche au
//! disque sans passer par une [`LibrarySession`], qui nomme toujours le profil et le projet.
//! Une session est `Clone + Send` : la vue appelle ses méthodes sur l'exécuteur de fond.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use inser_core::i18n::tr;
use inser_core::store::library::{
    self as core, Access, Conflict, DocumentId, DocumentSummary, Draft, DraftPiece, Entry, Library, LibraryError, Origin, PieceChange,
    PieceDiff, ProfileId, ProjectId, Published, Source, Version, VersionAuthority, VersionId,
};
use inser_core::tr_format;

use crate::harness::ImageRef;
use crate::thread::rows::AssistantRow;

/// Nom de la pièce qui porte le texte d'une réponse.
pub const REPLY_PIECE: &str = "reply.md";
/// Au-delà, la comparaison de texte compte les lignes sans les aligner.
const ALIGN_LIMIT: usize = 4_000_000;

/// Où enregistrer : un nouveau document ou une nouvelle version d'un document existant, sur la
/// version que l'utilisateur avait sous les yeux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    NewDocument,
    NewVersion { document: DocumentId, parent: VersionId },
}

/// Ce que l'utilisateur a choisi dans « Enregistrer dans la bibliothèque ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveChoice {
    pub title: String,
    pub category: String,
    /// Privée par défaut.
    pub access: Access,
    pub target: Target,
}

/// La bibliothèque locale de l'application : `<data_dir>/library`, privée.
pub fn default_root() -> Option<PathBuf> {
    inser_ui::core::paths().data_dir.map(|d| d.join(core::LIBRARY_DIR))
}

/// Un titre par défaut : la première ligne non vide de la réponse, sans marques Markdown.
pub fn default_title(reply: &AssistantRow) -> String {
    let line = reply.text.lines().map(|l| l.trim().trim_start_matches(['#', '>', '-', '*', ' '])).find(|l| !l.trim().is_empty());
    match line {
        Some(l) => {
            let t: String = l.trim().chars().filter(|c| !c.is_control()).take(80).collect();
            if t.chars().count() == 80 { format!("{}…", t.trim_end()) } else { t }
        }
        None => tr("Session result", "Résultat de session").to_owned(),
    }
}

/// « Titre (variante) », borné.
pub fn variant_title(title: &str) -> String {
    let t = tr_format!("{title} (variant)", "{title} (variante)");
    t.chars().take(core::MAX_TITLE).collect()
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        _ => "bin",
    }
}

fn image_name(i: usize, image: &ImageRef) -> String {
    let from_path = image.path.as_deref().and_then(|p| Path::new(p).file_name()).and_then(|n| n.to_str()).map(str::to_owned);
    let base = from_path.or_else(|| image.label.clone()).unwrap_or_default();
    let clean: String = base.trim().chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let clean = clean.trim_start_matches('.').chars().take(100).collect::<String>();
    let ext = extension(&image.mime_type);
    let named = if clean.is_empty() {
        format!("image-{}.{ext}", i + 1)
    } else if Path::new(&clean).extension().is_none() {
        format!("{clean}.{ext}")
    } else {
        clean
    };
    if core::valid_piece_name(&named) { named } else { format!("image-{}.{ext}", i + 1) }
}

/// Les pièces d'une réponse : son texte, puis chaque image montrée par son fichier, avec
/// l'empreinte annoncée par le fil. Une image sans fichier connu est une source absente.
pub fn reply_pieces(reply: &AssistantRow) -> Vec<DraftPiece> {
    let mut pieces = vec![];
    if !reply.text.trim().is_empty() {
        pieces.push(DraftPiece { name: REPLY_PIECE.into(), media: "text/markdown".into(), source: Source::Bytes(reply.text.clone().into_bytes()) });
    }
    for (i, image) in reply.shown.iter().enumerate() {
        let mut name = image_name(i, image);
        let mut n = 2;
        while pieces.iter().any(|p: &DraftPiece| p.name.eq_ignore_ascii_case(&name)) {
            let path = Path::new(&name);
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image").to_owned();
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("bin").to_owned();
            name = format!("{stem}-{n}.{ext}");
            n += 1;
        }
        let source = match image.path.as_deref().filter(|p| !p.trim().is_empty()) {
            Some(p) => Source::File { path: PathBuf::from(p), sha256: Some(image.sha256.to_lowercase()) },
            None => Source::Absent,
        };
        pieces.push(DraftPiece { name, media: image.mime_type.clone(), source });
    }
    pieces
}

/// La demande de publication d'une réponse ; la même intention garde la même identité.
pub fn draft_for_reply(project: &ProjectId, task_id: &str, reply: &AssistantRow, choice: &SaveChoice) -> Draft {
    let (document, parent) = match &choice.target {
        Target::NewDocument => (None, None),
        Target::NewVersion { document, parent } => (Some(document.clone()), Some(parent.clone())),
    };
    let access = match choice.access {
        Access::Private => "private",
        Access::Project => "project",
    };
    let request = core::request_key(&[
        "reply",
        project.as_str(),
        task_id,
        &reply.id,
        &core::fingerprint(reply.text.as_bytes()),
        &core::request_key(&reply.shown.iter().map(|img| img.sha256.as_str()).collect::<Vec<_>>()),
        document.as_ref().map_or("", |d| d.as_str()),
        parent.as_ref().map_or("", |p| p.as_str()),
        choice.title.trim(),
        choice.category.trim(),
        access,
    ]);
    Draft {
        project: project.clone(),
        document,
        parent,
        title: choice.title.trim().to_owned(),
        category: choice.category.trim().to_owned(),
        access: choice.access,
        origin: Origin::Thread { task: task_id.to_owned(), message: reply.id.clone() },
        pieces: reply_pieces(reply),
        request,
    }
}

/// Comment reprendre une collision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Publier sur la version devenue courante, après l'avoir comparée.
    OnHead,
    /// Publier dans un nouveau document qui garde la trace de sa base.
    Variant,
}

/// Lignes ajoutées et retirées d'une pièce texte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDelta {
    pub name: String,
    pub added: usize,
    pub removed: usize,
}

/// Deux versions comparées : pièces par empreinte, texte par lignes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    pub left: Version,
    pub right: Version,
    pub pieces: Vec<PieceDiff>,
    pub text: Vec<TextDelta>,
}

/// Lignes (ajoutées, retirées) de `a` vers `b`.
pub fn line_delta(a: &str, b: &str) -> (usize, usize) {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    if a.len().saturating_mul(b.len()) > ALIGN_LIMIT {
        let mut rest = b.clone();
        let mut removed = 0;
        for x in &a {
            match rest.iter().position(|y| y == x) {
                Some(i) => {
                    rest.swap_remove(i);
                }
                None => removed += 1,
            }
        }
        return (rest.len(), removed);
    }
    let mut prev = vec![0usize; b.len() + 1];
    for x in &a {
        let mut cur = vec![0usize; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y { prev[j] + 1 } else { cur[j].max(prev[j + 1]) };
        }
        prev = cur;
    }
    let common = prev[b.len()];
    (b.len() - common, a.len() - common)
}

fn is_text(media: &str, name: &str) -> bool {
    media.starts_with("text/") || name.ends_with(".md") || name.ends_with(".txt")
}

/// Un profil sur la bibliothèque d'un projet. Chaque appel repasse par l'autorité, qui relit
/// les droits : un accès retiré vaut dès l'appel suivant.
#[derive(Clone)]
pub struct LibrarySession {
    lib: Arc<Library>,
    who: ProfileId,
    project: ProjectId,
}

impl std::fmt::Debug for LibrarySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LibrarySession")
    }
}

impl LibrarySession {
    /// Le profil local sur la bibliothèque du dossier de projet `folder`. Crée la bibliothèque
    /// du projet (ce profil propriétaire) si elle n'existe pas, puis retire les temporaires
    /// d'un enregistrement interrompu.
    pub fn open(lib: Arc<Library>, folder: &str) -> Result<Self, LibraryError> {
        let who = lib.local_profile()?;
        let project = ProjectId::for_folder(folder);
        lib.ensure_project(&who, &project)?;
        lib.recover(&who, &project)?;
        Ok(Self { lib, who, project })
    }

    /// Un profil et un projet donnés (autorité commune, essais à deux postes).
    pub fn with_profile(lib: Arc<Library>, who: ProfileId, project: ProjectId) -> Self {
        Self { lib, who, project }
    }

    pub fn who(&self) -> &ProfileId {
        &self.who
    }

    pub fn project(&self) -> &ProjectId {
        &self.project
    }

    pub fn library(&self) -> &Arc<Library> {
        &self.lib
    }

    pub fn documents(&self) -> Result<Vec<DocumentSummary>, LibraryError> {
        self.lib.documents(&self.who, &self.project)
    }

    pub fn search(&self, query: &str) -> Result<Vec<Entry>, LibraryError> {
        self.lib.search(&self.who, &self.project, query)
    }

    pub fn history(&self, document: &DocumentId) -> Result<Vec<Entry>, LibraryError> {
        self.lib.history(&self.who, &self.project, document)
    }

    pub fn read_text(&self, version: &VersionId, name: &str) -> Result<String, LibraryError> {
        self.lib.read_piece(&self.who, &self.project, version, name).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// Enregistre une réponse du fil. Une collision rend `LibraryError::Conflict`, à reprendre
    /// par [`LibrarySession::resolve`] ; rien n'est écrasé.
    pub fn save_reply(&self, task_id: &str, reply: &AssistantRow, choice: &SaveChoice) -> Result<Published, LibraryError> {
        self.lib.publish(&self.who, draft_for_reply(&self.project, task_id, reply, choice))
    }

    pub fn resolve(&self, conflict: &Conflict, resolution: Resolution) -> Result<Published, LibraryError> {
        let draft = match resolution {
            Resolution::OnHead => {
                let mut d = conflict.on_head().ok_or(LibraryError::NotFound)?;
                let head = conflict.head.as_ref().map(|h| h.id.as_str()).unwrap_or_default();
                d.request = core::request_key(&["on-head", &conflict.retry.request, head]);
                d
            }
            Resolution::Variant => conflict.as_variant(variant_title(&conflict.retry.title)),
        };
        self.lib.publish(&self.who, draft)
    }

    /// Restaure `version` en une nouvelle version du même document, sur `seen_head`, la
    /// dernière version que l'utilisateur avait sous les yeux. Rejouée sur la même base (double
    /// clic, coupure), la même restauration ne s'ajoute pas deux fois ; une base dépassée est
    /// une collision.
    pub fn restore(&self, version: &Version, seen_head: &VersionId) -> Result<Published, LibraryError> {
        let request = core::request_key(&["restore", version.id.as_str(), seen_head.as_str()]);
        self.lib.restore(&self.who, &self.project, &version.id, seen_head, &request)
    }

    /// La dernière version lisible d'un document : la base à montrer avant une restauration.
    pub fn head(&self, document: &DocumentId) -> Result<Version, LibraryError> {
        self.history(document)?.into_iter().map(|e| e.version).max_by_key(|v| v.number).ok_or(LibraryError::NotFound)
    }

    pub fn compare(&self, left: &VersionId, right: &VersionId) -> Result<Comparison, LibraryError> {
        let pieces = self.lib.compare(&self.who, &self.project, left, right)?;
        let l = self.lib.version(&self.who, &self.project, left)?;
        let r = self.lib.version(&self.who, &self.project, right)?;
        let mut text = vec![];
        for d in &pieces {
            let media = d.left.as_ref().or(d.right.as_ref()).map(|p| p.media.as_str()).unwrap_or_default();
            if !is_text(media, &d.name) || d.change == PieceChange::Same {
                continue;
            }
            let a = if d.left.is_some() { self.read_text(left, &d.name)? } else { String::new() };
            let b = if d.right.is_some() { self.read_text(right, &d.name)? } else { String::new() };
            let (added, removed) = line_delta(&a, &b);
            text.push(TextDelta { name: d.name.clone(), added, removed });
        }
        Ok(Comparison { left: l, right: r, pieces, text })
    }

    /// Exporte `version` dans un nouveau dossier sous `into` ; rien n'est écrasé.
    pub fn export(&self, version: &VersionId, into: &Path) -> Result<PathBuf, LibraryError> {
        self.lib.export(&self.who, &self.project, version, into)
    }
}

// ---------- présentation ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Info,
    Warning,
    Danger,
}

/// Une suite proposée à l'utilisateur après un message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    Compare,
    SaveOnHead,
    SaveVariant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub tone: Tone,
    pub offers: Vec<Offer>,
}

pub fn notice_for_published(p: &Published) -> Notice {
    let n = p.version.number;
    let mut text = if p.deduplicated {
        tr_format!("Already saved as version {n}. Nothing was added.", "Déjà enregistrée comme version {n}. Rien n’a été ajouté.")
    } else {
        match p.version.origin {
            Origin::Restore { number, .. } => tr_format!("Version {number} restored as version {n}.", "Version {number} restaurée en version {n}."),
            _ => tr_format!("Saved as version {n}.", "Enregistrée comme version {n}."),
        }
    };
    if !p.index_current {
        text.push(' ');
        text.push_str(tr("Search will catch up on next opening.", "La recherche sera à jour à la prochaine ouverture."));
    }
    Notice { text, tone: if p.index_current { Tone::Success } else { Tone::Warning }, offers: vec![] }
}

pub fn notice_for_error(err: &LibraryError) -> Notice {
    let (tone, offers) = match err {
        LibraryError::Conflict(c) if c.head.is_some() => (Tone::Warning, vec![Offer::Compare, Offer::SaveOnHead, Offer::SaveVariant]),
        LibraryError::Conflict(_) => (Tone::Warning, vec![Offer::SaveVariant]),
        LibraryError::MissingSources(_) | LibraryError::Mismatch(_) | LibraryError::Exists(_) | LibraryError::Busy | LibraryError::RequestReused => (Tone::Warning, vec![]),
        _ => (Tone::Danger, vec![]),
    };
    let text = match err {
        LibraryError::Damaged(paths) if paths.len() == 1 && paths[0] == "members.json" =>
            tr("The project member list is missing or damaged. Restore it to reopen the library.",
               "La liste des membres du projet manque ou est endommagée. Restaure-la pour rouvrir la bibliothèque.").into(),
        _ => err.to_string(),
    };
    Notice { text, tone, offers }
}

pub fn offer_label(offer: Offer) -> &'static str {
    match offer {
        Offer::Compare => tr("Compare", "Comparer"),
        Offer::SaveOnHead => tr("Save on latest", "Enregistrer sur la dernière"),
        Offer::SaveVariant => tr("Save as variant", "Enregistrer en variante"),
    }
}

pub fn access_label(access: Access) -> &'static str {
    match access {
        Access::Private => tr("Private", "Privée"),
        Access::Project => tr("Project members", "Membres du projet"),
    }
}

pub fn origin_label(origin: &Origin) -> String {
    match origin {
        Origin::Thread { .. } => tr("From a session reply", "Depuis une réponse de session").to_owned(),
        Origin::Restore { number, .. } => tr_format!("Restored from version {number}", "Restaurée depuis la version {number}"),
        Origin::Variant { .. } => tr("Variant after a conflict", "Variante après une collision").to_owned(),
        Origin::Import => tr("Imported file", "Fichier importé").to_owned(),
    }
}

pub fn author_label(author: &ProfileId, me: &ProfileId) -> String {
    if author == me {
        tr("You", "Toi").to_owned()
    } else {
        let short: String = author.as_str().chars().take(8).collect();
        tr_format!("Member {short}", "Membre {short}")
    }
}

pub fn date_label(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_millis_opt(ms).single().map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// « v2 · Toi · 2026-12-16 10:00 · Privée » : auteur, date et accès de chaque version.
pub fn version_caption(v: &Version, me: &ProfileId) -> String {
    format!("v{} · {} · {} · {}", v.number, author_label(&v.author, me), date_label(v.created_ms), access_label(v.access))
}

pub fn change_label(change: PieceChange) -> &'static str {
    match change {
        PieceChange::Same => tr("unchanged", "identique"),
        PieceChange::Changed => tr("changed", "modifiée"),
        PieceChange::Added => tr("added", "ajoutée"),
        PieceChange::Removed => tr("removed", "retirée"),
    }
}

/// Le résumé d'une comparaison, une ligne par pièce.
pub fn comparison_lines(c: &Comparison) -> Vec<String> {
    c.pieces
        .iter()
        .map(|d| {
            let mut line = format!("{} · {}", d.name, change_label(d.change));
            if let Some(t) = c.text.iter().find(|t| t.name == d.name) {
                line.push_str(&format!(" · +{} −{}", t.added, t.removed));
            }
            line
        })
        .collect()
}
