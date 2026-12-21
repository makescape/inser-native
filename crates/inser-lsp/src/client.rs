//! Connexion à un serveur démarré par inser-core (lsp/client.ts) : envoi ordonné des
//! messages, requêtes et réponses, annulation. Tout vit sur le fil de l'interface ; seul
//! l'envoi passe par le runtime de `Core`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::StreamExt;
use gpui_kit::App;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::workspace::FolderId;
use serde_json::{Value, json};

/// Une requête sans réponse après ce délai échoue.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Erreur d'une requête : celle du serveur, ou l'arrêt / la relance de la connexion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestError {
    pub message: String,
    pub code: i64,
}

impl RequestError {
    pub fn new(message: impl Into<String>, code: i64) -> Self {
        Self { message: message.into(), code }
    }

    /// Requête annulée (réponse devenue inutile) : rien à signaler.
    pub fn is_cancelled(&self) -> bool {
        self.code == -32800
    }
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RequestError {}

type Reply = oneshot::Sender<Result<Value, RequestError>>;

/// Message pour le serveur, avec la génération (relance) à laquelle il s'adresse.
struct Outgoing {
    generation: u32,
    message: Value,
}

/// Connexion à un serveur démarré.
pub struct Conn {
    /// Clé du serveur : famille et racine (`server_key`).
    pub key: String,
    /// Racine du serveur.
    pub folder_id: FolderId,
    /// Machine du serveur : ses URI désignent des fichiers de cette machine.
    pub machine: String,
    pub server: u32,
    pub generation: Cell<u32>,
    pub name: String,
    pub caps: RefCell<Value>,
    next_id: Cell<i64>,
    pending: RefCell<HashMap<i64, Reply>>,
    outbox: mpsc::UnboundedSender<Outgoing>,
}

impl Conn {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        key: String,
        folder_id: FolderId,
        machine: String,
        server: u32,
        generation: u32,
        name: String,
        caps: Value,
        cx: &App,
    ) -> Rc<Self> {
        Rc::new(Self {
            key,
            folder_id,
            machine,
            server,
            generation: Cell::new(generation),
            name,
            caps: RefCell::new(caps),
            next_id: Cell::new(1),
            pending: RefCell::default(),
            outbox: spawn_pump(server, cx),
        })
    }

    /// Serveur et génération : une connexion relancée n'est plus la même.
    pub fn token(&self) -> (u32, u32) {
        (self.server, self.generation.get())
    }

    /// La capacité `name` du serveur (ex. `hoverProvider`) est-elle offerte ?
    pub fn can(&self, name: &str) -> bool {
        let caps = self.caps.borrow();
        !matches!(caps.get(name), None | Some(Value::Null) | Some(Value::Bool(false)))
    }

    pub fn cap(&self, path: &[&str]) -> Value {
        let caps = self.caps.borrow();
        let mut v = &*caps;
        for p in path {
            v = &v[*p];
        }
        v.clone()
    }

    pub fn send(&self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let _ = self.outbox.unbounded_send(Outgoing { generation: self.generation.get(), message });
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }));
    }

    /// Requête au serveur. Lâcher le futur avant la réponse l'annule (`$/cancelRequest`).
    pub fn request(
        self: &Rc<Self>,
        method: &str,
        params: Value,
        cx: &App,
    ) -> impl Future<Output = Result<Value, RequestError>> + 'static + use<> {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let (tx, rx) = oneshot::channel();
        self.pending.borrow_mut().insert(id, tx);
        self.send(json!({ "id": id, "method": method, "params": params }));
        let timer = cx.background_executor().timer(REQUEST_TIMEOUT);
        let guard = CancelGuard { conn: self.clone(), id };
        let method = method.to_string();
        async move {
            let _guard = guard;
            match select(rx, timer).await {
                Either::Left((Ok(reply), _)) => reply,
                Either::Left((Err(_), _)) => Err(RequestError::new(tr("server stopped", "serveur arrêté"), -32099)),
                Either::Right(_) => Err(RequestError::new(tr_format!("No response to {method}", "{method} : pas de réponse"), -32803)),
            }
        }
    }

    /// Réponse du serveur à une de nos requêtes.
    pub fn resolve(&self, message: &Value) {
        let Some(id) = message.get("id").and_then(Value::as_i64) else { return };
        let Some(reply) = self.pending.borrow_mut().remove(&id) else { return };
        let result = match message.get("error") {
            Some(error) if !error.is_null() => Err(RequestError::new(
                error["message"].as_str().unwrap_or(tr("server error", "erreur du serveur")),
                error["code"].as_i64().unwrap_or(-32603),
            )),
            _ => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        let _ = reply.send(result);
    }

    /// Rejette toutes les requêtes en attente (arrêt, relance).
    pub fn reject_all(&self, reason: &str) {
        let pending: Vec<Reply> = self.pending.borrow_mut().drain().map(|(_, r)| r).collect();
        for reply in pending {
            let _ = reply.send(Err(RequestError::new(reason, -32099)));
        }
    }
}

/// Annule une requête dont plus personne n'attend la réponse.
struct CancelGuard {
    conn: Rc<Conn>,
    id: i64,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if self.conn.pending.borrow_mut().remove(&self.id).is_some() {
            self.conn.notify("$/cancelRequest", json!({ "id": self.id }));
        }
    }
}

/// Envoi des messages d'un serveur, un lot à la fois : l'ordre est garanti.
fn spawn_pump(server: u32, cx: &App) -> mpsc::UnboundedSender<Outgoing> {
    let (tx, mut rx) = mpsc::unbounded::<Outgoing>();
    let core = inser_ui::core::CoreHandle::get(cx);
    let runtime = core.runtime().clone();
    runtime.spawn(async move {
        while let Some(first) = rx.next().await {
            let mut batches: Vec<(u32, Vec<Value>)> = vec![(first.generation, vec![first.message])];
            while let Ok(more) = rx.try_recv() {
                match batches.last_mut() {
                    Some((generation, list)) if *generation == more.generation => list.push(more.message),
                    _ => batches.push((more.generation, vec![more.message])),
                }
            }
            for (generation, messages) in batches {
                if let Err(e) = inser_core::commands::lsp_send(&core.app, server, generation, messages).await {
                    eprintln!("{}", tr_format!("LSP send failed ({e})", "LSP : envoi impossible ({e})"));
                }
            }
        }
    });
    tx
}

