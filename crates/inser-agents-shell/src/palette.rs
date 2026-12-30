//! Palette du mode Agents. L’accueil, le sélecteur de session et les recherches
//! spécialisées se partagent le champ et le focus du dialogue.

/// US36 : compteur partagé et éléments à traiter sous les clés des avis.
mod attention;
mod files;
mod presentation;
pub(crate) use files::{can_search, files_task};
use files::Files;
use presentation::{footer, header, render_row};

use std::collections::HashMap;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Global, InteractiveElement, IntoElement,
    KeyBinding, ModifiersChangedEvent, MouseButton, ParentElement, Render, ScrollHandle, StatefulInteractiveElement, Styled, Subscription,
    Window, actions, div, px,
};
use inser_agents::derive::by_activity;
use inser_agents::harness::Update;
use inser_agents::palette::{
    PaletteAction, PaletteIcon, PaletteInput, PaletteRow, PaletteSession, move_selection, no_result,
    PalettePage, Scope, palette_rows, results,
};
use inser_agents::review::links::FileTarget;
use inser_agents::review::open::open_file_link;
use inser_agents::search::{Excerpt, ThreadVersion, fold_chars, matches, session_texts};
use inser_agents::settings::pages::{NavIcon, SettingsPage};
use inser_agents::store::{AgentsEvent, AgentsStore, View};
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::keys::binding;
use inser_ui::primitives::{Lucide, floating};
use inser_ui::typography::{self, Typography as _};

actions!(agents_palette, [SelectNext, SelectPrevious, PageDown, PageUp, Confirm, Dismiss, Back]);

/// Contexte de touches du champ de la palette.
const KEY_CONTEXT: &str = "AgentsPalette";
/// Saut de Page préc. / Page suiv.
const PAGE: usize = 10;
pub(crate) const SWITCH_ALIAS: &str = if cfg!(target_os = "macos") { "ctrl-;" } else { "ctrl-alt-;" };
const MAX_SESSIONS: usize = 150;

/// Raccourcis du champ, posés une fois (plus forts que ceux du champ lui-même).
struct KeysBound;

impl Global for KeysBound {}

fn bind_keys(cx: &mut App) {
    if cx.has_global::<KeysBound>() {
        return;
    }
    cx.set_global(KeysBound);
    let ctx = Some("AgentsPalette > Input");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("up", SelectPrevious, ctx),
        KeyBinding::new("pagedown", PageDown, ctx),
        KeyBinding::new("pageup", PageUp, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("escape", Dismiss, ctx),
        KeyBinding::new("left", Back, Some("PaletteBack > Input")),
        KeyBinding::new("backspace", Back, Some("PaletteSubpage > Input")),
        binding("ctrl-k", crate::OpenAgentsPalette, ctx, cx),
        binding("ctrl-shift-k", crate::OpenAgentsPalette, ctx, cx),
        binding("ctrl-.", crate::SwitchSession, ctx, cx),
        binding(SWITCH_ALIAS, crate::SwitchSession, ctx, cx),
        binding("ctrl-n", crate::NewSessionHere, ctx, cx),
        // Le seul élément focalisable du dialogue est le champ.
        KeyBinding::new("tab", gpui_kit::NoAction, ctx),
        KeyBinding::new("shift-tab", gpui_kit::NoAction, ctx),
    ]);
}

/// Ce que la palette lit du store à l'ouverture.
pub fn palette_input(s: &AgentsStore) -> PaletteInput {
    snapshot(s, true)
}

fn snapshot(s: &AgentsStore, with_threads: bool) -> PaletteInput {
    let tasks: Vec<_> = s.tasks.values().cloned().collect();
    // Les chats latéraux ne sont pas des sessions de la liste : ils restent dans leur colonne.
    let waiting = crate::sidebar::decisions(s);
    let active = s.panes.get(s.active_pane()).filter(|_| s.view == View::Sessions);
    let sessions = by_activity(&tasks, |id| s.logs.get(id).map(|l| l.entries.as_slice()))
        .into_iter()
        .filter(|t| s.catalog.get(&t.task_id).is_none_or(|e| e.side.is_none()))
        .map(|task| {
            let id = task.task_id.clone();
            let title = s.title_of(&id);
            let entries = if with_threads { s.logs.get(&id).map(|l| l.entries.as_slice()) } else { None };
            let texts = session_texts(&task, &title, entries).into_iter().skip(1).collect();
            PaletteSession {
                archived: s.catalog.get(&id).is_some_and(|e| e.archived.is_some()),
                waiting: waiting.contains_key(id.as_str()),
                current: active == Some(&id),
                unread: s.catalog.get(&id).is_some_and(|e| e.unread),
                task,
                title,
                texts,
            }
        })
        .collect();
    PaletteInput { sessions, nav_open: s.nav_open, context_open: s.context_open, hidden_pages: s.hidden_settings_pages(), grouping: None }
}

fn available(action: &PaletteAction, s: &AgentsStore) -> bool {
    match action {
        PaletteAction::ToggleContext => s.view == View::Sessions,
        PaletteAction::ShowBoard => s.view != View::Board,
        PaletteAction::OpenSession(id) => s.tasks.contains_key(id) && !s.deleting.contains(id) && !inser_agents::catalog::is_side(&s.catalog, id),
        PaletteAction::Navigate(PalettePage::Files) => files_task(s).is_some(),
        PaletteAction::EditorFiles => files_task(s).is_none(),
        PaletteAction::OpenFile { task, .. } => files_task(s) == Some(task.as_str()),
        PaletteAction::ShowChanges | PaletteAction::FindInThread => crate::view::panel_session(s).is_some(),
        PaletteAction::OpenSettings(page) => !s.hidden_settings_pages().contains(page),
        _ => true,
    }
}

/// L’historique de navigation est distinct de la dernière activité des agents.
fn recently_viewed(s: &AgentsStore) -> Vec<&str> {
    let current = s.panes.get(s.active_pane()).filter(|_| s.view == View::Sessions);
    let mut ids = Vec::new();
    for screen in s.past.iter().rev().filter(|screen| screen.view == View::Sessions) {
        if let Some(id) = screen.panes.get(screen.active)
            && current != Some(id)
            && s.can_move_session(id)
            && !ids.contains(&id.as_str())
        {
            ids.push(id.as_str());
            if ids.len() == 20 {
                break;
            }
        }
    }
    ids
}

/// `studio` : la liste s'y range en une seule fois ou par projet, au choix.
fn visible_rows(s: &AgentsStore, viewport: f32, studio: bool) -> Vec<PaletteRow> {
    let mut input = snapshot(s, false);
    input.grouping = studio.then_some(s.session_grouping);
    input.nav_open = crate::view::nav_shown(s, viewport);
    let mut rows = palette_rows(&input);
    // La clé des actions dérive du libellé, qui s'inverse ici quand la fenêtre rétrécit.
    if let Some(nav) = rows.iter_mut().find(|row| row.action == PaletteAction::ToggleNav) {
        nav.key = "action:toggle-nav".into();
    }
    // Quand le harness ne propose pas les fichiers, le raccourci de l'éditeur reste accessible
    // et nomme son périmètre, sans tenter de lire le dossier de la tâche nous-mêmes.
    if files_task(s).is_none()
        && let Some(row) = rows.iter_mut().find(|row| row.action == PaletteAction::Navigate(PalettePage::Files))
    {
        row.label = tr("Search files in IDE", "Rechercher des fichiers dans l’IDE").into();
        row.action = PaletteAction::EditorFiles;
    }
    let any_recent = !recently_viewed(s).is_empty();
    let any_session = rows.iter().any(|r| r.session.is_some() && available(&r.action, s));
    rows.retain(|row| match row.action {
        PaletteAction::Navigate(PalettePage::Recent) => any_recent,
        PaletteAction::Navigate(PalettePage::Sessions) => any_session,
        _ => available(&row.action, s),
    });
    rows
}

