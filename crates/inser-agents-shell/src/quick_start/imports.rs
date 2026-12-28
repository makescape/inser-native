//! « Importer un historique Codex ou Claude » (US34, T176) : un panneau autonome posé depuis la
//! nouvelle session. L'utilisateur choisit lui-même chaque fichier, typé Codex ou Claude (deux
//! boutons distincts, la fenêtre du système sans dossier proposé), le compte référencé, la
//! destination de chaque projet (gardé ou déplacé) et les worktrees existants à adopter. L'aperçu
//! annonce volumes, éléments ignorés, lignes écartées et destination. L’import ne part qu’à la
//! confirmation, s'arrête sur demande et reprend à la relance. Le bilan isole chaque défaut.
//!
//! Un fil importé est une archive en lecture seule : on la consulte, on choisit des messages et on
//! les copie dans un nouveau brouillon distinct (aucun envoi, aucun presse-papiers). Aucune session
//! n'est démarrée. Le seul appel au harness est la vérification d'un fil ouvert, quand l'hôte
//! annonce la reprise native ([`native`]) ; sans son accord, le panneau dit pourquoi.
//!
//! Ouvert depuis la nouvelle session (menu Projet › « Importer un historique Codex ou Claude… »,
//! `QuickStart`) : le profil (`AgentsStore::draft_profile`), les libellés de comptes connus et les
//! volets en cours de démarrage (`AgentsStore::starting_draft_slots`) lui sont passés ; sur
//! [`ImportPanelEvent::OpenDraft`], la nouvelle session montre le brouillon avec son projet
//! (`AgentsStore::open_draft`). Pour essayer sans fichier : [`ImportHistoryPanel::fixture`].
//!
//! Bornes : [`MAX_SOURCES`] fichiers par lot, [`MAX_ADOPTED`] worktrees, les fils et les messages
//! s'affichent par pages ([`PAGE`]) ; les fils eux-mêmes sont bornés à la lecture
//! (`persist::imports::import_limits`) et un extrait à `EXCERPT_MAX_CHARS`.
//!
//! Après chaque commande asynchrone (fenêtre du système, lecture, import), le résultat n'est
//! appliqué que s'il vaut encore : pas pendant un import, pas pour une sélection changée entre-temps
//! (l'import exige l'aperçu de la sélection exacte), pas pour un autre profil.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, EventEmitter, InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render,
    Rgba, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::persist::Storage;
use inser_agents::persist::imports::{
    ArchivedThread, ExcerptPickError, ImportPlan, ImportPreview, ImportReport, ImportSource, ImportStoreError, ItemOutcome, KnownState, MAX_SOURCES,
    NativeRefusal, NativeResume, NewDraftRefusal, ProjectRemap, ThreadEntry, excerpt_text, excerpt_to_new_draft, imported_threads,
    import_running, load_thread, native_resume, preview_import,
};
use inser_agents::store::{AgentsStore, DraftSlot};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, clickable_row, group, section, tag};
use inser_core::backend::imports::HistoryProvider;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography;

/// Recette pilotée : fichiers JSONL synthétiques, harness simulé et profil temporaire seulement.
pub mod recipe;
mod native;
mod recent;

/// Résultat du sélecteur système pour D44, jamais constructible depuis une touche ou du JSON.
#[cfg(feature = "automation")]
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = agents_quick_start, no_json, no_register)]
pub(super) struct PickTestHistories {
    corpus: PathBuf,
}

#[cfg(feature = "automation")]
impl super::QuickStart {
    pub fn pick_test_histories(corpus: PathBuf, window: &mut Window, cx: &mut App) -> Result<(), String> {
        let action = PickTestHistories { corpus };
        if !window.is_action_available(&action, cx) {
            return Err("D44 · ouvrir le panneau d’import dans la nouvelle session".into());
        }
        window.dispatch_action(Box::new(action), cx);
        Ok(())
    }

    pub(super) fn on_pick_test_histories(&mut self, action: &PickTestHistories, _: &mut Window, cx: &mut Context<Self>) {
        let Some((panel, _)) = &self.imports else { return };
        panel.update(cx, |p, cx| {
            if p.fixture || p.running() || !p.sources.is_empty() || p.profile_changed(cx) {
                return;
            }
            p.add_sources(HistoryProvider::Codex, vec![action.corpus.join("codex.jsonl")], cx);
            p.add_sources(HistoryProvider::Claude, vec![action.corpus.join("claude.jsonl")], cx);
        });
    }
}

#[cfg(test)]
mod tests;
/// Le panneau dans la vraie vue du mode Agents (menu Projet, Échap, recette, brouillon).
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod native_tests;

/// Worktrees adoptés au plus par lot.
pub const MAX_ADOPTED: usize = 20;
/// Fils ou messages montrés par page ; « Afficher plus » ajoute la suivante.
pub const PAGE: usize = 200;

/// Ce que le panneau demande à son hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportPanelEvent {
    /// Des extraits viennent d'être copiés dans le brouillon `slot` : à montrer, avec `project`.
    OpenDraft { slot: DraftSlot, project: String },
}

/// Ce que le panneau dit après une action, traduit au rendu (la langue peut changer entre-temps).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Notice {
    Running,
    LeftOut(usize),
    TooManyAdopted,
    ProfileChanged,
    ArchiveChanged,
    Pick(ExcerptPickError),
    NewDraft(NewDraftRefusal),
    Copied,
    Store(ImportStoreError),
    Host(String),
}

impl Notice {
    fn label(&self) -> String {
        match self {
            Self::Running => tr("An import is running: the selection is unchanged.", "Un import est en cours : la sélection reste inchangée.").into(),
            Self::LeftOut(left_out) => tr_format!(
                "At most {MAX_SOURCES} files per import: {left_out} not added.",
                "Au plus {MAX_SOURCES} fichiers par import : {left_out} non ajoutés."
            ),
            Self::TooManyAdopted => tr_format!("At most {MAX_ADOPTED} worktrees per import.", "Au plus {MAX_ADOPTED} worktrees par import."),
            Self::ProfileChanged => profile_changed_notice().into(),
            Self::ArchiveChanged => tr(
                "The archive changed. Open it again to review the messages before copying.",
                "L’archive a changé. Rouvre-la pour vérifier les messages avant de les copier.",
            ).into(),
            Self::Pick(e) => e.label(),
            Self::NewDraft(refusal) => refusal.label().into(),
            Self::Copied => tr("Excerpts copied into a new draft. Nothing was sent.", "Extraits copiés dans un nouveau brouillon. Rien n’a été envoyé.").into(),
            Self::Store(e) => e.to_string(),
            Self::Host(reason) => reason.clone(),
        }
    }
}

