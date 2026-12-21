//! Extraits de travail (US07, lot 02 « Du code au brouillon de revue ») : une sélection de
//! l'éditeur ou du terminal, copiée au moment du choix et jointe au brouillon d'un fil. La copie
//! est privée et indépendante du fichier vivant : l'envoi part du texte retenu, jamais d'une
//! relecture. Une valeur sensible est masquée avant toute persistance ; au-delà du plafond, la
//! pièce est refusée, jamais coupée.
//!
//! Logique pure. L'état (par brouillon, versionné, persisté) est dans [`super::drafts`].
//!
//! Format gardé (`<clé>#extraits` de la table des brouillons) :
//! `{"format":1,"version":n,"profile":"kernel","task":"<id>","pieces":[{"type":"excerpt",…,"preview":"…"}]}`.
//! Chaque pièce porte son aperçu exportable (`preview`, le bloc exact envoyé) : une version qui
//! ne connaît pas un type de pièce le garde tel quel et peut encore l'envoyer par cet aperçu.

use std::sync::LazyLock;

use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::actions::{AddSelectionToMessage, SelectionSource};
use inser_ui::workspace::{FileKey, LOCAL_MACHINE, RemoteTag};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::attachments::format_size;
use super::notes::{NOTE_FORMAT, NOTE_TYPE, ReviewNote, SelectionRefusal, note_block};
use super::queue::sha256;
use super::references::{REFERENCE_TYPE, REFERENCE_V, Reference, ReferenceRefusal, reference_block};

/// Version du format gardé.
pub const EXCERPT_FORMAT: u32 = 1;
/// Plafond local proposé : 32 Kio de texte par extrait, après masquage.
pub const EXCERPT_MAX_BYTES: usize = 32 * 1024;
/// Ce qui remplace une valeur sensible.
pub const MASK: &str = "***";
/// Type d'une pièce d'extrait dans le format gardé.
const EXCERPT_TYPE: &str = "excerpt";

/// Provenance d'un extrait. Une note de revue est un autre type de pièce ([`Piece::Note`]) ;
/// d'autres provenances (citation) arriveront de même.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Origin {
    #[serde(rename_all = "camelCase")]
    File {
        machine: String,
        /// Racine du dossier ouvert, sur `machine` ; `None` : fichier local hors dossier.
        #[serde(default)]
        root: Option<String>,
        /// Chemin relatif à `root` (séparateur `/`), ou nom du fichier sans racine.
        path: String,
        /// Modifications non enregistrées au moment de la sélection.
        unsaved: bool,
    },
    #[serde(rename_all = "camelCase")]
    Terminal {
        machine: String,
        #[serde(default)]
        root: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        command: Option<String>,
    },
}

impl Origin {
    pub fn machine(&self) -> &str {
        match self {
            Self::File { machine, .. } | Self::Terminal { machine, .. } => machine,
        }
    }

    pub fn root(&self) -> Option<&str> {
        match self {
            Self::File { root, .. } | Self::Terminal { root, .. } => root.as_deref(),
        }
    }

    pub fn is_remote(&self) -> bool {
        self.machine() != LOCAL_MACHINE
    }

    /// Le nom montré : chemin relatif, ou « Terminal » (avec sa commande si elle est connue).
    pub fn label(&self) -> String {
        match self {
            Self::File { path, .. } => path.clone(),
            Self::Terminal { command: Some(c), .. } => format!("{} · {c}", tr("Terminal", "Terminal")),
            Self::Terminal { title: Some(t), .. } if !t.trim().is_empty() => format!("{} · {t}", tr("Terminal", "Terminal")),
            Self::Terminal { .. } => tr("Terminal", "Terminal").to_string(),
        }
    }
}

/// Une sélection reçue, pas encore jointe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub origin: Origin,
    pub first_line: u32,
    pub last_line: u32,
    pub columns: Option<(u32, u32)>,
    pub text: String,
}

/// Le texte tel qu'il serait retenu : nettoyé, masqué, pesé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub text: String,
    /// Valeurs masquées.
    pub masked: usize,
    /// Octets UTF-8 après masquage.
    pub bytes: usize,
    /// Le plus petit plafond connu (moteur, produit).
    pub limit: usize,
}