/// Seulement pendant une recherche, une copie repliée des messages par session, sans les sorties
/// des outils. Une restauration peut remplacer le fil en conservant le même nombre d'entrées.
#[derive(Default)]
struct PaletteThreads {
    texts: HashMap<String, (ThreadVersion, String)>,
    excerpts: HashMap<String, Excerpt>,
}

impl PaletteThreads {
    fn refresh(&mut self, s: &AgentsStore) -> bool {
        let listed = |id: &str| s.catalog.get(id).is_none_or(|e| e.side.is_none());
        let old_len = self.texts.len();
        self.texts.retain(|id, _| s.tasks.contains_key(id) && listed(id));
        let mut changed = self.texts.len() != old_len;
        for id in s.tasks.keys().filter(|id| listed(id)) {
            let version = ThreadVersion::read(s, id);
            if self.texts.get(id).is_some_and(|(cached, _)| *cached == version) {
                continue;
            }
            let text = fold_chars(&version.text(s, id));
            self.texts.insert(id.clone(), (version, text));
            changed = true;
        }
        changed
    }

    fn find(&self, page: PalettePage, rows: &[PaletteRow], query: &str) -> Vec<usize> {
        results(page, rows, query, |id| self.texts.get(id).map(|(_, text)| text.as_str()))
    }

    fn excerpt(&mut self, s: &AgentsStore, row: &PaletteRow, query: &str) {
        let Some(id) = row.session.as_ref() else { return };
        let Some((version, _)) = self.texts.get(id) else { return };
        // Les titres et métadonnées suffisent à ouvrir la session seule.
        if !matches(query, &[&row.label, &row.texts.join("\n")])
            && let Some(found) = version.excerpt(query, id, s.entries_of(id))
        {
            self.excerpts.insert(id.clone(), found);
        }
    }
}

/// Lance l'action d'une ligne sur le store ; rend `true` quand il faut passer en mode Editor
/// (l'action de la coquille, que la vue déclenche).
pub fn apply_action(action: &PaletteAction, s: &mut AgentsStore, cx: &mut Context<AgentsStore>) -> bool {
    // Entre le dernier rendu et le clic, une session ou une méthode peut avoir disparu.
    if !available(action, s) {
        return false;
    }
    match action {
        PaletteAction::OpenSession(id) => s.open_session(id, false, cx),
        PaletteAction::NewSession => s.new_session_here(cx),
        PaletteAction::AddProject => s.set_adding_project(true, cx),
        PaletteAction::ShowBoard => s.show_board(cx),
        PaletteAction::ToggleNav => s.toggle_nav(cx),
        PaletteAction::GroupSessions(to) => s.set_session_grouping(*to, cx),
        PaletteAction::ToggleContext => s.toggle_context(cx),
        PaletteAction::OpenSettings(page) => s.open_settings(Some(SettingsPage::Named(*page)), cx),
        PaletteAction::ShowChanges => {
            if let Some(id) = crate::view::panel_session(s).map(str::to_owned) {
                s.show_changes(&id, None, cx);
            }
        }
        // Appel sans vue hôte. Dans AgentsView, le dialogue passe par l’action de la fenêtre.
        PaletteAction::FindInThread => {
            if let Some(id) = crate::view::panel_session(s) {
                inser_agents::thread::nav::ThreadNav::global(cx).update(cx, |nav, cx| nav.request_find(id, cx));
            }
        }
        // Ces destinations appartiennent au dialogue et non au store.
        PaletteAction::Navigate(_) | PaletteAction::OpenFile { .. } | PaletteAction::EditorFiles => {}
        PaletteAction::EditorMode => return true,
    }
    false
}

/// L'icône Lucide d'une page des réglages (`settings/PageIcon.tsx`).
pub fn page_icon(icon: NavIcon) -> Lucide {
    match icon {
        NavIcon::Engines => Lucide::Sparkles,
        NavIcon::Providers => Lucide::KeyRound,
        NavIcon::Usage => Lucide::ChartColumn,
        NavIcon::Budgets => Lucide::Gauge,
        NavIcon::Fallbacks => Lucide::ArrowRightLeft,
        NavIcon::Defaults => Lucide::SlidersHorizontal,
        NavIcon::Approvals => Lucide::BadgeCheck,
        NavIcon::Activity => Lucide::Activity,
        NavIcon::Slots => Lucide::ListOrdered,
        NavIcon::Schedules => Lucide::CalendarClock,
        NavIcon::Archived => Lucide::Archive,
        NavIcon::Journal => Lucide::ScrollText,
        NavIcon::Application => Lucide::PackageCheck,
        NavIcon::Mcp => Lucide::Plug,
        NavIcon::Extensions => Lucide::Puzzle,
        NavIcon::Trust => Lucide::ShieldCheck,
        NavIcon::Memory => Lucide::NotebookPen,
        NavIcon::Policy => Lucide::Scale,
        NavIcon::Secrets => Lucide::LockKeyhole,
        NavIcon::Dev => Lucide::FlaskConical,
        NavIcon::Appearance => Lucide::Palette,
        NavIcon::Models => Lucide::Eye,
        NavIcon::Opencode => Lucide::SquareTerminal,
        NavIcon::Performance => Lucide::Gauge,
        NavIcon::Voice => Lucide::Mic,
    }
}

/// L'icône Lucide d'une action, par son nom (`PaletteIcon::Lucide`).
pub fn action_icon(name: &str) -> Lucide {
    match name {
        "Layers" => Lucide::Layers,
        "Settings" => Lucide::Settings,
        "History" => Lucide::Clock,
        "FileSearch" => Lucide::FileSearch,
        "FileDiff" => Lucide::FileDiff,
        "Search" => Lucide::Search,
        "SquarePen" => Lucide::SquarePen,
        "FolderPlus" => Lucide::FolderPlus,
        "Kanban" => Lucide::Kanban,
        "PanelLeft" => Lucide::PanelLeft,
        "PanelRight" => Lucide::PanelRight,
        "SquareCode" => Lucide::SquareCode,
        "CircleAlert" => Lucide::CircleAlert,
        "CalendarClock" => Lucide::CalendarClock,
        "TriangleAlert" => Lucide::TriangleAlert,
        _ => Lucide::Circle,
    }
}

/// Saut de page : bornes de la liste.
pub fn page_selection(selected: usize, len: usize, down: bool) -> usize {
    if len == 0 {
        return selected;
    }
    if down { (selected + PAGE).min(len - 1) } else { selected.saturating_sub(PAGE) }
}

/// La palette : montée en permanence dans `AgentsView`, le dialogue n'existe qu'ouvert.
pub struct AgentsPalette {
    dialog: Option<Entity<PaletteDialog>>,
    _observe: Subscription,
}

