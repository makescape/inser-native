//! Volets de session. Les fils sont montés par tâche, les compositeurs de nouvelle
//! session par clé de rédaction, indépendamment de leur ordre à l'écran.

use inser_ui::control::{Control, ControlStyle as _};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, DismissEvent, Entity, FocusHandle, Focusable as _, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, ClickEvent, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, point, px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::derive::{DisplayState, display_state, is_loose, project_folder, repo_name, shown_project, shown_title};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::harness::TaskState;
use inser_agents::persist::imports::{NewDraftRefusal, excerpt_to_new_draft};
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_agents::review::panel::SessionPanel;
use inser_agents::session_list::MenuAction;
use inser_agents::store::{AgentsStore, DraftSlot, HarnessLink, Layout, MAX_PANES, link_waiting, listed_tasks};
use inser_agents::thread::notices::engine_name;
use inser_agents_ui::theme::{CONTENT_MAX_REM, ThreadTheme};
use inser_agents_ui::thread::composer::PICKER_SKELETON;
use inser_agents_ui::thread::{ThreadView, view::FindVisibilityChanged};
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_agents_ui::widgets::resize_handle::{ResizeHandle, Side};
use inser_agents_ui::widgets::status::session_status;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, focus_ring, skeleton};
use inser_ui::typography::{self, Typography as _};
use inser_ui::metrics::GAP;
use inser_ui::window_chrome::drag_region;
use inser_workbench::{Menu, MenuItem, MenuPlacement, menu_popup};

use crate::harness_diagnostic::{HarnessDiagnostic, diagnostic_panel, show_diagnostic};
use inser_agents::harness::diagnostic::HarnessDiagnosticModel;
use crate::pane_layout::{PaneLayout, SWITCHER};
use crate::quick_start::QuickStart;
use crate::dialogs::{Dialog, show_dialog};
use crate::session_menu::{MenuRelease, RunAction, title_items};
use crate::session_windows::drag;
use crate::session_panel::{SessionPanelView, layout::Canvas};
use crate::view::SPLIT_MIN_WIDTH;

/// US31 · T157 : la comparaison des preuves d'un groupe, par-dessus les volets.
pub mod evidence;
/// US06 · T029 : le brouillon d'une variante prête, ouvert seul dans un emplacement libre.
#[cfg(test)]
mod variant_tests;

pub(crate) const HEADER: f32 = 38.;

/// La hauteur de l'en-tête d'un volet. Studio lui donne celle de la barre de titre qu'il prolonge.
pub(crate) fn header(cx: &App) -> f32 {
    if inser_ui::appearance::studio(cx) { inser_ui::metrics::TITLE_BAR } else { HEADER }
}

/// Ce que lance une entrée du menu du titre.
type StoreAction = Box<dyn Fn(&mut AgentsStore, &mut Context<AgentsStore>)>;

struct Renaming {
    id: String,
    input: Entity<InputState>,
    _events: Subscription,
}

/// Le projet affiché dans l'en-tête d'un volet ; la puce du compositeur nomme son worktree.
pub fn pane_place(task_id: &str, repo: Option<&str>) -> String {
    match repo {
        None => "?".into(),
        Some(repo) if is_loose(task_id, repo) => tr("No project", "Sans projet").into(),
        Some(repo) => shown_project(&repo_name(&project_folder(repo))),
    }
}

/// Une archive rouverte reste absente de la liste, mais son volet suit toujours le moteur.
fn pane_state(s: &AgentsStore, id: &str) -> DisplayState {
    s.tasks.get(id).map_or(DisplayState::Closed, |task| display_state(task.state, s.waiting(id)))
}

/// Le profil restaure les volets avant que le harness rende ses tâches.
fn pending_session(s: &AgentsStore, id: &str) -> Option<&'static str> {
    (!s.tasks.contains_key(id) && !matches!(s.link, HarnessLink::Ready)).then(|| link_waiting(&s.link))
}

fn pane_title(s: &AgentsStore, id: &str) -> String {
    let title = s.title_of(id);
    if title == id && pending_session(s, id).is_some() {
        tr("Session", "Session").to_owned()
    } else {
        shown_title(&s.short_title_of(id))
    }
}

/// Même ensemble de candidats que `split_pane`, sans trier toutes les sessions au rendu.
fn has_other_session(s: &AgentsStore) -> bool {
    let shown = s.shown_panes();
    !shown.is_empty() && listed_tasks(&s.tasks, &s.catalog).any(|task| !s.is_detached(&task.task_id) && !shown.contains(&task.task_id))
}

/// US06 · T029 : les variantes dont ce volet ouvre le brouillon. Une variante n'est ouverte que si
/// sa source est passée sous ses yeux de « pas en copie » à « en copie », puis à « prête », à la
/// même époque du lien et pour le même profil : une vue remontée (reconnexion), un profil changé
/// ou une relecture au démarrage n'ouvrent rien. Chaque variante n'est traitée qu'une fois.
#[derive(Debug, Default)]
struct VariantWatch {
    epoch: u64,
    profile: String,
    /// Les sources en copie au dernier relevé.
    busy: BTreeSet<String>,
    /// Les sources dont la copie a commencé sous ce volet.
    pending: BTreeSet<String>,
    /// Les variantes déjà ouvertes ou refusées.
    handled: HashSet<String>,
}

impl VariantWatch {
    fn new(s: &AgentsStore) -> Self {
        let mut watch = Self::default();
        watch.reset(s);
        watch
    }

    /// Ce qui est déjà en copie à cet instant n'a pas commencé sous ce volet.
    fn reset(&mut self, s: &AgentsStore) {
        self.epoch = s.epoch;
        self.profile = s.draft_profile();
        self.busy = s.busy_variant_sources().into_iter().collect();
        self.pending.clear();
    }

    /// Les brouillons à ouvrir maintenant : (source, texte), une fois par variante.
    fn ready(&mut self, s: &AgentsStore) -> Vec<(String, String)> {
        if s.epoch != self.epoch || s.draft_profile() != self.profile {
            self.reset(s);
            return vec![];
        }
        let busy: BTreeSet<String> = s.busy_variant_sources().into_iter().collect();
        self.pending.extend(busy.difference(&self.busy).cloned());
        self.busy = busy;
        let mut ready = vec![];
        let (busy, handled) = (&self.busy, &mut self.handled);
        // Une copie incomplète, refusée ou masquée sort de l'attente ; sa reprise y revient.
        self.pending.retain(|source| {
            if busy.contains(source) {
                return true;
            }
            if let Some((variant_id, text)) = s.variant_draft(source)
                && handled.insert(variant_id)
            {
                ready.push((source.clone(), text));
            }
            false
        });
        ready
    }
}

