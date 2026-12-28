//! « Ajouter au message » côté Agents (US07) : le consommateur de
//! [`inser_ui::actions::AddSelectionToMessage`], émise par l'éditeur et le terminal.
//!
//! La sélection reçue devient une proposition : le fil cible (celui demandé, sinon le volet actif),
//! l'extrait exact après masquage, sa provenance et son poids. Rien n'entre dans le brouillon avant
//! la confirmation, qui revérifie le profil et compare la version du brouillon vue dans l'aperçu.
//! Le décalage d'un extrait de fichier avec la source actuelle est montré ; l'actualisation reste
//! une action volontaire. La source n'est lue que pour ces deux usages, jamais pour l'envoi.
//!
//! La coquille (inser-app) route l'action : `cx.on_action(receive_selection)` (voir le reçu du lot).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui_kit::{App, AppContext as _, Context, Entity, FocusHandle, Global, WeakFocusHandle};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::excerpts::{
    Capture, DraftScope, Drift, Excerpt, ExcerptRefusal, Origin, Prepared, Saved, capture_of, drift, prepare,
};
use inser_agents::review::files::compare::DiffCompare;
use inser_agents::store::AgentsStore;
use inser_ui::actions::AddSelectionToMessage;
use inser_ui::workspace::LOCAL_MACHINE;
use super::mentions::paths::PathScope;

/// Le profil du harness connecté : les pièces préparées pour l'un ne partent pas sous l'autre.
#[cfg(test)]
pub const KERNEL_PROFILE: &str = "kernel";
#[cfg(test)]
pub const BASH_PROFILE: &str = "bash";

pub fn current_profile(cx: &App) -> String {
    AgentsStore::try_global(cx).map(|s| s.read(cx).draft_profile()).unwrap_or_default()
}

/// Le fil du volet actif, s'il est connu.
pub fn active_task(cx: &App) -> Option<String> {
    let store = AgentsStore::try_global(cx)?;
    let s = store.read(cx);
    if s.panes.is_empty() {
        return None;
    }
    let known = |id: &&String| s.tasks.contains_key(id.as_str());
    s.panes.get(s.active_pane()).filter(known).or_else(|| s.panes.iter().find(known)).cloned()
}

/// Les fils proposés comme cible : ceux des volets ouverts, avec leur titre.
pub fn target_choices(cx: &App) -> Vec<(String, String)> {
    let Some(store) = AgentsStore::try_global(cx) else { return vec![] };
    let s = store.read(cx);
    s.panes.iter().filter(|id| s.tasks.contains_key(id.as_str())).map(|id| (id.clone(), s.title_of(id))).collect()
}

/// Une sélection reçue, pas encore jointe.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    /// `None` : la sélection est refusée d'emblée (vide, racine non démontrée).
    pub capture: Option<Capture>,
    /// Le texte tel qu'il partirait : masqué, pesé.
    pub prepared: Option<Prepared>,
    pub target: Option<String>,
    /// Le profil au moment de l'aperçu.
    pub profile: String,
    /// La version du brouillon cible vue dans l'aperçu.
    pub seen: u64,
    pub refusal: Option<ExcerptRefusal>,
}

impl Proposal {
    pub fn can_add(&self) -> bool {
        self.capture.is_some() && self.target.is_some() && self.refusal.is_none()
    }
}

/// L'état d'une source relue pour montrer un décalage : jamais gardé, jamais envoyé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceCheck {
    Drift(Drift),
    /// La source ne se lit pas (effacée, droits, machine hors ligne).
    Unreadable(String),
}

/// La sélection en attente et ce qu'on sait des sources des extraits.
#[derive(Default)]
pub struct ExcerptInbox {
    pub pending: Option<Proposal>,
    /// Un chemin relatif du harness n'a de sens que dans la session où on l'a sélectionné.
    preview: Option<PathScope>,
    /// Par (brouillon, pièce) : l'état de la source et son texte, pour une actualisation voulue.
    sources: HashMap<(String, String), (SourceCheck, Option<String>)>,
    /// Brouillons dont les sources ont été relues dans cette fenêtre.
    checked: HashSet<String>,
    /// La liste du diff d'origine, seulement pendant la vie du brouillon.
    note_origins: HashMap<(String, String), (NoteOrigin, WeakFocusHandle)>,
}