/// Emplacement renvoyé par le serveur (définition, références) : lignes et colonnes
/// LSP, à partir de 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub uri: String,
    pub range: lsp_types::Range,
}

fn range_of(value: &Value) -> Option<lsp_types::Range> {
    serde_json::from_value(value.clone()).ok()
}

/// `Location | Location[] | LocationLink[] | null` en emplacements (sélection de la cible
/// pour un `LocationLink`).
pub fn locations(result: &Value) -> Vec<Location> {
    let list: Vec<&Value> = match result {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![result],
        _ => vec![],
    };
    list.into_iter()
        .filter_map(|item| {
            let (uri, range) = match item.get("targetUri") {
                Some(uri) => (uri, item.get("targetSelectionRange").or(item.get("targetRange"))?),
                None => (item.get("uri")?, item.get("range")?),
            };
            Some(Location { uri: uri.as_str()?.to_string(), range: range_of(range)? })
        })
        .collect()
}

/// Au plus, dans un `WorkspaceEdit` : fichiers, éditions, octets de texte inséré.
pub const MAX_EDIT_FILES: usize = 500;
pub const MAX_TEXT_EDITS: usize = 50_000;
pub const MAX_EDIT_BYTES: usize = 32 * 1024 * 1024;

/// Éditions d'un fichier d'un `WorkspaceEdit`.
#[derive(Clone, Debug, PartialEq)]
pub struct FileEdits {
    pub uri: String,
    /// Version du document sur laquelle le serveur a calculé les éditions
    /// (`documentChanges`) ; `None` s'il n'en donne pas.
    pub version: Option<i32>,
    pub edits: Vec<lsp_types::TextEdit>,
}

fn malformed() -> String {
    tr("malformed workspace edit", "modification de workspace mal formée").into()
}

/// Modification refusée pour sa taille (`files` fichiers, `count` éditions).
fn too_large(files: usize, count: usize) -> String {
    tr_format!(
        "edit too large ({files} files, {count} changes; limit {MAX_EDIT_FILES} files, {MAX_TEXT_EDITS} changes, {} MB)",
        "modification trop volumineuse ({files} fichiers, {count} éditions ; limite {MAX_EDIT_FILES} fichiers, {MAX_TEXT_EDITS} éditions, {} Mo)",
        MAX_EDIT_BYTES / (1024 * 1024)
    )
}

/// Nombre d'éditions annoncé par une liste `TextEdit[]`, sans la lire.
fn listed(value: &Value) -> usize {
    value.as_array().map_or(0, Vec::len)
}

/// Éditions d'une liste `TextEdit[]` (les `AnnotatedTextEdit` en sont) ; tout élément
/// illisible fait échouer le lot entier. `bytes` : texte inséré jusqu'ici dans le lot,
/// contrôlé avant chaque copie ; `too_big` : l'erreur si la limite est dépassée.
fn parse_text_edits(
    value: &Value,
    bytes: &mut usize,
    too_big: &dyn Fn() -> String,
) -> Result<Vec<lsp_types::TextEdit>, String> {
    let list = value.as_array().ok_or_else(malformed)?;
    list.iter()
        .map(|e| {
            let Some(text) = e.get("newText").and_then(Value::as_str) else {
                if e.get("snippet").is_some() {
                    return Err(tr("snippet edits are unsupported", "éditions en snippet non prises en charge").into());
                }
                return Err(malformed());
            };
            *bytes = bytes.saturating_add(text.len());
            if *bytes > MAX_EDIT_BYTES {
                return Err(too_big());
            }
            serde_json::from_value(e.clone()).map_err(|_| malformed())
        })
        .collect()
}

/// Éditions d'un `WorkspaceEdit`, par URI, dans l'ordre. Erreur, sans rien garder, s'il
/// crée, renomme ou supprime des fichiers, s'il est mal formé, s'il cite deux fois la
/// même URI ou s'il dépasse les limites. Les limites de fichiers et d'éditions se
/// contrôlent avant toute copie, celle d'octets pendant la lecture : un lot démesuré
/// est refusé sans être parcouru en entier.
pub fn workspace_edits(edit: &Value) -> Result<Vec<FileEdits>, String> {
    if !edit.is_object() {
        return Err(malformed());
    }
    // Fichiers cités (URI, version, éditions brutes), sans rien copier.
    let mut cited: Vec<(&str, Option<i32>, &Value)> = Vec::new();
    match (edit.get("documentChanges"), edit.get("changes")) {
        (Some(changes), _) if !changes.is_null() => {
            let changes = changes.as_array().ok_or_else(malformed)?;
            if changes.len() > MAX_EDIT_FILES {
                let count = changes.iter().map(|c| listed(&c["edits"])).fold(0, usize::saturating_add);
                return Err(too_large(changes.len(), count));
            }
            for change in changes {
                if change.get("kind").is_some() {
                    return Err(tr("creating, renaming or deleting files is unsupported", "création, renommage ou suppression de fichiers non pris en charge").into());
                }
                let uri = change["textDocument"]["uri"].as_str().ok_or_else(malformed)?;
                let version = match &change["textDocument"]["version"] {
                    Value::Null => None,
                    Value::Number(n) => Some(n.as_i64().and_then(|v| i32::try_from(v).ok()).ok_or_else(malformed)?),
                    _ => return Err(malformed()),
                };
                cited.push((uri, version, &change["edits"]));
            }
        }
        (_, Some(changes)) if !changes.is_null() => {
            let changes = changes.as_object().ok_or_else(malformed)?;
            if changes.len() > MAX_EDIT_FILES {
                let count = changes.values().map(listed).fold(0, usize::saturating_add);
                return Err(too_large(changes.len(), count));
            }
            cited.extend(changes.iter().map(|(uri, edits)| (uri.as_str(), None, edits)));
        }
        _ => {}
    }
    let count = cited.iter().map(|(_, _, edits)| listed(edits)).fold(0, usize::saturating_add);
    if count > MAX_TEXT_EDITS {
        return Err(too_large(cited.len(), count));
    }
    let mut seen = std::collections::HashSet::with_capacity(cited.len());
    for (uri, _, _) in &cited {
        if !seen.insert(*uri) {
            let name = crate::paths::base_name(uri).to_string();
            return Err(tr_format!("“{name}” appears more than once in the edit", "« {name} » figure plusieurs fois dans la modification"));
        }
    }
    let files = cited.len();
    let too_big = || too_large(files, count);
    let mut bytes = 0;
    let mut out = Vec::with_capacity(files);
    for (uri, version, edits) in cited {
        out.push(FileEdits { uri: uri.to_string(), version, edits: parse_text_edits(edits, &mut bytes, &too_big)? });
    }
    Ok(out)
}