impl Prepared {
    pub fn over(&self) -> bool {
        self.bytes > self.limit
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// Le refus qui s'applique, s'il y en a un.
    pub fn refusal(&self) -> Option<ExcerptRefusal> {
        if self.is_empty() {
            Some(ExcerptRefusal::Empty)
        } else if self.over() {
            Some(ExcerptRefusal::TooLarge { bytes: self.bytes, limit: self.limit })
        } else {
            None
        }
    }
}

/// Une pièce jointe au brouillon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Excerpt {
    /// Identifiant unique dans le brouillon : deux pièces de même nom restent distinctes.
    pub id: String,
    pub origin: Origin,
    /// Plage incluse, lignes à partir de 1.
    pub first_line: u32,
    pub last_line: u32,
    #[serde(default)]
    pub columns: Option<(u32, u32)>,
    /// Le texte retenu, masqué : exactement ce qui part.
    pub text: String,
    #[serde(default)]
    pub masked: usize,
    /// SHA-256 de `text`.
    pub digest: String,
    /// SHA-256 du texte masqué de la source au moment de la capture (ou de la dernière
    /// actualisation) : sert à montrer un décalage sans garder la source.
    pub captured_digest: String,
    /// Retouché à la main après la capture.
    #[serde(default)]
    pub edited: bool,
}

impl Excerpt {
    pub fn new(id: impl Into<String>, capture: Capture, prepared: &Prepared) -> Self {
        let digest = digest(&prepared.text);
        Self {
            id: id.into(),
            origin: capture.origin,
            first_line: capture.first_line,
            last_line: capture.last_line,
            columns: capture.columns,
            text: prepared.text.clone(),
            masked: prepared.masked,
            captured_digest: digest.clone(),
            digest,
            edited: false,
        }
    }

    pub fn bytes(&self) -> usize {
        self.text.len()
    }

    /// Les lignes, lisibles : « lignes 8 à 12 », « ligne 3 ».
    pub fn lines_label(&self) -> String {
        let (a, b) = (self.first_line, self.last_line);
        if a == b { tr_format!("line {a}", "ligne {a}") } else { tr_format!("lines {a}–{b}", "lignes {a} à {b}") }
    }
}

/// Une pièce du brouillon : un extrait, une référence consultable (US08), une note de revue
/// (US10), ou une pièce qu'une autre version a écrite.
// Quelques pièces par brouillon au plus : la taille de la variante n'a pas d'effet mesurable, et
// garder `Reference` et `Note` sans boîte laisse les correspondances de motifs lisibles.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Excerpt(Excerpt),
    /// Un passage d'un autre fil ou une PR ([`super::references`]) : ne part qu'après relecture.
    Reference(Reference),
    /// Une note ancrée sur une plage du diff de session ([`super::notes`]).
    Note(ReviewNote),
    /// Type inconnu ici (ou provenance inconnue) : gardée telle quelle, son aperçu montré, jamais envoyée.
    Other { kind: String, id: Option<String>, preview: Option<String>, raw: Value },
}

impl Piece {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Excerpt(e) => Some(&e.id),
            Self::Reference(r) => Some(&r.id),
            Self::Note(n) => Some(&n.id),
            Self::Other { id, .. } => id.as_deref(),
        }
    }

    fn to_value(&self) -> Value {
        let typed = |mut v: Value, kind: &str, preview: String| {
            if let Some(o) = v.as_object_mut() {
                o.insert("type".into(), Value::String(kind.into()));
                o.insert("preview".into(), Value::String(preview));
            }
            v
        };
        match self {
            Self::Excerpt(e) => typed(serde_json::to_value(e).unwrap_or(Value::Null), EXCERPT_TYPE, prompt_block(e)),
            Self::Reference(r) => typed(serde_json::to_value(r).unwrap_or(Value::Null), REFERENCE_TYPE, reference_block(r)),
            Self::Note(n) => typed(serde_json::to_value(n).unwrap_or(Value::Null), NOTE_TYPE, note_block(n)),
            Self::Other { raw, .. } => raw.clone(),
        }
    }

    fn parse(raw: &Value) -> Option<Self> {
        let kind = raw.get("type")?.as_str()?.to_string();
        if kind == EXCERPT_TYPE {
            let e: Excerpt = serde_json::from_value(raw.clone()).ok()?;
            if e.id.is_empty() || e.first_line == 0 || e.last_line < e.first_line || e.bytes() > EXCERPT_MAX_BYTES
                || digest(&e.text) != e.digest || prepare(&e.text, None).text != e.text {
                return None;
            }
            return Some(Self::Excerpt(e));
        }
        // Une référence de ce format est revalidée ; d'un format plus récent, elle reste une
        // pièce inconnue (gardée, jamais envoyée sans son lecteur).
        if kind == REFERENCE_TYPE && raw.get("v").and_then(Value::as_u64).is_none_or(|v| v <= u64::from(REFERENCE_V)) {
            let r: Reference = serde_json::from_value(raw.clone()).ok()?;
            return r.valid().then_some(Self::Reference(r));
        }
        // Une fiche de note plus récente reste une pièce inconnue ; une fiche de cette version
        // abîmée rend l'ensemble illisible, comme un extrait.
        if kind == NOTE_TYPE && raw.get("noteFormat").and_then(Value::as_u64).is_some_and(|f| f <= u64::from(NOTE_FORMAT)) {
            let n: ReviewNote = serde_json::from_value(raw.clone()).ok()?;
            return n.valid().then_some(Self::Note(n));
        }
        Some(Self::Other {
            kind,
            id: raw.get("id").and_then(Value::as_str).map(str::to_string),
            preview: raw.get("preview").and_then(Value::as_str).map(str::to_string),
            raw: raw.clone(),
        })
    }
}