struct PaneMenu {
    index: usize,
    menu: Entity<Menu>,
    _observe: Subscription,
    _receipt_owner: Rc<()>,
    _receipt: Option<gpui_kit::Task<()>>,
}

fn menu_copy(s: &AgentsStore, id: &str) -> (Option<bool>, bool) {
    use inser_agents::review::actions::release::{capability_obstacle, local_obstacles};
    let loading = matches!(s.changes.get(id), Some(inser_agents::store::ChangesSlot::Loading { .. }))
        && s.tasks.get(id).is_some_and(|task| matches!(task.state, TaskState::Closed | TaskState::Failed))
        && capability_obstacle(s).is_none() && local_obstacles(s, id).is_empty();
    (s.released_copy(id), loading)
}

pub struct SessionPanes {
    store: Entity<AgentsStore>,
    /// Les fils montés, par tâche ; ceux qui ne sont plus affichés partent.
    threads: HashMap<String, (Entity<ThreadView>, Subscription)>,
    /// Le focus de chaque volet (par tâche) : le clavier qui y entre le rend actif (`onFocus`).
    focus: HashMap<String, (FocusHandle, Subscription)>,
    drafts: HashMap<DraftSlot, Entity<QuickStart>>,
    focused_draft: Option<DraftSlot>,
    diagnostic: Entity<HarnessDiagnostic>,
    geometry: PaneLayout,
    narrowest: f32,
    panel: Entity<SessionPanelView>,
    /// Le menu « ⋯ » ouvert (Studio) et son volet. La place de chaque bouton est relevée à chaque
    /// rendu : le menu doit la connaître dès sa première image.
    more: Option<PaneMenu>,
    /// La session renommée depuis son titre.
    renaming: Option<Renaming>,
    more_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    variants: VariantWatch,
    _observe: [Subscription; 4],
}

