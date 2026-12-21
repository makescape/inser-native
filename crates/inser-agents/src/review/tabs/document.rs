//! US47 · Le document déclaratif borné (T246) : contenu immuable, état de lecture privé et
//! commande à confirmer, trois choses séparées.
//!
//! - [`Revision`] : la version reçue, validée une fois, jamais modifiée. Ses blocs sont typés
//!   (texte, image, tableau, série, formulaire) ; un bloc inconnu ou hors bornes devient
//!   [`Body::Isolated`] avec son motif, le reste reste lisible.
//! - [`ReaderState`] : filtres, brouillons de formulaire, bloc courant, mode, décisions et notes
//!   (annotations privées par bloc) d'un lecteur sur une version. Rien n'y remonte vers la
//!   révision, la bibliothèque ni un export.
//! - [`ActionRequest`] : ce qu'un formulaire peut produire, au plus. Une demande attend une
//!   décision ([`Decision`]) ; refusée, elle ne produit aucun effet ; transmise, elle devient un
//!   [`Handoff`], un message ordinaire soumis au circuit habituel d'autorisation de la session.
//!
//! Le format ne porte ni HTML, ni script, ni adresse réseau : aucune clé n'est interprétée hors
//! de celles décrites ici, et aucune ne donne de droit ([`Capabilities::NONE`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use inser_core::i18n::tr;
use inser_core::store::library as core;
use inser_core::tr_format;
use serde_json::Value;

/// Version du format reconnue par ce client.
pub const FORMAT: u32 = 1;
/// Nom de la pièce qui porte le document dans une version de la bibliothèque.
pub const PIECE: &str = "document.json";
/// Type de la pièce.
pub const MEDIA: &str = "application/vnd.inser.document+json";
/// Au-delà, la source n'est pas lue : un diagnostic et l'aperçu de secours.
pub const MAX_SOURCE_BYTES: u64 = 1024 * 1024;
/// Plus grande image affichée (PNG, JPEG, GIF, WebP).
pub const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_BLOCKS: usize = 200;
pub const MAX_TEXT: usize = 64 * 1024;
pub const MAX_COLUMNS: usize = 32;
pub const MAX_ROWS: usize = 5_000;
pub const MAX_CELL: usize = 1_000;
pub const MAX_POINTS: usize = 2_000;
pub const MAX_FIELDS: usize = 16;
pub const MAX_OPTIONS: usize = 32;
pub const MAX_ID: usize = 64;
pub const MAX_LABEL: usize = 200;
pub const MAX_VALUE: usize = 2_000;
/// Valeurs distinctes au plus proposées comme filtre d'une colonne.
pub const MAX_FILTER_CHOICES: usize = 24;
/// Longueur maximale (en caractères) d'une note privée du lecteur sur un bloc.
pub const MAX_NOTE: usize = 2_000;

/// Ce qu'un document obtient : rien. Ni outil, ni fichier, ni réseau, ni publication, ni code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub tools: bool,
    pub files: bool,
    pub network: bool,
    pub publish: bool,
    pub scripts: bool,
}

impl Capabilities {
    pub const NONE: Capabilities = Capabilities { tools: false, files: false, network: false, publish: false, scripts: false };
}

/// Les droits d'une révision, quel que soit son contenu.
pub fn capabilities(_revision: &Revision) -> Capabilities {
    Capabilities::NONE
}

/// Ce qu'une demande d'action vise. Seules ces trois sortes existent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestKind {
    Tool { name: String },
    FileAccess { path: String },
    Publish { target: String },
}

impl RequestKind {
    pub fn label(&self) -> String {
        match self {
            RequestKind::Tool { name } => tr_format!("Use the tool {name}", "Utiliser l’outil {name}"),
            RequestKind::FileAccess { path } => tr_format!("Access the file {path}", "Accéder au fichier {path}"),
            RequestKind::Publish { target } => tr_format!("Publish to {target}", "Publier vers {target}"),
        }
    }
}

