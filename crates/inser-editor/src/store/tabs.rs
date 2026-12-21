//! Onglets et groupes d'éditeurs côté store : ouvrir, activer, fermer, diviser, déplacer,
//! enregistrer, comparer au disque (stores/workspace.ts).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{Context, Task};
use inser_core::Core;
use inser_core::backend::{BackendError, DiskState, DiskVersion, SaveBase, SaveOutcome};
use inser_core::commands::{self, MachineLease};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::core::CoreHandle;
use inser_ui::workspace::{FileKey, FolderStatus};

use super::{Buffer, DiskNotice, EditorStore, NoticeKind, StoreEvent, normalize, on_core};
use crate::layout::tree::{Edge, Path, Rect, fit_layout, resize};
use crate::model::{
    Cursor, DiffSide, DiffSource, DiffSpec, Eol, GroupId, Tab, TabDestination, TabKey, TabKind, without_pending_active,
};
use crate::paths::base_name;

/// Texte au moment de la commande, indépendant des frappes suivantes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub text: String,
    pub eol: Eol,
}

impl Snapshot {
    pub fn contents(&self) -> String {
        if self.eol == Eol::Crlf { self.text.replace('\n', "\r\n") } else { self.text.clone() }
    }
}

#[derive(Debug)]
pub(crate) struct Writing {
    ticket: u64,
    mark: u64,
    pub snapshot: Snapshot,
}

/// Requêtes arrivées pendant une écriture.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Pending {
    /// La dernière version dont l'enregistrement a été explicitement demandé.
    pub again: Option<Snapshot>,
    /// Comparaison au disque reportée : relancée à la fin de celui-ci.
    pub recheck: bool,
}

/// Version du disque sur laquelle repose chaque document, et enregistrements en cours
/// (un seul à la fois par fichier).
#[derive(Debug, Default)]
pub(crate) struct SaveBook {
    bases: HashMap<FileKey, SaveBase>,
    connections: HashMap<FileKey, MachineLease>,
    /// Une lecture plus ancienne ne peut ni effacer un conflit récent ni rendre l'onglet propre.
    observations: HashMap<FileKey, u64>,
    /// Numéro du dernier changement de référence, par fichier : un résultat obtenu sur
    /// une référence remplacée entre-temps est périmé.
    marks: HashMap<FileKey, u64>,
    next_mark: u64,
    saving: HashMap<FileKey, (u64, Pending)>,
}

impl SaveBook {
    /// Version attendue sur le disque. Inconnue : le fichier ne doit pas exister, un
    /// fichier présent donne un conflit plutôt qu'un écrasement.
    pub fn base(&self, file: &FileKey) -> SaveBase {
        self.bases.get(file).copied().unwrap_or(SaveBase::Missing)
    }

    pub fn set_base(&mut self, file: &FileKey, base: SaveBase) {
        // Une relecture ou une résolution de conflit annule les demandes de l'ancienne version.
        if let Some((_, pending)) = self.saving.get_mut(file) {
            pending.again = None;
        }
        self.observations.remove(file);
        self.bases.insert(file.clone(), base);
        self.next_mark += 1;
        self.marks.insert(file.clone(), self.next_mark);
    }

    pub fn mark(&self, file: &FileKey) -> u64 {
        self.marks.get(file).copied().unwrap_or(0)
    }

    pub fn observe(&mut self, file: &FileKey) -> u64 {
        self.next_mark += 1;
        self.observations.insert(file.clone(), self.next_mark);
        self.next_mark
    }

    pub fn latest(&self, file: &FileKey, number: u64) -> bool {
        self.observations.get(file) == Some(&number)
    }

    /// Un document rouvert sous le même chemin a son propre ticket d'écriture.
    pub fn begin(&mut self, file: &FileKey, snapshot: Snapshot) -> Option<Writing> {
        if let Some((_, pending)) = self.saving.get_mut(file) {
            pending.again = Some(snapshot);
            return None;
        }
        self.next_mark += 1;
        let ticket = self.next_mark;
        self.saving.insert(file.clone(), (ticket, Pending::default()));
        Some(Writing { ticket, mark: self.mark(file), snapshot })
    }

    pub fn finish(&mut self, file: &FileKey, writing: &Writing) -> Option<Pending> {
        if self.saving.get(file)?.0 != writing.ticket {
            return None;
        }
        self.observations.remove(file);
        self.saving.remove(file).map(|(_, p)| p)
    }

    /// Vrai si un enregistrement est en cours : la comparaison au disque attendra sa fin.
    pub fn defer_check(&mut self, file: &FileKey) -> bool {
        match self.saving.get_mut(file) {
            Some((_, p)) => {
                p.recheck = true;
                true
            }
            None => false,
        }
    }

    /// Document fermé : sa référence est oubliée (une réouverture la relit).
    pub fn forget(&mut self, file: &FileKey) {
        self.bases.remove(file);
        self.connections.remove(file);
        self.observations.remove(file);
        self.marks.remove(file);
        self.saving.remove(file);
    }
}

/// Empreinte du fichier avant normalisation, calculée avec la lecture sur le runtime de Core.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DiskText {
    text: String,
    version: DiskVersion,
    eol: Eol,
}

impl DiskText {
    pub fn new(raw: String) -> Self {
        let version = DiskVersion::of(raw.as_bytes());
        let eol = Eol::of(&raw);
        let text = if raw.contains('\r') { normalize(&raw) } else { raw };
        Self { text, version, eol }
    }
}

/// Lecture d'un fichier ouvert sur le disque.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DiskRead {
    Text(DiskText),
    Missing,
    Failed(String),
}

impl DiskRead {
    pub fn state(&self) -> Option<DiskState> {
        match self {
            DiskRead::Text(t) => Some(DiskState::Present(t.version)),
            DiskRead::Missing => Some(DiskState::Missing),
            DiskRead::Failed(_) => None,
        }
    }
}

