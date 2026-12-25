//! Le LSP de l'application (lsp/client.ts + lsp/store.ts) : un serveur par famille de
//! langages ET par racine du workspace, démarré à la demande sur la machine de la racine,
//! et les documents ouverts synchronisés avec lui. Les modifications sont regroupées puis
//! envoyées en incrémental.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use gpui_kit::component::highlighter::{Diagnostic as EditorDiagnostic, DiagnosticSeverity};
use gpui_kit::component::input::{
    EditorState, GutterDecoration, GutterDecorationCollection, InputEdit, InputEditsEvent, Rope, RopeExt,
};
use gpui_kit::{AnyWindowHandle, App, AppContext, Context, Entity, EntityId, Global, Subscription, Task, WeakEntity};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::backend::SaveBase;
use inser_core::lsp::{LspEvent, StartOutcome};
use inser_ui::workspace::{FileKey, Folder, FolderId, FolderStatus, WorkspaceEvent, WorkspaceHandle};
use serde_json::{Value, json};

use crate::client::{
    Conn, EditStep, EditTarget, ServerView, closed_file_check, closed_file_edit, plan_edits, save_kind, save_result, server_view,
    sync_kind, workspace_edits,
};
use crate::languages::{lsp_language, server_programs};
use crate::paths::{path_to_uri, root_of, same_file, uri_to_path};
use crate::server_key::{doc_home, server_key};
use crate::state::{LspState, Problem, ServerStatus, Severity};
use crate::text::{
    content_changes, edits_to_editor, editor_position, map_offset, to_offset, to_position,
};

/// État d'un document (`LspStore::doc_stamp`) : identifiant, révision locale du texte,
/// version envoyée au serveur. Toute modification locale change la révision, qu'elle ait
/// été envoyée au serveur ou non.
pub(crate) type Stamp = (u64, u64, i32);

/// Révisions locales d'un document, suivies indépendamment de la synchronisation LSP :
/// le texte de l'éditeur change de révision à chaque modification ; le serveur ne
/// connaît une révision qu'une fois reçue (`didOpen`, `didChange`, `didSave` avec le
/// texte). Un serveur sans synchronisation (`textDocumentSync.change = 0`) reste donc
/// en retard après une frappe, même une fois les modifications en attente vidées.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Revisions {
    /// Révision du texte de l'éditeur.
    local: u64,
    /// Révision de `Doc::base`.
    base: u64,
    /// Dernière révision reçue par le serveur (`None` : jamais).
    server: Option<u64>,
}

impl Revisions {
    /// Le texte de l'éditeur vient de changer.
    pub(crate) fn edited(&mut self) {
        self.local += 1;
    }

    /// Modifications en attente reportées dans `base` ; `sent` : le serveur les a reçues.
    pub(crate) fn flushed(&mut self, sent: bool) {
        self.base = self.local;
        if sent {
            self.server = Some(self.local);
        }
    }

    /// Le serveur connaît-il le texte courant de l'éditeur ?
    pub(crate) fn server_current(&self) -> bool {
        self.server == Some(self.local)
    }

    /// `base` est-il le texte que le serveur connaît (positions de ses diagnostics) ?
    pub(crate) fn base_known(&self) -> bool {
        self.server == Some(self.base)
    }
}

/// Demande du client (renommage, action de code) : document d'où elle part et état de
/// chaque document ouvert au moment de la requête (`LspStore::edit_origin`). Les
/// éditions reçues ne valent que pour ces états.
#[derive(Clone, Debug)]
pub(crate) struct EditOrigin {
    pub file: FileKey,
    docs: HashMap<FileKey, Stamp>,
}

/// Délai de regroupement des modifications avant `didChange`.
const CHANGE_DELAY: Duration = Duration::from_millis(120);
/// Un serveur sans document ouvert s'arrête après ce délai.
const IDLE_STOP: Duration = Duration::from_secs(60);
/// Durée d'affichage d'un message bref de la barre d'état.
const NOTICE: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryStatus {
    Starting,
    Ready,
    Restarting,
    Missing,
    Failed,
}

/// Un serveur, démarré ou en cours de démarrage.
struct Entry {
    id: u64,
    family: String,
    folder_id: FolderId,
    status: EntryStatus,
    conn: Option<Rc<Conn>>,
    /// Événements arrivés avant la réponse de `lsp_start`.
    early: Vec<LspEvent>,
    idle: Option<Task<()>>,
    _events: Task<()>,
}

/// Délai avant de demander l'aide à la signature après une frappe.
const SIGNATURE_DELAY: Duration = Duration::from_millis(120);

/// Complétion proposée par le serveur, pour reconnaître son insertion par le menu de
/// l'éditeur : curseur sur le premier champ d'un snippet, éditions annexes (imports).
#[derive(Clone, Debug)]
pub(crate) struct Proposed {
    /// Début (octets) du texte remplacé, dans le texte de la requête.
    pub start: usize,
    /// Texte inséré.
    pub text: String,
    /// Premier champ du snippet, relatif à `start`.
    pub field: Option<Range<usize>>,
    /// Élément tel que reçu (pour `completionItem/resolve`).
    pub item: Value,
    /// Éditions annexes connues (positions LSP), `None` si à demander par `resolve`.
    pub additional: Option<Vec<lsp_types::TextEdit>>,
}

pub(crate) type ProposedList = Rc<std::cell::RefCell<Vec<Proposed>>>;

/// Aide à la signature d'une vue (lsp/extensions.ts : `signatureHelp`).
#[derive(Default)]
struct Signature {
    task: Option<Task<()>>,
    /// Aide affichée : son Markdown et la ligne du curseur.
    shown: Option<(String, usize)>,
}

/// Un éditeur ouvert sur le document.
struct View {
    editor: WeakEntity<EditorState>,
    window: AnyWindowHandle,
    /// Dernières complétions proposées à cette vue.
    proposed: ProposedList,
    /// Marques de la gouttière (diagnostics).
    gutter: Option<GutterDecorationCollection>,
    signature: Signature,
    _edits: Subscription,
}

/// Diagnostic placé dans le texte courant de l'éditeur (octets).
#[derive(Clone)]
struct Mark {
    range: Range<usize>,
    severity: Severity,
    message: String,
    source: Option<String>,
    code: Option<String>,
    /// Diagnostic tel que publié (rendu au serveur avec `codeAction`).
    raw: Value,
}

/// Document ouvert chez un serveur.
pub(crate) struct Doc {
    /// Identifiant unique : un document fermé puis rouvert n'est plus le même.
    id: u64,
    pub file: FileKey,
    pub uri: String,
    family: String,
    /// Racine du document (la plus profonde qui le contient), recalculée quand les racines
    /// changent (`rehome`).
    pub folder_id: FolderId,
    /// Serveur du document : famille et racine.
    pub key: String,
    language_id: String,
    /// Version envoyée en dernier.
    version: i32,
    /// Connexion (serveur et génération) qui a reçu `didOpen`.
    opened_for: Option<(u32, u32)>,
    /// Texte envoyé en dernier : celui que le serveur connaît si `rev.base_known()`.
    base: Rope,
    /// Révisions du texte : éditeur, `base`, serveur.
    rev: Revisions,
    /// Modifications pas encore envoyées, chacune suivie du texte qui en résulte.
    pending: Vec<(InputEdit, Rope)>,
    timer: Option<Task<()>>,
    views: Vec<View>,
    marks: Vec<Mark>,
}

impl Doc {
    /// Premier éditeur encore ouvert : c'est lui qui fait foi pour le texte.
    fn primary(&self) -> Option<(Entity<EditorState>, AnyWindowHandle)> {
        self.views.iter().find_map(|v| v.editor.upgrade().map(|e| (e, v.window)))
    }

    fn stamp(&self) -> Stamp {
        (self.id, self.rev.local, self.version)
    }

    /// Le serveur qui a ouvert le document a-t-il reçu exactement `text`, le texte
    /// courant de l'éditeur ? (rien en attente, dernière révision reçue)
    fn server_in_sync(&self, text: &Rope) -> bool {
        self.rev.server_current() && self.pending.is_empty() && self.base == *text
    }

    /// Ouverture chez la connexion `token` avec le texte de l'éditeur : rend les
    /// paramètres du `didOpen`. Le serveur connaît alors la révision courante.
    fn open_with(&mut self, text: Rope, token: (u32, u32)) -> Value {
        // Texte changé sans que nous l'ayons vu passer : nouvelle révision.
        if !self.pending.is_empty() || self.base != text {
            self.rev.edited();
        }
        self.base = text;
        self.pending.clear();
        self.rev.flushed(true);
        self.version += 1;
        self.opened_for = Some(token);
        json!({ "textDocument": {
            "uri": self.uri, "languageId": self.language_id, "version": self.version, "text": self.base.to_string(),
        }})
    }

    /// Ce que sait du document (texte courant `text`) la connexion `token`. `origin` :
    /// demande du client ; un document absent de l'instantané a été ouvert (ou rouvert)
    /// depuis la requête.
    fn view_for(&self, text: &Rope, token: (u32, u32), origin: Option<&EditOrigin>) -> ServerView {
        let changed = origin.map(|o| o.docs.get(&self.file) != Some(&self.stamp()));
        server_view(self.opened_for == Some(token), self.server_in_sync(text), changed)
    }

    /// Modifications de l'éditeur mises en attente d'envoi : nouvelle révision locale.
    fn push_edits(&mut self, edits: &[(InputEdit, Rope)]) {
        self.rev.edited();
        self.pending.extend(edits.iter().cloned());
    }

    /// Vide les modifications en attente dans `base` ; rend les paramètres du
    /// `didChange` à envoyer selon le mode de synchronisation `kind` (`None` : rien à
    /// envoyer, le serveur garde alors l'ancien texte).
    fn flush_pending(&mut self, kind: u64) -> Option<Value> {
        let after = self.pending.last()?.1.clone();
        let params = (kind != 0).then(|| {
            let changes = if kind == 1 {
                json!([{ "text": after.to_string() }])
            } else {
                serde_json::to_value(content_changes(&self.base, &self.pending)).unwrap_or_default()
            };
            self.version += 1;
            json!({ "textDocument": { "uri": self.uri, "version": self.version }, "contentChanges": changes })
        });
        self.base = after;
        self.pending.clear();
        // Sans synchronisation (`change = 0`), le serveur garde l'ancien texte.
        self.rev.flushed(params.is_some());
        params
    }
}