/// Pourquoi un bloc est isolé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    UnknownType,
    Invalid(&'static str),
    TooLarge(&'static str),
    DuplicateId,
    OverLimit,
}

impl Isolation {
    pub fn label(&self) -> String {
        match self {
            Isolation::UnknownType => tr("Unsupported block type", "Type de bloc non pris en charge").to_owned(),
            Isolation::Invalid(what) => tr_format!("Invalid {what}", "{what} invalide"),
            Isolation::TooLarge(what) => tr_format!("{what} over the limit", "{what} au-delà de la limite"),
            Isolation::DuplicateId => tr("Duplicate block identifier", "Identifiant de bloc en double").to_owned(),
            Isolation::OverLimit => tr_format!("More than {MAX_BLOCKS} blocks", "Plus de {MAX_BLOCKS} blocs"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub label: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    Text { max: usize },
    Choice { options: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub id: String,
    pub label: String,
    pub kind: FieldKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Text { text: String },
    /// Une image : une pièce de la même version, jamais une adresse.
    Image { piece: String, alt: String },
    Table { title: String, columns: Vec<String>, rows: Vec<Vec<String>> },
    Series { title: String, unit: String, points: Vec<Point> },
    /// Un formulaire borné : il ne peut produire qu'une demande à examiner.
    Form { title: String, fields: Vec<Field>, request: RequestKind },
    /// Un bloc inconnu ou hors bornes, gardé à sa place avec son motif.
    Isolated { kind: String, reason: Isolation },
}

impl Body {
    pub fn kind(&self) -> &str {
        match self {
            Body::Text { .. } => "text",
            Body::Image { .. } => "image",
            Body::Table { .. } => "table",
            Body::Series { .. } => "series",
            Body::Form { .. } => "form",
            Body::Isolated { kind, .. } => kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub id: String,
    pub body: Body,
}

/// Une version de document validée : immuable (aucune méthode ne la modifie).
#[derive(Debug, Clone, PartialEq)]
pub struct Revision {
    version: String,
    number: u32,
    title: String,
    blocks: Arc<[Block]>,
}

impl Revision {
    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn number(&self) -> u32 {
        self.number
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn format(&self) -> u32 {
        FORMAT
    }
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }
    pub fn block(&self, id: &str) -> Option<&Block> {
        self.blocks.iter().find(|b| b.id == id)
    }
    /// Les blocs isolés et leur motif.
    pub fn isolated(&self) -> impl Iterator<Item = (&str, Isolation)> {
        self.blocks.iter().filter_map(|b| match &b.body {
            Body::Isolated { reason, .. } => Some((b.id.as_str(), *reason)),
            _ => None,
        })
    }
}

/// Pourquoi une version ne se rend pas en blocs interactifs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diagnostic {
    /// La version ne contient pas de document.
    NotADocument,
    TooLarge { size: u64 },
    Unreadable(String),
    Incompatible { found: u64 },
    Empty,
}

impl Diagnostic {
    pub fn label(&self) -> String {
        match self {
            Diagnostic::NotADocument => tr("This version has no interactive document. Static preview below.", "Cette version ne contient pas de document interactif. Aperçu statique ci-dessous.").to_owned(),
            Diagnostic::TooLarge { size } => {
                let kib = size / 1024;
                let max = MAX_SOURCE_BYTES / 1024;
                tr_format!("The document is too large to display ({kib} KiB, limit {max} KiB). It was not read.", "Le document est trop volumineux pour l’affichage ({kib} Kio, limite {max} Kio). Il n’a pas été lu.")
            }
            Diagnostic::Unreadable(why) => tr_format!("The document can’t be read: {why}", "Le document est illisible : {why}"),
            Diagnostic::Incompatible { found } => tr_format!("Document format {found} isn’t supported by this version of Inser (format {FORMAT}). Static preview below.", "Le format de document {found} n’est pas pris en charge par cette version d’Inser (format {FORMAT}). Aperçu statique ci-dessous."),
            Diagnostic::Empty => tr("The document has no block.", "Le document ne contient aucun bloc.").to_owned(),
        }
    }
}

/// Une version montrée sans rendu interactif : un diagnostic et, si possible, un texte relisible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fallback {
    pub version: String,
    pub number: u32,
    pub title: String,
    pub diagnostic: Diagnostic,
    pub preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Parsed {
    Ready(Revision),
    Fallback(Fallback),
}

/// L'identité de la version lue (bibliothèque).
#[derive(Debug, Clone, Copy)]
pub struct Meta<'a> {
    pub version: &'a str,
    pub number: u32,
    pub title: &'a str,
}

impl Meta<'_> {
    pub fn fallback(&self, diagnostic: Diagnostic, preview: Option<String>) -> Fallback {
        Fallback { version: self.version.into(), number: self.number, title: self.title.into(), diagnostic, preview }
    }
}

fn clean(s: &str, max: usize) -> Option<String> {
    if s.chars().count() > max {
        return None;
    }
    Some(s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn label_of(v: &Value, key: &str, what: &'static str) -> Result<String, Isolation> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => clean(s, MAX_LABEL).ok_or(Isolation::TooLarge(what)),
        Some(_) => Err(Isolation::Invalid(what)),
    }
}

fn parse_text(v: &Value) -> Result<Body, Isolation> {
    let text = str_of(v, "text").ok_or(Isolation::Invalid("text"))?;
    Ok(Body::Text { text: clean(text, MAX_TEXT).ok_or(Isolation::TooLarge("text"))? })
}

fn parse_image(v: &Value) -> Result<Body, Isolation> {
    let piece = str_of(v, "piece").ok_or(Isolation::Invalid("piece"))?;
    if !core::valid_piece_name(piece) || piece == PIECE {
        return Err(Isolation::Invalid("piece"));
    }
    Ok(Body::Image { piece: piece.into(), alt: label_of(v, "alt", "alt")? })
}

fn cell(v: &Value) -> Result<String, Isolation> {
    match v {
        Value::Null => Ok(String::new()),
        Value::String(s) => clean(s, MAX_CELL).ok_or(Isolation::TooLarge("cell")),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(Isolation::Invalid("cell")),
    }
}

fn parse_table(v: &Value) -> Result<Body, Isolation> {
    let columns = v.get("columns").and_then(Value::as_array).ok_or(Isolation::Invalid("columns"))?;
    if columns.is_empty() || columns.len() > MAX_COLUMNS {
        return Err(Isolation::TooLarge("columns"));
    }
    let columns = columns
        .iter()
        .map(|c| c.as_str().and_then(|s| clean(s, MAX_LABEL)).ok_or(Isolation::Invalid("columns")))
        .collect::<Result<Vec<_>, _>>()?;
    let rows = v.get("rows").and_then(Value::as_array).ok_or(Isolation::Invalid("rows"))?;
    if rows.len() > MAX_ROWS {
        return Err(Isolation::TooLarge("rows"));
    }
    let rows = rows
        .iter()
        .map(|r| {
            let r = r.as_array().filter(|r| r.len() == columns.len()).ok_or(Isolation::Invalid("rows"))?;
            r.iter().map(cell).collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Body::Table { title: label_of(v, "title", "title")?, columns, rows })
}

fn parse_series(v: &Value) -> Result<Body, Isolation> {
    let points = v.get("points").and_then(Value::as_array).ok_or(Isolation::Invalid("points"))?;
    if points.len() > MAX_POINTS {
        return Err(Isolation::TooLarge("points"));
    }
    let points = points
        .iter()
        .map(|p| {
            let label = str_of(p, "label").and_then(|s| clean(s, MAX_LABEL)).ok_or(Isolation::Invalid("points"))?;
            let value = p.get("value").and_then(Value::as_f64).filter(|x| x.is_finite()).ok_or(Isolation::Invalid("points"))?;
            Ok(Point { label, value })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Body::Series { title: label_of(v, "title", "title")?, unit: label_of(v, "unit", "unit")?, points })
}

fn parse_form(v: &Value) -> Result<Body, Isolation> {
    let fields = v.get("fields").and_then(Value::as_array).ok_or(Isolation::Invalid("fields"))?;
    if fields.len() > MAX_FIELDS {
        return Err(Isolation::TooLarge("fields"));
    }
    let mut ids = BTreeSet::new();
    let fields = fields
        .iter()
        .map(|f| {
            let id = str_of(f, "id").filter(|id| valid_id(id) && ids.insert(id.to_string())).ok_or(Isolation::Invalid("fields"))?;
            let label = label_of(f, "label", "fields")?;
            let kind = match str_of(f, "kind") {
                Some("text") | None => {
                    let max = f.get("max").and_then(Value::as_u64).unwrap_or(200).min(MAX_VALUE as u64) as usize;
                    FieldKind::Text { max }
                }
                Some("choice") => {
                    let options = f.get("options").and_then(Value::as_array).ok_or(Isolation::Invalid("options"))?;
                    if options.is_empty() || options.len() > MAX_OPTIONS {
                        return Err(Isolation::TooLarge("options"));
                    }
                    let options = options
                        .iter()
                        .map(|o| o.as_str().and_then(|s| clean(s, MAX_LABEL)).ok_or(Isolation::Invalid("options")))
                        .collect::<Result<Vec<_>, _>>()?;
                    FieldKind::Choice { options }
                }
                Some(_) => return Err(Isolation::Invalid("fields")),
            };
            Ok(Field { id: id.into(), label, kind })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let request = v.get("request").ok_or(Isolation::Invalid("request"))?;
    let target = |key: &str| str_of(request, key).filter(|s| !s.trim().is_empty()).and_then(|s| clean(s, MAX_LABEL)).ok_or(Isolation::Invalid("request"));
    // Toute autre clé de la demande (« approved », « mode », « grants »…) est ignorée : le
    // document ne décide jamais à la place du lecteur.
    let request = match str_of(request, "kind") {
        Some("tool") => RequestKind::Tool { name: target("name")? },
        Some("file") => RequestKind::FileAccess { path: target("path")? },
        Some("publish") => RequestKind::Publish { target: target("target")? },
        _ => return Err(Isolation::Invalid("request")),
    };
    Ok(Body::Form { title: label_of(v, "title", "title")?, fields, request })
}

fn parse_block(v: &Value, i: usize, seen: &mut BTreeSet<String>) -> Block {
    let kind: String = str_of(v, "type").unwrap_or_default().chars().filter(|c| !c.is_control()).take(MAX_ID).collect();
    let raw = str_of(v, "id").filter(|id| valid_id(id));
    let fallback_id = || {
        let mut n = i + 1;
        while seen.contains(&format!("#{n}")) {
            n += 1;
        }
        format!("#{n}")
    };
    let (id, early) = match raw {
        None => (fallback_id(), Some(Isolation::Invalid("id"))),
        Some(id) if seen.contains(id) => (fallback_id(), Some(Isolation::DuplicateId)),
        Some(id) => (id.to_owned(), None),
    };
    seen.insert(id.clone());
    let body = match early {
        Some(reason) => Err(reason),
        None if !v.is_object() => Err(Isolation::Invalid("block")),
        None => match kind.as_str() {
            "text" => parse_text(v),
            "image" => parse_image(v),
            "table" => parse_table(v),
            "series" => parse_series(v),
            "form" => parse_form(v),
            _ => Err(Isolation::UnknownType),
        },
    };
    Block { id, body: body.unwrap_or_else(|reason| Body::Isolated { kind, reason }) }
}

/// Les textes et titres d'une source qu'on ne sait pas interpréter, pour un aperçu relisible.
fn salvage(v: &Value, depth: usize, out: &mut String) {
    if depth > 8 || out.len() >= MAX_TEXT {
        return;
    }
    match v {
        Value::Object(map) => {
            for (k, x) in map {
                match (k.as_str(), x) {
                    ("text" | "title" | "label" | "alt", Value::String(s)) => {
                        let s: String = s.chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_TEXT - out.len().min(MAX_TEXT)).collect();
                        if !s.trim().is_empty() {
                            out.push_str(s.trim());
                            out.push('\n');
                        }
                    }
                    _ => salvage(x, depth + 1, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|x| salvage(x, depth + 1, out)),
        _ => {}
    }
}

/// Valide une source avant tout rendu. Une source trop grande n'est pas analysée.
pub fn parse(meta: &Meta, bytes: &[u8]) -> Parsed {
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Parsed::Fallback(meta.fallback(Diagnostic::TooLarge { size: bytes.len() as u64 }, None));
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Parsed::Fallback(meta.fallback(Diagnostic::Unreadable(tr("not UTF-8 text", "texte non UTF-8").into()), None));
    };
    let root: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return Parsed::Fallback(meta.fallback(Diagnostic::Unreadable(e.to_string()), None)),
    };
    let Some(format) = root.get("format").and_then(Value::as_u64) else {
        return Parsed::Fallback(meta.fallback(Diagnostic::Unreadable(tr("format missing", "format absent").into()), None));
    };
    if format != FORMAT as u64 {
        let mut out = String::new();
        salvage(&root, 0, &mut out);
        let preview = (!out.trim().is_empty()).then_some(out);
        return Parsed::Fallback(meta.fallback(Diagnostic::Incompatible { found: format }, preview));
    }
    let Some(items) = root.get("blocks").and_then(Value::as_array) else {
        return Parsed::Fallback(meta.fallback(Diagnostic::Unreadable(tr("blocks missing", "blocs absents").into()), None));
    };
    if items.is_empty() {
        return Parsed::Fallback(meta.fallback(Diagnostic::Empty, None));
    }
    let mut seen = BTreeSet::new();
    let mut blocks: Vec<Block> = items.iter().take(MAX_BLOCKS).enumerate().map(|(i, v)| parse_block(v, i, &mut seen)).collect();
    if items.len() > MAX_BLOCKS {
        blocks.push(Block { id: "#limit".into(), body: Body::Isolated { kind: String::new(), reason: Isolation::OverLimit } });
    }
    let title = root.get("title").and_then(Value::as_str).and_then(|s| clean(s, MAX_LABEL)).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| meta.title.to_owned());
    Parsed::Ready(Revision { version: meta.version.into(), number: meta.number, title, blocks: blocks.into() })
}

// ---------- représentation statique ----------

fn table_lines(out: &mut Vec<String>, columns: &[String], rows: &[&Vec<String>]) {
    out.push(columns.join(" | "));
    out.extend(rows.iter().map(|r| r.join(" | ")));
}

fn number(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 { format!("{x:.0}") } else { format!("{x}") }
}

fn block_lines(out: &mut Vec<String>, b: &Block, rows: Option<&[usize]>) {
    match &b.body {
        Body::Text { text } => out.push(text.clone()),
        Body::Image { piece, alt } => {
            let alt = if alt.is_empty() { piece.as_str() } else { alt.as_str() };
            out.push(tr_format!("[Image: {alt}]", "[Image : {alt}]"));
        }
        Body::Table { title, columns, rows: all } => {
            if !title.is_empty() {
                out.push(format!("## {title}"));
            }
            let shown: Vec<&Vec<String>> = match rows {
                Some(idx) => idx.iter().filter_map(|&i| all.get(i)).collect(),
                None => all.iter().collect(),
            };
            table_lines(out, columns, &shown);
        }
        Body::Series { title, unit, points } => {
            if !title.is_empty() {
                out.push(if unit.is_empty() { format!("## {title}") } else { format!("## {title} ({unit})") });
            }
            out.extend(points.iter().map(|p| format!("{} : {}{}", p.label, number(p.value), if unit.is_empty() { String::new() } else { format!(" {unit}") })));
        }
        Body::Form { title, request, .. } => {
            if !title.is_empty() {
                out.push(format!("## {title}"));
            }
            let what = request.label();
            out.push(tr_format!("Action request: {what}. Nothing happens without your decision.", "Demande d’action : {what}. Rien ne se fait sans ta décision."));
        }
        Body::Isolated { kind, reason } => {
            let why = reason.label();
            let id = &b.id;
            out.push(if kind.is_empty() {
                tr_format!("[Block {id} isolated: {why}]", "[Bloc {id} isolé : {why}]")
            } else {
                tr_format!("[Block {id} ({kind}) isolated: {why}]", "[Bloc {id} ({kind}) isolé : {why}]")
            });
        }
    }
}

fn heading(rev: &Revision) -> Vec<String> {
    let (n, f) = (rev.number, FORMAT);
    vec![format!("# {}", rev.title), tr_format!("Version {n} · format {f}", "Version {n} · format {f}")]
}

/// La représentation statique complète d'une révision : tout le contenu, sans filtre ni action.
pub fn static_text(rev: &Revision) -> String {
    let mut out = heading(rev);
    for b in rev.blocks() {
        out.push(String::new());
        block_lines(&mut out, b, None);
    }
    out.join("\n")
}

/// Le texte d'une version sans rendu interactif : le titre, le diagnostic, l'aperçu s'il existe.
pub fn fallback_text(f: &Fallback) -> String {
    let n = f.number;
    let mut out = vec![format!("# {}", f.title), tr_format!("Version {n}", "Version {n}"), String::new(), f.diagnostic.label()];
    if let Some(p) = &f.preview {
        out.push(String::new());
        out.push(p.trim_end().to_owned());
    }
    out.join("\n")
}

// ---------- état de lecture ----------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Interactive,
    Static,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Refused,
    Forwarded,
}

/// Une demande d'action née d'un formulaire, liée à sa version et à son bloc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRequest {
    pub id: String,
    pub version: String,
    pub block: String,
    pub kind: RequestKind,
    /// Les valeurs saisies, dans l'ordre des champs.
    pub values: Vec<(String, String)>,
}

/// Une demande transmise : un message ordinaire à envoyer à la session. Il ne porte aucun droit ;
/// l'outil, l'accès ou la publication restent soumis aux autorisations habituelles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handoff {
    pub request: ActionRequest,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Refusée : aucun effet.
    Refused,
    Forward(Handoff),
    /// Déjà décidée : rien ne se refait.
    AlreadyDecided(Decision),
    /// Aucune demande de ce nom n'attend.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotAForm,
    UnknownField(String),
    TooLong(String),
    NotAnOption(String),
    AlreadyDecided(Decision),
    /// Une note vise un bloc absent de cette version.
    UnknownBlock(String),
    /// Une note dépasse [`MAX_NOTE`] caractères.
    NoteTooLong,
}

impl Refusal {
    pub fn label(&self) -> String {
        match self {
            Refusal::NotAForm => tr("This block has no form.", "Ce bloc n’a pas de formulaire.").to_owned(),
            Refusal::UnknownField(f) => tr_format!("Unknown field {f}.", "Champ inconnu : {f}."),
            Refusal::TooLong(f) => tr_format!("The value of {f} is too long.", "La valeur de {f} est trop longue."),
            Refusal::NotAnOption(f) => tr_format!("Choose one of the options of {f}.", "Choisis une des options de {f}."),
            Refusal::AlreadyDecided(Decision::Refused) => tr("You already refused this request.", "Tu as déjà refusé cette demande.").to_owned(),
            Refusal::AlreadyDecided(Decision::Forwarded) => tr("You already sent this request.", "Tu as déjà transmis cette demande.").to_owned(),
            Refusal::UnknownBlock(b) => tr_format!("Unknown block {b}.", "Bloc inconnu : {b}."),
            Refusal::NoteTooLong => tr_format!("A note is limited to {MAX_NOTE} characters.", "Une note est limitée à {MAX_NOTE} caractères."),
        }
    }
}

/// Le filtre d'un tableau : par colonne, les valeurs retenues (une ligne doit en avoir une dans
/// chaque colonne filtrée).
pub type TableFilter = BTreeMap<usize, BTreeSet<String>>;

/// Ce qu'un lecteur fait d'une version : privé, jamais écrit dans la révision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReaderState {
    /// Le bloc courant (navigation clavier).
    pub focus: usize,
    pub mode: Mode,
    filters: BTreeMap<String, TableFilter>,
    drafts: BTreeMap<String, BTreeMap<String, String>>,
    pending: Option<ActionRequest>,
    decisions: BTreeMap<String, Decision>,
    /// Les annotations du lecteur, une par bloc : privées, jamais exportées ni écrites dans la
    /// révision ou la bibliothèque.
    notes: BTreeMap<String, String>,
}

fn table<'a>(rev: &'a Revision, block: &str) -> Option<(&'a [String], &'a [Vec<String>])> {
    match rev.block(block).map(|b| &b.body) {
        Some(Body::Table { columns, rows, .. }) => Some((columns, rows)),
        _ => None,
    }
}

/// Les valeurs distinctes d'une colonne, triées, bornées à [`MAX_FILTER_CHOICES`] ; `None` si
/// la colonne en a davantage (elle ne se filtre pas par valeur).
pub fn filter_choices(rev: &Revision, block: &str, column: usize) -> Option<Vec<String>> {
    let (columns, rows) = table(rev, block)?;
    if column >= columns.len() {
        return None;
    }
    let mut values = BTreeSet::new();
    for r in rows {
        values.insert(r[column].clone());
        if values.len() > MAX_FILTER_CHOICES {
            return None;
        }
    }
    Some(values.into_iter().collect())
}

impl ReaderState {
    pub fn filter(&self, block: &str) -> Option<&TableFilter> {
        self.filters.get(block)
    }

    /// Retient ou retire `value` dans le filtre de la colonne ; `false` si le bloc n'est pas un
    /// tableau, la colonne n'existe pas ou la valeur n'y figure pas.
    pub fn toggle_filter(&mut self, rev: &Revision, block: &str, column: usize, value: &str) -> bool {
        let Some((columns, rows)) = table(rev, block) else { return false };
        if column >= columns.len() || !rows.iter().any(|r| r[column] == value) {
            return false;
        }
        let filter = self.filters.entry(block.to_owned()).or_default();
        let set = filter.entry(column).or_default();
        if !set.remove(value) {
            set.insert(value.to_owned());
        }
        if set.is_empty() {
            filter.remove(&column);
        }
        if filter.is_empty() {
            self.filters.remove(block);
        }
        true
    }

    pub fn clear_filter(&mut self, block: &str) {
        self.filters.remove(block);
    }

    /// Une clé, indépendante de la langue, de ce qui change la vue exportée : les filtres. Le
    /// mode, le bloc courant, les brouillons et les décisions n'y entrent pas.
    pub fn view_key(&self) -> String {
        let parts: Vec<String> = self
            .filters
            .iter()
            .flat_map(|(block, f)| f.iter().map(move |(c, values)| format!("{block}\u{1f}{c}\u{1f}{}", values.iter().cloned().collect::<Vec<_>>().join("\u{1e}"))))
            .collect();
        let mut refs: Vec<&str> = vec!["document-view"];
        refs.extend(parts.iter().map(String::as_str));
        core::request_key(&refs)
    }

    /// Les lignes visibles d'un tableau pour ce lecteur.
    pub fn visible_rows(&self, rev: &Revision, block: &str) -> Vec<usize> {
        let Some((_, rows)) = table(rev, block) else { return vec![] };
        let filter = self.filters.get(block);
        (0..rows.len())
            .filter(|&i| filter.is_none_or(|f| f.iter().all(|(c, values)| rows[i].get(*c).is_some_and(|v| values.contains(v)))))
            .collect()
    }

    /// Les filtres choisis, lisibles : « Titre : colonne = a, b ».
    pub fn filter_summary(&self, rev: &Revision) -> Vec<String> {
        let mut out = vec![];
        for b in rev.blocks() {
            let (Some(f), Body::Table { title, columns, .. }) = (self.filters.get(&b.id), &b.body) else { continue };
            let name = if title.is_empty() { b.id.clone() } else { title.clone() };
            for (c, values) in f {
                let column = columns.get(*c).cloned().unwrap_or_default();
                out.push(format!("{name} : {column} = {}", values.iter().cloned().collect::<Vec<_>>().join(", ")));
            }
        }
        out
    }

    /// Bloc suivant ou précédent, borné.
    pub fn step_focus(&mut self, rev: &Revision, step: isize) {
        let n = rev.blocks().len();
        if n == 0 {
            self.focus = 0;
            return;
        }
        self.focus = (self.focus.min(n - 1) as isize + step).clamp(0, n as isize - 1) as usize;
    }

    /// La note de ce lecteur sur `block`.
    pub fn note(&self, block: &str) -> Option<&str> {
        self.notes.get(block).map(String::as_str)
    }

    /// Les notes de ce lecteur, dans l'ordre de leurs blocs.
    pub fn notes_in<'a>(&'a self, rev: &'a Revision) -> impl Iterator<Item = (&'a str, &'a str)> {
        rev.blocks().iter().filter_map(|b| self.note(&b.id).map(|n| (b.id.as_str(), n)))
    }

    /// Les notes de ce lecteur, par identifiant de bloc.
    pub fn notes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.notes.iter().map(|(b, n)| (b.as_str(), n.as_str()))
    }

    /// Annote `block` : texte borné, sans caractère de contrôle (hors retour à la ligne). Une note
    /// vide retire la note. Seul cet état privé change ; la révision, la vue exportée et la
    /// bibliothèque restent telles quelles.
    pub fn annotate(&mut self, rev: &Revision, block: &str, text: &str) -> Result<(), Refusal> {
        if rev.block(block).is_none() {
            return Err(Refusal::UnknownBlock(block.into()));
        }
        if text.chars().count() > MAX_NOTE {
            return Err(Refusal::NoteTooLong);
        }
        let clean: String = text.chars().filter(|c| !c.is_control() || *c == '\n').collect();
        let clean = clean.trim();
        if clean.is_empty() {
            self.notes.remove(block);
        } else {
            self.notes.insert(block.into(), clean.to_owned());
        }
        Ok(())
    }

    pub fn field(&self, block: &str, field: &str) -> Option<&str> {
        self.drafts.get(block).and_then(|d| d.get(field)).map(String::as_str)
    }

    /// Saisit une valeur, contrôlée contre le champ du formulaire.
    pub fn set_field(&mut self, rev: &Revision, block: &str, field: &str, value: &str) -> Result<(), Refusal> {
        let Some(Body::Form { fields, .. }) = rev.block(block).map(|b| &b.body) else { return Err(Refusal::NotAForm) };
        let f = fields.iter().find(|f| f.id == field).ok_or_else(|| Refusal::UnknownField(field.into()))?;
        match &f.kind {
            FieldKind::Text { max } if value.chars().count() > *max => return Err(Refusal::TooLong(field.into())),
            FieldKind::Choice { options } if !options.iter().any(|o| o == value) => return Err(Refusal::NotAnOption(field.into())),
            _ => {}
        }
        let clean: String = value.chars().filter(|c| !c.is_control()).collect();
        self.drafts.entry(block.into()).or_default().insert(field.into(), clean);
        Ok(())
    }

    /// La demande d'un formulaire, à confirmer. Une demande déjà décidée ne revient pas.
    pub fn request(&mut self, rev: &Revision, block: &str) -> Result<ActionRequest, Refusal> {
        let Some(Body::Form { fields, request, .. }) = rev.block(block).map(|b| &b.body) else { return Err(Refusal::NotAForm) };
        let values: Vec<(String, String)> = fields
            .iter()
            .map(|f| {
                let v = self.field(block, &f.id).map(str::to_owned).unwrap_or_else(|| match &f.kind {
                    FieldKind::Choice { options } => options[0].clone(),
                    FieldKind::Text { .. } => String::new(),
                });
                (f.id.clone(), v)
            })
            .collect();
        let mut parts: Vec<&str> = vec!["document-action", rev.version(), block];
        for (k, v) in &values {
            parts.push(k);
            parts.push(v);
        }
        let id = core::request_key(&parts);
        if let Some(d) = self.decisions.get(&id) {
            return Err(Refusal::AlreadyDecided(*d));
        }
        let req = ActionRequest { id, version: rev.version().into(), block: block.into(), kind: request.clone(), values };
        self.pending = Some(req.clone());
        Ok(req)
    }

    pub fn pending(&self) -> Option<&ActionRequest> {
        self.pending.as_ref()
    }

    pub fn decision(&self, id: &str) -> Option<Decision> {
        self.decisions.get(id).copied()
    }

    /// Décide la demande `id`. Refusée : seule la décision est retenue, dans cet état privé.
    pub fn decide(&mut self, rev: &Revision, id: &str, decision: Decision) -> Outcome {
        if let Some(d) = self.decisions.get(id) {
            return Outcome::AlreadyDecided(*d);
        }
        let Some(req) = self.pending.take_if(|p| p.id == id && p.version == rev.version()) else { return Outcome::Unknown };
        self.decisions.insert(id.to_owned(), decision);
        match decision {
            Decision::Refused => Outcome::Refused,
            Decision::Forwarded => Outcome::Forward(handoff(rev, req)),
        }
    }
}

fn handoff(rev: &Revision, request: ActionRequest) -> Handoff {
    let (title, n, what) = (rev.title(), rev.number(), request.kind.label());
    let mut prompt = tr_format!(
        "The document “{title}” (version {n}) asks: {what}.",
        "Le document « {title} » (version {n}) demande : {what}."
    );
    for (k, v) in &request.values {
        prompt.push_str(&format!("\n- {k} : {v}"));
    }
    prompt.push('\n');
    prompt.push_str(tr(
        "Do it only if it’s appropriate. The usual approvals apply.",
        "Fais-le seulement si c’est pertinent. Les autorisations habituelles s’appliquent.",
    ));
    Handoff { request, prompt }
}

// ---------- export de la vue ----------

/// Une vue exportée : un texte autonome qui nomme la version et les filtres.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewExport {
    pub file_name: String,
    pub text: String,
}