impl AgentsPalette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(window, None, cx)
    }

    pub(crate) fn in_view(window: &mut Window, focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        Self::build(window, Some(focus), cx)
    }

    fn build(window: &mut Window, focus: Option<FocusHandle>, cx: &mut Context<Self>) -> Self {
        bind_keys(cx);
        let store = AgentsStore::global(cx);
        let make_dialog = move |window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                let mut dialog = PaletteDialog::new(window, cx);
                dialog.view_focus = focus.clone();
                dialog
            })
        };
        let dialog = store.read(cx).palette_open.then(|| make_dialog(window, cx));
        let observe = cx.observe_in(&store, window, move |this, store, window, cx| {
            let open = store.read(cx).palette_open;
            if open && this.dialog.is_none() {
                this.dialog = Some(make_dialog(window, cx));
                cx.notify();
            } else if !open && let Some(dialog) = this.dialog.take() {
                let dialog = dialog.read(cx);
                if dialog.input.focus_handle(cx).is_focused(window)
                    && let Some(target) = dialog.destination(window, cx)
                {
                    window.focus(&target, cx);
                }
                cx.notify();
            }
        });
        Self { dialog, _observe: observe }
    }
}

impl Render for AgentsPalette {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.dialog {
            Some(d) => div().absolute().size_full().top_0().left_0().child(d.clone()),
            None => div(),
        }
    }
}