pub struct LspStore {
    pub state: LspState,
    entries: HashMap<String, Entry>,
    docs: HashMap<FileKey, Doc>,
    next_entry: u64,
    next_doc: u64,
    notice_task: Option<Task<()>>,
    /// Fichiers modifiés vus en dernier : un fichier qui en sort a été enregistré.
    dirty: Vec<FileKey>,
    /// Compteurs publiés dans le workspace.
    published: (usize, usize),
    /// Saisie du renommage en cours.
    pub(crate) rename_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

struct LspStoreHandle(Entity<LspStore>);

impl Global for LspStoreHandle {}

/// Le workspace, s'il est initialisé.
fn workspace(cx: &App) -> Option<Entity<inser_ui::workspace::Workspace>> {
    cx.has_global::<WorkspaceHandle>().then(|| WorkspaceHandle::get(cx))
}

fn folders(cx: &App) -> Vec<Folder> {
    workspace(cx).map(|w| w.read(cx).folders.clone()).unwrap_or_default()
}

fn mounted(folders: &[Folder], id: FolderId) -> bool {
    folders.iter().any(|f| f.id == id && f.status == FolderStatus::Mounted)
}

impl LspStore {
    /// Le LSP de l'application (créé par `inser_lsp::init`).
    pub fn global(cx: &App) -> Option<Entity<LspStore>> {
        cx.try_global::<LspStoreHandle>().map(|h| h.0.clone())
    }

    pub(crate) fn init_global(cx: &mut App) -> Entity<LspStore> {
        if let Some(store) = Self::global(cx) {
            return store;
        }
        let store = cx.new(Self::new);
        cx.set_global(LspStoreHandle(store.clone()));
        store
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let mut subscriptions = Vec::new();
        if let Some(ws) = workspace(cx) {
            subscriptions.push(cx.subscribe(&ws, |this, _, event: &WorkspaceEvent, cx| match event {
                WorkspaceEvent::FoldersChanged => this.folders_changed(cx),
                WorkspaceEvent::DirtyChanged => this.dirty_changed(cx),
                _ => {}
            }));
        }
        Self {
            state: LspState::default(),
            entries: HashMap::new(),
            docs: HashMap::new(),
            next_entry: 1,
            next_doc: 1,
            notice_task: None,
            dirty: Vec::new(),
            published: (0, 0),
            rename_subscription: None,
            _subscriptions: subscriptions,
        }
    }

    /// Message bref de la barre d'état, effacé après quelques secondes.
    pub fn flash(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.state.notice = Some(message.into());
        cx.notify();
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE).await;
            this.update(cx, |this, cx| {
                this.state.notice = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Erreur d'un serveur, gardée jusqu'à ce qu'on la ferme (`showError` de l'original).
    pub fn show_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.state.error = Some(message.into());
        cx.notify();
    }

    pub fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        if self.state.error.take().is_some() {
            cx.notify();
        }
    }

    /// Les compteurs du workspace (barre d'état de la coquille) suivent les problèmes.
    fn publish_counts(&mut self, cx: &mut Context<Self>) {
        let counts = (self.state.errors, self.state.warnings);
        cx.notify();
        if counts == self.published {
            return;
        }
        self.published = counts;
        if let Some(ws) = workspace(cx) {
            ws.update(cx, |ws, cx| ws.set_problems(counts, cx));
        }
    }

    fn set_server(&mut self, key: &str, status: Option<ServerStatus>, cx: &mut Context<Self>) {
        self.state.set_server(key, status);
        cx.notify();
    }

    fn set_problems(&mut self, file: &FileKey, key: &str, list: Vec<Problem>, cx: &mut Context<Self>) {
        if self.state.set_problems(file, key, list) {
            self.publish_counts(cx);
        }
    }

    fn clear_problems(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        self.state.clear_problems(key);
        self.publish_counts(cx);
    }

    // --- Documents -------------------------------------------------------------------

    /// Document ouvert pour `file`, à la casse près sous Windows.
    pub(crate) fn find_doc(&self, file: &FileKey) -> Option<&Doc> {
        self.docs.get(file).or_else(|| self.docs.values().find(|d| same_file(&d.file, file)))
    }

    fn doc_key(&self, file: &FileKey) -> Option<FileKey> {
        self.find_doc(file).map(|d| d.file.clone())
    }

    /// Clé du document ouvert pour `file` s'il y en a un, sinon `file`.
    pub(crate) fn open_key_for(&self, file: FileKey) -> FileKey {
        self.doc_key(&file).unwrap_or(file)
    }

    /// Fichier d'une URI reçue du serveur : un chemin de SA machine.
    pub(crate) fn file_of_uri(&self, machine: &str, uri: &str) -> Option<FileKey> {
        let path = uri_to_path(uri)?;
        Some(self.open_key_for(FileKey { machine: machine.to_string(), path }))
    }

    /// État du document : une réponse obtenue pour un autre état est périmée
    /// (`doc.version` de l'original, modifications locales comprises même si le serveur
    /// ne les a pas reçues, et même document).
    pub(crate) fn doc_stamp(&self, file: &FileKey) -> Option<Stamp> {
        Some(self.find_doc(file)?.stamp())
    }

    /// Le serveur du document l'a-t-il ouvert et reçu dans son état courant ? Sinon ses
    /// éditions porteraient sur un texte plus ancien.
    pub(crate) fn server_current(&self, file: &FileKey) -> bool {
        let Some(file) = self.doc_key(file) else { return false };
        self.synced_conn(&file).is_some() && self.docs.get(&file).is_some_and(|d| d.rev.server_current())
    }

    /// Instantané pris au moment d'une requête du client partie de `file` (après
    /// `context`, qui envoie ses frappes en attente).
    pub(crate) fn edit_origin(&self, file: &FileKey) -> EditOrigin {
        EditOrigin {
            file: self.open_key_for(file.clone()),
            docs: self.docs.iter().map(|(k, d)| (k.clone(), d.stamp())).collect(),
        }
    }

    /// Vérifier aussi l'origine si l'action ne touche qu'un autre fichier ou lance
    /// seulement une commande. Avec `change = 0`, une révision locale stable peut
    /// déjà être inconnue du serveur au départ de la requête.
    pub(crate) fn origin_current(&self, origin: &EditOrigin, conn: &Rc<Conn>, cx: &App) -> bool {
        let Some(doc) = self.docs.get(&origin.file) else { return false };
        let Some((editor, _)) = doc.primary() else { return false };
        self.conn_current(conn, conn.token())
            && doc.view_for(editor.read(cx).text(), conn.token(), Some(origin)) == ServerView::Current
    }

    /// Envoie les frappes en attente de tous les documents (avant une commande du
    /// serveur qui peut lire n'importe lequel).
    pub(crate) fn flush_all(&mut self) {
        let files: Vec<FileKey> = self.docs.keys().cloned().collect();
        for file in files {
            self.flush_doc(&file);
        }
    }

    pub(crate) fn primary_editor(&self, file: &FileKey) -> Option<(Entity<EditorState>, AnyWindowHandle)> {
        self.find_doc(file)?.primary()
    }

    fn conn_for(&self, key: &str) -> Option<Rc<Conn>> {
        let entry = self.entries.get(key)?;
        if entry.status == EntryStatus::Ready { entry.conn.clone() } else { None }
    }

    /// Connexion qui connaît ce document dans son état courant.
    pub(crate) fn synced_conn(&self, file: &FileKey) -> Option<Rc<Conn>> {
        let doc = self.docs.get(file)?;
        let conn = self.conn_for(&doc.key)?;
        (doc.opened_for == Some(conn.token())).then_some(conn)
    }

    /// Document synchronisé (modifications en attente envoyées) et sa connexion : de quoi
    /// faire une requête de position.
    pub(crate) fn context(&mut self, file: &FileKey) -> Option<(Rc<Conn>, String)> {
        let file = self.doc_key(file)?;
        self.flush_doc(&file);
        let conn = self.synced_conn(&file)?;
        Some((conn, self.docs.get(&file)?.uri.clone()))
    }

    /// Un éditeur de code s'ouvre sur `file` : document créé (ou vue ajoutée), serveur
    /// démarré au besoin, fournisseurs branchés.
    pub(crate) fn attach(
        &mut self,
        editor: Entity<EditorState>,
        file: FileKey,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(language) = lsp_language(&file.path) else { return };
        let proposed = crate::providers::install(&editor, &file, cx.entity().downgrade(), cx);
        let view = View {
            editor: editor.downgrade(),
            window,
            proposed,
            gutter: None,
            signature: Signature::default(),
            _edits: {
                let file = file.clone();
                cx.subscribe(&editor, move |this, editor, event: &InputEditsEvent, cx| {
                    this.on_edits(&file, &editor, event, cx)
                })
            },
        };
        if let Some(doc) = self.docs.get_mut(&file) {
            doc.views.retain(|v| v.editor.upgrade().is_some());
            doc.views.push(view);
            self.push_marks(&file, cx);
            return;
        }
        // Le serveur est celui de la racine du fichier, sur sa machine ; un fichier hors de
        // toute racine n'en a pas.
        let all = folders(cx);
        let Some(folder) = root_of(&file, &all) else { return };
        let text = editor.read(cx).text().clone();
        let id = self.next_doc;
        self.next_doc += 1;
        let doc = Doc {
            id,
            uri: path_to_uri(&file.path),
            family: language.key.to_string(),
            folder_id: folder.id,
            key: server_key(language.key, folder.id),
            language_id: language.language_id.to_string(),
            version: 0,
            opened_for: None,
            base: text,
            rev: Revisions::default(),
            pending: Vec::new(),
            timer: None,
            views: vec![view],
            marks: Vec::new(),
            file: file.clone(),
        };
        let (family, folder_id) = (doc.family.clone(), doc.folder_id);
        self.docs.insert(file, doc);
        // Racine pas encore montée : le document s'ouvrira chez son serveur au montage.
        if folder.status == FolderStatus::Mounted {
            self.ensure_server(&family, folder_id, cx);
        }
    }