/// Version du format des exports de vue (l'en-tête qui nomme version, format et filtres).
pub const VIEW_EXPORT_FORMAT: u32 = 1;

fn export_header(out: &mut Vec<String>, version: &str, filters: &[String]) {
    let f = VIEW_EXPORT_FORMAT;
    out.push(tr_format!("Inser view export · format {f}", "Export de vue Inser · format {f}"));
    out.push(tr_format!("Version identifier: {version}", "Identifiant de version : {version}"));
    if filters.is_empty() {
        out.push(tr("Filters: none", "Filtres : aucun").to_owned());
    } else {
        out.push(tr("Filters:", "Filtres :").to_owned());
        out.extend(filters.iter().map(|f| format!("- {f}")));
    }
    out.push(tr("Exported view. The source document is unchanged.", "Vue exportée. Le document source est inchangé.").to_owned());
}

fn export_name(title: &str, number: u32) -> String {
    let slug = core::slug(title);
    let slug = if slug.is_empty() { "document".to_owned() } else { slug };
    format!("{slug}-v{number}-{}.md", tr("view", "vue"))
}

/// Exporte ce que ce lecteur voit : les lignes retenues seulement, sans brouillon de formulaire,
/// demande, décision ni valeur écartée par un filtre. La révision n'est pas touchée.
pub fn export_view(rev: &Revision, state: &ReaderState) -> ViewExport {
    let mut out = heading(rev);
    export_header(&mut out, rev.version(), &state.filter_summary(rev));
    for b in rev.blocks() {
        out.push(String::new());
        let rows = matches!(b.body, Body::Table { .. }).then(|| state.visible_rows(rev, &b.id));
        block_lines(&mut out, b, rows.as_deref());
    }
    ViewExport { file_name: export_name(rev.title(), rev.number()), text: out.join("\n") + "\n" }
}