/// Les pièces d'un brouillon, avec leur portée (profil, tâche) et leur version.
#[derive(Debug, Clone, PartialEq)]
pub struct ExcerptSet {
    pub format: u32,
    /// Augmente à chaque ajout, retrait ou retouche : un aperçu ancien est refusé.
    pub version: u64,
    pub profile: String,
    pub task: String,
    pub pieces: Vec<Piece>,
}

impl ExcerptSet {
    pub fn new(profile: impl Into<String>, task: impl Into<String>) -> Self {
        Self { format: EXCERPT_FORMAT, version: 0, profile: profile.into(), task: task.into(), pieces: Vec::new() }
    }

    pub fn excerpts(&self) -> impl Iterator<Item = &Excerpt> {
        self.pieces.iter().filter_map(|p| match p {
            Piece::Excerpt(e) => Some(e),
            Piece::Reference(_) | Piece::Note(_) | Piece::Other { .. } => None,
        })
    }

    pub fn references(&self) -> impl Iterator<Item = &Reference> {
        self.pieces.iter().filter_map(|p| match p {
            Piece::Reference(r) => Some(r),
            Piece::Excerpt(_) | Piece::Note(_) | Piece::Other { .. } => None,
        })
    }

    /// Les notes de revue (US10), dans l'ordre du brouillon.
    pub fn notes(&self) -> impl Iterator<Item = &ReviewNote> {
        self.pieces.iter().filter_map(|p| match p {
            Piece::Note(n) => Some(n),
            Piece::Excerpt(_) | Piece::Reference(_) | Piece::Other { .. } => None,
        })
    }

    /// Écrit par cette version ou une plus ancienne : modifiable.
    pub fn writable(&self) -> bool {
        self.format <= EXCERPT_FORMAT
    }

    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "format": self.format,
            "version": self.version,
            "profile": self.profile,
            "task": self.task,
            "pieces": self.pieces.iter().map(Piece::to_value).collect::<Vec<_>>(),
        })
    }

    /// Relu, revalidé ; `None` : illisible.
    pub fn parse(raw: &Value) -> Option<Self> {
        let pieces = raw.get("pieces")?.as_array()?.iter().map(Piece::parse).collect::<Option<Vec<_>>>()?;
        let mut ids = std::collections::HashSet::new();
        if pieces.iter().filter_map(Piece::id).any(|id| id.is_empty() || !ids.insert(id)) {
            return None;
        }
        let version = raw.get("version")?.as_u64()?;
        version.checked_add(pieces.len() as u64 + 1)?;
        Some(Self {
            format: u32::try_from(raw.get("format")?.as_u64()?).ok()?,
            version,
            profile: raw.get("profile")?.as_str()?.to_string(),
            task: raw.get("task")?.as_str()?.to_string(),
            pieces,
        })
    }
}

/// Où va une pièce : le profil du harness (`kernel`, `bash`) et la tâche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftScope {
    pub profile: String,
    pub task: String,
}

/// Ce que l'écriture a donné.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// Gardé : la pièce survivra à une relance.
    Kept,
    /// Refusé par le stockage : la pièce reste en mémoire, la reprise n'est pas promise.
    MemoryOnly(String),
}

/// Pourquoi une pièce n'est pas jointe, retirée ou envoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExcerptRefusal {
    Empty,
    TooLarge { bytes: usize, limit: usize },
    OtherProfile { expected: String, found: String },
    OtherTask { expected: String, found: String },
    UnprovenRoot { machine: String },
    StaleVersion { seen: u64, current: u64 },
    NewerFormat { format: u32 },
    Unreadable { error: String },
    Missing,
    UnknownPiece,
    /// Une référence consultable refusée (US08).
    Reference(ReferenceRefusal),
    /// La sélection ne donne pas une note (deux côtés, trou, aucune ligne).
    Selection(SelectionRefusal),
    /// Le diff de session n'a pas ses deux bornes établies.
    NoSessionBounds,
    /// Fichier binaire : pas de ligne à annoter.
    NotText,
    /// Des notes ne correspondent plus au diff de session.
    NoteDetached { count: usize },
    /// Le diff de session ne peut pas être relu pour vérifier les notes.
    DiffUnavailable,
    /// La même note est déjà dans le brouillon.
    AlreadyAdded,
    /// Les lignes d'une note se retrouvent à plusieurs endroits du nouveau diff.
    Ambiguous,
}