/// Ce que devient un onglet après une lecture du disque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiskCheck {
    /// Le disque est toujours la référence.
    Unchanged,
    /// Illisible, ou supprimé sous un onglet propre : l'onglet garde son contenu ; un
    /// enregistrement constatera le conflit.
    Keep,
    /// Le disque a le texte de l'onglet : il devient la référence.
    Adopt,
    /// Onglet propre : le contenu du disque le remplace.
    Reload,
    /// Onglet modifié : conflit à résoudre.
    Notice(NoticeKind),
}

/// Ne copie le texte de la vue que si l'empreinte a changé.
pub(crate) fn classify_check(read: &DiskRead, base: &SaveBase, buffer: impl FnOnce() -> Option<String>, dirty: bool) -> DiskCheck {
    let Some(state) = read.state() else { return DiskCheck::Keep };
    if base.accepts(&state) {
        return DiskCheck::Unchanged;
    }
    match read {
        DiskRead::Text(t) if buffer().as_deref() == Some(&t.text) => DiskCheck::Adopt,
        DiskRead::Text(_) if !dirty => DiskCheck::Reload,
        DiskRead::Text(_) => DiskCheck::Notice(NoticeKind::Changed),
        DiskRead::Missing if dirty => DiskCheck::Notice(NoticeKind::Deleted),
        _ => DiskCheck::Keep,
    }
}

/// Nature d'un conflit d'après l'état trouvé sur le disque.
pub(crate) fn notice_kind(state: &DiskState) -> NoticeKind {
    match state {
        DiskState::Missing => NoticeKind::Deleted,
        DiskState::Present(_) => NoticeKind::Changed,
    }
}

/// Ajoute ou remplace l'avis d'un fichier. Un avis fermé le reste tant que le disque
/// n'a pas changé depuis, sauf si `show`.
pub(crate) fn upsert_notice(notices: &mut Vec<DiskNotice>, mut notice: DiskNotice, show: bool) {
    notice.save_failed = show;
    let index = notices.iter().position(|n| n.file == notice.file);
    if let Some(i) = index {
        let old = notices.remove(i);
        let same = old.disk == notice.disk && old.reconnected == notice.reconnected;
        notice.hidden = old.hidden && !show && same;
        notice.save_failed |= old.save_failed && same;
    }
    // Un seul avis est visible. L'échec d'un enregistrement demandé passe devant.
    notices.insert(if show { 0 } else { index.unwrap_or(notices.len()) }, notice);
}

/// « Garder ma version » : la version constatée devient la référence.
pub(crate) fn keep_mine(notice: &DiskNotice) -> SaveBase {
    match notice.disk {
        DiskState::Missing => SaveBase::Missing,
        DiskState::Present(v) => SaveBase::Version(v),
    }
}

/// Une tentative d'enregistrement ne peut pas réutiliser l'ancien bail SSH.
/// L'utilisateur doit pouvoir retrouver les actions de l'avis même après l'avoir masqué.
pub(crate) fn show_reconnection(notices: &mut Vec<DiskNotice>, file: &FileKey) -> bool {
    let Some(i) = notices.iter().position(|n| &n.file == file && n.reconnected.is_some()) else { return false };
    let mut notice = notices.remove(i);
    notice.hidden = false;
    notice.save_failed = true;
    notices.insert(0, notice);
    true
}

/// Versions capturées par « Comparer » : en mémoire seulement, jamais dans la session.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Capture {
    pub id: u64,
    version: DiskVersion,
    /// Version du disque signalée par l'avis.
    pub disk: Arc<str>,
    /// Texte non enregistré au moment de la demande.
    pub mine: Arc<str>,
}

/// Demandes de comparaison en cours (la dernière seule compte) et captures montrées.
#[derive(Debug, Default)]
pub(crate) struct CompareBook {
    next: u64,
    asked: HashMap<FileKey, u64>,
    shown: HashMap<FileKey, Capture>,
}

impl CompareBook {
    /// Nouvelle demande : une lecture plus ancienne du même fichier devient périmée.
    pub fn ask(&mut self, file: &FileKey) -> u64 {
        self.next += 1;
        self.asked.insert(file.clone(), self.next);
        self.next
    }

    /// Vrai si `ticket` est la dernière demande du fichier (elle est alors consommée).
    pub fn answer(&mut self, file: &FileKey, ticket: u64) -> bool {
        if self.asked.get(file) != Some(&ticket) {
            return false;
        }
        self.asked.remove(file);
        true
    }

    /// La fermeture du document ou de sa comparaison annule la lecture, même si
    /// le même chemin est rouvert avant la réponse du serveur.
    pub fn forget(&mut self, file: &FileKey) {
        self.asked.remove(file);
        self.shown.remove(file);
    }

    pub fn show(&mut self, file: &FileKey, ticket: u64, disk: DiskText, mine: String) -> u64 {
        self.shown.insert(file.clone(), Capture { id: ticket, version: disk.version, disk: disk.text.into(), mine: mine.into() });
        ticket
    }

    pub fn stale(&self, n: &DiskNotice) -> bool {
        self.shown.get(&n.file).is_some_and(|c| n.disk != DiskState::Present(c.version))
    }

    /// Capture `id` du fichier ; absente si remplacée ou oubliée.
    pub fn capture(&self, file: &FileKey, id: u64) -> Option<&Capture> {
        self.shown.get(file).filter(|c| c.id == id)
    }

}

/// Suite d'une lecture demandée par « Comparer ».
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CompareOutcome {
    /// La version signalée : à montrer.
    Show(DiskText),
    /// Conflit résolu pendant la lecture : plus rien à comparer.
    Drop,
    /// Le disque ou l'avis a changé depuis : la version signalée n'existe plus.
    ChangedAgain,
    /// Le fichier n'existe plus (à ne pas confondre avec un fichier vide).
    Deleted,
    Failed(String),
    /// La connexion n'est plus celle de l'avis : résultat écarté.
    Reconnected,
}

