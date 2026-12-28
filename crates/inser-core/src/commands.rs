use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::i18n::tr;
use crate::tr_format;
use crate::Sink;

use crate::backend::{
    Backend, BackendError, CancelToken, DirEntry, FileList, FileMatches, Pty, PtyOptions, PtySink,
    Result, SaveBase, SaveOutcome, SearchQuery, SearchSink, SearchSummary, WatchEvent, WatchHandle,
    WatchSink,
};
use crate::git::{self, Discovery, GitOutput, GitStatus, Revision};
use crate::lsp::servers::{self, FamilyDetection};
use crate::lsp::{LspEvent, LspManager, LspSink, StartOutcome};
use crate::remote::RemoteState;
use crate::store::Store;

/// Nombre maximal de fichiers renvoyés à l'ouverture rapide.
const MAX_LISTED_FILES: usize = 50_000;

/// Machine de travail : `"local"`, ou `"ssh:<utilisateur>@<alias>:<port>"`.
/// C'est la clé qui circule dans l'IPC.
pub type MachineKey = String;

/// La machine locale, toujours présente.
pub const LOCAL: &str = "local";

/// Objets vivants par identifiant, chacun avec sa machine.
type ByMachine<T> = HashMap<u32, (MachineKey, T)>;

type Terminals = Arc<Mutex<ByMachine<Arc<dyn Pty>>>>;

/// Machine ouverte : son backend et son époque. L'époque change à chaque
/// rattachement, remplacement ou arrêt de ce qui y tourne : une ressource
/// démarrée sous une époque n'est enregistrée que si elle est toujours la même.
struct Machine {
    backend: Arc<dyn Backend>,
    epoch: u64,
}

/// Surveillance `id` : `handle` est vide tant qu'elle démarre. Le `ticket`
/// distingue un démarrage d'un autre sous le même id.
struct WatchSlot {
    ticket: u64,
    handle: Option<Box<dyn WatchHandle>>,
}

/// Ce qu'on retire d'une machine, à lâcher hors des verrous.
type Taken = (Vec<(u32, (MachineKey, WatchSlot))>, Vec<(u32, (MachineKey, Arc<dyn Pty>))>);

pub struct AppState {
    /// Machines ouvertes : `local`, et une connexion par hôte SSH. Verrou pris
    /// avant ceux des terminaux et surveillances, jamais après.
    machines: RwLock<HashMap<MachineKey, Machine>>,
    /// Époques des machines et tickets des surveillances.
    next_serial: AtomicU64,
    /// Recherches en cours, par identifiant (choisi par le frontend).
    searches: Mutex<ByMachine<CancelToken>>,
    /// Terminaux ouverts, par identifiant, avec leur machine.
    terminals: Terminals,
    next_terminal: AtomicU32,
    /// Surveillances en cours ou en démarrage, par identifiant (choisi par le
    /// frontend).
    watches: Mutex<ByMachine<WatchSlot>>,
    /// Connexions SSH en cours d'ouverture ou pas encore rattachées.
    pub remote: RemoteState,
    /// Serveurs de langage de toutes les machines.
    pub lsp: LspManager,
    /// Base des workspaces, ouverte dans `setup` ; `None` si elle n'a pas pu
    /// l'être (les commandes `workspace_*` échouent alors, l'éditeur reste
    /// utilisable).
    pub store: Mutex<Option<Store>>,
    /// Avertissement à montrer au démarrage : base mise de côté ou illisible.
    pub store_warning: Mutex<Option<String>>,
}

impl AppState {
    /// `local` : le backend de la machine locale.
    pub fn new(local: Arc<dyn Backend>) -> Self {
        Self::with_remote(local, RemoteState::new())
    }

    pub fn with_remote(local: Arc<dyn Backend>, remote: RemoteState) -> Self {
        Self {
            machines: RwLock::new(HashMap::from([(LOCAL.to_string(), Machine { backend: local, epoch: 0 })])),
            next_serial: AtomicU64::new(1),
            searches: Mutex::default(),
            terminals: Arc::default(),
            next_terminal: AtomicU32::new(1),
            watches: Mutex::default(),
            remote,
            lsp: LspManager::default(),
            store: Mutex::default(),
            store_warning: Mutex::default(),
        }
    }

    fn serial(&self) -> u64 {
        self.next_serial.fetch_add(1, Ordering::Relaxed)
    }

    /// Backend de la machine `machine`. Une opération en cours garde le sien
    /// jusqu'au bout, même si la machine est fermée entre-temps.
    pub fn backend_for(&self, machine: &str) -> Result<Arc<dyn Backend>> {
        self.lease(machine).map(|(backend, _)| backend)
    }

    /// Backend de `machine` et son époque, pour n'enregistrer qu'à coup sûr
    /// une ressource qui démarre dessus (voir `is_open`).
    fn lease(&self, machine: &str) -> Result<(Arc<dyn Backend>, u64)> {
        match self.machines.read().unwrap().get(machine) {
            Some(m) => Ok((m.backend.clone(), m.epoch)),
            None => Err(closed(machine)),
        }
    }

    /// Rattache `backend` sous `machine` s'il n'y en a pas déjà un. Rend le
    /// backend refusé (la machine était déjà ouverte), à fermer par l'appelant.
    pub fn attach_machine(&self, machine: &str, backend: Arc<dyn Backend>) -> Option<Arc<dyn Backend>> {
        let mut machines = self.machines.write().unwrap();
        if machines.contains_key(machine) {
            return Some(backend);
        }
        let epoch = self.serial();
        machines.insert(machine.to_string(), Machine { backend, epoch });
        None
    }

    /// Remplace le backend de `machine` (reconnexion) : tout ce qui tournait
    /// sur l'ancien s'arrête. Rend l'ancien backend, à fermer par l'appelant.
    /// Arrêt et remplacement se font sous le même verrou : une ressource
    /// démarrée sur l'ancien backend ne peut plus s'enregistrer.
    pub fn replace_machine(&self, machine: &str, backend: Arc<dyn Backend>) -> Option<Arc<dyn Backend>> {
        let (old, taken) = {
            let mut machines = self.machines.write().unwrap();
            let epoch = self.serial();
            let old = machines.insert(machine.to_string(), Machine { backend, epoch });
            (old, self.take_machine(machine))
        };
        // Lâchés hors des verrous : la dernière référence tue le processus.
        drop(taken);
        self.lsp.stop_machine(machine);
        old.map(|m| m.backend)
    }

    /// Retire `machine` (jamais `local`) après avoir arrêté ce qui y tourne.
    /// Rend son backend, à fermer par l'appelant.
    pub fn remove_machine(&self, machine: &str) -> Option<Arc<dyn Backend>> {
        if machine == LOCAL {
            self.drop_machine(machine);
            return None;
        }
        let (old, taken) = {
            let mut machines = self.machines.write().unwrap();
            let old = machines.remove(machine);
            (old, self.take_machine(machine))
        };
        drop(taken);
        self.lsp.stop_machine(machine);
        old.map(|m| m.backend)
    }

    /// Arrête ce qui tourne sur `machine`, et seulement là : recherches,
    /// surveillances, terminaux et serveurs de langage. La machine reste
    /// ouverte, sous une nouvelle époque (ce qui démarrait n'y entrera pas).
    pub fn drop_machine(&self, machine: &str) {
        let taken = {
            let mut machines = self.machines.write().unwrap();
            let epoch = self.serial();
            if let Some(m) = machines.get_mut(machine) {
                m.epoch = epoch;
            }
            self.take_machine(machine)
        };
        drop(taken);
        self.lsp.stop_machine(machine);
    }

    /// Annule les recherches de `machine` et retire (sans les lâcher) ses
    /// surveillances et terminaux. Appelé sous le verrou d'écriture des machines.
    fn take_machine(&self, machine: &str) -> Taken {
        for (_, (_, cancel)) in take_where(&mut self.searches.lock().unwrap(), machine) {
            cancel.cancel();
        }
        let watches = take_where(&mut self.watches.lock().unwrap(), machine);
        let terminals = take_where(&mut self.terminals.lock().unwrap(), machine);
        (watches, terminals)
    }