/// Contrôle des éditions d'un fichier : plage à l'envers, début au-delà de la fin du
/// texte (une ligne de plus que le texte est admise : c'est sa fin), plages qui se
/// chevauchent. `offset` : position LSP → octet du texte, bornée.
///
/// À début égal, l'ordre de la liste compte : `text::apply_edits_to_text` et
/// `text::edits_to_editor` appliquent la dernière d'abord. Une édition qui suit un
/// remplacement au même début tomberait dans le texte qu'il remplace (voire au milieu
/// d'un caractère) : elle est refusée comme un chevauchement. Une insertion placée
/// avant le remplacement reste admise.
fn check_ranges(
    name: &str,
    line_count: usize,
    edits: &[lsp_types::TextEdit],
    offset: impl Fn(lsp_types::Position) -> usize,
) -> Result<(), String> {
    let mut spans = Vec::with_capacity(edits.len());
    for e in edits {
        let (start, end) = (e.range.start, e.range.end);
        if (start.line, start.character) > (end.line, end.character) {
            return Err(tr_format!("invalid range in “{name}” (start after end)", "plage invalide dans « {name} » (début après la fin)"));
        }
        if start.line as usize > line_count {
            return Err(tr_format!("range beyond the end of “{name}”", "plage au-delà de la fin de « {name} »"));
        }
        let from = offset(start);
        spans.push((from, offset(end).max(from)));
    }
    // Tri stable sur le début seul : à début égal, l'ordre de la liste est gardé.
    spans.sort_by_key(|&(from, _)| from);
    let mut reach = 0;
    for (i, (from, to)) in spans.iter().enumerate() {
        if i > 0 && *from < reach {
            return Err(tr_format!("overlapping changes in “{name}”", "éditions qui se chevauchent dans « {name} »"));
        }
        reach = reach.max(*to);
    }
    Ok(())
}

/// Éditions valides pour le texte d'un éditeur ?
pub fn check_rope_edits(name: &str, rope: &gpui_kit::component::input::Rope, edits: &[lsp_types::TextEdit]) -> Result<(), String> {
    use gpui_kit::component::input::RopeExt;
    check_ranges(name, rope.lines_len(), edits, |p| crate::text::to_offset(rope, p))
}

/// Débuts de ligne d'un texte brut : `\r\n`, `\r` et `\n` finissent chacun une ligne
/// (mêmes règles que `text::apply_edits_to_text`).
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0usize];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                starts.push(i + 2);
                i += 1;
            }
            b'\r' | b'\n' => starts.push(i + 1),
            _ => {}
        }
        i += 1;
    }
    starts
}

/// Position LSP → octet d'un texte brut, bornée à la ligne et au texte.
fn text_offset(text: &str, starts: &[usize], pos: lsp_types::Position) -> usize {
    let line = pos.line as usize;
    let Some(&start) = starts.get(line) else { return text.len() };
    let mut end = starts.get(line + 1).copied().unwrap_or(text.len());
    let bytes = text.as_bytes();
    if end > start && bytes[end - 1] == b'\n' {
        end -= 1;
    }
    if end > start && bytes[end - 1] == b'\r' {
        end -= 1;
    }
    let mut units = 0;
    for (byte, ch) in text[start..end].char_indices() {
        if units >= pos.character as usize {
            return start + byte;
        }
        units += ch.len_utf16();
    }
    end
}

/// Texte d'un fichier fermé après les éditions, une fois celles-ci contrôlées.
pub fn edited_text(name: &str, text: &str, edits: &[lsp_types::TextEdit]) -> Result<String, String> {
    let starts = line_starts(text);
    check_ranges(name, starts.len(), edits, |p| text_offset(text, &starts, p))?;
    Ok(crate::text::apply_edits_to_text(text, edits))
}

/// Ce que le serveur émetteur sait du texte d'un document ouvert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerView {
    /// Il connaît le texte courant (document ouvert chez lui, rien en attente).
    Current,
    /// Il connaît un état plus ancien (frappes pas encore envoyées, texte divergent).
    Behind,
    /// Document ouvert chez un autre serveur, ou pas encore chez lui.
    Unknown,
}

/// Fichier visé par une édition, tel que le magasin le voit au précontrôle.
#[derive(Clone, Debug)]
pub enum EditTarget {
    /// Ouvert dans un éditeur LSP : texte courant, version envoyée, ce qu'en sait le
    /// serveur émetteur, modifications non enregistrées.
    Open { text: gpui_kit::component::input::Rope, version: i32, view: ServerView, dirty: bool },
    /// Hors éditeur LSP : sous une racine montée de sa machine ? ouvert dans un autre
    /// onglet ou modifié sans être enregistré ?
    Closed { in_root: bool, busy: bool },
}

/// Application prévue d'un fichier du lot (indice dans la liste des `FileEdits`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditStep {
    /// Dans son éditeur (annulable), dans le même tour que les autres.
    Editor(usize),
    /// Sur le disque : seulement s'il est le seul fichier modifié du lot.
    Disk(usize),
}

