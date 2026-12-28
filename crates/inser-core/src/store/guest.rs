//! US48 · Partages invités (FR-048) : une projection figée et expurgée d'une version de la
//! bibliothèque (US46), remise par un lien de simulation, en lecture ou en commentaire, jusqu'à
//! une échéance ou une révocation. Les règles sont celles du contrat `harness::guest`.
//!
//! Le propriétaire prévisualise exactement ce que l'invité verra ([`ShareStore::prepare`]),
//! choisit les pièces, le droit et la durée, puis crée le partage ([`ShareStore::create`]) : les
//! pièces expurgées sont copiées dans ce dossier, si bien qu'une version publiée ensuite ne
//! change rien au lien. L'invité n'est jamais un membre du projet ni un appareil associé : ses
//! opérations ne consultent que le partage, relu à chaque lecture de page, de pièce et à chaque
//! commentaire. Une révocation ou une échéance vaut dès l'opération suivante, y compris pendant
//! le chargement d'une pièce (relu après lecture) ou l'envoi d'un commentaire (relu sous verrou).
//!
//! Disposition (dossiers `0700`, fichiers `0600` sous Unix), à côté de la bibliothèque du profil :
//!
//! ```text
//! shares/<partage>.json                       partage : version, droit, échéance, révocation
//! objects/<aa>/<sha256>                       pièces expurgées, par empreinte
//! comments/<projet>/<version>/<demande>.json  commentaires admis, immuables, par version
//! write.lock                                  exclusion des écritures
//! ```
//!
//! Le secret d'un lien n'est jamais écrit : seule son empreinte l'est, et le lien n'est remis
//! qu'une fois, à la création. Rien n'est envoyé hors du poste : seul `Endpoint::Simulation`
//! est accepté. Voir `docs/partage-version.md`.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::harness::guest::{self as contract, AccessState, Ask, Endpoint, GuestLink, Method, Refusal, Right, State};
use crate::i18n::tr;
use crate::store::library::{
    DocumentId, LibraryError, Piece, ProfileId, ProjectId, Role, Version, VersionAuthority, VersionId, fingerprint, request_key, valid_piece_name,
};

/// Sous-dossier des partages dans le dossier de bibliothèque d'un profil.
pub const GUEST_DIR: &str = "guest";
const FORMAT: u32 = 1;
const MAX_META_BYTES: u64 = 1024 * 1024;
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// L'horloge des échéances, en millisecondes depuis l'époque Unix (fictive dans les tests).
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Les erreurs côté propriétaire. Les opérations invitées renvoient un [`Refusal`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ShareError {
    #[error("{0}")]
    Refused(Refusal),
    #[error("{0}")]
    Library(LibraryError),
    /// Ni l'auteur de la version ni le propriétaire du projet.
    #[error("{}", tr("Only the author of this version or the project owner can share it or follow its links.", "Seuls l’auteur de cette version et le propriétaire du projet peuvent la partager ou suivre ses liens."))]
    Denied,
}

impl ShareError {
    /// Code stable (tests, journaux expurgés).
    pub fn kind(&self) -> &'static str {
        match self {
            ShareError::Refused(r) => r.code(),
            ShareError::Library(e) => e.kind(),
            ShareError::Denied => "denied",
        }
    }
}

impl From<Refusal> for ShareError {
    fn from(r: Refusal) -> Self {
        ShareError::Refused(r)
    }
}

impl From<LibraryError> for ShareError {
    fn from(e: LibraryError) -> Self {
        ShareError::Library(e)
    }
}

/// Ce que le propriétaire accorde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub right: Right,
    /// Durée depuis la création, au plus `SHARE_MAX_MS`.
    pub duration_ms: i64,
    /// Le nom donné à l'invité, montré avec ses commentaires.
    pub label: String,
    pub endpoint: Endpoint,
}