    /// Enregistre la recherche `id` (une recherche sous le même id est annulée).
    fn begin_search(&self, id: u32, machine: &str) -> CancelToken {
        let cancel = CancelToken::default();
        let previous = self
            .searches
            .lock()
            .unwrap()
            .insert(id, (machine.to_string(), cancel.clone()));
        if let Some((_, previous)) = previous {
            previous.cancel();
        }
        cancel
    }

    /// Oublie la recherche `id` si c'est toujours celle de `cancel`.
    fn end_search(&self, id: u32, cancel: &CancelToken) {
        let mut searches = self.searches.lock().unwrap();
        if searches.get(&id).is_some_and(|(_, c)| c.same(cancel)) {
            searches.remove(&id);
        }
    }

    fn cancel_search(&self, id: u32) {
        if let Some((_, cancel)) = self.searches.lock().unwrap().remove(&id) {
            cancel.cancel();
        }
    }

    /// Ouvre un terminal sur `machine` et l'enregistre sous un nouvel id
    /// (passé à `sink`). Si la machine a été fermée ou remplacée pendant
    /// l'ouverture, le terminal est tué et l'erreur rendue.
    async fn spawn_terminal(
        &self,
        machine: &str,
        options: &PtyOptions,
        sink: impl FnOnce(u32) -> Arc<dyn PtySink>,
    ) -> Result<(u32, Arc<dyn Pty>)> {
        let (backend, epoch) = self.lease(machine)?;
        let id = self.next_terminal.fetch_add(1, Ordering::Relaxed);
        let pty: Arc<dyn Pty> = Arc::from(backend.spawn_pty(options, sink(id)).await?);
        self.add_terminal(id, machine, epoch, pty.clone())?;
        Ok((id, pty))
    }

    /// Enregistre le terminal `id` si `machine` est toujours à l'époque `epoch`.
    fn add_terminal(&self, id: u32, machine: &str, epoch: u64, pty: Arc<dyn Pty>) -> Result<()> {
        {
            let machines = self.machines.read().unwrap();
            if is_open(&machines, machine, epoch) {
                self.terminals.lock().unwrap().insert(id, (machine.to_string(), pty));
                return Ok(());
            }
        }
        // Lâché hors des verrous : la dernière référence tue le processus.
        drop(pty);
        Err(closed(machine))
    }

    /// Démarre la surveillance `id` de `root` sur `machine` (remplace celle de
    /// même id). Un `stop_watch(id)` ou un autre démarrage sous le même id
    /// pendant le démarrage la font lâcher au lieu de l'enregistrer ; la
    /// fermeture ou le remplacement de la machine aussi, avec une erreur.
    async fn start_watch(&self, id: u32, machine: &str, root: &Path, sink: Arc<dyn WatchSink>) -> Result<()> {
        let (backend, epoch) = self.lease(machine)?;
        let ticket = self.serial();
        // L'ancienne s'arrête d'abord : ses événements n'ont plus de destinataire.
        let previous = self
            .watches
            .lock()
            .unwrap()
            .insert(id, (machine.to_string(), WatchSlot { ticket, handle: None }));
        drop(previous);
        match backend.watch(root, sink).await {
            Ok(handle) => self.finish_watch(id, machine, epoch, ticket, handle),
            Err(e) => {
                let mut watches = self.watches.lock().unwrap();
                let ours = watches.get(&id).is_some_and(|(_, slot)| slot.ticket == ticket);
                if ours {
                    watches.remove(&id);
                }
                Err(e)
            }
        }
    }

    /// Fin du démarrage `ticket` de la surveillance `id` : enregistrée si
    /// elle est toujours attendue et sa machine toujours à l'époque `epoch`,
    /// lâchée sinon.
    fn finish_watch(
        &self,
        id: u32,
        machine: &str,
        epoch: u64,
        ticket: u64,
        handle: Box<dyn WatchHandle>,
    ) -> Result<()> {
        let open = {
            let machines = self.machines.read().unwrap();
            let open = is_open(&machines, machine, epoch);
            let mut watches = self.watches.lock().unwrap();
            let pending = watches
                .get_mut(&id)
                .filter(|(_, slot)| slot.ticket == ticket && slot.handle.is_none());
            match pending {
                Some((_, slot)) if open => {
                    slot.handle = Some(handle);
                    return Ok(());
                }
                // Machine fermée sans que son entrée ait été retirée : impossible
                // (retrait et changement d'époque vont ensemble), mais sans fuite.
                Some(_) => {
                    watches.remove(&id);
                }
                // Arrêtée ou remplacée pendant le démarrage.
                None => {}
            }
            open
        };
        // Lâchée hors des verrous.
        drop(handle);
        if open {
            Ok(())
        } else {
            Err(closed(machine))
        }
    }

    fn stop_watch(&self, id: u32) {
        let previous = self.watches.lock().unwrap().remove(&id);
        drop(previous);
    }

    /// Lâche tous les terminaux : la dernière référence tue le processus.
    fn kill_terminals(&self) {
        let terminals: Vec<_> = self.terminals.lock().unwrap().drain().collect();
        drop(terminals);
    }

    /// Ferme tout ce qui vit au-delà d'une commande : recherches, terminaux,
    /// surveillances, serveurs de langage, connexions SSH.
    pub fn shutdown(&self) {
        for (_, (_, cancel)) in self.searches.lock().unwrap().drain() {
            cancel.cancel();
        }
        self.kill_terminals();
        let watches: Vec<_> = self.watches.lock().unwrap().drain().collect();
        drop(watches);
        self.lsp.kill_all();
        self.remote.close_all();
        let closed: Vec<Arc<dyn Backend>> = {
            let mut machines = self.machines.write().unwrap();
            let keys: Vec<MachineKey> = machines.keys().filter(|k| *k != LOCAL).cloned().collect();
            keys.iter().filter_map(|k| machines.remove(k)).map(|m| m.backend).collect()
        };
        for backend in closed {
            backend.close();
        }
        // Ferme la base proprement (le WAL est reversé dans le fichier) : le
        // frontend a déjà envoyé sa dernière session avant la fermeture.
        let store = self.store.lock().unwrap().take();
        drop(store);
    }

    /// Démarrage du frontend (y compris après un rechargement du webview) :
    /// ferme toutes les machines SSH et les connexions en attente, et arrête ce
    /// qui tournait sur `local` (terminaux, surveillances, recherches, serveurs
    /// de langage), dont le frontend a perdu la trace. `local` reste ouverte.
    pub fn reset_machines(&self) {
        self.remote.close_all();
        let keys: Vec<MachineKey> = self
            .machines
            .read()
            .unwrap()
            .keys()
            .filter(|k| *k != LOCAL)
            .cloned()
            .collect();
        for key in keys {
            if let Some(backend) = self.remove_machine(&key) {
                backend.close();
            }
        }
        self.drop_machine(LOCAL);
    }
}

/// `machine` est-elle ouverte, à l'époque `epoch` ?
fn is_open(machines: &HashMap<MachineKey, Machine>, machine: &str, epoch: u64) -> bool {
    machines.get(machine).is_some_and(|m| m.epoch == epoch)
}

/// Erreur d'une machine fermée (ou inconnue).
fn closed(machine: &str) -> BackendError {
    if machine.starts_with("ssh:") {
        BackendError::Other(tr("SSH connection closed", "connexion SSH fermée").into())
    } else {
        BackendError::Other(tr_format!("Unknown machine: {machine}", "machine inconnue : {machine}"))
    }
}