/// L'export d'une version montrée en repli : son diagnostic et son aperçu relisible, sans filtre.
pub fn export_fallback(f: &Fallback) -> ViewExport {
    let n = f.number;
    let mut out = vec![format!("# {}", f.title), tr_format!("Version {n}", "Version {n}")];
    export_header(&mut out, &f.version, &[]);
    out.push(String::new());
    out.push(f.diagnostic.label());
    if let Some(p) = &f.preview {
        out.push(String::new());
        out.push(p.trim_end().to_owned());
    }
    ViewExport { file_name: export_name(&f.title, f.number), text: out.join("\n") + "\n" }
}

// ---------- « Enregistrer l'export… » : la décision ----------

/// Une demande d'enregistrement : la vue d'un lecteur figée à l'instant où il la demande, liée
/// à ce lecteur, à cette version et à ces filtres. Elle n'écrit rien ; l'écriture n'a lieu
/// qu'après le choix explicite d'un emplacement, et seulement si la vue n'a pas changé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRequest {
    pub reader: String,
    pub version: String,
    /// Les filtres nommés dans l'export.
    pub filters: Vec<String>,
    pub export: ViewExport,
    /// Empreinte du texte exporté (SHA-256) : les octets écrits sont ceux-là, jamais recalculés.
    pub fingerprint: String,
    /// Ce qui change la vue exportée, indépendamment de la langue ([`ReaderState::view_key`]).
    pub view_key: String,
}