impl ExcerptRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::Empty => tr("Nothing is selected.", "Aucune sélection.").into(),
            Self::TooLarge { bytes, limit } => tr_format!(
                "This excerpt is {} after masking. The limit is {} per excerpt. Select fewer lines.",
                "Cet extrait pèse {} après masquage. La limite est de {} par extrait. Sélectionne moins de lignes.",
                format_size(*bytes as u64),
                format_size(*limit as u64)
            ),
            Self::OtherProfile { expected, found } => tr_format!(
                "These excerpts were prepared for the {expected} profile, not {found}. Nothing was added or sent.",
                "Ces extraits ont été préparés pour le profil {expected}, pas {found}. Rien n’a été ajouté ni envoyé."
            ),
            Self::OtherTask { .. } => {
                tr("This excerpt belongs to another thread.", "Cet extrait appartient à un autre fil.").into()
            }
            Self::UnprovenRoot { machine } => tr_format!(
                "The folder on {machine} is not open and connected. Open it before adding this selection.",
                "Le dossier de {machine} n’est ni ouvert ni connecté. Ouvre-le avant d’ajouter cette sélection."
            ),
            Self::StaleVersion { .. } => tr(
                "The draft changed since this preview. Review it again before adding.",
                "Le brouillon a changé depuis cet aperçu. Relis-le avant d’ajouter.",
            )
            .into(),
            Self::NewerFormat { .. } => tr(
                "These excerpts were saved by a newer version of Inser and can’t be changed here.",
                "Ces extraits ont été gardés par une version plus récente d’Inser et ne peuvent pas être modifiés ici.",
            )
            .into(),
            Self::Unreadable { error } => tr_format!(
                "Saved excerpts can’t be read right now ({error}). Nothing was changed.",
                "Les extraits gardés ne peuvent pas être relus pour l’instant ({error}). Rien n’a été modifié."
            ),
            Self::Missing => tr("This excerpt or its lines no longer exist.", "Cet extrait ou ses lignes n’existent plus.").into(),
            Self::UnknownPiece => tr(
                "A piece saved by a newer version can’t be sent. Remove it to send.",
                "Une pièce gardée par une version plus récente ne peut pas partir. Retire-la pour envoyer.",
            )
            .into(),
            Self::Reference(refusal) => refusal.message(),
            Self::Selection(refusal) => refusal.message(),
            Self::NoSessionBounds => tr(
                "Notes need a session diff with a known base and point. The comment can still be added as text.",
                "Une note demande un diff de session dont la base et le point sont connus. Le commentaire peut être ajouté en texte.",
            )
            .into(),
            Self::NotText => tr("A binary file has no lines to annotate.", "Un fichier binaire n’a pas de lignes à annoter.").into(),
            Self::NoteDetached { count: 1 } => tr(
                "A note no longer matches the session diff. Reattach or remove it before sending.",
                "Une note ne correspond plus au diff de la session. Rattache-la ou retire-la avant d’envoyer.",
            )
            .into(),
            Self::NoteDetached { count } => tr_format!(
                "{count} notes no longer match the session diff. Reattach or remove them before sending.",
                "{count} notes ne correspondent plus au diff de la session. Rattache-les ou retire-les avant d’envoyer."
            ),
            Self::DiffUnavailable => tr(
                "The session diff can’t be read to check the notes. Open the session’s changes, then send again.",
                "Le diff de la session ne peut pas être relu pour vérifier les notes. Ouvre les modifications de la session, puis renvoie.",
            )
            .into(),
            Self::AlreadyAdded => tr("This comment is already in your draft.", "Ce commentaire est déjà dans le brouillon.").into(),
            Self::Ambiguous => tr(
                "These lines appear more than once in the new diff. Remove the note and annotate the right lines again.",
                "Ces lignes apparaissent plusieurs fois dans le nouveau diff. Retire la note et annote de nouveau les bonnes lignes.",
            )
            .into(),
        }
    }
}

// --- Capture -------------------------------------------------------------------------------

/// La racine d'une sélection, si elle est démontrée. Une racine distante doit être un dossier
/// monté de la même machine, avec son hôte ; une racine locale est facultative.
fn proven_root(machine: &str, root: Option<&FileKey>, remote: Option<&RemoteTag>) -> Result<Option<String>, ExcerptRefusal> {
    let root = root.filter(|r| r.machine == machine);
    if machine == LOCAL_MACHINE {
        return Ok(root.map(|r| r.path.clone()));
    }
    match (root, remote) {
        (Some(r), Some(_)) => Ok(Some(r.path.clone())),
        _ => Err(ExcerptRefusal::UnprovenRoot { machine: machine.to_string() }),
    }
}