/// Retire de `map` les entrées de la machine `machine`.
fn take_where<T>(map: &mut ByMachine<T>, machine: &str) -> Vec<(u32, (MachineKey, T))> {
    let ids: Vec<u32> = map
        .iter()
        .filter(|(_, (m, _))| m == machine)
        .map(|(id, _)| *id)
        .collect();
    ids.into_iter()
        .filter_map(|id| map.remove(&id).map(|entry| (id, entry)))
        .collect()
}

/// Backend et époque d'une machine au moment de la lecture. Une écriture d'après
/// cette lecture ne peut jamais être envoyée à une connexion rouverte sous la même clé.
#[derive(Clone)]
pub struct MachineLease {
    machine: MachineKey,
    epoch: u64,
    backend: Arc<dyn Backend>,
}

impl MachineLease {
    pub fn machine(&self) -> &str {
        &self.machine
    }
}

impl PartialEq for MachineLease {
    fn eq(&self, other: &Self) -> bool {
        self.machine == other.machine && self.epoch == other.epoch && Arc::ptr_eq(&self.backend, &other.backend)
    }
}

impl Eq for MachineLease {}

impl std::fmt::Debug for MachineLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineLease").field("machine", &self.machine).field("epoch", &self.epoch).finish()
    }
}

impl AppState {
    /// Bail sur `machine` telle qu'elle est ouverte maintenant.
    pub fn machine_lease(&self, machine: &str) -> Result<MachineLease> {
        let (backend, epoch) = self.lease(machine)?;
        Ok(MachineLease { machine: machine.to_string(), epoch, backend })
    }

    /// La machine du bail est-elle toujours ouverte, à la même époque ?
    fn is_current(&self, lease: &MachineLease) -> bool {
        self.machines.read().unwrap().get(&lease.machine).is_some_and(|m| {
            m.epoch == lease.epoch && Arc::ptr_eq(&m.backend, &lease.backend)
        })
    }

    /// Après l'écriture ou à réception de son résultat par l'interface, le premier
    /// hôte peut avoir enregistré le fichier. Ne rien affirmer sur le nouvel hôte.
    pub fn check_save_lease(&self, lease: &MachineLease) -> Result<()> {
        if self.is_current(lease) {
            return Ok(());
        }
        Err(BackendError::Other(tr(
            "The connection changed during the save. Your changes may be on the previous host. Compare the file before saving again.",
            "La connexion a changé pendant l’enregistrement. L’hôte précédent a peut-être reçu les modifications. Compare le fichier avant de réessayer.",
        ).into()))
    }

    fn check_machine_lease(&self, lease: &MachineLease) -> Result<()> {
        if self.is_current(lease) {
            return Ok(());
        }
        Err(BackendError::Other(if lease.machine.starts_with("ssh:") {
            tr(
                "The SSH connection was closed or reopened since this state was read. Nothing was changed.",
                "La connexion SSH a été fermée ou rouverte depuis la lecture de cet état. Rien n'a été modifié.",
            )
            .into()
        } else {
            tr(
                "The machine was reset since this state was read. Nothing was changed.",
                "La machine a été réinitialisée depuis la lecture de cet état. Rien n'a été modifié.",
            )
            .into()
        }))
    }
}

pub async fn fs_read_dir(
    state: &AppState,
    machine: String,
    path: PathBuf,
) -> Result<Vec<DirEntry>> {
    state.backend_for(&machine)?.read_dir(&path).await
}

pub async fn fs_read_file(state: &AppState, machine: String, path: PathBuf) -> Result<String> {
    state.backend_for(&machine)?.read_file(&path).await
}

/// Lit sur la connexion choisie. Une reconnexion pendant la lecture invalide aussi le résultat.
pub async fn fs_read_file_leased(state: &AppState, lease: &MachineLease, path: PathBuf) -> Result<String> {
    state.check_machine_lease(lease)?;
    let result = lease.backend.read_file(&path).await;
    state.check_machine_lease(lease)?;
    result
}

pub async fn fs_write_file(
    state: &AppState,
    machine: String,
    path: PathBuf,
    contents: String,
) -> Result<()> {
    state.backend_for(&machine)?.write_file(&path, &contents).await
}

/// Enregistre `contents` seulement si le fichier correspond encore à `base` (version lue
/// à l'ouverture ou au dernier enregistrement) ; sinon `SaveOutcome::Conflict`, rien
/// n'est écrit.
pub async fn fs_save_file(
    state: &AppState,
    machine: String,
    path: PathBuf,
    contents: String,
    base: SaveBase,
) -> Result<SaveOutcome> {
    state.backend_for(&machine)?.save_file(&path, &contents, &base).await
}

/// Même condition sur le contenu que `fs_save_file`, avec la connexion de la lecture.
pub async fn fs_save_file_leased(
    state: &AppState,
    lease: &MachineLease,
    path: PathBuf,
    contents: String,
    base: SaveBase,
) -> Result<SaveOutcome> {
    state.check_machine_lease(lease)?;
    let result = lease.backend.save_file(&path, &contents, &base).await?;
    state.check_save_lease(lease)?;
    Ok(result)
}

pub async fn fs_list_files(
    state: &AppState,
    machine: String,
    root: PathBuf,
) -> Result<FileList> {
    state.backend_for(&machine)?.list_files(&root, MAX_LISTED_FILES).await
}

/// Vrai si `path` est un dossier lisible sur `machine` (montage d'une racine).
/// `false` seulement si le chemin n'existe pas ou n'est pas un dossier ; toute
/// autre cause (machine fermée, connexion perdue, erreur SFTP, accès refusé)
/// est une erreur : on ne sait pas si le dossier est là.
pub async fn fs_exists_dir(state: &AppState, machine: String, path: PathBuf) -> Result<bool> {
    exists_dir(state.backend_for(&machine)?.as_ref(), &path).await
}

async fn exists_dir(backend: &dyn Backend, path: &Path) -> Result<bool> {
    match backend.read_dir(path).await {
        Ok(_) => Ok(true),
        Err(BackendError::Io(e))
            if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Messages envoyés au frontend pendant une recherche.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SearchEvent {
    Matches { files: Vec<FileMatches> },
    Done(SearchSummary),
    InvalidPattern { message: String },
}

/// Regroupe les fichiers trouvés pour limiter le nombre de messages IPC.
struct ChannelSink {
    channel: Sink<SearchEvent>,
    pending: Mutex<(Vec<FileMatches>, usize, Instant)>,
}

const FLUSH_MATCHES: usize = 300;
const FLUSH_EVERY: Duration = Duration::from_millis(60);

impl ChannelSink {
    fn new(channel: Sink<SearchEvent>) -> Self {
        Self {
            channel,
            pending: Mutex::new((Vec::new(), 0, Instant::now())),
        }
    }

    fn flush(&self) {
        let files = {
            let mut pending = self.pending.lock().unwrap();
            pending.1 = 0;
            pending.2 = Instant::now();
            std::mem::take(&mut pending.0)
        };
        if !files.is_empty() {
            (self.channel)(SearchEvent::Matches { files });
        }
    }
}

impl SearchSink for ChannelSink {
    fn file(&self, matches: FileMatches) {
        let due = {
            let mut pending = self.pending.lock().unwrap();
            pending.1 += matches.matches.len();
            pending.0.push(matches);
            pending.1 >= FLUSH_MATCHES || pending.2.elapsed() >= FLUSH_EVERY
        };
        if due {
            self.flush();
        }
    }
}

/// Lance la recherche `id` sous `root`, sur `machine` ; les résultats arrivent
/// par `on_event`. Annule la recherche précédente de même `id`. Se termine
/// par `done` ou `invalidPattern`, sauf si elle a été annulée entre-temps.
pub async fn search_start(
    state: &AppState,
    id: u32,
    machine: String,
    root: PathBuf,
    query: SearchQuery,
    on_event: Sink<SearchEvent>,
) -> Result<()> {
    let backend = state.backend_for(&machine)?;
    let cancel = state.begin_search(id, &machine);
    let sink = Arc::new(ChannelSink::new(on_event.clone()));
    let outcome = backend.search(&root, &query, sink.clone(), cancel.clone()).await;
    state.end_search(id, &cancel);
    if cancel.is_cancelled() {
        return Ok(());
    }
    sink.flush();
    let event = match outcome {
        Ok(summary) => SearchEvent::Done(summary),
        Err(BackendError::InvalidPattern(message)) => SearchEvent::InvalidPattern { message },
        Err(e) => return Err(e),
    };
    on_event(event);
    Ok(())
}

pub fn search_cancel(state: &AppState, id: u32) {
    state.cancel_search(id);
}

// --- Terminaux ---------------------------------------------------------------

/// Messages d'un terminal, dans l'ordre : des sorties, puis une fin.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TerminalEvent {
    Output { data: String },
    Exit { code: Option<i32> },
}

/// Décode un flux UTF-8 découpé arbitrairement : une séquence coupée entre
/// deux lectures est gardée pour la suivante.
#[derive(Default)]
struct Utf8Stream(Vec<u8>);

impl Utf8Stream {
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let mut out = String::new();
        let mut start = 0;
        loop {
            match std::str::from_utf8(&self.0[start..]) {
                Ok(text) => {
                    out.push_str(text);
                    start = self.0.len();
                    break;
                }
                Err(e) => {
                    let valid = start + e.valid_up_to();
                    out.push_str(std::str::from_utf8(&self.0[start..valid]).unwrap_or_default());
                    match e.error_len() {
                        // Séquence incomplète en fin de tampon : attendre la suite.
                        None => {
                            start = valid;
                            break;
                        }
                        Some(len) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            start = valid + len;
                        }
                    }
                }
            }
        }
        self.0.drain(..start);
        out
    }
}