impl SessionPanes {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let retry = HarnessDiagnosticModel::global(cx);
        let panel = SessionPanel::global(cx);
        let proofs = inser_agents::review::missions::proofs::ComparisonProofs::global(cx);
        let observe = [
            cx.observe(&store, |this, store, cx| {
                // Hors écran (Board, réglages, éditeur), le prochain rendu peut
                // tarder. Le fil transféré doit déjà avoir libéré ses abonnements.
                let s = store.read(cx);
                this.threads.retain(|id, _| !s.is_detached(id));
                this.focus.retain(|id, _| !s.is_detached(id));
                for (source, text) in this.variants.ready(s) {
                    this.open_variant_draft(&source, text, cx);
                }
                cx.notify();
            }),
            cx.observe(&retry, |_, _, cx| cx.notify()),
            cx.observe(&panel, |_, _, cx| cx.notify()),
            cx.observe(&proofs, |_, _, cx| cx.notify()),
        ];
        Self {
            variants: VariantWatch::new(store.read(cx)),
            store,
            geometry: PaneLayout::new(Layout::One, 1, window.viewport_size()),
            narrowest: window.viewport_size().width.into(),
            panel: cx.new(|cx| SessionPanelView::new(window, cx)),
            more: None,
            renaming: None,
            more_bounds: Rc::default(),
            threads: HashMap::new(),
            focus: HashMap::new(),
            drafts: HashMap::new(),
            focused_draft: None,
            diagnostic: cx.new(|cx| HarnessDiagnostic::new(window, cx)),
            _observe: observe,
        }
    }

    pub(crate) fn set_geometry(&mut self, geometry: PaneLayout, narrowest: f32, cx: &mut Context<Self>) {
        if self.geometry != geometry || self.narrowest != narrowest {
            self.geometry = geometry;
            self.narrowest = narrowest;
            cx.notify();
        }
    }

    /// US06 · T029 : le brouillon d'une variante prête s'ouvre seul, dans le premier emplacement de
    /// nouvelle session libre (ni rempli, ni en démarrage), avec le projet de la source ; aucun
    /// brouillon n'est remplacé, rien n'est démarré ni envoyé. Sans place : refus dit une fois, le
    /// texte reste dans le panneau de la variante (et sous sa clé de brouillon).
    fn open_variant_draft(&mut self, source: &str, text: String, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let starting = s.starting_draft_slots();
        let repo = s.tasks.get(source).filter(|t| !is_loose(source, &t.repo)).map(|t| t.repo.clone());
        let drafts = DraftsStore::global(cx);
        match excerpt_to_new_draft(&drafts, &starting, text, cx) {
            Ok(slot) => {
                // Seul un emplacement en démarrage est refusé, et ceux-là sont exclus ci-dessus.
                let opened = self.store.update(cx, |s, cx| s.open_draft(slot, repo, cx));
                debug_assert!(opened, "emplacement libre choisi hors des volets en démarrage");
            }
            Err(refusal) => {
                toast(cx, variant_open_refusal(refusal), Tone::Warning, ToastOptions::default());
            }
        }
    }

    pub(crate) fn session_panel(&self) -> Entity<SessionPanelView> {
        self.panel.clone()
    }

    /// Le clavier est dans la fiche ou sur son bouton, sans surface montrée (SP-A02).
    pub(crate) fn panel_contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.panel.read(cx).card_holds_focus(window, cx)
    }

    fn thread(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<ThreadView> {
        if let Some((view, _)) = self.threads.get(id) {
            return view.clone();
        }
        let view = crate::session_windows::mount_thread(id, window, cx);
        let find = cx.subscribe(&view, |_, _, _: &FindVisibilityChanged, cx| cx.notify());
        self.threads.insert(id.to_string(), (view.clone(), find));
        view
    }

    /// Résoudre la position au moment du focus : le volet peut avoir été déplacé.
    fn pane_focus(&mut self, key: &str, draft: Option<DraftSlot>, window: &mut Window, cx: &mut Context<Self>) -> FocusHandle {
        if let Some((handle, _)) = self.focus.get(key) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        let task = key.to_string();
        let sub = cx.on_focus_in(&handle, window, move |this, _, cx| {
            let s = this.store.read(cx);
            let index = match draft {
                Some(slot) => s.draft_index(slot),
                None => s.shown_panes().iter().position(|p| *p == task),
            };
            if let Some(index) = index {
                this.store.update(cx, |s, cx| s.focus_pane(index, cx));
            }
        });
        self.focus.insert(key.to_string(), (handle.clone(), sub));
        handle
    }

    fn quick_start(&mut self, slot: DraftSlot, canvas: Canvas, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = self.store.read(cx);
        let focus = self.focused_draft != Some(slot) && s.draft_slot(s.active_pane()) == Some(slot);
        let room = s.is_split().then(|| gpui_kit::size(px(canvas.width), px((canvas.height - header(cx)).max(0.))));
        if offered_engines(&s.engines).is_empty() {
            let waiting = (!matches!(s.link, HarnessLink::Ready)).then(|| link_waiting(&s.link));
            let lost = matches!(s.link, HarnessLink::Lost { .. });
            if show_diagnostic(cx) {
                return diagnostic_panel(&self.diagnostic, cx);
            }
            if let Some(label) = waiting {
                return connecting_panel(label, (!lost).then_some(Expected::Home(room)), window, cx);
            }
        }
        let quick = self.drafts.entry(slot).or_insert_with(|| cx.new(|cx| QuickStart::new(slot, window, cx)));
        quick.update(cx, |q, cx| {
            q.set_pane(room, cx);
            if focus {
                q.focus(window, cx);
            }
        });
        if focus {
            self.focused_draft = Some(slot);
        }
        quick.clone().into_any_element()
    }

    fn pane_switcher(&self, shown: &[String], active: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        div().flex().flex_none().min_w_0().gap(px(4.0)).children(s.pane_order().into_iter().map(|i| {
            let (title, color) = match shown.get(i) {
                Some(id) => (pane_title(s, id), session_status(pane_state(s, id), s.logs.get(id), &t).color),
                None => (tr("New session", "Nouvelle session").to_owned(), t.fg_muted),
            };
            let label = if i == active { tr("Active pane", "Volet actif") } else { tr("Show pane", "Afficher le volet") };
            Button::new(("compact-pane", i))
                .accessibility_label(format!("{label} · {title}"))
                .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .h(px(SWITCHER))
                .gap(px(7.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .text_color(t.fg_muted)
                .when(i == active, |d| d.bg(t.chrome_hover).text_color(t.fg))
                .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                .child(div().size(px(6.0)).flex_none().rounded_full().bg(color))
                .child(div().min_w_0().truncate().text_role(typography::BUTTON_SM, cx).child(inser_agents_ui::widgets::overflow_text("title", title)))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.store.update(cx, |s, cx| s.focus_pane(i, cx));
                    if let Some(id) = this.store.read(cx).panes.get(i).cloned() {
                        this.thread(&id, w, cx).update(cx, |view, cx| view.resume_input(w, cx));
                    } else if let Some(slot) = this.store.read(cx).draft_slot(i) && let Some(quick) = this.drafts.get(&slot) {
                        quick.update(cx, |q, cx| q.focus(w, cx));
                    }
                }))
        }))
    }

    /// Ce que range le menu du titre d'un volet (Studio) : la session, puis la disposition, l'ajout, la division et la
    /// fermeture de la tâche, que Classique montre en boutons.
    fn more_items(&self, index: usize, release: MenuRelease, cx: &Context<Self>) -> Vec<MenuItem> {
        let s = self.store.read(cx);
        let id = s.panes.get(index).filter(|_| s.draft_slot(index).is_none());
        let mut items = vec![];
        let mut action = |label: &'static str, icon: Lucide, run: StoreAction| {
            let store = self.store.clone();
            items.push(MenuItem::action(label, move |_, cx| store.update(cx, |s, cx| run(s, cx))).icon(icon));
        };
        if s.pane_count() < MAX_PANES {
            action(tr("Add pane", "Ajouter un volet"), Lucide::Plus, Box::new(|s, cx| s.add_pane(cx)));
        }
        if id.is_some() && (!s.is_split() || s.pane_count() == 2) && has_other_session(s) {
            let label = if s.is_split() { tr("Replace the other pane", "Remplacer l’autre volet") } else { tr("Split", "Diviser") };
            action(label, Lucide::Columns2, Box::new(move |s, cx| s.split_pane(index, cx)));
        }
        if s.retained_pane_count() > 1 {
            let (layouts, current) = crate::title_bar::layouts(s, self.geometry.height());
            items.push(MenuItem::Separator);
            items.push(MenuItem::Heading(tr("Pane layout", "Disposition des volets").into()));
            for (layout, label, icon) in layouts {
                let store = self.store.clone();
                items.push(
                    MenuItem::action(label, move |_, cx| store.update(cx, |s, cx| s.set_layout(layout, cx)))
                        .icon(if layout == current { Lucide::Check } else { icon }),
                );
            }
        }
        if let Some(id) = id.filter(|id| s.session_connected(id) && s.tasks.get(*id).is_some_and(|t| t.state != TaskState::Closed)) {
            let (store, id) = (self.store.clone(), id.clone());
            if !items.is_empty() {
                items.push(MenuItem::Separator);
            }
            items.push(
                MenuItem::action(tr("Close session", "Fermer la session"), move |_, cx| store.update(cx, |s, cx| s.close(&id, cx)).detach())
                    .icon(Lucide::Power),
            );
        }
        let Some(id) = s.panes.get(index).filter(|id| s.draft_slot(index).is_none() && s.tasks.contains_key(*id)) else { return items };
        let (weak, target, released) = (cx.weak_entity(), id.clone(), id.clone());
        let run: RunAction = Rc::new(move |action, window, cx| {
            weak.update(cx, |this, cx| this.run(action, target.clone(), window, cx)).ok();
        });
        let mut all = title_items(s, id, release, &run, move |_, cx| show_dialog(Dialog::ReleaseWorktree(released.clone()), cx));
        if !all.is_empty() && !items.is_empty() {
            all.push(MenuItem::Separator);
        }
        all.extend(items);
        all
    }

    fn toggle_more(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.more.take().is_some_and(|open| open.index == index) {
            cx.notify();
            return;
        }
        self.open_more(index, None, window, cx);
    }

    /// Une lecture des changements déjà en vol vérifie aussi le reçu. Laisser cette
    /// lecture finir sans demander un deuxième aperçu pour le même volet.
    fn open_more(&mut self, index: usize, release: Option<MenuRelease>, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let target = s.panes.get(index).filter(|_| s.draft_slot(index).is_none()).cloned();
        let epoch = s.epoch;
        let copy = target.as_deref().map(|id| menu_copy(s, id));
        let waiting = copy.is_some_and(|(_, loading)| loading);
        let owner = Rc::new(());
        let read = if release.is_none() && !waiting {
            target.as_deref().and_then(|id| MenuRelease::read(id, &owner, cx))
        } else {
            None
        };
        let status = if waiting || read.is_some() { MenuRelease::Pending } else { release.unwrap_or_default() };
        let items = self.more_items(index, status, cx);
        let menu = cx.new(|cx| Menu::new(tr("Pane actions", "Actions du volet"), items, window, cx));
        let source = menu.entity_id();
        cx.subscribe(&menu, |this, menu, _: &DismissEvent, cx| {
            if this.more.as_ref().is_some_and(|open| open.menu == menu) {
                this.more = None;
                cx.notify();
            }
        }).detach();
        let observe = cx.observe_in(&self.store, window, move |this, store, window, cx| {
            if this.more.as_ref().is_none_or(|open| open.menu.entity_id() != source) {
                return;
            }
            let s = store.read(cx);
            let current = s.panes.get(index).filter(|_| s.draft_slot(index).is_none());
            if epoch != s.epoch || current != target.as_ref() {
                this.more = None;
                cx.notify();
            } else if current.map(|id| menu_copy(s, id)) != copy {
                this.open_more(index, Some(MenuRelease::None), window, cx);
            }
        });
        let receipt = read.map(|read| cx.spawn_in(window, async move |this, cx| {
            let release = read.await;
            this.update_in(cx, |this, window, cx| {
                if this.more.as_ref().is_none_or(|open| open.menu.entity_id() != source) {
                    return;
                }
                if !matches!(release, MenuRelease::Changed) {
                    this.open_more(index, Some(release), window, cx);
                } else {
                    this.more = None;
                    cx.notify();
                }
            }).ok();
        }));
        self.more = Some(PaneMenu { index, menu, _observe: observe, _receipt_owner: owner, _receipt: receipt });
        cx.notify();
    }

    /// Le titre d'un volet Studio : le bouton du menu, posé dessous, avec son chevron au survol
    /// (l'en-tête de T3 Code). Un double-clic renomme la session.
    fn title_button(&self, index: usize, number: usize, id: Option<&str>, title: impl IntoElement, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        if let Some(renaming) = self.renaming.as_ref().filter(|r| Some(r.id.as_str()) == id) {
            return div()
                .id(SharedString::from(format!("pane-{index}-rename")))
                .flex_1()
                .min_w_0()
                .max_w(px(420.))
                .h(px(24.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .px(px(6.0))
                .bg(t.fills().field)
                .text_color(t.fg)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.end_rename(None, window, cx);
                    }
                }))
                .child(inser_ui::field::bare_input(&renaming.input, typography::TAB, cx).w_full())
                .test_support()
                .into_any_element();
        }
        let label = tr("Pane actions", "Actions du volet");
        let name = if self.store.read(cx).is_split() { tr_format!("{label} · Pane {number}", "{label} · Volet {number}") } else { label.to_owned() };
        let menu = self.more.as_ref().filter(|open| open.index == index).map(|open| open.menu.clone());
        let open = menu.is_some();
        let (bounds, at) = (self.more_bounds.clone(), self.more_bounds.borrow().get(&index).copied().unwrap_or_default());
        let group = SharedString::from(format!("pane-{index}-title-group"));
        let renamed = id.map(str::to_owned);
        div()
            .relative()
            .min_w_0()
            .child(gpui_kit::canvas(move |b, _, _| { bounds.borrow_mut().insert(index, b); }, |_, _, _, _| {}).absolute().inset_0())
            .child(
                Button::new(SharedString::from(format!("pane-{index}-more")))
                    .accessibility_label(name)
                    .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                    .group(group.clone())
                    .h(px(24.0))
                    .min_w_0()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        match &renamed {
                            Some(id) if e.click_count() == 2 => this.start_rename(id, window, cx),
                            _ => this.toggle_more(index, window, cx),
                        }
                    }))
                    .child(title)
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.fg_muted)
                            .when(!open, |d| d.opacity(0.).group_hover(group, |d| d.opacity(1.)))
                            .child(Icon::new(Lucide::ChevronDown).with_size(px(14.0))),
                    ),
            )
            .children(menu.map(|menu| menu_popup(menu, point(at.left(), at.bottom() + px(4.0)), MenuPlacement::At)))
            .into_any_element()
    }

    fn start_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.more = None;
        let title = self.store.read(cx).title_of(id);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        let events = cx.subscribe_in(&input, window, |this, input, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let value = input.read(cx).value().to_string();
                this.end_rename(Some(value), window, cx);
            }
        });
        self.renaming = Some(Renaming { id: id.to_owned(), input, _events: events });
        cx.notify();
    }

    /// Fin du renommage : le titre tapé (vide : celui du transcript), `None` si Échap. Une seule fin.
    fn end_rename(&mut self, value: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else { return };
        if let Some(title) = value
            && title != self.store.read(cx).title_of(&renaming.id)
        {
            self.store.update(cx, |s, cx| s.rename_session(&renaming.id, Some(&title), cx));
        }
        // Le focus revient au message, sauf s'il est déjà parti ailleurs (clic hors du champ).
        if renaming.input.read(cx).focus_handle(cx).is_focused(window)
            && let Some((thread, _)) = self.threads.get(&renaming.id)
        {
            thread.clone().update(cx, |view, cx| view.resume_input(window, cx));
        }
        cx.notify();
    }

    /// L'action choisie dans le menu du titre.
    fn run(&mut self, action: MenuAction, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !crate::session_menu::action_offered(self.store.read(cx), &action) {
            return;
        }
        match action {
            MenuAction::Rename => self.start_rename(&id, window, cx),
            MenuAction::Delete => show_dialog(Dialog::Delete(id), cx),
            shared => {
                crate::session_menu::run_shared(&shared, &[id], &self.store.clone(), window, cx);
            }
        }
    }

    fn pane(&mut self, id: Option<&str>, index: usize, mut canvas: Canvas, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let split = s.is_split();
        let active = split && !self.geometry.tabs() && index == s.active_pane();
        let slot = s.draft_slot(index);
        let can_add = s.pane_count() < MAX_PANES;
        let number = s.pane_order().iter().position(|&i| i == index).unwrap_or(index) + 1;
        let compact = canvas.width < 460.;
        let has_panel = id.is_some() && crate::view::panel_session(s) == id;
        let studio = inser_ui::appearance::studio(cx);
        // Barre de titre au-dessus de la barre latérale : les volets du haut déplacent la fenêtre,
        // et celui du coin droit porte le bouton du panneau de contexte.
        let joined = crate::view::bar_joined(s, window.viewport_size().width.into(), cx);
        let position = s.pane_order().iter().position(|&i| i == index).unwrap_or(index);
        let (at_top, at_corner) = self.geometry.at_top(position);
        let (handles_window, with_context) = (joined && at_top, joined && at_corner);
        let context_open = s.context_open;
        let with_trigger = has_panel && (context_open || joined);
        let task = id.and_then(|id| s.tasks.get(id));
        let movable = id.filter(|id| s.can_move_session(id));
        let drag_item = match id {
            Some(_) => movable.map(|id| drag::Item::Task { id: id.to_owned().into(), grip: Some(index) }),
            None => slot.map(|slot| drag::Item::Draft { slot, index }),
        };
        let split_available = task.is_some() && (!split || (s.pane_count() == 2 && !compact)) && has_other_session(s);
        let close_id = id.filter(|id| s.session_connected(id) && task.is_some_and(|t| t.state != TaskState::Closed));
        let engine = task.filter(|t| !t.engine.is_empty()).map(|task| {
            let name = s.engines.iter().find(|e| e.id == task.engine).map(|e| e.name.clone()).unwrap_or_else(|| engine_name(&task.engine));
            let label = tr_format!("Session engine · {name}", "Moteur de la session · {name}");
            div()
                .id(SharedString::from(format!("pane-{index}-engine")))
                .role(gpui_kit::Role::Image)
                .aria_label(label.clone())
                .flex_none()
                .child(provider_icon(&task.engine, 16.0, t.fg_soft, cx))
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
        });
        let waiting = id.and_then(|id| pending_session(s, id));
        let lost = matches!(s.link, HarnessLink::Lost { .. });
        let title = id.map_or_else(|| tr("New session", "Nouvelle session").to_owned(), |id| pane_title(s, id));
        // Le titre entier, quand l'en-tête en montre un provisoire, coupé.
        let full_title: Option<SharedString> = id.filter(|_| task.is_some()).map(|id| shown_title(&s.title_of(id))).filter(|full| *full != title).map(Into::into);
        let breadcrumb = id.filter(|_| waiting.is_none()).map(|id| {
            (session_status(pane_state(s, id), s.logs.get(id), &t), pane_place(id, task.map(|t| t.repo.as_str())))
        });
        let store = self.store.clone();
        let body = match (id, task, waiting) {
            (None, _, _) => self.quick_start(slot.expect("volet de rédaction"), canvas, window, cx),
            (Some(id), Some(_), _) => {
                let thread = self.thread(id, window, cx);
                let inset = if has_panel {
                    canvas.narrowest = self.narrowest;
                    self.panel.update(cx, |p, cx| p.place(id, canvas, &thread, cx))
                } else {
                    0.
                };
                thread.update(cx, |t, cx| {
                    t.set_lane_inset(inset, cx);
                    let room = split.then(|| gpui_kit::size(px(canvas.width - inset), px((canvas.height - header(cx)).max(0.))));
                    t.composer().update(cx, |c, cx| {
                        c.set_pane(room, cx);
                        c.set_gauge_in_header(studio, cx);
                    });
                });
                thread.into_any_element()
            }
            (Some(_), None, Some(label)) => {
                if show_diagnostic(cx) { diagnostic_panel(&self.diagnostic, cx) } else { connecting_panel(label, (!lost).then_some(Expected::Thread), window, cx) }
            }
            (Some(_), None, None) => div()
                .id("pane-missing")
                .role(gpui_kit::Role::Label)
                .aria_label(tr("Session not found in this harness.", "Session introuvable dans ce harness."))
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(t.fg_faint)
                .child(tr("Session not found in this harness.", "Session introuvable dans ce harness."))
                .into_any_element(),
        };
        let gauge = id.filter(|_| studio).and_then(|id| self.threads.get(id)).map(|(thread, _)| thread.read(cx).composer().read(cx).context_gauge().clone());
        let header_space = if has_panel { self.panel.read(cx).header_space() } else { 0. };
        let button = |key: &'static str, icon: Lucide, label: &'static str, run: Box<dyn Fn(&mut App)>| {
            Button::new(SharedString::from(format!("pane-{index}-{key}")))
                .accessibility_label(if split {
                    tr_format!("{label} · Pane {number}", "{label} · Volet {number}")
                } else {
                    label.to_owned()
                })
                .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                .size(px(24.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .text_color(t.fg_muted)
                .cursor_pointer()
                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    run(cx);
                })
                .child(Icon::new(icon).with_size(px(if studio { 14.0 } else if key == "add" { 16.0 } else { 13.0 })))
        };
        let add_store = store.clone();
        let add = || button(
            "add",
            Lucide::Plus,
            tr("Add pane", "Ajouter un volet"),
            Box::new(move |cx| add_store.update(cx, |s, cx| s.add_pane(cx))),
        );
        if !split && id.is_none() {
            let commands = if joined {
                div().absolute().top_0().left_0().right_0().h(px(header(cx))).flex().items_center().gap(px(1.)).pr(px(8.))
                    .child(drag_region("pane-draft-drag"))
                    .child(add())
                    .child(crate::title_bar::context_trigger(&self.store, context_open, cx))
            } else {
                div().absolute().top(px(8.)).right(px(9.)).child(add())
            };
            return div().relative().flex().flex_1().min_w_0().h_full()
                .child(body)
                .child(commands)
                .into_any_element();
        }
        let title: SharedString = title.into();
        // Studio : le titre suffit à glisser un volet seul. La poignée n'apparaît qu'à plusieurs.
        let handle = drag_item.filter(|_| split || !studio).map(|item| {
            let swap = store.clone();
            let label = tr("Drag to move pane", "Glisser pour déplacer le volet");
            let grip = Button::new(SharedString::from(format!("pane-{index}-move")))
                .accessibility_label(label)
                .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                .tab_stop(split)
                .flex_none()
                .control_square(Control::MD, (28., 6.), cx)
                .cursor_grab()
                .text_color(t.fg_muted)
                .hover(move |d| d.text_color(t.fg))
                .on_click(move |e, _, cx| {
                    // Au clavier, Entrée ou Espace échange avec le volet suivant.
                    if matches!(e, ClickEvent::Keyboard(_)) && split {
                        cx.stop_propagation();
                        swap.update(cx, |s, cx| s.swap_panes(cx));
                    }
                })
                .child(Icon::new(Lucide::GripVertical).with_size(px(12.)));
            drag::draggable(grip, item, None, window)
        });
        let (close_task, split_store, close_store) = (store.clone(), store.clone(), store.clone());
        let focus = self.pane_focus(id.unwrap_or_else(|| slot.expect("volet de rédaction").key()), slot, window, cx);
        let mut commands: Vec<AnyElement> = vec![];
        if let Some(id) = close_id.filter(|_| !studio) {
            let task_id = id.to_owned();
            commands.push(button(
                "close-task",
                Lucide::Power,
                tr("Close session", "Fermer la session"),
                Box::new(move |cx| close_task.update(cx, |s, cx| s.close(&task_id, cx)).detach()),
            ).into_any_element());
        }
        if split_available && !studio {
            commands.push(button(
                "split",
                Lucide::Columns2,
                if split { tr("Replace the other pane", "Remplacer l’autre volet") } else { tr("Split", "Diviser") },
                Box::new(move |cx| split_store.update(cx, |s, cx| s.split_pane(index, cx))),
            ).into_any_element());
        }
        // Mesurée par `place` plus haut dans ce rendu : la mesure exclut les fils masqués.
        if with_trigger && crate::view::session_available(self.store.read(cx), cx) {
            commands.push(crate::title_bar::session_trigger(crate::view::session_shown(self.store.read(cx), cx), cx).into_any_element());
        }
        if with_context {
            commands.push(crate::title_bar::context_trigger(&self.store, context_open, cx).into_any_element());
        }
        if split {
            commands.push(button(
                "close",
                Lucide::X,
                tr("Close pane", "Fermer le volet"),
                Box::new(move |cx| close_store.update(cx, |s, cx| s.close_pane(index, cx))),
            ).into_any_element());
        }
        if can_add && !studio {
            commands.push(add().into_any_element());
        }
        div()
            .id(SharedString::from(format!("pane-{index}")))
            .test_support()
            // Le volet groupe ses boutons (les mêmes dans chaque volet) sous le titre de sa session.
            .role(gpui_kit::Role::Group)
            .aria_label(title.clone())
            .track_focus(&focus)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .rounded(px(10.0))
            .border_1()
            .border_color(if active { t.accent_line } else { t.hairline })
            .bg(t.thread)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| store.update(cx, |s, cx| s.focus_pane(index, cx)))
            .child(
                div()
                    .h(px(header(cx)))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(if compact { 4. } else { 8. }))
                    .pl(px(if handle.is_some() { 4. } else { 12. }))
                    .pr(px(8.0 + header_space))
                    .text_role(typography::TAB, cx)
                    .text_color(t.fg_muted)
                    .children(handle)
                    .map(|d| {
                        let Some((meta, place)) = breadcrumb else {
                            return d.child(Icon::new(Lucide::SquarePen).with_size(px(14.0)));
                        };
                        d.child({
                            let with_engine = engine.is_some();
                            let dot = div()
                                .id(SharedString::from(format!("pane-{index}-dot")))
                                // La pastille n'a pas de texte : son nom est l'état que dit son info-bulle.
                                .role(gpui_kit::Role::Image)
                                .aria_label(meta.label)
                                .size(px(7.0))
                                .flex_none()
                                .rounded_full()
                                .bg(meta.color)
                                .tooltip(move |w, cx| inser_ui::primitives::tooltip(meta.label, w, cx));
                            div().relative().flex_none().children(engine)
                                .when(with_engine, |d| d.size(px(18.0)))
                                .child(dot.when(with_engine, |d| {
                                    d.absolute().bottom_0().right_0().size(px(9.0)).border_1().border_color(t.thread)
                                }))
                        })
                        .when(!compact, |d| d.child(
                            div()
                                .id(SharedString::from(format!("pane-{index}-project")))
                                .min_w_0()
                                // Studio : le titre cède d'abord, un projet court se lit en entier.
                                .when(studio, |d| d.flex_none())
                                .max_w(gpui_kit::relative(0.35))
                                .truncate()
                                .child(inser_agents_ui::widgets::overflow_text("project", place)),
                        )
                        .child(div().text_color(t.fg_faint).child(if studio { "/" } else { "›" })))
                    })
                    .child({
                        // Menu du titre ouvert, l'infobulle se tait : elle le recouvrirait.
                        let menu_open = self.more.as_ref().is_some_and(|open| open.index == index);
                        let heading = div()
                            .id(SharedString::from(format!("pane-{index}-title")))
                            .role(gpui_kit::Role::Heading)
                            .aria_label(title.clone())
                            .when_some(movable, |d, id| {
                                crate::session_windows::drag::source(d.when(!studio, |d| d.cursor_grab()), id.to_owned(), title.to_string(), window)
                            })
                            .min_w_0()
                            .truncate()
                            .text_color(t.fg)
                            .map(|d| match full_title {
                                _ if menu_open => d.child(title),
                                Some(full) => d.child(title).tooltip(move |w, cx| inser_ui::primitives::tooltip(full.clone(), w, cx)),
                                None => d.child(inser_agents_ui::widgets::overflow_text("title", title)),
                            })
                            .test_support();
                        if studio { self.title_button(index, number, id, heading, cx) } else { heading.into_any_element() }
                    })
                    .map(|d| if handles_window { d.child(drag_region("pane-drag").min_w(px(12.))) } else { d.child(div().flex_1()) })
                    .when(active && !compact, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(t.accent_line)
                                .px(px(5.0))
                                .text_role(typography::BADGE.size(typography::size::XXS), cx)
                                .text_color(t.accent)
                                .child(tr("active", "actif")),
                        )
                    })
                    // Le pourcentage reste entier : c'est le titre qui cède la place.
                    .children(gauge.map(|gauge| div().flex_none().child(gauge)))
                    .when(!commands.is_empty(), |d| {
                        // Studio serre ses boutons ; Classique garde l'écart de l'en-tête.
                        d.child(div().flex().flex_none().items_center().gap(px(if studio { 1. } else if compact { 4. } else { 8. })).children(commands))
                    }),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().child(body))
            .when(has_panel, |d| d.child(self.panel.clone()))
            .into_any_element()
    }
}