/// Une pièce telle que l'invité la recevra.
#[derive(Clone, PartialEq, Eq)]
pub struct PreviewPiece {
    pub name: String,
    pub media: String,
    pub bytes: Vec<u8>,
    /// Passages remplacés par l'expurgation.
    pub redactions: usize,
    /// Un texte, expurgé ; `false` : une image ou un binaire, partagé tel quel.
    pub redactable: bool,
}

impl PreviewPiece {
    pub fn text(&self) -> Option<String> {
        if self.redactable { String::from_utf8(self.bytes.clone()).ok() } else { None }
    }
}

/// L'aperçu exact de la projection invitée d'une version, avant tout partage.
#[derive(Clone, PartialEq, Eq)]
pub struct Preview {
    pub project: ProjectId,
    pub document: DocumentId,
    pub version: VersionId,
    pub number: u32,
    pub title: String,
    pub pieces: Vec<PreviewPiece>,
    /// Les pièces de la version laissées hors du partage.
    pub left_out: Vec<String>,
}

impl fmt::Debug for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pieces: Vec<(&str, usize)> = self.pieces.iter().map(|p| (p.name.as_str(), p.bytes.len())).collect();
        f.debug_struct("Preview").field("number", &self.number).field("pieces", &pieces).field("left_out", &self.left_out).finish()
    }
}

/// Un partage tel que le propriétaire le suit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareSummary {
    pub id: String,
    pub document: DocumentId,
    pub version: VersionId,
    pub number: u32,
    pub title: String,
    pub right: Right,
    pub label: String,
    pub pieces: Vec<String>,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub revoked_ms: Option<i64>,
    pub state: State,
    pub comments: usize,
}

#[derive(Debug)]
pub struct Created {
    pub share: ShareSummary,
    /// Remis une seule fois ; `None` quand la même demande avait déjà créé ce partage.
    pub link: Option<GuestLink>,
    pub deduplicated: bool,
}

/// Une zone de la version : une pièce et, pour un texte, des lignes (à partir de 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Zone {
    pub piece: String,
    pub lines: Option<(u32, u32)>,
}

/// Un commentaire à déposer. `request` est stable pour une même intention de l'invité.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentDraft {
    pub zone: Zone,
    pub body: String,
    pub request: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommentStatus {
    Admitted,
}

/// Un commentaire admis : sa propre identité, sa version, sa zone, son auteur invité, son statut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub format: u32,
    pub id: String,
    pub share: String,
    pub project: ProjectId,
    pub version: VersionId,
    pub number: u32,
    pub zone: Zone,
    pub author: String,
    pub body: String,
    pub created_ms: i64,
    pub status: CommentStatus,
}

/// Un commentaire tel que l'invité le voit : sans identité de projet ni de version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestComment {
    pub zone: Zone,
    pub author: String,
    pub body: String,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posted {
    pub comment: GuestComment,
    /// La même demande était déjà admise : rien de nouveau n'a été écrit.
    pub deduplicated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestPiece {
    pub name: String,
    pub media: String,
    pub size: u64,
}

/// La page invitée : la version partagée seulement, sans projet, fil, chemin ni identifiant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestPage {
    pub title: String,
    pub number: u32,
    pub right: Right,
    pub label: String,
    pub expires_ms: i64,
    pub pieces: Vec<GuestPiece>,
    /// Les commentaires admis par ce lien.
    pub comments: Vec<GuestComment>,
}

/// Le moment où une action simulée s'intercale (tests) : après le chargement d'une pièce, ou
/// entre la saisie validée d'un commentaire et son enregistrement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Midway {
    Read,
    Comment,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareRecord {
    format: u32,
    id: String,
    owner: ProfileId,
    project: ProjectId,
    document: DocumentId,
    version: VersionId,
    number: u32,
    title: String,
    pieces: Vec<Piece>,
    right: Right,
    label: String,
    created_ms: i64,
    duration_ms: i64,
    expires_ms: i64,
    revoked_ms: Option<i64>,
    revoked_by: Option<ProfileId>,
    token_sha256: String,
    request: String,
    endpoint: Endpoint,
}