struct TerminalSink {
    id: u32,
    channel: Sink<TerminalEvent>,
    decoder: Mutex<Utf8Stream>,
    terminals: Terminals,
}

impl PtySink for TerminalSink {
    fn output(&self, data: &[u8]) {
        let text = self.decoder.lock().unwrap().decode(data);
        if !text.is_empty() {
            (self.channel)(TerminalEvent::Output { data: text });
        }
    }

    fn exit(&self, code: Option<i32>) {
        let ended = self.terminals.lock().unwrap().remove(&self.id);
        drop(ended);
        (self.channel)(TerminalEvent::Exit { code });
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    pub id: u32,
    pub shell: String,
    /// Réservé au rapprochement en mémoire des serveurs de ce terminal.
    #[serde(skip_serializing)]
    pub local_pid: Option<u32>,
}

/// Ouvre un shell sur `machine` dans `cwd` (absent : dossier personnel) ; sa
/// sortie arrive par `on_event`.
pub async fn terminal_spawn(
    state: &AppState,
    machine: String,
    cwd: Option<PathBuf>,
    cols: u16,
    rows: u16,
    on_event: Sink<TerminalEvent>,
) -> Result<TerminalInfo> {
    let options = PtyOptions {
        cwd,
        cols,
        rows,
        ..PtyOptions::default()
    };
    start_pty(state, &machine, options, on_event).await
}

/// Shell local uniquement, sur le dossier dont le daemon Bash a attesté l’identité.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub async fn terminal_spawn_verified(
    state: &AppState,
    folder: String,
    identity: String,
    cols: u16,
    rows: u16,
    on_event: Sink<TerminalEvent>,
) -> Result<TerminalInfo> {
    let (options, shell) = crate::backend::verified_terminal::options(folder, identity, cols, rows)?;
    let info = start_pty(state, LOCAL, options, on_event).await?;
    Ok(TerminalInfo { shell, ..info })
}

async fn start_pty(state: &AppState, machine: &str, options: PtyOptions, on_event: Sink<TerminalEvent>) -> Result<TerminalInfo> {
    let terminals = state.terminals.clone();
    let (id, pty) = state
        .spawn_terminal(machine, &options, |id| {
            Arc::new(TerminalSink {
                id,
                channel: on_event,
                decoder: Mutex::default(),
                terminals,
            })
        })
        .await?;
    Ok(TerminalInfo { id, shell: pty.shell_name(), local_pid: pty.local_process_id() })
}

fn terminal(state: &AppState, id: u32) -> Option<Arc<dyn Pty>> {
    state.terminals.lock().unwrap().get(&id).map(|(_, pty)| pty.clone())
}

pub async fn terminal_write(state: &AppState, id: u32, data: String) -> Result<()> {
    match terminal(state, id) {
        Some(pty) => pty.write(data.as_bytes()).await,
        None => Ok(()),
    }
}

pub async fn terminal_resize(
    state: &AppState,
    id: u32,
    cols: u16,
    rows: u16,
) -> Result<()> {
    match terminal(state, id) {
        Some(pty) => pty.resize(cols, rows).await,
        None => Ok(()),
    }
}

pub async fn terminal_kill(state: &AppState, id: u32) -> Result<()> {
    let pty = state.terminals.lock().unwrap().remove(&id).map(|(_, pty)| pty);
    match pty {
        Some(pty) => pty.kill().await,
        None => Ok(()),
    }
}

// --- Surveillance ------------------------------------------------------------

struct WatchChannel(Sink<WatchEvent>);

impl WatchSink for WatchChannel {
    fn event(&self, event: WatchEvent) {
        (self.0)(event);
    }
}

/// Surveille `root` sur `machine` sous l'identifiant `id` (remplace la
/// surveillance de même `id`). Un `watch_stop(id)` reçu pendant le démarrage
/// l'emporte : la surveillance est lâchée dès qu'elle est prête. Machine
/// fermée ou remplacée pendant le démarrage : erreur, rien n'est enregistré.
pub async fn watch_start(
    state: &AppState,
    id: u32,
    machine: String,
    root: PathBuf,
    on_event: Sink<WatchEvent>,
) -> Result<()> {
    state.start_watch(id, &machine, &root, Arc::new(WatchChannel(on_event))).await
}

pub fn watch_stop(state: &AppState, id: u32) {
    state.stop_watch(id);
}

// --- Git ---------------------------------------------------------------------

pub async fn git_discover(state: &AppState,
    machine: String, root: PathBuf) -> Result<Discovery> {
    Ok(git::discover(state.backend_for(&machine)?.as_ref(), &root).await)
}

pub async fn git_status(state: &AppState,
    machine: String, repo: PathBuf) -> Result<GitStatus> {
    git::status(state.backend_for(&machine)?.as_ref(), &repo).await
}

pub async fn git_stage(
    state: &AppState,
    machine: String,
    repo: PathBuf,
    paths: Vec<String>,
) -> Result<()> {
    git::stage(state.backend_for(&machine)?.as_ref(), &repo, &paths).await
}

pub async fn git_stage_all(state: &AppState,
    machine: String, repo: PathBuf) -> Result<()> {
    git::stage_all(state.backend_for(&machine)?.as_ref(), &repo).await
}

pub async fn git_unstage(
    state: &AppState,
    machine: String,
    repo: PathBuf,
    paths: Vec<String>,
) -> Result<()> {
    git::unstage(state.backend_for(&machine)?.as_ref(), &repo, &paths).await
}

pub async fn git_unstage_all(state: &AppState,
    machine: String, repo: PathBuf) -> Result<()> {
    git::unstage_all(state.backend_for(&machine)?.as_ref(), &repo).await
}

pub async fn git_discard(
    state: &AppState,
    machine: String,
    repo: PathBuf,
    tracked: Vec<String>,
    untracked: Vec<String>,
) -> Result<()> {
    git::discard(state.backend_for(&machine)?.as_ref(), &repo, &tracked, &untracked).await
}

pub async fn git_commit(
    state: &AppState,
    machine: String,
    repo: PathBuf,
    message: String,
) -> Result<GitOutput> {
    git::commit(state.backend_for(&machine)?.as_ref(), &repo, &message).await
}