/// La destination choisie pour un dossier d'origine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginChoice {
    Keep,
    MoveTo(String),
}

pub struct ImportHistoryPanel {
    storage: Storage,
    profile: String,
    accounts: Vec<String>,
    busy_slots: Vec<DraftSlot>,
    sources: Vec<ImportSource>,
    origins: BTreeMap<String, OriginChoice>,
    adopt: Vec<PathBuf>,
    preview: Option<ImportPreview>,
    /// La sélection exacte que décrit `preview` : l'import n'accepte qu'elle.
    previewed: Option<ImportPlan>,
    reading: bool,
    read_gen: u64,
    /// Fils et messages montrés (pages de [`PAGE`]).
    threads_shown: usize,
    messages_shown: usize,
    report: Option<ImportReport>,
    /// Import en cours : vrai demande l'arrêt avant le fichier suivant.
    running: Option<Arc<AtomicBool>>,
    threads: Vec<ThreadEntry>,
    threads_error: Option<ImportStoreError>,
    open: Option<ArchivedThread>,
    picks: BTreeSet<usize>,
    recent: Option<recent::Recent>,
    recent_focus: gpui_kit::FocusHandle,
    expanded: Option<usize>,
    notice: Option<Notice>,
    native: native::Native,
    native_asked: u64,
    picked_accounts: std::collections::HashMap<String, String>,
    /// Données fictives : aucune lecture ni écriture.
    fixture: bool,
}

impl EventEmitter<ImportPanelEvent> for ImportHistoryPanel {}

/// Texte court affiché d'un message (le fil complet reste dans l'archive).
const MESSAGE_PREVIEW_CHARS: usize = 600;