/// Pourquoi une demande d'enregistrement ne vaut plus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveRefusal {
    OtherReader,
    OtherVersion,
    ViewChanged,
}

impl SaveRefusal {
    pub fn label(&self) -> String {
        match self {
            SaveRefusal::OtherReader => tr("This export belongs to another reader. Nothing was written.", "Cet export appartient à un autre lecteur. Rien n’a été écrit."),
            SaveRefusal::OtherVersion => tr("This export is for another version. Nothing was written.", "Cet export concerne une autre version. Rien n’a été écrit."),
            SaveRefusal::ViewChanged => tr("The view changed since the request. Nothing was written; save again.", "La vue a changé depuis la demande. Rien n’a été écrit ; enregistre à nouveau."),
        }
        .to_owned()
    }
}

impl SaveRequest {
    pub fn new(reader: &str, version: &str, filters: Vec<String>, view_key: String, export: ViewExport) -> SaveRequest {
        let fingerprint = core::fingerprint(export.text.as_bytes());
        SaveRequest { reader: reader.into(), version: version.into(), filters, export, fingerprint, view_key }
    }

    /// Les octets à écrire : ceux de la vue figée, jamais recalculés.
    pub fn bytes(&self) -> &[u8] {
        self.export.text.as_bytes()
    }

    /// La demande vaut-elle encore pour `reader` qui voit maintenant `version` avec la clé de
    /// vue `view_key` ? Une langue d'interface différente ne change pas la vue.
    pub fn check(&self, reader: &str, version: &str, view_key: &str) -> Result<(), SaveRefusal> {
        if self.reader != reader {
            return Err(SaveRefusal::OtherReader);
        }
        if self.version != version {
            return Err(SaveRefusal::OtherVersion);
        }
        if self.view_key != view_key || core::fingerprint(self.export.text.as_bytes()) != self.fingerprint {
            return Err(SaveRefusal::ViewChanged);
        }
        Ok(())
    }
}