/// Juge une lecture de « Comparer » : `asked` est l'avis au moment de la demande, `now`
/// celui d'aujourd'hui, `expected` le bail utilisé pour lire, `current` le bail actuel.
pub(crate) fn compare_outcome(
    asked: &DiskNotice,
    now: Option<&DiskNotice>,
    expected: &MachineLease,
    current: Option<&MachineLease>,
    read: DiskRead,
) -> CompareOutcome {
    let Some(now) = now else { return CompareOutcome::Drop };
    if current != Some(expected) {
        return CompareOutcome::Reconnected;
    }
    if now.disk != asked.disk || now.reconnected != asked.reconnected {
        return CompareOutcome::ChangedAgain;
    }
    match read {
        DiskRead::Text(t) if asked.disk == DiskState::Present(t.version) => CompareOutcome::Show(t),
        DiskRead::Text(_) => CompareOutcome::ChangedAgain,
        DiskRead::Missing => CompareOutcome::Deleted,
        DiskRead::Failed(e) => CompareOutcome::Failed(e),
    }
}

/// Bail avec lequel lire la version signalée : celui de la reconnexion si l'avis en
/// vient, sinon celui du document.
pub(crate) fn compare_lease(notice: &DiskNotice, bound: Option<&MachineLease>) -> Option<MachineLease> {
    notice.reconnected.clone().or_else(|| bound.cloned())
}

/// Lit un fichier ouvert sur le disque.
async fn read_disk(core: &Arc<Core>, file: &FileKey, lease: &MachineLease) -> DiskRead {
    let (lease, path) = (lease.clone(), PathBuf::from(&file.path));
    let r = on_core(core, move |c| async move {
        commands::fs_read_file_leased(&c.app, &lease, path).await.map(DiskText::new)
    }).await;
    match r {
        Some(Ok(text)) => DiskRead::Text(text),
        Some(Err(BackendError::Io(e))) if e.kind() == std::io::ErrorKind::NotFound => DiskRead::Missing,
        Some(Err(e)) => DiskRead::Failed(e.to_string()),
        None => DiskRead::Failed(tr("task interrupted", "tâche interrompue").into()),
    }
}

impl EditorStore {
    /// Applique un changement de groupes ; le curseur suit le groupe actif.
    fn after_arrange(&mut self, before: GroupId, cx: &mut Context<Self>) {
        if self.g.active != before {
            self.sync_cursor(cx);
        }
        cx.notify();
    }

    /// La barre d'état prend le curseur de la vue active du groupe actif.
    pub(crate) fn sync_cursor(&mut self, cx: &mut Context<Self>) {
        let group = self.g.active;
        if let Some(key) = self.g.active_tab().cloned()
            && let Some(c) = self.view_cursor(&key, group, cx)
        {
            self.cursor = c;
        }
    }

    /// L'utilisateur a choisi l'onglet actif du groupe `group` : un onglet en attente
    /// marqué actif ne le lui reprendra pas.
    fn user_activated(&mut self, group: GroupId) {
        self.pending = without_pending_active(&self.pending, group, self.g.active);
    }

    /// Ouvre (ou réactive) un fichier dans le groupe actif ; `target` montre une position.
    pub fn open_file(&mut self, file: FileKey, target: Option<Cursor>, cx: &mut Context<Self>) -> Task<()> {
        let group = self.g.active;
        self.user_activated(group);
        if let Some(twin) = self.g.find(&file, TabKind::File) {
            let before = self.g.active;
            self.g.add_to_group(group, &twin, true, None);
            if let Some(t) = target {
                self.reveals.insert((group, twin.file().clone()), t);
            }
            self.focus_request = true;
            self.after_arrange(before, cx);
            return Task::ready(());
        }
        let open = self.open_tab(group, file.clone(), target, true, true, cx);
        cx.spawn(async move |this, cx| {
            if let Err(e) = open.await {
                this.update(cx, |this, cx| this.show_error(tr_format!("{}: {e}", "{} : {e}", base_name(&file.path)), cx)).ok();
            }
        })
    }

    /// Ouvre un fichier en sélectionnant la plage `start..end` (`OpenFile` avec `end_line`).
    pub fn open_file_range(&mut self, file: FileKey, start: Cursor, end: Cursor, cx: &mut Context<Self>) -> Task<()> {
        self.reveal_end = Some((file.clone(), end));
        self.open_file(file, Some(start), cx)
    }

    /// Lit le fichier et l'ajoute au groupe `group` (le groupe actif s'il n'existe plus).
    pub(crate) fn open_tab(
        &mut self,
        group: GroupId,
        file: FileKey,
        target: Option<Cursor>,
        activate: bool,
        focus: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let core = CoreHandle::get(cx);
        let (m, p) = (file.machine.clone(), file.path.clone());
        let started = self.epoch;
        cx.spawn(async move |this, cx| {
            let (text, lease) = on_core(&core, move |c| async move {
                let lease = c.app.machine_lease(&m).map_err(|e| e.to_string())?;
                let text = commands::fs_read_file_leased(&c.app, &lease, PathBuf::from(p)).await.map_err(|e| e.to_string())?;
                Ok::<_, String>((DiskText::new(text), lease))
            })
            .await
            .unwrap_or_else(|| Err(tr("task interrupted", "tâche interrompue").into()))?;
            this.update(cx, |this, cx| {
                if this.epoch != started {
                    return;
                }
                let before = this.g.active;
                // Deux clics rapides : le premier a déjà créé l'onglet pendant la lecture.
                if let Some(twin) = this.g.find(&file, TabKind::File) {
                    let id = this.g.add_to_group(group, &twin, activate, None);
                    if let Some(t) = target {
                        this.reveals.insert((id, twin.file().clone()), t);
                    }
                } else {
                    this.disk_text.insert(file.clone(), text.text.clone());
                    this.saves.connections.insert(file.clone(), lease);
                    this.saves.set_base(&file, SaveBase::Version(text.version));
                    let key = TabKey::File(file.clone());
                    let mut tab = Tab::new(key.clone());
                    tab.eol = text.eol;
                    this.buffers.insert(file.clone(), Buffer::new(text.text));
                    this.g.files.insert(key.clone(), tab);
                    let id = this.g.add_to_group(group, &key, activate, None);
                    if let Some(t) = target {
                        this.reveals.insert((id, file.clone()), t);
                    }
                    cx.emit(StoreEvent::DocChanged(file.clone()));
                }
                if focus {
                    this.focus_request = true;
                }
                this.after_arrange(before, cx);
            })
            .map_err(|e| e.to_string())
        })
    }

