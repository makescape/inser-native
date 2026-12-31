//! Fiche de la session active, dans sa colonne à côté du fil. Le dernier tour alimente l’état,
//! les résultats et l’activité. Les changements et l’environnement concernent toute la session.
//! Sans colonne, la même fiche se montre sur demande, au-dessus du fil.

use inser_ui::control::{Control, ControlStyle as _};
use std::collections::HashMap;
use std::time::Duration;

use futures::future::Either;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, input::AnyInputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_agents::derive::{is_loose, place_name, shown_project, shown_title};
use inser_agents::harness::{Entry, FolderReason, current_harness_client};
use inser_agents::review::actions::{ReviewActions, slot_of};
use inser_agents::review::copy::FlagState;
use inser_agents::review::panel::{
    Load, PANEL_EVERY_MS, RECAP_FOLD, Section, SessionPanel, SessionPanelEvent, branch_label, loose_repo, pr_state, recap,
};
use inser_agents::review::terminals::session_folder_of;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, ChangesSlot};
use inser_agents::usage::{UsageLevel, busiest, percent, unknown_reason, usage_key, usage_level, window_label};
use inser_agents_ui::theme::ThreadTheme;
use inser_agents_ui::thread::images::{ImagesRead, ThreadImages};
use inser_agents_ui::thread::ThreadView;
use inser_agents_ui::widgets::copy::{CopyState, copy_state};
use inser_core::session_panel::forge::{self, tr};
use inser_core::session_panel::SERVER_DISCOVERY_SUPPORTED;
use inser_core::forge_format as tr_format;
use inser_ui::TokensExt;
use inser_ui::core::CoreHandle;
use inser_ui::mode::AppMode;
use inser_ui::primitives::{Lucide, floating};
use inser_ui::typography::{self, Typography as _};

/// Id de la carte (cible du bouton de la barre de titre).
pub const SESSION_PANEL_ID: &str = "agents-session-panel";

mod clipboard;
mod dashboard;
mod customize;
pub(crate) mod layout;
mod pr_link;
pub(crate) mod review_forge;
mod project_script;
mod pr_discussions;
/// US22 : serveurs locaux vérifiés, adresse manuelle et provenance (T112).
mod servers;
/// US15 : reçu de publication et reprise de l'étape manquante.
mod publication;
/// DEV-INS-92 : « Publier… » et « Pousser », faits par l'app sous Kernel et sous Bash.
pub(crate) mod delivery;
pub use pr_link::{age_label, candidate_label, origin_label, read_line, source_line, status_line, target_line};
mod pr_ci;
pub use pr_ci::{CiLine, CiRole, CiTone, ci_lines};
mod pr_correction;
/// US18 : pile de PR dépendantes, sur demande, une étape confirmée à la fois.
pub mod pr_stack;
pub use pr_correction::{FixAction, FixLine, FixRole, FixView, fix_lines};
use layout::{Canvas, MARGIN, Placement};

// ---------- logique pure ----------

/// Le libellé de la ligne Changements.
pub fn changes_label(files: usize) -> String {
    match files {
        0 => tr("No changes", "Aucun changement").into(),
        1 => tr("1 file", "1 fichier").into(),
        n => tr_format!("{n} files", "{n} fichiers"),
    }
}

/// La branche publiée par « Publier » (journal du harness), si elle y est.
pub fn published_branch(published: Option<&inser_agents::harness::JournalEvent>) -> Option<String> {
    published?.payload.get("branch")?.as_str().map(str::to_string)
}

/// L'adresse de la pull request ouverte par « Publier », si le journal la donne.
pub fn published_pr_url(published: Option<&inser_agents::harness::JournalEvent>) -> Option<String> {
    published?.payload.get("pullRequest")?.get("url")?.as_str().map(str::to_string)
}

/// La pull request de « Publier » est celle que `gh` lit sur la branche du projet : une seule ligne.
pub fn same_pr(published: &str, gh: &str) -> bool {
    published.trim_end_matches('/') == gh.trim_end_matches('/')
}

/// Le nom d'un processus, sans `.exe`.
pub fn process_name(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".exe") { &name[..name.len() - 4] } else { name }
}

/// La ligne Éditeur : les fichiers de la session (worktree) ou le dossier du projet.
pub fn editor_label(session_folder: Option<&str>, repo: &str) -> &'static str {
    match session_folder {
        Some(f) if f != repo => tr("Session files", "Fichiers de la session"),
        _ => tr("Project folder", "Dossier du projet"),
    }
}

/// La fenêtre de l'éditeur s'ouvre, ou passe devant, sur ce dossier (`OpenFolderAlone`).
pub fn open_in_editor(path: &str, window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(inser_ui::actions::OpenFolderAlone { path: path.to_string() }), cx);
}

fn open_folder_label() -> &'static str {
    if cfg!(target_os = "macos") {
        tr("Open in Finder", "Ouvrir dans le Finder")
    } else if cfg!(target_os = "windows") {
        tr("Open in Explorer", "Ouvrir dans l’Explorateur")
    } else {
        tr("Open folder", "Ouvrir le dossier")
    }
}

/// Le gestionnaire de fichiers se tait devant un dossier supprimé : le dire ici.
fn open_folder(path: &str, cx: &mut App) {
    use inser_agents::toasts::{Tone, toast};
    let folder = std::path::Path::new(path);
    if folder.is_dir() {
        cx.open_with_system(folder);
    } else {
        toast(cx, tr_format!("Folder not found: {path}", "Dossier introuvable : {path}"), Tone::Error, Default::default());
    }
}

fn value_of<T: Clone>(load: &Load<T>) -> Option<T> {
    match load {
        Load::Loading { value } | Load::Error { value, .. } => value.clone(),
        Load::Ready { value } => Some(value.clone()),
    }
}

// ---------- la carte ----------

/// Le récapitulatif est un paragraphe inerte. Le parseur de l'éditeur distingue
/// le balisage des caractères de code, de noms de fichiers et de raccourcis.
fn recap_text(source: &str) -> SharedString {
    use markdown::mdast::Node;
    // Garder les sorties massives en texte brut sans construire d'arbre sur le fil UI.
    if source.len() <= 16 * 1024 && source.contains(['*', '_', '`', '['])
        && let Ok(root) = markdown::to_mdast(source, &markdown::ParseOptions::default())
        && let Some([Node::Paragraph(p)]) = root.children().map(Vec::as_slice)
    {
        let text: String = p.children.iter().map(|n| match n {
            Node::Image(image) => image.alt.clone(),
            Node::ImageReference(image) => image.alt.clone(),
            _ => n.to_string(),
        }).collect();
        if !text.trim().is_empty() {
            return text.into();
        }
    }
    source.to_owned().into()
}

/// Même version de transcript que le fil. Les deltas de frappe, les survols et
/// le défilement d'un autre onglet ne changent pas la dernière réponse complète.
#[derive(Default)]
struct Recap {
    version: Option<(u64, i64, usize)>,
    text: Option<SharedString>,
    long: bool,
}

impl Recap {
    fn update(&mut self, epoch: u64, revision: i64, entries: &[Entry]) {
        let version = (epoch, revision, entries.len());
        if self.version == Some(version) {
            return;
        }
        self.version = Some(version);
        self.text = recap(entries).as_deref().map(recap_text);
        self.long = self.text.as_ref().is_some_and(|text| text.chars().nth(RECAP_FOLD).is_some());
    }
}

/// La branche lue pour la fiche : son libellé, ou un dossier qui n'est pas un dépôt Git.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Branch {
    Name(String),
    /// État lisible, sans référence de branche à copier.
    Label(String),
    NoRepository,
}

impl Branch {
    fn from_git(head: Option<&str>, oid: Option<&str>) -> Self {
        let label = branch_label(head, oid);
        if head.is_some_and(|s| !s.is_empty()) && oid.is_some_and(|s| !s.is_empty()) {
            Self::Name(label)
        } else {
            Self::Label(label)
        }
    }
}

/// Un `.git` (dossier, fichier d'un worktree, lien) dans `folder` ou l'un de ses parents, sur le
/// chemin donné comme sur le chemin résolu. Un chemin qu'on ne peut pas examiner compte comme
/// « peut-être » : seul un « non » constaté permet de dire qu'il n'y a pas de dépôt. Quelques
/// `stat` sur les ancêtres, jamais les sous-dossiers.
fn git_metadata_on_path(folder: &std::path::Path) -> bool {
    let Ok(resolved) = std::fs::canonicalize(folder) else { return true };
    [folder, resolved.as_path()].iter().any(|start| {
        start.ancestors().any(|dir| match std::fs::symlink_metadata(dir.join(".git")) {
            Ok(_) => true,
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        })
    })
}

/// L'échec `error` de la lecture de la branche de `folder` veut-il dire « pas de dépôt » ? Deux
/// preuves, toutes deux exigées : Git le dit lui-même, et aucun `.git` n'est sur le chemin. Tout
/// autre échec garde son message : Git introuvable, dépôt nu (« must be run in a work tree »),
/// worktree au dépôt principal supprimé ou index corrompu (leur `.git` est là), Git qui répond
/// dans une autre langue.
fn says_no_repository(error: &str, folder: &std::path::Path) -> bool {
    error.contains("not a git repository") && !git_metadata_on_path(folder)
}

/// La branche de `folder` sur la machine locale : la lecture de toujours (`git status`). Son
/// échec ne devient « pas de dépôt » que dans le cas de [`says_no_repository`]. Aucune découverte
/// de dépôts, aucune autre commande Git.
async fn machine_branch(app: &inser_core::AppState, folder: String) -> Result<Branch, String> {
    let path = std::path::PathBuf::from(&folder);
    match inser_core::commands::git_status(app, "local".into(), folder.into()).await {
        Ok(s) => Ok(Branch::from_git(s.branch.head.as_deref(), s.branch.oid.as_deref())),
        Err(e) => {
            let error = e.to_string();
            if says_no_repository(&error, &path) { Ok(Branch::NoRepository) } else { Err(error) }
        }
    }
}

/// Ce que la carte a lu de la machine pour sa session.
struct Card {
    task_id: String,
    /// La reprise d'une copie libérée demande de relire son dossier et sa branche.
    managed_copy: Option<String>,
    /// Stable pendant toute la vie de cette fiche, y compris si un lien de PR est relu.
    opening: u64,
    bash: bool,
    /// Bash sur un autre hôte : ses dossiers ne se lisent pas ici.
    remote: bool,
    epoch: u64,
    waiting_for_folder: bool,
    folder: Load<String>,
    branch: Load<Branch>,
    /// US22 : le relevé daté, les clics en cours et l'adresse saisie.
    servers: servers::ServerCard,
    /// US11 : la PR de la session, lue depuis son dossier exact.
    link: pr_link::LinkCard,
    /// US12 : le suivi des contrôles demandé par cette fiche (lâché avec elle).
    ci: pr_ci::CiCard,
    squash: HashMap<String, pr_ci::squash::SquashCard>,
    /// US15 : la relecture de la publication de la session.
    publication: publication::PublicationCard,
    delivery: delivery::DeliveryCard,
    recap: Recap,
    recap_open: bool,
    customizing: bool,
    script: Option<project_script::ProjectScript>,
    copies: HashMap<String, Entity<CopyState>>,
    clipboard: clipboard::Actions,
    /// L'ouverture : dossier, PR, puis le premier relevé de la machine.
    _poll: Task<()>,
    /// SP-A03 : les lectures périodiques (branche, serveurs), toutes les `PANEL_EVERY_MS`. Lâchées
    /// quand la fiche est masquée, puis reprises une seule fois à sa réouverture.
    tick: Option<Task<()>>,
    suspended: bool,
    /// SP-A04 : le store a notifié pendant que la carte était masquée et sans rien en
    /// cours. Ses liens sont relus une fois quand elle redevient visible.
    links_stale: bool,
    /// Une saisie dans la fiche flottante survit au retour d’une colonne préférée fermée.
    temporary: bool,
}

pub struct SessionPanelView {
    store: Entity<AgentsStore>,
    panel: Entity<SessionPanel>,
    actions: Entity<ReviewActions>,
    card: Option<Card>,
    link_serial: u64,
    squash_dialog: pr_ci::squash::SquashDialog,
    focus: FocusHandle,
    placement: Placement,
    scroll: gpui_kit::ScrollHandle,
    outside_press: bool,
    thread: Option<(gpui_kit::WeakEntity<ThreadView>, Subscription)>,
    header_space: f32,
    previous: Option<FocusHandle>,
    /// SP-A02 : le clavier était, à la dernière image, dans la fiche, sur son bouton ou dans une
    /// surface ouverte depuis elle. Seul ce clavier-là revient au fil quand il se perd.
    had_focus: bool,
    last_focus: Option<gpui_kit::WeakFocusHandle>,
    /// Le bouton de la fiche d'une fenêtre détachée (`agents-window-panel`), qui peut tenir le
    /// clavier. Il disparaît quand la revue occupe toute la fenêtre.
    trigger: FocusHandle,
    /// Une surface ouverte depuis la fiche était montrée au dernier rendu.
    surface_shown: bool,
    /// SP-A03 : ce qui couvre le fil de cette vue à la dernière mesure.
    cover: Cover,
    /// SP-A04 : le dernier élément de la fiche qui a tenu le clavier (un champ). Masqué, il ne le
    /// reprend pas : un retour du clavier vers lui (fermeture de la palette) va à la première
    /// cible visible. Retiré de la fiche (adresse validée), il rend le clavier à la fiche.
    inner: Option<FocusHandle>,
    secondary: Option<Secondary>,
    /// Tests : relectures du contenu de la carte gardée sans être rendue.
    #[cfg(test)]
    hidden_reads: u32,
    /// Tests : relectures des liens enregistrés de la session.
    #[cfg(test)]
    link_reads: u32,
    _observe: [Subscription; 11],
    _deliveries: [Subscription; 2],
}

#[derive(Default)]
struct Secondary {
    task: String,
}

/// SP-A03 · La cible visible du clavier rendu par la fiche ([`SessionPanelView::focus_back`]).
enum FocusBack {
    Card,
    /// Le fil : sa recherche en cours d'édition, sinon le compositeur.
    Thread(Entity<ThreadView>),
    /// Les onglets de la revue qui occupe la fenêtre.
    Review(Entity<crate::context_panel::ContextPanel>),
}

/// SP-A03 : ce qui couvre le fil, et donc son compositeur.
#[derive(Default)]
enum Cover {
    /// Rien : le fil et son compositeur sont visibles.
    #[default]
    Nothing,
    /// La revue occupe toute la fenêtre détachée : ses onglets sont la cible visible.
    Review(gpui_kit::WeakEntity<crate::context_panel::ContextPanel>),
    /// Le tableau des preuves couvre les volets : aucune cible de la fiche n'est visible.
    Panes,
}