    /// Le dernier éditeur de `file` s'est fermé.
    pub(crate) fn detach(&mut self, file: &FileKey, cx: &mut Context<Self>) {
        let Some(file) = self.doc_key(file) else { return };
        if let Some(conn) = self.synced_conn(&file) {
            let uri = self.docs[&file].uri.clone();
            conn.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri } }));
        }
        let Some(doc) = self.docs.remove(&file) else { return };
        self.set_problems(&file, &doc.key, vec![], cx);
        self.schedule_idle_stop(&doc.key, cx);
    }

    fn open_doc(&mut self, file: &FileKey, conn: &Rc<Conn>, cx: &mut Context<Self>) {
        let Some((editor, _)) = self.docs.get(file).and_then(Doc::primary) else { return };
        let text = editor.read(cx).text().clone();
        let Some(doc) = self.docs.get_mut(file) else { return };
        doc.timer = None;
        let params = doc.open_with(text, conn.token());
        conn.notify("textDocument/didOpen", params);
    }

    /// Ouvre chez leur serveur prêt les documents de `key` qui ne le sont pas.
    fn open_docs_for(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.conn_for(key) else { return };
        let files: Vec<FileKey> =
            self.docs.values().filter(|d| d.key == key && d.opened_for.is_none()).map(|d| d.file.clone()).collect();
        for file in files {
            self.open_doc(&file, &conn, cx);
        }
    }

    /// Envoie tout de suite les modifications en attente (avant une requête).
    pub(crate) fn flush_doc(&mut self, file: &FileKey) {
        let conn = self.synced_conn(file);
        let Some(doc) = self.docs.get_mut(file) else { return };
        doc.timer = None;
        let Some(conn) = conn else { return };
        let kind = sync_kind(&conn.caps.borrow());
        if let Some(params) = doc.flush_pending(kind) {
            conn.notify("textDocument/didChange", params);
        }
    }

    fn on_edits(&mut self, file: &FileKey, editor: &Entity<EditorState>, event: &InputEditsEvent, cx: &mut Context<Self>) {
        let edits = event.edits();
        let accepted = self.completion_accepted(file, editor, edits, cx);
        if !accepted {
            self.signature_after_edit(file, editor, edits, cx);
        }
        let editor = editor.entity_id();
        let synced = self.synced_conn(file);
        let Some(doc) = self.docs.get_mut(file) else { return };
        // Plusieurs vues du même fichier : seule la première fait foi.
        if doc.primary().map(|(e, _)| e.entity_id()) != Some(editor) || edits.is_empty() {
            return;
        }
        // Les diagnostics suivent le texte : l'éditeur les efface à chaque modification.
        for (edit, _) in edits {
            for mark in &mut doc.marks {
                let start = map_offset(mark.range.start, edit, true);
                let end = map_offset(mark.range.end, edit, false);
                mark.range = start.min(end)..end.max(start);
            }
        }
        let last = edits[edits.len() - 1].1.clone();
        match synced {
            None => {
                // Révision locale, sans serveur pour la recevoir.
                doc.rev.edited();
                doc.base = last;
                doc.pending.clear();
                doc.rev.flushed(false);
            }
            Some(conn) => {
                let expected = doc.pending.last().map_or(doc.base.len(), |(_, r)| r.len());
                let (first, after) = &edits[0];
                let before = (after.len() + first.old_end_byte).checked_sub(first.new_end_byte);
                if before != Some(expected) {
                    // Une modification nous a échappé : on renvoie le texte complet (si le
                    // serveur accepte les `didChange`).
                    doc.rev.edited();
                    doc.base = last;
                    doc.pending.clear();
                    doc.timer = None;
                    let sent = sync_kind(&conn.caps.borrow()) != 0;
                    if sent {
                        doc.version += 1;
                        conn.notify(
                            "textDocument/didChange",
                            json!({ "textDocument": { "uri": doc.uri, "version": doc.version },
                                    "contentChanges": [{ "text": doc.base.to_string() }] }),
                        );
                    }
                    doc.rev.flushed(sent);
                } else {
                    doc.push_edits(edits);
                    let file = file.clone();
                    doc.timer = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(CHANGE_DELAY).await;
                        this.update(cx, |this, _| this.flush_doc(&file)).ok();
                    }));
                }
            }
        }
        self.push_marks(file, cx);
    }

    fn doc_saved(&mut self, file: &FileKey) {
        self.flush_doc(file);
        let Some(conn) = self.synced_conn(file) else { return };
        let Some(include_text) = save_kind(&conn.caps.borrow()) else { return };
        let Some(doc) = self.docs.get_mut(file) else { return };
        let mut params = json!({ "textDocument": { "uri": doc.uri } });
        if include_text {
            params["text"] = json!(doc.base.to_string());
            // Le serveur reçoit `base` (modifications en attente vidées ci-dessus).
            if doc.pending.is_empty() {
                doc.rev.flushed(true);
            }
        }
        conn.notify("textDocument/didSave", params);
    }

    fn dirty_changed(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = workspace(cx) else { return };
        let now = ws.read(cx).dirty.clone();
        let saved: Vec<FileKey> = self.dirty.iter().filter(|f| !now.contains(f)).cloned().collect();
        self.dirty = now;
        for file in saved {
            if let Some(file) = self.doc_key(&file) {
                self.doc_saved(&file);
            }
        }
    }

    // --- Diagnostics dans l'éditeur ---------------------------------------------------

    /// Pose les diagnostics du document dans chacune de ses vues, et leurs marques dans
    /// la gouttière (`lintGutter` de l'original).
    fn push_marks(&mut self, file: &FileKey, cx: &mut App) {
        // Hors rendu, la dernière fenêtre peinte peut être celle des agents.
        let t = *inser_ui::InserTheme::get(cx).of(inser_ui::appearance::Surface::Editor);
        let Some(doc) = self.docs.get_mut(file) else { return };
        let mut gutter: Vec<(Severity, Range<usize>)> = doc.marks.iter().map(|m| (m.severity, m.range.clone())).collect();
        // Les plus graves se peignent par-dessus.
        gutter.sort_by_key(|g| std::cmp::Reverse(g.0));
        for view in &mut doc.views {
            let Some(editor) = view.editor.upgrade() else { continue };
            let marks = doc.marks.clone();
            let len = editor.read(cx).text().len();
            let decorations: Vec<GutterDecoration> = gutter
                .iter()
                .filter(|(_, r)| r.end <= len)
                .map(|(severity, range)| {
                    let color = match severity {
                        Severity::Error => t.diag_error,
                        Severity::Warning => t.diag_warning,
                        Severity::Info => t.diag_info,
                        Severity::Hint => t.diag_hint,
                    };
                    GutterDecoration::new(range.clone()).with_color(color.into())
                })
                .collect();
            match &view.gutter {
                Some(collection) => collection.set(decorations, cx),
                None => {
                    view.gutter =
                        Some(editor.update(cx, |state, cx| state.create_gutter_decorations_collection(decorations, cx)));
                }
            }
            editor.update(cx, |state, cx| {
                let text = state.text().clone();
                let Some(set) = state.diagnostics_mut() else { return };
                set.reset(&text);
                for m in marks.iter().filter(|m| m.range.end <= text.len()) {
                    let severity = match m.severity {
                        Severity::Error => DiagnosticSeverity::Error,
                        Severity::Warning => DiagnosticSeverity::Warning,
                        Severity::Info => DiagnosticSeverity::Info,
                        Severity::Hint => DiagnosticSeverity::Hint,
                    };
                    let mut d = EditorDiagnostic::new(
                        editor_position(&text, m.range.start)..editor_position(&text, m.range.end),
                        m.message.clone(),
                    )
                    .with_severity(severity);
                    if let Some(source) = &m.source {
                        d = d.with_source(source.clone());
                    }
                    if let Some(code) = &m.code {
                        d = d.with_code(code.clone());
                    }
                    set.push(d);
                }
                cx.notify();
            });
        }
    }

    /// Efface les diagnostics de `file` dans toutes ses vues.
    fn clear_lint(&mut self, file: &FileKey, cx: &mut App) {
        if let Some(doc) = self.docs.get_mut(file) {
            doc.marks.clear();
        }
        self.push_marks(file, cx);
    }

    /// Diagnostics publiés couvrant la plage `range` (octets du texte courant), pour `codeAction`.
    pub(crate) fn diagnostics_in(&self, file: &FileKey, range: &Range<usize>) -> Vec<Value> {
        let Some(doc) = self.find_doc(file) else { return vec![] };
        doc.marks
            .iter()
            .filter(|m| m.range.start <= range.end && m.range.end >= range.start)
            .map(|m| m.raw.clone())
            .collect()
    }

    fn on_diagnostics(&mut self, conn: &Rc<Conn>, params: &Value, cx: &mut Context<Self>) {
        let Some(path) = params["uri"].as_str().and_then(uri_to_path) else { return };
        let Some(list) = params["diagnostics"].as_array() else { return };
        // L'URI désigne un fichier de la machine du serveur.
        let file = FileKey { machine: conn.machine.clone(), path };
        // Racines imbriquées : un fichier d'une autre racine relève du serveur de celle-ci.
        let all = folders(cx);
        if root_of(&file, &all).is_some_and(|owner| owner.id != conn.folder_id) {
            return;
        }
        let doc_file = self.doc_key(&file);
        // Diagnostics d'une version dépassée : une publication plus récente suivra.
        if let (Some(f), Some(version)) = (&doc_file, params["version"].as_i64())
            && version < i64::from(self.docs[f].version) {
                return;
            }
        let field = |d: &Value, name: &str| match &d[name] {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        let pos = |v: &Value| (v["line"].as_u64().unwrap_or(0) as u32, v["character"].as_u64().unwrap_or(0) as u32);
        let problems: Vec<Problem> = list
            .iter()
            .map(|d| {
                let (line, col) = pos(&d["range"]["start"]);
                let (end_line, end_col) = pos(&d["range"]["end"]);
                Problem {
                    severity: Severity::from_lsp(d["severity"].as_u64()),
                    message: d["message"].as_str().unwrap_or("").to_string(),
                    source: field(d, "source"),
                    code: field(d, "code"),
                    line: line + 1,
                    col: col + 1,
                    end_line: end_line + 1,
                    end_col: end_col + 1,
                }
            })
            .collect();
        self.set_problems(doc_file.as_ref().unwrap_or(&file), &conn.key, problems.clone(), cx);
        let Some(doc_file) = doc_file else { return };
        let Some(doc) = self.docs.get_mut(&doc_file) else { return };
        if doc.opened_for != Some(conn.token()) {
            return;
        }
        // Serveur sans synchronisation, en retard sur `base` : ses positions portent sur un
        // texte que nous n'avons plus. Pas de marques mal placées dans l'éditeur (la liste
        // des problèmes reste).
        if !doc.rev.base_known() {
            doc.marks.clear();
            self.push_marks(&doc_file, cx);
            return;
        }
        // Positions relatives au texte connu du serveur, puis reportées sur les frappes pas
        // encore envoyées.
        let current_len = doc.pending.last().map_or(doc.base.len(), |(_, r)| r.len());
        let range_of = |d: &Value| -> Option<lsp_types::Range> { serde_json::from_value(d["range"].clone()).ok() };
        doc.marks = list
            .iter()
            .zip(problems)
            .filter_map(|(raw, p)| {
                let range = range_of(raw)?;
                let mut from = to_offset(&doc.base, range.start);
                let mut to = to_offset(&doc.base, range.end);
                for (edit, _) in &doc.pending {
                    from = map_offset(from, edit, true);
                    to = map_offset(to, edit, false);
                }
                let from = from.min(current_len);
                let to = to.max(from).min(current_len);
                Some(Mark {
                    range: from..to,
                    severity: p.severity,
                    message: p.message,
                    source: p.source,
                    code: p.code,
                    raw: raw.clone(),
                })
            })
            .collect();
        self.push_marks(&doc_file, cx);
    }

    // --- Serveurs --------------------------------------------------------------------

    /// Serveur de la famille `family` pour la racine `folder_id`, démarré au besoin sur la
    /// machine de celle-ci. Prêt, il reçoit les documents qui l'attendent.
    fn ensure_server(&mut self, family: &str, folder_id: FolderId, cx: &mut Context<Self>) {
        let key = server_key(family, folder_id);
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.idle = None;
            self.open_docs_for(&key, cx);
            return;
        }
        let all = folders(cx);
        let Some(folder) = all.iter().find(|f| f.id == folder_id && f.status == FolderStatus::Mounted) else {
            return;
        };
        let (machine, root) = (folder.root.machine.clone(), folder.root.path.clone());
        let id = self.next_entry;
        self.next_entry += 1;
        let (sink, mut events) = inser_ui::core::sink_channel::<LspEvent>();
        let events = cx.spawn({
            let key = key.clone();
            async move |this, cx| {
                while let Some(event) = events.next().await {
                    if this.update(cx, |this, cx| this.on_event(&key, id, event, cx)).is_err() {
                        break;
                    }
                }
            }
        });
        self.entries.insert(
            key.clone(),
            Entry {
                id,
                family: family.to_string(),
                folder_id,
                status: EntryStatus::Starting,
                conn: None,
                early: Vec::new(),
                idle: None,
                _events: events,
            },
        );
        self.set_server(&key, Some(ServerStatus::Starting), cx);
        let family = family.to_string();
        let start = inser_ui::core::run(cx, {
            let (machine, family) = (machine.clone(), family.clone());
            move |core| async move {
                inser_core::commands::lsp_start(&core.app, machine, root, family, sink)
                    .await
                    .map_err(|e| e.to_string())
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = start.await;
            this.update(cx, |this, cx| this.on_started(&key, id, machine, outcome, cx)).ok();
        })
        .detach();
    }

    fn on_started(
        &mut self,
        key: &str,
        id: u64,
        machine: String,
        outcome: Result<StartOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        let current = self.entries.get(key).is_some_and(|e| e.id == id);
        if !current {
            if let Ok(StartOutcome::Ready { server, .. }) = outcome {
                stop_server(server, cx);
            }
            return;
        }
        let Some(entry) = self.entries.get(key) else { return };
        let (folder_id, family) = (entry.folder_id, entry.family.clone());
        let (status, server_status) = match outcome {
            Ok(StartOutcome::Ready { server, generation, name, capabilities }) => {
                let conn =
                    Conn::new(key.to_string(), folder_id, machine, server, generation, name.clone(), capabilities, cx);
                let early = match self.entries.get_mut(key) {
                    Some(entry) => {
                        entry.conn = Some(conn.clone());
                        entry.status = EntryStatus::Ready;
                        std::mem::take(&mut entry.early)
                    }
                    None => vec![],
                };
                self.set_server(key, Some(ServerStatus::Ready { name }), cx);
                for event in early {
                    self.handle_event(&conn, event, cx);
                }
                self.open_docs_for(key, cx);
                return;
            }
            Ok(StartOutcome::Missing { programs }) => (EntryStatus::Missing, Some(ServerStatus::Missing { programs })),
            Ok(StartOutcome::Failed { name, message }) => {
                (EntryStatus::Failed, Some(ServerStatus::Failed { name, message }))
            }
            Ok(StartOutcome::Unsupported) => (EntryStatus::Missing, None),
            Err(message) => {
                let name = server_programs(&family).first().map_or(family.clone(), |p| p.to_string());
                (EntryStatus::Failed, Some(ServerStatus::Failed { name, message }))
            }
        };
        if let Some(entry) = self.entries.get_mut(key) {
            entry.status = status;
        }
        self.set_server(key, server_status, cx);
    }

    fn on_event(&mut self, key: &str, id: u64, event: LspEvent, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get_mut(key).filter(|e| e.id == id) else { return };
        match entry.conn.clone() {
            Some(conn) => self.handle_event(&conn, event, cx),
            None => entry.early.push(event),
        }
    }

    fn handle_event(&mut self, conn: &Rc<Conn>, event: LspEvent, cx: &mut Context<Self>) {
        let same = self.entries.get(&conn.key).and_then(|e| e.conn.as_ref()).is_some_and(|c| Rc::ptr_eq(c, conn));
        if !same {
            return;
        }
        match event {
            LspEvent::Message { generation, message, .. } => {
                if generation == conn.generation.get() {
                    self.handle_message(conn, message, cx);
                }
            }
            LspEvent::Ready { generation, capabilities, .. } => {
                conn.reject_all(tr("server restarted", "serveur relancé"));
                conn.generation.set(generation);
                *conn.caps.borrow_mut() = capabilities;
                if let Some(entry) = self.entries.get_mut(&conn.key) {
                    entry.status = EntryStatus::Ready;
                }
                for doc in self.docs.values_mut().filter(|d| d.key == conn.key) {
                    doc.opened_for = None;
                }
                self.set_server(&conn.key, Some(ServerStatus::Ready { name: conn.name.clone() }), cx);
                self.open_docs_for(&conn.key, cx);
            }
            LspEvent::Crashed { message, restarting, .. } => {
                conn.reject_all(tr("server stopped", "serveur arrêté"));
                let files: Vec<FileKey> =
                    self.docs.values().filter(|d| d.key == conn.key).map(|d| d.file.clone()).collect();
                for file in files {
                    if let Some(doc) = self.docs.get_mut(&file) {
                        doc.opened_for = None;
                    }
                    self.clear_lint(&file, cx);
                }
                self.clear_problems(Some(&conn.key), cx);
                let name = conn.name.clone();
                let Some(entry) = self.entries.get_mut(&conn.key) else { return };
                let status = if restarting {
                    entry.status = EntryStatus::Restarting;
                    ServerStatus::Restarting { name, message }
                } else {
                    entry.status = EntryStatus::Failed;
                    entry.conn = None;
                    ServerStatus::Failed { name, message }
                };
                self.set_server(&conn.key, Some(status), cx);
            }
        }
    }

    fn handle_message(&mut self, conn: &Rc<Conn>, message: Value, cx: &mut Context<Self>) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            conn.resolve(&message);
            return;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        if let Some(id) = message.get("id").filter(|id| !id.is_null()).cloned() {
            self.on_server_request(conn, id, method, params, cx);
            return;
        }
        match method {
            "textDocument/publishDiagnostics" => self.on_diagnostics(conn, &params, cx),
            "window/showMessage" if params["type"].as_u64() == Some(1) => {
                let text = params["message"].as_str().unwrap_or("").to_string();
                self.show_error(tr_format!("{}: {text}", "{} : {text}", conn.name), cx);
            }
            _ => {}
        }
    }

    /// Requête venue du serveur : seule `workspace/applyEdit` est prise en charge.
    fn on_server_request(&mut self, conn: &Rc<Conn>, id: Value, method: &str, params: Value, cx: &mut Context<Self>) {
        if method != "workspace/applyEdit" {
            conn.send(json!({ "id": id, "error": { "code": -32601, "message": format!("méthode non prise en charge : {method}") } }));
            return;
        }
        // Demande du serveur lui-même : comptent les versions et ce qu'il sait du texte.
        let task = self.apply_workspace_edit(params["edit"].clone(), conn, None, cx);
        let token = conn.token();
        let conn = conn.clone();
        cx.spawn(async move |_, _| {
            let result = match task.await {
                Ok(_) => json!({ "applied": true }),
                Err(reason) => json!({ "applied": false, "failureReason": reason }),
            };
            if conn.token() == token {
                conn.send(json!({ "id": id, "result": result }));
            }
        })
        .detach();
    }

    fn schedule_idle_stop(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.docs.values().any(|d| d.key == key) {
            return;
        }
        let Some(entry) = self.entries.get_mut(key) else { return };
        if matches!(entry.status, EntryStatus::Missing | EntryStatus::Failed) {
            return;
        }
        let (key, id) = (key.to_string(), entry.id);
        entry.idle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(IDLE_STOP).await;
            this.update(cx, |this, cx| {
                let current = this.entries.get(&key).is_some_and(|e| e.id == id);
                if current && !this.docs.values().any(|d| d.key == key) {
                    this.stop_entry(&key, tr("server stopped", "serveur arrêté"), cx);
                }
            })
            .ok();
        }));
    }

    /// Arrête un serveur : ses documents ne sont plus synchronisés, ses problèmes sont retirés.
    fn stop_entry(&mut self, key: &str, reason: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.remove(key) else { return };
        if let Some(conn) = entry.conn {
            conn.reject_all(reason);
            stop_server(conn.server, cx);
        }
        self.set_server(key, None, cx);
        self.clear_problems(Some(key), cx);
    }

    /// Arrête les serveurs (tous, ou ceux de `keys`) puis rouvre les documents : commande
    /// « Redémarrer », ou reprise après une reconnexion.
    pub fn restart_servers(&mut self, keys: Option<Vec<String>>, cx: &mut Context<Self>) {
        let wanted = |key: &str| keys.as_ref().is_none_or(|k| k.iter().any(|x| x == key));
        let stopped: Vec<String> = self.entries.keys().filter(|k| wanted(k)).cloned().collect();
        for key in stopped {
            self.stop_entry(&key, tr("server restarted", "serveur redémarré"), cx);
        }
        let files: Vec<FileKey> = self.docs.values().filter(|d| wanted(&d.key)).map(|d| d.file.clone()).collect();
        for file in &files {
            if let Some(doc) = self.docs.get_mut(file) {
                doc.opened_for = None;
            }
            self.clear_lint(file, cx);
            self.rehome(file, cx);
        }
        self.reopen_waiting(cx);
    }

    /// Recalcule la racine (et donc le serveur) d'un document d'après les racines du moment.
    /// Un document qui change de serveur est fermé chez l'ancien et attend le nouveau.
    fn rehome(&mut self, file: &FileKey, cx: &mut Context<Self>) -> bool {
        let all = folders(cx);
        let Some(doc) = self.docs.get(file) else { return false };
        let Some(home) = doc_home(&doc.family, file, &all) else { return false };
        if home.key == doc.key {
            return false;
        }
        if let Some(conn) = self.synced_conn(file) {
            conn.notify("textDocument/didClose", json!({ "textDocument": { "uri": doc.uri } }));
        }
        let Some(doc) = self.docs.get_mut(file) else { return false };
        let before = std::mem::replace(&mut doc.key, home.key);
        doc.folder_id = home.folder_id;
        doc.timer = None;
        doc.opened_for = None;
        doc.pending.clear();
        self.set_problems(file, &before, vec![], cx);
        self.clear_lint(file, cx);
        self.schedule_idle_stop(&before, cx);
        true
    }

    /// Documents en attente de serveur dont la racine est montée : rouverts.
    fn reopen_waiting(&mut self, cx: &mut Context<Self>) {
        let all = folders(cx);
        let wanted: BTreeSet<(String, FolderId)> = self
            .docs
            .values()
            .filter(|d| d.opened_for.is_none() && mounted(&all, d.folder_id))
            .map(|d| (d.family.clone(), d.folder_id))
            .collect();
        for (family, folder_id) in wanted {
            self.ensure_server(&family, folder_id, cx);
        }
    }

    /// Racines changées : serveurs des racines démontées ou retirées arrêtés, documents
    /// rattachés à leur racine du moment, documents en attente rouverts.
    fn folders_changed(&mut self, cx: &mut Context<Self>) {
        let all = folders(cx);
        let gone: Vec<String> =
            self.entries.iter().filter(|(_, e)| !mounted(&all, e.folder_id)).map(|(k, _)| k.clone()).collect();
        for key in gone {
            self.stop_entry(&key, tr("folder unmounted", "dossier démonté"), cx);
        }
        let offline: Vec<FileKey> =
            self.docs.values().filter(|d| !mounted(&all, d.folder_id)).map(|d| d.file.clone()).collect();
        for file in &offline {
            if let Some(doc) = self.docs.get_mut(file) {
                doc.timer = None;
                doc.opened_for = None;
                doc.pending.clear();
            }
            self.clear_lint(file, cx);
        }
        let files: Vec<FileKey> = self.docs.keys().cloned().collect();
        for file in &files {
            self.rehome(file, cx);
        }
        self.reopen_waiting(cx);
    }

    /// Workspace remplacé : tout s'arrête, plus rien de l'ancien ne compte.
    pub fn reset_all(&mut self, cx: &mut Context<Self>) {
        for entry in self.entries.values() {
            if let Some(conn) = &entry.conn {
                conn.reject_all(tr("workspace closed", "workspace fermé"));
            }
        }
        self.entries.clear();
        self.docs.clear();
        self.state.reset();
        self.publish_counts(cx);
        // La tâche tourne sur le runtime de `Core` ; son résultat n'est pas attendu.
        drop(inser_ui::core::run(cx, |core| async move { inser_core::commands::lsp_stop_all(&core.app) }));
    }

    /// Serveur (famille et racine) d'un fichier, s'il en a un.
    pub fn server_key_of(&self, file: &FileKey, cx: &App) -> Option<String> {
        let language = lsp_language(&file.path)?;
        crate::server_key::server_for(language.key, file, &folders(cx)).map(|h| h.key)
    }

    // --- Éditions de workspace --------------------------------------------------------

    /// Le fichier est-il ouvert dans un onglet, modifié sans être enregistré, ou suivi
    /// comme document ? Il ne s'écrit alors pas sur le disque dans son dos.
    fn file_busy(&self, file: &FileKey, cx: &App) -> bool {
        if self.find_doc(file).is_some() {
            return true;
        }
        let Some(ws) = workspace(cx) else { return false };
        let ws = ws.read(cx);
        ws.open_files.iter().chain(&ws.dirty).any(|f| same_file(f, file))
    }

    /// Fichier modifié et pas encore enregistré ?
    fn file_dirty(file: &FileKey, cx: &App) -> bool {
        workspace(cx).is_some_and(|ws| ws.read(cx).dirty.iter().any(|f| same_file(f, file)))
    }

    /// État d'un fichier visé par une édition de `conn`, pour le précontrôle. `origin` :
    /// demande du client, avec l'état des documents au moment de la requête.
    fn edit_target(
        &self,
        file: &FileKey,
        conn: &Rc<Conn>,
        origin: Option<&EditOrigin>,
        cx: &App,
    ) -> (EditTarget, Option<(Entity<EditorState>, AnyWindowHandle)>) {
        if let Some(doc) = self.find_doc(file)
            && let Some((editor, window)) = doc.primary()
        {
            let text = editor.read(cx).text().clone();
            // Absent de l'instantané : ouvert (ou rouvert) depuis la requête.
            let view = doc.view_for(&text, conn.token(), origin);
            let target = EditTarget::Open { text, version: doc.version, view, dirty: Self::file_dirty(file, cx) };
            return (target, Some((editor, window)));
        }
        let in_root = root_of(file, &folders(cx)).is_some_and(|f| f.status == FolderStatus::Mounted);
        (EditTarget::Closed { in_root, busy: self.file_busy(file, cx) }, None)
    }

    /// Racine montée qui contient `file` : identifiant et chemin.
    fn mounted_root(file: &FileKey, cx: &App) -> Option<(FolderId, FileKey)> {
        let all = folders(cx);
        root_of(file, &all).filter(|f| f.status == FolderStatus::Mounted).map(|f| (f.id, f.root.clone()))
    }

    /// `conn` est-elle toujours la connexion vivante de son serveur, à la même génération ?
    fn conn_current(&self, conn: &Rc<Conn>, token: (u32, u32)) -> bool {
        conn.token() == token && self.conn_for(&conn.key).is_some_and(|c| Rc::ptr_eq(&c, conn))
    }

    /// La sauvegarde d'un fichier fermé a pu laisser le temps au serveur de redémarrer
    /// tout en gardant le même `Rc<Conn>`. Vérification et mise en file sont synchrones.
    pub(crate) fn action_command(
        &mut self,
        conn: &Rc<Conn>,
        token: (u32, u32),
        deferred_origin: Option<&EditOrigin>,
        params: Value,
        cx: &mut Context<Self>,
    ) -> Option<impl Future<Output = Result<Value, crate::client::RequestError>> + 'static + use<>> {
        if !self.conn_current(conn, token) {
            self.flash(
                tr(
                    "The language server changed. The command was not run.",
                    "Le serveur de langage a changé. La commande n'a pas été exécutée.",
                ),
                cx,
            );
            return None;
        }
        if deferred_origin.is_some_and(|origin| !self.origin_current(origin, conn, cx)) {
            // Le fichier fermé peut déjà avoir été enregistré.
            self.flash(
                tr(
                    "The source file changed or was closed during the edit. The command was not run. Check the files on disk.",
                    "Le fichier d'origine a changé ou a été fermé pendant l'édition. La commande n'a pas été exécutée. Vérifiez les fichiers sur le disque.",
                ),
                cx,
            );
            return None;
        }
        // Les modifications passent avant la commande dans la même file.
        self.flush_all();
        Some(conn.request("workspace/executeCommand", params, cx))
    }

    /// Applique un `WorkspaceEdit` produit par `conn` (ses URI désignent des fichiers de
    /// sa machine), tout ou rien : précontrôle complet (URI, versions, état chez le
    /// serveur, plages, limites) avant la première application. Les documents ouverts
    /// changent dans leur éditeur (annulable), tous dans le même tour. Un fichier fermé ne
    /// s'écrit sur le disque que s'il est le seul du lot, et s'il n'a pas changé entre
    /// la lecture et l'écriture (écriture conditionnelle). `origin` : demande du client,
    /// avec l'état des documents au moment de la requête ; si le document d'origine, ou
    /// un document visé par des éditions, a changé depuis, rien n'est appliqué.
    /// Rend le nombre de fichiers modifiés.
    pub(crate) fn apply_workspace_edit(
        &mut self,
        edit: Value,
        conn: &Rc<Conn>,
        origin: Option<&EditOrigin>,
        cx: &mut Context<Self>,
    ) -> Task<Result<usize, String>> {
        match self.plan_workspace_edit(edit, conn, origin, cx) {
            Ok(Planned::Editors(list)) => Task::ready(self.apply_in_editors(list, cx)),
            Ok(Planned::Disk(disk)) => self.apply_on_disk(disk, conn, origin.cloned(), cx),
            Err(e) => Task::ready(Err(e)),
        }
    }

    /// Précontrôle d'un `WorkspaceEdit` : rien n'est touché.
    fn plan_workspace_edit(
        &mut self,
        edit: Value,
        conn: &Rc<Conn>,
        origin: Option<&EditOrigin>,
        cx: &mut Context<Self>,
    ) -> Result<Planned, String> {
        if origin.is_some_and(|o| !self.origin_current(o, conn, cx)) {
            return Err(tr(
                "the source file changed or is out of sync. Nothing was changed",
                "le fichier d'origine a changé ou n'est plus synchronisé. Rien n'a été modifié",
            )
            .into());
        }
        let files = workspace_edits(&edit)?;
        let mut targets = Vec::with_capacity(files.len());
        let mut editors = Vec::with_capacity(files.len());
        for fe in &files {
            let file = self.file_of_uri(&conn.machine, &fe.uri).ok_or_else(|| {
                tr_format!("unreadable file address: {}", "adresse de fichier illisible : {}", fe.uri)
            })?;
            let (target, editor) = self.edit_target(&file, conn, origin, cx);
            targets.push((file, target));
            editors.push(editor);
        }
        let steps = plan_edits(&files, &targets)?;
        let mut list = Vec::with_capacity(steps.len());
        for step in steps {
            match step {
                EditStep::Disk(i) => {
                    let file = targets[i].0.clone();
                    let name = crate::paths::base_name(&file.path).to_string();
                    // Ouvert à la requête, fermé depuis : le serveur a pu calculer sur un
                    // texte qui n'est pas celui du disque.
                    if origin.is_some_and(|o| o.docs.keys().any(|k| same_file(k, &file))) {
                        return Err(tr_format!(
                            "“{name}” changed since the language server prepared this edit",
                            "« {name} » a changé depuis que le serveur de langage a préparé cette modification"
                        ));
                    }
                    let Some(root) = Self::mounted_root(&file, cx) else {
                        return Err(tr_format!("“{name}” is outside the workspace folders", "« {name} » est hors des dossiers du workspace"));
                    };
                    return Ok(Planned::Disk(DiskEdit { file, root, edits: files[i].edits.clone(), token: conn.token() }));
                }
                EditStep::Editor(i) => {
                    let Some((editor, window)) = editors[i].clone() else { return Err(tr("editor closed", "éditeur fermé").into()) };
                    // Fenêtre fermée : on le sait avant de toucher au premier fichier.
                    if window.update(cx, |_, _, _| ()).is_err() {
                        let name = crate::paths::base_name(&targets[i].0.path).to_string();
                        return Err(tr_format!("the window of “{name}” is closed", "la fenêtre de « {name} » est fermée"));
                    }
                    list.push((targets[i].0.clone(), editor, window, files[i].edits.clone()));
                }
            }
        }
        Ok(Planned::Editors(list))
    }

    /// Applique dans leurs éditeurs les éditions contrôlées, sans attente entre deux
    /// fichiers : aucune frappe ni réponse ne peut s'intercaler.
    fn apply_in_editors(
        &mut self,
        list: Vec<(FileKey, Entity<EditorState>, AnyWindowHandle, Vec<lsp_types::TextEdit>)>,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let total = list.len();
        let mut done = 0;
        for (file, editor, window, edits) in list {
            let applied = window.update(cx, |_, window, cx| {
                editor.update(cx, |state, cx| {
                    let text = state.text().clone();
                    state.apply_lsp_edits(&edits_to_editor(&text, &edits), window, cx);
                })
            });
            if let Err(e) = applied {
                let name = crate::paths::base_name(&file.path).to_string();
                return Err(tr_format!(
                    "applied to {done} of {total} files, then “{name}” failed ({e}). Use Undo in the changed files",
                    "appliquée à {done} fichier(s) sur {total}, puis échec sur « {name} » ({e}). Annulez (Ctrl+Z) dans les fichiers modifiés"
                ));
            }
            done += 1;
        }
        Ok(done)
    }

    /// Écrit un fichier fermé, seul fichier du lot. Une seule lecture ; contrôle des
    /// plages et nouveau texte calculés hors du fil de l'interface ; de retour sur
    /// celui-ci, dernier contrôle (toujours fermé, même racine montée, même serveur,
    /// document d'origine inchangé) puis, sans attente entre les deux, écriture
    /// conditionnelle : seulement si le disque a encore exactement les octets lus
    /// (`SaveBase::Version`), sinon rien n'est écrit et l'échec est rendu.
    fn apply_on_disk(
        &mut self,
        disk: DiskEdit,
        conn: &Rc<Conn>,
        origin: Option<EditOrigin>,
        cx: &mut Context<Self>,
    ) -> Task<Result<usize, String>> {
        let DiskEdit { file, root, edits, token } = disk;
        let name = crate::paths::base_name(&file.path).to_string();
        let conn = conn.clone();
        cx.spawn(async move |this, cx| {
            let failed = |e: String| tr_format!("“{name}”: {e}", "« {name} » : {e}");
            let (before, lease) = read_text(cx, &file).await.map_err(failed)?;
            let edited = cx
                .background_executor()
                .spawn({
                    let name = name.clone();
                    async move { closed_file_edit(&name, &before, &edits) }
                })
                .await?;
            let Some((after, base)) = edited else { return Ok(0) };
            let save = this
                .update(cx, |this, cx| -> Result<_, String> {
                    let same_root = Self::mounted_root(&file, cx).as_ref() == Some(&root);
                    let origin_unchanged = origin.as_ref().is_none_or(|o| this.origin_current(o, &conn, cx));
                    closed_file_check(&name, this.file_busy(&file, cx), same_root, this.conn_current(&conn, token), origin_unchanged)?;
                    let path = std::path::PathBuf::from(&file.path);
                    let core = inser_ui::core::CoreHandle::get(cx);
                    Ok(on_core(core, move |core| async move {
                        inser_core::commands::fs_save_file_leased(&core.app, &lease, path, after, SaveBase::Version(base))
                            .await
                            .map_err(|e| e.to_string())
                    }))
                })
                .map_err(|e| e.to_string())??;
            let result = save_result(&name, save.await.map_err(failed)?);
            if result.is_ok() {
                // Ouvert pendant l'écriture : l'éditeur a pu lire l'ancien texte. Son
                // enregistrement est conditionnel lui aussi ; on le signale.
                this.update(cx, |this, cx| {
                    if this.file_busy(&file, cx) {
                        this.flash(
                            tr_format!(
                                "“{name}” was changed on disk while it was being opened",
                                "« {name} » a été modifié sur le disque pendant son ouverture"
                            ),
                            cx,
                        );
                    }
                })
                .ok();
            }
            result
        })
    }

    /// Lignes de code de références : depuis les éditeurs ouverts, sinon le disque.
    pub(crate) fn load_previews(&mut self, cx: &mut Context<Self>) {
        let Some(references) = &self.state.references else { return };
        let mut by_file: Vec<(FileKey, BTreeSet<u32>)> = Vec::new();
        for item in &references.items {
            match by_file.iter_mut().find(|(f, _)| f == &item.file) {
                Some((_, lines)) => {
                    lines.insert(item.line);
                }
                None => by_file.push((item.file.clone(), BTreeSet::from([item.line]))),
            }
        }
        let mut from_disk = Vec::new();
        for (file, wanted) in by_file.into_iter().take(200) {
            match self.primary_editor(&file) {
                Some((editor, _)) => {
                    let text = editor.read(cx).text().to_string();
                    let lines: Vec<&str> = text.lines().collect();
                    let found = wanted
                        .iter()
                        .map(|&l| (l, lines.get(l as usize - 1).copied().unwrap_or("").to_string()))
                        .collect();
                    self.state.set_preview(&file, &found);
                }
                None => from_disk.push((file, wanted)),
            }
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            for (file, wanted) in from_disk {
                let (machine, path) = (file.machine.clone(), std::path::PathBuf::from(&file.path));
                let core = cx.update(|cx| inser_ui::core::CoreHandle::get(cx));
                let read = on_core(core, move |core| async move {
                    inser_core::commands::fs_read_file(&core.app, machine, path).await.map_err(|e| e.to_string())
                });
                let Ok(text) = read.await else { continue };
                let lines: Vec<&str> = text.lines().collect();
                let found = wanted
                    .iter()
                    .map(|&l| (l, lines.get(l as usize - 1).copied().unwrap_or("").to_string()))
                    .collect();
                if this.update(cx, |this, cx| {
                    this.state.set_preview(&file, &found);
                    cx.notify();
                })
                .is_err()
                {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                if let Some(r) = this.state.references.as_mut() {
                    r.loading = false;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

// --- Complétion acceptée et aide à la signature ------------------------------------------

impl LspStore {
    fn view_mut(&mut self, file: &FileKey, editor: EntityId) -> Option<&mut View> {
        let doc = self.docs.get_mut(file)?;
        doc.views.iter_mut().find(|v| v.editor.entity_id() == editor)
    }

    /// Une complétion du serveur vient d'être insérée par le menu de l'éditeur : curseur
    /// sur le premier champ du snippet, puis éditions annexes (imports…), connues ou
    /// demandées par `completionItem/resolve` (applyItem de lsp/extensions.ts).
    fn completion_accepted(
        &mut self,
        file: &FileKey,
        editor: &Entity<EditorState>,
        edits: &[(InputEdit, Rope)],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = self.view_mut(file, editor.entity_id()) else { return false };
        let window = view.window;
        // Les propositions ne valent que pour la modification qui suit leur arrivée.
        let proposed = std::mem::take(&mut *view.proposed.borrow_mut());
        let [(edit, after)] = edits else { return false };
        if proposed.is_empty() || edit.new_end_byte <= edit.start_byte || edit.new_end_byte > after.len() {
            return false;
        }
        let inserted = after.slice(edit.start_byte..edit.new_end_byte).to_string();
        let Some(item) = proposed.into_iter().find(|p| p.start == edit.start_byte && p.text == inserted) else {
            return false;
        };
        let start = edit.start_byte;
        let target = item.field.as_ref().map_or(edit.new_end_byte..edit.new_end_byte, |f| start + f.start..start + f.end);
        let resolvable = self
            .synced_conn(file)
            .is_some_and(|c| c.cap(&["completionProvider", "resolveProvider"]).as_bool() == Some(true));
        let additional = item.additional.clone().unwrap_or_default();
        if item.field.is_some() || !additional.is_empty() {
            let editor = editor.clone();
            // L'éditeur termine sa mise à jour : on agit juste après.
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    apply_additional(&editor, &additional, target.clone(), start, window, cx);
                });
            });
        }
        if item.additional.is_none() && resolvable {
            let Some((conn, _)) = self.context(file) else { return true };
            let request = conn.request("completionItem/resolve", item.item.clone(), cx);
            let editor = editor.downgrade();
            let text = after.clone();
            cx.spawn(async move |_, cx| {
                let Ok(resolved) = request.await else { return };
                let edits: Vec<lsp_types::TextEdit> =
                    serde_json::from_value(resolved["additionalTextEdits"].clone()).unwrap_or_default();
                if edits.is_empty() {
                    return;
                }
                cx.update(|cx| {
                    let Some(editor) = editor.upgrade() else { return };
                    // Plus rien n'a bougé depuis : les positions sont fiables.
                    let (current, cursor) = {
                        let state = editor.read(cx);
                        (state.text().clone(), state.selected_range())
                    };
                    if current.len() != text.len() || current != text {
                        return;
                    }
                    let _ = window.update(cx, |_, window, cx| apply_additional(&editor, &edits, cursor, start, window, cx));
                });
            })
            .detach();
        }
        true
    }

    /// Après une frappe : ouvre, rafraîchit ou ferme l'aide à la signature (caractères
    /// déclencheurs du serveur, `)` la ferme, une autre ligne aussi).
    fn signature_after_edit(
        &mut self,
        file: &FileKey,
        editor: &Entity<EditorState>,
        edits: &[(InputEdit, Rope)],
        cx: &mut Context<Self>,
    ) {
        let conn = self.synced_conn(file);
        let Some(view) = self.view_mut(file, editor.entity_id()) else { return };
        let typed = match edits {
            [(edit, after)] => {
                let inserted = edit.new_end_byte.saturating_sub(edit.start_byte);
                let removed = edit.old_end_byte.saturating_sub(edit.start_byte);
                let one_char = inserted > 0
                    && edit.new_end_byte <= after.len()
                    && after.slice(edit.start_byte..edit.new_end_byte).to_string().chars().count() == 1;
                (one_char || (inserted == 0 && removed > 0 && removed <= 4)).then_some((edit.new_end_byte, after))
            }
            _ => None,
        };
        let Some((cursor, after)) = typed else {
            view.signature = Signature::default();
            return;
        };
        let Some(conn) = conn.filter(|c| c.can("signatureHelpProvider")) else { return };
        let row = after.offset_to_point(cursor.min(after.len())).row;
        let open = view.signature.shown.as_ref().is_some_and(|(_, r)| *r == row);
        let before = {
            let line_start = after.line_start_offset(row);
            after.slice(line_start..cursor.min(after.len())).to_string().chars().last().map(String::from).unwrap_or_default()
        };
        let mut triggers = Vec::new();
        for name in ["triggerCharacters", "retriggerCharacters"] {
            if let Some(list) = conn.cap(&["signatureHelpProvider", name]).as_array() {
                triggers.extend(list.iter().filter_map(|v| v.as_str().map(str::to_string)));
            }
        }
        if before == ")" && open {
            view.signature = Signature::default();
            return;
        }
        if !open && !triggers.contains(&before) {
            if !open {
                view.signature.shown = None;
            }
            return;
        }
        let (file, editor) = (file.clone(), editor.downgrade());
        view.signature.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SIGNATURE_DELAY).await;
            this.update(cx, |this, cx| this.query_signature(&file, editor, before, open, cx)).ok();
        }));
    }

    fn query_signature(
        &mut self,
        file: &FileKey,
        editor: WeakEntity<EditorState>,
        trigger: String,
        retrigger: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = editor.upgrade() else { return };
        let Some((conn, uri)) = self.context(file) else { return };
        let (text, cursor) = {
            let state = editor.read(cx);
            (state.text().clone(), state.cursor())
        };
        let request = conn.request(
            "textDocument/signatureHelp",
            json!({
                "textDocument": { "uri": uri },
                "position": to_position(&text, cursor),
                "context": { "triggerKind": 2, "triggerCharacter": trigger, "isRetrigger": retrigger },
            }),
            cx,
        );
        let owned = file.clone();
        let id = editor.entity_id();
        let task = cx.spawn(async move |this, cx| {
            let file = owned;
            let Ok(help) = request.await else { return };
            this.update(cx, |this, cx| {
                let (current, now) = {
                    let state = editor.read(cx);
                    (state.text().clone(), state.cursor())
                };
                if now != cursor || current != text {
                    return;
                }
                let markdown = crate::providers::signature_markdown(&help);
                let previous = this.view_mut(&file, id).and_then(|v| v.signature.shown.take());
                match markdown {
                    Some(markdown) => {
                        let row = text.offset_to_point(cursor).row;
                        if let Some(view) = this.view_mut(&file, id) {
                            view.signature.shown = Some((markdown.clone(), row));
                        }
                        let hover = lsp_types::Hover {
                            contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                                kind: lsp_types::MarkupKind::Markdown,
                                value: markdown,
                            }),
                            range: None,
                        };
                        editor.update(cx, |state, cx| state.present_hover(cursor..cursor, hover, cx));
                    }
                    None => {
                        // Seule l'aide affichée par nous se ferme (pas un survol).
                        let Some((shown, _)) = previous else { return };
                        editor.update(cx, |state, cx| {
                            let ours = state.hover_popover().is_some_and(|h| {
                                matches!(&h.hover.contents, lsp_types::HoverContents::Markup(m) if m.value == shown)
                            });
                            if ours {
                                state.clear_hover_state(cx);
                            }
                        });
                    }
                }
            })
            .ok();
        });
        if let Some(view) = self.view_mut(file, id) {
            view.signature.task = Some(task);
        }
    }
}