pub async fn git_pull(state: &AppState,
    machine: String, repo: PathBuf) -> Result<GitOutput> {
    git::pull(state.backend_for(&machine)?.as_ref(), &repo).await
}

pub async fn git_push(state: &AppState,
    machine: String, repo: PathBuf) -> Result<GitOutput> {
    git::push(state.backend_for(&machine)?.as_ref(), &repo).await
}

/// `git_status`, avec le bail de la lecture : base des actions qui en découlent.
pub async fn git_status_leased(state: &AppState, machine: String, repo: PathBuf) -> Result<(MachineLease, GitStatus)> {
    let lease = state.machine_lease(&machine)?;
    let status = git::status(lease.backend.as_ref(), &repo).await?;
    Ok((lease, status))
}

/// État du panneau et objet à revalider au commit, issus de la même lecture de l'index.
pub async fn git_status_for_commit(
    state: &AppState,
    machine: String,
    repo: PathBuf,
) -> Result<(MachineLease, GitStatus, Option<git::CommitSnapshot>)> {
    let lease = state.machine_lease(&machine)?;
    let (status, snapshot) = git::status_for_commit(lease.backend.as_ref(), &repo).await?;
    state.check_machine_lease(&lease)?;
    Ok((lease, status, snapshot))
}

/// Le bail et l'index sont ceux du panneau, même si une connexion de même nom a été rouverte.
pub async fn git_commit_leased(
    state: &AppState,
    lease: &MachineLease,
    repo: PathBuf,
    snapshot: &git::CommitSnapshot,
    message: String,
) -> Result<GitOutput> {
    let guard = || state.check_machine_lease(lease);
    git::commit_guarded(lease.backend.as_ref(), &repo, snapshot, &message, &guard).await
}

/// Prépare, à l'ouverture de la confirmation, l'abandon des entrées affichées (lues sous
/// `lease`) : état relu et contenu retenu par le backend du bail (voir `git::discard_plan`).
pub async fn git_discard_plan(
    state: &AppState,
    lease: &MachineLease,
    repo: PathBuf,
    entries: Vec<git::porcelain::StatusEntry>,
) -> Result<git::DiscardPlan> {
    state.check_machine_lease(lease)?;
    git::discard_plan(lease.backend.as_ref(), &repo, entries).await
}

/// Abandon confirmé de `plan` sous `lease` : relu puis exécuté par le backend du bail,
/// refusé avant tout effet si la machine a été fermée ou rouverte, ou si un fichier a
/// changé depuis la confirmation (voir `git::discard_guarded`).
pub async fn git_discard_leased(state: &AppState, lease: &MachineLease, repo: PathBuf, plan: git::DiscardPlan) -> Result<()> {
    state.check_machine_lease(lease)?;
    let guard = || state.check_machine_lease(lease);
    git::discard_guarded(lease.backend.as_ref(), &repo, &plan, &guard).await
}

/// Destinations de push de la branche courante, lues par le backend du bail.
pub async fn git_push_probe(state: &AppState, lease: &MachineLease, repo: PathBuf) -> Result<git::PushProbe> {
    state.check_machine_lease(lease)?;
    git::push_probe(lease.backend.as_ref(), &repo).await
}

/// Push (ou publication, `publish`) de la destination confirmée `target`, par le
/// backend du bail ; refusé avant tout effet si la machine ou la destination ont changé.
pub async fn git_push_to(
    state: &AppState,
    lease: &MachineLease,
    repo: PathBuf,
    target: git::PushTarget,
    publish: bool,
) -> Result<GitOutput> {
    state.check_machine_lease(lease)?;
    let guard = || state.check_machine_lease(lease);
    git::push_to_guarded(lease.backend.as_ref(), &repo, &target, publish, &guard).await
}

pub async fn git_init(state: &AppState,
    machine: String, root: PathBuf) -> Result<()> {
    git::init(state.backend_for(&machine)?.as_ref(), &root).await
}

pub async fn git_show(
    state: &AppState,
    machine: String,
    repo: PathBuf,
    revision: Revision,
    path: String,
) -> Result<Option<String>> {
    git::show(state.backend_for(&machine)?.as_ref(), &repo, revision, &path).await
}

// --- Serveurs de langage ---------------------------------------------------------

struct LspChannel(Sink<LspEvent>);

impl LspSink for LspChannel {
    fn event(&self, event: LspEvent) {
        (self.0)(event);
    }
}

/// Démarre (ou retrouve) le serveur de la famille `key` (`rust`,
/// `typescript`…) pour `root`, sur `machine`. Ses messages arrivent par
/// `on_event`.
pub async fn lsp_start(
    state: &AppState,
    machine: String,
    root: String,
    key: String,
    on_event: Sink<LspEvent>,
) -> Result<StartOutcome> {
    let backend = state.backend_for(&machine)?;
    Ok(state
        .lsp
        .start(&machine, backend, &root, &key, Arc::new(LspChannel(on_event)))
        .await)
}

/// Messages JSON-RPC pour le serveur, écrits dans l'ordre.
pub async fn lsp_send(
    state: &AppState,
    server: u32,
    generation: u32,
    messages: Vec<serde_json::Value>,
) -> Result<()> {
    state
        .lsp
        .send(server, generation, &messages)
        .await
        .map_err(BackendError::Other)
}

/// Rend une référence au serveur obtenue par `lsp_start` ; il s'arrête quand
/// plus personne ne le tient.
pub fn lsp_stop(state: &AppState, server: u32) {
    state.lsp.release(server);
}

pub fn lsp_stop_all(state: &AppState) {
    state.lsp.stop_all();
}