impl SessionPanelView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_panel(SessionPanel::global(cx), false, window, cx)
    }

    pub(crate) fn for_window(panel: Entity<SessionPanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_panel(panel, true, window, cx)
    }

    fn with_panel(panel: Entity<SessionPanel>, secondary: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let actions = ReviewActions::global(cx);
        inser_agents_ui::review::preview::bind_server_panel(window, &panel, cx, Self::show_preview_servers);
        // Seule une ouverture explicite déplace le clavier. L'apparition automatique
        // au changement de fil ou de largeur ne doit jamais interrompre la frappe.
        let focus = cx.subscribe_in(&panel, window, |this, _, event, window, cx| {
            if this.secondary.is_none() && !AppMode::agents_open(cx) {
                return;
            }
            // La barre globale est hors du chemin des raccourcis d’Agents, dans les deux sens.
            let from_bar = window.context_stack().iter().any(|c| c.contains("AgentsTitleBar"));
            match event {
                SessionPanelEvent::Toggled(true) if !this.contains_focus(window, cx) => {
                    this.previous = if from_bar {
                        this.thread.as_ref().and_then(|(thread, _)| thread.upgrade()).map(|t| t.read(cx).input_focus_handle(cx))
                    } else {
                        window.focused(cx)
                    };
                    window.focus(&this.focus, cx);
                }
                SessionPanelEvent::Toggled(false) if from_bar => {
                    this.previous = None;
                    this.give_focus_back(window, cx);
                }
                SessionPanelEvent::Toggled(false) => this.restore_focus(window, cx),
                _ => {}
            }
        });
        // SP-A02 : le clavier tenu par la fiche, son bouton ou sa dernière surface s'est perdu
        // alors que la colonne manque (elle vient de disparaître, ou la surface s'est refermée
        // sans elle) : il va à la première cible visible (SP-A03, [`Self::give_focus_back`]).
        // Jamais un clavier tenu ailleurs, ni tant qu'une surface est montrée.
        let lost = cx.on_focus_lost(window, |this, window, cx| {
            let had = std::mem::take(&mut this.had_focus);
            // Dans sa colonne, seulement un champ qui tenait le clavier et n'est plus là.
            let gone = this.inner.as_ref().is_some_and(|f| f.is_focused(window) && !f.is_rendered(window));
            if (had || this.stray_focus(window)) && (gone || !this.shown(cx)) && !this.surface_open(cx) {
                this.give_focus_back(window, cx);
            }
        });
        let images = ThreadImages::global(cx);
        let sections = panel.read(cx).sections.clone();
        let owner = window.window_handle();
        let me = cx.weak_entity();
        let escape = move |event: &gpui_kit::KeystrokeEvent, window: &Window| {
            event.keystroke.key == "escape" && !event.keystroke.modifiers.modified()
                && window.window_handle() == owner && !Self::overlay_has_focus(window)
        };
        let forges = inser_agents::settings::forges::Forges::global(cx);
        let observe = [
            // Le compositeur et la recherche lient Échap à une action avant on_key_down.
            cx.intercept_keystrokes(move |event, window, cx| {
                if escape(event, window) && let Some(view) = me.upgrade() {
                    view.update(cx, |this, cx| this.escape(true, window, cx));
                }
            }),
            // Ailleurs, laisser d’abord le contrôle actif annuler son édition, sa sélection
            // ou son filtre. GPUI ne notifie ici que les touches propagées ou les actions.
            cx.observe_keystrokes(move |this, event, window, cx| {
                if event.action.is_none() && escape(event, window) {
                    this.escape(false, window, cx);
                }
            }),
            cx.subscribe(&images, |this, _, event: &ImagesRead, cx| {
                if this.card.as_ref().is_some_and(|c| c.task_id == event.task_id) {
                    cx.notify();
                }
            }),
            cx.observe(&sections, |this, _, cx| {
                this.load_usage(false, cx);
                cx.notify();
            }),
            cx.observe(&store, |this, _, cx| this.sync(cx)),
            cx.observe(&panel, |this, _, cx| this.sync(cx)),
            cx.observe_global::<AppMode>(|this, cx| this.sync(cx)),
            cx.observe(&actions, |_, _, cx| cx.notify()),
            // Un GitLab éteint ou rallumé : la fiche relit la merge request de sa session.
            cx.observe(&forges, {
                let mut known = forges.read(cx).off().to_vec();
                move |this: &mut Self, forges, cx| {
                    let now = forges.read(cx).off().to_vec();
                    if std::mem::replace(&mut known, now.clone()) != now {
                        this.read_links(cx);
                    }
                }
            }),
            lost,
            focus,
        ];
        pr_stack::track_stack_window(cx);
        // UIX-A01 : la palette ouverte depuis un élément de la fiche qui n'est plus rendu juge
        // ses commandes là où ira le clavier, et l'y rend.
        let (owner, me) = (cx.entity_id(), cx.weak_entity());
        inser_ui::hooks::Hooks::on_focus_return(owner, cx, move |handle, window, cx| {
            me.upgrade()?.read(cx).focus_return(handle, window, cx).filter(|target| target.is_rendered(window))
        });
        cx.on_release(move |_, cx| inser_ui::hooks::Hooks::remove_focus_return(owner, cx)).detach();
        let size = window.viewport_size();
        let placement = Canvas { width: size.width.into(), height: size.height.into(), narrowest: 0. }
            .placement(ThreadTheme::get(cx).rem(1.).into(), 0.);
        Self {
            squash_dialog: Default::default(),
            store, panel, actions, card: None, link_serial: 0, focus: cx.focus_handle(), placement, thread: None, header_space: 0.,
            scroll: Default::default(), outside_press: false,
            previous: None, had_focus: false, last_focus: None, trigger: cx.focus_handle().tab_stop(true), surface_shown: false,
            cover: Cover::Nothing,
            inner: None,
            secondary: secondary.then(Secondary::default),
            #[cfg(test)]
            hidden_reads: 0,
            #[cfg(test)]
            link_reads: 0,
            _observe: observe,
            _deliveries: Self::observe_deliveries(cx),
        }
    }

    /// Correction et revue publique vivent dans la carte. La pile et la fusion
    /// sont portées par la vue, qui peut servir à l'onglet suivant.
    fn release_card(&mut self, cx: &mut Context<Self>) {
        if self.card.take().is_some() {
            pr_stack::release_stack(cx.entity_id(), cx);
        }
        self.squash_dialog.release();
        self.surface_shown = false;
    }

    pub(crate) fn dialog_shown(&self) -> bool {
        self.surface_shown
    }

    /// La session de la fenêtre n'est plus disponible : la fiche et ce qu'elle tenait partent.
    pub(crate) fn suspend(&mut self, cx: &mut Context<Self>) {
        self.release_card(cx);
        self.thread = None;
        self.had_focus = false;
        if let Some(owner) = &mut self.secondary {
            owner.task.clear();
        }
        self.panel.update(cx, |p, cx| p.reset_layout(cx));
    }

    /// SP-A02 : le volet de la fiche n'est pas montré dans cette image (revue plein cadre d'une
    /// fenêtre détachée compacte, tableau des preuves par-dessus les volets). La mesure est
    /// invalidée : ni bouton, ni raccourci, ni commande. La carte et ses surfaces restent, comme
    /// sans colonne ; `id` : la session de la fenêtre, quand elle est connue. SP-A03 : `review`,
    /// la revue qui occupe alors la fenêtre ; ses onglets reçoivent le clavier rendu par la fiche.
    pub(crate) fn vacate(&mut self, id: Option<&str>, review: Option<&Entity<crate::context_panel::ContextPanel>>, cx: &mut Context<Self>) {
        self.cover = match review {
            Some(review) => Cover::Review(review.downgrade()),
            None => Cover::Panes,
        };
        if let Some(id) = id {
            self.adopt(id, cx);
        } else {
            // Rien de cette vue n'est rendu : son clavier, s'il en avait, va à ce qui la couvre.
            self.had_focus = false;
        }
        self.header_space = 0.;
        self.panel.update(cx, |p, cx| p.reset_layout(cx));
        self.suspend_periodic(cx);
    }

    /// Une fenêtre détachée change d'onglet : la carte de l'ancienne session part.
    fn adopt(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(owner) = &mut self.secondary
            && owner.task != id
        {
            self.previous = None;
            id.clone_into(&mut owner.task);
            self.release_card(cx);
            cx.notify();
        }
    }

    /// Tests : la boucle des lectures périodiques de la carte tourne.
    #[cfg(test)]
    fn periodic_running(&self) -> bool {
        self.card.as_ref().is_some_and(|c| c.tick.is_some())
    }

    /// Le bouton de la fiche d'une fenêtre détachée suit ce focus.
    pub(crate) fn trigger(&self) -> &FocusHandle {
        &self.trigger
    }

    fn shown(&self, cx: &App) -> bool {
        self.task(self.store.read(cx)).is_some_and(|id| self.panel.read(cx).visible(id))
    }

    /// SP-A03 · Une seule règle pour le clavier que la fiche, son bouton ou l'une de ses surfaces
    /// rendent : la première cible visible parmi la fiche, le compositeur et les onglets de la
    /// revue. Jamais une fiche ou un compositeur masqués ; rien quand aucune n'est visible
    /// (tableau des preuves par-dessus les volets).
    fn focus_back(&self, cx: &App) -> Option<FocusBack> {
        let card = matches!(self.cover, Cover::Nothing) && self.task(self.store.read(cx)).is_some_and(|id| self.panel.read(cx).visible(id));
        if card {
            return Some(FocusBack::Card);
        }
        match &self.cover {
            Cover::Nothing => self.thread.as_ref().and_then(|(thread, _)| thread.upgrade()).map(FocusBack::Thread),
            Cover::Review(review) => review.upgrade().map(FocusBack::Review),
            Cover::Panes => None,
        }
    }

    /// Rend le clavier à la cible de [`Self::focus_back`].
    fn give_focus_back(&self, window: &mut Window, cx: &mut App) {
        match self.focus_back(cx) {
            Some(FocusBack::Card) => window.focus(&self.focus, cx),
            Some(FocusBack::Thread(thread)) => thread.update(cx, |t, cx| t.resume_input(window, cx)),
            Some(FocusBack::Review(review)) => review.update(cx, |review, cx| review.focus_tabs(window, cx)),
            None => {}
        }
    }

    /// UIX-A01 · Où va le clavier rendu à `handle`, quand c'est la fiche, son bouton ou l'un de
    /// ses champs et qu'il n'est plus rendu : la même cible que [`Self::give_focus_back`]. Rien
    /// tant qu'une surface de la fiche est montrée (elle garde son clavier) ni pour un autre
    /// élément. La palette en juge ses commandes, et y rend le clavier à sa fermeture.
    fn focus_return(&self, handle: &FocusHandle, window: &Window, cx: &App) -> Option<FocusHandle> {
        let mine = *handle == self.focus || *handle == self.trigger || self.inner.as_ref() == Some(handle);
        if !mine || self.surface_shown {
            return None;
        }
        Some(match self.focus_back(cx)? {
            // La mesure peut déjà annoncer la colonne alors que le chemin des actions
            // est encore celui de l’image précédente. Le fil reste monté entre les deux.
            FocusBack::Card if !self.focus.is_rendered(window) => self.thread.as_ref()?.0.upgrade()?.read(cx).input_focus_handle(cx),
            FocusBack::Card => self.focus.clone(),
            FocusBack::Thread(thread) => thread.read(cx).input_focus_handle(cx),
            FocusBack::Review(review) => review.read(cx).tabs_focus(),
        })
    }

    /// SP-A04 : le clavier est sur la fiche, son bouton ou l'un de ses champs ([`Self::inner`])
    /// alors qu'ils ne sont pas rendus. Seul ce clavier-là, ou celui que la fiche tenait, est
    /// rendu par [`Self::give_focus_back`].
    fn stray_focus(&self, window: &Window) -> bool {
        self.focus.is_focused(window) || self.trigger.is_focused(window) || self.inner.as_ref().is_some_and(|f| f.is_focused(window))
    }

    /// SP-A01 : une surface ouverte depuis la fiche (correction, fusion, pile, revue publique)
    /// est montrée. Elle reste utilisable jusqu'à sa fermeture, même sans colonne.
    fn surface_open(&self, cx: &Context<Self>) -> bool {
        self.correction_surface_open() || self.squash_dialog.shown() || self.pr_stack_surface_open(cx) || self.public_review_open()
    }

    /// Conserver les saisies et les opérations du même fil, même en veille, quand la
    /// colonne manque. Après une consultation flottante, les conserver aussi si la
    /// colonne revient fermée. Seuls les dialogues restent rendus pendant ce temps.
    fn held(&self, id: Option<&str>, cx: &Context<Self>) -> bool {
        id.is_some_and(|id| {
            self.card.as_ref().is_some_and(|c| c.task_id == id && (c.temporary || !self.panel.read(cx).fits(id)))
        })
    }

    /// SP-A03 : une opération lancée depuis la carte est en cours (lecture ou recherche de la PR,
    /// relecture de la publication, préparation d'une correction, opération de la pile), ou une
    /// surface est montrée (correction, pile, revue publique). SP-A04 : pour la fusion, son état
    /// réel, une action en cours ou un récapitulatif montré. Seul ce travail fait relire la carte
    /// gardée sans être rendue.
    fn active(&self, cx: &Context<Self>) -> bool {
        self.surface_open(cx)
            || self.pr_stack_busy(cx)
            || self.card.as_ref().is_some_and(|c| {
                c.squash.values().any(|s| s.engaged(self.link_serial))
                    || c.link.busy()
                    || c.publication.busy()
                    || c.link.correction.reading()
                    || c.link.correction.attempt.is_some()
            })
    }

    fn task<'a>(&'a self, s: &'a AgentsStore) -> Option<&'a str> {
        match &self.secondary {
            Some(owner) => s.session_connected(&owner.task).then_some(owner.task.as_str()),
            None => crate::view::panel_session(s),
        }
    }

    /// Une seule mesure pour la fiche et les deux marges du fil, avant la mise en page.
    pub(crate) fn place(&mut self, id: &str, canvas: Canvas, thread: &Entity<ThreadView>, cx: &mut Context<Self>) -> f32 {
        let header = if self.secondary.is_some() {
            self.adopt(id, cx);
            // Le bandeau d'onglets se trouve déjà au-dessus du cadre.
            0.
        } else {
            crate::session_panes::header(cx)
        };
        if self.thread.as_ref().is_none_or(|(bound, _)| bound.entity_id() != thread.entity_id()) {
            let gauge = thread.read(cx).composer().read(cx).context_gauge().clone();
            let context = cx.observe(&gauge, |this, _, cx| {
                if this.card.is_some() {
                    cx.notify();
                }
            });
            self.thread = Some((thread.downgrade(), context));
            cx.notify();
        }
        // La fiche remonte au niveau du titre ; une recherche ouverte reste au-dessus d'elle.
        let find = thread.read(cx).find_bottom(cx);
        // Studio garde la fiche sous l'en-tête : ses commandes ne se déplacent pas à l'ouverture.
        let top = if find > 0. || inser_ui::appearance::studio(cx) { header + find } else { 0. };
        let mut placement = canvas.placement(ThreadTheme::get(cx).rem(1.).into(), top);
        if !placement.inline {
            // Le bouton du volet reste accessible, sans déplacer son titre.
            placement.top = header + find + MARGIN;
        }
        self.cover = Cover::Nothing;
        self.panel.update(cx, |p, cx| p.set_inline(id, placement.inline, cx));
        // SP-A03 : ici, dans l'image même, car la mesure est lue au rendu (sa notification ne
        // réveille pas `sync`). Seule une fiche visible garde ses suivis périodiques.
        let shown = self.panel.read(cx).visible(id);
        if let Some(card) = self.card.as_mut().filter(|c| c.task_id == id) {
            if shown {
                card.temporary = !placement.inline;
                self.resume_periodic(cx);
            } else {
                self.suspend_periodic(cx);
            }
        }
        if self.placement != placement {
            self.placement = placement;
            cx.notify();
        }
        self.header_space = if shown && placement.top < header { placement.width + MARGIN } else { 0. };
        if shown { placement.inset_end } else { 0. }
    }

    pub(crate) fn header_space(&self) -> f32 {
        self.header_space
    }

    fn overlay_has_focus(window: &Window) -> bool {
        window.context_stack().iter().any(|c| {
            c.contains("InserPalette") || c.contains("AgentsPalette") || c.contains("AgentsOverlay") || c.contains("InserMenu")
        })
    }

    fn focus_moved(&mut self, floating: bool, window: &Window, cx: &mut Context<Self>) -> bool {
        let focus = window.focused(cx).and_then(|h| {
            if h.is_rendered(window) {
                return Some(h.downgrade());
            }
            // Un champ neuf peut recevoir le clavier avant de figurer dans
            // l’arbre de focus. Relire son chemin une fois le rendu terminé.
            if floating {
                cx.defer_in(window, |_, w, cx| {
                    if w.focused(cx).is_some_and(|h| h.is_rendered(w)) {
                        cx.notify();
                    }
                });
            }
            None
        });
        let moved = self.last_focus != focus;
        self.last_focus = focus;
        moved
    }

    fn active_thread(&self, window: &Window, cx: &App) -> Option<Entity<ThreadView>> {
        use gpui_kit::Focusable as _;
        let thread = self.thread.as_ref()?.0.upgrade()?;
        let view = thread.read(cx);
        (matches!(self.cover, Cover::Nothing) && view.focus_handle(cx).is_rendered(window)
            && self.task(self.store.read(cx)) == Some(view.task_id().as_ref())).then_some(thread)
    }

    /// La revue qui détenait le clavier se ferme. Revenir à la superposition
    /// encore visible : un passage par le compositeur ferait disparaître la fiche
    /// et le prochain Échap arrêterait le tour.
    pub(crate) fn overlay_after_review(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        let thread = self.active_thread(window, cx)?;
        if let Some(find) = thread.read(cx).find_bar() {
            return Some(find.read(cx).input_focus_handle(cx));
        }
        (!self.placement.inline && self.shown(cx) && self.focus.is_rendered(window)).then(|| self.focus.clone())
    }

    fn escape(&mut self, before_actions: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.active_thread(window, cx) else { return };
        let view = thread.read(cx);
        let floating = !self.placement.inline && self.panel.read(cx).visible(view.task_id()) && self.focus.is_rendered(window);
        // La poignée de la revue peut détenir le clavier hors du fil actif.
        let search = view.find_bar().is_some();
        if cx.has_active_drag() {
            if floating || search {
                cx.stop_propagation();
            }
            return;
        }
        if before_actions {
            let composing = match window.focused_input(cx) {
                Some(AnyInputState::Input(input)) => input.read(cx).is_composing(),
                Some(AnyInputState::Textarea(input)) => input.read(cx).is_composing(),
                Some(AnyInputState::Editor(input)) => input.read(cx).is_composing(),
                _ => false,
            };
            if composing {
                cx.stop_propagation();
                window.dispatch_action(Box::new(gpui_kit::component::input::Escape), cx);
                return;
            }
            if !thread.read(cx).has_escape_binding(window, cx) {
                return;
            }
        }
        if self.surface_shown {
            cx.stop_propagation();
            self.escape_card(cx);
            return;
        }
        if thread.update(cx, |t, cx| t.dismiss_menu(window, cx)) {
            cx.stop_propagation();
            return;
        }
        if !floating && !search {
            return;
        }
        cx.stop_propagation();
        let back = floating.then_some(&self.focus);
        if thread.update(cx, |t, cx| t.dismiss_overlay(back, window, cx)) {
            return;
        }
        self.escape_card(cx);
    }

    fn escape_card(&mut self, cx: &mut Context<Self>) {
        if self.surface_shown {
            if !self.close_public_review(cx) && !self.close_correction_surface(cx) && !self.close_squash_dialog(cx) {
                self.close_pr_stack_surface(cx);
            }
        } else if self.card.as_ref().is_some_and(|c| c.customizing) {
            self.set_customizing(false, cx);
        } else if !self.cancel_script_removal(cx) && !self.dismiss_script(cx) {
            self.close(cx);
        }
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.previous.take()
            && self.contains_focus(window, cx)
            && previous.is_rendered(window)
        {
            window.focus(&previous, cx);
        }
    }

    /// Le Board et les réglages ne rendent pas cette vue. Arrêter quand même
    /// les lectures périodiques dès que la fiche disparaît.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let id = self.task(s).map(str::to_owned);
        let id = id.as_deref();
        let inactive = (self.secondary.is_none() && !AppMode::agents_open(cx)) || id.is_none();
        let shown = id.is_some_and(|id| self.panel.read(cx).visible(id));
        if inactive || (!shown && !self.held(id, cx)) || self.card.as_ref().is_some_and(|c| Some(c.task_id.as_str()) != id) {
            self.release_card(cx);
        }
        self.adopt_bash_folder(cx);
        // SP-A04 : fiche masquée et sans rien en cours, les liens enregistrés ne sont pas relus,
        // ils le sont une fois au retour de la fiche ([`Self::resume_periodic`]).
        if self.card.is_some() {
            if self.shown(cx) || self.active(cx) {
                self.reread_links(cx);
            } else if let Some(card) = &mut self.card {
                card.links_stale = true;
            }
        }
        if inactive {
            self.panel.update(cx, |p, cx| p.reset_layout(cx));
        }
        cx.notify();
    }

    /// Relit les liens enregistrés de la session ([`Self::sync_link_choice`]).
    fn reread_links(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            self.link_reads += 1;
        }
        self.sync_link_choice(cx);
    }

    /// SP-A03 : fiche masquée, aucun suivi périodique ne tourne sans moyen de l'arrêter. Le
    /// minuteur des lectures de la machine et le suivi des contrôles GitHub de cette fiche sont
    /// lâchés ; les opérations engagées (envoi, fusion, correction, lecture de la PR) continuent.
    fn suspend_periodic(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        card.clipboard = Default::default();
        if card.tick.take().is_some() {
            card.suspended = true;
        }
        self.pause_checks(cx);
    }

    /// SP-A03 : la fiche revenue, une seule reprise : un relevé de la machine tout de suite,
    /// puis le minuteur ; le suivi des contrôles suspendu repart avec le même lecteur. SP-A04 :
    /// les liens enregistrés, si le store a notifié entre-temps, sont relus une fois.
    fn resume_periodic(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card
            && std::mem::take(&mut card.suspended)
        {
            self.read_local(cx).detach();
            self.tick(false, cx);
        }
        self.resume_checks(cx);
        if let Some(card) = &mut self.card
            && std::mem::take(&mut card.links_stale)
        {
            self.reread_links(cx);
        }
    }

    /// Les lectures périodiques de la carte ; `now` : la première tout de suite. Fiche masquée,
    /// rien ne part : elles attendent la reprise.
    fn tick(&mut self, now: bool, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        let Some(card) = &mut self.card else { return };
        if !shown {
            card.tick = None;
            card.suspended = true;
            return;
        }
        card.tick = Some(cx.spawn(async move |this, cx| {
            let mut wait = !now;
            loop {
                if wait {
                    cx.background_executor().timer(Duration::from_millis(PANEL_EVERY_MS)).await;
                }
                wait = true;
                let Ok(read) = this.update(cx, |this, cx| this.read_local(cx)) else { return };
                read.await;
            }
        }));
    }

    pub(crate) fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
            || self.squash_dialog.holds_focus(window, cx)
            || self.public_review_holds_focus(window, cx)
    }

    /// SP-A02 : le clavier est dans la fiche elle-même ou sur son bouton, et aucune surface
    /// ouverte depuis elle n'est montrée. Seul ce clavier-là peut être repris par la vue quand la
    /// fiche disparaît ; un dialogue montré garde toujours le sien.
    pub(crate) fn card_holds_focus(&self, window: &Window, cx: &App) -> bool {
        (self.focus.contains_focused(window, cx) || self.trigger.is_focused(window)) && !self.surface_shown
    }

    /// Le clavier appartient à la fiche : elle, son bouton ou une de ses surfaces, pile comprise.
    fn owns_focus(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.contains_focus(window, cx)
            || self.trigger.is_focused(window)
            || self.card.as_ref().is_some_and(|c| c.link.correction_surface.holds_focus(window, cx))
            || self.pr_stack_surface_holds_focus(window, cx)
    }

    fn local(cx: &App) -> bool {
        cx.has_global::<CoreHandle>() || current_harness_client(cx).is_some_and(|client| client.mock().is_some())
    }

    fn project(&self, task_id: &str, cx: &App) -> Option<String> {
        let store = self.store.read(cx);
        if store.released_copy(task_id).is_some() {
            return None;
        }
        let repo = store.tasks.get(task_id)?.repo.clone();
        (!is_loose(task_id, &repo) && !loose_repo(&repo)).then_some(repo)
    }

    fn managed_copy<'a>(s: &'a AgentsStore, id: &str) -> Option<&'a str> {
        if s.is_bash() || !s.works_in_copy(id) || s.released_copy(id).is_some() {
            return None;
        }
        Some(&s.tasks.get(id)?.repo)
    }

    /// Une nouvelle carte : le dossier (une fois), branche et serveurs (puis toutes les 15 s), la
    /// pull request (à l'ouverture), et ce que la colonne lit déjà (changements, publication, drapeaux).
    fn open_card(&mut self, task_id: String, waiting_for_folder: bool, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let (bash, remote, epoch) = (s.is_bash(), s.bash_paths_remote(), s.epoch);
        let managed_copy = Self::managed_copy(s, &task_id).map(str::to_owned);
        self.scroll = Default::default();
        self.outside_press = false;
        self.link_serial += 1;
        let opening = self.link_serial;
        let poll = cx.spawn({
            let task_id = task_id.clone();
            async move |this, cx| {
                // La vue provisoire d'une session Kernel peut précéder la création de son dossier.
                // Attendre la mise à jour du store, sans annoncer un dossier manquant entre-temps.
                if bash || waiting_for_folder {
                    return;
                }
                // Le dossier de la session (worktree, ou le projet sur place), et la branche
                // d'origine d'un worktree du harness (US75).
                let (folder, origin) = match this.update(cx, |_, cx| session_folder_of(&task_id, cx)) {
                    Ok(t) => t.await,
                    Err(_) => return,
                };
                let ok = this.update(cx, |this, cx| {
                    if this.card.as_ref().is_none_or(|card| card.opening != opening) || this.store.read(cx).epoch != epoch {
                        return;
                    }
                    if let Some(card) = this.card.as_mut().filter(|c| c.task_id == task_id) {
                        card.folder = match folder {
                            Ok(f) => Load::Ready { value: f },
                            Err(e) => Load::Error { error: e, value: None },
                        };
                        card.link.origin = origin;
                        cx.notify();
                    }
                    this.read_links(cx);
                });
                if ok.is_err() {
                    return;
                }
                // Cette tâche part avec sa carte. Gardée sans être affichée, la carte ne relit
                // pas la machine : ses lectures attendent la reprise (SP-A03).
                let _ = this.update(cx, |this, cx| {
                    if this.card.as_ref().is_some_and(|c| c.opening == opening && c.task_id == task_id && c.epoch == this.store.read(cx).epoch) {
                        this.tick(true, cx);
                    }
                });
            }
        });
        let server_card = servers::ServerCard::new(&task_id, cx);
        self.card = Some(Card {
            task_id: task_id.clone(),
            managed_copy,
            opening,
            bash,
            remote,
            epoch,
            waiting_for_folder,
            folder: Load::Loading { value: None },
            branch: Load::Loading { value: None },
            servers: server_card,
            link: pr_link::LinkCard::default(),
            ci: pr_ci::CiCard::default(),
            squash: HashMap::new(),
            publication: publication::PublicationCard::default(),
            delivery: delivery::DeliveryCard::default(),
            recap: Recap::default(),
            recap_open: false,
            customizing: false,
            script: None,
            copies: HashMap::new(),
            clipboard: Default::default(),
            _poll: poll,
            tick: None,
            suspended: false,
            links_stale: false,
            temporary: !self.placement.inline,
        });
        let has_changes = self.store.read(cx).changes.contains_key(&task_id);
        let has_slot = self.actions.read(cx).slots.contains_key(&task_id);
        self.store.update(cx, |s, cx| {
            if !has_changes {
                s.load_changes(&task_id, cx).detach();
            }
            if bash {
                return;
            }
            s.load_flags(false, cx).detach();
        });
        self.adopt_bash_folder(cx);
        self.load_usage(false, cx);
        if !has_slot && !bash {
            self.actions.update(cx, |a, cx| a.load(&task_id, cx)).detach();
        }
    }

    /// Bash ne journalise pas de dossier : celui de la session vient de ses changements. Dès
    /// qu'il est connu, la fiche lit la machine comme avec le Kernel.
    fn adopt_bash_folder(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.card.as_ref().filter(|c| c.bash && !c.remote) else { return };
        let task_id = card.task_id.clone();
        // Avant la première réponse, le dossier du projet pourrait ne pas être celui de la session.
        if !matches!(self.store.read(cx).changes.get(&task_id), Some(ChangesSlot::Ready { .. } | ChangesSlot::Error { .. })) {
            return;
        }
        let Some(folder) = self.folder(&task_id, cx) else { return };
        let Some(card) = self.card.as_mut() else { return };
        if matches!(&card.folder, Load::Ready { value } if *value == folder) {
            return;
        }
        card.folder = Load::Ready { value: folder };
        self.read_links(cx);
        self.tick(true, cx);
    }

    /// Les dossiers de la session se lisent sur cette machine, avec le Kernel comme avec Bash.
    fn on_this_machine(&self, cx: &App) -> bool {
        Self::local(cx) && !self.store.read(cx).bash_paths_remote()
    }

    /// Au rendu et au début d'un geste : une autre fiche a pu parler d'une autre forge entre-temps.
    fn speak(&self) {
        forge::speak(self.card.as_ref().map_or(forge::ForgeKind::GitHub, |c| c.link.forge_kind()));
    }

    fn actions_offered(&self, cx: &App) -> bool {
        self.panel.read(cx).sections.read(cx).items().contains(&(Section::Actions, true))
    }

    fn read_project_branch(p: String, cx: &App) -> impl Future<Output = Result<Branch, String>> + 'static {
        // L'exemple a aussi un CoreHandle. Ses dossiers appartiennent uniquement au harness
        // simulé : ne pas lancer Git ni rechercher de processus sur la machine hôte.
        if let Some(client) = current_harness_client(cx).filter(|client| client.mock().is_some()) {
            let read = client.folder_kind(p.clone());
            return Either::Left(async move {
                let kind = read.await?;
                match kind.reason {
                    Some(FolderReason::Missing) => Err(tr_format!("Folder not found: {p}", "Dossier introuvable : {p}")),
                    Some(FolderReason::NoRepository) => Ok(Branch::NoRepository),
                    Some(FolderReason::NoCommit) => Ok(Branch::Label(branch_label(None, None))),
                    _ => Ok(kind.branch.map(Branch::Name).unwrap_or_else(|| Branch::Label(tr("No Git branch", "Aucune branche Git").into()))),
                }
            });
        }
        Either::Right(inser_ui::core::run(cx, move |c| async move { machine_branch(&c.app, p).await }))
    }

    /// Branche du projet et serveurs locaux.
    fn read_local(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(card) = &self.card else { return Task::ready(()) };
        if card.remote || !Self::local(cx) {
            return Task::ready(());
        }
        let task_id = card.task_id.clone();
        let opening = card.opening;
        let project = self.project(&task_id, cx);
        let branch = project.clone().map(|p| Self::read_project_branch(p, cx));
        // US22 : relevé daté, par identité de processus et racine effective.
        let servers = self.read_servers(cx);
        let glance = self.read_glance(cx);
        cx.spawn(async move |this, cx| {
            glance.await;
            if let Some(branch) = branch {
                let result = branch.await;
                let _ = this.update(cx, |this, cx| {
                    if this.project(&task_id, cx) != project {
                        return;
                    }
                    let epoch = this.store.read(cx).epoch;
                    if let Some(card) = this.card.as_mut().filter(|c| c.opening == opening && c.task_id == task_id && c.epoch == epoch) {
                        card.branch = match result {
                            Ok(value) => Load::Ready { value },
                            Err(e) => Load::Error { error: e, value: None },
                        };
                        cx.notify();
                    }
                });
            }
            servers.await;
        })
    }

    fn load_usage(&self, refresh: bool, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        if !self.panel.read(cx).sections.read(cx).items().contains(&(Section::Usage, true)) {
            return;
        }
        let Some(target) = self.store.read(cx).session_usage(&card.task_id) else { return };
        self.store.update(cx, |s, cx| s.load_usage(target, refresh, cx)).detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        let task_id = card.task_id.clone();
        if !self.store.read(cx).session_connected(&task_id) {
            return;
        }
        let (bash, remote) = (card.bash, card.remote);
        if !remote {
            self.read_local(cx).detach();
            self.read_links(cx);
        }
        if !bash {
            self.actions.update(cx, |a, cx| a.load(&task_id, cx)).detach();
        }
        self.load_usage(true, cx);
        self.store.update(cx, |s, cx| s.load_changes(&task_id, cx).detach());
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = &self.card {
            self.panel.update(cx, |p, cx| p.close_for(&card.task_id, cx));
        }
    }

    fn copy_button(&mut self, key: &str, url: String, label: impl Into<SharedString>, cx: &mut Context<Self>) -> AnyElement {
        let Some(card) = &mut self.card else { return div().into_any_element() };
        let state = card.copies.entry(key.to_string()).or_insert_with(|| copy_state(cx)).clone();
        let copied = state.read(cx).copied();
        let tip: SharedString = match (copied, key) {
            (false, _) => label.into(),
            (true, "path") => tr("Path copied", "Chemin copié").into(),
            (true, _) => tr("Link copied", "Adresse copiée").into(),
        };
        small(
            SharedString::from(format!("agents-sp-copy-{key}")),
            if copied { Lucide::Check } else { Lucide::Copy },
            12.0,
            tip,
            move |_, cx| state.update(cx, |s, cx| s.copy(&url, cx)),
            cx,
        )
    }
}