/// Précontrôle complet d'un `WorkspaceEdit` : rien n'est appliqué si un seul fichier
/// échoue. `targets[i]` : fichier et état de `files[i]`. Rend les fichiers à modifier.
///
/// Limite du MVP : un lot qui modifie plusieurs fichiers dont au moins un fermé ne peut
/// pas être garanti (pas d'écriture atomique de plusieurs fichiers) ; il est refusé en
/// entier.
pub fn plan_edits(
    files: &[FileEdits],
    targets: &[(inser_ui::workspace::FileKey, EditTarget)],
) -> Result<Vec<EditStep>, String> {
    if files.len() != targets.len() {
        return Err(malformed());
    }
    let mut steps = Vec::new();
    for (i, (fe, (file, target))) in files.iter().zip(targets).enumerate() {
        let name = crate::paths::base_name(&file.path);
        if targets[..i].iter().any(|(other, _)| crate::paths::same_file(other, file)) {
            return Err(tr_format!("“{name}” appears more than once in the edit", "« {name} » figure plusieurs fois dans la modification"));
        }
        match target {
            EditTarget::Open { text, version, view, dirty } => {
                let stale = || tr_format!(
                    "“{name}” changed since the language server prepared this edit",
                    "« {name} » a changé depuis que le serveur de langage a préparé cette modification"
                );
                match (view, fe.version) {
                    (ServerView::Behind, _) => return Err(stale()),
                    (ServerView::Current, Some(v)) if v != *version => {
                        return Err(tr_format!(
                            "“{name}” changed since the language server prepared this edit (version {v}, now {version})",
                            "« {name} » a changé depuis que le serveur de langage a préparé cette modification (version {v}, maintenant {version})"
                        ));
                    }
                    // Version d'un autre serveur, ou texte que le serveur n'a peut-être pas lu.
                    (ServerView::Unknown, Some(_)) => return Err(stale()),
                    (ServerView::Unknown, None) if *dirty => return Err(stale()),
                    _ => {}
                }
                check_rope_edits(name, text, &fe.edits)?;
                if !fe.edits.is_empty() {
                    steps.push(EditStep::Editor(i));
                }
            }
            EditTarget::Closed { in_root, busy } => {
                if fe.version.is_some() {
                    return Err(tr_format!(
                        "“{name}” is not open: its version cannot be checked",
                        "« {name} » n'est pas ouvert : sa version ne peut pas être vérifiée"
                    ));
                }
                if !in_root {
                    return Err(tr_format!("“{name}” is outside the workspace folders", "« {name} » est hors des dossiers du workspace"));
                }
                if *busy {
                    return Err(tr_format!(
                        "“{name}” is open in another editor or has unsaved changes",
                        "« {name} » est ouvert dans un autre éditeur ou a des modifications non enregistrées"
                    ));
                }
                if !fe.edits.is_empty() {
                    steps.push(EditStep::Disk(i));
                }
            }
        }
    }
    let closed: Vec<&str> = steps
        .iter()
        .filter_map(|s| match s {
            EditStep::Disk(i) => Some(crate::paths::base_name(&targets[*i].0.path)),
            EditStep::Editor(_) => None,
        })
        .collect();
    if !closed.is_empty() && steps.len() > 1 {
        let (n, names) = (steps.len(), closed.join(", "));
        return Err(tr_format!(
            "this edit changes {n} files, including files that are not open ({names}). Nothing was changed: open them, then try again",
            "cette modification touche {n} fichiers, dont des fichiers non ouverts ({names}). Rien n'a été modifié : ouvrez-les puis réessayez"
        ));
    }
    Ok(steps)
}

/// Ce que le serveur émetteur sait d'un document ouvert. `opened_here` : ouvert chez
/// lui ; `in_sync` : rien en attente et texte de l'éditeur identique à celui envoyé ;
/// `changed_since_request` : pour une demande du client (renommage, action de code),
/// l'état du document a-t-il changé depuis la requête (`None` : demande du serveur).
/// Un document synchronisé a pu changer pendant la requête (frappe envoyée par
/// `didChange` avant la réponse) : des éditions sans version y seraient périmées.
pub fn server_view(opened_here: bool, in_sync: bool, changed_since_request: Option<bool>) -> ServerView {
    if changed_since_request == Some(true) {
        ServerView::Behind
    } else if !opened_here {
        ServerView::Unknown
    } else if in_sync {
        ServerView::Current
    } else {
        ServerView::Behind
    }
}

/// Fichier fermé, juste avant son écriture : toujours fermé et sans modification en
/// attente, toujours sous la même racine montée, serveur émetteur toujours le même,
/// document d'origine inchangé. Le premier manquement fait renoncer, sans rien écrire.
pub fn closed_file_check(name: &str, busy: bool, same_root: bool, same_server: bool, origin_unchanged: bool) -> Result<(), String> {
    if busy || !origin_unchanged {
        return Err(changed_meanwhile(name));
    }
    if !same_root {
        return Err(tr_format!(
            "the workspace folder of “{name}” changed meanwhile. Nothing was changed",
            "le dossier du workspace de « {name} » a changé entre-temps. Rien n'a été modifié"
        ));
    }
    if !same_server {
        return Err(tr_format!(
            "the language server restarted before “{name}” was changed. Nothing was changed",
            "le serveur de langage a redémarré avant la modification de « {name} ». Rien n'a été modifié"
        ));
    }
    Ok(())
}

fn changed_meanwhile(name: &str) -> String {
    tr_format!("“{name}” changed meanwhile. Nothing was changed", "« {name} » a changé entre-temps. Rien n'a été modifié")
}

/// Issue de l'écriture conditionnelle d'un fichier fermé : un fichier par écriture.
pub fn save_result(name: &str, outcome: inser_core::backend::SaveOutcome) -> Result<usize, String> {
    use inser_core::backend::{DiskState, SaveOutcome};
    match outcome {
        SaveOutcome::Saved(_) => Ok(1),
        SaveOutcome::Conflict(DiskState::Missing) => Err(tr_format!(
            "“{name}” was deleted meanwhile. Nothing was changed",
            "« {name} » a été supprimé entre-temps. Rien n'a été modifié"
        )),
        SaveOutcome::Conflict(DiskState::Present(_)) => Err(changed_meanwhile(name)),
    }
}