/// Applique les éditions annexes d'une complétion (celles avant `limit`, début de
/// l'insertion) puis place la sélection sur `target`, décalée d'autant.
fn apply_additional(
    editor: &Entity<EditorState>,
    edits: &[lsp_types::TextEdit],
    target: Range<usize>,
    limit: usize,
    window: &mut gpui_kit::Window,
    cx: &mut App,
) {
    let rope = editor.read(cx).text().clone();
    let mut kept = Vec::new();
    let mut delta: isize = 0;
    for edit in edits {
        let from = to_offset(&rope, edit.range.start);
        let to = to_offset(&rope, edit.range.end).max(from);
        if to > limit {
            continue;
        }
        delta += edit.new_text.len() as isize - (to - from) as isize;
        kept.push(edit.clone());
    }
    let shift = |o: usize| (o as isize + delta).max(0) as usize;
    let converted = edits_to_editor(&rope, &kept);
    editor.update(cx, |state, cx| {
        if !converted.is_empty() {
            state.apply_lsp_edits(&converted, window, cx);
        }
        let len = state.text().len();
        state.set_selected_range(shift(target.start).min(len)..shift(target.end).min(len), cx);
    });
}

/// Rend la référence prise par `lsp_start` : le serveur s'arrête quand plus personne ne le tient.
fn stop_server(server: u32, cx: &App) {
    // La tâche tourne sur le runtime de `Core` ; son résultat n'est pas attendu.
    drop(inser_ui::core::run(cx, move |core| async move { inser_core::commands::lsp_stop(&core.app, server) }));
}