impl ImportHistoryPanel {
    /// `profile` : le profil cible ; `accounts` : libellés de comptes connus, sans secret.
    pub fn new(storage: Storage, profile: impl Into<String>, accounts: Vec<String>, cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            storage,
            profile: profile.into(),
            accounts,
            busy_slots: vec![],
            sources: vec![],
            origins: BTreeMap::new(),
            adopt: vec![],
            preview: None,
            previewed: None,
            reading: false,
            read_gen: 0,
            threads_shown: PAGE,
            messages_shown: PAGE,
            report: None,
            running: None,
            threads: vec![],
            threads_error: None,
            open: None,
            picks: BTreeSet::new(),
            recent: None,
            recent_focus: cx.focus_handle(),
            expanded: None,
            notice: None,
            native: native::Native::default(),
            native_asked: 0,
            picked_accounts: Default::default(),
            fixture: false,
        };
        panel.reload_threads(cx);
        panel
    }

    /// Volets de brouillon en cours de démarrage : jamais choisis pour un extrait.
    pub fn set_busy_slots(&mut self, slots: Vec<DraftSlot>) {
        self.busy_slots = slots;
    }

    pub fn preview(&self) -> Option<&ImportPreview> {
        self.preview.as_ref()
    }

    pub fn report(&self) -> Option<&ImportReport> {
        self.report.as_ref()
    }

    pub fn threads(&self) -> &[ThreadEntry] {
        &self.threads
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Le profil cible, fixé à l'ouverture.
    pub fn profile(&self) -> &str {
        &self.profile
    }

    pub fn sources(&self) -> &[ImportSource] {
        &self.sources
    }

    /// Le dernier message du panneau, dans la langue affichée.
    pub fn notice(&self) -> Option<String> {
        self.notice.as_ref().map(Notice::label)
    }

    /// Le lot tel que choisi.
    pub fn plan(&self) -> ImportPlan {
        let mut plan = ImportPlan { profile: self.profile.clone(), sources: self.sources.clone(), adopt: self.adopt.clone(), ..Default::default() };
        for (origin, choice) in &self.origins {
            match choice {
                OriginChoice::Keep => plan.keep.push(origin.clone()),
                OriginChoice::MoveTo(to) => plan.remaps.push(ProjectRemap { from: origin.clone(), to: to.clone() }),
            }
        }
        plan
    }

    fn reload_threads(&mut self, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        match imported_threads(&self.storage, &self.profile) {
            Ok(mut threads) => {
                threads.sort_by(|a, b| a.destination.cmp(&b.destination).then_with(|| b.updated_at.cmp(&a.updated_at)));
                self.threads = threads;
                self.threads_error = None;
            }
            Err(e) => self.threads_error = Some(e),
        }
        cx.notify();
    }

    // --- Sélection --------------------------------------------------------------------------

    /// Pendant un import, une réponse tardive (fenêtre du système) ne change pas la sélection.
    fn frozen(&mut self, cx: &mut Context<Self>) -> bool {
        if self.running.is_some() || self.fixture {
            if self.running.is_some() {
                self.notice = Some(Notice::Running);
                cx.notify();
            }
            return true;
        }
        false
    }

    /// Ajoute les fichiers choisis, typés `provider` (sans doublon), jusqu'à [`MAX_SOURCES`].
    pub fn add_sources(&mut self, provider: HistoryProvider, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.frozen(cx) {
            return;
        }
        let mut left_out = 0usize;
        for path in paths {
            if self.sources.iter().any(|s| s.provider == provider && s.path == path) {
                continue;
            }
            if self.sources.len() >= MAX_SOURCES {
                left_out += 1;
                continue;
            }
            self.sources.push(ImportSource { provider, path, account: None, destination: None });
        }
        self.notice = (left_out > 0).then_some(Notice::LeftOut(left_out));
        self.report = None;
        self.refresh(cx);
    }

    /// Recette pilotée : les fichiers synthétiques installés, ajoutés comme les rendrait la
    /// fenêtre du système, par fournisseur.
    fn add_recipe_files(&mut self, cx: &mut Context<Self>) {
        let Some(files) = recipe::recipe_files(cx) else { return };
        for provider in HistoryProvider::ALL {
            let paths: Vec<PathBuf> = files.files.iter().filter(|(p, _)| *p == provider).map(|(_, path)| path.clone()).collect();
            self.add_sources(provider, paths, cx);
        }
    }

    fn pick_files(&mut self, provider: HistoryProvider, cx: &mut Context<Self>) {
        let prompt = match provider {
            HistoryProvider::Codex => tr("Choose Codex history files", "Choisir des historiques Codex"),
            HistoryProvider::Claude => tr("Choose Claude history files", "Choisir des historiques Claude"),
        };
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(prompt.into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |p, cx| p.add_sources(provider, paths, cx));
        })
        .detach();
    }

    pub fn remove_source(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.sources.len() && self.running.is_none() {
            self.sources.remove(index);
            self.refresh(cx);
        }
    }

    /// Passe au compte suivant parmi les libellés connus, puis « aucun ».
    pub fn cycle_account(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.frozen(cx) {
            return;
        }
        let Some(source) = self.sources.get_mut(index) else { return };
        let at = source.account.as_ref().and_then(|a| self.accounts.iter().position(|x| x == a));
        source.account = match at {
            None => self.accounts.first().cloned(),
            Some(i) => self.accounts.get(i + 1).cloned(),
        };
        self.refresh(cx);
    }

    pub fn set_origin(&mut self, origin: &str, choice: Option<OriginChoice>, cx: &mut Context<Self>) {
        if self.frozen(cx) {
            return;
        }
        match choice {
            Some(choice) => self.origins.insert(origin.to_string(), choice),
            None => self.origins.remove(origin),
        };
        self.refresh(cx);
    }

    fn pick_origin_folder(&mut self, origin: String, cx: &mut Context<Self>) {
        let prompt = tr("Choose the new project folder", "Choisir le nouveau dossier du projet");
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(prompt.into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let to = path.to_string_lossy().to_string();
            let _ = this.update(cx, |p, cx| p.set_origin(&origin, Some(OriginChoice::MoveTo(to)), cx));
        })
        .detach();
    }

    /// Un worktree existant à adopter (externe : jamais supprimé par Inser), jusqu'à [`MAX_ADOPTED`].
    pub fn adopt_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.frozen(cx) || self.adopt.contains(&path) {
            return;
        }
        if self.adopt.len() >= MAX_ADOPTED {
            self.notice = Some(Notice::TooManyAdopted);
            return cx.notify();
        }
        self.adopt.push(path);
        // L'aperçu décrit aussi les worktrees : la sélection a changé, il se relit.
        self.refresh(cx);
    }

    fn pick_worktree(&mut self, cx: &mut Context<Self>) {
        let prompt = tr("Choose an existing worktree", "Choisir un worktree existant");
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(prompt.into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |p, cx| p.adopt_folder(path, cx));
        })
        .detach();
    }

    /// Relit les fichiers choisis, sans rien écrire.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.fixture {
            return cx.notify();
        }
        self.read_gen += 1;
        if self.sources.is_empty() {
            self.preview = None;
            self.previewed = None;
            self.reading = false;
            return cx.notify();
        }
        self.reading = true;
        let generation = self.read_gen;
        let (storage, plan) = (self.storage.clone(), self.plan());
        let read = plan.clone();
        cx.spawn(async move |this, cx| {
            let preview = cx.background_executor().spawn(async move { preview_import(&storage, &read) }).await;
            let _ = this.update(cx, |p, cx| {
                // Une sélection plus récente relit à son tour : seule la dernière lecture compte.
                if p.read_gen == generation {
                    p.reading = false;
                    p.preview = Some(preview);
                    p.previewed = Some(plan);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // --- Import ------------------------------------------------------------------------------

    /// L'aperçu lu décrit exactement la sélection actuelle et chaque fil lisible a sa destination.
    pub fn can_import(&self) -> bool {
        self.running.is_none()
            && !self.reading
            && self.preview.as_ref().is_some_and(ImportPreview::ready)
            && self.previewed.as_ref() == Some(&self.plan())
    }

    /// Le profil en service a changé depuis l'ouverture : rien n'est écrit pour l'ancien.
    fn profile_changed(&self, cx: &App) -> bool {
        AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).draft_profile() != self.profile)
    }

    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.can_import() || self.fixture {
            return;
        }
        let Some(preview) = self.preview.clone() else { return };
        if self.profile_changed(cx) {
            self.notice = Some(Notice::ProfileChanged);
            return cx.notify();
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.running = Some(stop.clone());
        self.notice = None;
        let (storage, plan) = (self.storage.clone(), self.plan());
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { preview.confirm(&storage, &plan, &mut |_| !stop.load(Ordering::SeqCst)) })
                .await;
            let _ = this.update(cx, |p, cx| {
                p.running = None;
                p.notice = None;
                let changed = p.open.as_ref().is_some_and(|thread| report.entries.iter().any(|entry| {
                    entry.outcome == ItemOutcome::Updated && entry.provider == thread.provider
                        && entry.conversation_id.as_deref() == Some(thread.conversation_id.as_str())
                }));
                p.report = Some(report);
                p.reload_threads(cx);
                // Les anciens indices de sélection pourraient désormais viser un autre message.
                if changed && let Some(open) = p.open.as_ref()
                    && let Some(index) = p.threads.iter().position(|t| t.provider == open.provider && t.conversation_id == open.conversation_id)
                {
                    p.open_thread(index, cx);
                }
                p.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Arrête avant le fichier suivant ; ce qui est écrit l'est en entier.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = &self.running {
            stop.store(true, Ordering::SeqCst);
            cx.notify();
        }
    }

    // --- Archives et extraits ----------------------------------------------------------------

    pub fn open_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.threads.get(index) else { return };
        self.picks.clear();
        self.recent = None;
        self.expanded = None;
        self.notice = None;
        self.messages_shown = PAGE;
        if self.fixture {
            self.open = Some(fixture_thread(entry));
            return cx.notify();
        }
        match load_thread(&self.storage, &self.profile, entry.provider, &entry.conversation_id) {
            Ok(thread) => {
                self.open = Some(thread);
                self.check_native(cx);
            }
            Err(e) => {
                self.open = None;
                self.notice = Some(Notice::Store(e));
            }
        }
        cx.notify();
    }

    pub fn close_thread(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.recent = None;
        self.picks.clear();
        self.expanded = None;
        cx.notify();
    }

    pub fn toggle_pick(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.picks.remove(&index) {
            self.picks.insert(index);
        }
        cx.notify();
    }

    pub fn show_more_threads(&mut self, cx: &mut Context<Self>) {
        self.threads_shown = self.threads_shown.saturating_add(PAGE);
        cx.notify();
    }

    pub fn show_more_messages(&mut self, cx: &mut Context<Self>) {
        self.messages_shown = self.messages_shown.saturating_add(PAGE);
        cx.notify();
    }

    /// Copie les messages explicitement choisis dans un nouveau brouillon libre, anonyme (ni
    /// compte, ni chemin, ni identifiant) et non envoyé ; aucun autre brouillon n'est touché.
    pub fn copy_to_draft(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = &self.open else { return };
        if self.fixture || self.recent.is_some() {
            return;
        }
        let picks: Vec<usize> = self.picks.iter().copied().collect();
        let text = match excerpt_text(thread, &picks) {
            Ok(text) => text,
            Err(e) => {
                self.notice = Some(Notice::Pick(e));
                return cx.notify();
            }
        };
        self.create_draft(text, cx);
    }

    fn create_draft(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(thread) = &self.open else { return };
        if self.fixture {
            return;
        }
        if self.profile_changed(cx) {
            self.notice = Some(Notice::ProfileChanged);
            return cx.notify();
        }
        if self.running() || import_running(&self.storage, &self.profile) {
            self.notice = Some(Notice::Running);
            return cx.notify();
        }
        // Un autre panneau peut avoir réimporté le même fichier, même sans
        // changer son empreinte (nouveau lecteur, choix d'un autre projet).
        match load_thread(&self.storage, &self.profile, thread.provider, &thread.conversation_id) {
            Ok(current) if &current == thread => {}
            other => {
                self.notice = Some(other.err().map(Notice::Store).unwrap_or(Notice::ArchiveChanged));
                self.close_thread(cx);
                return self.reload_threads(cx);
            }
        }
        let project = thread.destination.clone();
        let drafts = DraftsStore::global(cx);
        let mut busy = self.busy_slots.clone();
        if let Some(store) = AgentsStore::try_global(cx) {
            busy.extend(store.read(cx).starting_draft_slots());
        }
        match excerpt_to_new_draft(&drafts, &busy, text, cx) {
            Ok(slot) => {
                self.picks.clear();
                self.recent = None;
                self.notice = Some(Notice::Copied);
                cx.emit(ImportPanelEvent::OpenDraft { slot, project });
            }
            Err(refusal) => self.notice = Some(Notice::NewDraft(refusal)),
        }
        cx.notify();
    }

    pub(super) fn cancel_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.recent.take().is_none() {
            return false;
        }
        self.notice = None;
        window.focus(&self.recent_focus, cx);
        cx.notify();
        true
    }

    // --- Données fictives ---------------------------------------------------------------------

    /// Panneau rempli de données fictives en mémoire (aperçu, bilan, fils, fil ouvert), pour
    /// essayer le rendu sans fichier ni stockage réel. Les actions d'import y sont inactives.
    pub fn fixture(cx: &mut Context<Self>) -> Self {
        let mut panel = Self::new(Storage::memory(), "fictif", vec!["compte-fictif".into()], cx);
        panel.fixture = true;
        let (preview, report, threads) = fixture_data();
        panel.sources = preview
            .entries
            .iter()
            .map(|e| ImportSource { provider: e.provider, path: PathBuf::from(format!("/fictif/{}", e.source)), account: e.account.clone(), destination: None })
            .collect();
        panel.origins.insert("/fictif/ancien/app".into(), OriginChoice::MoveTo("/fictif/nouveau/app".into()));
        panel.origins.insert("/fictif/garde".into(), OriginChoice::Keep);
        panel.adopt = vec![PathBuf::from("/fictif/worktrees/app-correctif")];
        panel.preview = Some(preview);
        panel.report = Some(report);
        panel.threads = threads;
        panel.open = panel.threads.first().map(fixture_thread);
        panel.picks.insert(0);
        panel
    }
}