/// Le dialogue ouvert : les lignes lues à l'ouverture, le champ, la ligne choisie.
pub struct PaletteDialog {
    store: Entity<AgentsStore>,
    viewport: f32,
    input: Entity<InputState>,
    page: PalettePage,
    /// Une recherche lancée dans une fenêtre détachée ne pilote pas la palette principale.
    detached: Option<String>,
    files: Option<Files>,
    /// Un premier raccourci ouvre seulement la liste. Une répétition arme le choix au relâchement.
    cycling: bool,
    hidden: usize,
    /// Les événements d'état actualisent la liste, les fragments de texte ne la déplacent pas.
    rows: Vec<PaletteRow>,
    threads: PaletteThreads,
    query: String,
    found: Vec<usize>,
    selected: usize,
    /// Le focus d'avant (le compositeur, une carte) lui revient à la fermeture.
    previous: Option<FocusHandle>,
    /// Le compositeur précédent peut disparaître quand la commande change de page ou de fil.
    view_focus: Option<FocusHandle>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl gpui_kit::EventEmitter<gpui_kit::DismissEvent> for PaletteDialog {}

impl PaletteDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(None, window, cx)
    }

    pub(crate) fn detached_files(id: String, focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        bind_keys(cx);
        let mut dialog = Self::build(Some(id), window, cx);
        dialog.view_focus = Some(focus);
        dialog
    }

    fn build(detached: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let previous = window.focused(cx);
        let viewport = window.viewport_size().width.into();
        let page = if detached.is_some() { PalettePage::Files } else { store.read(cx).palette_page };
        // Texte de départ (exemple, tests), pris une fois.
        let seed = if detached.is_none() && cx.has_global::<PaletteSeed>() { cx.remove_global::<PaletteSeed>().0 } else { String::new() };
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(page.placeholder());
            s.set_value(seed.clone(), window, cx);
            s.focus(window, cx);
            s
        });
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                let q = input.read(cx).value().to_string();
                this.set_query(q, cx);
            }
        });
        let updates = cx.observe_in(&store, window, |this, store, window, cx| {
            let s = store.read(cx);
            if this.detached.is_none() && !s.palette_open {
                return;
            }
            if this.detached.is_none() && s.palette_page != this.page {
                this.go(s.palette_page, String::new(), window, cx);
            } else if this.files.as_ref().is_some_and(|f| !f.valid(cx)) {
                this.files = None;
                this.refresh_rows(cx);
            } else if this.searches_threads() && this.threads.refresh(s) {
                this.refresh_rows(cx);
            }
        });
        let status = cx.subscribe(&store, |this, store, event: &AgentsEvent, cx| {
            if this.page == PalettePage::Files || !store.read(cx).palette_open {
                return;
            }
            if matches!(event, AgentsEvent::SessionRemoved(_) | AgentsEvent::LinkChanged(_) | AgentsEvent::Update(
                Update::Status { .. } | Update::SessionMetadataChanged { .. }
                | Update::Card { .. } | Update::CardClosed { .. }
                | Update::Question { .. } | Update::QuestionClosed { .. }
            )) {
                this.refresh_rows(cx);
            }
        });
        // Le compteur et les éléments à traiter suivent l'attention partagée.
        let attention_store = inser_agents::attention::AttentionStore::global(cx);
        let attention = cx.observe(&attention_store, |this, _, cx| {
            if this.detached.is_none() && this.page == PalettePage::Home && this.store.read(cx).palette_open {
                this.refresh_rows(cx);
            }
        });
        let activation = cx.observe_window_activation(window, |this, w, _| {
            if !w.is_window_active() {
                this.cycling = false;
            }
        });
        let resize = cx.observe_window_bounds(window, |this, window, cx| {
            let width = window.viewport_size().width.into();
            let previous = std::mem::replace(&mut this.viewport, width);
            let s = this.store.read(cx);
            // Pendant un glissement, seule la bascule de la barre modifie les résultats.
            if width != previous && crate::view::nav_shown(s, width) != crate::view::nav_shown(s, previous) {
                this.refresh_rows(cx);
            }
        });
        let mut this = Self {
            store,
            viewport,
            input,
            page,
            files: (page == PalettePage::Files).then(|| Files::new(detached.as_deref(), cx)).flatten(),
            detached,
            cycling: false,
            hidden: 0,
            rows: Vec::new(),
            threads: PaletteThreads::default(),
            query: String::new(),
            found: Vec::new(),
            selected: 0,
            previous,
            view_focus: None,
            scroll: ScrollHandle::new(),
            _subscriptions: vec![sub, updates, status, resize, activation, attention],
        };
        this.set_query(seed, cx);
        this
    }

    fn searches_threads(&self) -> bool {
        let (scope, text) = self.page.parse(&self.query);
        !text.is_empty() && scope != Scope::Commands && !matches!(self.page, PalettePage::Files | PalettePage::Settings)
    }

    fn go(&mut self, page: PalettePage, query: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.detached.is_some() && page != PalettePage::Files {
            self.close(window, cx);
            return;
        }
        self.page = page;
        self.files = (page == PalettePage::Files).then(|| Files::new(self.detached.as_deref(), cx)).flatten();
        if self.detached.is_none() && self.store.read(cx).palette_page != page {
            self.store.update(cx, |s, cx| s.open_palette(page, cx));
        }
        self.input.update(cx, |input, cx| {
            input.set_placeholder(page.placeholder(), window, cx);
            input.set_value(query.clone(), window, cx);
            input.focus(window, cx);
        });
        self.rows.clear();
        self.set_query(query, cx);
    }

    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        let key = self.found.get(self.selected).and_then(|&i| self.rows.get(i)).map(|r| r.key.clone());
        let s = self.store.read(cx);
        if self.page == PalettePage::Files {
            self.rows = self.files.as_ref().filter(|f| f.valid(cx)).map(|f| f.rows(&self.query)).unwrap_or_default();
        } else {
            self.rows = visible_rows(s, self.viewport, inser_ui::appearance::studio(cx));
            if self.page == PalettePage::Home {
                // Après les sessions : le compteur partagé et les échéances, clés des avis.
                let at = self.rows.iter().position(|r| r.session.is_none()).unwrap_or(self.rows.len());
                self.rows.splice(at..at, attention::rows(cx));
            }
            if self.page == PalettePage::Recent {
                let ids = recently_viewed(s);
                self.rows.retain(|row| row.session.as_ref().is_some_and(|id| ids.contains(&id.as_str())));
                self.rows.sort_by_key(|row| ids.iter().position(|id| Some(*id) == row.session.as_deref()));
            }
        }
        self.filter(cx);
        let retained = key.and_then(|key| self.found.iter().position(|&i| self.rows[i].key == key));
        // Si la session disparaît, le relâchement ne doit pas ouvrir sa remplaçante.
        self.cycling &= retained.is_some();
        self.selected = retained.unwrap_or(0);
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    fn filter(&mut self, cx: &App) {
        self.found = if self.page == PalettePage::Files {
            (0..self.rows.len()).collect()
        } else {
            self.threads.find(self.page, &self.rows, &self.query)
        };
        self.hidden = self.found.len().saturating_sub(MAX_SESSIONS);
        self.found.truncate(MAX_SESSIONS);
        self.threads.excerpts.clear();
        if self.searches_threads() {
            let (_, query) = self.page.parse(&self.query);
            for &i in &self.found {
                self.threads.excerpt(self.store.read(cx), &self.rows[i], query);
            }
        }
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.cycling = false;
        self.query = query;
        if let Some(files) = &mut self.files {
            files.on_query(&self.query, cx);
        }
        let changed = self.searches_threads() && self.threads.refresh(self.store.read(cx));
        if self.rows.is_empty() || self.page == PalettePage::Files || changed {
            self.refresh_rows(cx);
        } else {
            self.filter(cx);
        }
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != PalettePage::Sessions {
            self.go(PalettePage::Sessions, String::new(), window, cx);
        } else if !self.found.is_empty() {
            self.select(move_selection(self.selected, self.found.len(), true), cx);
            self.cycling = window.modifiers().modified();
        }
    }

    fn release(&mut self, event: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.cycling && !event.modifiers.modified() {
            self.cycling = false;
            if self.page == PalettePage::Sessions && self.input.focus_handle(cx).is_focused(window)
                && self.store.read(cx).palette_open && window.is_window_active()
            {
                self.accept(self.selected, window, cx);
            }
        }
    }

    fn select(&mut self, to: usize, cx: &mut Context<Self>) {
        if self.found.is_empty() {
            return;
        }
        self.selected = to.min(self.found.len() - 1);
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    fn destination(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        // La fiche ou son champ a pu disparaître pendant la saisie.
        self.previous.as_ref().and_then(|f| inser_ui::hooks::Hooks::focus_return(f, window, cx))
            .or_else(|| self.view_focus.clone().filter(|f| f.is_rendered(window)))
    }

    /// Ferme et rend le focus d'avant.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.destination(window, cx) {
            window.focus(&target, cx);
        }
        if self.detached.is_some() {
            cx.emit(gpui_kit::DismissEvent);
        } else {
            self.store.update(cx, |s, cx| s.set_palette_open(false, cx));
        }
    }

    fn accept(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&i) = self.found.get(ix) else { return };
        let key = self.rows[i].key.clone();
        if self.detached.is_none() && attention::is_attention(&key) {
            // Même chemin que l'activation d'un avis : l'état courant est relu, rien n'est répondu.
            if !self.store.read(cx).palette_open {
                return;
            }
            if let Some(view) = &self.view_focus {
                self.previous = Some(view.clone());
            }
            self.close(window, cx);
            attention::run(&key, cx);
            return;
        }
        self.run(self.rows[i].action.clone(), window, cx);
    }

    fn run(&mut self, action: PaletteAction, window: &mut Window, cx: &mut Context<Self>) {
        let valid = if let Some(id) = &self.detached {
            matches!(&action, PaletteAction::OpenFile { task, .. } if task == id)
        } else {
            let s = self.store.read(cx);
            s.palette_open && available(&action, s)
        };
        if !valid {
            self.refresh_rows(cx);
            return;
        }
        if let PaletteAction::Navigate(page) = action {
            let query = if page == PalettePage::Sessions {
                let (scope, text) = self.page.parse(&self.query);
                if scope == Scope::AllSessions {
                    self.query.clone()
                } else if !text.is_empty() && self.found.iter().any(|&i| self.rows[i].session.is_some()) {
                    format!("#{text}")
                } else if self.rows.iter().filter_map(|row| row.status).all(|s| s == inser_agents::palette::SessionStatus::Archived) {
                    "#".into()
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            self.go(page, query, window, cx);
            return;
        }
        if matches!(action, PaletteAction::OpenFile { .. }) && !self.files.as_ref().is_some_and(|f| f.valid(cx)) {
            self.files = None;
            self.refresh_rows(cx);
            return;
        }
        let passage = if let PaletteAction::OpenSession(id) = &action
            && let Some(found) = self.threads.excerpts.get(id)
        {
            let store = self.store.read(cx);
            if self.threads.texts.get(id).is_none_or(|(v, _)| *v != ThreadVersion::read(store, id)) {
                self.threads.refresh(store);
                self.refresh_rows(cx);
                return;
            }
            Some((id.clone(), found.passage.clone()))
        } else {
            None
        };
        // Une navigation peut démonter le champ d'origine, notamment l'onglet « + ».
        // Échap, lui, rend toujours le focus au champ resté en place.
        let navigates = match action {
            PaletteAction::OpenFile { .. } | PaletteAction::OpenSession(_) | PaletteAction::OpenSettings(_)
            | PaletteAction::ShowChanges | PaletteAction::ShowBoard => true,
            PaletteAction::NewSession => {
                let s = self.store.read(cx);
                s.view != View::Sessions || s.draft_slot(s.active_pane()).is_none()
            }
            _ => false,
        };
        if navigates && let Some(view) = &self.view_focus {
            self.previous = Some(view.clone());
        }
        self.close(window, cx);
        if action == PaletteAction::FindInThread && let Some(view) = &self.view_focus {
            // Ctrl+K en détachée peut trouver le clavier dans la barre globale de la principale.
            // Dans la vue, garder le chemin de Ctrl+F, notamment le retour vers la fiche.
            if !view.contains_focused(window, cx) && view.is_rendered(window) {
                window.focus(view, cx);
            }
            window.dispatch_action(Box::new(crate::FindInThread), cx);
            return;
        }
        if let PaletteAction::OpenFile { task, path } = action {
            open_file_link(&task, &FileTarget { path, line: None }, cx);
            return;
        }
        if action == PaletteAction::EditorFiles {
            window.dispatch_action(Box::new(inser_ui::actions::QuickOpen), cx);
            return;
        }
        if let PaletteAction::OpenSession(id) = &action
            && let Some(target) = crate::sidebar::decisions(self.store.read(cx)).get(id.as_str()).map(|id| id.to_string())
        {
            crate::sidebar::open_decision(&self.store, &target, false, cx);
            return;
        }
        if matches!(action, PaletteAction::ToggleNav) {
            self.store.update(cx, |s, cx| crate::view::toggle_nav(s, window.viewport_size().width.into(), cx));
            return;
        }
        let editor = self.store.update(cx, |s, cx| apply_action(&action, s, cx));
        if let Some((id, passage)) = passage {
            crate::session_windows::find_passage(&id, passage, cx);
        }
        if editor {
            window.dispatch_action(Box::new(inser_ui::actions::SwitchToEditor), cx);
        }
    }

    fn row_icon(row: &PaletteRow, cx: &App) -> gpui_kit::AnyElement {
        let t = cx.tokens();
        if matches!(row.action, PaletteAction::OpenFile { .. }) {
            return inser_workbench::file_icon::file_icon(&row.label, 15., cx).into_any_element();
        }
        match &row.icon {
            PaletteIcon::Engine(engine) => provider_icon(engine, 14.0, t.fg_muted, cx),
            PaletteIcon::Lucide(name) => Icon::new(action_icon(name)).with_size(px(15.0)).into_any_element(),
            PaletteIcon::Page(icon) => Icon::new(page_icon(*icon)).with_size(px(15.0)).into_any_element(),
        }
    }
}

impl Render for PaletteDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let count = self.found.len();
        let backdrop = cx.entity();
        let rows = (0..count).map(|i| render_row(self, i, cx)).collect::<Vec<_>>();
        let notice = match self.page {
            PalettePage::Files => match &self.files {
                Some(files) => files.notice().map(str::to_string),
                None => Some(tr("Session unavailable. Go back and reopen file search.", "Session indisponible. Revenez en arrière et relancez la recherche.").to_owned()),
            },
            _ if self.hidden > 0 => Some(inser_core::tr_format!("{} more · refine your search", "{} de plus · affinez la recherche", self.hidden)),
            _ => None,
        };
        let empty = (count == 0 && notice.is_none()).then(|| {
            if self.page == PalettePage::Sessions {
                tr("No sessions found.", "Aucune session trouvée.").to_owned()
            } else {
                no_result(&self.query)
            }
        });
        let (width, height) = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let list_height = (height * 0.8 - 80.).clamp(72., 500.);
        let context = match (self.page, self.query.is_empty()) {
            (PalettePage::Home, _) => KEY_CONTEXT,
            (PalettePage::Sessions, true) => "AgentsPalette PaletteBack",
            (_, true) => "AgentsPalette PaletteSubpage PaletteBack",
            _ => KEY_CONTEXT,
        };
        // Le fond estompe le fil et intercepte le clic qui ferme la palette. Une fenêtre détachée n'a
        // pas de barre latérale à côté de laquelle se centrer.
        let veil = if self.detached.is_some() { div() } else { crate::view::beside_nav(div(), 640., window, cx) };
        veil
            .id("agents-palette-backdrop")
            .bg(t.thread.opacity(0.35))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_start()
            .justify_center()
            // Le haut reste fixe entre deux recherches même quand la liste rétrécit.
            .pt(px((height * 0.5 - 298.).max(16.)))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                backdrop.update(cx, |p, cx| p.close(window, cx));
            })
            .child(
                floating(cx)
                    .id("agents-palette")
                    .test_support()
                    .role(gpui_kit::Role::Dialog)
                    .aria_label(tr("Agents palette", "Palette des agents"))
                    .key_context(context)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px((width - 32.).clamp(0., 640.)))
                    .border_1().border_color(t.hairline)
                    .h_auto()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded(px(inser_ui::metrics::PANEL_RADIUS))
                    .text_role(typography::MENU_ITEM, cx)
                    .text_color(t.fg)
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                        let to = move_selection(this.selected, this.found.len(), true);
                        this.select(to, cx);
                    }))
                    .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                        let to = move_selection(this.selected, this.found.len(), false);
                        this.select(to, cx);
                    }))
                    .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                        let to = page_selection(this.selected, this.found.len(), true);
                        this.select(to, cx);
                    }))
                    .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                        let to = page_selection(this.selected, this.found.len(), false);
                        this.select(to, cx);
                    }))
                    .on_action(cx.listener(|this, _: &Confirm, window, cx| this.accept(this.selected, window, cx)))
                    .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.close(window, cx)))
                    .on_action(cx.listener(|this, _: &Back, w, cx| {
                        if this.query.is_empty() {
                            this.go(PalettePage::Home, String::new(), w, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &crate::OpenAgentsPalette, w, cx| {
                        this.go(PalettePage::Home, String::new(), w, cx);
                        if this.detached.is_some() {
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(|this, _: &crate::SwitchSession, w, cx| {
                        if this.detached.is_some() {
                            this.close(w, cx);
                            cx.propagate();
                        } else {
                            this.switch(w, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &crate::NewSessionHere, w, cx| {
                        if this.detached.is_some() {
                            this.close(w, cx);
                            cx.propagate();
                        } else {
                            this.run(PaletteAction::NewSession, w, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &inser_ui::actions::QuickOpen, w, cx| {
                        if this.detached.is_some() || files_task(this.store.read(cx)).is_some() {
                            this.go(PalettePage::Files, String::new(), w, cx);
                        } else {
                            this.run(PaletteAction::EditorFiles, w, cx);
                        }
                    }))
                    .on_modifiers_changed(cx.listener(Self::release))
                    .child(header(self, cx))
                    .child(
                        div()
                            .id("agents-palette-list")
                            .border_t_1()
                            .border_color(t.hairline)
                            .py(px(5.))
                            .max_h(px(list_height))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows)
                            .when_some(empty, |d, text| d.child(
                                div().id("agents-palette-empty").role(gpui_kit::Role::Label)
                                    .aria_label(text.clone()).px(px(15.)).py(px(12.)).truncate()
                                    .text_color(t.fg_muted).child(text).test_support()
                            ))
                            .when_some(notice, |d, text| d.child(
                                div().id("agents-palette-notice").role(gpui_kit::Role::Label)
                                    .aria_label(text.clone()).px(px(15.)).py(px(10.))
                                    .text_color(t.fg_muted).child(text).test_support()
                            )),
                    )
                    .child(footer(self.page, (width - 32.).min(640.), cx)),
            )
    }
}

/// Texte de départ de la prochaine ouverture (exemple, tests).
pub struct PaletteSeed(pub String);

impl gpui_kit::Global for PaletteSeed {}

/// La prochaine ouverture de la palette commence avec `query` tapé.
pub fn set_demo_query(query: String, cx: &mut gpui_kit::App) {
    cx.set_global(PaletteSeed(query));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use inser_agents::harness::{TaskState, TaskView};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::settings::pages::NamedPage;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const C: &str = "desk-1795942000000-cccccc";

    fn view(id: &str) -> TaskView {
        TaskView {
            task_id: id.into(),
            repo: "C:/Projets/inser".into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    fn store(cx: &mut TestAppContext) -> Entity<AgentsStore> {
        cx.update(|cx| {
            set_storage(cx, Storage::memory());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                for id in [A, B, C] {
                    s.tasks.insert(id.into(), view(id));
                }
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        })
    }

    // « les chats latéraux n'y sont pas ; les archivées sont marquées » (lecture du store)
    #[gpui_kit::test]
    fn input_reads_store(cx: &mut TestAppContext) {
        let store = store(cx);
        store.update(cx, |s, _| {
            s.catalog.entry(B.into()).or_default().side = Some(A.into());
            s.catalog.entry(C.into()).or_default().archived = Some(1);
        });
        let input = store.read_with(cx, |s, _| palette_input(s));
        let ids: Vec<_> = input.sessions.iter().map(|s| s.task.task_id.as_str()).collect();
        assert!(!ids.contains(&B));
        assert!(ids.contains(&A) && ids.contains(&C));
        assert!(input.sessions.iter().find(|s| s.task.task_id == C).is_some_and(|s| s.archived));
        assert_eq!(input.sessions[0].texts.len() + 1, session_texts(&input.sessions[0].task, "x", None).len());
    }

    // « Entrée lance la ligne : session, Board, réglages, actions ; mode Editor par la coquille »
    #[gpui_kit::test]
    fn actions_reach_the_store(cx: &mut TestAppContext) {
        let store = store(cx);
        store.update(cx, |s, cx| {
            assert!(!apply_action(&PaletteAction::OpenSession(A.into()), s, cx));
            assert_eq!(s.view, View::Sessions);
            assert_eq!(s.shown_panes(), vec![A.to_string()]);
            apply_action(&PaletteAction::ShowBoard, s, cx);
            assert_eq!(s.view, View::Board);
            apply_action(&PaletteAction::OpenSettings(NamedPage::Mcp), s, cx);
            assert_eq!(s.view, View::Settings);
            assert_eq!(s.settings_page, SettingsPage::Named(NamedPage::Mcp));
            apply_action(&PaletteAction::AddProject, s, cx);
            assert!(s.adding_project);
            let nav = s.nav_open;
            apply_action(&PaletteAction::ToggleNav, s, cx);
            assert_eq!(s.nav_open, !nav);
            apply_action(&PaletteAction::NewSession, s, cx);
            assert_eq!(s.view, View::Sessions);
            assert!(s.panes.is_empty());
            assert!(apply_action(&PaletteAction::EditorMode, s, cx));
        });
    }

    #[gpui_kit::test]
    fn actions_disponibles_dans_la_vue_courante(cx: &mut TestAppContext) {
        let store = store(cx);
        store.update(cx, |s, cx| {
            for view in [View::Board, View::Settings, View::Sessions] {
                s.view = view;
                let rows = visible_rows(s, 1280.0, false);
                assert_eq!(rows.iter().any(|r| r.action == PaletteAction::ToggleContext), view == View::Sessions);
                assert_eq!(rows.iter().any(|r| r.action == PaletteAction::ShowBoard), view != View::Board);
                let open = s.context_open;
                apply_action(&PaletteAction::ToggleContext, s, cx);
                assert_eq!(s.context_open != open, view == View::Sessions);
            }
            s.tasks.shift_remove(A);
            apply_action(&PaletteAction::OpenSession(A.into()), s, cx);
            assert!(s.shown_panes().is_empty());
        });
    }

    // « Pages : saut de 10, borné »
    #[test]
    fn pages_jump_and_stop() {
        assert_eq!(page_selection(0, 25, true), 10);
        assert_eq!(page_selection(20, 25, true), 24);
        assert_eq!(page_selection(5, 25, false), 0);
        assert_eq!(page_selection(0, 0, true), 0);
    }

    // « chaque icône de ligne a son dessin »
    #[test]
    fn icons_are_mapped() {
        for name in ["SquarePen", "FolderPlus", "Kanban", "PanelLeft", "PanelRight", "SquareCode"] {
            assert_ne!(action_icon(name), Lucide::Circle, "{name}");
        }
    }

    // « le texte de départ est pris une fois, à l'ouverture »
    #[gpui_kit::test]
    fn seed_is_taken_once(cx: &mut TestAppContext) {
        let store = store(cx);
        cx.update(|cx| {
            gpui_kit_component_init(cx);
            set_demo_query("mcp".into(), cx);
        });
        let window = cx.add_window(PaletteDialog::new);
        let (query, labels) = window
            .read_with(cx, |p, _| (p.query.clone(), p.found.iter().map(|&i| p.rows[i].label.clone()).collect::<Vec<_>>()))
            .unwrap_or_default();
        assert_eq!(query, "mcp");
        assert_eq!(labels, ["MCP servers"]);
        assert!(cx.update(|cx| !cx.has_global::<PaletteSeed>()));
        let _ = store;
    }

    #[gpui_kit::test]
    fn redimensionner_actualise_la_barre_laterale_sans_perdre_la_recherche(cx: &mut TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::store::HarnessLink;

        let store = store(cx);
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec![A.into()];
            s.nav_open = true;
            s.context_open = true;
            s.palette_open = true;
        });
        let (window, dialog) = cx.update(|cx| {
            gpui_kit_component_init(cx);
            bind_keys(cx);
            set_demo_query("s".into(), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1000.), px(700.)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| PaletteDialog::new(w, cx))).unwrap()
        });
        cx.run_until_parked();
        dialog.update(cx, |p, cx| {
            let index = p.found.iter().position(|&i| p.rows[i].action == PaletteAction::ToggleNav).unwrap();
            assert!(index > 0);
            p.select(index, cx);
        });
        for (width, label) in [(1000., "Hide sidebar"), (900., "Show sidebar"), (1000., "Hide sidebar"), (900., "Show sidebar")] {
            cx.simulate_window_resize(window, size(px(width), px(700.)));
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                let p = dialog.read(cx);
                assert_eq!(p.query, "s");
                assert_eq!(p.input.read(cx).value().as_str(), "s");
                let row = w.find(("agents-palette-row", p.selected));
                assert_eq!(row.label(), Some(label), "largeur {width}");
                assert_eq!(row.selected(), Some(true));
            }).unwrap();
        }
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        cx.run_until_parked();
        store.read_with(cx, |s, _| {
            assert!(!s.palette_open);
            assert!(!s.context_open);
            assert!(crate::view::nav_shown(s, 900.));
        });
    }

    #[gpui_kit::test]
    fn recherche_en_direct_sans_recopier_les_fils(cx: &mut TestAppContext) {
        use inser_agents::harness::{Block, Entry, Role};

        let store = store(cx);
        cx.update(gpui_kit_component_init);
        store.update(cx, |s, _| s.palette_open = true);
        let (dialog, cx) = cx.add_window_view(PaletteDialog::new);
        dialog.update_in(cx, |p, w, cx| {
            assert!(p.threads.texts.is_empty());
            p.set_query("reussite".into(), cx);
            assert!(p.found.is_empty());
            p.accept(0, w, cx);
            assert!(p.store.read(cx).palette_open);
        });
        for id in [A, C] {
            store.update(cx, |s, cx| {
                s.logs.entry(id.into()).or_default().entries.push(Entry {
                    v: 1, seq: 1, ts_ms: if id == A { 1 } else { 2 }, turn: None,
                    role: Role::Assistant, message: None, content: vec![Block::text("Réussite des vérifications")],
                    origin: None,
                });
                cx.notify();
            });
            cx.run_until_parked();
        }
        dialog.update_in(cx, |p, w, cx| {
            assert_eq!(p.found.iter().filter(|&&i| p.rows[i].session.is_some()).count(), 2);
            assert_eq!(p.rows[*p.found.last().unwrap()].action, PaletteAction::Navigate(PalettePage::Sessions));
            assert!(p.rows.iter().flat_map(|r| &r.texts).all(|t| !t.contains("Réussite")));
            assert_eq!(p.rows[p.found[p.selected]].session.as_deref(), Some(A));
            let cached = p.threads.texts[A].1.as_ptr();
            p.set_query("vérification".into(), cx);
            assert_eq!(p.threads.texts[A].1.as_ptr(), cached);
            assert_eq!(p.rows[p.found[0]].session.as_deref(), Some(C));
            p.accept(0, w, cx);
            assert_eq!(p.store.read(cx).shown_panes(), [C]);
        });
    }

    fn gpui_kit_component_init(cx: &mut App) {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
    }

    fn agents_window(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, Entity<AgentsStore>) {
        agents_window_with(cx, |_| {})
    }

    fn agents_window_with(cx: &mut TestAppContext, init: impl FnOnce(&mut App)) -> (gpui_kit::AnyWindowHandle, Entity<AgentsStore>) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};

        let (window, store) = cx.update(|cx| {
            gpui_kit_component_init(cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            let options = MockOptions { flags_env: Some("runtime.goal=on".into()), ..MockOptions::instant() };
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(options))));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            crate::init(cx);
            init(cx);
            cx.bind_keys([
                binding("ctrl-,", inser_ui::actions::OpenSettings, None, cx),
                binding("ctrl-p", inser_ui::actions::QuickOpen, None, cx),
            ]);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
                ..Default::default()
            };
            let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
            (window, view.read(cx).store().clone())
        });
        cx.run_until_parked();
        store.update(cx, |s, cx| {
            s.nav_open = false;
            s.context_open = false;
            s.new_session(None, cx);
        });
        cx.run_until_parked();
        (window, store)
    }

    fn key(stroke: &str) -> String {
        inser_ui::keys::keystrokes_for(stroke, cfg!(target_os = "macos"))
    }

    #[gpui_kit::test]
    fn rejoindre_une_decision_depuis_le_champ_sans_perdre_le_brouillon(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};

        let (window, store) = agents_window(cx);
        store.update(cx, |s, cx| {
            s.tasks.insert(A.into(), view(A));
            s.logs.entry(A.into()).or_default().loaded = true;
            s.cards.insert("card-1".into(), serde_json::from_value(serde_json::json!({
                "id": "card-1", "taskId": A, "turn": 1, "kind": "tool",
                "name": "fs.write", "summary": "test", "groupable": true
            })).expect("demande"));
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.input("À reprendre", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "À reprendre");
            w.click("quick-start-mode", cx);
            w.press(&key("ctrl-shift-j"), cx);
            assert!(store.read(cx).shown_panes().is_empty());
            w.press("escape", cx);
            w.press(&key("ctrl-shift-j"), cx);
            assert_eq!(store.read(cx).shown_panes(), [A]);
            assert!(store.read(cx).waiting(A));
        }).unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "À reprendre"));
    }

    #[gpui_kit::test]
    fn navigation_des_pages_et_retour_au_brouillon(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let (window, store) = agents_window(cx);
        let field = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let field = w.focused(cx).expect("brouillon");
            w.press(&key("ctrl-shift-k"), cx);
            field
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.input(">settings", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
            assert_eq!(store.read(cx).palette_page, PalettePage::Settings);
            w.render_frame(cx);
            w.input("m", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("backspace", cx);
            assert_eq!(store.read(cx).palette_page, PalettePage::Settings);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("backspace", cx);
            assert_eq!(store.read(cx).palette_page, PalettePage::Home);
            w.render_frame(cx);
            w.press(&key(SWITCH_ALIAS), cx);
            assert_eq!(store.read(cx).palette_page, PalettePage::Sessions);
            w.render_frame(cx);
            w.press("backspace", cx);
            assert_eq!(store.read(cx).palette_page, PalettePage::Sessions);
            w.press("left", cx);
            assert_eq!(store.read(cx).palette_page, PalettePage::Home);
            w.press("escape", cx);
            assert!(field.is_focused(w));
            assert!(!store.read(cx).palette_open);
        }).unwrap();
    }

    #[gpui_kit::test]
    fn le_selecteur_valide_seulement_apres_repetition_et_relachement(cx: &mut TestAppContext) {
        let store = store(cx);
        cx.update(gpui_kit_component_init);
        store.update(cx, |s, cx| s.open_palette(PalettePage::Sessions, cx));
        let (dialog, cx) = cx.add_window_view(PaletteDialog::new);
        dialog.update_in(cx, |_, w, _| w.activate_window());
        cx.run_until_parked();
        let held = gpui_kit::Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() };
        cx.simulate_modifiers_change(held);
        cx.simulate_modifiers_change(Default::default());
        assert!(store.read_with(cx, |s, _| s.palette_open));
        cx.simulate_modifiers_change(held);
        let expected = dialog.update_in(cx, |p, w, cx| {
            p.switch(w, cx);
            assert!(p.cycling);
            assert_eq!(p.selected, 1);
            p.rows[p.found[p.selected]].session.clone().unwrap()
        });
        cx.simulate_modifiers_change(gpui_kit::Modifiers { shift: true, ..Default::default() });
        assert!(store.read_with(cx, |s, _| s.palette_open));
        cx.simulate_modifiers_change(Default::default());
        assert!(!store.read_with(cx, |s, _| s.palette_open));
        assert_eq!(store.read_with(cx, |s, _| s.shown_panes()), [expected]);
    }

    #[gpui_kit::test]
    fn le_selecteur_suit_les_etats_sans_valider_une_autre_session(cx: &mut TestAppContext) {
        use inser_agents::palette::SessionStatus;
        let store = store(cx);
        cx.update(gpui_kit_component_init);
        store.update(cx, |s, cx| s.open_palette(PalettePage::Sessions, cx));
        let (dialog, cx) = cx.add_window_view(PaletteDialog::new);
        dialog.update_in(cx, |_, w, _| w.activate_window());
        cx.run_until_parked();
        let held = gpui_kit::Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() };
        cx.simulate_modifiers_change(held);
        let id = dialog.update_in(cx, |p, w, cx| {
            p.switch(w, cx);
            assert!(p.cycling);
            p.rows[p.found[p.selected]].session.clone().unwrap()
        });
        store.update(cx, |s, cx| {
            s.tasks.get_mut(&id).unwrap().state = TaskState::Failed;
            cx.emit(AgentsEvent::Update(Update::Status { task_id: id.clone(), state: TaskState::Failed, error: None }));
        });
        cx.run_until_parked();
        dialog.update_in(cx, |p, _, _| {
            assert_eq!(p.selected, 0);
            let row = &p.rows[p.found[p.selected]];
            assert_eq!(row.status, Some(SessionStatus::Failed));
            assert_eq!(row.session.as_deref(), Some(id.as_str()));
            assert!(p.cycling);
        });
        store.update(cx, |s, cx| {
            s.tasks.shift_remove(&id);
            cx.emit(AgentsEvent::SessionRemoved(id));
        });
        cx.run_until_parked();
        cx.simulate_modifiers_change(Default::default());
        assert!(store.read_with(cx, |s, _| s.palette_open && s.panes.is_empty()));
    }

    #[gpui_kit::test]
    fn la_saisie_annule_la_validation_et_limite_le_rendu(cx: &mut TestAppContext) {
        let store = store(cx);
        cx.update(gpui_kit_component_init);
        store.update(cx, |s, cx| {
            for i in 0..MAX_SESSIONS {
                let id = format!("desk-1795940000000-{i:06}");
                s.tasks.insert(id.clone(), view(&id));
            }
            s.open_palette(PalettePage::Sessions, cx);
        });
        let (dialog, cx) = cx.add_window_view(PaletteDialog::new);
        cx.simulate_modifiers_change(gpui_kit::Modifiers { platform: true, ..Default::default() });
        dialog.update_in(cx, |p, w, cx| {
            assert_eq!(p.found.len(), MAX_SESSIONS);
            assert_eq!(p.hidden, 3);
            p.switch(w, cx);
            assert!(p.cycling);
            p.set_query("bbbbbb".into(), cx);
            assert_eq!(p.found.len(), 1);
            assert_eq!(p.hidden, 0);
            assert!(!p.cycling);
        });
        cx.simulate_modifiers_change(Default::default());
        assert!(store.read_with(cx, |s, _| s.palette_open));
    }

    #[gpui_kit::test]
    fn fichiers_session_uniquement_et_invalides_apres_reconnexion(cx: &mut TestAppContext) {
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::store::HarnessLink;
        const TASK: &str = "desk-1795942800000-abc123";
        let store = store(cx);
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_list_dir", Some(std::sync::Arc::new(|params, _| Box::pin(async move {
            assert_eq!(params["taskId"], TASK);
            Ok(serde_json::json!({"path":"", "entries":[{"name":"README.md","path":"README.md","kind":"file","ignored":false}],"truncated":false}))
        }))));
        cx.update(|cx| {
            gpui_kit_component_init(cx);
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        });
        store.update(cx, |s, cx| {
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec![TASK.into()];
            s.tasks.insert(TASK.into(), view(TASK));
            assert!(files_task(s).is_none(), "le dernier état Ready ne suffit pas hors connexion");
            s.connected = true;
            s.bash = true;
            assert!(files_task(s).is_none());
            assert!(visible_rows(s, 720., false).iter().any(|r| r.action == PaletteAction::EditorFiles));
            s.bash = false;
            assert_eq!(files_task(s), Some(TASK));
            s.open_palette(PalettePage::Files, cx);
        });
        let (dialog, cx) = cx.add_window_view(PaletteDialog::new);
        assert!(mock.calls_to("harness_list_dir").is_empty());
        dialog.update_in(cx, |p, _, cx| p.set_query("README".into(), cx));
        cx.run_until_parked();
        let action = dialog.update_in(cx, |p, _, _| {
            assert_eq!(p.found.len(), 1);
            assert_eq!(p.rows[0].label, "README.md");
            p.rows[0].action.clone()
        });
        store.update(cx, |s, cx| { s.epoch += 1; cx.notify(); });
        dialog.update_in(cx, |p, w, cx| {
            p.run(action, w, cx);
            assert!(p.found.is_empty());
            assert!(p.files.is_none());
        });
        assert!(mock.calls_to("harness_read_file").is_empty());
    }

    #[gpui_kit::test]
    fn les_fichiers_de_lediteur_changent_de_mode_uniquement_a_la_validation(cx: &mut TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        use gpui_kit::test::TestWindowExt as _;
        use inser_ui::actions::{OpenFile, SwitchToEditor};
        use inser_ui::mode::AppMode;
        use inser_ui::workspace::{FileKey, Folder, FolderStatus, WorkspaceHandle};
        use inser_workbench::palette::file_index::{FileIndexHandle, FileList};
        let opened = Rc::new(RefCell::new(Vec::new()));
        let log = opened.clone();
        let (window, store) = agents_window_with(cx, |cx| {
            WorkspaceHandle::init(cx);
            inser_workbench::init(cx);
            WorkspaceHandle::get(cx).update(cx, |workspace, _| {
                workspace.folders.push(Folder {
                    id: 1, root: FileKey::local("/exemple"), name: "exemple".into(),
                    status: FolderStatus::Mounted, remote: None, error: None,
                });
            });
            FileIndexHandle::get(cx).update(cx, |index, _| {
                let slot = index.slots.entry(1).or_default();
                slot.watched = true;
                slot.index = Some(Rc::new(FileList {
                    folder_id: 1, machine: "local".into(), root: "/exemple".into(), files: vec!["README.md".into()], truncated: false,
                }));
            });
            cx.on_action(|_: &SwitchToEditor, cx| AppMode::set_agents(cx, false));
            cx.on_action(move |a: &OpenFile, cx| log.borrow_mut().push((AppMode::is_agents(cx), a.file.clone())));
        });
        cx.update_window(window, |_, w, _| w.activate_window()).unwrap();
        cx.run_until_parked();
        for end in ["escape", "enter"] {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(AppMode::is_agents(cx));
                w.press(&key("ctrl-k"), cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(store.read(cx).palette_open);
                w.press(&key("ctrl-p"), cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(!store.read(cx).palette_open);
                assert!(w.context_stack().iter().any(|c| c.contains("InserPalette")));
                w.press(end, cx);
            }).unwrap();
            cx.run_until_parked();
        }
        assert_eq!(opened.borrow().as_slice(), [(false, FileKey::local("/exemple/README.md"))]);
    }

    #[gpui_kit::test]
    fn la_confirmation_de_suppression_garde_le_clavier(cx: &mut TestAppContext) {
        use crate::dialogs::{Dialog, Dialogs};
        use gpui_kit::test::TestWindowExt as _;
        let (window, store) = agents_window(cx);
        let dialogs = cx.update(Dialogs::global);
        store.update(cx, |s, cx| {
            s.tasks.insert(A.into(), view(A));
            s.tasks.insert(B.into(), view(B));
            s.open_session(A, false, cx);
        });
        for dialog in [Dialog::Delete(A.into()), Dialog::DeleteSessions { ids: vec![A.into(), B.into()], project: None }] {
            dialogs.update(cx, |d, cx| d.show(dialog.clone(), cx));
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.context_stack().iter().any(|c| c.contains("AgentsOverlay")));
                for shortcut in ["ctrl-.", "ctrl-n", "ctrl-p", "ctrl-shift-k"] {
                    w.press(&key(shortcut), cx);
                    assert_eq!(dialogs.read(cx).open.as_ref(), Some(&dialog));
                    assert_eq!(store.read(cx).shown_panes(), [A]);
                    assert!(!store.read(cx).palette_open);
                }
                w.press("escape", cx);
            }).unwrap();
            cx.run_until_parked();
            assert!(dialogs.read_with(cx, |d, _| d.open.is_none()));
        }
    }

    #[gpui_kit::test]
    fn les_menus_et_la_confirmation_gardent_les_raccourcis_du_fil(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let (window, store) = agents_window(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let field = w.focused(cx).expect("brouillon");
            w.click("quick-start-mode", cx);
            w.press(&key("ctrl-k"), cx);
            assert!(!store.read(cx).palette_open);
            w.press("tab", cx);
            assert!(field.is_focused(w));
            w.input("/goal Vérifier la lisibilité", cx);
            w.press("enter", cx);
            assert_eq!(w.find("goal-cancel").focused(), Some(true));
            w.press(&key("ctrl-k"), cx);
            w.press(&key("ctrl-alt-b"), cx);
            w.press(&key("ctrl-,"), cx);
            assert!(!store.read(cx).palette_open);
            assert!(!store.read(cx).context_open);
            assert_eq!(store.read(cx).view, View::Sessions);
            w.press("enter", cx);
            assert!(field.is_focused(w));
            w.press(&key("ctrl-alt-b"), cx);
            assert!(store.read(cx).context_open);
        }).unwrap();
    }

    #[gpui_kit::test]
    fn la_palette_suspend_les_mentions_et_les_raccourcis_du_fil(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};

        let (window, store) = agents_window(cx);
        let plan = r#"Name("quick-start-mentions")-c:plan"#;
        let field = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let field = w.focused(cx).expect("brouillon");
            w.input("/pl", cx);
            assert!(w.try_find(plan).is_some());
            w.press(&key("ctrl-k"), cx);
            assert!(store.read(cx).palette_open);
            field
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(plan).is_none());
            w.press(&key("ctrl-alt-b"), cx);
            assert!(!store.read(cx).context_open);
            w.press("down", cx);
            assert_eq!(w.find(("agents-palette-row", 1usize)).selected(), Some(true));
            w.input("aucunrésultatzzz", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("agents-palette-empty").is_some());
            w.press("enter", cx);
            assert!(store.read(cx).palette_open);
            w.press("escape", cx);
            assert!(field.is_focused(w));
            w.click(plan, cx);
            assert!(field.is_focused(w));
            assert_eq!(w.find("quick-start-mode").label(), Some("Plan"));
            assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "");
        }).unwrap();
    }
}