// ---------- briques ----------

fn icon(lucide: Lucide, cx: &App) -> AnyElement {
    div().flex_none().text_color(cx.tokens().fg_muted).child(Icon::new(lucide).with_size(px(14.0))).into_any_element()
}

fn section(title: &'static str, children: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .mx(px(10.0))
        .flex()
        .flex_col()
        .flex_none()
        .border_t_1()
        .border_color(t.hairline)
        .pt(px(8.0))
        .pb(px(6.0))
        .child(
            div()
                .id(SharedString::from(format!("agents-sp-section-{title}")))
                .role(gpui_kit::Role::Heading)
                .aria_label(title)
                .mb(px(2.0))
                .px(px(6.0))
                .text_role(typography::SECTION_HEADER, cx)
                .text_color(t.fg_faint)
                .child(title),
        )
        .children(children)
        .into_any_element()
}

/// Les lignes de base de la fiche, sans titre ni filet.
fn plain(children: Vec<AnyElement>) -> AnyElement {
    div().mx(px(10.0)).flex().flex_col().flex_none().children(children).into_any_element()
}

type RowClick = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// Le clavier doit pouvoir atteindre aussi les actions hors du cadre défilant.
/// Une demande à la prise de focus laisse ensuite la molette libre.
#[derive(gpui_kit::IntoElement)]
struct PanelAction {
    id: SharedString,
    row: gpui_kit::Stateful<gpui_kit::Div>,
}

impl gpui_kit::RenderOnce for PanelAction {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, cx| (cx.focus_handle().tab_stop(true), std::cell::Cell::new(false)));
        let (focus, had_focus) = state.read(cx);
        let focused = focus.is_focused(window);
        let reveal = !had_focus.replace(focused) && focused;
        self.row
            .when(reveal, |d| d.relative().child(
                gpui_kit::canvas(|bounds, w, _| w.request_autoscroll(bounds), |_, _, _, _| {}).absolute().inset_0(),
            ))
            .test_support()
            .track_focus(focus)
    }
}

/// Fait défiler la fiche jusqu'à ce qui suit : une action de fin de fiche ouvre plus haut.
fn reveal_here() -> AnyElement {
    div()
        .relative()
        .flex_none()
        .child(gpui_kit::canvas(|bounds, w, _| w.request_autoscroll(bounds), |_, _, _, _| {}).absolute().top_0().left_0().w_full().h(px(120.)))
        .into_any_element()
}

/// Une ligne de 30 px : icône, libellé, fin ; sans clic, une simple ligne.
/// Un travail du cœur, qui parle de la forge de la fiche.
fn background<T: Send + 'static>(cx: &App, work: impl Future<Output = T> + Send + 'static) -> futures::future::LocalBoxFuture<'static, T> {
    let work = forge::keep(work);
    Box::pin(inser_ui::core::run(cx, move |_| work))
}

fn row(
    id: impl Into<SharedString>,
    lucide: Lucide,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    title: Option<SharedString>,
    on_click: Option<RowClick>,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let title = title.filter(|tip| *tip != label);
    let text = if title.is_some() {
        label.clone().into_any_element()
    } else {
        inser_agents_ui::widgets::overflow_text("label", label.clone()).into_any_element()
    };
    let row = div()
        .id(id.clone())
        // Cliquable : un bouton ; sinon une ligne d'état, lue comme un texte.
        .role(if on_click.is_some() { gpui_kit::Role::Button } else { gpui_kit::Role::Label })
        .aria_label(label.clone())
        .flex()
        .control(Control::LG, (30.0, 6.0), cx)
        .min_w_0()
        .items_center()
        .gap(px(8.0))
        .px(px(6.0))
        .child(icon(lucide, cx))
        .child(div().min_w_0().flex_1().truncate().text_color(t.fg_soft).child(text))
        .children(trailing)
        .when_some(title, |d, title| d.aria_description(title.clone()).tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx)));
    let Some(f) = on_click else { return row.test_support().into_any_element() };
    let row = row.focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
        .cursor_pointer()
        .hover(move |s| s.bg(t.chrome_hover))
        .on_click(move |_, w, cx| f(w, cx));
    PanelAction { id, row }.into_any_element()
}

fn muted(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(cx.tokens().fg_muted)
        .child(text.into())
        .into_any_element()
}

fn note(text: impl Into<SharedString>, color: gpui_kit::Rgba, cx: &App) -> AnyElement {
    div().px(px(6.0)).pb(px(4.0)).text_role(typography::CAPTION, cx).text_color(color).child(text.into()).into_any_element()
}