// --- Rendu ------------------------------------------------------------------------------------

fn text_line(id: impl Into<ElementId>, text: impl Into<SharedString>, color: Rgba, cx: &App) -> AnyElement {
    let text: SharedString = text.into();
    div()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .min_w_0()
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(color)
        .child(text)
        .into_any_element()
}

fn row() -> gpui_kit::Div {
    div().flex().flex_col().gap(px(4.0)).px(px(12.0)).py(px(8.0)).min_w_0()
}

fn line() -> gpui_kit::Div {
    div().flex().flex_wrap().items_center().gap(px(8.0)).min_w_0()
}

/// « Afficher plus » d'une liste paginée, avec le nombre restant.
fn more_button(id: &'static str, hidden: usize, on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    let shown = hidden.min(PAGE);
    div()
        .px(px(4.0))
        .child(
            Button::new(id)
                .tone(Tone::Ghost)
                .icon(Lucide::ChevronDown)
                .label(tr_format!("Show {shown} more ({hidden} hidden)", "Afficher {shown} de plus ({hidden} masqués)"))
                .on_click(on_click),
        )
        .into_any_element()
}

fn profile_changed_notice() -> &'static str {
    tr(
        "The profile changed since this panel opened: nothing was done. Close it and open it again.",
        "Le profil a changé depuis l’ouverture de ce panneau : rien n’a été fait. Ferme-le puis rouvre-le.",
    )
}

fn ignored_text(i: &inser_core::backend::imports::IgnoredCounts) -> String {
    let (tools, reasoning, context, other) = (i.tools, i.reasoning, i.context, i.other);
    tr_format!(
        "ignored: {tools} tool records, {reasoning} reasoning, {context} context, {other} other",
        "ignorés : {tools} outils, {reasoning} raisonnements, {context} contexte, {other} autres"
    )
}