    /// Ouvre (ou réactive) un onglet de diff dans le groupe actif.
    pub fn open_diff(&mut self, wanted: TabKey, spec: DiffSpec, cx: &mut Context<Self>) {
        let TabKind::Diff(side) = wanted.kind() else { return };
        let key = self.g.find(&spec.file, TabKind::Diff(side)).unwrap_or(wanted);
        let mut info = self.g.files.get(&key).cloned().unwrap_or_else(|| Tab::new(key.clone()));
        info.diff = Some(spec);
        self.g.files.insert(key.clone(), info);
        let group = self.g.active;
        self.user_activated(group);
        self.g.add_to_group(group, &key, true, None);
        self.focus_request = true;
        cx.notify();
    }

    /// Ouvre (ou réactive, sans le dupliquer) l'aperçu de `file`, ici ou à côté.
    pub fn open_preview(&mut self, file: FileKey, side: bool, cx: &mut Context<Self>) {
        let before = self.g.active;
        let target = self.g.open_preview(&file, side, self.groups_box);
        self.user_activated(target);
        self.after_arrange(before, cx);
    }

    /// Active l'onglet `key` du groupe `group`, qui reçoit le focus.
    pub fn activate(&mut self, group: GroupId, key: &TabKey, cx: &mut Context<Self>) {
        if !self.g.groups.get(&group).is_some_and(|g| g.tabs.contains(key)) {
            return;
        }
        self.user_activated(group);
        let before = self.g.active;
        self.g.activate(group, key);
        self.focus_request = true;
        self.after_arrange(before, cx);
        self.sync_cursor(cx);
    }

    /// Donne le focus au groupe `id`.
    pub fn focus_group(&mut self, id: GroupId, cx: &mut Context<Self>) {
        if self.g.active == id || !self.g.groups.contains_key(&id) {
            return;
        }
        let before = self.g.active;
        self.g.focus_group(id);
        self.after_arrange(before, cx);
    }