impl Render for SessionPanes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Retour à Classique, ou volet parti, menu ouvert : il n'a plus de bouton.
        if !inser_ui::appearance::studio(cx) || self.more.as_ref().is_some_and(|menu| menu.index >= self.store.read(cx).pane_count()) {
            self.more = None;
        }
        let s = self.store.read(cx);
        let (shown, active, order) = (s.shown_panes(), s.active_pane(), s.pane_order());
        self.threads.retain(|id, _| shown.contains(id));
        self.focus.retain(|key, _| shown.contains(key) || self.drafts.keys().any(|slot| slot.key() == key));
        // Une réponse tardive doit retrouver le bon compositeur et ses options.
        self.drafts.retain(|&slot, q| s.keeps_draft(slot) || q.read(cx).launch_pending());
        if s.draft_slot(active).is_none() {
            self.focused_draft = None;
        }
        if self.renaming.as_ref().is_some_and(|r| !shown.contains(&r.id)) {
            self.renaming = None;
        }
        let split = s.is_split();
        // Les volets restent en mémoire, mais les boutons masqués par le tableau
        // ne doivent recevoir ni le focus ni les actions du lecteur d’écran.
        if let Some(board) = evidence::overlay(cx) {
            // SP-A02 : sous le tableau, la colonne de la fiche n'est plus mesurée.
            self.panel.update(cx, |p, cx| p.vacate(None, None, cx));
            return div().relative().flex_1().min_w_0().h_full().child(board).into_any_element();
        }
        let geometry = self.geometry;
        if geometry.tabs() && split {
            let pane = self.pane(shown.get(active).map(String::as_str), active, geometry.canvas(0), window, cx);
            let switcher = self.pane_switcher(&shown, active, cx);
            return div()
                .relative().flex().flex_col().flex_1().min_w_0().h_full().gap(px(GAP))
                .child(switcher)
                .child(pane)
                .into_any_element();
        }
        let panes = order.into_iter().enumerate().map(|(position, i)| {
            let rect = geometry.rect(position);
            div()
                .absolute()
                .left(rect.origin.x)
                .top(rect.origin.y)
                .w(rect.size.width)
                .h(rect.size.height)
                .flex()
                .child(self.pane(shown.get(i).map(String::as_str), i, geometry.canvas(position), window, cx))
        });
        let panes: Vec<_> = panes.collect();
        div().relative().flex_1().min_w_0().h_full().children(panes)
            .when_some(geometry.column_widths(), |d, (left, available)| {
                let store = self.store.clone();
                let reset = self.store.clone();
                d.child(
                    div().absolute().left(px(left)).top(px(0.)).w(px(GAP)).h_full().child(
                        ResizeHandle::new(
                            "session-columns-handle",
                            tr("Resize session columns", "Redimensionner les colonnes de sessions"),
                            Side::Left,
                            left,
                            SPLIT_MIN_WIDTH,
                            available - SPLIT_MIN_WIDTH,
                            available * 0.5,
                            move |width, _, cx| {
                                let ratio = f64::from(width) / f64::from(available);
                                store.update(cx, |s, cx| s.set_pane_left_ratio(Some(ratio), cx));
                            },
                        )
                        .on_reset(move |_, cx| reset.update(cx, |s, cx| s.set_pane_left_ratio(None, cx))),
                    ),
                )
            })
            .into_any_element()
    }
}