impl ImportHistoryPanel {
    fn sources_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let busy = self.running.is_some();
        let buttons = line()
            .child(
                Button::new("import-add-codex")
                    .icon(Lucide::FileText)
                    .label(tr("Add Codex files…", "Ajouter des fichiers Codex…"))
                    .disabled(busy || self.fixture)
                    .on_click(cx.listener(|p, _, _, cx| p.pick_files(HistoryProvider::Codex, cx))),
            )
            .child(
                Button::new("import-add-claude")
                    .icon(Lucide::FileText)
                    .label(tr("Add Claude files…", "Ajouter des fichiers Claude…"))
                    .disabled(busy || self.fixture)
                    .on_click(cx.listener(|p, _, _, cx| p.pick_files(HistoryProvider::Claude, cx))),
            )
            .when(recipe::recipe_files(cx).is_some() && !self.fixture, |d| {
                d.child(
                    Button::new("import-add-recipe")
                        .tone(Tone::Ghost)
                        .icon(Lucide::FlaskConical)
                        .label(tr("Add the recipe's synthetic files", "Ajouter les fichiers synthétiques de recette"))
                        .disabled(busy)
                        .on_click(cx.listener(|p, _, _, cx| p.add_recipe_files(cx))),
                )
            });
        let mut rows: Vec<AnyElement> = vec![];
        for (i, source) in self.sources.iter().enumerate() {
            let name = source.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let account = match &source.account {
                Some(a) => tr_format!("Account: {a}", "Compte : {a}"),
                None => tr("Account: not specified", "Compte : non précisé").to_string(),
            };
            let entry = self.preview.as_ref().and_then(|p| p.entries.get(i));
            let mut r = row().child(
                line()
                    .child(tag(source.provider.label(), cx))
                    .child(text_line(("import-source", i), name, t.fg, cx))
                    .child(div().flex_1())
                    .child(
                        Button::new(("import-source-account", i))
                            .tone(Tone::Ghost)
                            .label(account)
                            .disabled(busy || self.fixture)
                            .on_click(cx.listener(move |p, _, _, cx| p.cycle_account(i, cx))),
                    )
                    .child(
                        Button::new(("import-source-remove", i))
                            .tone(Tone::Ghost)
                            .icon(Lucide::X)
                            .name(tr("Remove this file", "Retirer ce fichier"))
                            .disabled(busy || self.fixture)
                            .on_click(cx.listener(move |p, _, _, cx| p.remove_source(i, cx))),
                    ),
            );
            match entry.map(|e| &e.read) {
                Some(Ok(thread)) => {
                    let (messages, skipped, state) = (thread.messages, thread.skipped, thread.state.label());
                    let count = if messages == 1 { "1 message".to_string() } else { format!("{messages} messages") };
                    let skipped = match skipped {
                        0 => tr("No skipped lines", "Aucune ligne écartée").to_string(),
                        1 => tr("1 skipped line", "1 ligne écartée").to_string(),
                        _ => tr_format!("{skipped} skipped lines", "{skipped} lignes écartées"),
                    };
                    let mut detail = format!("{count} · {skipped} · {state}");
                    detail.push_str(" · ");
                    detail.push_str(&ignored_text(&thread.ignored));
                    let color = if thread.state == KnownState::OlderRevision { t.diag_warning } else { t.fg_muted };
                    r = r.child(text_line(("import-source-detail", i), detail, color, cx));
                    let dest = match (&thread.destination, &thread.origin) {
                        (Some(d), Some(o)) if d != o => tr_format!("Project {o} → {d}", "Projet {o} → {d}"),
                        (Some(d), _) => tr_format!("Project {d}", "Projet {d}"),
                        (None, _) => tr(
                            "Choose a destination: keep or move its project below.",
                            "Choisis une destination : garde ou déplace son projet ci-dessous.",
                        )
                        .to_string(),
                    };
                    let color = if thread.destination.is_some() { t.fg_muted } else { t.diag_warning };
                    r = r.child(text_line(("import-source-destination", i), dest, color, cx));
                }
                Some(Err(e)) => r = r.child(text_line(("import-source-detail", i), e.to_string(), t.diag_error, cx)),
                None => {}
            }
            rows.push(r.into_any_element());
        }
        let content = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(text_line(
                "import-help",
                tr(
                    "Only the files you choose are read, read-only. Nothing is moved, changed or started.",
                    "Seuls les fichiers que tu choisis sont lus, en lecture seule. Rien n’est déplacé, modifié ni démarré.",
                ),
                t.fg_muted,
                cx,
            ))
            .child(buttons)
            .when(!rows.is_empty(), |d| d.child(group(rows, cx)))
            .when(self.reading, |d| d.child(text_line("import-reading", tr("Reading the chosen files…", "Lecture des fichiers choisis…"), t.fg_muted, cx)));
        section("import-sources", tr("Import a Codex or Claude history", "Importer un historique Codex ou Claude"), None, true, content, cx)
            .into_any_element()
    }

    fn projects_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let origins = self.preview.as_ref().map(|p| p.origins.clone()).unwrap_or_default();
        let busy = self.running.is_some() || self.fixture;
        let recipe = if self.fixture { None } else { recipe::recipe_files(cx) };
        let mut rows: Vec<AnyElement> = vec![];
        for (j, origin) in origins.iter().enumerate() {
            let choice = match self.origins.get(origin) {
                Some(OriginChoice::Keep) => tr("Kept at the same path", "Gardé au même chemin").to_string(),
                Some(OriginChoice::MoveTo(to)) => tr_format!("Moved to {to}", "Déplacé vers {to}"),
                None => tr("Not chosen yet", "Pas encore choisi").to_string(),
            };
            let (keep_origin, move_origin) = (origin.clone(), origin.clone());
            rows.push(
                row()
                    .child(text_line(("import-origin", j), origin.clone(), t.fg, cx))
                    .child(
                        line()
                            .child(text_line(("import-origin-choice", j), choice, t.fg_muted, cx))
                            .child(div().flex_1())
                            .child(
                                Button::new(("import-origin-keep", j))
                                    .tone(Tone::Ghost)
                                    .icon(Lucide::Folder)
                                    .label(tr("Keep", "Garder"))
                                    .disabled(busy)
                                    .on_click(cx.listener(move |p, _, _, cx| p.set_origin(&keep_origin, Some(OriginChoice::Keep), cx))),
                            )
                            .child(
                                Button::new(("import-origin-move", j))
                                    .tone(Tone::Ghost)
                                    .icon(Lucide::FolderInput)
                                    .label(tr("Choose its new folder…", "Choisir son nouveau dossier…"))
                                    .disabled(busy)
                                    .on_click(cx.listener(move |p, _, _, cx| p.pick_origin_folder(move_origin.clone(), cx))),
                            )
                            .when_some(recipe.clone().filter(|_| origin == recipe::RECIPE_MOVED_ORIGIN), |d, files| {
                                let (to, origin) = (files.moved_to.to_string_lossy().to_string(), origin.clone());
                                d.child(
                                    Button::new(("import-origin-recipe", j))
                                        .tone(Tone::Ghost)
                                        .icon(Lucide::FlaskConical)
                                        .label(tr("Use the recipe folder", "Utiliser le dossier de recette"))
                                        .disabled(busy)
                                        .on_click(cx.listener(move |p, _, _, cx| p.set_origin(&origin, Some(OriginChoice::MoveTo(to.clone())), cx))),
                                )
                            }),
                    )
                    .into_any_element(),
            );
        }
        let mut adopted: Vec<AnyElement> = vec![];
        for (k, path) in self.adopt.iter().enumerate() {
            adopted.push(
                row()
                    .child(line().child(tag(tr("external", "externe"), cx)).child(text_line(("import-adopted", k), path.to_string_lossy().to_string(), t.fg, cx)))
                    .child(text_line(
                        ("import-adopted-note", k),
                        tr("Kept as is: Inser never deletes an adopted worktree.", "Gardé tel quel : Inser ne supprime jamais un worktree adopté."),
                        t.fg_muted,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        if self.sources.is_empty() && self.adopt.is_empty() {
            return None;
        }
        let content = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .when(!rows.is_empty(), |d| d.child(group(rows, cx)))
            .child(
                line()
                    .child(
                        Button::new("import-adopt")
                            .icon(Lucide::FolderGit2)
                            .label(tr("Adopt an existing worktree…", "Adopter un worktree existant…"))
                            .disabled(busy)
                            .on_click(cx.listener(|p, _, _, cx| p.pick_worktree(cx))),
                    )
                    .when_some(recipe, |d, files| {
                        let path = files.worktree.clone();
                        d.child(
                            Button::new("import-adopt-recipe")
                                .tone(Tone::Ghost)
                                .icon(Lucide::FlaskConical)
                                .label(tr("Adopt the recipe worktree", "Adopter le worktree de recette"))
                                .disabled(busy)
                                .on_click(cx.listener(move |p, _, _, cx| p.adopt_folder(path.clone(), cx))),
                        )
                    }),
            )
            .when(!adopted.is_empty(), |d| d.child(group(adopted, cx)));
        Some(section("import-projects", tr("Projects", "Projets"), None, false, content, cx).into_any_element())
    }

    fn confirm_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let preview = self.preview.as_ref()?;
        let count = preview.entries.iter().filter(|e| e.read.is_ok()).count();
        let modes = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(text_line(
                "import-mode-archive",
                tr(
                    "Read-only archive: an imported conversation can be read, never changed.",
                    "Archive en lecture seule : une conversation importée se consulte, sans jamais être modifiée.",
                ),
                t.fg_muted,
                cx,
            ))
            .child(text_line(
                "import-mode-draft",
                tr(
                    "New thread: copy chosen messages into a new draft; nothing is sent before you send it.",
                    "Nouveau fil : copie des messages choisis dans un nouveau brouillon ; rien ne part avant ton envoi.",
                ),
                t.fg_muted,
                cx,
            ))
            .child(text_line("import-mode-native", self.native_mode(cx), t.fg_muted, cx));
        let running = self.running.is_some();
        let actions = line()
            .child(
                Button::new("import-confirm")
                    .tone(Tone::Raised)
                    .icon(if running { Lucide::LoaderCircle } else { Lucide::Archive })
                    .label(if running { tr("Importing…", "Import en cours…").to_string() } else { tr_format!("Import ({count})", "Importer ({count})") })
                    .disabled(!self.can_import() || self.fixture)
                    .on_click(cx.listener(|p, _, _, cx| p.confirm(cx))),
            )
            .when(running, |d| {
                d.child(Button::new("import-stop").tone(Tone::Warn).label(tr("Stop", "Arrêter")).on_click(cx.listener(|p, _, _, cx| p.stop(cx))))
            });
        let mut content = div().flex().flex_col().gap(px(10.0)).child(modes).child(actions);
        if let Some(e) = &preview.index_error {
            content = content.child(text_line("import-index-error", e.to_string(), t.diag_error, cx));
        }
        if let Some(refused) = preview.refused {
            content = content.child(text_line("import-refused", refused.label(), t.diag_error, cx));
        }
        Some(section("import-confirm-section", tr("Import", "Import"), None, false, content, cx).into_any_element())
    }

    fn report_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let report = self.report.as_ref()?;
        let mut summary = report.summary();
        summary.push_str(". ");
        summary.push_str(tr("No session was started.", "Aucune session n’a été démarrée."));
        let mut rows: Vec<AnyElement> = vec![];
        for (i, e) in report.entries.iter().enumerate() {
            let outcome = e.outcome.label();
            let provider = e.provider.label();
            let source = &e.source;
            let color = if e.outcome.failed() { t.diag_error } else { t.fg };
            let mut r = row().child(text_line(("import-report", i), format!("{source} · {provider} · {outcome}"), color, cx));
            if e.skipped_total > 0 {
                let mut parts: Vec<String> = e
                    .skipped
                    .iter()
                    .take(5)
                    .map(|s| {
                        let (n, reason) = (s.line, s.reason.label());
                        tr_format!("line {n}: {reason}", "ligne {n} : {reason}")
                    })
                    .collect();
                let more = e.skipped_total.saturating_sub(parts.len());
                if more > 0 {
                    parts.push(tr_format!("{more} more", "{more} de plus"));
                }
                let lines = parts.join(" · ");
                let text = tr_format!("Isolated: {lines}", "Isolées : {lines}");
                r = r.child(text_line(("import-report-skipped", i), text, t.diag_warning, cx));
            }
            rows.push(r.into_any_element());
        }
        for (k, (path, outcome)) in report.adopted.iter().enumerate() {
            use inser_agents::persist::imports::AdoptOutcome;
            let path = path.to_string_lossy().to_string();
            let (text, color) = match outcome {
                AdoptOutcome::Adopted => (tr_format!("{path} · worktree adopted", "{path} · worktree adopté"), t.fg),
                AdoptOutcome::AlreadyAdopted => (tr_format!("{path} · already adopted", "{path} · déjà adopté"), t.fg_muted),
                AdoptOutcome::Refused(probe) => (format!("{path} · {}", probe.label()), t.diag_error),
                AdoptOutcome::Failed(e) => (format!("{path} · {e}"), t.diag_error),
            };
            rows.push(row().child(text_line(("import-report-adopted", k), text, color, cx)).into_any_element());
        }
        let content = div().flex().flex_col().gap(px(10.0)).child(text_line("import-summary", summary, t.fg, cx)).when(!rows.is_empty(), |d| d.child(group(rows, cx)));
        Some(section("import-report-section", tr("Summary", "Bilan"), None, false, content, cx).into_any_element())
    }

    fn archive_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        if self.threads.is_empty() && self.threads_error.is_none() {
            return None;
        }
        let mut rows: Vec<AnyElement> = vec![];
        let mut project: Option<&str> = None;
        let hidden = self.threads.len().saturating_sub(self.threads_shown);
        for (k, th) in self.threads.iter().enumerate().take(self.threads_shown) {
            if project != Some(th.destination.as_str()) {
                project = Some(th.destination.as_str());
                rows.push(row().child(text_line(("import-project", k), th.destination.clone(), t.fg_muted, cx)).into_any_element());
            }
            let title = if th.title.is_empty() { tr("Untitled", "Sans titre").to_string() } else { th.title.clone() };
            let (provider, messages) = (th.provider.label(), th.messages);
            let label = tr_format!("{provider} · {title} · {messages} messages", "{provider} · {title} · {messages} messages");
            rows.push(
                div()
                    .px(px(4.0))
                    .py(px(2.0))
                    .child(
                        Button::new(("import-thread", k))
                            .tone(Tone::Ghost)
                            .icon(Lucide::MessageSquare)
                            .label(label)
                            .on_click(cx.listener(move |p, _, _, cx| p.open_thread(k, cx))),
                    )
                    .into_any_element(),
            );
        }
        let content = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .when_some(self.threads_error.as_ref(), |d, e| d.child(text_line("import-threads-error", e.to_string(), t.diag_error, cx)))
            .when(!rows.is_empty(), |d| d.child(group(rows, cx)))
            .when(hidden > 0, |d| d.child(more_button("import-more-threads", hidden, cx.listener(|p, _, _, cx| p.show_more_threads(cx)))))
            .children(self.open_thread_view(cx));
        Some(section("import-archive", tr("Imported threads", "Fils importés"), None, false, content, cx).into_any_element())
    }

    fn open_thread_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let thread = self.open.as_ref()?;
        let title = if thread.title.is_empty() { tr("Untitled", "Sans titre").to_string() } else { thread.title.clone() };
        let mut messages: Vec<AnyElement> = vec![];
        let hidden = thread.messages.len().saturating_sub(self.messages_shown);
        for (i, m) in thread.messages.iter().enumerate().take(self.messages_shown) {
            let picked = self.picks.contains(&i);
            let expanded = self.expanded == Some(i);
            let cutoff = m.text.char_indices().nth(MESSAGE_PREVIEW_CHARS);
            let text = match cutoff {
                Some((end, _)) if !expanded => format!("{}…", &m.text[..end]),
                _ => m.text.clone(),
            };
            let role = m.role.label();
            // Une conversation peut contenir plusieurs fois la même question.
            let position = i + 1;
            let name: SharedString = if picked {
                tr_format!("Message {position} · {role}, chosen: {text}", "Message {position} · {role}, choisi : {text}").into()
            } else {
                tr_format!("Message {position} · {role}: {text}", "Message {position} · {role} : {text}").into()
            };
            let message = clickable_row(div().id(("import-message", i)).test_support(), 0.0, 14.0, 8.0, cx)
                .role(gpui_kit::Role::Button)
                .aria_label(name)
                .aria_selected(picked)
                .flex()
                .items_start()
                .gap(px(8.0))
                .on_click(cx.listener(move |p, _, _, cx| p.toggle_pick(i, cx)))
                .child(div().mt(px(2.0)).flex_none().text_color(t.fg_muted).child(gpui_kit::component::Icon::new(if picked { Lucide::Check } else { Lucide::Square })))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_muted).child(role))
                        .child(div().text_size(typography::scaled(typography::size::BODY, cx)).text_color(t.fg).child(text)),
                )
                .into_any_element();
            // Le bouton est séparé du choix de l'extrait. Seul le texte déjà
            // masqué et borné de l'archive peut être déplié, sans relire la source.
            messages.push(
                div().flex().flex_col().min_w_0().child(message)
                    .when(cutoff.is_some(), |d| d.child(
                        line().px(px(14.)).pb(px(6.)).child(
                            Button::new(("import-toggle-message", i))
                                .tone(Tone::Ghost)
                                .icon(if expanded { Lucide::ChevronUp } else { Lucide::ChevronDown })
                                .label(if expanded { tr("Collapse", "Réduire") } else { tr("Show full message", "Afficher tout le message") })
                                .on_click(cx.listener(move |panel, _, _, cx| {
                                    panel.expanded = (!expanded).then_some(i);
                                    cx.notify();
                                })),
                        ),
                    ))
                    .when(m.truncated, |d| d.child(
                        text_line(("import-truncated", i), tr("Message shortened during import.", "Message tronqué à l’import."), t.fg_muted, cx),
                    ))
                    .into_any_element(),
            );
        }
        let count = self.picks.len();
        Some(
            div()
                .id("import-open-thread")
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    line()
                        .child(tag(tr("Read-only", "Lecture seule"), cx))
                        .child(text_line("import-open-title", format!("{} · {title}", thread.provider.label()), t.fg, cx))
                        .child(div().flex_1())
                        .child(
                            Button::new("import-close-thread")
                                .tone(Tone::Ghost)
                                .icon(Lucide::X)
                                .name(tr("Close this thread", "Fermer ce fil"))
                                .on_click(cx.listener(|p, _, _, cx| p.close_thread(cx))),
                        ),
                )
                .child(self.native_view(cx))
                .child(line().child(
                    Button::new("import-recent")
                        .track_focus(&self.recent_focus)
                        .tone(Tone::Ghost)
                        .icon(Lucide::MessageSquare)
                        .label(tr("Continue from recent exchanges", "Reprendre les derniers échanges"))
                        .description(tr("Preview a new draft without sending.", "Prévisualiser un nouveau brouillon sans envoi."))
                        .disabled(self.running() || self.fixture)
                        .on_click(cx.listener(|p, _, w, cx| p.show_recent(w, cx))),
                ))
                .child(group(messages, cx))
                .when(hidden > 0, |d| d.child(more_button("import-more-messages", hidden, cx.listener(|p, _, _, cx| p.show_more_messages(cx)))))
                .child(
                    line().child(
                        Button::new("import-copy-draft")
                            .tone(Tone::Raised)
                            .icon(Lucide::Copy)
                            .label(tr_format!("Copy into a new draft ({count})", "Copier dans un nouveau brouillon ({count})"))
                            .disabled(count == 0)
                            .on_click(cx.listener(|p, _, _, cx| p.copy_to_draft(cx))),
                    ),
                )
                .into_any_element(),
        )
    }
}