/// `path` relatif à `root` (séparateur `/`) ; `None` : hors de la racine.
pub fn relative_path(path: &str, root: &str) -> Option<String> {
    let root = root.trim_end_matches(['/', '\\']);
    let rest = path.strip_prefix(root)?;
    let rest = rest.strip_prefix(['/', '\\'])?;
    let relative = rest.replace('\\', "/");
    valid_relative_path(&relative).then_some(relative)
}

pub fn valid_relative_path(path: &str) -> bool {
    !path.contains(['\\', ':']) && !path.chars().any(char::is_control)
        && path.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
}

/// La sélection reçue, vérifiée : plage, racine démontrée, chemin relatif.
pub fn capture_of(action: &AddSelectionToMessage) -> Result<Capture, ExcerptRefusal> {
    if action.text.is_empty() || action.first_line == 0 || action.last_line < action.first_line {
        return Err(ExcerptRefusal::Empty);
    }
    let origin = match &action.source {
        SelectionSource::File { file, root, remote, unsaved } => {
            let root = proven_root(&file.machine, root.as_ref(), remote.as_ref())?;
            let relative = root.as_deref().and_then(|r| relative_path(&file.path, r));
            if relative.is_none() && file.machine != LOCAL_MACHINE {
                return Err(ExcerptRefusal::UnprovenRoot { machine: file.machine.clone() });
            }
            let path = relative.clone().unwrap_or_else(|| file.name().to_string());
            Origin::File { machine: file.machine.clone(), root: relative.and(root), path, unsaved: *unsaved }
        }
        SelectionSource::Terminal { machine, root, remote, cwd, title, command } => Origin::Terminal {
            machine: machine.clone(),
            root: proven_root(machine, root.as_ref(), remote.as_ref())?,
            cwd: cwd.clone(),
            title: title.as_ref().map(|s| mask(&strip_controls(s)).0),
            command: command.as_ref().map(|s| mask(&strip_controls(s)).0),
        },
    };
    Ok(Capture {
        origin,
        first_line: action.first_line,
        last_line: action.last_line,
        columns: action.columns,
        text: action.text.clone(),
    })
}

// --- Préparation : nettoyage, masquage, poids -------------------------------------------------

/// Le plus petit plafond connu : celui du moteur s'il en annonce un, sinon le plafond local.
pub fn limit(engine: Option<usize>) -> usize {
    engine.map_or(EXCERPT_MAX_BYTES, |e| e.min(EXCERPT_MAX_BYTES))
}

/// Retire les séquences de contrôle (ANSI, OSC) et les caractères de commande, sauf tabulation et
/// fin de ligne ; `\r\n` devient `\n`.
pub fn strip_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI : paramètres puis un octet final dans @..~.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC, DCS, APC, PM, SOS : jusqu'à BEL ou ST (ESC \).
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

static PEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)(-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----)(.*?)(-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)").unwrap()
});
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_\-]{20,}",
        r"|xox[abpr]-[A-Za-z0-9\-]{10,}|sk-[A-Za-z0-9_\-]{16,}|(?:AKIA|ASIA)[A-Z0-9]{16}",
        r"|AIza[A-Za-z0-9_\-]{30,}|npm_[A-Za-z0-9]{30,}|hf_[A-Za-z0-9]{30,}",
        r"|eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,})"
    ))
    .unwrap()
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer|basic)([ \t]+)([A-Za-z0-9._~+/\-]{8,}=*)").unwrap());
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?i)([A-Za-z0-9_.\-]*(?:token|secret|passwd|password|pwd|api[_\-]?key|authorization|credentials?"#,
        r#"|private[_\-]?key|access[_\-]?key|session[_\-]?key)[A-Za-z0-9_.\-]*["']?[ \t]*[:=][ \t]*)"#,
        r#"("(?:\\.|[^"\r\n\\])*(?:"|$)|'(?:\\.|[^'\r\n\\])*(?:'|$)|[^\s"',;]+)"#
    ))
    .unwrap()
});