impl ShareRecord {
    fn access(&self) -> AccessState {
        AccessState { right: self.right, expires_ms: self.expires_ms, revoked_ms: self.revoked_ms }
    }
}

type Interleaved = Box<dyn FnOnce() + Send>;

/// Les partages d'un profil, sur ce poste.
pub struct ShareStore {
    root: PathBuf,
    rng: SystemRandom,
    clock: Clock,
    midway: Mutex<Option<(Midway, Interleaved)>>,
}

impl fmt::Debug for ShareStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShareStore")
    }
}

/// Rendu explicitement à sa fin (US50, `crate::file_lock`).
struct Lock(#[allow(dead_code)] crate::file_lock::Locked);

impl ShareStore {
    /// Ouvre (ou crée, privé) le dossier `root`, avec l'horloge du système.
    pub fn at(root: &Path) -> Result<Self, ShareError> {
        Self::with_clock(root, Arc::new(now_ms))
    }

    pub fn with_clock(root: &Path, clock: Clock) -> Result<Self, ShareError> {
        private_dir(root)?;
        Ok(ShareStore { root: root.to_owned(), rng: SystemRandom::new(), clock, midway: Mutex::new(None) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    /// Intercale `f`, une fois, au moment `at` de la prochaine opération invitée (tests).
    #[doc(hidden)]
    pub fn interleave(&self, at: Midway, f: Interleaved) {
        *self.midway.lock().unwrap_or_else(|e| e.into_inner()) = Some((at, f));
    }

    fn run_midway(&self, at: Midway) {
        let f = {
            let mut slot = self.midway.lock().unwrap_or_else(|e| e.into_inner());
            match slot.take() {
                Some((stage, f)) if stage == at => Some(f),
                other => {
                    *slot = other;
                    None
                }
            }
        };
        if let Some(f) = f {
            f();
        }
    }

    // ----- propriétaire -----

    /// L'auteur de la version (rédacteur ou propriétaire) ou le propriétaire du projet.
    fn may_share(auth: &dyn VersionAuthority, who: &ProfileId, project: &ProjectId, v: &Version) -> Result<(), ShareError> {
        match auth.members(who, project)?.role_of(who) {
            Some(Role::Owner) => Ok(()),
            Some(Role::Writer) if v.author == *who => Ok(()),
            _ => Err(ShareError::Denied),
        }
    }

    /// Le créateur du partage, ou le propriétaire du projet relu dans la bibliothèque.
    fn may_manage(auth: &dyn VersionAuthority, who: &ProfileId, rec: &ShareRecord) -> bool {
        rec.owner == *who || auth.members(who, &rec.project).ok().and_then(|m| m.role_of(who)) == Some(Role::Owner)
    }

    /// L'aperçu exact de ce que l'invité verra : les pièces choisies de la version, les textes
    /// expurgés des chemins personnels et des valeurs `private` (dossier, session, profil).
    pub fn prepare(
        &self,
        auth: &dyn VersionAuthority,
        who: &ProfileId,
        project: &ProjectId,
        version: &VersionId,
        include: &[String],
        private: &[String],
    ) -> Result<Preview, ShareError> {
        let v = auth.version(who, project, version)?;
        Self::may_share(auth, who, project, &v)?;
        let mut seen = BTreeSet::new();
        if include.is_empty() || !include.iter().all(|n| v.pieces.iter().any(|p| &p.name == n) && seen.insert(n)) {
            return Err(Refusal::Invalid.into());
        }
        let private: Vec<&str> = private.iter().map(String::as_str).collect();
        // Le titre et les textes s'expurgent ensemble : un secret reconnu dans l'un est retiré de tous.
        let mut texts = vec![v.title.clone()];
        let mut pieces = vec![];
        for p in v.pieces.iter().filter(|p| include.contains(&p.name)) {
            let bytes = auth.read_piece(who, project, version, &p.name)?;
            let (bytes, redactable) = match if is_text(p) { String::from_utf8(bytes).map_err(|e| e.into_bytes()) } else { Err(bytes) } {
                Ok(text) => {
                    texts.push(text);
                    (vec![], true)
                }
                Err(bytes) => (bytes, false),
            };
            pieces.push(PreviewPiece { name: p.name.clone(), media: p.media.clone(), bytes, redactions: 0, redactable });
        }
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let mut clean = contract::expurgate(&texts, &private).into_iter();
        let title = clean.next().map(|c| c.text).unwrap_or_default();
        for (piece, clean) in pieces.iter_mut().filter(|p| p.redactable).zip(clean) {
            piece.redactions = clean.secrets + clean.passages;
            piece.bytes = clean.text.into_bytes();
        }
        let left_out = v.pieces.iter().filter(|p| !include.contains(&p.name)).map(|p| p.name.clone()).collect();
        Ok(Preview { project: project.clone(), document: v.document, version: v.id, number: v.number, title, pieces, left_out })
    }

    /// Crée le partage de l'aperçu `preview` : relit les droits, copie les pièces expurgées puis
    /// publie le partage sans remplacement. La même demande rejouée retrouve le même partage.
    pub fn create(&self, auth: &dyn VersionAuthority, who: &ProfileId, preview: &Preview, grant: &Grant, request: &str) -> Result<Created, ShareError> {
        contract::endpoint(grant.endpoint)?;
        contract::valid_duration(grant.duration_ms)?;
        let label = contract::valid_label(&grant.label)?;
        if !valid_id(request) || preview.pieces.is_empty() || preview.title.trim().is_empty() {
            return Err(Refusal::Invalid.into());
        }
        let v = auth.version(who, &preview.project, &preview.version)?;
        Self::may_share(auth, who, &preview.project, &v)?;
        let names_ok = preview.pieces.iter().all(|p| valid_piece_name(&p.name) && v.pieces.iter().any(|q| q.name == p.name));
        if v.document != preview.document || v.number != preview.number || !names_ok {
            return Err(Refusal::Invalid.into());
        }
        let pieces: Vec<Piece> = preview
            .pieces
            .iter()
            .map(|p| Piece { name: p.name.clone(), sha256: fingerprint(&p.bytes), size: p.bytes.len() as u64, media: p.media.clone() })
            .collect();
        let _lock = self.lock()?;
        if let Some(rec) = self.records().into_iter().find(|r| r.owner == *who && r.request == request) {
            let same = rec.version == preview.version
                && rec.right == grant.right
                && rec.label == label
                && rec.duration_ms == grant.duration_ms
                && rec.title == preview.title
                && rec.pieces == pieces;
            if !same {
                return Err(Refusal::RequestReused.into());
            }
            return Ok(Created { share: self.summary(&rec), link: None, deduplicated: true });
        }
        for (p, piece) in preview.pieces.iter().zip(&pieces) {
            self.put_object(&piece.sha256, &p.bytes)?;
        }
        let id = self.fresh("s", 16)?;
        let token = self.fresh("", 32)?;
        let link = GuestLink::new(&id, &token)?;
        let now = self.now();
        let rec = ShareRecord {
            format: FORMAT,
            id: id.clone(),
            owner: who.clone(),
            project: preview.project.clone(),
            document: preview.document.clone(),
            version: preview.version.clone(),
            number: preview.number,
            title: preview.title.clone(),
            pieces,
            right: grant.right,
            label,
            created_ms: now,
            duration_ms: grant.duration_ms,
            expires_ms: now.saturating_add(grant.duration_ms),
            revoked_ms: None,
            revoked_by: None,
            token_sha256: fingerprint(token.as_bytes()),
            request: request.to_owned(),
            endpoint: grant.endpoint,
        };
        let text = serde_json::to_vec_pretty(&rec).map_err(|_| Refusal::Unavailable)?;
        let dir = self.root.join("shares");
        private_dir(&dir)?;
        publish_new(&dir, &dir.join(format!("{id}.json")), &text, &self.rng)?;
        Ok(Created { share: self.summary(&rec), link: Some(link), deduplicated: false })
    }

    /// Les partages du projet (d'une version si `version`) que `who` peut suivre.
    pub fn shares(&self, auth: &dyn VersionAuthority, who: &ProfileId, project: &ProjectId, version: Option<&VersionId>) -> Result<Vec<ShareSummary>, ShareError> {
        auth.members(who, project)?;
        let mut out: Vec<ShareSummary> = self
            .records()
            .iter()
            .filter(|r| &r.project == project && version.is_none_or(|v| &r.version == v) && Self::may_manage(auth, who, r))
            .map(|r| self.summary(r))
            .collect();
        out.sort_by(|a, b| (b.created_ms, &b.id).cmp(&(a.created_ms, &a.id)));
        Ok(out)
    }

    /// Révoque un partage, effectif dès la prochaine opération de l'invité. `Ok(false)` : déjà
    /// révoqué. Les commentaires admis restent.
    pub fn revoke(&self, auth: &dyn VersionAuthority, who: &ProfileId, share: &str) -> Result<bool, ShareError> {
        let rec = self.load(share).ok_or(Refusal::NotFound)?;
        if !Self::may_manage(auth, who, &rec) {
            return Err(ShareError::Denied);
        }
        let _lock = self.lock()?;
        let mut rec = self.load(share).ok_or(Refusal::NotFound)?;
        if rec.revoked_ms.is_some() {
            return Ok(false);
        }
        rec.revoked_ms = Some(self.now());
        rec.revoked_by = Some(who.clone());
        let text = serde_json::to_vec_pretty(&rec).map_err(|_| Refusal::Unavailable)?;
        let dir = self.root.join("shares");
        replace_file(&dir, &dir.join(format!("{}.json", rec.id)), &text, &self.rng)?;
        Ok(true)
    }

    /// Les commentaires admis sur `version` par les partages que `who` peut suivre, révoqués
    /// ou expirés compris.
    pub fn comments(&self, auth: &dyn VersionAuthority, who: &ProfileId, project: &ProjectId, version: &VersionId) -> Result<Vec<Comment>, ShareError> {
        auth.version(who, project, version)?;
        let mine: BTreeSet<String> = self
            .records()
            .into_iter()
            .filter(|r| &r.project == project && &r.version == version && Self::may_manage(auth, who, r))
            .map(|r| r.id)
            .collect();
        Ok(self.comments_in(project, version).into_iter().filter(|c| mine.contains(&c.share)).collect())
    }

    fn summary(&self, rec: &ShareRecord) -> ShareSummary {
        ShareSummary {
            id: rec.id.clone(),
            document: rec.document.clone(),
            version: rec.version.clone(),
            number: rec.number,
            title: rec.title.clone(),
            right: rec.right,
            label: rec.label.clone(),
            pieces: rec.pieces.iter().map(|p| p.name.clone()).collect(),
            created_ms: rec.created_ms,
            expires_ms: rec.expires_ms,
            revoked_ms: rec.revoked_ms,
            state: rec.access().state(self.now()),
            comments: self.comments_of(rec).len(),
        }
    }

    // ----- invité -----

    /// Le partage désigné par le lien, si son secret est le bon. Rien ne distingue un partage
    /// inconnu d'un secret faux.
    fn authenticate(&self, link: &GuestLink) -> Result<ShareRecord, Refusal> {
        let rec = self.load(link.share()).ok_or(Refusal::NotFound)?;
        if fingerprint(link.token().as_bytes()) != rec.token_sha256 {
            return Err(Refusal::NotFound);
        }
        Ok(rec)
    }

    /// Relu à chaque opération : droit, échéance, révocation.
    fn admit(&self, link: &GuestLink, method: Method) -> Result<ShareRecord, Refusal> {
        let rec = self.authenticate(link)?;
        contract::check(&rec.access(), method, self.now())?;
        Ok(rec)
    }

    /// La page invitée : la version partagée et les commentaires admis par ce lien.
    pub fn open(&self, link: &GuestLink) -> Result<GuestPage, Refusal> {
        let rec = self.admit(link, Method::Open)?;
        Ok(GuestPage {
            title: rec.title.clone(),
            number: rec.number,
            right: rec.right,
            label: rec.label.clone(),
            expires_ms: rec.expires_ms,
            pieces: rec.pieces.iter().map(|p| GuestPiece { name: p.name.clone(), media: p.media.clone(), size: p.size }).collect(),
            comments: self.comments_of(&rec).into_iter().map(guest_comment).collect(),
        })
    }

    /// Une pièce, une page ou une miniature de la version partagée. Le partage est relu après
    /// le chargement : une révocation ou une échéance survenue entre-temps ne livre rien.
    pub fn read(&self, link: &GuestLink, name: &str) -> Result<Vec<u8>, Refusal> {
        let rec = self.admit(link, Method::Piece)?;
        let piece = rec.pieces.iter().find(|p| p.name == name).ok_or(Refusal::NotFound)?;
        let bytes = self.read_object(piece)?;
        self.run_midway(Midway::Read);
        let again = self.admit(link, Method::Piece)?;
        if again.version != rec.version || !again.pieces.contains(piece) {
            return Err(Refusal::NotFound);
        }
        Ok(bytes)
    }

    /// Ce que l'invité tente : seule la version partagée est admise, jamais le projet, le fil,
    /// les outils ou une autre version.
    pub fn ask(&self, link: &GuestLink, ask: &Ask) -> Result<(), Refusal> {
        match ask {
            Ask::Piece(name) => {
                let rec = self.admit(link, Method::Piece)?;
                if rec.pieces.iter().any(|p| &p.name == name) { Ok(()) } else { Err(Refusal::NotFound) }
            }
            Ask::Version(id) => {
                let rec = self.admit(link, Method::Open)?;
                if rec.version.as_str() == id { Ok(()) } else { Err(Refusal::Outside) }
            }
            other => match other.method() {
                Some(m) => self.admit(link, m).map(drop),
                None => {
                    self.admit(link, Method::Open)?;
                    Err(Refusal::Outside)
                }
            },
        }
    }

    /// Dépose un commentaire sur une zone de la version partagée. Le partage est relu sous le
    /// verrou que prend aussi la révocation : un commentaire est admis avant elle ou refusé.
    pub fn comment(&self, link: &GuestLink, draft: &CommentDraft) -> Result<Posted, Refusal> {
        let body = contract::valid_comment(&draft.body)?;
        let lines_ok = draft.zone.lines.is_none_or(|(a, b)| a >= 1 && b >= a);
        if !valid_piece_name(&draft.zone.piece) || !valid_id(&draft.request) || !lines_ok {
            return Err(Refusal::Invalid);
        }
        let rec = self.admit(link, Method::Comment)?;
        if !rec.pieces.iter().any(|p| p.name == draft.zone.piece) {
            return Err(Refusal::Outside);
        }
        self.run_midway(Midway::Comment);
        let _lock = self.lock().map_err(|e| match e {
            ShareError::Refused(r) => r,
            _ => Refusal::Unavailable,
        })?;
        // Relu sous verrou : une révocation passée pendant la saisie l'emporte.
        let rec = self.admit(link, Method::Comment)?;
        let id =request_key(&[&rec.id, &draft.request]);
        let dir = self.comments_dir(&rec.project, &rec.version);
        let path = dir.join(format!("{id}.json"));
        if let Some(existing) = read_json::<Comment>(&path) {
            if existing.share == rec.id && existing.zone == draft.zone && existing.body == body {
                return Ok(Posted { comment: guest_comment(existing), deduplicated: true });
            }
            return Err(Refusal::RequestReused);
        }
        let comment = Comment {
            format: FORMAT,
            id,
            share: rec.id.clone(),
            project: rec.project.clone(),
            version: rec.version.clone(),
            number: rec.number,
            zone: draft.zone.clone(),
            author: rec.label.clone(),
            body,
            created_ms: self.now(),
            status: CommentStatus::Admitted,
        };
        let text = serde_json::to_vec_pretty(&comment).map_err(|_| Refusal::Unavailable)?;
        private_dir(&dir)?;
        match publish_new(&dir, &path, &text, &self.rng) {
            Ok(()) => Ok(Posted { comment: guest_comment(comment), deduplicated: false }),
            Err(Refusal::Invalid) => Err(Refusal::RequestReused),
            Err(e) => Err(e),
        }
    }

    // ----- fichiers -----

    fn load(&self, share: &str) -> Option<ShareRecord> {
        if !contract::valid_share_id(share) {
            return None;
        }
        let rec: ShareRecord = read_json(&self.root.join("shares").join(format!("{share}.json")))?;
        let sane = rec.id == share && (1..=FORMAT).contains(&rec.format) && rec.token_sha256.len() == 64 && !rec.pieces.is_empty();
        sane.then_some(rec)
    }

    fn records(&self) -> Vec<ShareRecord> {
        let Ok(items) = fs::read_dir(self.root.join("shares")) else { return vec![] };
        items
            .flatten()
            .filter_map(|i| i.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_owned))
            .filter_map(|id| self.load(&id))
            .collect()
    }

    fn comments_dir(&self, project: &ProjectId, version: &VersionId) -> PathBuf {
        self.root.join("comments").join(project.as_str()).join(version.as_str())
    }

    fn comments_in(&self, project: &ProjectId, version: &VersionId) -> Vec<Comment> {
        let Ok(items) = fs::read_dir(self.comments_dir(project, version)) else { return vec![] };
        let mut out: Vec<Comment> = items
            .flatten()
            .filter_map(|i| {
                let name = i.file_name();
                let stem = name.to_str()?.strip_suffix(".json")?.to_owned();
                let c: Comment = read_json(&i.path())?;
                (c.id == stem && &c.project == project && &c.version == version).then_some(c)
            })
            .collect();
        out.sort_by(|a, b| (a.created_ms, &a.id).cmp(&(b.created_ms, &b.id)));
        out
    }

    fn comments_of(&self, rec: &ShareRecord) -> Vec<Comment> {
        self.comments_in(&rec.project, &rec.version).into_iter().filter(|c| c.share == rec.id).collect()
    }

    fn object_path(&self, sha: &str) -> PathBuf {
        self.root.join("objects").join(&sha[..2]).join(sha)
    }

    fn put_object(&self, sha: &str, bytes: &[u8]) -> Result<(), Refusal> {
        let target = self.object_path(sha);
        let dir = target.parent().map(Path::to_owned).ok_or(Refusal::Unavailable)?;
        private_dir(&dir)?;
        if verify(&target, sha, bytes.len() as u64).is_some() {
            return Ok(());
        }
        let tmp = temp_in(&dir, &self.rng)?;
        write_synced(&tmp, bytes)?;
        let placed = match fs::hard_link(&tmp, &target) {
            Ok(()) => Ok(()),
            // Contenu endommagé sous cette empreinte : il est remplacé.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => fs::rename(&tmp, &target).map_err(|_| Refusal::Unavailable),
            Err(_) => Err(Refusal::Unavailable),
        };
        let _ = fs::remove_file(&tmp);
        placed?;
        sync_dir(&dir);
        Ok(())
    }

    fn read_object(&self, piece: &Piece) -> Result<Vec<u8>, Refusal> {
        if piece.sha256.len() != 64 || !piece.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Refusal::Unavailable);
        }
        verify(&self.object_path(&piece.sha256), &piece.sha256, piece.size).ok_or(Refusal::Unavailable)
    }

    fn lock(&self) -> Result<Lock, ShareError> {
        let path = self.root.join("write.lock");
        refuse_link(&path)?;
        let file = private_open(OpenOptions::new().create(true).truncate(false).read(true).write(true), &path).map_err(|_| Refusal::Unavailable)?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Lock(crate::file_lock::Locked::held(file))),
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => std::thread::sleep(Duration::from_millis(20)),
                Err(fs::TryLockError::WouldBlock) => return Err(Refusal::Busy.into()),
                Err(fs::TryLockError::Error(_)) => return Err(Refusal::Unavailable.into()),
            }
        }
    }

    fn fresh(&self, prefix: &str, bytes: usize) -> Result<String, Refusal> {
        let mut b = vec![0u8; bytes];
        self.rng.fill(&mut b).map_err(|_| Refusal::Unavailable)?;
        Ok(format!("{prefix}{}", data_encoding::HEXLOWER.encode(&b)))
    }
}