/// Le brouillon d'une variante prête n'a pas pu s'ouvrir : pourquoi, et ce qui reste.
fn variant_open_refusal(refusal: NewDraftRefusal) -> String {
    match refusal {
        NewDraftRefusal::Storage => tr(
            "The draft could not be saved. Its text stays in the variant panel. Check local storage and try again.",
            "Impossible d’enregistrer le brouillon. Son texte reste dans le panneau de la variante. Vérifie le stockage et réessaie.",
        ),
        NewDraftRefusal::NoFreeDraft => tr(
            "The variant’s draft is ready, but all drafts are in use: send or clear a draft. Its text stays in the variant panel; nothing was sent.",
            "Le brouillon de la variante est prêt, mais tous les brouillons sont occupés : envoie ou vide un brouillon. Son texte reste dans le panneau de la variante ; rien n’est parti.",
        ),
        NewDraftRefusal::NotLoaded => tr(
            "The variant’s draft is ready, but drafts are still loading. Its text stays in the variant panel; nothing was sent.",
            "Le brouillon de la variante est prêt, mais les brouillons se chargent encore. Son texte reste dans le panneau de la variante ; rien n’est parti.",
        ),
        NewDraftRefusal::Empty => tr(
            "The variant’s draft is empty: nothing was opened or sent.",
            "Le brouillon de la variante est vide : rien n’a été ouvert ni envoyé.",
        ),
    }
    .to_owned()
}