#[derive(PartialEq, Eq)]
struct NoteOrigin {
    profile: String,
    epoch: u64,
    generation: u64,
    changes: u64,
    comparison: u64,
}

impl NoteOrigin {
    fn read(task: &str, cx: &mut App) -> Option<Self> {
        let drafts = DraftsStore::global(cx);
        let compare = DiffCompare::global(cx);
        let store = AgentsStore::try_global(cx)?;
        let store = store.read(cx);
        store.session_connected(task).then(|| Self {
            profile: store.draft_profile(), epoch: store.epoch,
            generation: drafts.read(cx).draft_generation(task),
            changes: store.changes_revision(task), comparison: compare.read(cx).revision(task),
        })
    }
}

struct InboxGlobal(Entity<ExcerptInbox>);
impl Global for InboxGlobal {}

/// Gestionnaire de l'action, à installer par la coquille : `cx.on_action(receive_selection)`.
pub fn receive_selection(action: &AddSelectionToMessage, cx: &mut App) {
    ExcerptInbox::global(cx).update(cx, |inbox, cx| inbox.receive(action, cx));
}

impl ExcerptInbox {
    pub(crate) fn remember_note(&mut self, task: &str, id: String, from: &FocusHandle, cx: &mut Context<Self>) {
        let Some(now) = NoteOrigin::read(task, cx) else { return };
        let drafts = DraftsStore::global(cx);
        self.note_origins.retain(|(task, id), (_, source)| {
            source.upgrade().is_some() && drafts.read(cx).excerpt_set(task).is_some_and(|s| s.notes().any(|n| &n.id == id))
        });
        self.note_origins.insert((task.into(), id), (now, from.downgrade()));
    }