/// État de chaque famille de serveurs sur `machine` (trouvé ou non, et où),
/// sans rien lancer. Pour la section « Langages » des réglages.
pub async fn lsp_detect(state: &AppState, machine: String) -> Result<Vec<FamilyDetection>> {
    Ok(servers::detect_all(state.backend_for(&machine)?, servers::LOOKUP_TIMEOUT).await)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use async_trait::async_trait;

    use super::*;
    use crate::backend::local::LocalBackend;

    /// Terminal ou surveillance factice : signale quand il est lâché.
    struct Probe(Arc<AtomicBool>);

    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    impl WatchHandle for Probe {}

    #[async_trait]
    impl Pty for Probe {
        fn shell_name(&self) -> String {
            "faux".into()
        }
        async fn write(&self, _: &[u8]) -> Result<()> {
            Ok(())
        }
        async fn resize(&self, _: u16, _: u16) -> Result<()> {
            Ok(())
        }
        async fn kill(&self) -> Result<()> {
            Ok(())
        }
    }

    fn probe() -> (Probe, Arc<AtomicBool>) {
        let dropped = Arc::new(AtomicBool::new(false));
        (Probe(dropped.clone()), dropped)
    }

    fn state() -> AppState {
        AppState::with_remote(Arc::new(LocalBackend), RemoteState::with_paths(None))
    }

    fn add_terminal(state: &AppState, id: u32, machine: &str, pty: Arc<dyn Pty>) {
        let (_, epoch) = state.lease(machine).unwrap();
        state.add_terminal(id, machine, epoch, pty).unwrap();
    }

    fn add_watch(state: &AppState, id: u32, machine: &str, handle: Box<dyn WatchHandle>) {
        let (_, epoch) = state.lease(machine).unwrap();
        let ticket = state.serial();
        let previous = state
            .watches
            .lock()
            .unwrap()
            .insert(id, (machine.to_string(), WatchSlot { ticket, handle: None }));
        drop(previous);
        state.finish_watch(id, machine, epoch, ticket, handle).unwrap();
    }

    struct NoSink;

    impl WatchSink for NoSink {
        fn event(&self, _: WatchEvent) {}
    }

    impl PtySink for NoSink {
        fn output(&self, _: &[u8]) {}
        fn exit(&self, _: Option<i32>) {}
    }

    /// Backend factice : le premier `watch`, `spawn_pty` ou `save_file` s'arrête jusqu'à
    /// ce que le test le libère ; `read_dir` échoue avec `failure`.
    struct Gated {
        entered: tokio::sync::Notify,
        gate: tokio::sync::Semaphore,
        blocking: AtomicBool,
        /// Drapeaux « lâché » des surveillances et terminaux rendus, dans l'ordre.
        made: Mutex<Vec<Arc<AtomicBool>>>,
        failure: fn() -> BackendError,
    }

    impl Gated {
        fn new() -> Arc<Self> {
            Self::failing(|| BackendError::Other("connexion SSH perdue".into()))
        }

        fn failing(failure: fn() -> BackendError) -> Arc<Self> {
            Arc::new(Self {
                entered: tokio::sync::Notify::new(),
                gate: tokio::sync::Semaphore::new(0),
                blocking: AtomicBool::new(true),
                made: Mutex::default(),
                failure,
            })
        }

        async fn make(&self) -> Probe {
            let (probe, dropped) = probe();
            self.made.lock().unwrap().push(dropped);
            if self.blocking.swap(false, Ordering::SeqCst) {
                self.entered.notify_one();
                self.gate.acquire().await.unwrap().forget();
            }
            probe
        }

        fn dropped(&self, i: usize) -> bool {
            self.made.lock().unwrap()[i].load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl Backend for Gated {
        async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> {
            Err((self.failure)())
        }
        async fn read_file(&self, _: &Path) -> Result<String> {
            unimplemented!()
        }
        async fn write_file(&self, _: &Path, _: &str) -> Result<()> {
            unimplemented!()
        }
        async fn save_file(&self, _: &Path, contents: &str, _: &SaveBase) -> Result<SaveOutcome> {
            let _probe = self.make().await;
            Ok(SaveOutcome::Saved(crate::backend::DiskVersion::of(contents.as_bytes())))
        }
        async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> {
            unimplemented!()
        }
        async fn search(&self, _: &Path, _: &SearchQuery, _: Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> {
            unimplemented!()
        }
        async fn exec(&self, _: &crate::backend::ExecRequest, _: CancelToken) -> Result<crate::backend::ExecOutput> {
            unimplemented!()
        }
        async fn spawn_pty(&self, _: &PtyOptions, _: Arc<dyn PtySink>) -> Result<Box<dyn Pty>> {
            Ok(Box::new(self.make().await))
        }
        async fn spawn_process(
            &self,
            _: &crate::backend::ProcessRequest,
            _: Arc<dyn crate::backend::ProcessSink>,
        ) -> Result<Box<dyn crate::backend::Process>> {
            unimplemented!()
        }
        async fn which(&self, _: &str) -> Result<Option<String>> {
            unimplemented!()
        }
        async fn watch(&self, _: &Path, _: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> {
            Ok(Box::new(self.make().await))
        }
    }

    const SSH: &str = "ssh:u@h:22";

    /// Lance `start_watch(id)` en tâche de fond, sur `SSH`.
    fn spawn_watch(state: &Arc<AppState>, id: u32) -> tokio::task::JoinHandle<Result<()>> {
        let state = state.clone();
        tokio::spawn(async move { state.start_watch(id, SSH, Path::new("/r"), Arc::new(NoSink)).await })
    }

    #[tokio::test]
    async fn watch_stopped_while_starting_is_dropped_not_registered() {
        let state = Arc::new(state());
        let backend = Gated::new();
        assert!(state.attach_machine(SSH, backend.clone()).is_none());
        let task = spawn_watch(&state, 5);
        backend.entered.notified().await;
        state.stop_watch(5);
        backend.gate.add_permits(1);
        task.await.unwrap().unwrap();
        assert!(backend.dropped(0), "lâchée dès qu'elle est prête");
        assert!(state.watches.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn watch_replaced_while_starting_keeps_the_newest() {
        let state = Arc::new(state());
        let backend = Gated::new();
        assert!(state.attach_machine(SSH, backend.clone()).is_none());
        let first = spawn_watch(&state, 5);
        backend.entered.notified().await;
        // Deuxième démarrage sous le même id, qui aboutit avant le premier.
        state.start_watch(5, SSH, Path::new("/r"), Arc::new(NoSink)).await.unwrap();
        backend.gate.add_permits(1);
        first.await.unwrap().unwrap();
        assert!(backend.dropped(0));
        assert!(!backend.dropped(1));
        assert!(state.watches.lock().unwrap()[&5].1.handle.is_some());
        state.stop_watch(5);
        assert!(backend.dropped(1));
    }

    #[tokio::test]
    async fn watch_on_a_machine_closed_while_starting_is_dropped_with_an_error() {
        type Close = fn(&AppState);
        let closers: [(&str, Close); 3] = [
            ("retirée", |s| drop(s.remove_machine(SSH))),
            ("remplacée", |s| drop(s.replace_machine(SSH, Arc::new(LocalBackend)))),
            ("arrêtée", |s| s.drop_machine(SSH)),
        ];
        for (what, close) in closers {
            let state = Arc::new(state());
            let backend = Gated::new();
            assert!(state.attach_machine(SSH, backend.clone()).is_none());
            let task = spawn_watch(&state, 5);
            backend.entered.notified().await;
            close(&state);
            backend.gate.add_permits(1);
            let err = task.await.unwrap().unwrap_err().to_string();
            assert!(err.contains("SSH connection closed"), "{what} : {err}");
            assert!(backend.dropped(0), "{what}");
            assert!(state.watches.lock().unwrap().is_empty(), "{what}");
        }
    }

    #[tokio::test]
    async fn terminal_on_a_machine_closed_while_spawning_is_killed() {
        let state = Arc::new(state());
        let backend = Gated::new();
        assert!(state.attach_machine(SSH, backend.clone()).is_none());
        let task = tokio::spawn({
            let state = state.clone();
            async move {
                let sink = |_| Arc::new(NoSink) as Arc<dyn PtySink>;
                state.spawn_terminal(SSH, &PtyOptions::default(), sink).await.map(|(id, _)| id)
            }
        });
        backend.entered.notified().await;
        // Reconnexion pendant l'ouverture : le terminal de l'ancienne connexion ne reste pas.
        drop(state.replace_machine(SSH, backend.clone()));
        backend.gate.add_permits(1);
        let err = task.await.unwrap().unwrap_err().to_string();
        assert!(err.contains("SSH connection closed"), "{err}");
        assert!(backend.dropped(0));
        assert!(state.terminals.lock().unwrap().is_empty());

        // Sans fermeture : enregistré.
        let sink = |_| Arc::new(NoSink) as Arc<dyn PtySink>;
        let (id, pty) = state.spawn_terminal(SSH, &PtyOptions::default(), sink).await.unwrap();
        drop(pty);
        assert!(terminal(&state, id).is_some());
        assert!(!backend.dropped(1));
    }

    #[tokio::test]
    async fn exists_dir_is_false_only_when_absent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(exists_dir(&LocalBackend, dir.path()).await.unwrap());
        assert!(!exists_dir(&LocalBackend, &dir.path().join("absent")).await.unwrap());
        assert!(!exists_dir(&LocalBackend, &file).await.unwrap(), "un fichier n'est pas un dossier");

        // Connexion perdue, accès refusé : on ne sait pas, c'est une erreur.
        let lost = exists_dir(Gated::new().as_ref(), Path::new("/r")).await.unwrap_err();
        assert!(lost.to_string().contains("connexion SSH perdue"));
        let denied = Gated::failing(|| {
            BackendError::Io(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "accès refusé : /r"))
        });
        assert!(exists_dir(denied.as_ref(), Path::new("/r")).await.is_err());
        let not_dir = Gated::failing(|| {
            BackendError::Io(std::io::Error::new(std::io::ErrorKind::NotADirectory, "pas un dossier : /r"))
        });
        assert!(!exists_dir(not_dir.as_ref(), Path::new("/r")).await.unwrap());
    }

    #[tokio::test]
    async fn a_reopened_machine_cannot_receive_an_edit_based_on_the_previous_connection() {
        let state = state();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "same bytes").unwrap();
        let backend: Arc<dyn Backend> = Arc::new(LocalBackend);
        assert!(state.attach_machine(SSH, backend.clone()).is_none());
        let lease = state.machine_lease(SSH).unwrap();
        let first = fs_read_file_leased(&state, &lease, file.clone()).await.unwrap();
        let base = SaveBase::Version(crate::backend::DiskVersion::of(first.as_bytes()));
        // Même objet de test, même hôte, même chemin, même texte. Seule l'époque change.
        drop(state.replace_machine(SSH, backend));
        assert!(fs_read_file_leased(&state, &lease, file.clone()).await.is_err());
        let result = fs_save_file_leased(&state, &lease, file.clone(), "stale".into(), base).await;
        assert!(result.unwrap_err().to_string().contains("SSH"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "same bytes");
        let current = state.machine_lease(SSH).unwrap();
        let result = fs_save_file_leased(&state, &current, file.clone(), "approved".into(), base).await;
        assert!(matches!(result, Ok(SaveOutcome::Saved(_))));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "approved");
    }

    #[tokio::test]
    async fn a_save_confirmed_by_a_previous_connection_is_not_a_clean_buffer() {
        let state = state();
        let old = Gated::new();
        let new = Gated::new();
        assert!(state.attach_machine(SSH, old.clone()).is_none());
        let lease = state.machine_lease(SSH).unwrap();
        let write = fs_save_file_leased(&state, &lease, "/r/a.txt".into(), "mes modifications".into(), SaveBase::Any);
        let reconnect = async {
            old.entered.notified().await;
            drop(state.replace_machine(SSH, new.clone()));
            old.gate.add_permits(1);
        };
        let (result, ()) = tokio::time::timeout(crate::test_wait::PATIENCE, async {
            tokio::join!(write, reconnect)
        }).await.unwrap();
        assert!(old.dropped(0));
        assert!(new.made.lock().unwrap().is_empty());
        let error = result.unwrap_err().to_string();
        assert!(error.contains("previous host"), "{error}");
        assert!(state.check_save_lease(&lease).is_err());
    }

    #[tokio::test]
    async fn save_file_on_the_local_machine_checks_the_version() {
        use crate::backend::{DiskState, DiskVersion};
        let state = state();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let local = || LOCAL.to_string();

        // Création, puis enregistrement sur la version lue.
        let r = fs_save_file(&state, local(), file.clone(), "v1".into(), SaveBase::Missing).await.unwrap();
        assert_eq!(r, SaveOutcome::Saved(DiskVersion::of(b"v1")));
        let read = fs_read_file(&state, local(), file.clone()).await.unwrap();
        let base = SaveBase::Version(DiskVersion::of(read.as_bytes()));
        assert!(matches!(fs_save_file(&state, local(), file.clone(), "v2".into(), base).await.unwrap(), SaveOutcome::Saved(_)));

        // L'ancienne version n'est plus sur le disque : conflit, rien d'écrit.
        let r = fs_save_file(&state, local(), file.clone(), "v3".into(), base).await.unwrap();
        assert_eq!(r, SaveOutcome::Conflict(DiskState::Present(DiskVersion::of(b"v2"))));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v2");

        // `fs_write_file` garde son contrat (sans contrôle), en écriture sûre.
        fs_write_file(&state, local(), file.clone(), "v4".into()).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v4");
    }

    fn error_of(result: Result<Arc<dyn Backend>>) -> String {
        match result {
            Ok(_) => panic!("erreur attendue"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn machines_are_looked_up_attached_once_and_local_stays() {
        let state = state();
        assert!(state.backend_for(LOCAL).is_ok());
        assert!(error_of(state.backend_for("ssh:u@h:22")).contains("SSH connection closed"));
        assert!(error_of(state.backend_for("ailleurs")).contains("Unknown machine: ailleurs"));

        assert!(state.attach_machine("ssh:u@h:22", Arc::new(LocalBackend)).is_none());
        // Deuxième rattachement de la même machine : refusé, rendu à l'appelant.
        assert!(state.attach_machine("ssh:u@h:22", Arc::new(LocalBackend)).is_some());
        assert!(state.backend_for("ssh:u@h:22").is_ok());
        assert!(state.remove_machine("ssh:u@h:22").is_some());
        assert!(state.backend_for("ssh:u@h:22").is_err());

        // La machine locale ne se retire jamais.
        assert!(state.remove_machine(LOCAL).is_none());
        assert!(state.backend_for(LOCAL).is_ok());
    }

    #[test]
    fn drop_machine_only_touches_its_machine() {
        let state = state();
        let ssh = "ssh:u@h:22";
        assert!(state.attach_machine(ssh, Arc::new(LocalBackend)).is_none());

        let (local_pty, local_pty_dropped) = probe();
        let (ssh_pty, ssh_pty_dropped) = probe();
        add_terminal(&state, 1, LOCAL, Arc::new(local_pty));
        add_terminal(&state, 2, ssh, Arc::new(ssh_pty));
        let (local_watch, local_watch_dropped) = probe();
        let (ssh_watch, ssh_watch_dropped) = probe();
        add_watch(&state, 1, LOCAL, Box::new(local_watch));
        add_watch(&state, 2, ssh, Box::new(ssh_watch));
        let local_search = state.begin_search(1, LOCAL);
        let ssh_search = state.begin_search(2, ssh);

        state.drop_machine(ssh);
        assert!(ssh_pty_dropped.load(Ordering::SeqCst));
        assert!(ssh_watch_dropped.load(Ordering::SeqCst));
        assert!(ssh_search.is_cancelled());
        assert!(!local_pty_dropped.load(Ordering::SeqCst));
        assert!(!local_watch_dropped.load(Ordering::SeqCst));
        assert!(!local_search.is_cancelled());
        assert!(terminal(&state, 1).is_some());
        assert!(terminal(&state, 2).is_none());
        // La machine elle-même reste ouverte (seul `remove_machine` la retire).
        assert!(state.backend_for(ssh).is_ok());

        state.shutdown();
        assert!(local_pty_dropped.load(Ordering::SeqCst));
        assert!(local_watch_dropped.load(Ordering::SeqCst));
        assert!(local_search.is_cancelled());
        assert!(state.backend_for(ssh).is_err());
        assert!(state.backend_for(LOCAL).is_ok());
    }

    #[test]
    fn reset_machines_closes_ssh_and_keeps_local() {
        let state = state();
        let (a, b) = ("ssh:u@h:22", "ssh:v@k:2222");
        assert!(state.attach_machine(a, Arc::new(LocalBackend)).is_none());
        assert!(state.attach_machine(b, Arc::new(LocalBackend)).is_none());
        let (ssh_pty, ssh_pty_dropped) = probe();
        let (local_pty, local_pty_dropped) = probe();
        add_terminal(&state, 1, a, Arc::new(ssh_pty));
        add_terminal(&state, 2, LOCAL, Arc::new(local_pty));

        state.reset_machines();
        assert!(state.backend_for(a).is_err());
        assert!(state.backend_for(b).is_err());
        assert!(state.backend_for(LOCAL).is_ok());
        assert!(ssh_pty_dropped.load(Ordering::SeqCst));
        // Le frontend a perdu la trace des terminaux locaux : arrêtés aussi.
        assert!(local_pty_dropped.load(Ordering::SeqCst));
        assert_eq!(state.machines.read().unwrap().len(), 1);
    }

    #[test]
    fn shutdown_closes_the_store() {
        let state = state();
        *state.store.lock().unwrap() = Some(Store::open_in_memory().unwrap());
        state.shutdown();
        assert!(state.store.lock().unwrap().is_none());
    }

    #[test]
    fn searches_and_watches_are_per_id() {
        let state = state();
        let first = state.begin_search(1, LOCAL);
        let other = state.begin_search(2, LOCAL);
        // Même id : la précédente est annulée, l'autre continue.
        let second = state.begin_search(1, LOCAL);
        assert!(first.is_cancelled());
        assert!(!other.is_cancelled());
        // La fin de l'ancienne n'oublie pas la nouvelle.
        state.end_search(1, &first);
        state.cancel_search(1);
        assert!(second.is_cancelled());
        state.end_search(2, &other);
        assert!(state.searches.lock().unwrap().is_empty());

        let (a, a_dropped) = probe();
        let (b, b_dropped) = probe();
        add_watch(&state, 7, LOCAL, Box::new(a));
        add_watch(&state, 7, LOCAL, Box::new(b));
        assert!(a_dropped.load(Ordering::SeqCst), "remplacée par la même id");
        state.stop_watch(7);
        assert!(b_dropped.load(Ordering::SeqCst));
    }

    // --- Git sous bail -----------------------------------------------------------------

    use crate::git::fake::{porcelain as fake_status, FakeGit, FakeRepo};
    use crate::git::PushProbe;

    /// Dépôt `/r` sur `SSH` avec un fichier modifié et un non suivi.
    fn leased_repo(state: &AppState) -> Arc<FakeGit> {
        let git = FakeGit::new(FakeRepo { status: fake_status(&[(".M", "a.txt")], &["n.tmp"]), ..FakeRepo::tracking() });
        assert!(state.attach_machine(SSH, git.clone()).is_none());
        git
    }

    /// Plan d'abandon de `a.txt` et `n.tmp`, pris sous `lease`.
    fn plan_leased(state: &AppState, lease: &MachineLease) -> Result<crate::git::DiscardPlan> {
        // L'état affiché, lu par le backend du bail (jamais par une connexion rouverte).
        let status = futures::executor::block_on(crate::git::status(lease.backend.as_ref(), Path::new("/r")))?;
        let entries = status.entries.into_iter().map(|e| e.entry).collect();
        futures::executor::block_on(git_discard_plan(state, lease, "/r".into(), entries))
    }

    #[test]
    fn git_commit_refuse_la_reconnexion_pendant_la_relecture() {
        let state = Arc::new(state());
        let git = leased_repo(&state);
        let oid = "a".repeat(40);
        git.repo.lock().unwrap().status = format!(
            "# branch.oid (initial)\0# branch.head main\x001 A. N... 000000 100644 100644 {} {oid} fichier\0",
            "0".repeat(40)
        ).into_bytes();
        let (lease, _, snapshot) = futures::executor::block_on(git_status_for_commit(&state, SSH.into(), "/r".into())).unwrap();
        let weak = Arc::downgrade(&state);
        let other = FakeGit::new(git.repo.lock().unwrap().clone());
        let next = other.clone();
        git.on_call(move |args, _| {
            if let Some(state) = weak.upgrade().filter(|_| args[0] == "status") {
                drop(state.replace_machine(SSH, next.clone()));
            }
        });
        let error = futures::executor::block_on(git_commit_leased(
            &state, &lease, "/r".into(), &snapshot.unwrap(), "test".into(),
        )).unwrap_err();
        assert!(error.to_string().contains("closed or reopened"), "{error}");
        assert!(git.effects().is_empty());
        assert!(other.calls.lock().unwrap().is_empty());
    }

    fn discard_leased(state: &AppState, lease: &MachineLease) -> Result<()> {
        let plan = plan_leased(state, lease)?;
        futures::executor::block_on(git_discard_leased(state, lease, "/r".into(), plan))
    }

    #[test]
    fn git_lease_refuses_a_reconnected_machine_with_the_same_key() {
        let state = state();
        let old = leased_repo(&state);
        let (lease, status) =
            futures::executor::block_on(git_status_leased(&state, SSH.into(), "/r".into())).unwrap();
        assert_eq!(status.entries.len(), 2);

        // Reconnexion A -> A : même clé, même chemin, même contenu. Le bail ne la suit pas.
        let new = leased_repo_replacing(&state, &old);
        let err = discard_leased(&state, &lease).unwrap_err().to_string();
        assert!(err.contains("closed or reopened"), "{err}");
        let probe = futures::executor::block_on(git_push_probe(&state, &lease, "/r".into()));
        assert!(probe.is_err());
        let PushProbe::Upstream(target) = futures::executor::block_on(crate::git::push_probe(old.as_ref(), Path::new("/r"))).unwrap() else {
            panic!()
        };
        assert!(futures::executor::block_on(git_push_to(&state, &lease, "/r".into(), target.clone(), false)).is_err());
        assert!(old.effects().is_empty() && new.effects().is_empty());
        assert!(new.calls.lock().unwrap().is_empty(), "le nouveau backend n'est jamais résolu");

        // Machine fermée : idem, et un bail repris sur la nouvelle connexion fonctionne.
        let fresh = state.machine_lease(SSH).unwrap();
        assert_ne!(fresh, lease);
        discard_leased(&state, &fresh).unwrap();
        assert!(futures::executor::block_on(git_push_to(&state, &fresh, "/r".into(), target, false)).unwrap().ok);
        assert_eq!(new.effects().len(), 3);
        drop(state.remove_machine(SSH));
        assert!(discard_leased(&state, &fresh).is_err());
        assert_eq!(new.effects().len(), 3);
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let err = discard_leased(&state, &fresh).unwrap_err().to_string();
            assert_eq!(err, "La connexion SSH a été fermée ou rouverte depuis la lecture de cet état. Rien n'a été modifié.");
        });
    }

    /// Remplace la machine `SSH` par un autre faux git au même état.
    fn leased_repo_replacing(state: &AppState, old: &FakeGit) -> Arc<FakeGit> {
        let new = FakeGit::new(old.repo.lock().unwrap().clone());
        assert!(state.replace_machine(SSH, new.clone()).is_some());
        new
    }

    #[test]
    fn git_lease_reconnection_during_the_action_stops_before_effect() {
        // La reconnexion survient pendant la relecture qui précède l'effet.
        for step in ["status", "hash-object", "for-each-ref"] {
            let state = Arc::new(state());
            let git = leased_repo(&state);
            let lease = state.machine_lease(SSH).unwrap();
            let target = match futures::executor::block_on(git_push_probe(&state, &lease, "/r".into())).unwrap() {
                PushProbe::Upstream(t) => t,
                other => panic!("{other:?}"),
            };
            let plan = plan_leased(&state, &lease).unwrap();
            let weak = Arc::downgrade(&state);
            git.on_call(move |args, _| {
                if let Some(state) = weak.upgrade().filter(|_| args[0] == step) {
                    drop(state.replace_machine(SSH, Arc::new(LocalBackend)));
                }
            });
            let result = if step != "for-each-ref" {
                futures::executor::block_on(git_discard_leased(&state, &lease, "/r".into(), plan))
            } else {
                futures::executor::block_on(git_push_to(&state, &lease, "/r".into(), target, false)).map(|_| ())
            };
            let err = result.unwrap_err().to_string();
            assert!(err.contains("closed or reopened"), "{step} : {err}");
            assert!(git.effects().is_empty(), "{step}");
        }
    }

    #[test]
    fn utf8_stream_handles_split_sequences() {
        let text = "é😀a";
        let mut stream = Utf8Stream::default();
        let mut out = String::new();
        for byte in text.as_bytes() {
            out.push_str(&stream.decode(std::slice::from_ref(byte)));
        }
        assert_eq!(out, text);

        // Octet invalide au milieu : remplacé, la suite passe.
        let mut stream = Utf8Stream::default();
        assert_eq!(stream.decode(b"a\xffb"), "a\u{FFFD}b");
        // Séquence incomplète gardée pour la suite.
        assert_eq!(stream.decode(&[0xc3]), "");
        assert_eq!(stream.decode(&[0xa9]), "é");
    }
}