fn small(
    id: SharedString,
    lucide: Lucide,
    size: f32,
    label: SharedString,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    gpui_kit::base::Button::new(id)
        .accessibility_label(label.clone())
        .focus_visible(move |d| d.bg(t.panel).shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
        .flex()
        .flex_none()
        .size(px(24.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .text_color(t.fg_muted)
        .cursor_pointer()
        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
        .on_click(move |_, w, cx| on_click(w, cx))
        .child(Icon::new(lucide).with_size(px(size)))
        .into_any_element()
}

// ---------- sections ----------

impl SessionPanelView {
    /// Ouvrir les changements ou l'éditeur ne modifie pas la préférence d'affichage du fil.
    fn leave(&self, f: impl Fn(&mut Window, &mut App) + 'static) -> RowClick {
        let panel = self.panel.clone();
        Box::new(move |w, cx| {
            f(w, cx);
            panel.update(cx, |p, cx| p.dismiss_floating(cx));
        })
    }

    /// Dossier lu sans dépôt : rien n'est comparé, aucune ligne Git n'a de sens.
    fn no_git(&self, task_id: &str, cx: &App) -> bool {
        use inser_agents::harness::ChangesState;
        self.store.read(cx).changes.get(task_id).and_then(ChangesSlot::data)
            .is_some_and(|d| d.state == ChangesState::Ready && !d.truncated && d.files.is_empty() && d.base.is_empty())
    }

    fn changes(&self, task_id: &str, cx: &App) -> Option<AnyElement> {
        use inser_agents::harness::ChangesState;
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let changes = s.changes.get(task_id);
        // Sans Git, ou avant la première lecture, la ligne n'apprendrait rien. Une erreur reste dite.
        if !matches!(changes, Some(ChangesSlot::Error { .. }))
            && (self.no_git(task_id, cx) || changes.is_none_or(|c| c.data().is_none()))
        {
            return None;
        }
        // Une relecture conserve parfois les fichiers précédents. Seul un diff complet
        // et actuel permet d’annoncer un total.
        let mut lines = None;
        let mut tip = None;
        let label = match changes {
            Some(ChangesSlot::Error { error, .. }) => {
                tip = Some(error.clone().into());
                tr("Diff unavailable", "Diff indisponible").into()
            }
            Some(ChangesSlot::Loading { .. }) => tr("Refreshing…", "Actualisation…").into(),
            Some(ChangesSlot::Ready { data }) if data.state == ChangesState::FolderMissing => tr("Folder not found", "Dossier introuvable").into(),
            Some(ChangesSlot::Ready { data }) if data.state == ChangesState::Ready && s.session_connected(task_id) => {
                if inser_agents::thread::changes::incomplete(data) {
                    tr("Partial preview", "Aperçu incomplet").into()
                } else {
                    let count = data.files.len() + inser_agents::thread::changes::folder_files(data);
                    lines = (count > 0).then(|| inser_agents::thread::changes::all_lines(data));
                    match count {
                        // Un serveur MCP a pu écrire sans carte : « aucun changement » serait faux.
                        0 if inser_agents::thread::changes::seen_during_mcp(data) => tr("Files seen during an MCP call", "Fichiers vus pendant un appel MCP").into(),
                        count => changes_label(count),
                    }
                }
            }
            _ => tr("Preparing…", "En préparation…").into(),
        };
        let id = task_id.to_string();
        let open = self.leave(move |_, cx| AgentsStore::global(cx).update(cx, |s, cx| s.show_session_changes(&id, None, cx)));
        let rows = vec![row(
            "agents-sp-changes",
            Lucide::FileDiff,
            label,
            lines.map(|(add, del)| {
                div()
                    .id("agents-sp-lines")
                    .role(gpui_kit::Role::Label)
                    .aria_label(format!("+{add} −{del}"))
                    .test_support()
                    .flex()
                    .flex_none()
                    .gap(px(6.0))
                    .text_role(typography::CAPTION.tabular(), cx)
                    .child(div().text_color(t.git_added).child(format!("+{add}")))
                    .child(div().text_color(t.git_deleted).child(format!("−{del}")))
                    .into_any_element()
            }),
            tip,
            Some(open),
            cx,
        )];
        Some(plain(rows))
    }

    /// Une copie fermée peut avoir été libérée pendant que l’application était arrêtée.
    /// Attendre son premier relevé avant de proposer Finder ou l’éditeur.
    fn checking_copy(&self, id: &str, cx: &App) -> bool {
        let s = self.store.read(cx);
        matches!(s.changes.get(id), Some(ChangesSlot::Loading { data: None }))
            && s.tasks.get(id).is_some_and(|t| t.state == inser_agents::harness::TaskState::Closed)
            && s.works_in_copy(id)
    }

    fn folder(&self, id: &str, cx: &App) -> Option<String> {
        let s = self.store.read(cx);
        if s.released_copy(id).is_some() || self.checking_copy(id, cx) {
            return None;
        }
        if let Some(expected) = Self::managed_copy(s, id) {
            // Une variante gérée n'a qu'un dossier. Ne pas proposer une
            // action système pendant sa vérification ou en cas de divergence.
            let card = self.card.as_ref().filter(|c| c.task_id == id && c.epoch == s.epoch)?;
            let Load::Ready { value } = &card.folder else { return None };
            return (value == expected).then(|| value.clone());
        }
        let path = if s.is_bash() {
            s.changes.get(id).and_then(ChangesSlot::data).map(|d| d.repo.clone())
        } else {
            self.card.as_ref().and_then(|c| value_of(&c.folder))
        };
        path.filter(|p| !p.is_empty()).or_else(|| s.tasks.get(id).map(|t| t.repo.clone()).filter(|p| !p.is_empty()))
    }

    /// La première ligne de la fiche : le dossier de la session, ouvert dans l'éditeur au clic.
    fn place_line(&self, task_id: &str, cx: &Context<Self>) -> AnyElement {
        let s = self.store.read(cx);
        let Some(path) = self.folder(task_id, cx) else {
            return row("agents-sp-title", Lucide::Folder, shown_title(&s.title_of(task_id)), None, None, None, cx);
        };
        let project = self.project(task_id, cx);
        let label = match &project {
            Some(project) => place_name(project),
            None => tr("Session files", "Fichiers de la session").to_owned(),
        };
        let shown = shown_project(&path);
        if s.bash_paths_remote() {
            return row("agents-sp-remote", Lucide::Folder, label, Some(muted(tr("Remote", "Distant"), cx)), Some(shown.into()), None, cx);
        }
        let kind = editor_label(Some(&path), project.as_deref().unwrap_or_default());
        let tip = tr_format!("Open in IDE · {kind} · {shown}", "Ouvrir dans l’IDE · {kind} · {shown}");
        let editor = row("agents-sp-editor", Lucide::Folder, label, None, Some(tip.into()), Some(self.leave(move |w, cx| open_in_editor(&path, w, cx))), cx);
        self.with_copy(clipboard::Kind::Folder, editor, cx)
    }

    fn environment(&self, task_id: &str, project: Option<&str>, local: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        if self.checking_copy(task_id, cx) {
            return None;
        }
        if let Some(remade) = s.released_copy(task_id) {
            let text = inser_agents::review::actions::release::released_text(remade);
            let status = div()
                .id("agents-sp-released")
                .test_support()
                .role(gpui_kit::Role::Status)
                .aria_label(SharedString::from(text.clone()))
                .child(note(text, t.fg_muted, cx))
                .into_any_element();
            return Some(section(Section::Environment.label(), vec![status], cx));
        }
        let mut rows = Vec::new();
        if let Some(path) = self.folder(task_id, cx).filter(|_| !s.bash_paths_remote()) {
            rows.push(row(
                "agents-sp-files",
                Lucide::FolderOpen,
                open_folder_label(),
                None,
                None,
                Some(Box::new(move |_, cx| open_folder(&path, cx))),
                cx,
            ));
        }
        if let Some(Load::Error { error, .. }) = self.card.as_ref().map(|c| &c.folder) {
            rows.push(note(error.clone(), t.fg_faint, cx));
        }
        let id = task_id.to_string();
        let show = |id: String| move |_: &mut Window, cx: &mut App| AgentsStore::global(cx).update(cx, |s, cx| s.show_changes(&id, None, cx));
        let slot = slot_of(&self.actions.read(cx).slots, task_id).clone();
        let branch = self.card.as_ref().map(|c| c.branch.clone());
        match (project, local, branch) {
            (None, _, _) | (_, false, _) | (_, _, None) => {}
            (Some(project), true, Some(branch)) => match branch {
                // Lu à coup sûr : sans dépôt, aucune branche à montrer.
                Load::Ready { value: Branch::NoRepository } => {}
                Load::Ready { value: Branch::Name(value) | Branch::Label(value) } => {
                    let copy = inser_agents::derive::worktree_of(project).is_some();
                    let (origin, tip) = if copy {
                        (tr("Worktree", "Copie"), tr_format!("Worktree branch · {project}", "Branche de la copie · {project}"))
                    } else {
                        (tr("Project", "Projet"), tr_format!("Project branch · {project}", "Branche du projet · {project}"))
                    };
                    let line = row("agents-sp-branch", Lucide::GitBranch, value, Some(muted(origin, cx)), Some(tip.into()), None, cx);
                    rows.push(self.with_copy(clipboard::Kind::Branch { copy }, line, cx));
                }
                Load::Error { error, .. } => {
                    rows.push(row("agents-sp-branch", Lucide::GitBranch, tr("Unable to read branch", "Branche illisible"), None, None, None, cx));
                    rows.push(
                        div()
                            .id("agents-sp-branch-error")
                            .role(gpui_kit::Role::Label)
                            .aria_label(SharedString::from(error.clone()))
                            .child(note(error, t.diag_error, cx))
                            .test_support()
                            .into_any_element(),
                    );
                }
                Load::Loading { .. } => {
                    rows.push(row("agents-sp-branch", Lucide::GitBranch, tr("Reading branch…", "Lecture de la branche…"), None, None, None, cx))
                }
            },
        }
        if let Some(branch) = published_branch(slot.published.as_ref()) {
            rows.push(row(
                "agents-sp-publish",
                Lucide::CloudUpload,
                branch,
                Some(muted(tr("published", "publiée"), cx)),
                Some(tr("Latest publish from this session (harness log)", "Dernière publication de la session (journal du harness)").into()),
                Some(self.leave(show(id))),
                cx,
            ));
        }
        (!rows.is_empty()).then(|| plain(rows))
    }

    /// Les actions facultatives : lier une pull request, saisir l'adresse d'un serveur.
    fn offered_actions(&self, task_id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let me = cx.entity().downgrade();
        let card = self.card.as_ref()?;
        let local = self.on_this_machine(cx);
        let project = self.project(task_id, cx).is_some();
        let mut rows = Vec::new();
        if local && project && !card.link.editing && pr_link::forge_tools(cx).is_some() {
            let me = me.clone();
            rows.push(row(
                "agents-sp-pr-link",
                Lucide::GitPullRequest,
                tr("Link a pull request…", "Lier une pull request…"),
                None,
                None,
                Some(Box::new(move |_, cx| {
                    me.update(cx, |this, cx| this.set_link_editing(true, cx)).ok();
                })),
                cx,
            ));
        }
        if local && !card.servers.editing() && (project || self.folder(task_id, cx).is_some()) {
            rows.push(row(
                "agents-sp-server-manual-add",
                Lucide::Globe,
                tr("Enter a local address…", "Saisir une adresse locale…"),
                None,
                None,
                Some(Box::new(move |_, cx| {
                    me.update(cx, |this, cx| this.set_server_editing(true, cx)).ok();
                })),
                cx,
            ));
        }
        (!rows.is_empty()).then(|| section(Section::Actions.label(), rows, cx))
    }

    fn usage(&self, task_id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let target = s.session_usage(task_id)?;
        let key = usage_key(&target);
        let slot = s.usage.get(&key).cloned().unwrap_or_default();
        let view = slot.view.clone();
        let top = view.as_ref().and_then(|v| busiest(&v.windows, inser_agents::now_ms()));
        let tone = match &top {
            Some((_, used)) => match usage_level(*used) {
                UsageLevel::Ok => t.fg_soft,
                UsageLevel::Warn => t.diag_warning,
                UsageLevel::Over => t.diag_error,
            },
            None => t.fg_muted,
        };
        let value = match &top {
            Some((w, used)) => format!("{} · {}", percent(*used), window_label(w)),
            // Lu sans fenêtre connue, ou refusé : la raison est en info-bulle.
            None if slot.error.is_some() || view.is_some() => "—".into(),
            None => "…".into(),
        };
        let label = view.as_ref().and_then(|v| v.email.clone().or_else(|| v.plan.clone())).unwrap_or_else(|| {
            let engine = s.tasks.get(task_id).and_then(|task| s.engines.iter().find(|e| e.id == task.engine));
            engine.map_or_else(|| tr("Session account", "Compte de la session").into(), |e| e.provider_name.clone())
        });
        let unknown = view.as_ref().filter(|_| top.is_none()).map(unknown_reason);
        let title: SharedString = slot.error.clone().or(unknown).unwrap_or_else(|| tr("Open usage settings", "Ouvrir l'usage dans les réglages").into()).into();
        let trailing = div()
            .flex_none()
            .text_size(typography::scaled(typography::size::XS, cx))
            .tabular_nums()
            .text_color(tone)
            .child(value)
            .into_any_element();
        Some(section(
            Section::Usage.label(),
            vec![row(
                "agents-sp-usage",
                Lucide::Gauge,
                label,
                Some(trailing),
                Some(title),
                Some(self.leave(move |_, cx| {
                    // L'onglet du compte de la session (« Tous les comptes » s'il n'a pas d'onglet).
                    let key = key.clone();
                    AgentsStore::global(cx).update(cx, |s, cx| {
                        s.set_usage_prefs(|p| p.tab = key, cx);
                        s.open_settings(Some(SettingsPage::Named(NamedPage::Usage)), cx);
                        cx.emit(inser_agents::store::AgentsEvent::FocusMain);
                    });
                })),
                cx,
            )],
            cx,
        ))
    }

    /// La section « Pull request » (US11). Hors de cette machine ou sans projet, seuls le reçu
    /// de publication et le choix gardé sont montrés, sans lecture de GitHub.
    fn repository(&mut self, task_id: &str, project: Option<&str>, local: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pull = self.pull_requests(task_id, project.is_some() && local, cx);
        // US15 : la publication suit la PR, dans la même section de la fiche.
        match (pull, self.publication(task_id, project.is_some() && local, cx)) {
            (Some(pull), Some(publication)) => Some(div().flex().flex_col().flex_none().child(pull).child(publication).into_any_element()),
            (pull, publication) => pull.or(publication),
        }
    }

    fn recap(&mut self, task_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let entries = store.logs.get(task_id).map(|l| l.entries.as_slice()).unwrap_or_default();
        let Some(card) = self.card.as_mut() else { return gpui_kit::Empty.into_any_element() };
        card.recap.update(store.epoch, store.transcript_revision(task_id), entries);
        let Recap { ref text, long, .. } = card.recap;
        let open = card.recap_open;
        let body = match text {
            // Le texte de la carte (13 / 20 px), posé par sa racine.
            Some(text) => div()
                .px(px(6.0))
                .text_color(t.fg_soft)
                .when(long && !open, |d| d.line_clamp(4).text_ellipsis())
                .child(text.clone()),
            None => div().px(px(6.0)).text_color(t.fg_muted).child(tr("The agent hasn’t replied yet.", "L'agent n'a encore rien répondu.")),
        };
        let mut rows = vec![body.into_any_element()];
        if long {
            rows.push(
                div()
                    .id("agents-sp-recap-more")
                    .role(gpui_kit::Role::Button)
                    .aria_label(if open { tr("Show less", "Voir moins") } else { tr("Show more", "Voir plus") })
                    .aria_expanded(open)
                    .mt(px(2.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .text_role(typography::BUTTON_SM, cx)
                    .text_color(t.fg_muted)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(t.fg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(card) = &mut this.card {
                            card.recap_open = !card.recap_open;
                            cx.notify();
                        }
                    }))
                    .child(if open { tr("Show less", "Voir moins") } else { tr("Show more", "Voir plus") })
                    .into_any_element(),
            );
        }
        section(Section::Reply.label(), rows, cx)
    }
}

impl SessionPanelView {
    /// La fiche n'est pas rendue. Quand le fil manque de place ou après une ouverture temporaire, la carte
    /// est gardée (SP-A02, [`Self::held`]) ; seules ses surfaces sont montrées. SP-A03 : son
    /// contenu, qui pose les surfaces et fait aboutir ce qui est en cours, n'est relu que si une
    /// opération ou une surface est active ; sinon rien n'est relu, ni disque ni forge, et la
    /// carte ne garde que ses champs saisis.
    fn render_hidden(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(task_id) = id.filter(|id| self.held(Some(id), cx)) {
            // Les champs propres à la fiche ne naissent pas sans elle : ils prendraient le clavier.
            self.ensure_correction_editor(window, cx);
            self.squash_dialog.clear();
            if self.active(cx) && !self.card.as_ref().is_some_and(|c| c.customizing) {
                #[cfg(test)]
                {
                    self.hidden_reads += 1;
                }
                let _ = self.content(&task_id, cx);
            }
            let surfaces: Vec<AnyElement> = [
                self.correction_surface(window, cx),
                self.squash_dialog(window, cx),
                self.pr_stack_surface(window, cx),
                self.public_review_surface(window, cx),
            ]
            .into_iter()
            .flatten()
            .collect();
            self.surface_shown = !surfaces.is_empty();
            // SP-A03 : une surface refermée sans colonne rend le clavier à qui l'avait, ou à la
            // fiche ; masquée, la fiche ne le garde pas : première cible visible.
            if !self.surface_shown {
                self.restore_focus(window, cx);
            }
            if !self.surface_shown && self.stray_focus(window) && !self.trigger.is_focused(window) {
                self.give_focus_back(window, cx);
            }
            return div().children(surfaces).into_any_element();
        }
        self.release_card(cx);
        self.restore_focus(window, cx);
        div().into_any_element()
    }
}

impl Render for SessionPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Lu sur l'image précédente : ce que le clavier tenait avant que cette image ne retire
        // la fiche, son bouton ou une surface.
        self.had_focus = self.owns_focus(window, cx);
        // Une ouverture depuis le fil peut rendre la fiche avant que Toggled lui
        // donne le clavier. Seul un retour dans le fil doit la masquer.
        let was_floating = !self.placement.inline && self.focus.is_rendered(window);
        let moved = self.focus_moved(was_floating, window, cx);
        let s = self.store.read(cx);
        let placement = self.placement;
        let Some(id) = self.task(s).filter(|id| self.panel.read(cx).visible(id)) else {
            let id = self.task(s).map(str::to_owned);
            return self.render_hidden(id, window, cx);
        };
        let task_id = id.to_owned();
        if was_floating && moved && !self.surface_shown && !self.surface_open(cx)
            && !Self::overlay_has_focus(window)
            && let Some(thread) = self.active_thread(window, cx)
            && thread.read(cx).body_has_focus(window, cx)
        {
            self.panel.update(cx, |p, cx| p.dismiss_floating(cx));
            return self.render_hidden(Some(task_id), window, cx);
        }
        let (bash, remote) = (s.is_bash(), s.bash_paths_remote());
        let starting = !bash && s.tasks.get(id).is_some_and(|task| {
            task.state == inser_agents::harness::TaskState::Starting || (task.repo.is_empty() && s.echoes.contains_key(id))
        });
        if self.focus.contains_focused(window, cx) {
            self.inner = window.focused(cx);
        }
        if self.card.as_ref().is_none_or(|c| {
            c.task_id != task_id || c.bash != bash || c.remote != remote || c.epoch != s.epoch || (c.waiting_for_folder && !starting)
                || c.managed_copy.as_deref() != Self::managed_copy(s, &task_id)
        }) {
            if self.card.is_some() {
                self.release_card(cx);
            }
            self.open_card(task_id.clone(), starting, cx);
        }
        // Tout ce qui suit parle de sa forge.
        self.speak();
        let t = *cx.tokens();
        let customizing = self.card.as_ref().is_some_and(|c| c.customizing);
        let head = if customizing {
            div()
                .id("agents-sp-title")
                .role(gpui_kit::Role::Label)
                .aria_label(tr("Customize panel", "Personnaliser la fiche"))
                .px(px(6.0))
                .truncate()
                .text_color(t.fg_muted)
                .child(tr("Customize panel", "Personnaliser la fiche"))
                .into_any_element()
        } else {
            self.place_line(&task_id, cx)
        };
        let refreshing = self.on_this_machine(cx) && self.project(&task_id, cx).is_some()
            && self.card.as_ref().is_some_and(|c| c.link.busy());
        self.ensure_link_editor(window, cx);
        self.ensure_correction_editor(window, cx);
        self.ensure_server_editor(window, cx);
        self.squash_dialog.clear();
        let content = if customizing { self.customize(cx) } else { self.content(&task_id, cx) };
        let script = if customizing { None } else { self.script_form(cx) };
        let add_script = if customizing { None } else { self.script_button(cx) };
        // US14 : la surface de correction, centrée sur la fenêtre, par-dessus la fiche et le fil.
        let correction = self.correction_surface(window, cx);
        let squash = self.squash_dialog(window, cx);
        // US18 : la pile ouverte, dans sa propre surface centrée.
        let stack = self.pr_stack_surface(window, cx);
        let public_surface = self.public_review_surface(window, cx);
        self.surface_shown = correction.is_some() || squash.is_some() || stack.is_some() || public_surface.is_some();
        let me = cx.entity().downgrade();
        let refresh = small(
            "agents-sp-refresh".into(),
            Lucide::RefreshCw,
            13.0,
            tr("Refresh panel", "Actualiser le panneau").into(),
            {
                let me = me.clone();
                move |_, cx| {
                    me.update(cx, |this, cx| this.refresh(cx)).ok();
                }
            },
            cx,
        );
        let refresh = if refreshing {
            div()
                .flex()
                .flex_none()
                .size(px(24.0))
                .items_center()
                .justify_center()
                .text_color(t.fg_muted)
                .child(crate::ui::spinning("agents-sp-spin", Lucide::RefreshCw, 13.0))
                .into_any_element()
        } else {
            refresh
        };
        let customize = small(
            "agents-sp-customize".into(),
            if customizing { Lucide::Check } else { Lucide::SlidersHorizontal },
            14.,
            if customizing { tr("Done", "Terminer") } else { tr("Customize panel", "Personnaliser la fiche") }.into(),
            {
                let me = me.clone();
                move |_, cx| { let _ = me.update(cx, |this, cx| this.set_customizing(!customizing, cx)); }
            },
            cx,
        );
        div()
            .absolute()
            .top(px(placement.top))
            .bottom(px(MARGIN))
            .right(px(MARGIN))
            .w(px(placement.width))
            .flex()
            .flex_col()
            .child(
                floating(cx)
                    .id(SESSION_PANEL_ID)
                    .group("agents-sp-card")
                    .test_support()
                    .track_focus(&self.focus)
                    .tab_group()
                    .role(if placement.inline { gpui_kit::Role::Group } else { gpui_kit::Role::Dialog })
                    .aria_label(tr("Session panel", "Panneau de la session"))
                    .when(!placement.inline, |d| {
                        // Le voile peut disparaître dès l’appui, avant le relâchement.
                        d.on_mouse_down_out(cx.listener(|this, e: &gpui_kit::MouseDownEvent, window, cx| {
                            this.outside_press = e.button == gpui_kit::MouseButton::Left && !this.surface_shown && !this.surface_open(cx)
                                && !Self::overlay_has_focus(window);
                        }))
                        .on_mouse_up_out(gpui_kit::MouseButton::Left, cx.listener(|this, _, window, cx| {
                            // Le clic sur le bouton est traité avant cette fermeture idempotente.
                            // Une surface ouverte depuis la fiche garde la main, voile compris.
                            if std::mem::take(&mut this.outside_press) && !this.surface_open(cx) {
                                cx.defer_in(window, |this, _, cx| {
                                    if !this.surface_open(cx) {
                                        this.panel.update(cx, |p, cx| p.dismiss_floating(cx));
                                    }
                                });
                            }
                        }))
                    })
                    .occlude()
                    .flex()
                    .flex_col()
                    .max_h_full()
                    .overflow_hidden()
                    .rounded(px(14.0))
                    .pb(px(8.0))
                    .text_role(typography::MENU_ITEM, cx)
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.modifiers.modified() {
                            return;
                        }
                        if e.keystroke.key == "escape" {
                            if placement.inline || this.thread.is_none() {
                                cx.stop_propagation();
                                this.escape_card(cx);
                            }
                        } else if !placement.inline && !this.surface_open(cx) {
                            let mut offset = this.scroll.offset();
                            let page = this.scroll.bounds().size.height;
                            offset.y += match e.keystroke.key.as_str() {
                                "up" if this.focus.is_focused(window) => px(20.),
                                "down" if this.focus.is_focused(window) => -px(20.),
                                "pageup" => page,
                                "pagedown" => -page,
                                _ => return,
                            };
                            this.scroll.set_offset(offset);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(2.0))
                            .pt(px(6.0))
                            .pl(px(10.0))
                            .pr(px(10.0))
                            .child(div().min_w_0().flex_1().child(head))
                            .children(add_script)
                            // Discret comme dans T3 Code : visible au survol, au clavier ou pendant la lecture.
                            .when(!customizing, |d| d.child(
                                div()
                                    .flex_none()
                                    .when(!refreshing && !self.focus.contains_focused(window, cx), |d| {
                                        d.opacity(0.).group_hover("agents-sp-card", |d| d.opacity(1.))
                                    })
                                    .child(refresh),
                            ))
                            .child(customize),
                    )
                    .child(
                        div()
                            .when(self.focus.contains_focused(window, cx), |d| {
                                let scroll = self.scroll.clone();
                                d.on_children_prepainted(move |_, w, _| {
                                    let Some(row) = w.take_autoscroll() else { return };
                                    let area = scroll.bounds();
                                    let delta = if row.top() < area.top() {
                                        area.top() - row.top()
                                    } else {
                                        (area.bottom() - row.bottom()).min(px(0.))
                                    };
                                    if delta != px(0.) {
                                        let mut offset = scroll.offset();
                                        offset.y += delta;
                                        scroll.set_offset(offset);
                                        w.on_next_frame(|w, _| w.refresh());
                                    }
                                })
                            })
                            .id(SharedString::from(format!("agents-sp-body-{task_id}-{customizing}")))
                            // Zone défilante annoncée : l'accessibilité peut amener une rangée hors de vue
                            // à l'écran avant de l'activer.
                            .role(gpui_kit::Role::ScrollView)
                            .aria_label(tr("Session panel content", "Contenu du panneau de la session"))
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(script)
                            .children(content),
                    ),
            )
            .children(correction)
            .children(squash)
            .children(stack)
            .children(public_surface)
            .into_any_element()
    }
}