/// Masque les valeurs qui se lisent comme des secrets : clés privées PEM, jetons de forme connue,
/// en-têtes `Bearer`/`Basic`, et valeurs affectées à un nom de secret (`TOKEN=…`, `password: …`).
/// Rend le texte et le nombre de valeurs masquées.
pub fn mask(text: &str) -> (String, usize) {
    let mut count = 0;
    let text = PEM.replace_all(text, |c: &Captures| {
        count += 1;
        format!("{}\n{MASK}\n{}", &c[1], &c[3])
    });
    let text = TOKEN.replace_all(&text, |_: &Captures| {
        count += 1;
        MASK.to_string()
    });
    let text = BEARER.replace_all(&text, |c: &Captures| {
        count += 1;
        format!("{}{}{MASK}", &c[1], &c[2])
    });
    let text = ASSIGN.replace_all(&text, |c: &Captures| {
        let raw = &c[2];
        let quote = raw.chars().next().filter(|ch| matches!(ch, '\'' | '"'));
        let value = quote.map_or(raw, |ch| raw.trim_matches(ch));
        let plain = value == MASK
            || ["true", "false", "null", "none", "undefined", "required", "optional", "bearer", "basic"]
                .contains(&value.to_ascii_lowercase().as_str());
        if plain {
            c[0].to_string()
        } else {
            count += 1;
            match quote {
                Some(q) => format!("{}{q}{MASK}{q}", &c[1]),
                None => format!("{}{MASK}", &c[1]),
            }
        }
    });
    (text.into_owned(), count)
}

/// Le texte tel qu'il serait retenu pour `engine_limit` (plafond du moteur, s'il est connu).
pub fn prepare(text: &str, engine_limit: Option<usize>) -> Prepared {
    let (text, masked) = mask(&strip_controls(text));
    Prepared { bytes: text.len(), text, masked, limit: limit(engine_limit) }
}