    pub(super) fn take_note_origin(&mut self, task: &str, id: &str, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let (seen, source) = self.note_origins.remove(&(task.into(), id.into()))?;
        if NoteOrigin::read(task, cx)? != seen { return None }
        source.upgrade()
    }

    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<InboxGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| Self::default());
        cx.set_global(InboxGlobal(entity.clone()));
        entity
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<InboxGlobal>().map(|g| g.0.clone())
    }

    /// La proposition en attente pour le fil `task`.
    pub fn pending_for(&self, task: &str) -> Option<&Proposal> {
        self.pending.as_ref().filter(|p| p.target.as_deref() == Some(task))
    }

    /// Reçoit une sélection : une nouvelle remplace la précédente (sélection réduite).
    pub fn receive(&mut self, action: &AddSelectionToMessage, cx: &mut Context<Self>) {
        let known = |t: &String| AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).tasks.contains_key(t));
        let target = match &action.target { Some(id) => Some(id).filter(|id| known(id)).cloned(), None => active_task(cx) };
        self.preview = None;
        self.propose(target, capture_of(action), cx);
    }

    pub(crate) fn preview_locked(&self) -> bool {
        self.preview.is_some()
    }

    pub(crate) fn preview_valid(&self, task: &str, cx: &App) -> bool {
        self.preview.as_ref().is_none_or(|scope| scope.task() == task && scope.valid(cx))
    }

    pub(crate) fn propose_preview(&mut self, scope: PathScope, capture: Capture, cx: &mut Context<Self>) {
        if self.pending.is_some() || !scope.valid(cx) {
            return;
        }
        let task = scope.task().to_string();
        self.preview = Some(scope);
        self.propose(Some(task), Ok(capture), cx);
    }

    fn propose(&mut self, target: Option<String>, capture: Result<Capture, ExcerptRefusal>, cx: &mut Context<Self>) {
        let (capture, prepared, refusal) = match capture {
            Ok(capture) => {
                let prepared = prepare(&capture.text, None);
                let refusal = prepared.refusal();
                (Some(capture), Some(prepared), refusal)
            }
            Err(refusal) => (None, None, Some(refusal)),
        };
        let drafts = DraftsStore::global(cx);
        let seen = target.as_ref().map_or(0, |t| drafts.read(cx).excerpts_version(t));
        self.pending = Some(Proposal { capture, prepared, target, profile: current_profile(cx).to_string(), seen, refusal });
        cx.notify();
    }

    /// Change de fil cible : la version vue est celle du nouveau brouillon.
    pub fn retarget(&mut self, task: &str, cx: &mut Context<Self>) {
        if !self.preview_valid(task, cx) {
            return;
        }
        let seen = DraftsStore::global(cx).read(cx).excerpts_version(task);
        let profile = current_profile(cx).to_string();
        if let Some(p) = self.pending.as_mut() {
            p.target = Some(task.to_string());
            p.seen = seen;
            p.profile = profile;
            // Un refus de la sélection elle-même demeure ; ceux de la destination sont relus.
            if p.capture.is_some() {
                p.refusal = p.prepared.as_ref().and_then(Prepared::refusal);
            }
        }
        cx.notify();
    }

    /// Après un refus de version ou de profil : relire le brouillon et le profil actuels.
    pub fn review_again(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = self.pending.as_ref().and_then(|p| p.target.clone()) {
            self.retarget(&task, cx);
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.preview = None;
        cx.notify();
    }

    /// Joint la proposition au brouillon de son fil, à la version vue. Refusée, elle reste
    /// affichée avec son motif ; rien n'est ajouté.
    pub fn confirm(&mut self, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        let Some(p) = self.pending.clone() else { return Err(ExcerptRefusal::Missing) };
        let result = match (p.capture.clone(), p.target.clone(), p.refusal.clone()) {
            (_, _, Some(refusal)) => Err(refusal),
            (Some(capture), Some(task), None) => {
                let now = current_profile(cx);
                if !AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).tasks.contains_key(&task)) {
                    Err(ExcerptRefusal::Missing)
                } else if now != p.profile {
                    Err(ExcerptRefusal::OtherProfile { expected: p.profile.clone(), found: now.to_string() })
                } else if !self.preview_valid(&task, cx) {
                    Err(ExcerptRefusal::SessionChanged)
                } else {
                    let scope = DraftScope { profile: p.profile.clone(), task };
                    DraftsStore::global(cx).update(cx, |d, cx| d.add_excerpt(&scope, p.seen, capture, None, cx)).map(|(_, saved)| saved)
                }
            }
            _ => Err(ExcerptRefusal::Empty),
        };
        match &result {
            Ok(_) => {
                self.pending = None;
                self.preview = None;
            }
            Err(refusal) => {
                if let Some(p) = self.pending.as_mut() {
                    p.refusal = Some(refusal.clone());
                }
            }
        }
        cx.notify();
        result
    }

    fn scope(task: &str, cx: &App) -> DraftScope {
        DraftScope { profile: current_profile(cx).to_string(), task: task.to_string() }
    }

    /// Retire la pièce `id` du brouillon `task`, vu à la version `seen`.
    pub fn remove(&mut self, task: &str, id: &str, seen: u64, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        let scope = Self::scope(task, cx);
        let result = DraftsStore::global(cx).update(cx, |d, cx| d.remove_excerpt(&scope, seen, id, cx));
        if result.is_ok() {
            self.sources.remove(&(task.to_string(), id.to_string()));
        }
        cx.notify();
        result
    }

    /// Remplace le texte de `id` par une retouche (masquée et pesée de même).
    pub fn edit(&mut self, task: &str, id: &str, seen: u64, text: &str, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        let scope = Self::scope(task, cx);
        let result = DraftsStore::global(cx).update(cx, |d, cx| d.edit_excerpt(&scope, seen, id, text, None, cx));
        cx.notify();
        result
    }

    /// L'état de la source de la pièce `id` du brouillon `task`, s'il a été relu.
    pub fn source_check(&self, task: &str, id: &str) -> Option<&SourceCheck> {
        self.sources.get(&(task.to_string(), id.to_string())).map(|(check, _)| check)
    }

    /// Note la source relue d'un extrait (tests, ou lecture faite par la coquille).
    pub fn note_source(&mut self, task: &str, excerpt: &Excerpt, source: Result<String, String>, cx: &mut Context<Self>) {
        let entry = match source {
            Ok(text) => match drift(excerpt, &text) {
                Some(d) => (SourceCheck::Drift(d), Some(text)),
                None => return,
            },
            Err(e) => (SourceCheck::Unreadable(e), None),
        };
        self.sources.insert((task.to_string(), excerpt.id.clone()), entry);
        cx.notify();
    }

    /// Actualisation volontaire de `id` depuis la source déjà relue.
    pub fn refresh(&mut self, task: &str, id: &str, seen: u64, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        let key = (task.to_string(), id.to_string());
        let Some((_, Some(source))) = self.sources.get(&key).cloned() else { return Err(ExcerptRefusal::Missing) };
        let scope = Self::scope(task, cx);
        let result = DraftsStore::global(cx).update(cx, |d, cx| d.refresh_excerpt(&scope, seen, id, &source, None, cx));
        if result.is_ok() {
            self.sources.insert(key, (SourceCheck::Drift(Drift::Same), Some(source)));
        }
        cx.notify();
        result
    }

    /// Relit, une fois par fenêtre, les fichiers sources des extraits de `task` par le backend
    /// de leur machine (inser-core), pour montrer un décalage. Sans backend (tests), rien.
    pub fn check_sources(&mut self, task: &str, cx: &mut Context<Self>) {
        if !cx.has_global::<inser_ui::core::CoreHandle>() || !self.checked.insert(task.to_string()) {
            return;
        }
        let profile = current_profile(cx);
        let excerpts: Vec<Excerpt> = DraftsStore::global(cx).read(cx).excerpt_set(task)
            .filter(|s| s.task == task && s.profile == profile && s.writable())
            .map(|s| s.excerpts().cloned().collect()).unwrap_or_default();
        for excerpt in excerpts {
            let Origin::File { machine, root: Some(root), path, .. } = &excerpt.origin else { continue };
            use inser_ui::workspace::{WorkspaceHandle, FolderStatus};
            // Le profil peut avoir été restauré sur une autre machine ou le dossier démonté.
            if !cx.try_global::<WorkspaceHandle>().is_some_and(|w| w.0.read(cx).folders.iter().any(|f|
                f.root.machine == *machine && f.root.path == *root && f.status == FolderStatus::Mounted
            )) || !inser_agents::compose::excerpts::valid_relative_path(path) {
                self.note_source(task, &excerpt, Err(inser_core::i18n::tr("Open the source folder first.", "Ouvre d’abord le dossier source.").into()), cx);
                continue;
            }
            let file = if machine == LOCAL_MACHINE {
                PathBuf::from(root).join(path)
            } else {
                PathBuf::from(format!("{}/{path}", root.trim_end_matches('/')))
            };
            let machine = machine.clone();
            let read = inser_ui::core::run(cx, move |c| async move {
                inser_core::commands::fs_read_file(&c.app, machine, file).await.map_err(|e| e.to_string())
            });
            let task = task.to_string();
            cx.spawn(async move |this, cx| {
                let source = read.await;
                let _ = this.update(cx, |inbox, cx| inbox.note_source(&task, &excerpt, source, cx));
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use inser_agents::compose::excerpts::EXCERPT_MAX_BYTES;
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_ui::actions::SelectionSource;
    use inser_ui::workspace::{FileKey, RemoteTag};

    fn setup(cx: &mut TestAppContext) -> (Entity<AgentsStore>, Entity<DraftsStore>, Entity<ExcerptInbox>) {
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                for id in ["a", "b"] {
                    s.tasks.insert(
                        id.into(),
                        serde_json::from_value(serde_json::json!({"taskId": id, "repo": "/tmp/projet", "engine": "codex", "state": "idle"})).unwrap(),
                    );
                }
                s.panes = vec!["a".into(), "b".into()];
                s.active = 0;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let drafts = DraftsStore::global(cx);
            drafts.update(cx, |d, _| d.save_delay = std::time::Duration::ZERO);
            (store, drafts, ExcerptInbox::global(cx))
        })
    }

    fn file_action(text: &str) -> AddSelectionToMessage {
        AddSelectionToMessage {
            source: SelectionSource::File {
                file: FileKey::local("/tmp/projet/src/lib.rs"),
                root: Some(FileKey::local("/tmp/projet")),
                remote: None,
                unsaved: true,
            },
            first_line: 8,
            last_line: 12,
            columns: None,
            text: text.into(),
            target: None,
        }
    }

    fn terminal_action(text: &str) -> AddSelectionToMessage {
        AddSelectionToMessage {
            source: SelectionSource::Terminal {
                machine: "local".into(),
                root: Some(FileKey::local("/tmp/projet")),
                remote: None,
                cwd: Some("/tmp/projet".into()),
                title: None,
                command: Some("cargo test".into()),
            },
            first_line: 40,
            last_line: 41,
            columns: None,
            text: text.into(),
            target: None,
        }
    }

    fn count(drafts: &Entity<DraftsStore>, cx: &mut TestAppContext, task: &str) -> usize {
        drafts.read_with(cx, |d, _| d.excerpt_set(task).map_or(0, |s| s.pieces.len()))
    }

    // AC-07.1 : le fil actif est proposé ; deux sélections confirmées donnent deux pièces dans A,
    // aucune dans B. Rien n'entre avant la confirmation.
    #[gpui_kit::test]
    fn proposition_sur_le_fil_actif_puis_deux_pieces_dans_a(cx: &mut TestAppContext) {
        let (_, drafts, inbox) = setup(cx);
        cx.update(|cx| receive_selection(&file_action("let café = 1;"), cx));
        let p = inbox.read_with(cx, |i, _| i.pending.clone().unwrap());
        assert_eq!((p.target.as_deref(), p.seen, p.profile.as_str(), p.can_add()), (Some("a"), 0, KERNEL_PROFILE, true));
        assert_eq!(p.prepared.as_ref().map(|p| p.bytes), Some("let café = 1;".len()));
        assert_eq!(count(&drafts, cx, "a"), 0, "rien avant la confirmation");
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Ok(Saved::Kept));
        cx.update(|cx| receive_selection(&terminal_action("error: boom\nnote: là"), cx));
        assert_eq!(inbox.read_with(cx, |i, _| i.pending.as_ref().unwrap().seen), 1);
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Ok(Saved::Kept));
        assert!(inbox.read_with(cx, |i, _| i.pending.is_none()));
        assert_eq!((count(&drafts, cx, "a"), count(&drafts, cx, "b")), (2, 0));
    }

    // Changement de cible, annulation : zéro pièce dans B ; une cible explicite inconnue retombe
    // sur le fil actif.
    #[gpui_kit::test]
    fn changement_de_cible_et_annulation(cx: &mut TestAppContext) {
        let (_, drafts, inbox) = setup(cx);
        cx.update(|cx| receive_selection(&file_action("x = 1"), cx));
        inbox.update(cx, |i, cx| i.retarget("b", cx));
        assert!(inbox.read_with(cx, |i, _| i.pending_for("b").is_some() && i.pending_for("a").is_none()));
        inbox.update(cx, |i, cx| i.cancel(cx));
        assert_eq!(count(&drafts, cx, "b"), 0);
        let mut explicit = file_action("y = 2");
        explicit.target = Some("inconnu".into());
        cx.update(|cx| receive_selection(&explicit, cx));
        assert!(inbox.read_with(cx, |i, _| i.pending_for("a").is_none()));
        assert!(inbox.update(cx, |i, cx| i.confirm(cx)).is_err());
        assert_eq!(count(&drafts, cx, "a"), 0);
    }

    #[gpui_kit::test]
    fn fil_supprime_ou_changement_de_famille_entre_lecture_et_ajout(cx: &mut TestAppContext) {
        let (store, drafts, inbox) = setup(cx);
        cx.update(|cx| receive_selection(&file_action("abc"), cx));
        store.update(cx, |s, _| s.rpc_protocol = Some(2));
        assert!(matches!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::OtherProfile { .. })));
        cx.update(|cx| receive_selection(&file_action("abc"), cx));
        store.update(cx, |s, _| s.tasks.shift_remove("a"));
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::Missing));
        assert_eq!(count(&drafts, cx, "a"), 0);
        assert_eq!(count(&drafts, cx, "b"), 0);
    }

    // Destination modifiée entre l'aperçu et la confirmation : refus explicite, rien n'est
    // ajouté ; relu, l'ajout passe une seule fois.
    #[gpui_kit::test]
    fn destination_modifiee_puis_reprise(cx: &mut TestAppContext) {
        let (_, drafts, inbox) = setup(cx);
        cx.update(|cx| receive_selection(&file_action("x = 1"), cx));
        drafts.update(cx, |d, cx| {
            let scope = DraftScope { profile: KERNEL_PROFILE.into(), task: "a".into() };
            d.add_excerpt(&scope, 0, capture_of(&terminal_action("autre")).unwrap(), None, cx).unwrap();
        });
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::StaleVersion { seen: 0, current: 1 }));
        assert_eq!(count(&drafts, cx, "a"), 1);
        assert!(inbox.read_with(cx, |i, _| i.pending.as_ref().is_some_and(|p| !p.can_add())));
        inbox.update(cx, |i, cx| i.review_again(cx));
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Ok(Saved::Kept));
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::Missing), "pas de double effet");
        assert_eq!(count(&drafts, cx, "a"), 2);
    }

    // Profil changé, racine SSH non démontrée, plafond : refus explicites ; une sélection réduite
    // remplace la précédente sans rien inclure d'autre.
    #[gpui_kit::test]
    fn refus_profil_racine_et_plafond_puis_selection_reduite(cx: &mut TestAppContext) {
        let (store, drafts, inbox) = setup(cx);
        cx.update(|cx| receive_selection(&file_action("x = 1"), cx));
        store.update(cx, |s, _| s.bash = true);
        assert_eq!(
            inbox.update(cx, |i, cx| i.confirm(cx)),
            Err(ExcerptRefusal::OtherProfile { expected: KERNEL_PROFILE.into(), found: BASH_PROFILE.into() })
        );
        store.update(cx, |s, _| s.bash = false);
        let machine = "ssh:moi@boite:22".to_string();
        let ssh = AddSelectionToMessage {
            source: SelectionSource::File {
                file: FileKey { machine: machine.clone(), path: "/srv/a.rs".into() },
                root: None,
                remote: Some(RemoteTag { alias: "boite".into(), user: "moi".into(), host: "boite".into(), port: 22 }),
                unsaved: false,
            },
            ..file_action("x")
        };
        cx.update(|cx| receive_selection(&ssh, cx));
        assert_eq!(inbox.read_with(cx, |i, _| i.pending.clone().unwrap().refusal), Some(ExcerptRefusal::UnprovenRoot { machine }));
        let long = "x".repeat(EXCERPT_MAX_BYTES + 1);
        cx.update(|cx| receive_selection(&terminal_action(&long), cx));
        assert_eq!(
            inbox.read_with(cx, |i, _| i.pending.clone().unwrap().refusal),
            Some(ExcerptRefusal::TooLarge { bytes: EXCERPT_MAX_BYTES + 1, limit: EXCERPT_MAX_BYTES })
        );
        assert!(inbox.update(cx, |i, cx| i.confirm(cx)).is_err());
        cx.update(|cx| receive_selection(&terminal_action("error: boom"), cx));
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Ok(Saved::Kept));
        let texts: Vec<String> = drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().excerpts().map(|e| e.text.clone()).collect());
        assert_eq!(texts, ["error: boom"]);
    }

    // AC-07.3 : décalage montré, actualisation volontaire ; une source illisible est dite.
    #[gpui_kit::test]
    fn decalage_montre_et_actualisation_volontaire(cx: &mut TestAppContext) {
        let (_, drafts, inbox) = setup(cx);
        let code = "a\nb\nc\nd\ne";
        cx.update(|cx| receive_selection(&file_action(code), cx));
        inbox.update(cx, |i, cx| i.confirm(cx)).unwrap();
        let piece = drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().excerpts().next().cloned().unwrap());
        let moved = format!("0\n1\n2\n3\n4\n5\n6\n7\n{code}");
        inbox.update(cx, |i, cx| i.note_source("a", &piece, Ok(moved.clone()), cx));
        assert_eq!(inbox.read_with(cx, |i, _| i.source_check("a", &piece.id).cloned()), Some(SourceCheck::Drift(Drift::Changed)));
        assert_eq!(drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().excerpts().next().unwrap().text.clone()), code);
        inbox.update(cx, |i, cx| i.refresh("a", &piece.id, 1, cx)).unwrap();
        let updated = drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().excerpts().next().cloned().unwrap());
        assert_eq!(updated.text, "7\na\nb\nc\nd");
        assert_eq!(inbox.read_with(cx, |i, _| i.source_check("a", &piece.id).cloned()), Some(SourceCheck::Drift(Drift::Same)));
        inbox.update(cx, |i, cx| i.note_source("a", &updated, Err("permission refusée".into()), cx));
        assert_eq!(
            inbox.read_with(cx, |i, _| i.source_check("a", &piece.id).cloned()),
            Some(SourceCheck::Unreadable("permission refusée".into()))
        );
        assert_eq!(inbox.update(cx, |i, cx| i.refresh("a", &piece.id, 2, cx)), Err(ExcerptRefusal::Missing));
    }
}