/// Texte d'un fichier lu par le backend de sa machine.
fn read_text(cx: &mut gpui_kit::AsyncApp, file: &FileKey) -> impl std::future::Future<Output = Result<(String, inser_core::commands::MachineLease), String>> + 'static {
    let (machine, path) = (file.machine.clone(), std::path::PathBuf::from(&file.path));
    let core = cx.update(|cx| inser_ui::core::CoreHandle::get(cx));
    on_core(core, move |core| async move {
        let lease = core.app.machine_lease(&machine).map_err(|e| e.to_string())?;
        let text = inser_core::commands::fs_read_file_leased(&core.app, &lease, path).await.map_err(|e| e.to_string())?;
        Ok((text, lease))
    })
}

/// Éditions d'un `WorkspaceEdit` prêtes à appliquer, après précontrôle.
enum Planned {
    /// Documents ouverts : fichier, éditeur, fenêtre, éditions (positions LSP).
    Editors(Vec<(FileKey, Entity<EditorState>, AnyWindowHandle, Vec<lsp_types::TextEdit>)>),
    /// Un seul fichier, fermé.
    Disk(DiskEdit),
}

/// Fichier fermé à écrire, avec ce qui doit rester vrai jusqu'à l'écriture.
struct DiskEdit {
    file: FileKey,
    /// Racine montée qui le contenait au précontrôle.
    root: (FolderId, FileKey),
    edits: Vec<lsp_types::TextEdit>,
    /// Connexion (serveur, génération) qui a produit les éditions.
    token: (u32, u32),
}