    /// Onglet suivant (1) ou précédent (-1) du groupe actif, en boucle.
    pub fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let group = self.g.active;
        self.user_activated(group);
        self.g.cycle_tab(step);
        self.focus_request = true;
        self.sync_cursor(cx);
        cx.notify();
    }

    /// Ferme des vues sans confirmation (groupes vidés retirés si `prune`).
    pub(crate) fn close_views(&mut self, views: &[(GroupId, TabKey)], prune: bool, cx: &mut Context<Self>) {
        let before = self.g.active;
        let (ops, gone) = self.g.close_views(views, prune);
        self.apply_view_ops(ops, cx);
        let mut orphans = HashSet::new();
        if !gone.is_empty() {
            // Document fermé : sa comparaison capturée (texte non enregistré) part avec lui.
            orphans = gone
                .iter()
                .filter_map(|k| match k {
                    TabKey::File(f) => Some(TabKey::Diff(DiffSide::Disk, f.clone())),
                    _ => None,
                })
                .filter(|k| self.g.files.contains_key(k))
                .collect();
            for key in &gone {
                if let TabKey::File(f) | TabKey::Diff(DiffSide::Disk, f) = key {
                    self.compares.forget(f);
                }
            }
            let gone: HashSet<&TabKey> = gone.iter().collect();
            self.notices.retain(|n| !gone.contains(&TabKey::File(n.file.clone())));
        }
        self.after_arrange(before, cx);
        self.drop_tabs(&orphans, prune, cx);
    }

    /// Ferme des onglets dans tous les groupes, sans confirmation.
    pub(crate) fn drop_tabs(&mut self, keys: &HashSet<TabKey>, prune: bool, cx: &mut Context<Self>) {
        if keys.is_empty() {
            return;
        }
        let views = self.g.views_of_keys(keys);
        self.close_views(&views, prune, cx);
    }

    /// Ferme l'onglet `key` du groupe `group` ; confirmation seulement si c'est la dernière
    /// vue d'un fichier modifié.
    pub fn close_tab(&mut self, group: GroupId, key: TabKey, cx: &mut Context<Self>) -> Task<()> {
        if !self.g.groups.get(&group).is_some_and(|g| g.tabs.contains(&key)) {
            return Task::ready(());
        }
        let confirm = match self.g.files.get(&key) {
            Some(info) if info.dirty && self.g.views_of(&key).len() == 1 => self.confirm(
                tr("Close tab", "Fermer l'onglet"),
                &tr_format!("{} has unsaved changes. Close anyway?", "{} a des modifications non enregistrées. Fermer quand même ?", info.name),
                cx,
            ),
            _ => Task::ready(true),
        };
        // Le focus revient à l'éditeur seulement s'il y était (focus.ts `keepEditorFocus`).
        let had_focus = self.editor_focused;
        cx.spawn(async move |this, cx| {
            if !confirm.await {
                return;
            }
            this.update(cx, |this, cx| {
                this.close_views(&[(group, key)], true, cx);
                if had_focus {
                    this.focus_request = true;
                }
            })
            .ok();
        })
    }

    /// Ferme un groupe et ses onglets : confirmation pour les fichiers modifiés dont c'est
    /// la dernière vue. Le dernier groupe reste. Faux si refusé.
    pub fn close_group(&mut self, id: GroupId, cx: &mut Context<Self>) -> Task<bool> {
        let Some(g) = self.g.groups.get(&id) else { return Task::ready(true) };
        let lost: Vec<String> = g
            .tabs
            .iter()
            .filter_map(|k| self.g.files.get(k).filter(|t| t.dirty && self.g.views_of(k).len() == 1))
            .map(|t| t.name.clone())
            .collect();
        let confirm = match lost.len() {
            0 => Task::ready(true),
            1 => self.confirm(
                tr("Close group", "Fermer le groupe"),
                &tr_format!("{} has unsaved changes. Close anyway?", "{} a des modifications non enregistrées. Fermer quand même ?", lost[0]),
                cx,
            ),
            _ => self.confirm(
                tr("Close group", "Fermer le groupe"),
                tr("Some files in this group have unsaved changes. Close anyway?", "Des fichiers de ce groupe ont des modifications non enregistrées. Fermer quand même ?"),
                cx,
            ),
        };
        cx.spawn(async move |this, cx| {
            if !confirm.await {
                return false;
            }
            this.update(cx, |this, cx| {
                let tabs = this.g.groups.get(&id).map(|g| g.tabs.clone()).unwrap_or_default();
                let views: Vec<(GroupId, TabKey)> = tabs.into_iter().map(|k| (id, k)).collect();
                this.close_views(&views, true, cx);
                let before = this.g.active;
                this.g.prune_groups(&[id]);
                this.focus_request = true;
                this.after_arrange(before, cx);
            })
            .is_ok()
        })
    }

    /// Nouveau groupe du côté `edge` de `id`, sur son onglet actif, avec le focus.
    pub fn split(&mut self, id: GroupId, edge: Edge, cx: &mut Context<Self>) -> Option<GroupId> {
        let before = self.g.active;
        let fresh = self.g.split(id, edge, self.groups_box)?;
        // La vue du nouveau groupe part de la position de la vue divisée.
        if let Some(TabKey::File(file)) = self.g.groups.get(&fresh).and_then(|g| g.active.clone())
            && let Some(c) = self.view_cursor(&TabKey::File(file.clone()), id, cx)
        {
            self.reveals.insert((fresh, file), c);
        }
        self.focus_request = true;
        self.after_arrange(before, cx);
        Some(fresh)
    }

    /// Déplace (ou copie) l'onglet `key` du groupe `from`.
    pub fn move_tab(&mut self, from: GroupId, key: &TabKey, to: TabDestination, copy: bool, cx: &mut Context<Self>) {
        let before = self.g.active;
        let ops = self.g.move_tab(from, key, &to, copy);
        // Copie : la nouvelle vue part de la position de la source.
        if copy && let TabKey::File(file) = key {
            let target = self.g.active;
            if target != from
                && let Some(c) = self.view_cursor(key, from, cx)
            {
                self.reveals.insert((target, file.clone()), c);
            }
        }
        self.apply_view_ops(ops, cx);
        let target = self.g.active;
        self.user_activated(target);
        self.focus_request = true;
        self.after_arrange(before, cx);
    }

    /// Déplace le groupe `id` du côté `edge` de `target`.
    pub fn move_group(&mut self, id: GroupId, target: GroupId, edge: Edge, cx: &mut Context<Self>) {
        let before = self.g.active;
        self.g.move_group(id, target, edge);
        self.focus_request = true;
        self.after_arrange(before, cx);
    }

    /// Les onglets de `id` rejoignent `into` ; `id` disparaît.
    pub fn merge_group(&mut self, id: GroupId, into: GroupId, cx: &mut Context<Self>) {
        let before = self.g.active;
        let ops = self.g.merge_group(id, into);
        self.apply_view_ops(ops, cx);
        self.user_activated(into);
        self.focus_request = true;
        self.after_arrange(before, cx);
    }

    /// Déplace la frontière entre les enfants `index` et `index + 1` du split `path`.
    pub fn resize_split(&mut self, path: &Path, index: usize, delta: f64, cx: &mut Context<Self>) {
        let Some(b) = self.groups_box else { return };
        let layout = resize(&self.g.layout, path, index, delta, Rect::new(0.0, 0.0, b.width, b.height));
        if layout != self.g.layout {
            self.g.layout = layout;
            cx.notify();
        }
    }

    /// Recale la disposition sur les minimums des groupes, quand c'est possible.
    pub fn fit_layout(&mut self, cx: &mut Context<Self>) {
        let Some(b) = self.groups_box else { return };
        let layout = fit_layout(&self.g.layout, Rect::new(0.0, 0.0, b.width, b.height));
        if layout != self.g.layout {
            self.g.layout = layout;
            cx.notify();
        }
    }

    /// Retire les groupes sans onglet ni onglet en attente, jamais le dernier.
    pub(crate) fn prune_empty_groups(&mut self, cx: &mut Context<Self>) {
        let mut waiting = HashSet::new();
        for tabs in self.pending.values() {
            for t in tabs {
                waiting.insert(t.group.filter(|g| self.g.groups.contains_key(g)).unwrap_or(self.g.active));
            }
        }
        let before = self.g.active;
        self.g.prune_empty_groups(&waiting);
        self.after_arrange(before, cx);
    }

    /// Onglet actif vers le groupe voisin dans `direction`, créé s'il n'y en a pas.
    pub fn move_active_tab(&mut self, direction: Edge, cx: &mut Context<Self>) {
        let Some(b) = self.groups_box else { return };
        let before = self.g.active;
        let ops = self.g.move_active_tab(direction, b);
        self.apply_view_ops(ops, cx);
        self.focus_request = true;
        self.after_arrange(before, cx);
    }

    /// Marque un onglet modifié (édition appliquée hors de la vue).
    pub fn mark_dirty(&mut self, key: &TabKey, cx: &mut Context<Self>) {
        if let Some(t) = self.g.files.get_mut(key)
            && !t.dirty
        {
            t.dirty = true;
            cx.notify();
        }
    }

    /// Enregistre un fichier ouvert (l'onglet actif du groupe actif par défaut).
    pub fn save(&mut self, file: Option<FileKey>, cx: &mut Context<Self>) -> Task<()> {
        let file = match file {
            Some(f) => f,
            None => match self.g.active_tab() {
                Some(TabKey::File(f)) => f.clone(),
                _ => return Task::ready(()),
            },
        };
        let key = TabKey::File(file.clone());
        let Some(tab) = self.g.files.get(&key) else { return Task::ready(()) };
        let Some(text) = self.buffer_text(&file, cx) else { return Task::ready(()) };
        let snapshot = Snapshot { text, eol: tab.eol };
        self.save_snapshot(file, snapshot, cx)
    }

    fn save_snapshot(&mut self, file: FileKey, snapshot: Snapshot, cx: &mut Context<Self>) -> Task<()> {
        let Some(name) = self.g.files.get(&TabKey::File(file.clone())).map(|t| t.name.clone()) else { return Task::ready(()) };
        // Dossier hors ligne ou introuvable : rien n'est écrit.
        if let Some(folder) = self.folder_of(&file).filter(|f| f.status != FolderStatus::Mounted) {
            let msg = if folder.status == FolderStatus::Missing {
                tr_format!("Unable to save. Folder “{}” not found.", "Enregistrement impossible : le dossier « {} » est introuvable.", folder.label)
            } else {
                tr_format!(
                    "Unable to save. “{}” is offline. Try again after reconnecting.",
                    "Enregistrement impossible : « {} » est hors ligne. Enregistrez après la reconnexion.", folder.label)
            };
            self.show_error(msg, cx);
            return Task::ready(());
        }
        if show_reconnection(&mut self.notices, &file) {
            cx.notify();
            self.check_disk(Some(vec![file]), cx);
            return Task::ready(());
        }
        // Un enregistrement à la fois par fichier : celui-ci sera rejoué à la fin du précédent.
        let Some(writing) = self.saves.begin(&file, snapshot) else { return Task::ready(()) };
        // Le disque doit encore avoir la version de référence : sinon conflit, rien d'écrit.
        // La référence (`disk_text`, version) ne change qu'une fois l'écriture faite.
        let base = self.saves.base(&file);
        let started = self.epoch;
        let contents = writing.snapshot.contents();
        let core = CoreHandle::get(cx);
        let binding = self.saves.connections.get(&file).cloned();
        let (m, p) = (file.machine.clone(), file.path.clone());
        cx.spawn(async move |this, cx| {
            let r = on_core(&core, move |c| async move {
                let lease = match binding {
                    Some(lease) => lease,
                    None => c.app.machine_lease(&m).map_err(|e| e.to_string())?,
                };
                let outcome = commands::fs_save_file_leased(&c.app, &lease, PathBuf::from(p), contents, base).await.map_err(|e| e.to_string())?;
                Ok((outcome, lease))
            })
            .await
            .unwrap_or_else(|| Err(tr("task interrupted", "tâche interrompue").into()));
            this.update(cx, |this, cx| {
                // Une reconnexion peut aussi avoir eu lieu entre le retour du runtime et cette frame.
                let r = r.and_then(|(outcome, lease)| core.app.check_save_lease(&lease).map(|()| outcome).map_err(|e| e.to_string()));
                this.saved(&file, &name, writing, started, r, cx);
            }).ok();
        })
    }

    /// Fin d'un enregistrement : référence, état modifié, conflit ou erreur, puis ce qui a
    /// été demandé pendant.
    fn saved(
        &mut self,
        file: &FileKey,
        name: &str,
        writing: Writing,
        started: u64,
        r: Result<SaveOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        if self.epoch != started {
            return;
        }
        let Some(pending) = self.saves.finish(file, &writing) else { return };
        // Workspace changé, onglet fermé, rechargé ou résolu entre-temps : la référence
        // posée depuis reste ; une comparaison au disque réconcilie.
        let open = self.buffers.contains_key(file);
        let current = open && self.saves.mark(file) == writing.mark;
        let key = TabKey::File(file.clone());
        let mut again = None;
        let mut recheck = pending.recheck && open;
        match r {
            Ok(SaveOutcome::Saved(version)) if current => {
                self.saves.set_base(file, SaveBase::Version(version));
                let snapshot = writing.snapshot;
                again = pending.again.filter(|next| next != &snapshot);
                // Une frappe pendant l'écriture laisse l'onglet modifié.
                let dirty = self.buffer_text(file, cx).as_deref() != Some(snapshot.text.as_str());
                self.disk_text.insert(file.clone(), snapshot.text);
                if let Some(t) = self.g.files.get_mut(&key) {
                    t.dirty = dirty || t.eol != snapshot.eol || again.is_some();
                }
                self.notices.retain(|n| &n.file != file);
                cx.notify();
            }
            Ok(SaveOutcome::Saved(_)) => {
                recheck = open;
                again = pending.again.filter(|_| open);
            }
            Ok(SaveOutcome::Conflict(disk)) => {
                let kind = notice_kind(&disk);
                // Référence remplacée entre-temps (rechargé, résolu) : pas d'avis périmé, une
                // comparaison au disque dira s'il en faut un.
                if !current {
                    recheck = open;
                    again = pending.again.filter(|_| open);
                } else if self.g.files.contains_key(&key) {
                    let notice = DiskNotice { file: file.clone(), name: name.to_string(), kind, disk, reconnected: None, save_failed: false, hidden: false };
                    upsert_notice(&mut self.notices, notice, true);
                }
                cx.notify();
            }
            Err(e) => {
                if open && !current {
                    again = pending.again;
                }
                recheck |= open && file.machine != commands::LOCAL;
                self.show_error(tr_format!("Unable to save {}: {e}", "Enregistrement impossible de {} : {e}", name), cx);
            }
        }
        if let Some(snapshot) = again {
            self.save_snapshot(file.clone(), snapshot, cx).detach();
        }
        // Comparaison reportée : après l'enregistrement relancé s'il y en a un.
        if recheck && !self.saves.defer_check(file) {
            self.check_disk(Some(vec![file.clone()]), cx);
        }
    }

    /// Enregistre tous les fichiers modifiés. Un fichier modifié ou supprimé sur le disque
    /// n'est pas écrasé : son conflit est signalé, les autres sont enregistrés.
    pub fn save_all(&mut self, cx: &mut Context<Self>) {
        let files: Vec<FileKey> =
            self.g.files.values().filter(|t| t.dirty && t.is_file_tab()).map(|t| t.file().clone()).collect();
        for f in files {
            self.save(Some(f), cx).detach();
        }
    }

    /// Compare au disque les fichiers ouverts touchés par `files` (tous si `None`).
    pub fn check_disk(&mut self, files: Option<Vec<FileKey>>, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::DiskChecked(files.clone()));
        let wanted: Option<HashSet<FileKey>> = files.map(|f| f.into_iter().collect());
        let targets: Vec<(FileKey, String)> = self
            .g
            .tabs_of()
            .into_iter()
            .filter(|t| t.is_file_tab() && wanted.as_ref().is_none_or(|w| w.contains(t.file())))
            .map(|t| (t.file().clone(), t.name.clone()))
            .collect();
        let core = CoreHandle::get(cx);
        let started = self.epoch;
        for (file, name) in targets {
            let core = core.clone();
            if self.saves.defer_check(&file) {
                continue;
            }
            let observation = self.saves.observe(&file);
            let Ok(lease) = core.app.machine_lease(&file.machine) else { continue };
            cx.spawn(async move |this, cx| {
                let read = read_disk(&core, &file, &lease).await;
                this.update(cx, |this, cx| {
                    if this.epoch != started || !this.saves.latest(&file, observation) {
                        return;
                    }
                    // Enregistrement en cours : la lecture peut précéder ou suivre l'écriture ;
                    // comparée à nouveau à sa fin.
                    if this.saves.defer_check(&file) {
                        return;
                    }
                    if core.app.machine_lease(&file.machine).ok().as_ref() != Some(&lease) {
                        return;
                    }
                    this.apply_check(&file, &name, read, lease, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// Suite d'une lecture du disque d'un fichier ouvert.
    fn apply_check(&mut self, file: &FileKey, name: &str, read: DiskRead, lease: MachineLease, cx: &mut Context<Self>) {
        let key = TabKey::File(file.clone());
        let Some(current) = self.g.files.get(&key).cloned() else { return };
        let base = self.saves.base(file);
        if let Some(disk) = read.state() {
            let changed = self.saves.connections.get(file).is_some_and(|old| *old != lease);
            if current.dirty && changed && file.machine != commands::LOCAL {
                // Même contenu, même nom SSH : les modifications de l'ancien hôte ne doivent
                // pas partir sur celui qui vient de se connecter sans accord explicite.
                let notice = DiskNotice {
                    file: file.clone(), name: name.to_string(), kind: notice_kind(&disk), disk,
                    reconnected: Some(lease), save_failed: false, hidden: false,
                };
                upsert_notice(&mut self.notices, notice, false);
                cx.notify();
                return;
            }
            self.saves.connections.insert(file.clone(), lease);
        }
        let buffer = || self.buffer_text(file, cx).map(|t| if t.contains('\r') { normalize(&t) } else { t });
        match (classify_check(&read, &base, buffer, current.dirty), read) {
            (DiskCheck::Keep, _) => {}
            (DiskCheck::Unchanged, _) => {
                // Une suppression ou une modification a été annulée sur le disque.
                let before = self.notices.len();
                self.notices.retain(|n| &n.file != file);
                if self.notices.len() != before {
                    cx.notify();
                }
            }
            (DiskCheck::Adopt, DiskRead::Text(text)) => {
                self.disk_text.insert(file.clone(), text.text);
                self.saves.set_base(file, SaveBase::Version(text.version));
                // Les fins de ligne du disque deviennent celles de l'onglet.
                if let Some(t) = self.g.files.get_mut(&key) {
                    t.eol = text.eol;
                    t.dirty = false;
                }
                self.notices.retain(|n| &n.file != file);
                cx.notify();
            }
            (DiskCheck::Reload, DiskRead::Text(text)) => self.apply_disk(file, text, cx),
            (DiskCheck::Notice(kind), read) => {
                let Some(disk) = read.state() else { return };
                let notice = DiskNotice { file: file.clone(), name: name.to_string(), kind, disk, reconnected: None, save_failed: false, hidden: false };
                upsert_notice(&mut self.notices, notice, false);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Applique le contenu du disque à un onglet propre.
    fn apply_disk(&mut self, file: &FileKey, text: DiskText, cx: &mut Context<Self>) {
        self.saves.set_base(file, SaveBase::Version(text.version));
        self.disk_text.insert(file.clone(), text.text.clone());
        self.set_buffer_text(file, &text.text, cx);
        if let Some(t) = self.g.files.get_mut(&TabKey::File(file.clone())) {
            t.dirty = false;
            t.eol = text.eol;
        }
        self.notices.retain(|n| &n.file != file);
        cx.notify();
    }

    /// « Recharger depuis le disque ».
    pub fn reload_from_disk(&mut self, file: FileKey, cx: &mut Context<Self>) {
        let Some(asked) = self.notices.iter().find(|n| n.file == file).cloned() else { return };
        let core = CoreHandle::get(cx);
        let current = core.app.machine_lease(&file.machine).ok();
        let Some(lease) = compare_lease(&asked, self.saves.connections.get(&file)).filter(|l| current.as_ref() == Some(l)) else {
            self.show_error(tr(
                "The connection changed. Check the destination before reloading.",
                "La connexion a changé. Vérifiez la destination avant de recharger.",
            ), cx);
            return self.check_disk(Some(vec![file]), cx);
        };
        let started = self.epoch;
        let observation = self.saves.observe(&file);
        let original = self.buffer_text(&file, cx);
        cx.spawn(async move |this, cx| {
            let read = read_disk(&core, &file, &lease).await;
            this.update(cx, |this, cx| {
                if this.epoch != started || !this.buffers.contains_key(&file) {
                    return;
                }
                if !this.saves.latest(&file, observation) || this.buffer_text(&file, cx) != original
                    || core.app.machine_lease(&file.machine).ok().as_ref() != Some(&lease)
                {
                    this.show_error(tr(
                        "The document changed while reloading. Review your edits and try again.",
                        "Le document a changé pendant le rechargement. Vérifiez vos modifications et réessayez.",
                    ), cx);
                    return;
                }
                let now = this.notices.iter().find(|n| n.file == file);
                let current = core.app.machine_lease(&file.machine).ok();
                match compare_outcome(&asked, now, &lease, current.as_ref(), read) {
                    CompareOutcome::Show(text) => {
                        this.saves.connections.insert(file.clone(), lease);
                        this.apply_disk(&file, text, cx);
                    }
                    CompareOutcome::Drop => {}
                    CompareOutcome::Failed(e) => this.show_error(tr_format!("{}: {e}", "{} : {e}", base_name(&file.path)), cx),
                    CompareOutcome::ChangedAgain | CompareOutcome::Deleted | CompareOutcome::Reconnected => {
                        this.flash(tr_format!(
                            "Reload cancelled. {} changed again.",
                            "Rechargement annulé. {} a encore changé.",
                            base_name(&file.path)), cx);
                        this.check_disk(Some(vec![file]), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// « Garder ma version » : la version du disque constatée devient la référence ; le
    /// prochain enregistrement l'écrase (ou recrée le fichier supprimé), mais pas un
    /// changement survenu depuis.
    pub fn dismiss_notice(&mut self, file: FileKey, cx: &mut Context<Self>) {
        let Some(at) = self.notices.iter().position(|n| n.file == file) else { return };
        let notice = self.notices.remove(at);
        self.saves.set_base(&file, keep_mine(&notice));
        if let Some(lease) = notice.reconnected {
            self.saves.connections.insert(file.clone(), lease);
        }
        // Le texte du disque n'est plus la référence de l'onglet, qui reste à enregistrer.
        self.disk_text.remove(&file);
        self.mark_dirty(&TabKey::File(file), cx);
        cx.notify();
    }

    /// Ferme l'avis sans trancher : l'enregistrement reste refusé et le remontre.
    pub fn hide_notice(&mut self, file: FileKey, cx: &mut Context<Self>) {
        if let Some(n) = self.notices.iter_mut().find(|n| n.file == file) {
            n.hidden = true;
            cx.notify();
        }
    }

    /// « Comparer » (action secondaire de l'avis de conflit, `notice-compare-0`) : lit la
    /// version du disque signalée avec le bail de l'avis et l'ouvre dans un onglet de diff
    /// `Disk` à côté du texte non enregistré capturé maintenant. Ne tranche rien : l'avis,
    /// la référence et l'état modifié restent ; rien n'est écrit ni enregistré en session.
    pub fn compare_with_disk(&mut self, file: FileKey, cx: &mut Context<Self>) {
        let name = base_name(&file.path).to_string();
        let Some(asked) = self.notices.iter().find(|n| n.file == file).cloned() else {
            return self.show_error(tr_format!(
                "No pending conflict for {}. Nothing to compare.",
                "Aucun conflit en attente pour {}. Rien à comparer.", name), cx);
        };
        if asked.disk == DiskState::Missing {
            return self.show_error(tr_format!("{} no longer exists on disk.", "{} n'existe plus sur le disque.", name), cx);
        }
        let Some(mine) = self.buffer_text(&file, cx) else { return };
        let mine = if mine.contains('\r') { normalize(&mine) } else { mine };
        let core = CoreHandle::get(cx);
        let current = core.app.machine_lease(&file.machine).ok();
        let Some(lease) = compare_lease(&asked, self.saves.connections.get(&file)).filter(|l| current.as_ref() == Some(l)) else {
            // La connexion a changé depuis l'avis : un nouveau contrôle le met à jour.
            self.show_error(tr_format!(
                "The connection for {} changed. Check the alert again, then compare.",
                "La connexion de {} a changé. Vérifiez à nouveau l'alerte, puis comparez.", name), cx);
            return self.check_disk(Some(vec![file]), cx);
        };
        let ticket = self.compares.ask(&file);
        let started = self.epoch;
        cx.spawn(async move |this, cx| {
            let read = read_disk(&core, &file, &lease).await;
            this.update(cx, |this, cx| {
                // Workspace changé, onglet fermé ou demande plus récente : rien à montrer.
                if this.epoch != started || !this.buffers.contains_key(&file) || !this.compares.answer(&file, ticket) {
                    return;
                }
                let now = this.notices.iter().find(|n| n.file == file);
                let current = core.app.machine_lease(&file.machine).ok();
                let error = match compare_outcome(&asked, now, &lease, current.as_ref(), read) {
                    CompareOutcome::Show(text) => return this.open_compare(file, ticket, text, mine, cx),
                    CompareOutcome::Drop => return,
                    CompareOutcome::ChangedAgain => tr_format!(
                        "{} changed again on disk. Compare again to see the latest version.",
                        "{} a encore changé sur le disque. Comparez à nouveau pour voir la dernière version.", name),
                    CompareOutcome::Deleted => tr_format!("{} no longer exists on disk.", "{} n'existe plus sur le disque.", name),
                    CompareOutcome::Reconnected => tr_format!(
                        "The connection for {} changed during the comparison. Check the alert again, then compare.",
                        "La connexion de {} a changé pendant la comparaison. Vérifiez à nouveau l'alerte, puis comparez.", name),
                    CompareOutcome::Failed(e) => {
                        // Rien n'a changé : l'utilisateur peut réessayer tel quel.
                        return this.show_error(tr_format!(
                            "Unable to compare {}: {e}. Try again.",
                            "Comparaison impossible de {} : {e}. Réessayez.", name), cx);
                    }
                };
                this.show_error(error, cx);
                this.check_disk(Some(vec![file]), cx);
            })
            .ok();
        })
        .detach();
    }

    /// Montre une capture dans l'onglet `Disk` du fichier (créé ou réactivé).
    fn open_compare(&mut self, file: FileKey, ticket: u64, disk: DiskText, mine: String, cx: &mut Context<Self>) {
        let id = self.compares.show(&file, ticket, disk, mine);
        let at = chrono::Local::now().format("%H:%M:%S").to_string();
        let spec = DiffSpec {
            file: file.clone(),
            repo: String::new(),
            original: DiffSource::Capture(id),
            modified: DiffSource::Capture(id),
            label: tr_format!(
                "disk ↔ unsaved · captured at {at}",
                "disque ↔ non enregistré · capture de {at}"),
        };
        self.open_diff(TabKey::Diff(DiffSide::Disk, file), spec, cx);
    }

    /// Range les onglets d'un groupe : `keys` d'abord, dans cet ordre.
    pub(crate) fn reorder_tabs(&mut self, keys: &[TabKey], group: GroupId, cx: &mut Context<Self>) {
        self.g.reorder_tabs(keys, group);
        cx.notify();
    }
}