/// Tests : affiche une section masquée par défaut.
#[cfg(test)]
pub(crate) fn show_section(section: Section, cx: &mut App) {
    let sections = SessionPanel::global(cx).read(cx).sections.clone();
    sections.update(cx, |s, cx| {
        if s.items().contains(&(section, false)) {
            s.edit(inser_agents::review::panel::SectionEdit::Toggle(section), cx);
        }
    });
}

/// Tests : ferme la fiche comme sa bascule, dans une fenêtre montée sans barre de titre.
#[cfg(test)]
pub(crate) fn close_panel(task: &str, cx: &mut App) {
    SessionPanel::global(cx).update(cx, |p, cx| p.close_for(task, cx));
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::JournalEvent;
    use serde_json::json;

    fn published(payload: serde_json::Value) -> JournalEvent {
        JournalEvent {
            seq: 1,
            ts_ms: 0,
            task_id: "t".into(),
            turn: None,
            kind: "changes.published".into(),
            payload: payload.as_object().cloned().unwrap_or_default(),
        }
    }

    #[test]
    fn une_relecture_de_meme_longueur_et_une_reconnexion_actualisent_la_fiche() {
        use inser_agents::harness::{Block, MessageKind, Role};
        let mut card = Recap::default();
        let mut entries = [Entry {
            v: 1, seq: 1, ts_ms: 0, turn: Some(1), role: Role::Assistant,
            message: Some(MessageKind::Final), content: vec![Block::text("é".repeat(RECAP_FOLD + 1))],
            origin: None,
        }];
        card.update(1, 0, &entries);
        assert!(card.long);
        let first = card.text.clone().unwrap();
        card.update(1, 0, &entries);
        assert_eq!(first.as_ptr(), card.text.as_ref().unwrap().as_ptr());
        entries[0].content = vec![Block::text("**Restauré**")];
        card.update(1, 4, &entries);
        assert_eq!(card.text.as_deref(), Some("Restauré"));
        assert!(!card.long);
        entries[0].content = vec![Block::text("Nouvelle connexion")];
        card.update(2, 4, &entries);
        assert_eq!(card.text.as_deref(), Some("Nouvelle connexion"));
        card.update(2, 4, &[]);
        assert!(card.text.is_none());
    }

    #[test]
    fn la_fiche_garde_les_mots_et_les_noms_de_fichiers_sans_balisage() {
        assert_eq!(recap_text("**⌘K** ouvre `src/my_file.rs`. _OK_").as_ref(), "⌘K ouvre src/my_file.rs. OK");
        assert_eq!(recap_text("src/a_b_c.ts et `**/*.rs`").as_ref(), "src/a_b_c.ts et **/*.rs");
        assert_eq!(recap_text("Voir [le diff](https://example.org) et ![la trace](trace.png)").as_ref(), "Voir le diff et la trace");
        assert_eq!(recap_text("Saisie `inachevée").as_ref(), "Saisie `inachevée");
    }

    #[test]
    fn libelles() {
        assert_eq!(changes_label(0), "No changes");
        assert_eq!(changes_label(1), "1 file");
        assert_eq!(changes_label(3), "3 files");
        assert_eq!(process_name("node.EXE"), "node");
        assert_eq!(process_name("vite"), "vite");
        assert_eq!(editor_label(Some("C:/wt/x"), "C:/p"), "Session files");
        assert_eq!(editor_label(Some("C:/p"), "C:/p"), "Project folder");
        assert_eq!(editor_label(None, "C:/p"), "Project folder");
    }

    #[test]
    fn publication_lue_au_journal() {
        let e = published(json!({ "branch": "termorcharness/t", "pullRequest": { "url": "https://github.com/o/r/pull/4/" } }));
        assert_eq!(published_branch(Some(&e)).as_deref(), Some("termorcharness/t"));
        assert_eq!(published_pr_url(Some(&e)).as_deref(), Some("https://github.com/o/r/pull/4/"));
        assert!(same_pr("https://github.com/o/r/pull/4/", "https://github.com/o/r/pull/4"));
        assert!(!same_pr("https://github.com/o/r/pull/4", "https://github.com/o/r/pull/5"));
        let bare = published(json!({ "branch": 3, "pullRequest": null }));
        assert_eq!(published_branch(Some(&bare)), None);
        assert_eq!(published_pr_url(Some(&bare)), None);
        assert_eq!(published_branch(None), None);
    }

    #[test]
    fn valeur_gardee_pendant_la_relecture() {
        assert_eq!(value_of(&Load::Loading { value: Some(3) }), Some(3));
        assert_eq!(value_of(&Load::<u8>::Error { error: "x".into(), value: None }), None);
        assert_eq!(value_of(&Load::Ready { value: 1 }), Some(1));
    }

    #[gpui_kit::test]
    fn la_demo_lit_le_depot_simule_et_conserve_ses_erreurs(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, test::TestWindowExt as _};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};

        let mock = MockHarness::new(MockOptions::instant());
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            assert!(!cx.has_global::<CoreHandle>());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert("tache".into(), serde_json::from_value(json!({
                    "taskId":"tache","repo":"","engine":"codex","state":"starting"
                })).unwrap());
                s
            });
            AgentsStore::set_global(cx, store);
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            let card = view.card.as_ref().unwrap();
            assert!(card.waiting_for_folder);
            assert!(matches!(card.folder, Load::Loading { .. }));
        });
        assert!(mock.calls_to("harness_folder_kind").is_empty());
        cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| {
            let task = s.tasks.get_mut("tache").unwrap();
            task.repo = "C:/Projets/inser".into();
            task.state = inser_agents::harness::TaskState::Idle;
            cx.notify();
        }));
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_folder_kind"), [json!({"folder": "C:/Projets/inser"})]);
        view.read_with(cx, |view, _| {
            let card = view.card.as_ref().unwrap();
            assert!(!card.waiting_for_folder);
            assert_eq!(card.branch, Load::Ready { value: Branch::Name("main".into()) });
            // Démo sans double de forge : le profil et le journal sont lus, GitHub jamais.
            assert!(card.link.saved.as_ref().is_some_and(|s| s.as_ref().is_ok_and(|s| s.links.is_empty())));
            assert!(!card.link.busy() && card.link.report.is_none() && card.link.resolution().active.is_empty());
            // US22 : la démo date un relevé vide sans lire la machine hôte.
            let now = inser_agents::now_ms();
            assert!(card.servers.board.rows(now).is_empty() && card.servers.board.doubtful().is_empty());
            assert_eq!(card.servers.board.status(now).map(|s| s.0), Some("No local server found for this session".into()));
        });
        mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(|_, _| {
            Box::pin(std::future::ready(Err("fixture failure".into())))
        })));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.card.as_ref().unwrap().branch, Load::Error { error: "fixture failure".into(), value: None });
        });
        // U57-B01 : le harness simulé dit « pas de dépôt » ; la fiche le dit comme sur la machine.
        mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(|_, _| {
            Box::pin(std::future::ready(Ok(json!({"kind": "folder", "branch": null, "reason": "no-repository"}))))
        })));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.card.as_ref().unwrap().branch, Load::Ready { value: Branch::NoRepository });
        });
    }

    /// Marque le processus enfant des tests Git de la fiche.
    #[cfg(unix)]
    const ISOLATED: &str = "INSER_TEST_U57_GIT_ISOLE";

    /// U57-B02 (revue RU57B-R01, constat 3) : un test Git de la fiche se rejoue dans un processus
    /// enfant à l'environnement vidé. Ni `GIT_DIR`, `GIT_INDEX_FILE`, `GIT_WORK_TREE` ou
    /// `GIT_CONFIG*` du lanceur, ni configuration globale ou système (`HOME` jetable,
    /// `GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_GLOBAL` vers un fichier absent) ; en tête du `PATH`, un
    /// `gh` factice qui laisse un témoin et échoue. Rend vrai dans l'enfant, où le test se joue ;
    /// dans le parent, exige l'enfant vert et aucun appel à `gh`, puis rend faux.
    #[cfg(unix)]
    fn in_isolated_child(test: &str) -> bool {
        use std::os::unix::fs::PermissionsExt as _;
        if std::env::var_os(ISOLATED).is_some() {
            return true;
        }
        let dir = tempfile::tempdir().unwrap();
        let (bin, home, witness) = (dir.path().join("bin"), dir.path().join("home"), dir.path().join("gh-appele"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let gh = bin.join("gh");
        std::fs::write(&gh, format!("#!/bin/sh\necho \"gh $*\" >> '{}'\nexit 97\n", witness.display())).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let inherited = std::env::var_os("PATH").expect("PATH");
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited))).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", test, "--test-threads=1"]).env_clear();
        if let Some(tmp) = std::env::var_os("TMPDIR") {
            child.env("TMPDIR", tmp);
        }
        let out = child
            .env("PATH", path)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("xdg"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", home.join("no-config"))
            .env(ISOLATED, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
        assert!(!witness.exists(), "gh appelé : {}", std::fs::read_to_string(&witness).unwrap_or_default());
        false
    }

    /// `git` pour préparer les dossiers d'essai (dans l'enfant isolé : identité et signature
    /// fixées, aucune configuration héritée).
    #[cfg(unix)]
    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    }

    /// Le libellé de `id` dans la fiche rendue, dans `language`.
    #[cfg(unix)]
    fn branch_text(window: gpui_kit::AnyWindowHandle, id: &'static str, language: inser_core::i18n::Language, cx: &mut gpui_kit::TestAppContext) -> Option<String> {
        use gpui_kit::{AppContext as _, test::TestWindowExt as _};
        cx.update_window(window, |_, w, cx| {
            inser_core::i18n::with_language(language, || {
                w.render_frame(cx);
                w.try_find(id).and_then(|n| n.label().map(str::to_owned))
            })
        })
        .unwrap()
    }

    /// U57-B01, U57-B02, U57-C01 (revues RU57B-R01 et R02) : la branche lue sur la machine, avec
    /// le vrai `git` (dans l'enfant isolé), puis rendue par la fiche, en anglais et en français.
    /// (a) Un dossier sans aucun `.git` sur son chemin n'est pas un dépôt, sans erreur brute.
    /// (b) Un worktree dont le dépôt principal a été supprimé garde « Branche illisible » et le
    /// message de Git, comme (c) un dépôt à l'index corrompu.
    /// La fiche est montée sur le harness simulé, sans `Core` : aucune forge n'est lue (aucun
    /// `gh`, ni réel ni factice), et le `gh` factice de l'enfant le vérifie.
    #[cfg(unix)]
    #[gpui_kit::test]
    fn la_branche_de_la_machine_ne_dit_pas_de_depot_qu_a_coup_sur(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, test::TestWindowExt as _};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};
        use inser_core::i18n::Language;

        if !in_isolated_child("session_panel::tests::la_branche_de_la_machine_ne_dit_pas_de_depot_qu_a_coup_sur") {
            return;
        }
        for key in ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE", "GIT_CONFIG", "GIT_CEILING_DIRECTORIES"] {
            assert!(std::env::var_os(key).is_none(), "{key} hérité");
        }
        // Lectures sur la machine : vrai `git`, backend local, runtime de `Core`.
        let data = tempfile::tempdir().unwrap();
        let core = inser_core::Core::new(inser_core::Paths { data_dir: Some(data.path().join("roaming")), local_data_dir: Some(data.path().join("local")) }).unwrap();
        let read = |folder: &std::path::Path| core.runtime().block_on(machine_branch(&core.app, folder.to_string_lossy().into_owned()));
        // (a) Un dossier ordinaire.
        let plain = tempfile::tempdir().unwrap();
        std::fs::write(plain.path().join("notes.txt"), "rien").unwrap();
        assert!(!git_metadata_on_path(plain.path()), "le dossier temporaire ne doit être dans aucun dépôt");
        assert_eq!(read(plain.path()), Ok(Branch::NoRepository));
        // (d) U57-C01 : ses sous-dossiers ne sont pas explorés. Un sous-dossier illisible et un
        // dépôt imbriqué ne changent rien (la lecture ne regarde que `folder` et ses parents) ;
        // la preuve qu'aucune découverte n'a lieu est le diff : `machine_branch` n'appelle que
        // `git status`, puis des `stat` sur les ancêtres.
        {
            use std::os::unix::fs::PermissionsExt as _;
            let nested = plain.path().join("imbrique");
            std::fs::create_dir_all(&nested).unwrap();
            git(&nested, &["init", "-q"]);
            let locked = plain.path().join("illisible");
            std::fs::create_dir_all(locked.join("profond")).unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let seen = read(plain.path());
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(seen, Ok(Branch::NoRepository));
        }
        // (b) Un worktree dont le dépôt principal a été supprimé.
        let place = tempfile::tempdir().unwrap();
        let main = place.path().join("principal");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        git(&main, &["worktree", "add", "-q", "-b", "copie", "../copie"]);
        let copy = place.path().join("copie");
        assert_eq!(read(&copy), Ok(Branch::Name("copie".into())), "worktree sain");
        std::fs::remove_dir_all(&main).unwrap();
        assert!(git_metadata_on_path(&copy), "le fichier .git du worktree reste");
        let broken = match read(&copy) {
            Err(e) => e,
            other => panic!("worktree cassé : erreur attendue, pas {other:?}"),
        };
        assert!(broken.contains("not a git repository"), "{broken}");
        // (c) Un dépôt à l'index corrompu.
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q"]);
        std::fs::write(repo.path().join(".git").join("index"), "pas un index").unwrap();
        let corrupt = match read(repo.path()) {
            Err(e) => e,
            other => panic!("index corrompu : erreur attendue, pas {other:?}"),
        };
        assert!(!corrupt.is_empty());
        // (e) Revue RU57C-R01 : un dépôt nu créé dans le dossier n'a pas de `.git`, et Git refuse
        // d'y lire un statut : l'erreur est gardée, la fiche ne dit pas « pas de dépôt ».
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        assert!(!git_metadata_on_path(bare.path()), "un dépôt nu n'a pas d'entrée .git");
        let bare_error = match read(bare.path()) {
            Err(e) => e,
            other => panic!("dépôt nu : erreur attendue, pas {other:?}"),
        };
        assert!(!bare_error.contains("not a git repository"), "{bare_error}");
        // (f) Revue RU57C-R01 : Git introuvable, ou tout autre échec, sur un dossier sans `.git` :
        // le message est gardé. Seul « not a git repository » sans `.git` veut dire pas de dépôt.
        assert!(!says_no_repository("programme introuvable : git", plain.path()));
        assert!(!says_no_repository(&bare_error, bare.path()));
        assert!(!says_no_repository(&broken, &copy), "worktree cassé : son .git est là");
        assert!(says_no_repository("fatal: not a git repository (or any of the parent directories): .git", plain.path()));

        // Rendu : la fiche reçoit chaque résultat (harness simulé, sans `Core`, donc sans forge).
        let mock = MockHarness::new(MockOptions::instant());
        let repo_path = copy.to_string_lossy().into_owned();
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            assert!(!cx.has_global::<CoreHandle>());
            assert!(pr_link::forge_tools(cx).is_none(), "aucune forge lisible par la fiche");
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert("tache".into(), serde_json::from_value(json!({
                    "taskId":"tache","repo":repo_path,"engine":"codex","state":"idle"
                })).unwrap());
                s
            });
            AgentsStore::set_global(cx, store);
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            let options = gpui_kit::WindowOptions {
                window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds { origin: Default::default(), size: gpui_kit::size(px(420.0), px(900.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
        });
        let show = |result: Result<Branch, String>, cx: &mut gpui_kit::TestAppContext| {
            let answer = match result {
                Ok(Branch::NoRepository) => Ok(json!({"kind": "folder", "branch": null, "reason": "no-repository"})),
                Ok(Branch::Label(_)) => Ok(json!({"kind": "folder", "branch": null, "reason": "no-commit"})),
                Ok(Branch::Name(name)) => Ok(json!({"kind": "folder", "branch": name, "reason": null})),
                Err(e) => Err(e),
            };
            mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(move |_, _| Box::pin(std::future::ready(answer.clone())))));
            view.update(cx, |view, cx| view.refresh(cx));
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        // (a)
        show(read(plain.path()), cx);
        view.read_with(cx, |view, _| assert_eq!(view.card.as_ref().unwrap().branch, Load::Ready { value: Branch::NoRepository }));
        for language in [Language::English, Language::French] {
            assert_eq!(branch_text(window, "agents-sp-branch", language, cx), None, "aucune ligne Git sans dépôt");
            assert_eq!(branch_text(window, "agents-sp-branch-error", language, cx), None, "aucune erreur brute");
        }
        // (b) et (c) : l'affichage de `main`.
        for error in [broken, corrupt] {
            show(Err(error.clone()), cx);
            view.read_with(cx, |view, _| assert_eq!(view.card.as_ref().unwrap().branch, Load::Error { error: error.clone(), value: None }));
            for (language, text) in [(Language::English, "Unable to read branch"), (Language::French, "Branche illisible")] {
                assert_eq!(branch_text(window, "agents-sp-branch", language, cx).as_deref(), Some(text));
                assert_eq!(branch_text(window, "agents-sp-branch-error", language, cx).as_deref(), Some(error.as_str()));
            }
        }
        assert!(cx.update(|cx| !cx.has_global::<CoreHandle>()));
    }

    /// SP-A02 · La vraie fiche dans un volet : le fil et sa fiche mesurés sur toute la fenêtre
    /// (`place`, comme `SessionPanes`). Doubles : harness simulé, forge simulée qui refuse tout
    /// (aucun réseau, aucun programme), plateforme GPUI de test.
    mod sp_a02 {
        use super::*;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Focusable as _, WindowBounds, WindowOptions, size};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};
        use inser_core::backend::{BackendError, ExecOutput, ExecRequest};
        use inser_core::i18n::{Language, with_language};
        use inser_core::session_panel::pr_link::ForgeRunner;

        /// GitHub injoignable : chaque commande échoue aussitôt.
        struct Offline;

        #[gpui_kit::test]
        fn dev_ins_226_le_bilan_de_la_fiche_ouvre_la_session(cx: &mut gpui_kit::TestAppContext) {
            use inser_agents::review::files::compare::{DiffCompare, DiffScope};
            let bench = Bench::new(cx);
            let compare = cx.update(|cx| {
                AgentsStore::global(cx).update(cx, |s, cx| {
                    let data = serde_json::from_value(json!({"repo":"C:/Projets/inser","state":"ready","base":"abc"})).unwrap();
                    s.changes.insert("tache".into(), ChangesSlot::Ready { data });
                    cx.notify();
                });
                DiffCompare::global(cx)
            });
            compare.update(cx, |d, _| {
                d.tasks.entry("tache".into()).or_default().scope = DiffScope::Turn(1);
                d.tasks.entry("autre".into()).or_default().scope = DiffScope::Local;
            });
            bench.render(cx, Language::English);
            cx.update_window(bench.window, |_, w, cx| w.click("agents-sp-changes", cx)).unwrap();
            cx.run_until_parked();
            compare.read_with(cx, |d, _| {
                assert_eq!(d.diff_of("tache").scope, DiffScope::Session);
                assert_eq!(d.diff_of("autre").scope, DiffScope::Local);
            });
        }

        #[gpui_kit::test]
        fn dev_ins_187_copier_le_dossier_effectif_sans_ouvrir_l_ide(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            let path = "C:/Projet isolé/variante";
            bench.view.update(cx, |v, cx| {
                v.card.as_mut().unwrap().folder = Load::Ready { value: path.into() };
                cx.notify();
            });
            cx.update(|cx| {
                cx.on_action(|_: &inser_ui::actions::OpenFolderAlone, _| panic!("la copie n’ouvre pas l’IDE"));
            });
            bench.render(cx, Language::French);
            cx.update_window(bench.window, |_, w, cx| {
                let button = w.try_find("agents-sp-copy-folder").expect("copie accessible sur la fiche par défaut");
                assert_eq!(button.label(), Some("Copier le chemin complet"));
                assert!(button.visible() && w.find("agents-sp-editor").visible());
                w.click("agents-sp-copy-folder", cx);
                assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some(path));
                let notices = inser_agents::toasts::ToastsStore::global(cx);
                assert!(notices.read(cx).items().last().is_some_and(|item| item.text == tr("Path copied", "Chemin copié")));
            }).unwrap();
        }

        #[gpui_kit::test]
        fn dev_ins_187_menu_branche_du_projet_au_clavier(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            cx.update_window(bench.window, |_, w, _| w.activate_window()).unwrap();
            bench.render(cx, Language::English);
            let client = cx.update(|cx| current_harness_client(cx).unwrap());
            let reads = || client.mock().unwrap().calls_to("harness_folder_kind").len();
            let before = reads();
            cx.update_window(bench.window, |_, w, cx| {
                assert!(w.is_window_active());
                assert_eq!(w.find("agents-sp-branch").label(), Some("main"));
                w.right_click("agents-sp-branch", cx);
                w.render_frame(cx);
                let item = w.try_find("agents-sp-copy-menu-item").expect("menu de branche");
                assert_eq!(item.label(), Some("Copy project branch name"));
                w.press("enter", cx);
            }).unwrap();
            cx.run_until_parked();
            assert_eq!(reads(), before + 1, "relire uniquement la branche affichée");
            cx.update(|cx| assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("main")));
        }

        #[gpui_kit::test]
        fn dev_ins_187_clic_menu_branche_au_dessus_des_changements(cx: &mut gpui_kit::TestAppContext) {
            click_branch_menu(cx, false);
        }

        #[gpui_kit::test]
        fn dev_ins_187_clic_menu_branche_bash(cx: &mut gpui_kit::TestAppContext) {
            click_branch_menu(cx, true);
        }

        fn click_branch_menu(cx: &mut gpui_kit::TestAppContext, bash: bool) {
            use futures::FutureExt as _;
            use inser_agents::harness::core::{HarnessKind, Launched};
            use inser_agents::toasts::ToastsStore;
            let bench = Bench::new(cx);
            let store = cx.update(AgentsStore::global);
            let client = cx.update(|cx| current_harness_client(cx).unwrap());
            let mock = client.mock().unwrap();
            cx.update_window(bench.window, |_, w, _| w.activate_window()).unwrap();
            bench.resize(cx, 720., Language::French);
            let path = "/projet.worktrees/verger";
            store.update(cx, |s, cx| {
                if bash {
                    s.bash = true;
                    s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
                }
                s.tasks.get_mut("tache").unwrap().repo = path.into();
                let data = serde_json::from_value(json!({"repo":path,"state":"ready","base":"abc"})).unwrap();
                s.changes.insert("tache".into(), ChangesSlot::Ready { data });
                cx.notify();
            });
            let branch = json!({"kind":"folder", "branch":"wt/verger", "reason":null});
            let first = branch.clone();
            mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(move |_, _| {
                Box::pin(std::future::ready(Ok(first.clone())))
            })));
            cx.update(|cx| SessionPanel::global(cx).update(cx, |p, cx| p.toggle_for("tache", cx)));
            bench.render(cx, Language::French);
            bench.view.update(cx, |v, cx| v.read_local(cx).detach());
            bench.render(cx, Language::French);
            // Garder la relecture en attente pendant le relâchement du bouton et la fermeture du menu.
            let (send, receive) = futures::channel::oneshot::channel::<()>();
            let receive = receive.shared();
            mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(move |_, _| {
                let (receive, branch) = (receive.clone(), branch.clone());
                Box::pin(async move {
                    receive.await.unwrap();
                    Ok(branch)
                })
            })));
            let reads = mock.calls_to("harness_folder_kind").len();
            cx.update_window(bench.window, |_, w, cx| with_language(Language::French, || {
                assert!(w.is_window_active() && !SessionPanel::inline("tache", cx));
                assert_eq!(w.find("agents-sp-branch").label(), Some("wt/verger"));
                w.right_click("agents-sp-branch", cx);
                w.render_frame(cx);
                let item = w.find("agents-sp-copy-menu-item");
                assert_eq!(item.label(), Some("Copier le nom de la branche de la copie"));
                assert!(w.find("agents-sp-changes").bounds().contains(&item.bounds().center()), "le menu recouvre la ligne de diff");
                w.click("agents-sp-copy-menu-item", cx);
            })).unwrap();
            bench.render(cx, Language::French);
            assert!(store.read_with(cx, |s, _| s.changes_focus.is_none()), "le clic a aussi ouvert les changements");
            assert!(bench.shown(cx, SESSION_PANEL_ID), "la fiche flottante doit rester ouverte");
            assert!(!bench.shown(cx, "agents-sp-copy-menu-item"));
            assert_eq!(mock.calls_to("harness_folder_kind").len(), reads + 1);
            send.send(()).unwrap();
            bench.render(cx, Language::French);
            cx.update(|cx| {
                let notices = ToastsStore::global(cx);
                assert!(notices.read(cx).items().last().is_some_and(|t| t.text == tr("Branch name copied", "Nom de branche copié")));
            });
        }

        #[gpui_kit::test]
        fn dev_ins_187_copie_de_la_session_attend_le_dossier_confirme(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            let path = "/p.worktrees/kernel-tache/interface";
            let store = cx.update(AgentsStore::global);
            store.update(cx, |s, cx| {
                s.tasks.get_mut("tache").unwrap().repo = path.into();
                let data = serde_json::from_value(json!({"repo":path,"state":"ready","base":"abc"})).unwrap();
                s.changes.insert("tache".into(), ChangesSlot::Ready { data });
                cx.notify();
            });
            bench.render(cx, Language::French);
            for (folder, confirmed) in [
                (Load::Error { error: "incertain".into(), value: None }, false),
                (Load::Ready { value: "/données/worktrees/tache".into() }, false),
                (Load::Ready { value: path.into() }, true),
            ] {
                bench.view.update(cx, |v, cx| {
                    v.card.as_mut().unwrap().folder = folder;
                    cx.notify();
                });
                bench.render(cx, Language::French);
                for id in ["agents-sp-editor", "agents-sp-files", "agents-sp-copy-folder"] {
                    assert_eq!(bench.shown(cx, id), confirmed, "{id}");
                }
            }
        }

        #[gpui_kit::test]
        fn dev_ins_187_changement_de_branche_depuis_le_releve(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            let client = cx.update(|cx| current_harness_client(cx).unwrap());
            client.mock().unwrap().set_override("harness_folder_kind", Some(std::sync::Arc::new(|_, _| {
                Box::pin(std::future::ready(Ok(json!({"kind":"folder", "branch":"équipe/été", "reason":null}))))
            })));
            cx.update_window(bench.window, |_, w, _| w.activate_window()).unwrap();
            bench.render(cx, Language::French);
            cx.update_window(bench.window, |_, w, cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("avant".into()));
                assert_eq!(w.find("agents-sp-branch").label(), Some("main"));
                assert_eq!(w.find("agents-sp-copy-branch").label(), Some("Copier le nom de la branche du projet"));
                w.click("agents-sp-copy-branch", cx);
            }).unwrap();
            cx.run_until_parked();
            bench.render(cx, Language::French);
            cx.update_window(bench.window, |_, w, cx| {
                assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("avant"));
                assert_eq!(w.find("agents-sp-branch").label(), Some("équipe/été"));
                w.click("agents-sp-copy-branch", cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update(|cx| assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("équipe/été")));
        }

        #[gpui_kit::test]
        fn dev_ins_187_menu_dossier_refuse_si_ouverture_perimee(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            bench.view.update(cx, |v, cx| {
                v.card.as_mut().unwrap().folder = Load::Ready { value: "/variante".into() };
                cx.notify();
            });
            bench.render(cx, Language::English);
            cx.update_window(bench.window, |_, w, cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("avant".into()));
                for _ in 0..2 {
                    w.right_click("agents-sp-editor", cx);
                    w.render_frame(cx);
                    assert_eq!(w.find("agents-sp-copy-menu-item").label(), Some("Copy full path"));
                    w.press("escape", cx);
                    w.render_frame(cx);
                    assert!(w.try_find("agents-sp-copy-menu-item").is_none());
                }
                w.right_click("agents-sp-editor", cx);
                w.render_frame(cx);
                assert_eq!(w.find("agents-sp-copy-menu-item").label(), Some("Copy full path"));
                AgentsStore::global(cx).update(cx, |store, _| store.epoch += 1);
                // L’ancien menu détenait encore le focus au moment de la reconnexion.
                w.press("enter", cx);
                w.render_frame(cx);
                assert!(w.try_find("agents-sp-copy-menu-item").is_none());
                assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("avant"));
            }).unwrap();
        }

        #[gpui_kit::test]
        fn dev_ins_187_aucune_copie_sur_erreur_ou_etiquette_git(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            cx.update(|cx| show_section(Section::Session, cx));
            for branch in [Branch::from_git(None, Some("abcdef0123")), Branch::from_git(Some("main"), None), Branch::NoRepository] {
                bench.view.update(cx, |v, cx| {
                    let card = v.card.as_mut().unwrap();
                    card.folder = Load::Error { error: "indisponible".into(), value: Some("/ancien".into()) };
                    card.branch = Load::Ready { value: branch };
                    cx.notify();
                });
                bench.render(cx, Language::French);
                assert!(bench.shown(cx, "agents-sp-folder"));
                for id in ["agents-sp-copy-folder", "agents-sp-copy-path", "agents-sp-copy-branch"] {
                    assert!(!bench.shown(cx, id), "{id}");
                }
            }
        }

        #[gpui_kit::test]
        fn dev_ins_187_bash_uniquement_le_dossier_confirme(cx: &mut gpui_kit::TestAppContext) {
            use inser_agents::harness::{Changes, core::{HarnessKind, Launched}};
            let bench = Bench::new(cx);
            let path = "/projet.worktrees/bash-variante";
            let data: Changes = serde_json::from_value(json!({"repo":path,"state":"ready","base":"abc"})).unwrap();
            let store = cx.update(|cx| {
                show_section(Section::Session, cx);
                AgentsStore::global(cx)
            });
            store.update(cx, |s, cx| {
                s.bash = true;
                s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
                s.changes.insert("tache".into(), ChangesSlot::Ready { data: data.clone() });
                cx.notify();
            });
            bench.render(cx, Language::English);
            cx.update_window(bench.window, |_, w, cx| {
                w.right_click("agents-sp-editor", cx);
                w.render_frame(cx);
                w.click("agents-sp-copy-menu-item", cx);
                assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some(path));
                assert_eq!(w.find("agents-sp-folder").label(), Some(path));
                assert!(w.find("agents-sp-copy-path").visible());
            }).unwrap();
            for slot in [
                ChangesSlot::Loading { data: Some(data.clone()) },
                ChangesSlot::Error { error: "indisponible".into(), data: Some(data.clone()) },
                ChangesSlot::Ready { data: Changes { state: inser_agents::harness::ChangesState::FolderMissing, ..data } },
            ] {
                store.update(cx, |s, cx| {
                    s.changes.insert("tache".into(), slot);
                    cx.notify();
                });
                bench.render(cx, Language::English);
                assert!(!bench.shown(cx, "agents-sp-copy-folder"));
                assert!(!bench.shown(cx, "agents-sp-copy-path"));
            }
        }

        #[gpui_kit::test]
        fn une_copie_liberee_ne_propose_plus_d_ouvrir_le_dossier(cx: &mut gpui_kit::TestAppContext) {
            use inser_agents::harness::TaskState;
            let bench = Bench::new(cx);
            let path = "C:/Projets/inser.worktrees/kernel-tache";
            let set = |cx: &mut gpui_kit::TestAppContext, state, changes| {
                cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| {
                    let task = s.tasks.get_mut("tache").unwrap();
                    task.repo = path.into();
                    task.state = state;
                    s.changes.insert("tache".into(), changes);
                    cx.notify();
                }));
                bench.render(cx, Language::French);
            };
            set(cx, TaskState::Closed, ChangesSlot::Loading { data: None });
            bench.view.read_with(cx, |v, cx| assert!(v.folder("tache", cx).is_none()));
            let released = || ChangesSlot::Released { origin: path.into(), path: path.into(), remade: true, managed: None };
            set(cx, TaskState::Closed, released());
            bench.view.read_with(cx, |v, cx| {
                assert!(v.project("tache", cx).is_none());
                assert!(v.folder("tache", cx).is_none());
            });
            cx.update_window(bench.window, |_, w, _| {
                let status = w.find("agents-sp-released");
                assert_eq!(status.label(), Some("Copie libérée. Elle sera recréée si tu rouvres la session."));
                assert!(w.try_find("agents-sp-files").is_none());
                assert!(w.try_find("agents-sp-editor").is_none());
                assert!(w.try_find("agents-sp-script-add").is_none());
                assert!(w.try_find("agents-sp-branch").is_none());
                assert!(w.try_find("agents-sp-copy-folder").is_none());
                assert!(w.try_find("agents-sp-copy-branch").is_none());
            }).unwrap();
            set(cx, TaskState::Running, released());
            bench.view.read_with(cx, |v, cx| assert_eq!(v.project("tache", cx).as_deref(), Some(path)));
            assert!(!bench.shown(cx, "agents-sp-released"));
            assert!(bench.shown(cx, "agents-sp-files"));
        }

        impl SessionPanelView {
            pub(crate) fn offline_forge(cx: &mut App) {
                cx.set_global(pr_link::TestForge(std::sync::Arc::new(Offline)));
            }
        }

        impl ForgeRunner for Offline {
            fn exec<'a, 'b, 'c>(
                &'a self,
                _: &'b ExecRequest,
            ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ExecOutput, BackendError>> + Send + 'c>>
            where
                'a: 'c,
                'b: 'c,
                Self: 'c,
            {
                Box::pin(async { Ok(ExecOutput { stdout: vec![], stderr: b"offline".to_vec(), code: Some(1), timed_out: false, cancelled: false }) })
            }
        }

        #[gpui_kit::test]
        fn flo_a01_lecture_et_actions_au_clavier(cx: &mut gpui_kit::TestAppContext) {
            use crate::view::panel_tests::Fixture;
            let app = Fixture::titled(cx, 720., 480.);
            cx.update(|cx| {
                show_section(Section::Library, cx);
                show_section(Section::Actions, cx);
                let sections = SessionPanel::global(cx).read(cx).sections.clone();
                // En tête, comme un utilisateur qui l’a remontée : Tab la rencontre en premier.
                for _ in 0..5 {
                    sections.update(cx, |s, cx| s.edit(inser_agents::review::panel::SectionEdit::Up(Section::Library), cx));
                }
            });
            cx.update(|cx| cx.set_global(pr_link::TestForge(std::sync::Arc::new(Offline))));
            cx.update_window(app.window, |_, w, cx| {
                w.click("composer-field", cx);
            }).unwrap();
            app.settle(cx);
            let before = cx.update_window(app.window, |_, w, cx| {
                let before = w.focused(cx).unwrap();
                w.press(&inser_ui::keys::keystrokes_for("ctrl-shift-b", cfg!(target_os = "macos")), cx);
                before
            }).unwrap();
            app.settle(cx);
            cx.update_window(app.window, |_, w, cx| {
                let top = w.find("agents-sp-pr-link").bounds().top();
                w.press("pagedown", cx);
                w.render_frame(cx);
                assert!(w.find("agents-sp-pr-link").bounds().top() < top, "Page suivante défile dans la fiche");
                for id in ["agents-sp-library-browse", "agents-sp-pr-link"] {
                    for _ in 0..24 {
                        if w.find(id).focused() == Some(true) { break; }
                        w.focus_next(cx);
                        w.render_frame(cx);
                    }
                    assert_eq!(w.find(id).focused(), Some(true), "Tab atteint {id}");
                    w.render_frame(cx);
                    assert!(w.find(id).visible(), "{id} doit être visible au clavier");
                }
                w.press("enter", cx);
            }).unwrap();
            app.settle(cx);
            cx.update_window(app.window, |_, w, cx| {
                assert!(w.find("agents-sp-pr-link-submit").visible());
                w.input("acme/app#12", cx);
            }).unwrap();
            app.settle(cx);
            cx.update_window(app.window, |_, w, cx| {
                w.press("escape", cx);
            }).unwrap();
            app.settle(cx);
            cx.update_window(app.window, |_, w, cx| {
                assert!(w.try_find(SESSION_PANEL_ID).is_none());
                assert!(before.is_focused(w), "Échap rend le clavier à sa cible de départ");
                w.input("Keep this draft", cx);
            }).unwrap();
            app.settle(cx);
            app.check_draft(cx, crate::view::panel_tests::FIRST);
        }

        #[gpui_kit::test]
        fn flo_a01_actions_dans_la_petite_fenetre(cx: &mut gpui_kit::TestAppContext) {
            use crate::view::panel_tests::{Fixture, SECOND};
            use gpui_kit::{ScrollDelta, point};
            let app = Fixture::titled(cx, 720., 480.);
            cx.update(|cx| {
                show_section(Section::Library, cx);
                show_section(Section::Actions, cx);
                let sections = SessionPanel::global(cx).read(cx).sections.clone();
                // En tête, comme un utilisateur qui l’a remontée : Tab la rencontre en premier.
                for _ in 0..5 {
                    sections.update(cx, |s, cx| s.edit(inser_agents::review::panel::SectionEdit::Up(Section::Library), cx));
                }
            });
            cx.update(|cx| cx.set_global(pr_link::TestForge(std::sync::Arc::new(Offline))));
            cx.update_window(app.window, |_, w, cx| crate::session_windows::move_to_new_window(SECOND, w, cx)).unwrap();
            cx.run_until_parked();
            let other = cx.windows().into_iter().find(|&w| w != app.window).unwrap();
            cx.simulate_window_resize(other, size(px(720.), px(480.)));
            for template in inser_ui::tokens::Template::ALL {
                cx.update(|cx| inser_ui::appearance::set(cx, |a| {
                    a.font_size = 17;
                    a.template = template;
                }));
                app.settle(cx);
                for (language, review) in [(Language::French, false), (Language::English, false), (Language::French, true), (Language::English, true)] {
                    let detached = cx.update_window(other, |_, w, cx| {
                        w.render_frame(cx);
                        w.try_find("agents-context").is_some()
                    }).unwrap();
                    app.store.update(cx, |s, cx| s.set_context_open(review, cx));
                    app.settle(cx);
                    cx.update_window(other, |_, w, cx| {
                        w.render_frame(cx);
                        assert_eq!(w.try_find("agents-context").is_some(), detached, "la principale ne pilote pas la détachée");
                        // Des états opposés rendent visible toute synchronisation accidentelle.
                        if detached == review {
                            w.click(if detached { "agents-window-context-open" } else { "agents-window-context" }, cx);
                        }
                    }).unwrap();
                    app.settle(cx);
                    for (window, button, review) in [(app.window, "agents-tb-session-panel", review), (other, "agents-window-panel", !review)] {
                        let draw = |cx: &mut gpui_kit::TestAppContext| {
                            cx.run_until_parked();
                            cx.update_window(window, |_, w, cx| with_language(language, || w.render_frame(cx))).unwrap();
                        };
                        draw(cx);
                        cx.update_window(window, |_, w, cx| {
                            assert!(w.try_find(SESSION_PANEL_ID).is_none());
                            assert!(w.find(button).visible());
                            w.click(button, cx);
                        }).unwrap();
                        draw(cx);
                        draw(cx);
                        let sibling = if window == other { app.window } else { other };
                        cx.update_window(sibling, |_, w, cx| {
                            w.render_frame(cx);
                            assert!(w.try_find(SESSION_PANEL_ID).is_none());
                            assert_eq!(w.try_find("agents-context").is_some(), !review);
                        }).unwrap();
                        for id in ["agents-sp-library-browse", "agents-sp-server-manual-add", "agents-sp-pr-link"] {
                            let mut reached = false;
                            for _ in 0..12 {
                                draw(cx);
                                reached = cx.update_window(window, |_, w, cx| {
                                    let panel = w.find(SESSION_PANEL_ID);
                                    assert_eq!(panel.role(), Some(gpui_kit::Role::Dialog));
                                    assert_eq!(panel.label(), Some(if language == Language::French { "Panneau de la session" } else { "Session panel" }));
                                    let card = panel.bounds();
                                    let thread = w.find("thread-timeline").bounds();
                                    let context = w.try_find("agents-context").map(|c| c.bounds());
                                    assert_eq!(context.is_some(), review, "{button} {language:?} {template:?}");
                                    if let Some(context) = context {
                                        assert!(context.size.width > px(0.) && context.right() <= w.viewport_size().width);
                                        assert!(context.top() >= px(0.) && context.bottom() <= w.viewport_size().height);
                                        assert!(thread.right() <= context.left() && card.right() <= context.left());
                                    }
                                    assert!(card.left() >= thread.left() && card.right() <= thread.right());
                                    assert!(card.top() >= thread.top() && card.bottom() <= w.viewport_size().height);
                                    let target = w.try_find(id).unwrap_or_else(|| panic!("{id} absent : {template:?} {language:?} {button}"));
                                    assert_eq!(target.role(), Some(gpui_kit::Role::Button));
                                    let b = target.bounds();
                                    assert!(b.left() >= card.left() && b.right() <= card.right(), "{id} {b:?} {card:?}");
                                    if target.visible() && b.top() >= card.top() + px(36.) && b.bottom() <= card.bottom() - px(8.) {
                                        return true;
                                    }
                                    w.scroll(SESSION_PANEL_ID, ScrollDelta::Pixels(point(px(0.), px(if b.top() < card.top() + px(36.) { 120. } else { -120. }))), cx);
                                    false
                                }).unwrap();
                                if reached { break; }
                            }
                            assert!(reached, "{id} inaccessible : {template:?} {language:?} {button}");
                            if id == "agents-sp-server-manual-add" {
                                cx.update_window(window, |_, w, cx| w.click(id, cx)).unwrap();
                                draw(cx);
                                draw(cx);
                                cx.update_window(window, |_, w, cx| {
                                    assert!(w.find("agents-sp-server-manual-submit").visible());
                                    w.click("agents-sp-server-manual-cancel", cx);
                                }).unwrap();
                                draw(cx);
                            }
                        }
                        cx.update_window(window, |_, w, cx| {
                            w.click("agents-sp-pr-link", cx);
                        }).unwrap();
                        draw(cx);
                        draw(cx);
                        cx.update_window(window, |_, w, cx| {
                            assert!(w.find("agents-sp-pr-link-submit").visible());
                            w.click("agents-sp-pr-link-cancel", cx);
                        }).unwrap();
                        draw(cx);
                        cx.update_window(window, |_, w, cx| w.click(button, cx)).unwrap();
                        draw(cx);
                    }
                }
            }
            assert!(app.mock.calls_to("harness_send").is_empty());
        }

        /// Un volet : le fil, sa fiche, et, fenêtre large seulement, un élément d'une autre vue
        /// qui peut tenir le clavier.
        struct Pane {
            panel: Entity<SessionPanelView>,
            thread: Entity<ThreadView>,
            foreign: FocusHandle,
        }

        impl Render for Pane {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let size = window.viewport_size();
                let canvas = Canvas { width: size.width.into(), height: size.height.into(), narrowest: size.width.into() };
                let thread = self.thread.clone();
                let inset = self.panel.update(cx, |p, cx| p.place("tache", canvas, &thread, cx));
                thread.update(cx, |t, cx| t.set_lane_inset(inset, cx));
                let wide = f32::from(size.width) >= 1200.;
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .child(thread)
                    .child(self.panel.clone())
                    .when(wide, |d| d.child(div().id("sp-a02-foreign").track_focus(&self.foreign).absolute().size(px(8.))))
            }
        }

        pub(super) struct Bench {
            pub(super) window: AnyWindowHandle,
            pub(super) view: Entity<SessionPanelView>,
            pub(super) thread: Entity<ThreadView>,
            foreign: FocusHandle,
        }

        impl Bench {
            fn new(cx: &mut gpui_kit::TestAppContext) -> Self {
                Self::build(cx, false)
            }

            /// Le même banc, la vraie palette du workbench en plus.
            fn with_palette(cx: &mut gpui_kit::TestAppContext) -> Self {
                Self::build(cx, true)
            }

            fn build(cx: &mut gpui_kit::TestAppContext, palette: bool) -> Self {
                let mock = MockHarness::new(MockOptions::instant());
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1300.), px(800.)) })),
                    ..Default::default()
                };
                type Mounted = (Entity<SessionPanelView>, Entity<ThreadView>, FocusHandle);
                let slot: std::rc::Rc<std::cell::RefCell<Option<Mounted>>> = Default::default();
                let (window, _) = cx.update(|cx| {
                    gpui_kit::init(cx);
                    inser_ui::appearance::init(None, None, cx);
                    set_storage(cx, Storage::memory());
                    set_local_store(cx, LocalStore::memory());
                    set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
                    cx.set_global(pr_link::TestForge(std::sync::Arc::new(Offline)));
                    inser_agents_ui::init(cx);
                    if palette {
                        inser_workbench::init(cx);
                    }
                    let store = cx.new(|_| {
                        let mut s = AgentsStore::empty();
                        s.link = HarnessLink::Ready;
                        s.view = View::Sessions;
                        s.panes = vec!["tache".into()];
                        s.tasks.insert(
                            "tache".into(),
                            serde_json::from_value(json!({"taskId":"tache","repo":"C:/Projets/inser","engine":"codex","state":"idle"})).unwrap(),
                        );
                        s
                    });
                    AgentsStore::set_global(cx, store);
                    let slot = slot.clone();
                    gpui_kit::open_window(options, cx, move |w, cx| {
                        let panel = cx.new(|cx| SessionPanelView::new(w, cx));
                        let thread = cx.new(|cx| ThreadView::new("tache", w, cx));
                        let foreign = cx.focus_handle();
                        *slot.borrow_mut() = Some((panel.clone(), thread.clone(), foreign.clone()));
                        cx.new(|_| Pane { panel, thread, foreign })
                    })
                    .unwrap()
                });
                let (view, thread, foreign) = slot.borrow_mut().take().unwrap();
                let bench = Self { window, view, thread, foreign };
                bench.render(cx, Language::English);
                bench
            }

            pub(super) fn render(&self, cx: &mut gpui_kit::TestAppContext, language: Language) {
                for _ in 0..2 {
                    cx.update_window(self.window, |_, w, cx| with_language(language, || w.render_frame(cx))).unwrap();
                    cx.run_until_parked();
                }
            }

            pub(super) fn resize(&self, cx: &mut gpui_kit::TestAppContext, width: f32, language: Language) {
                cx.simulate_window_resize(self.window, size(px(width), px(800.)));
                self.render(cx, language);
            }

            fn shown(&self, cx: &mut gpui_kit::TestAppContext, id: &str) -> bool {
                cx.update_window(self.window, |_, w, _| w.try_find(SharedString::from(id.to_owned())).is_some()).unwrap()
            }

            fn composer_focused(&self, cx: &mut gpui_kit::TestAppContext) -> bool {
                let thread = self.thread.clone();
                cx.update_window(self.window, |_, w, cx| thread.read(cx).focus_handle(cx).contains_focused(w, cx)).unwrap()
            }
        }

        #[gpui_kit::test]
        fn project_script_is_available_in_the_header_in_both_languages(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            for (language, label) in [(Language::English, "Add project script"), (Language::French, "Ajouter un script au projet")] {
                bench.render(cx, language);
                cx.update_window(bench.window, |_, w, _| {
                    let button = w.find("agents-sp-script-add");
                    assert_eq!(button.label(), Some(label));
                    assert!(button.visible());
                    assert!(w.try_find("agents-sp-script-save").is_none());
                }).unwrap();
            }
        }

        #[gpui_kit::test]
        fn project_script_never_writes_from_a_simulated_session(cx: &mut gpui_kit::TestAppContext) {
            let bench = Bench::new(cx);
            cx.update_window(bench.window, |_, w, cx| w.click("agents-sp-script-add", cx)).unwrap();
            bench.render(cx, Language::English);
            assert!(bench.shown(cx, "agents-sp-script-cancel"));
            assert!(!bench.shown(cx, "agents-sp-script-save"));
            cx.update_window(bench.window, |_, w, cx| w.click("agents-sp-script-cancel", cx)).unwrap();
            bench.render(cx, Language::English);
            assert!(!bench.shown(cx, "agents-sp-script-cancel"));
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        impl Bench {
            fn script_notice(&self, cx: &mut gpui_kit::TestAppContext, language: Language) -> String {
                self.render(cx, language);
                cx.update_window(self.window, |_, w, _| w.find("agents-sp-script-notice").label().unwrap().to_string()).unwrap()
            }
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[gpui_kit::test]
        fn project_script_removal_requires_confirmation_and_rechecks_the_host(cx: &mut gpui_kit::TestAppContext) {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path().join(".inser");
            let path = dir.join("actions.json");
            std::fs::create_dir(&dir).unwrap();
            let original = r#"{"version":1,"actions":[{"id":"preuve-un","program":"touch","args":["temoin-inactif.txt"],"kind":"run","trigger":"manual"},{"id":"auto","program":"bun","kind":"run","trigger":"create"}]}"#;
            std::fs::write(&path, original).unwrap();
            let bench = Bench::new(cx);
            let click = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
                cx.update_window(bench.window, |_, w, cx| w.click(id, cx)).unwrap();
            };
            click(cx, "agents-sp-script-add");
            bench.view.update(cx, |v, cx| v.project_script_loaded_for_test(root.path(), cx));
            bench.render(cx, Language::French);
            assert!(bench.shown(cx, "agents-sp-script-remove-preuve-un"));
            assert!(!bench.shown(cx, "agents-sp-script-remove-auto"));
            assert!(!bench.shown(cx, "agents-sp-script-confirm-remove"));
            let (field, program, args) = cx.update_window(bench.window, |_, w, cx| {
                with_language(Language::French, || bench.view.update(cx, |v, cx| {
                    v.project_script_rejected_for_test(("Id invalide", "touch", "autre fichier.txt"), w, cx)
                }))
            }).unwrap();
            let rejected = bench.script_notice(cx, Language::French);
            click(cx, "agents-sp-script-remove-preuve-un");
            bench.render(cx, Language::French);
            assert!(!bench.shown(cx, "agents-sp-script-save"));
            cx.update_window(bench.window, |_, w, _| {
                assert_eq!(w.find("agents-sp-script-confirm-remove").label(), Some("Confirmer le retrait"));
                assert!(w.find("agents-sp-script-notice").label().unwrap().contains("la saisie non enregistrée"));
                assert_eq!(w.find("agents-sp-script-path").label(), path.to_str());
            }).unwrap();
            click(cx, "agents-sp-script-cancel-remove");
            assert_eq!(bench.script_notice(cx, Language::French), rejected);
            assert_eq!(field.read_with(cx, |input, _| input.value().to_string()), "Id invalide");
            assert_eq!(program.read_with(cx, |input, _| input.value().to_string()), "touch");
            assert_eq!(args.read_with(cx, |input, _| input.value().to_string()), "autre fichier.txt");
            bench.render(cx, Language::English);
            assert!(bench.shown(cx, "agents-sp-script-save"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
            click(cx, "agents-sp-script-remove-preuve-un");
            bench.render(cx, Language::English);
            cx.update_window(bench.window, |_, w, _| {
                assert_eq!(w.find("agents-sp-script-confirm-remove").label(), Some("Confirm removal"));
            }).unwrap();
            bench.view.update(cx, |v, cx| v.escape_card(cx));
            assert_eq!(bench.script_notice(cx, Language::French), rejected);
            assert!(!bench.shown(cx, "agents-sp-script-confirm-remove"));
            click(cx, "agents-sp-script-remove-preuve-un");
            bench.render(cx, Language::English);
            click(cx, "agents-sp-script-confirm-remove");
            bench.render(cx, Language::English);
            assert!(!bench.shown(cx, "agents-sp-script-confirm-remove"));
            assert!(!bench.shown(cx, "agents-sp-script-save"));
            assert!(bench.shown(cx, "agents-sp-script-notice"));
            assert_eq!(std::fs::read_to_string(path).unwrap(), original);
            assert!(!root.path().join("temoin-inactif.txt").exists());
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[gpui_kit::test]
        fn project_script_clears_the_invalid_path_only_after_editing(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::component::input::InputEvent;
            let root = tempfile::tempdir().unwrap();
            let bench = Bench::new(cx);
            cx.update_window(bench.window, |_, w, cx| w.click("agents-sp-script-add", cx)).unwrap();
            bench.view.update(cx, |v, cx| v.project_script_loaded_for_test(root.path(), cx));
            let (_, program, _) = cx.update_window(bench.window, |_, w, cx| {
                with_language(Language::French, || bench.view.update(cx, |v, cx| {
                    v.project_script_rejected_for_test(("marker", "/usr/bin/touch", ""), w, cx)
                }))
            }).unwrap();
            assert!(bench.script_notice(cx, Language::French).contains("« /usr/bin/touch » doit être relatif à la copie"));
            cx.update_window(bench.window, |_, w, cx| program.update(cx, |input, cx| {
                input.focus(w, cx);
                cx.emit(InputEvent::Change);
            })).unwrap();
            assert!(bench.script_notice(cx, Language::French).contains("/usr/bin/touch"));
            cx.update_window(bench.window, |_, w, cx| program.update(cx, |input, cx| {
                input.set_value("touch", w, cx);
                cx.emit(InputEvent::Change);
            })).unwrap();
            assert_eq!(bench.script_notice(cx, Language::French), "Action manuelle. Rien ne sera lancé.");
            assert_eq!(bench.script_notice(cx, Language::English), "Manual action. Nothing will run.");
            assert!(!root.path().join(".inser").exists());
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[gpui_kit::test]
        fn project_script_id_and_argument_corrections_clear_only_validation(cx: &mut gpui_kit::TestAppContext) {
            use gpui_kit::component::input::InputEvent;
            let root = tempfile::tempdir().unwrap();
            let bench = Bench::new(cx);
            cx.update_window(bench.window, |_, w, cx| w.click("agents-sp-script-add", cx)).unwrap();
            bench.view.update(cx, |v, cx| v.project_script_loaded_for_test(root.path(), cx));
            let rejected = |cx: &mut gpui_kit::TestAppContext, values: (&str, &str, &str)| {
                cx.update_window(bench.window, |_, w, cx| {
                    with_language(Language::French, || bench.view.update(cx, |v, cx| v.project_script_rejected_for_test(values, w, cx)))
                }).unwrap()
            };
            let neutral = "Action manuelle. Rien ne sera lancé.";
            let (id, _, _) = rejected(cx, ("Bad ID", "bun", ""));
            assert_ne!(bench.script_notice(cx, Language::French), neutral);
            cx.update_window(bench.window, |_, w, cx| id.update(cx, |input, cx| {
                input.set_value("dev", w, cx);
                cx.emit(InputEvent::Change);
            })).unwrap();
            assert_eq!(bench.script_notice(cx, Language::French), neutral);

            let (_, _, args) = rejected(cx, ("dev", "bun", &"run\n".repeat(65)));
            assert_ne!(bench.script_notice(cx, Language::French), neutral);
            cx.update_window(bench.window, |_, w, cx| args.update(cx, |input, cx| {
                input.set_value("run\ndev", w, cx);
                cx.emit(InputEvent::Change);
            })).unwrap();
            assert_eq!(bench.script_notice(cx, Language::French), neutral);

            let dir = root.path().join(".inser");
            std::fs::create_dir(&dir).unwrap();
            let (_, program, _) = rejected(cx, ("dev", "bun", "run\ndev"));
            let conflict = bench.script_notice(cx, Language::French);
            assert!(conflict.contains("Le dossier ou actions.json a changé"), "{conflict}");
            cx.update_window(bench.window, |_, w, cx| program.update(cx, |input, cx| {
                input.set_value("touch", w, cx);
                cx.emit(InputEvent::Change);
            })).unwrap();
            assert_eq!(bench.script_notice(cx, Language::French), conflict);
            assert!(!dir.join("actions.json").exists());
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[gpui_kit::test]
        fn project_script_rechecks_the_host_after_displaying_the_destination(cx: &mut gpui_kit::TestAppContext) {
            let root = tempfile::tempdir().unwrap();
            let bench = Bench::new(cx);
            cx.update_window(bench.window, |_, w, cx| w.click("agents-sp-script-add", cx)).unwrap();
            bench.view.update(cx, |v, cx| v.project_script_loaded_for_test(root.path(), cx));
            bench.render(cx, Language::French);
            cx.update_window(bench.window, |_, w, cx| {
                let path = root.path().join(".inser/actions.json");
                assert_eq!(w.find("agents-sp-script-path").label(), path.to_str());
                let button = w.find("agents-sp-script-save");
                assert_eq!(button.label(), Some("Ajouter le script"));
                assert!(button.visible());
                w.click("agents-sp-script-save", cx);
            }).unwrap();
            bench.render(cx, Language::French);
            assert!(!bench.shown(cx, "agents-sp-script-save"));
            assert!(bench.shown(cx, "agents-sp-script-notice"));
            assert!(!root.path().join(".inser").exists());
        }

        /// SP-A02 · Un seul mécanisme pour ce qui est en cours dans la fiche quand sa colonne
        /// disparaît : la carte reste, sans être rendue. La saisie de la liaison de PR et
        /// l'adresse d'un serveur reviennent avec la colonne, telles quelles ; la lecture de la
        /// publication en cours n'est pas abandonnée (même carte, même génération), en anglais
        /// puis en français.
        #[gpui_kit::test]
        fn sp_a02_what_is_pending_in_the_card_comes_back_with_its_column(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            assert!(b.shown(cx, SESSION_PANEL_ID), "la colonne tient à 1 300 px");
            for (round, language) in [Language::English, Language::French].into_iter().enumerate() {
                let link_text = format!("acme/app#{}", 12 + round);
                let address = format!("http://localhost:{}", 5173 + round);
                b.view.update(cx, |v, cx| {
                    v.set_link_editing(true, cx);
                    v.set_server_editing(true, cx);
                });
                b.render(cx, language);
                let (link, server, serial) = b.view.update(cx, |v, cx| {
                    let card = v.card.as_mut().expect("fiche ouverte");
                    card.publication.reading = true;
                    let link = card.link.editor_input().expect("champ de liaison");
                    let server = card.servers.editor_input().expect("champ d'adresse");
                    let _ = cx;
                    (link, server, v.link_serial)
                });
                cx.update_window(b.window, |_, w, cx| {
                    link.update(cx, |i, cx| i.set_value(link_text.clone(), w, cx));
                    server.update(cx, |i, cx| i.set_value(address.clone(), w, cx));
                })
                .unwrap();
                b.render(cx, language);
                assert!(b.shown(cx, "agents-sp-pr-link-submit") && b.shown(cx, "agents-sp-server-manual-submit"), "champs rendus ({language:?})");
                // Plus de colonne : ni fiche ni champ rendus, mais rien n'est perdu.
                b.resize(cx, 900., language);
                assert!(!b.shown(cx, SESSION_PANEL_ID) && !b.shown(cx, "agents-sp-pr-link-submit"), "{language:?}");
                b.view.read_with(cx, |v, cx| {
                    let card = v.card.as_ref().expect("la carte est gardée sans colonne");
                    assert!(card.link.editing && card.publication.reading, "{language:?}");
                    assert_eq!(card.link.editor_input().map(|i| i.read(cx).value().to_string()).as_deref(), Some(link_text.as_str()));
                    assert_eq!(card.servers.editor_input().map(|i| i.read(cx).value().to_string()).as_deref(), Some(address.as_str()));
                    assert_eq!(v.link_serial, serial, "aucune lecture abandonnée ni relancée");
                });
                // Une consultation temporaire au milieu de la lecture conserve la carte.
                let panel = cx.update(SessionPanel::global);
                for open in [true, false] {
                    panel.update(cx, |p, cx| p.toggle_for("tache", cx));
                    b.render(cx, language);
                    assert_eq!(b.shown(cx, SESSION_PANEL_ID), open);
                    assert_eq!(b.shown(cx, "agents-sp-server-manual-submit"), open);
                    b.view.read_with(cx, |v, _| assert_eq!(v.link_serial, serial));
                }
                // La place revient : la fiche et sa saisie, à l'identique.
                b.resize(cx, 1300., language);
                assert!(b.shown(cx, SESSION_PANEL_ID) && b.shown(cx, "agents-sp-pr-link-submit") && b.shown(cx, "agents-sp-server-manual-submit"), "{language:?}");
                b.view.update(cx, |v, cx| {
                    let card = v.card.as_mut().unwrap();
                    assert_eq!(card.link.editor_input().map(|i| i.read(cx).value().to_string()).as_deref(), Some(link_text.as_str()));
                    assert_eq!(card.servers.editor_input().map(|i| i.read(cx).value().to_string()).as_deref(), Some(address.as_str()));
                    assert!(card.publication.reading);
                    card.publication.reading = false;
                    v.set_link_editing(false, cx);
                    v.set_server_editing(false, cx);
                });
            }
            assert_eq!(cx.update(|cx| inser_agents::persist::storage(cx).get_json("inser.agents.closedSessionPanels")), serde_json::Value::Null);
        }

        #[gpui_kit::test]
        fn flo_a01_la_colonne_fermee_ne_perd_pas_la_saisie_temporaire(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            let panel = cx.update(SessionPanel::global);
            let toggle = |cx: &mut gpui_kit::TestAppContext| {
                panel.update(cx, |p, cx| p.toggle_for("tache", cx));
                b.render(cx, Language::French);
            };
            toggle(cx);
            assert!(!b.shown(cx, SESSION_PANEL_ID));
            b.resize(cx, 720., Language::French);
            toggle(cx);
            b.view.update(cx, |v, cx| v.set_server_editing(true, cx));
            b.render(cx, Language::French);
            let field = b.view.read_with(cx, |v, _| v.card.as_ref().unwrap().servers.editor_input().unwrap());
            cx.update_window(b.window, |_, w, cx| {
                field.update(cx, |i, cx| i.set_value("http://localhost:5173", w, cx));
            }).unwrap();
            b.resize(cx, 1300., Language::French);
            assert!(!b.shown(cx, SESSION_PANEL_ID));
            assert!(!b.view.read_with(cx, |v, _| v.periodic_running()));
            b.resize(cx, 720., Language::French);
            assert!(!b.shown(cx, SESSION_PANEL_ID));
            toggle(cx);
            assert!(b.shown(cx, "agents-sp-server-manual-submit"));
            b.view.read_with(cx, |v, cx| {
                let restored = v.card.as_ref().unwrap().servers.editor_input().unwrap();
                assert_eq!(restored, field);
                assert_eq!(restored.read(cx).value().as_str(), "http://localhost:5173");
            });
        }

        /// SP-A02 · Le clavier tenu ailleurs (une autre vue) n'est jamais repris par le fil, même
        /// quand il se perd dans l'image où la colonne disparaît ; tenu dans la fiche, il revient
        /// au fil.
        #[gpui_kit::test]
        fn sp_a02_only_focus_held_by_the_card_returns_to_the_thread(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            let foreign = b.foreign.clone();
            cx.update_window(b.window, |_, w, cx| w.focus(&foreign, cx)).unwrap();
            b.render(cx, Language::English);
            assert!(cx.update_window(b.window, |_, w, _| foreign.is_focused(w)).unwrap());
            b.resize(cx, 900., Language::English);
            assert!(!b.composer_focused(cx), "un clavier étranger perdu n'est pas donné au fil");
            b.resize(cx, 1300., Language::English);
            let card = b.view.read_with(cx, |v, _| v.focus.clone());
            cx.update_window(b.window, |_, w, cx| w.focus(&card, cx)).unwrap();
            b.render(cx, Language::English);
            assert!(cx.update_window(b.window, |_, w, cx| b.view.read(cx).focus.contains_focused(w, cx)).unwrap(), "clavier dans la fiche");
            b.resize(cx, 900., Language::French);
            assert!(b.composer_focused(cx), "le clavier de la fiche revient au fil");
        }

        /// Le double du suivi des contrôles : compte ses lectures, qui ne répondent jamais.
        #[derive(Default)]
        struct Checks {
            reads: std::cell::Cell<u32>,
        }

        impl inser_agents::store::CiDriver for Checks {
            fn read(&self, _: inser_core::session_panel::pr_ci::CiTarget, _: u64, _: i64, cx: &mut App) -> Task<inser_core::session_panel::pr_ci::CiReading> {
                self.reads.set(self.reads.get() + 1);
                cx.background_executor().spawn(futures::future::pending())
            }

            fn wait(&self, _: u64, cx: &mut App) -> Task<()> {
                cx.background_executor().spawn(futures::future::pending())
            }
        }

        impl Bench {
            /// La PR 12 retenue et lue à l'instant par le compte courant (injectée : la forge
            /// simulée refuse tout) ; sa liaison active.
            fn link(&self, cx: &mut gpui_kit::TestAppContext) -> inser_core::session_panel::pr_link::ActiveLink {
                use inser_core::session_panel::pr_link::{ForgeState, LinkOrigin, LinkReport, Lookup, PrRef, PrSnapshot};
                let pr = PrRef::github("acme", "app", 12).unwrap();
                let snapshot = PrSnapshot {
                    pr: pr.clone(),
                    title: "Session".into(),
                    url: pr.url(),
                    state: "OPEN".into(),
                    is_draft: false,
                    base_ref: "main".into(),
                    base_sha: None,
                    head_owner: Some("acme".into()),
                    head_repo: Some("app".into()),
                    head_ref: "inser/tache".into(),
                    head_sha: "cccccccccccccccccccccccccccccccccccccc03".into(),
                    observed_at_ms: inser_agents::now_ms(),
                    account: "synth-user".into(),
                };
                self.view.update(cx, |v, cx| {
                    v.choose_link(snapshot.clone(), LinkOrigin::Manual, cx);
                    let card = v.card.as_mut().expect("fiche");
                    card.link.report = Some(LinkReport { host: None, unread: None,
                        read_at_ms: snapshot.observed_at_ms,
                        forge: ForgeState::Ready("synth-user".into()),
                        remotes: vec![],
                        links: vec![(pr.clone(), Lookup::Found(snapshot.clone()))],
                        published: None,
                        suggestion: None,
                    });
                    cx.notify();
                    card.link.resolution().active[0].clone()
                })
            }
        }

        /// SP-A03 · Point 4. Sans colonne, aucun suivi périodique ne tourne sans moyen de
        /// l'arrêter : le suivi des contrôles GitHub demandé par la fiche et le minuteur de ses
        /// lectures périodiques s'arrêtent ; au retour de la colonne, ils reprennent une fois, une
        /// seule. Une lecture engagée de la PR, elle, n'est ni abandonnée ni relancée. Doubles :
        /// harness simulé, forge simulée qui refuse tout, suivi CI simulé ([`Checks`]).
        #[gpui_kit::test]
        fn sp_a03_without_column_checks_and_timer_stop_then_resume_once(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            assert!(b.shown(cx, SESSION_PANEL_ID));
            let driver = std::rc::Rc::new(Checks::default());
            let active = b.link(cx);
            let target = pr_ci::ci_target(&active).expect("PR lue à l'instant");
            b.view.update(cx, |v, cx| v.follow_checks_with(target.clone(), driver.clone(), cx));
            b.render(cx, Language::English);
            let key = cx.update(|cx| AgentsStore::global(cx).read(cx).ci_key(&target));
            let watching = |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| AgentsStore::global(cx).read(cx).ci_watching(&key));
            let periodic = |cx: &mut gpui_kit::TestAppContext| b.view.read_with(cx, |v, _| v.periodic_running());
            assert!(watching(cx) && periodic(cx), "colonne présente : suivi et lectures périodiques");
            assert_eq!(driver.reads.get(), 1);
            // Une lecture de la PR est en cours quand la colonne disparaît.
            let serial = b.view.update(cx, |v, _| {
                v.card.as_mut().unwrap().link.reading = true;
                v.link_serial
            });
            b.resize(cx, 900., Language::French);
            assert!(!b.shown(cx, SESSION_PANEL_ID), "plus de colonne");
            assert!(!watching(cx), "le suivi des contrôles s'arrête sans colonne");
            assert!(!periodic(cx), "le minuteur des lectures périodiques s'arrête sans colonne");
            cx.executor().advance_clock(Duration::from_millis(3 * PANEL_EVERY_MS));
            b.render(cx, Language::French);
            assert_eq!(driver.reads.get(), 1, "aucune lecture des contrôles sans colonne");
            b.view.read_with(cx, |v, _| {
                assert!(v.card.as_ref().is_some_and(|c| c.link.reading), "la lecture engagée va au bout");
                assert_eq!(v.link_serial, serial, "ni abandonnée ni relancée");
            });
            let panel = cx.update(SessionPanel::global);
            for open in [true, false, true] {
                panel.update(cx, |p, cx| p.toggle_for("tache", cx));
                for _ in 0..3 {
                    b.render(cx, Language::French);
                }
                assert_eq!(watching(cx), open);
                assert_eq!(periodic(cx), open);
            }
            assert_eq!(driver.reads.get(), 3, "une seule reprise par ouverture temporaire");
            // La fiche est déjà ouverte à la reprise de la colonne.
            b.resize(cx, 1300., Language::English);
            for _ in 0..3 {
                b.render(cx, Language::English);
            }
            assert!(b.shown(cx, SESSION_PANEL_ID));
            assert!(watching(cx) && periodic(cx), "suivi et lectures périodiques reprennent");
            assert_eq!(driver.reads.get(), 3, "pas de deuxième suivi quand la colonne revient");
            b.view.read_with(cx, |v, _| assert!(v.card.as_ref().unwrap().ci.follow.is_some()));
        }

        /// SP-A03 · Point 6. Gardée sans colonne et sans rien en cours, la carte n'est pas relue
        /// (seule la saisie de ses champs reste) ; une opération en cours la fait relire, et plus
        /// rien dès qu'elle finit.
        #[gpui_kit::test]
        fn sp_a03_an_idle_held_card_is_not_reread(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            b.view.update(cx, |v, cx| v.set_link_editing(true, cx));
            b.render(cx, Language::English);
            let input = b.view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.editor_input().expect("champ de liaison"));
            cx.update_window(b.window, |_, w, cx| input.update(cx, |i, cx| i.set_value("acme/app#12", w, cx))).unwrap();
            b.resize(cx, 900., Language::English);
            let reads = |cx: &mut gpui_kit::TestAppContext| b.view.read_with(cx, |v, _| v.hidden_reads);
            let before = reads(cx);
            for _ in 0..3 {
                b.view.update(cx, |_, cx| cx.notify());
                b.render(cx, Language::French);
            }
            assert_eq!(reads(cx), before, "rien en cours : le contenu n'est pas relu");
            b.view.read_with(cx, |v, cx| {
                let card = v.card.as_ref().expect("la carte reste gardée");
                assert_eq!(card.link.editor_input().map(|i| i.read(cx).value().to_string()).as_deref(), Some("acme/app#12"));
            });
            b.view.update(cx, |v, cx| {
                v.card.as_mut().unwrap().link.reading = true;
                cx.notify();
            });
            b.render(cx, Language::English);
            assert!(reads(cx) > before, "une lecture en cours : le contenu est relu");
            b.view.update(cx, |v, cx| {
                v.card.as_mut().unwrap().link.reading = false;
                cx.notify();
            });
            b.render(cx, Language::English);
            let after = reads(cx);
            for _ in 0..3 {
                b.view.update(cx, |_, cx| cx.notify());
                b.render(cx, Language::English);
            }
            assert_eq!(reads(cx), after, "l'opération finie, plus de relecture");
        }

        /// Recette RCSP, défaut 2. Une session en veille (`Closed`, l'état de toutes les sessions au
        /// démarrage du harness) garde sa carte sans colonne, saisie comprise.
        #[gpui_kit::test]
        fn rcsp_a_sleeping_session_keeps_what_was_typed(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            let close = |cx: &mut gpui_kit::TestAppContext, state: inser_agents::harness::TaskState| {
                cx.update(|cx| {
                    AgentsStore::global(cx).update(cx, |s, cx| {
                        s.tasks.get_mut("tache").unwrap().state = state;
                        cx.notify();
                    })
                });
            };
            let card = |cx: &mut gpui_kit::TestAppContext| b.view.read_with(cx, |v, _| v.card.is_some());
            b.resize(cx, 900., Language::English);
            assert!(card(cx), "gardée sans colonne");
            // Une adresse est en cours de saisie ; la session s'endort (redémarrage du harness).
            b.view.update(cx, |v, cx| v.set_link_editing(true, cx));
            close(cx, inser_agents::harness::TaskState::Closed);
            for language in [Language::English, Language::French] {
                b.render(cx, language);
                assert!(b.view.read_with(cx, |v, _| v.card.as_ref().is_some_and(|c| c.link.editing)), "la saisie d'une session en veille est gardée sans colonne ({language:?})");
            }
            let panel = cx.update(SessionPanel::global);
            for open in [true, false] {
                panel.update(cx, |p, cx| p.toggle_for("tache", cx));
                b.render(cx, Language::French);
                assert_eq!(b.shown(cx, "agents-sp-pr-link-submit"), open);
            }
            b.resize(cx, 1300., Language::French);
            assert!(b.shown(cx, SESSION_PANEL_ID), "avec sa colonne, la fiche d'une session en veille est montrée");
            assert!(b.view.read_with(cx, |v, _| v.card.as_ref().is_some_and(|c| c.link.editing)), "et la saisie revient avec elle");
        }

        /// SP-A04 · Point 2. La vraie palette du workbench est ouverte depuis le champ de liaison
        /// de la fiche ; la fenêtre rétrécit sous le seuil de la colonne ; Échap ferme la
        /// palette. Le clavier va à la première cible visible, le compositeur, jamais au champ
        /// masqué. En anglais puis en français. Doubles : harness simulé, forge simulée.
        #[gpui_kit::test]
        fn sp_a04_escape_from_the_palette_never_focuses_a_hidden_field(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::with_palette(cx);
            for language in [Language::English, Language::French] {
                assert!(b.shown(cx, SESSION_PANEL_ID), "la colonne tient à 1 300 px ({language:?})");
                b.view.update(cx, |v, cx| v.set_link_editing(true, cx));
                b.render(cx, language);
                let field = b.view.update(cx, |v, cx| v.card.as_ref().unwrap().link.editor_input().expect("champ de liaison").focus_handle(cx));
                let focused = |cx: &mut gpui_kit::TestAppContext| cx.update_window(b.window, |_, w, _| field.is_focused(w)).unwrap();
                assert!(focused(cx), "le champ de liaison tient le clavier ({language:?})");
                cx.update_window(b.window, |_, w, cx| with_language(language, || inser_workbench::palette::open(">", w, cx))).unwrap();
                b.render(cx, language);
                assert!(!focused(cx), "la palette tient le clavier ({language:?})");
                b.resize(cx, 900., language);
                assert!(!b.shown(cx, SESSION_PANEL_ID) && !b.shown(cx, "agents-sp-pr-link-submit"), "ni fiche ni champ rendus ({language:?})");
                cx.update_window(b.window, |_, w, cx| w.press("escape", cx)).unwrap();
                b.render(cx, language);
                b.render(cx, language);
                let nowhere = cx.update_window(b.window, |_, w, cx| w.focused(cx).is_some_and(|f| !f.is_rendered(w))).unwrap();
                assert!(!focused(cx) && !nowhere, "aucun clavier sur un champ non rendu ({language:?})");
                assert!(b.composer_focused(cx), "le clavier va au compositeur visible ({language:?})");
                b.resize(cx, 1300., language);
                b.view.update(cx, |v, cx| v.set_link_editing(false, cx));
                b.render(cx, language);
            }
        }

        /// Revue RSP-R04. Un champ retiré de la fiche visible (adresse validée, édition fermée) rend
        /// le clavier à la fiche : il ne reste pas sur un élément disparu.
        #[gpui_kit::test]
        fn sp_a04_a_removed_field_does_not_keep_the_keyboard(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            b.view.update(cx, |v, cx| v.set_link_editing(true, cx));
            b.render(cx, Language::English);
            b.render(cx, Language::English);
            let card = b.view.read_with(cx, |v, _| v.focus.clone());
            let on_card = |cx: &mut gpui_kit::TestAppContext| cx.update_window(b.window, |_, w, _| card.is_focused(w)).unwrap();
            assert!(b.view.read_with(cx, |v, _| v.inner.is_some()) && !on_card(cx), "le champ tient le clavier");
            b.view.update(cx, |v, cx| {
                v.set_link_editing(false, cx);
                v.card.as_mut().unwrap().link.drop_editor();
            });
            b.render(cx, Language::French);
            b.render(cx, Language::French);
            assert!(b.shown(cx, SESSION_PANEL_ID), "la fiche est toujours dans sa colonne");
            let nowhere = cx.update_window(b.window, |_, w, cx| w.focused(cx).is_some_and(|f| !f.is_rendered(w))).unwrap();
            assert!(!nowhere && on_card(cx), "le champ retiré rend le clavier à la fiche");
        }

        /// SP-A04 · Point 4. Gardée sans colonne et sans rien en cours, la carte ne relit pas les
        /// liens enregistrés quand le store notifie ; la colonne revenue, une lecture, une seule.
        /// Une opération en cours les fait relire comme avec la colonne.
        #[gpui_kit::test]
        fn sp_a04_an_idle_held_card_rereads_its_links_once_when_the_column_returns(cx: &mut gpui_kit::TestAppContext) {
            let b = Bench::new(cx);
            let _ = b.link(cx);
            b.render(cx, Language::English);
            let reads = |cx: &mut gpui_kit::TestAppContext| b.view.read_with(cx, |v, _| v.link_reads);
            let notify = |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| AgentsStore::global(cx).update(cx, |_, cx| cx.notify()));
            let before = reads(cx);
            notify(cx);
            b.render(cx, Language::English);
            assert!(reads(cx) > before, "avec sa colonne, la fiche suit les liens enregistrés");
            b.resize(cx, 900., Language::French);
            assert!(!b.shown(cx, SESSION_PANEL_ID), "plus de colonne");
            b.view.update(cx, |v, cx| assert!(v.card.is_some() && !v.active(cx), "carte gardée, rien en cours"));
            let hidden = reads(cx);
            for _ in 0..3 {
                notify(cx);
                b.render(cx, Language::French);
            }
            assert_eq!(reads(cx), hidden, "sans colonne et sans rien en cours, aucune relecture des liens");
            b.resize(cx, 1300., Language::English);
            for _ in 0..3 {
                b.render(cx, Language::English);
            }
            assert!(b.shown(cx, SESSION_PANEL_ID));
            assert_eq!(reads(cx), hidden + 1, "une seule lecture au retour de la colonne");
            // Sans colonne, une lecture de la PR en cours : les liens sont relus.
            b.resize(cx, 900., Language::English);
            b.view.update(cx, |v, _| v.card.as_mut().unwrap().link.reading = true);
            let engaged = reads(cx);
            notify(cx);
            b.render(cx, Language::English);
            assert!(reads(cx) > engaged, "une opération en cours garde la relecture");
        }
    }
}