impl Render for ImportHistoryPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        if let (Some(recent), Some(thread)) = (&self.recent, &self.open) {
            return self.recent_view(recent, thread, cx);
        }
        div()
            .id("import-history")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.0))
            .py(px(16.0))
            .flex()
            .flex_col()
            .child(self.sources_section(cx))
            .children(self.projects_section(cx))
            .children(self.confirm_section(cx))
            .when_some(self.notice(), |d, n| d.child(div().mt(px(12.0)).child(text_line("import-notice", n, t.fg, cx))))
            .children(self.report_section(cx))
            .children(self.archive_section(cx))
            .into_any_element()
    }
}

// --- Fixture fictive --------------------------------------------------------------------------

fn fixture_data() -> (ImportPreview, ImportReport, Vec<ThreadEntry>) {
    use inser_agents::persist::imports::{ImportFailure, ItemOutcome, PreviewEntry, PreviewThread, ReportEntry};
    use inser_core::backend::imports::{HistoryReadError, IgnoredCounts, SkipReason, SkippedRecord};
    let ignored = IgnoredCounts { tools: 6, reasoning: 3, context: 2, other: 4 };
    let thread = |id: &str, title: &str, origin: &str, dest: &str, messages: usize, skipped: usize| PreviewThread {
        conversation_id: id.into(),
        revision: String::new(),
        title: title.into(),
        origin: Some(origin.into()),
        destination: Some(dest.into()),
        messages,
        skipped,
        ignored,
        redacted: 0,
        state: KnownState::New,
    };
    let entries = vec![
        PreviewEntry { source: "codex-1.jsonl".into(), provider: HistoryProvider::Codex, account: Some("compte-fictif".into()),
            read: Ok(thread("fictif-a", "Corriger le filtre", "/fictif/ancien/app", "/fictif/nouveau/app", 12, 0)) },
        PreviewEntry { source: "codex-2.jsonl".into(), provider: HistoryProvider::Codex, account: None,
            read: Ok(thread("fictif-b", "Ajouter un test", "/fictif/garde", "/fictif/garde", 6, 2)) },
        PreviewEntry { source: "claude-1.jsonl".into(), provider: HistoryProvider::Claude, account: Some("compte-fictif".into()),
            read: Ok(thread("fictif-a", "Relire la page", "/fictif/ancien/app", "/fictif/nouveau/app", 4, 0)) },
        PreviewEntry { source: "casse.jsonl".into(), provider: HistoryProvider::Codex, account: None, read: Err(HistoryReadError::NoConversation) },
    ];
    let preview = ImportPreview {
        entries: entries.clone(),
        origins: vec!["/fictif/ancien/app".into(), "/fictif/garde".into()],
        index_error: None,
        refused: None,
    };
    let report_entries = entries
        .iter()
        .map(|e| {
            let ok = e.read.as_ref().ok();
            ReportEntry {
                source: e.source.clone(),
                provider: e.provider,
                account: e.account.clone(),
                conversation_id: ok.map(|t| t.conversation_id.clone()),
                title: ok.map(|t| t.title.clone()).unwrap_or_default(),
                origin: ok.and_then(|t| t.origin.clone()),
                destination: ok.and_then(|t| t.destination.clone()),
                messages: ok.map_or(0, |t| t.messages),
                skipped: if ok.is_some_and(|t| t.skipped > 0) {
                    vec![SkippedRecord { line: 14, reason: SkipReason::InvalidJson }, SkippedRecord { line: 31, reason: SkipReason::PartialLastLine }]
                } else {
                    vec![]
                },
                skipped_total: ok.map_or(0, |t| t.skipped),
                ignored,
                redacted: 0,
                outcome: match &e.read {
                    Ok(_) => ItemOutcome::Imported,
                    Err(err) => ItemOutcome::Failed(ImportFailure::Read(err.clone())),
                },
            }
        })
        .collect();
    let report = ImportReport {
        entries: report_entries,
        adopted: vec![(PathBuf::from("/fictif/worktrees/app-correctif"), inser_agents::persist::imports::AdoptOutcome::Adopted)],
        interrupted: false,
        refused: None,
    };
    let threads = entries
        .iter()
        .filter_map(|e| {
            let t = e.read.as_ref().ok()?;
            Some(ThreadEntry {
                key: format!("fictif.{}.{}", e.provider.key(), t.conversation_id),
                provider: e.provider,
                conversation_id: t.conversation_id.clone(),
                revision: "0".repeat(64),
                account: e.account.clone(),
                origin: t.origin.clone(),
                destination: t.destination.clone().unwrap_or_default(),
                title: t.title.clone(),
                messages: t.messages,
                skipped: t.skipped,
                imported_at: 0,
                updated_at: 0,
                revisions: 1,
            })
        })
        .collect();
    (preview, report, threads)
}