fn guest_comment(c: Comment) -> GuestComment {
    GuestComment { zone: c.zone, author: c.author, body: c.body, created_ms: c.created_ms }
}

fn is_text(p: &Piece) -> bool {
    let name = p.name.to_lowercase();
    p.media.starts_with("text/") || p.media == "application/json" || [".md", ".txt", ".json"].iter().any(|e| name.ends_with(e))
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.as_bytes()[0].is_ascii_alphanumeric() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Le contenu de `path` s'il a exactement la taille et l'empreinte attendues.
fn verify(path: &Path, sha: &str, size: u64) -> Option<Vec<u8>> {
    let file = open_regular(path).ok()?;
    let mut buf = Vec::new();
    file.take(size + 1).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 == size && fingerprint(&buf) == sha).then_some(buf)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let file = open_regular(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_META_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_META_BYTES {
        return None;
    }
    serde_json::from_slice(&buf).ok()
}

fn refuse_link(path: &Path) -> Result<(), Refusal> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(Refusal::Unavailable),
        _ => Ok(()),
    }
}

/// Crée `dir` (privé) ou vérifie qu'il est un vrai dossier ; un lien est refusé.
fn private_dir(dir: &Path) -> Result<(), Refusal> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(Refusal::Unavailable),
        Err(_) => {
            let mut b = fs::DirBuilder::new();
            b.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b.create(dir).map_err(|_| Refusal::Unavailable)?;
            match fs::symlink_metadata(dir) {
                Ok(m) if m.is_dir() => Ok(()),
                _ => Err(Refusal::Unavailable),
            }
        }
    }
}