/// Lance `f(core)` sur le runtime de `Core` (comme `inser_ui::core::run`, sans emprunter `App`).
fn on_core<T, F, Fut>(core: std::sync::Arc<inser_core::Core>, f: F) -> impl std::future::Future<Output = T> + 'static
where
    T: Send + 'static,
    F: FnOnce(std::sync::Arc<inser_core::Core>) -> Fut,
    Fut: std::future::Future<Output = T> + Send + 'static,
{
    let handle = core.runtime().spawn(f(core.clone()));
    async move {
        match handle.await {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::input::Point;

    const CONN: (u32, u32) = (1, 1);

    fn doc(id: u64, text: &str) -> Doc {
        Doc {
            id,
            file: FileKey { machine: "local".into(), path: "/p/a.rs".into() },
            uri: "file:///p/a.rs".into(),
            family: "rust".into(),
            folder_id: 1,
            key: "rust:1".into(),
            language_id: "rust".into(),
            version: 0,
            opened_for: None,
            base: Rope::from(text),
            rev: Revisions::default(),
            pending: Vec::new(),
            timer: None,
            views: Vec::new(),
            marks: Vec::new(),
        }
    }

    /// Une frappe de l'éditeur (insertion de `insert` en `at`), telle qu'`InputEditsEvent` la décrit.
    fn typed(doc: &Doc, at: usize, insert: &str) -> (Vec<(InputEdit, Rope)>, Rope) {
        let mut after = doc.pending.last().map_or(doc.base.clone(), |(_, r)| r.clone());
        after.replace(at..at, insert);
        let edit = InputEdit {
            start_byte: at,
            old_end_byte: at,
            new_end_byte: at + insert.len(),
            start_position: Point::new(0, 0),
            old_end_position: Point::new(0, 0),
            new_end_position: Point::new(0, 0),
        };
        (vec![(edit, after.clone())], after)
    }

    fn origin(doc: &Doc) -> EditOrigin {
        EditOrigin { file: doc.file.clone(), docs: HashMap::from([(doc.file.clone(), doc.stamp())]) }
    }

    #[test]
    fn serveur_sans_synchronisation_reste_en_retard_apres_un_flush() {
        let mut d = doc(1, "ab");
        d.open_with(Rope::from("ab"), CONN);
        let ouvert = d.stamp();
        assert_eq!(d.view_for(&Rope::from("ab"), CONN, None), ServerView::Current);
        let (edits, text) = typed(&d, 2, "c");
        d.push_edits(&edits);
        // `change = 0` : rien n'est envoyé, la version ne bouge pas…
        assert!(d.flush_pending(0).is_none());
        assert_eq!(d.version, 1);
        assert!(d.pending.is_empty());
        // … mais le document a changé : l'état n'est plus celui de l'ouverture.
        assert_ne!(d.stamp(), ouvert);
        assert!(!d.rev.server_current());
        assert!(!d.rev.base_known());
        // Demande du serveur, ou du client avant ou après la frappe : le serveur n'a pas
        // reçu ce texte, ses éditions sont périmées.
        assert_eq!(d.view_for(&text, CONN, None), ServerView::Behind);
        let avant = EditOrigin { file: d.file.clone(), docs: HashMap::from([(d.file.clone(), ouvert)]) };
        assert_eq!(d.view_for(&text, CONN, Some(&avant)), ServerView::Behind);
        assert_eq!(d.view_for(&text, CONN, Some(&origin(&d))), ServerView::Behind);
    }

    #[test]
    fn une_action_sur_un_autre_fichier_exige_une_origine_synchronisee() {
        let mut d = doc(1, "ab");
        d.open_with(Rope::from("ab"), CONN);
        let (edits, text) = typed(&d, 2, "c");
        d.push_edits(&edits);
        assert!(d.flush_pending(0).is_none());
        // Le choix est proposé après le flush. L'égalité des deux révisions
        // locales au moment du clic ne prouve pas l'accord avec le serveur.
        let action = origin(&d);
        assert_eq!(action.docs[&d.file], d.stamp());
        assert_eq!(d.view_for(&text, CONN, Some(&action)), ServerView::Behind);
        let next = (CONN.0, CONN.1 + 1);
        d.open_with(text.clone(), next);
        assert_ne!(d.view_for(&text, next, Some(&action)), ServerView::Current);
        assert_eq!(d.view_for(&text, next, Some(&origin(&d))), ServerView::Current);
    }

    #[test]
    fn serveur_synchronise_redevient_courant_apres_envoi() {
        for kind in [1, 2] {
            let mut d = doc(1, "ab");
            d.open_with(Rope::from("ab"), CONN);
            let avant = origin(&d);
            let (edits, text) = typed(&d, 2, "c");
            d.push_edits(&edits);
            // En attente : le serveur est en retard.
            assert_eq!(d.view_for(&text, CONN, None), ServerView::Behind);
            let params = d.flush_pending(kind).expect("didChange");
            assert_eq!(params["textDocument"]["version"], 2);
            assert!(d.rev.server_current() && d.rev.base_known());
            assert_eq!(d.view_for(&text, CONN, None), ServerView::Current);
            assert_eq!(d.view_for(&text, CONN, Some(&origin(&d))), ServerView::Current);
            // Requête partie avant la frappe : périmée même si le serveur est à jour.
            assert_eq!(d.view_for(&text, CONN, Some(&avant)), ServerView::Behind);
        }
    }

    #[test]
    fn frappes_avant_et_apres_un_flush_changent_l_etat() {
        // Ancien état (id, version, en attente) : une frappe, flush sans envoi, une
        // frappe redonnait le même état. La révision locale les distingue.
        for kind in [0, 2] {
            let mut d = doc(1, "ab");
            d.open_with(Rope::from("ab"), CONN);
            let (edits, _) = typed(&d, 2, "c");
            d.push_edits(&edits);
            let une_frappe = d.stamp();
            d.flush_pending(kind);
            if kind == 0 {
                // Rien n'a changé localement par le flush seul.
                assert_eq!(d.stamp(), une_frappe);
            }
            let (edits, text) = typed(&d, 3, "d");
            d.push_edits(&edits);
            assert_ne!(d.stamp(), une_frappe);
            let snapshot = EditOrigin { file: d.file.clone(), docs: HashMap::from([(d.file.clone(), une_frappe)]) };
            assert_eq!(d.view_for(&text, CONN, Some(&snapshot)), ServerView::Behind);
            d.flush_pending(kind);
            assert_eq!(d.view_for(&text, CONN, Some(&snapshot)), ServerView::Behind);
        }
    }

    #[test]
    fn commande_annulee_si_le_serveur_redemarre_pendant_l_edition() {
        use gpui_kit::{HeadlessAppContext, NoopTextSystem};
        use std::sync::Arc;
        let mut app = HeadlessAppContext::with_asset_source(Arc::new(NoopTextSystem), Arc::new(gpui_kit::assets::AllAssets));
        app.update(|cx| {
            inser_ui::core::CoreHandle::init(inser_core::Paths { data_dir: None, local_data_dir: None }, cx).unwrap();
            let store = LspStore::init_global(cx);
            let conn = Conn::new("test".into(), 1, "local".into(), 1, 1, "test".into(), json!({}), cx);
            let token = conn.token();
            store.update(cx, |s, cx| {
                s.entries.insert(conn.key.clone(), Entry {
                    id: 1,
                    family: "test".into(),
                    folder_id: 1,
                    status: EntryStatus::Ready,
                    conn: Some(conn.clone()),
                    early: Vec::new(),
                    idle: None,
                    _events: Task::ready(()),
                });
                let params = json!({ "command": "test.after" });
                s.handle_event(&conn, LspEvent::Ready { server: 1, generation: 2, capabilities: json!({}) }, cx);
                assert!(s.action_command(&conn, token, None, params.clone(), cx).is_none());
                assert!(s.state.notice.as_deref().is_some_and(|m| m.contains("command was not run")));
                // Même serveur mais source refermée pendant l'écriture de l'autre fichier.
                let before = origin(&doc(1, "ab"));
                assert!(s.action_command(&conn, conn.token(), Some(&before), params.clone(), cx).is_none());
                assert!(s.state.notice.as_deref().is_some_and(|m| m.contains("Check the files on disk")));
                assert!(s.action_command(&conn, conn.token(), None, params.clone(), cx).is_some());
                s.entries.remove(&conn.key);
                assert!(s.action_command(&conn, conn.token(), None, params, cx).is_none());
            });
        });
    }

    #[test]
    fn generations_de_document_et_de_connexion_distinctes() {
        // Fermé puis rouvert : même texte, même révision, même version, autre document.
        let mut premier = doc(1, "ab");
        premier.open_with(Rope::from("ab"), CONN);
        let mut second = doc(2, "ab");
        second.open_with(Rope::from("ab"), CONN);
        assert_eq!((premier.rev, premier.version), (second.rev, second.version));
        assert_eq!(second.view_for(&Rope::from("ab"), CONN, Some(&origin(&premier))), ServerView::Behind);
        // Rouvert chez une nouvelle génération du serveur : l'ancienne ne le connaît plus.
        let avant = origin(&second);
        second.open_with(Rope::from("ab"), (1, 2));
        assert_eq!(second.view_for(&Rope::from("ab"), CONN, None), ServerView::Unknown);
        assert_eq!(second.view_for(&Rope::from("ab"), (1, 2), None), ServerView::Current);
        assert_eq!(second.view_for(&Rope::from("ab"), (1, 2), Some(&avant)), ServerView::Behind);
    }

    #[test]
    fn reouverture_avec_un_texte_inconnu_change_de_revision() {
        let mut d = doc(1, "ab");
        d.open_with(Rope::from("ab"), CONN);
        let revision = d.rev.local;
        // Même texte : pas de nouvelle révision.
        d.open_with(Rope::from("ab"), (1, 2));
        assert_eq!(d.rev.local, revision);
        // Texte changé hors de notre vue (serveur absent entre-temps) : nouvelle révision.
        d.open_with(Rope::from("abc"), (1, 3));
        assert_eq!(d.rev.local, revision + 1);
        assert!(d.rev.server_current());
    }

    #[test]
    fn revisions_recues_par_enregistrement() {
        let mut r = Revisions::default();
        assert!(!r.server_current() && !r.base_known());
        r.flushed(true);
        assert!(r.server_current());
        r.edited();
        assert!(!r.server_current() && r.base_known());
        r.flushed(false);
        assert!(!r.server_current() && !r.base_known());
        // `didSave` avec le texte : le serveur reçoit `base`.
        r.flushed(true);
        assert!(r.server_current() && r.base_known());
    }
}