fn fixture_thread(entry: &ThreadEntry) -> ArchivedThread {
    use inser_core::backend::imports::{HistoryMessage, HistoryRole, IgnoredCounts};
    let message = |role, text: &str| HistoryMessage { role, text: text.into(), at: None, truncated: false };
    ArchivedThread {
        format: inser_agents::persist::imports::IMPORT_FORMAT,
        profile: "fictif".into(),
        provider: entry.provider,
        reader: entry.provider.format().into(),
        conversation_id: entry.conversation_id.clone(),
        revision: entry.revision.clone(),
        source_bytes: None,
        account: entry.account.clone(),
        origin: entry.origin.clone(),
        destination: entry.destination.clone(),
        title: entry.title.clone(),
        started_at: None,
        messages: vec![
            message(HistoryRole::User, "Le filtre des sessions fermées ne garde pas les sessions archivées."),
            message(HistoryRole::Assistant, "Le filtre compare l’état avant le chargement ; je propose de le recalculer après."),
            message(HistoryRole::User, "D’accord, garde la même règle pour la recherche."),
        ],
        skipped: vec![],
        skipped_total: entry.skipped,
        ignored: IgnoredCounts::default(),
        redacted: 0,
        imported_at: 0,
        updated_at: 0,
        revisions: 1,
    }
}