/// Ce qu'attend un volet pendant la connexion.
#[derive(Clone, Copy)]
enum Expected {
    /// L'accueil : son invite et son compositeur au centre, dans un volet de cette taille
    /// (`None` : la fenêtre).
    Home(Option<gpui_kit::Size<gpui_kit::Pixels>>),
    /// Une session : un message, une réponse, le compositeur en bas.
    Thread,
}

/// La connexion au harness : le squelette de ce qui vient, aux mêmes places. Son nom accessible dit
/// l'attente. Un lien perdu n'attend plus rien : il se dit en toutes lettres.
fn connecting_panel(label: &'static str, expected: Option<Expected>, window: &Window, cx: &App) -> AnyElement {
    let (t, th) = (*cx.tokens(), ThreadTheme::get(cx));
    let bar = |id: &'static str, width: f32| skeleton(id, div().h(px(12.0)).w(gpui_kit::relative(width)), cx);
    let panel = div()
        .id("agents-connecting")
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(label)
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .justify_center()
        .overflow_hidden()
        .rounded(px(10.0))
        .bg(t.thread);
    let Some(expected) = expected else {
        return panel.items_center().text_role(typography::LABEL, cx).text_color(t.fg_muted).child(label).into_any_element();
    };
    // Les mesures du compositeur vide : ses marges, ses lignes, sa barre de commandes.
    let (inset_x, inset_top, inset_bottom) = th.composer_inset();
    let line = |i| div().flex().items_center().child("\u{a0}").when(i == 0, |d| d.child(bar("connecting-field", 0.3)));
    let composer = div()
        .id("connecting-composer")
        .test_support()
        .flex_none()
        .rounded(th.composer_radius())
        .border_1()
        .border_color(th.composer_outline)
        .bg(th.composer_glass)
        .p(px(1.0))
        .child(
            div()
                .px(px(inset_x))
                .pt(px(inset_top + 8.0))
                .pb(px(inset_bottom + 8.0))
                .text_role(typography::composer(cx), cx)
                .children((0..th.composer_rows()).map(line)),
        )
        .child(
            div()
                .px(px(8.0))
                .pb(px(8.0))
                .child(div().h(th.composer_action()).flex().items_center().justify_end().child(skeleton("connecting-model", div().h(px(14.0)).w(px(PICKER_SKELETON)), cx))),
        );
    let column = div().w_full().max_w(th.rem(CONTENT_MAX_REM)).min_h_0().flex().flex_col();
    let column = match expected {
        Expected::Home(pane) => return crate::quick_start::start_page(panel, pane, window, cx)
            .child(
                column
                    .mx_auto()
                    .flex_none()
                    // La ligne qui dit où l'agent travaille, puis sous la saisie le projet et le mode.
                    .child(
                        div().mb(px(10.0)).px(px(4.0)).flex().items_center().text_size(typography::scaled(typography::size::XS, cx))
                            .child("\u{a0}")
                            .child(bar("connecting-place", 0.4)),
                    )
                    .child(composer)
                    .child(div().pt(px(6.0)).pb(px(8.0)).px(px(4.0)).child(div().h(px(24.0)).flex().items_center().child(bar("connecting-choices", 0.25)))),
            )
            .child(div().flex_1())
            .into_any_element(),
        Expected::Thread => column
            .child(div().flex().flex_none().justify_end().child(skeleton("connecting-ask", div().h(px(40.0)).w(gpui_kit::relative(0.5)), cx)))
            .child(
                div()
                    .mt(px(36.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(bar("connecting-1", 0.92))
                    .child(bar("connecting-2", 0.84))
                    .child(bar("connecting-3", 0.6)),
            )
            .child(div().flex_1())
            .child(composer),
    };
    panel.px(px(18.0)).pt(px(28.0)).pb(px(12.0)).child(column).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::TaskView;

    #[gpui_kit::test]
    fn dev_ins_229_menu_du_titre_ouvert_pendant_la_lecture_du_recu(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::{Placement, release::{PREVIEW_METHOD, RELEASE_METHOD}};
        use inser_agents::store::ChangesSlot;
        use crate::view::panel_tests::{Fixture, FIRST};
        let app = Fixture::new(cx, 1296., 838.);
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = inser_ui::tokens::Template::Studio));
        app.store.update(cx, |s, cx| {
            let ids: Vec<_> = s.tasks.keys().cloned().collect();
            s.unsettle_sessions(&ids, cx);
            s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD, "harness_journal"].into_iter().map(String::from).collect());
            s.session_protocols.worktree_release_protocol = Some(inser_agents::review::actions::release::RELEASE_PROTOCOL);
            s.meta.entry(FIRST.into()).or_default().placement = Some(Placement::Worktree);
            s.tasks.get_mut(FIRST).unwrap().state = TaskState::Closed;
            s.changes.insert(FIRST.into(), ChangesSlot::Loading { data: None });
            cx.notify();
        });
        app.settle(cx);
        let row = cx.update_window(app.window, |_, w, cx| {
            w.click("pane-0-more", cx);
            w.render_frame(cx);
            let line = (0..24).map(|i| format!("menu-top-{i}")).find(|key| w.try_find(key.clone())
                .is_some_and(|e| e.label() == Some("Checking worktree…"))).unwrap();
            app.store.update(cx, |s, cx| {
                let origin = s.tasks[FIRST].repo.clone();
                s.changes.insert(FIRST.into(), ChangesSlot::Released { origin, path: "/exemple/copie".into(), remade: true, managed: None });
                cx.notify();
            });
            line
        }).unwrap();
        app.settle(cx);
        cx.update_window(app.window, |_, w, _| {
            assert_eq!(w.find(row).label(), Some("Worktree freed"));
        }).unwrap();
        assert!(app.mock.calls_to(RELEASE_METHOD).is_empty());
    }

    fn task(id: &str, state: TaskState) -> TaskView {
        serde_json::from_value(serde_json::json!({
            "taskId": id, "repo": "/r", "engine": "codex", "state": state
        })).expect("tâche")
    }

    #[test]
    fn un_volet_restaure_attend_la_liste_avant_de_signaler_une_absence() {
        let mut s = AgentsStore::empty();
        let id = "desk-123-session";
        s.link = HarnessLink::Connecting { attempt: 1 };
        assert_eq!(pending_session(&s, id), Some(link_waiting(&s.link)));
        assert_eq!(pane_title(&s, id), "Session");
        s.catalog.entry(id.into()).or_default().title = Some("Travail".into());
        assert_eq!(pane_title(&s, id), "Travail");
        s.link = HarnessLink::Lost { reason: "offline".into(), attempts: Some(2) };
        assert_eq!(pending_session(&s, id), Some(link_waiting(&s.link)));
        s.link = HarnessLink::Ready;
        assert_eq!(pending_session(&s, id), None);
        s.tasks.insert(id.into(), task(id, TaskState::Idle));
        s.link = HarnessLink::Connecting { attempt: 2 };
        assert_eq!(pending_session(&s, id), None, "une tâche déjà lue reste consultable");
    }

    #[test]
    fn etat_d_une_archive_rouverte() {
        let mut s = AgentsStore::empty();
        s.catalog.entry("a".into()).or_default().archived = Some(1);
        s.tasks.insert("a".into(), task("a", TaskState::Running));
        assert!(s.display_states().is_empty());
        assert_eq!(pane_state(&s, "a"), DisplayState::Working);
        s.tasks.insert("a".into(), task("a", TaskState::Failed));
        assert_eq!(pane_state(&s, "a"), DisplayState::Failed);
    }

    #[test]
    fn remplacement_seulement_si_une_autre_session_est_disponible() {
        let mut s = AgentsStore::empty();
        s.tasks.insert("a".into(), task("a", TaskState::Idle));
        assert!(!has_other_session(&s));
        s.panes.push("a".into());
        assert!(!has_other_session(&s));
        s.tasks.insert("b".into(), task("b", TaskState::Idle));
        s.catalog.entry("b".into()).or_default().archived = Some(1);
        s.tasks.insert("c".into(), task("c", TaskState::Running));
        s.catalog.entry("c".into()).or_default().side = Some("a".into());
        assert!(!has_other_session(&s));
        s.tasks.insert("d".into(), task("d", TaskState::Closed));
        assert!(has_other_session(&s));
        s.layout = Layout::Cols;
        s.panes.push("d".into());
        assert!(!has_other_session(&s));
        s.layout = Layout::One;
        assert!(has_other_session(&s));
    }

    #[test]
    fn le_projet_du_volet() {
        assert_eq!(pane_place("desk-abc", None), "?");
        assert_eq!(pane_place("desk-abc", Some("C:/dev/inser")), repo_name("C:/dev/inser"));
        assert_eq!(pane_place("desk-abc", Some("C:/dev/inser.worktrees/essai")), "inser");
    }
}