pub fn digest(text: &str) -> String {
    sha256(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

// --- Envoi -------------------------------------------------------------------------------------

/// Le bloc envoyé pour un extrait : un en-tête de provenance (en anglais, stable quelle que soit
/// la langue de l'interface), puis le texte retenu dans une clôture plus longue que toute suite
/// d'accents graves qu'il contient.
pub fn prompt_block(e: &Excerpt) -> String {
    let lines = if e.first_line == e.last_line {
        format!("line {}", e.first_line)
    } else {
        format!("lines {}-{}", e.first_line, e.last_line)
    };
    let on = if e.origin.is_remote() { format!(" on {}", e.origin.machine()) } else { String::new() };
    let header = match &e.origin {
        Origin::File { path, unsaved, .. } => {
            let unsaved = if *unsaved { " (unsaved changes)" } else { "" };
            format!("Excerpt from {path}{on}, {lines}{unsaved}")
        }
        Origin::Terminal { command, .. } => {
            let of = command.as_ref().map(|c| format!(" of `{c}`")).unwrap_or_default();
            format!("Terminal output{of}{on}, {lines}")
        }
    };
    let edited = if e.edited { " [edited]" } else { "" };
    let longest = e.text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{header}{edited}:\n{fence}\n{}\n{fence}", e.text)
}

/// Le message envoyé : le texte tapé tel quel, puis chaque pièce dans l'ordre du brouillon. Une
/// pièce inconnue garde son aperçu local. Seul son lecteur peut valider son export. Une
/// référence n'est jamais envoyée sans relecture de sa source : voir [`compose_checked`]. Une
/// note détachée de son diff ne part pas.
pub fn compose_message(text: &str, pieces: &[Piece]) -> Result<String, ExcerptRefusal> {
    compose_checked(text, pieces, |_| Err(ReferenceRefusal::Unchecked))
}

/// Comme [`compose_message`], chaque référence d'abord vérifiée par `verify` (accès, version,
/// accord) ; au premier refus, rien ne part.
pub fn compose_checked(
    text: &str,
    pieces: &[Piece],
    mut verify: impl FnMut(&Reference) -> Result<(), ReferenceRefusal>,
) -> Result<String, ExcerptRefusal> {
    if pieces.is_empty() {
        return Ok(text.to_string());
    }
    let mut blocks = Vec::with_capacity(pieces.len() + 1);
    if !text.trim().is_empty() {
        blocks.push(text.to_string());
    }
    for piece in pieces {
        match piece {
            Piece::Excerpt(e) => blocks.push(prompt_block(e)),
            Piece::Reference(r) => {
                verify(r).map_err(ExcerptRefusal::Reference)?;
                blocks.push(reference_block(r));
            }
            Piece::Note(n) if n.detached => return Err(ExcerptRefusal::NoteDetached { count: 1 }),
            Piece::Note(n) => blocks.push(note_block(n)),
            Piece::Other { .. } => return Err(ExcerptRefusal::UnknownPiece),
        }
    }
    Ok(blocks.join("\n\n"))
}

// --- Décalage et actualisation -------------------------------------------------------------

/// La source a-t-elle bougé depuis la capture ?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drift {
    Same,
    Changed,
    /// Les lignes n'existent plus.
    Missing,
}

/// Les lignes `first..=last` de `source` (colonnes comprises), en caractères ; `None` : hors du texte.
pub fn source_range(source: &str, first: u32, last: u32, columns: Option<(u32, u32)>) -> Option<String> {
    if first == 0 || last < first {
        return None;
    }
    let lines: Vec<&str> = source.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let (a, b) = (first as usize - 1, last as usize - 1);
    if b >= lines.len() {
        return None;
    }
    let mut picked: Vec<String> = lines[a..=b].iter().map(|l| l.to_string()).collect();
    if let Some((start, end)) = columns {
        let n = picked.len();
        let last_line = &picked[n - 1];
        if last_line.chars().count() < end as usize {
            return None;
        }
        picked[n - 1] = last_line.chars().take(end as usize).collect();
        let first_line = &picked[0];
        if first_line.chars().count() < start as usize {
            return None;
        }
        picked[0] = first_line.chars().skip(start as usize).collect();
    }
    Some(picked.join("\n"))
}

/// Le décalage d'un extrait de fichier par rapport à `source` ; `None` : pas de fichier source.
pub fn drift(e: &Excerpt, source: &str) -> Option<Drift> {
    if !matches!(e.origin, Origin::File { .. }) {
        return None;
    }
    Some(match source_range(source, e.first_line, e.last_line, e.columns) {
        None => Drift::Missing,
        Some(now) if digest(&prepare(&now, None).text) == e.captured_digest => Drift::Same,
        Some(_) => Drift::Changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    #[test]
    fn controles_retires_sans_toucher_l_utf8() {
        assert_eq!(strip_controls("\u{1b}[31mérreur\u{1b}[0m : à\r\nfin\u{7}"), "érreur : à\nfin");
        assert_eq!(strip_controls("\u{1b}]0;titre\u{7}ok\u{1b}]8;;lien\u{1b}\\ici"), "okici");
        assert_eq!(strip_controls("a\tb\u{0}c"), "a\tbc");
    }

    #[test]
    fn masquage_des_valeurs_sensibles() {
        let (t, n) = mask("Authorization: Bearer abcdefgh12345678\nAPI_KEY=\"s3cr3t-valeur\"\nauthor: Jean\nok=true");
        assert_eq!(t, "Authorization: Bearer ***\nAPI_KEY=\"***\"\nauthor: Jean\nok=true");
        assert_eq!(n, 2);
        let (t, n) = mask("-----BEGIN RSA PRIVATE KEY-----\nMIIabc\ndef\n-----END RSA PRIVATE KEY-----");
        assert_eq!((t.as_str(), n), ("-----BEGIN RSA PRIVATE KEY-----\n***\n-----END RSA PRIVATE KEY-----", 1));
        let (t, n) = mask("clé AKIAABCDEFGHIJKLMNOP puis eyJhbGciOiJI.eyJzdWIiOiIx.c2lnbmF0dXJl");
        assert_eq!((t.as_str(), n), ("clé *** puis ***", 2));
        let (t, n) = mask("password: required");
        assert_eq!((t.as_str(), n), ("password: required", 0));
    }

    #[test]
    fn valeurs_entre_guillemets_et_chemins_de_relecture() {
        let (masked, n) = mask("PASSWORD=\"marque une suite\" key=ok\nTOKEN='court et long'\npwd=xy");
        assert_eq!(n, 3);
        assert_eq!(masked, "PASSWORD=\"***\" key=ok\nTOKEN='***'\npwd=***");
        assert_eq!(mask(&masked).0, masked);
        for bad in ["../other", "src/../other", "/tmp/r", "C:\\a", "src//mod", "x\nb"] {
            assert!(!valid_relative_path(bad));
        }
        assert!(valid_relative_path("src/à/ligne 1.rs"));
    }

    #[test]
    fn plafond_le_plus_petit() {
        assert_eq!(limit(None), EXCERPT_MAX_BYTES);
        assert_eq!(limit(Some(100)), 100);
        assert_eq!(limit(Some(1 << 30)), EXCERPT_MAX_BYTES);
        let p = prepare(&"é".repeat(EXCERPT_MAX_BYTES / 2 + 1), None);
        assert_eq!(p.refusal(), Some(ExcerptRefusal::TooLarge { bytes: EXCERPT_MAX_BYTES + 2, limit: EXCERPT_MAX_BYTES }));
        assert_eq!(prepare("  \n", None).refusal(), Some(ExcerptRefusal::Empty));
    }

    #[test]
    fn cloture_plus_longue_que_le_contenu() {
        let capture = Capture {
            origin: Origin::Terminal { machine: "local".into(), root: None, cwd: None, title: None, command: None },
            first_line: 3,
            last_line: 3,
            columns: None,
            text: "a ``` b ```` c".into(),
        };
        let e = Excerpt::new("e1", capture.clone(), &prepare(&capture.text, None));
        assert_eq!(prompt_block(&e), "Terminal output, line 3:\n`````\na ``` b ```` c\n`````");
    }

    #[test]
    fn plage_et_colonnes_de_la_source() {
        let src = "un\r\ndéjà vu\ntrois";
        assert_eq!(source_range(src, 2, 3, None).as_deref(), Some("déjà vu\ntrois"));
        assert_eq!(source_range(src, 2, 3, Some((2, 3))).as_deref(), Some("jà vu\ntro"));
        assert_eq!(source_range(src, 2, 2, Some((1, 4))).as_deref(), Some("éjà"));
        assert_eq!(source_range(src, 3, 4, None), None);
        assert_eq!(source_range(src, 0, 1, None), None);
    }

    fn file_action(file: FileKey, root: Option<FileKey>, remote: Option<RemoteTag>) -> AddSelectionToMessage {
        AddSelectionToMessage {
            source: SelectionSource::File { file, root, remote, unsaved: true },
            first_line: 8,
            last_line: 12,
            columns: Some((0, 1)),
            text: "x".into(),
            target: None,
        }
    }

    #[test]
    fn capture_chemin_relatif_et_racine_ssh_demontree() {
        let local = file_action(FileKey::local("/p/src/a.rs"), Some(FileKey::local("/p")), None);
        let c = capture_of(&local).unwrap();
        assert_eq!(c.origin, Origin::File { machine: "local".into(), root: Some("/p".into()), path: "src/a.rs".into(), unsaved: true });
        let windows = file_action(FileKey::local(r"C:\p\src\a.rs"), Some(FileKey::local(r"C:\p\")), None);
        assert!(matches!(capture_of(&windows).unwrap().origin, Origin::File { path, .. } if path == "src/a.rs"));
        // Hors dossier, en local : le nom seul.
        let loose = file_action(FileKey::local("/ailleurs/b.rs"), Some(FileKey::local("/p")), None);
        assert!(matches!(capture_of(&loose).unwrap().origin, Origin::File { path, root: None, .. } if path == "b.rs"));
        let machine = "ssh:moi@boite:22".to_string();
        let tag = RemoteTag { alias: "boite".into(), user: "moi".into(), host: "boite".into(), port: 22 };
        let key = |p: &str| FileKey { machine: machine.clone(), path: p.into() };
        let proven = file_action(key("/srv/app/a.rs"), Some(key("/srv/app")), Some(tag.clone()));
        assert!(matches!(capture_of(&proven).unwrap().origin, Origin::File { path, .. } if path == "a.rs"));
        for unproven in [
            file_action(key("/srv/app/a.rs"), None, Some(tag.clone())),
            file_action(key("/srv/app/a.rs"), Some(key("/srv/app")), None),
            file_action(key("/srv/app/a.rs"), Some(FileKey::local("/srv/app")), Some(tag.clone())),
            file_action(key("/autre/a.rs"), Some(key("/srv/app")), Some(tag)),
        ] {
            assert_eq!(capture_of(&unproven), Err(ExcerptRefusal::UnprovenRoot { machine: machine.clone() }));
        }
        let mut empty = local.clone();
        empty.text.clear();
        assert_eq!(capture_of(&empty), Err(ExcerptRefusal::Empty));
        let mut reversed = local;
        reversed.first_line = 13;
        assert_eq!(capture_of(&reversed), Err(ExcerptRefusal::Empty));
    }

    #[test]
    fn libelles_et_refus_en_deux_langues() {
        let refusal = ExcerptRefusal::TooLarge { bytes: EXCERPT_MAX_BYTES + 1, limit: EXCERPT_MAX_BYTES };
        assert_eq!(refusal.message(), "This excerpt is 32 KiB after masking. The limit is 32 KiB per excerpt. Select fewer lines.");
        with_language(Language::French, || {
            assert_eq!(
                refusal.message(),
                "Cet extrait pèse 32 Kio après masquage. La limite est de 32 Kio par extrait. Sélectionne moins de lignes."
            );
            let e = Excerpt::new(
                "e1",
                Capture {
                    origin: Origin::File { machine: "local".into(), root: None, path: "a.rs".into(), unsaved: false },
                    first_line: 8,
                    last_line: 12,
                    columns: None,
                    text: "x".into(),
                },
                &prepare("x", None),
            );
            assert_eq!(e.lines_label(), "lignes 8 à 12");
        });
    }
}