/// Texte modifié d'un fichier fermé et version de disque attendue pour l'écrire :
/// empreinte des octets lus tels quels (fins de ligne comprises). `None` : rien ne
/// change. Calcul pur, fait hors du fil de l'interface.
pub fn closed_file_edit(
    name: &str,
    before: &str,
    edits: &[lsp_types::TextEdit],
) -> Result<Option<(String, inser_core::backend::DiskVersion)>, String> {
    let after = edited_text(name, before, edits)?;
    if after == before {
        return Ok(None);
    }
    Ok(Some((after, inser_core::backend::DiskVersion::of(before.as_bytes()))))
}

/// Mode de synchronisation : 0 aucun, 1 texte complet, 2 incrémental.
pub fn sync_kind(caps: &Value) -> u64 {
    match &caps["textDocumentSync"] {
        Value::Number(n) => n.as_u64().unwrap_or(0),
        Value::Object(o) => o.get("change").and_then(Value::as_u64).unwrap_or(0),
        _ => 0,
    }
}

/// `didSave` attendu, et avec le texte ?
pub fn save_kind(caps: &Value) -> Option<bool> {
    match &caps["textDocumentSync"]["save"] {
        Value::Bool(true) => Some(false),
        Value::Object(o) => Some(o.get("includeText").and_then(Value::as_bool).unwrap_or(false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emplacements_de_toutes_les_formes() {
        let range = json!({"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 5}});
        let one = json!({"uri": "file:///a.rs", "range": range});
        assert_eq!(locations(&one).len(), 1);
        assert_eq!(locations(&json!([one, one])).len(), 2);
        let link = json!([{"targetUri": "file:///b.rs", "targetRange": range,
            "targetSelectionRange": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 1}}}]);
        let found = locations(&link);
        assert_eq!(found[0].uri, "file:///b.rs");
        assert_eq!(found[0].range.start.line, 3);
        assert!(locations(&Value::Null).is_empty());
        assert!(locations(&json!([{"uri": "file:///x"}])).is_empty());
    }

    #[test]
    fn editions_d_un_workspace_edit() {
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "x"});
        let changes = workspace_edits(&json!({"changes": {"file:///a": [e]}})).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].edits[0].new_text, "x");
        assert_eq!(changes[0].version, None);
        let docs = workspace_edits(&json!({"documentChanges": [{"textDocument": {"uri": "file:///b", "version": 3}, "edits": [e, e]}]})).unwrap();
        assert_eq!(docs[0].uri, "file:///b");
        assert_eq!(docs[0].version, Some(3));
        assert_eq!(docs[0].edits.len(), 2);
        let null = workspace_edits(&json!({"documentChanges": [{"textDocument": {"uri": "file:///b", "version": null}, "edits": [e]}]})).unwrap();
        assert_eq!(null[0].version, None);
        assert!(workspace_edits(&json!({"documentChanges": [{"kind": "create", "uri": "file:///c"}]})).is_err());
        // Annotée : acceptée comme une édition simple.
        let annotated = json!({"range": e["range"], "newText": "y", "annotationId": "a"});
        assert_eq!(workspace_edits(&json!({"changes": {"file:///a": [annotated]}})).unwrap()[0].edits[0].new_text, "y");
        assert!(workspace_edits(&json!({})).unwrap().is_empty());
    }

    // --- Précontrôle des WorkspaceEdit ----------------------------------------------

    use gpui_kit::component::input::Rope;
    use inser_ui::workspace::FileKey;
    use lsp_types::{Position, Range, TextEdit};

    fn te(l1: u32, c1: u32, l2: u32, c2: u32, text: &str) -> TextEdit {
        TextEdit { range: Range::new(Position::new(l1, c1), Position::new(l2, c2)), new_text: text.into() }
    }

    fn fe(uri: &str, version: Option<i32>, edits: Vec<TextEdit>) -> FileEdits {
        FileEdits { uri: uri.into(), version, edits }
    }

    fn open(text: &str, version: i32, view: ServerView) -> EditTarget {
        EditTarget::Open { text: Rope::from(text), version, view, dirty: false }
    }

    fn closed() -> EditTarget {
        EditTarget::Closed { in_root: true, busy: false }
    }

    fn local(path: &str) -> FileKey {
        FileKey::local(path)
    }

    #[test]
    fn edits_mal_formes_refuses_en_entier() {
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "x"});
        // Le deuxième document est illisible : rien du lot n'est rendu.
        let bad = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///a", "version": 1}, "edits": [e]},
            {"textDocument": {"version": 2}, "edits": [e]},
        ]});
        assert!(workspace_edits(&bad).is_err());
        assert!(workspace_edits(&json!({"changes": {"file:///a": [{"range": e["range"]}]}})).is_err());
        assert!(workspace_edits(&json!({"changes": {"file:///a": "x"}})).is_err());
        assert!(workspace_edits(&json!({"documentChanges": [{"textDocument": {"uri": "file:///a", "version": "3"}, "edits": []}]})).is_err());
        assert!(workspace_edits(&Value::Null).is_err());
        let snippet = json!({"changes": {"file:///a": [{"range": e["range"], "snippet": {"kind": "snippet", "value": "$1"}}]}});
        assert_eq!(workspace_edits(&snippet).unwrap_err(), "snippet edits are unsupported");
        let twice = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///p/a.rs", "version": 1}, "edits": [e]},
            {"textDocument": {"uri": "file:///p/a.rs", "version": 1}, "edits": [e]},
        ]});
        assert_eq!(workspace_edits(&twice).unwrap_err(), "“a.rs” appears more than once in the edit");
    }

    #[test]
    fn edits_limites() {
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "x"});
        let many: serde_json::Map<String, Value> =
            (0..=MAX_EDIT_FILES).map(|i| (format!("file:///f{i}"), json!([e]))).collect();
        let err = workspace_edits(&json!({ "changes": many })).unwrap_err();
        assert!(err.starts_with("edit too large (501 files"), "{err}");
        let big = json!({"range": e["range"], "newText": "a".repeat(MAX_EDIT_BYTES + 1)});
        assert!(workspace_edits(&json!({"changes": {"file:///a": [big]}})).is_err());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let err = workspace_edits(&json!({ "changes": many })).unwrap_err();
            assert!(err.starts_with("modification trop volumineuse (501 fichiers"), "{err}");
        });
    }

    #[test]
    fn limites_controlees_avant_la_lecture() {
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "x"});
        // 50 000 fichiers distincts : refusé d'emblée, sans comparaison deux à deux.
        let many: serde_json::Map<String, Value> = (0..50_000).map(|i| (format!("file:///f{i}"), json!([e]))).collect();
        let started = std::time::Instant::now();
        let err = workspace_edits(&json!({ "changes": many })).unwrap_err();
        assert!(err.starts_with("edit too large (50000 files, 50000 changes"), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        let docs: Vec<Value> =
            (0..=MAX_EDIT_FILES).map(|i| json!({"textDocument": {"uri": format!("file:///d{i}"), "version": 1}, "edits": [e, e]})).collect();
        let err = workspace_edits(&json!({ "documentChanges": docs })).unwrap_err();
        assert!(err.starts_with("edit too large (501 files, 1002 changes"), "{err}");
        // Trop d'éditions dans un seul fichier, même mal formées : refusé avant lecture.
        let edits: Vec<Value> = (0..=MAX_TEXT_EDITS).map(|_| json!({})).collect();
        let err = workspace_edits(&json!({"changes": {"file:///a": edits}})).unwrap_err();
        assert!(err.starts_with("edit too large (1 files, 50001 changes"), "{err}");
        // Octets cumulés sur plusieurs fichiers.
        let half = json!({"range": e["range"], "newText": "a".repeat(MAX_EDIT_BYTES / 2 + 1)});
        let err = workspace_edits(&json!({"changes": {"file:///a": [half], "file:///b": [half]}})).unwrap_err();
        assert!(err.starts_with("edit too large (2 files, 2 changes"), "{err}");
        // Doublons détectés par ensemble, toujours refusés.
        let twice = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///p/x.rs", "version": null}, "edits": []},
            {"textDocument": {"uri": "file:///p/y.rs", "version": null}, "edits": []},
            {"textDocument": {"uri": "file:///p/x.rs", "version": null}, "edits": []},
        ]});
        assert_eq!(workspace_edits(&twice).unwrap_err(), "“x.rs” appears more than once in the edit");
    }

    #[test]
    fn meme_debut_l_ordre_de_la_liste_compte() {
        // Remplacement puis insertion au même début : l'insertion passerait d'abord et le
        // remplacement couperait « é » en deux. Refusé, sans panique.
        let replace_then_insert = [te(0, 0, 0, 1, "x"), te(0, 0, 0, 0, "é")];
        assert_eq!(edited_text("a.rs", "a", &replace_then_insert).unwrap_err(), "overlapping changes in “a.rs”");
        assert!(check_rope_edits("a.rs", &Rope::from("a"), &replace_then_insert).is_err());
        // Même cas en ASCII : il remplacerait le texte inséré au lieu de « a ».
        assert!(edited_text("a.rs", "ab", &[te(0, 0, 0, 1, "x"), te(0, 0, 0, 0, "y")]).is_err());
        // Insertion avant le remplacement : sûre, l'insertion reste devant.
        let insert_then_replace = [te(0, 0, 0, 0, "é"), te(0, 0, 0, 1, "x")];
        assert_eq!(edited_text("a.rs", "a", &insert_then_replace).unwrap(), "éx");
        assert!(check_rope_edits("a.rs", &Rope::from("a"), &insert_then_replace).is_ok());
        // Insertion à la fin d'un remplacement : pas de conflit, quel que soit l'ordre.
        assert_eq!(edited_text("a.rs", "ab", &[te(0, 0, 0, 1, "x"), te(0, 1, 0, 1, "!")]).unwrap(), "x!b");
        assert_eq!(edited_text("a.rs", "ab", &[te(0, 1, 0, 1, "!"), te(0, 0, 0, 1, "x")]).unwrap(), "x!b");
        // Insertions au même point : dans l'ordre de la liste.
        assert_eq!(edited_text("a.rs", "a", &[te(0, 0, 0, 0, "1"), te(0, 0, 0, 0, "2")]).unwrap(), "12a");
    }

    #[test]
    fn vue_du_serveur_et_requete_du_client() {
        // Demande du serveur : seul compte ce qu'il connaît.
        assert_eq!(server_view(true, true, None), ServerView::Current);
        assert_eq!(server_view(true, false, None), ServerView::Behind);
        assert_eq!(server_view(false, true, None), ServerView::Unknown);
        // Demande du client : document synchronisé mais modifié pendant la requête
        // (frappe envoyée avant la réponse) → périmé, même sans version.
        assert_eq!(server_view(true, true, Some(true)), ServerView::Behind);
        assert_eq!(server_view(false, true, Some(true)), ServerView::Behind);
        assert_eq!(server_view(true, true, Some(false)), ServerView::Current);
        let files = [fe("file:///p/a.rs", None, vec![te(0, 0, 0, 1, "x")]), fe("file:///p/b.rs", None, vec![te(0, 0, 0, 1, "y")])];
        let targets = [
            (local("/p/a.rs"), open("ab", 2, server_view(true, true, Some(false)))),
            (local("/p/b.rs"), open("cd", 3, server_view(true, true, Some(true)))),
        ];
        assert_eq!(plan_edits(&files, &targets).unwrap_err(), "“b.rs” changed since the language server prepared this edit");
    }

    #[test]
    fn fichier_ferme_controle_final_et_ecriture_conditionnelle() {
        use inser_core::backend::{DiskState, DiskVersion, SaveOutcome};
        assert!(closed_file_check("c.rs", false, true, true, true).is_ok());
        assert_eq!(closed_file_check("c.rs", true, true, true, true).unwrap_err(), "“c.rs” changed meanwhile. Nothing was changed");
        assert_eq!(closed_file_check("c.rs", false, true, true, false).unwrap_err(), "“c.rs” changed meanwhile. Nothing was changed");
        assert!(closed_file_check("c.rs", false, false, true, true).unwrap_err().contains("workspace folder"));
        assert!(closed_file_check("c.rs", false, true, false, true).unwrap_err().contains("restarted"));
        let v = DiskVersion::of(b"x");
        assert_eq!(save_result("c.rs", SaveOutcome::Saved(v)), Ok(1));
        assert_eq!(save_result("c.rs", SaveOutcome::Conflict(DiskState::Present(v))).unwrap_err(), "“c.rs” changed meanwhile. Nothing was changed");
        assert_eq!(save_result("c.rs", SaveOutcome::Conflict(DiskState::Missing)).unwrap_err(), "“c.rs” was deleted meanwhile. Nothing was changed");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(closed_file_check("c.rs", true, true, true, true).unwrap_err(), "« c.rs » a changé entre-temps. Rien n'a été modifié");
            assert_eq!(
                save_result("c.rs", SaveOutcome::Conflict(DiskState::Missing)).unwrap_err(),
                "« c.rs » a été supprimé entre-temps. Rien n'a été modifié"
            );
            assert!(closed_file_check("c.rs", false, false, true, true).unwrap_err().contains("dossier du workspace"));
            assert!(closed_file_check("c.rs", false, true, false, true).unwrap_err().contains("redémarré"));
        });
    }

    #[test]
    fn fichier_ferme_empreinte_des_octets_lus() {
        // Fins de ligne CRLF et BOM gardés ; l'empreinte attendue est celle des octets
        // lus, pas d'un texte normalisé.
        let before = "\u{feff}ab\r\ncd\r\n";
        let (after, base) = closed_file_edit("c.rs", before, &[te(1, 0, 1, 2, "XY")]).unwrap().unwrap();
        assert_eq!(after, "\u{feff}ab\r\nXY\r\n");
        assert_eq!(base, inser_core::backend::DiskVersion::of(before.as_bytes()));
        assert_ne!(base, inser_core::backend::DiskVersion::of("\u{feff}ab\ncd\n".as_bytes()));
        // Rien ne change : pas d'écriture.
        assert_eq!(closed_file_edit("c.rs", "ab", &[te(0, 0, 0, 1, "a")]).unwrap(), None);
        assert!(closed_file_edit("c.rs", "a", &[te(0, 0, 0, 1, "x"), te(0, 0, 0, 0, "é")]).is_err());
    }

    #[test]
    fn plages_impossibles() {
        let rope = Rope::from("ab\ncd");
        assert!(check_rope_edits("a.rs", &rope, &[te(0, 0, 0, 2, "x"), te(1, 0, 1, 1, "y")]).is_ok());
        // Fin du texte et fin de ligne débordante : admises (bornées).
        assert!(check_rope_edits("a.rs", &rope, &[te(2, 0, 2, 0, "\n")]).is_ok());
        assert!(check_rope_edits("a.rs", &rope, &[te(0, 0, 0, 99, "x")]).is_ok());
        assert_eq!(check_rope_edits("a.rs", &rope, &[te(1, 1, 0, 0, "x")]).unwrap_err(), "invalid range in “a.rs” (start after end)");
        assert_eq!(check_rope_edits("a.rs", &rope, &[te(9, 0, 9, 0, "x")]).unwrap_err(), "range beyond the end of “a.rs”");
        assert_eq!(
            check_rope_edits("a.rs", &rope, &[te(0, 0, 0, 2, "x"), te(0, 1, 1, 1, "y")]).unwrap_err(),
            "overlapping changes in “a.rs”"
        );
        // Insertions au même point, ou au bord d'une plage : pas de chevauchement.
        assert!(check_rope_edits("a.rs", &rope, &[te(0, 1, 0, 1, "x"), te(0, 1, 0, 1, "y"), te(0, 1, 0, 2, "z")]).is_ok());
        assert!(check_rope_edits("a.rs", &rope, &[te(0, 0, 0, 2, "x"), te(0, 1, 0, 1, "y")]).is_err());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(check_rope_edits("a.rs", &rope, &[te(1, 1, 0, 0, "x")]).unwrap_err(), "plage invalide dans « a.rs » (début après la fin)");
            assert_eq!(
                check_rope_edits("a.rs", &rope, &[te(0, 0, 0, 2, "x"), te(0, 1, 1, 1, "y")]).unwrap_err(),
                "éditions qui se chevauchent dans « a.rs »"
            );
        });
    }

    #[test]
    fn texte_d_un_fichier_ferme() {
        assert_eq!(edited_text("a.rs", "ab\r\ncd", &[te(1, 0, 1, 1, "X"), te(0, 2, 0, 2, "!")]).unwrap(), "ab!\r\nXd");
        assert_eq!(edited_text("a.rs", "é😀z", &[te(0, 3, 0, 4, "Z")]).unwrap(), "é😀Z");
        assert!(edited_text("a.rs", "ab", &[te(0, 0, 0, 2, "x"), te(0, 1, 0, 1, "y")]).is_err());
        assert!(edited_text("a.rs", "ab", &[te(5, 0, 5, 0, "x")]).is_err());
    }

    #[test]
    fn lot_de_documents_ouverts_valide() {
        let files = [fe("file:///p/a.rs", Some(4), vec![te(0, 0, 0, 1, "x")]), fe("file:///p/b.rs", None, vec![te(0, 0, 0, 0, "y")])];
        let targets = [
            (local("/p/a.rs"), open("ab", 4, ServerView::Current)),
            (local("/p/b.rs"), open("cd", 7, ServerView::Current)),
        ];
        assert_eq!(plan_edits(&files, &targets).unwrap(), vec![EditStep::Editor(0), EditStep::Editor(1)]);
        // Un document clair chez un autre serveur, sans version : accepté.
        let other = [(local("/p/a.rs"), open("ab", 4, ServerView::Current)), (local("/p/b.rs"), open("cd", 1, ServerView::Unknown))];
        assert!(plan_edits(&files, &other).is_ok());
        // Liste vide : rien à faire, pas une erreur.
        assert_eq!(plan_edits(&[fe("file:///p/a.rs", Some(4), vec![])], &targets[..1]).unwrap(), vec![]);
    }

    #[test]
    fn version_perimee_refuse_tout_le_lot() {
        let files = [fe("file:///p/a.rs", Some(4), vec![te(0, 0, 0, 1, "x")]), fe("file:///p/b.rs", Some(2), vec![te(0, 0, 0, 1, "y")])];
        // Le deuxième fichier n'a plus la version attendue : aucun pas n'est rendu.
        let targets = [(local("/p/a.rs"), open("ab", 4, ServerView::Current)), (local("/p/b.rs"), open("cd", 3, ServerView::Current))];
        assert_eq!(
            plan_edits(&files, &targets).unwrap_err(),
            "“b.rs” changed since the language server prepared this edit (version 2, now 3)"
        );
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(
                plan_edits(&files, &targets).unwrap_err(),
                "« b.rs » a changé depuis que le serveur de langage a préparé cette modification (version 2, maintenant 3)"
            );
        });
    }

    #[test]
    fn ancien_texte_refuse() {
        // Frappes pas encore envoyées : le serveur a calculé sur un ancien texte.
        let files = [fe("file:///p/a.rs", None, vec![te(0, 0, 0, 1, "x")])];
        let behind = [(local("/p/a.rs"), open("ab", 4, ServerView::Behind))];
        assert_eq!(plan_edits(&files, &behind).unwrap_err(), "“a.rs” changed since the language server prepared this edit");
        // Version d'un document que ce serveur ne connaît pas : invérifiable.
        let unknown = [(local("/p/a.rs"), open("ab", 4, ServerView::Unknown))];
        assert!(plan_edits(&[fe("file:///p/a.rs", Some(4), vec![te(0, 0, 0, 1, "x")])], &unknown).is_err());
        // Modifié sans être enregistré, chez un autre serveur : texte inconnu du serveur.
        let dirty = [(local("/p/a.rs"), EditTarget::Open { text: Rope::from("ab"), version: 4, view: ServerView::Unknown, dirty: true })];
        assert!(plan_edits(&files, &dirty).is_err());
    }

    #[test]
    fn deuxieme_fichier_en_echec_rien_d_applique() {
        // Plage impossible dans le deuxième fichier : le premier, valide, n'est pas retenu.
        let files = [fe("file:///p/a.rs", None, vec![te(0, 0, 0, 1, "x")]), fe("file:///p/b.rs", None, vec![te(8, 0, 8, 0, "y")])];
        let targets = [(local("/p/a.rs"), open("ab", 1, ServerView::Current)), (local("/p/b.rs"), open("cd", 1, ServerView::Current))];
        assert_eq!(plan_edits(&files, &targets).unwrap_err(), "range beyond the end of “b.rs”");
    }

    #[test]
    fn fichiers_homonymes() {
        let files = [fe("file:///p/a.rs", None, vec![te(0, 0, 0, 1, "x")]), fe("file:///P/A.RS", None, vec![te(0, 0, 0, 1, "y")])];
        // Même chemin sur deux machines : deux fichiers distincts.
        let two_machines = [
            (local("/p/a.rs"), open("ab", 1, ServerView::Current)),
            (FileKey { machine: "ssh:u@h:22".into(), path: "/p/a.rs".into() }, open("ab", 1, ServerView::Current)),
        ];
        assert_eq!(plan_edits(&files, &two_machines).unwrap().len(), 2);
        // Deux URI qui désignent le même fichier (casse Windows) : refusé, rien d'appliqué.
        let same = [
            (local("C:\\p\\a.rs"), open("ab", 1, ServerView::Current)),
            (local("c:/P/A.RS"), open("ab", 1, ServerView::Current)),
        ];
        let err = plan_edits(&files, &same).unwrap_err();
        assert!(err.contains("appears more than once"), "{err}");
    }

    #[test]
    fn fichiers_fermes() {
        let one = [fe("file:///p/c.rs", None, vec![te(0, 0, 0, 1, "x")])];
        assert_eq!(plan_edits(&one, &[(local("/p/c.rs"), closed())]).unwrap(), vec![EditStep::Disk(0)]);
        // Version donnée pour un fichier fermé, hors racine, ouvert ailleurs : refusé.
        assert!(plan_edits(&[fe("file:///p/c.rs", Some(1), vec![te(0, 0, 0, 1, "x")])], &[(local("/p/c.rs"), closed())]).is_err());
        assert!(plan_edits(&one, &[(local("/p/c.rs"), EditTarget::Closed { in_root: false, busy: false })]).is_err());
        assert!(plan_edits(&one, &[(local("/p/c.rs"), EditTarget::Closed { in_root: true, busy: true })]).is_err());
        // Plusieurs fichiers dont un fermé : transaction impossible à garantir, tout est refusé.
        let files = [fe("file:///p/a.rs", None, vec![te(0, 0, 0, 1, "x")]), fe("file:///p/c.rs", None, vec![te(0, 0, 0, 1, "y")])];
        let targets = [(local("/p/a.rs"), open("ab", 1, ServerView::Current)), (local("/p/c.rs"), closed())];
        assert_eq!(
            plan_edits(&files, &targets).unwrap_err(),
            "this edit changes 2 files, including files that are not open (c.rs). Nothing was changed: open them, then try again"
        );
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(
                plan_edits(&files, &targets).unwrap_err(),
                "cette modification touche 2 fichiers, dont des fichiers non ouverts (c.rs). Rien n'a été modifié : ouvrez-les puis réessayez"
            );
        });
        // Un fichier fermé sans édition ne compte pas.
        let empty = [fe("file:///p/a.rs", None, vec![te(0, 0, 0, 1, "x")]), fe("file:///p/c.rs", None, vec![])];
        assert_eq!(plan_edits(&empty, &targets).unwrap(), vec![EditStep::Editor(0)]);
    }

    #[test]
    fn capacites_de_synchronisation() {
        assert_eq!(sync_kind(&json!({"textDocumentSync": 2})), 2);
        assert_eq!(sync_kind(&json!({"textDocumentSync": {"change": 1, "save": true}})), 1);
        assert_eq!(sync_kind(&json!({})), 0);
        assert_eq!(save_kind(&json!({"textDocumentSync": {"save": true}})), Some(false));
        assert_eq!(save_kind(&json!({"textDocumentSync": {"save": {"includeText": true}}})), Some(true));
        assert_eq!(save_kind(&json!({"textDocumentSync": 2})), None);
    }
}