fn private_open(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options.open(path)
}

/// Ouvre un fichier régulier sans suivre de lien ; un remplacement pendant l'ouverture est refusé.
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

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), Refusal> {
    let mut f = private_open(OpenOptions::new().write(true).create_new(true), path).map_err(|_| Refusal::Unavailable)?;
    if f.write_all(bytes).and_then(|()| f.sync_all()).is_err() {
        drop(f);
        let _ = fs::remove_file(path);
        return Err(Refusal::Unavailable);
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

fn temp_in(dir: &Path, rng: &SystemRandom) -> Result<PathBuf, Refusal> {
    let mut b = [0u8; 16];
    rng.fill(&mut b).map_err(|_| Refusal::Unavailable)?;
    Ok(dir.join(format!(".{}.tmp", data_encoding::HEXLOWER.encode(&b))))
}

/// Écrit `path` seulement s'il n'existe pas (lien sans remplacement) ; `Invalid` s'il existe.
fn publish_new(dir: &Path, path: &Path, bytes: &[u8], rng: &SystemRandom) -> Result<(), Refusal> {
    let tmp = temp_in(dir, rng)?;
    write_synced(&tmp, bytes)?;
    let res = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match res {
        Ok(()) => {
            sync_dir(dir);
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(Refusal::Invalid),
        Err(_) => Err(Refusal::Unavailable),
    }
}

/// Remplace un état mutable (la révocation d'un partage) par renommage atomique.
fn replace_file(dir: &Path, path: &Path, bytes: &[u8], rng: &SystemRandom) -> Result<(), Refusal> {
    private_dir(dir)?;
    refuse_link(path)?;
    let tmp = temp_in(dir, rng)?;
    write_synced(&tmp, bytes)?;
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(Refusal::Unavailable);
    }
    sync_dir(dir);
    Ok(())
}

#[cfg(test)]
mod tests;
