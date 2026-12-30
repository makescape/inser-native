//! Navigation des réglages (`settings/SettingsNav.tsx`), dans la barre latérale du mode Agents à
//! la place de son contenu habituel (lot 5, AC-5.3) : retour à l'app, champ « Rechercher un
//! réglage », puis la table des pages (`NAV_PAGES`) en trois groupes sous de petits intertitres :
//! Compte, Sessions, Application. La recherche (sans accents ni casse, titre et description,
//! moteurs par leur nom) masque les groupes vides ; Entrée ouvre la première page trouvée.
//! Clavier : ↑/↓ passent d'un item à l'autre, champ compris (et ouvrent sa page), ←/→ replient
//! ou déplient les moteurs ; Échap (champ vide) et Alt+← reviennent en arrière comme dans le panneau.

use crate::pages::engines::maintenance_engines;
use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyBinding, KeyDownEvent, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, actions, div, px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::harness::EngineDescriptor;
use inser_agents::settings::page_models::{NavItem, nav_empty, nav_items, nav_step};
use inser_agents::settings::pages::{
    NamedPage, NavGroupId, NavIcon, NavSection, SettingsPage, filter_nav_offered, first_found, is_engine_page,
    preview_engine_search, resolve_settings_page,
};
use inser_agents::settings::setup::engine_status;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_agents_ui::widgets::settings_ui::{dot, focusable, keyed_focus};
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};


actions!(agents_settings_nav, [NavUp, NavDown, NavLeft, NavRight, NavBack, NavBackFromEngine, NavOpen]);

const CONTEXT: &str = "AgentsSettingsNav";

pub(crate) fn init(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", NavUp, ctx),
        KeyBinding::new("down", NavDown, ctx),
        KeyBinding::new("left", NavLeft, ctx),
        KeyBinding::new("right", NavRight, ctx),
        KeyBinding::new("escape", NavBack, ctx),
        KeyBinding::new("alt-left", NavBackFromEngine, ctx),
        KeyBinding::new("enter", NavOpen, ctx),
    ]);
}

/// Icône d'une page (`PageIcon.tsx`) : la navigation et la palette Ctrl+K la dessinent.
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

/// Sorte d'un item : gabarit et comportement au clavier.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Back,
    Page,
    Agents,
    Engine,
}

/// La navigation des réglages (vue). Lit `AgentsStore` (page, moteurs, dépliage).
pub struct SettingsNav {
    store: Entity<AgentsStore>,
    field: Entity<InputState>,
    focus: FocusHandle,
    query: String,
    /// Item focalisé au clavier dans la liste (`None` : le champ ou rien).
    cursor: Option<usize>,
    /// « Retour à l'app » focalisé au clavier (au-dessus du champ).
    on_back: bool,
    /// Le défilement de la liste : ses fondus haut et bas disent ce qui reste à voir.
    scroll: gpui_kit::ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl SettingsNav {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search settings", "Rechercher un réglage")));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&field, window, |this, field, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.query = field.read(cx).value().to_string();
                    this.cursor = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.open_first(window, cx),
                _ => {}
            }),
        ];
        Self { store, field, focus: cx.focus_handle(), query: String::new(), cursor: None, on_back: false, scroll: gpui_kit::ScrollHandle::new(), _subscriptions: subscriptions }
    }

    /// Le texte de la recherche.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Pose la recherche (exemple, tests).
    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.set_value(query.to_string(), window, cx));
        self.query = query.to_string();
        cx.notify();
    }

    /// Les groupes trouvés : la recherche ne voit que les moteurs proposés.
    fn sections(&self, cx: &App) -> Vec<NavSection> {
        let store = self.store.read(cx);
        let offered: Vec<EngineDescriptor> = offered_engines(maintenance_engines(store)).into_iter().cloned().collect();
        // Sans les pages que le harness connecté ne sert pas (un autre protocole que termorcharness).
        filter_nav_offered(&self.query, &offered, |method| store.settings_method_offered(method))
    }

    fn items(&self, cx: &App) -> Vec<NavItem> {
        let s = self.store.read(cx);
        nav_items(&self.sections(cx), maintenance_engines(s), s.settings_engines_open)
    }

    fn open_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = first_found(&self.sections(cx));
        if let Some(page) = first {
            self.activate(page, window, cx);
        }
    }

    /// La sélection par flèche fait suivre la page, sans quitter la liste.
    fn activate(&self, page: SettingsPage, window: &mut Window, cx: &mut App) {
        let preview = page == SettingsPage::Named(NamedPage::Engines) && preview_engine_search(&self.query);
        self.show(page, cx);
        if preview {
            crate::pages::engines::focus_preview_path(window, cx);
        }
    }

    fn show(&self, page: SettingsPage, cx: &mut App) {
        self.store.update(cx, |s, cx| s.show_settings_page(page, cx));
    }

    fn step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        // « Retour à l'app » est au-dessus du champ : ↑ depuis le champ s'y pose (sans ouvrir de
        // page), ↓ depuis lui revient au champ.
        if self.on_back {
            if down {
                self.on_back = false;
                window.focus(&self.field.focus_handle(cx), cx);
                cx.notify();
            }
            return;
        }
        if !down && self.cursor.is_none() {
            self.on_back = true;
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let items = self.items(cx);
        let next = nav_step(items.len(), self.cursor, down);
        self.cursor = next;
        match next {
            Some(i) => {
                window.focus(&self.focus, cx);
                // La page suit le focus.
                if let Some(item) = items.get(i) {
                    self.show(item.page(), cx);
                }
            }
            None => window.focus(&self.field.focus_handle(cx), cx),
        }
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.settings_back(cx));
    }

    fn on_field_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "escape" if !self.query.is_empty() => {
                cx.stop_propagation();
                self.set_query("", window, cx);
            }
            "escape" => {
                cx.stop_propagation();
                self.back(cx);
            }
            "down" | "up" => {
                cx.stop_propagation();
                self.cursor = None;
                self.on_back = false;
                self.step(e.keystroke.key == "down", window, cx);
            }
            _ => {}
        }
    }

    fn on_left_right(&mut self, right: bool, cx: &mut Context<Self>) {
        let items = self.items(cx);
        match self.cursor.and_then(|i| items.get(i)) {
            Some(NavItem::Page(NamedPage::Engines)) => {
                self.store.update(cx, |s, cx| s.toggle_settings_engines(Some(right), cx));
            }
            Some(NavItem::Engine(_)) if !right => {
                self.cursor = items.iter().position(|i| *i == NavItem::Page(NamedPage::Engines));
                cx.notify();
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn item(
        &self,
        id: impl Into<ElementId>,
        kind: Kind,
        icon: AnyElement,
        current: bool,
        strong: bool,
        focused: bool,
        title: Option<SharedString>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        children: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        let muted = kind == Kind::Back;
        let base = div()
            .id(id)
            // « Retour » est un bouton ; les autres items choisissent la page affichée (onglets).
            .role(if muted { gpui_kit::Role::Button } else { gpui_kit::Role::Tab })
            .aria_label(label)
            .when(!muted, |d| d.aria_selected(current))
            .flex()
            .w_full()
            .flex_none()
            .items_center()
            .whitespace_nowrap()
            .cursor_pointer();
        let row = |d: gpui_kit::Stateful<gpui_kit::Div>| d.control(Control::XL, (30.0, 7.0), cx);
        let inset = nav_inset(cx);
        let shaped = match kind {
            Kind::Back => row(base).mb(px(4.0)).gap(px(10.0)).px(px(inset)),
            Kind::Page => row(base).gap(px(10.0)).px(px(inset)),
            Kind::Agents => row(base).gap(px(10.0)).pr(px(34.0)).pl(px(inset)),
            Kind::Engine => base.control(Control::LG, (28.0, 7.0), cx).gap(px(8.0)).pr(px(8.0)).pl(px(32.0)).text_role(typography::LABEL, cx),
        };
        shaped
            .test_support()
            .when(current, |d| d.bg(t.raised).text_color(t.fg))
            .when(!current, |d| {
                d.text_color(if strong {
                    t.fg
                } else if muted {
                    t.fg_muted
                } else {
                    t.fg_soft
                })
                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            })
            .when(focused, |d| d.border_1().border_color(t.accent))
            .when_some(title, |d, title| d.tooltip(move |w, cx| tooltip(title.clone(), w, cx)))
            .on_click(cx.listener(move |this, _, w, cx| on_click(this, w, cx)))
            .child(icon)
            .children(children)
            .into_any_element()
    }
}

/// La marge des lignes : dans Studio, les icônes tombent dans la colonne de la barre latérale.
fn nav_inset(cx: &App) -> f32 {
    if inser_ui::appearance::studio(cx) { 11.0 } else { 8.0 }
}

impl Focusable for SettingsNav {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Groupe d'items sous un petit intertitre `fg-faint` (12 px), sans contour.
fn nav_group(group: NavGroupId, title: &'static str, first: bool, items: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = cx.tokens();
    // Garder les identifiants historiques, quelle que soit la langue du titre.
    let id = match group {
        NavGroupId::Account => "settings-nav-group-Compte",
        NavGroupId::Sessions => "settings-nav-group-Sessions",
        NavGroupId::Application => "settings-nav-group-Application",
    };
    div()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .child(
            div()
                .id(id)
                .role(gpui_kit::Role::Heading)
                .aria_label(title)
                .when(first, |d| d.mt(px(12.0)))
                .when(!first, |d| d.mt(px(16.0)))
                .mb(px(4.0))
                .px(px(nav_inset(cx)))
                .text_role(typography::SECTION_HEADER, cx)
                .text_color(t.fg_faint)
                .child(title),
        )
        .children(items)
        .into_any_element()
}

impl Render for SettingsNav {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let page = resolve_settings_page(&s.settings_page, s.settings_engines());
        let engines = maintenance_engines(s).to_vec();
        let open = s.settings_engines_open;
        let setups = s.setup.clone();
        let instances = s.providers.instances.clone();
        let on_engine = is_engine_page(&page);
        let sections = self.sections(cx);
        let searching = !self.query.trim().is_empty();
        let list_focused = self.focus.is_focused(window);
        let items = nav_items(&sections, &engines, open);
        let cursor_item = if list_focused { self.cursor.and_then(|i| items.get(i).cloned()) } else { None };
        let field_focused = self.field.focus_handle(cx).is_focused(window);
        let icon = |i: Lucide| Icon::new(i).with_size(px(15.0)).into_any_element();

        // Retour à l'app.
        let back = self.item(
            "settings-nav-back",
            Kind::Back,
            icon(Lucide::ArrowLeft),
            false,
            false,
            list_focused && self.on_back,
            None,
            tr("Back to app", "Retour à l'app"),
            |this, _, cx| this.store.update(cx, |s, cx| s.close_settings(cx)),
            vec![
                div().flex_1().child(tr("Back to app", "Retour à l'app")).into_any_element(),
                div()
                    .when(on_engine, |d| d.invisible())
                    .text_role(typography::KBD, cx)
                    .text_color(t.fg_faint)
                    .child(tr("Esc", "Échap"))
                    .into_any_element(),
            ],
            cx,
        );

        // Champ de recherche.
        let query_empty = self.query.is_empty();
        let clear_focus = keyed_focus(&ElementId::from("settings-nav-clear"), window, cx);
        let chevron_focus = keyed_focus(&ElementId::from("settings-nav-engines-toggle"), window, cx);
        let search = div()
            .flex()
            .control(Control::XL, (30.0, 7.0), cx)
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .px(px(nav_inset(cx)))
            .text_color(t.fg_soft)
            .when(field_focused, |d| d.bg(t.raised))
            .when(!field_focused, |d| d.hover(move |s| s.bg(t.chrome_hover)))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| this.on_field_key(e, w, cx)))
            .child(div().flex_none().child(icon(Lucide::Search)))
            .child(div().min_w_0().flex_1().child(inser_ui::field::bare_input(&self.field, typography::INPUT, cx).small()))
            .when(!query_empty, |d| {
                d.child(
                    focusable(div().id("settings-nav-clear"), &clear_focus, true, cx)
                        .role(gpui_kit::Role::Button)
                        .aria_label(tr("Clear search", "Effacer la recherche"))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .control_square(Control::SM, (20.0, 5.0), cx)
                        .mr(px(-4.0))
                        .text_color(t.fg_muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                        .tooltip(|w, cx| tooltip(tr("Clear search", "Effacer la recherche"), w, cx))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.set_query("", w, cx);
                            w.focus(&this.field.focus_handle(cx), cx);
                        }))
                        .child(Icon::new(Lucide::X).with_size(px(13.0))),
                )
            });

        let mut groups: Vec<AnyElement> = Vec::new();
        for (gi, section) in sections.iter().enumerate() {
            let mut rows: Vec<AnyElement> = Vec::new();
            for found in &section.pages {
                let nav = found.nav;
                let p = nav.page;
                let focused = cursor_item == Some(NavItem::Page(p));
                if p != NamedPage::Engines {
                    rows.push(self.item(
                        SharedString::from(format!("settings-nav-{}", p.as_str())),
                        Kind::Page,
                        icon(page_icon(nav.icon)),
                        page == SettingsPage::Named(p),
                        false,
                        focused,
                        Some(nav.description.into()),
                        nav.title,
                        move |this, _, cx| this.show(SettingsPage::Named(p), cx),
                        vec![div().child(nav.title).into_any_element()],
                        cx,
                    ));
                    continue;
                }
                // « Agents » : déplié par son chevron, ou sur les moteurs trouvés par la recherche.
                let offered = offered_engines(&engines);
                let shown: Vec<_> = match &section.engines {
                    Some(found) => offered.iter().filter(|e| found.contains(&e.id)).copied().collect(),
                    None if open => offered.clone(),
                    None => vec![],
                };
                let expanded = !shown.is_empty();
                let (title, hint) = if preview_engine_search(&self.query) {
                    (tr("Preview engine", "Moteur d’aperçu"), tr("Path to chrome-headless-shell", "Chemin de chrome-headless-shell"))
                } else {
                    (nav.title, nav.description)
                };
                let agents = self.item(
                    "settings-nav-engines",
                    Kind::Agents,
                    icon(page_icon(nav.icon)),
                    // Sur la page d'un moteur, le parent garde le texte clair ; replié, il porte la page.
                    page == SettingsPage::Named(NamedPage::Engines) || (on_engine && !expanded),
                    on_engine,
                    focused,
                    Some(hint.into()),
                    title,
                    |this, w, cx| this.activate(SettingsPage::Named(NamedPage::Engines), w, cx),
                    vec![div().child(title).into_any_element()],
                    cx,
                );
                // Sans moteur proposé (harness absent ou arrêté), rien à déplier : pas de chevron.
                let chevron = (!searching && !offered.is_empty()).then(|| {
                    let label = if open { tr("Collapse agent list", "Replier la liste des agents") } else { tr("Expand agent list", "Déplier la liste des agents") };
                    focusable(div().id("settings-nav-engines-toggle"), &chevron_focus, true, cx)
                        .role(gpui_kit::Role::Button)
                        .aria_label(label)
                        .aria_expanded(open)
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .control_square(Control::MD, (22.0, 5.0), cx)
                        .text_color(t.fg_faint)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                        .tooltip(move |w, cx| tooltip(label, w, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| s.toggle_settings_engines(None, cx));
                        }))
                        .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0)))
                });
                let mut block = div().child(div().relative().child(agents).children(chevron));
                if expanded {
                    let mut sub: Vec<AnyElement> = Vec::new();
                    for e in shown {
                        let id = e.id.clone();
                        let status = engine_status(e.into(), setups.get(&e.id), instances.as_deref());
                        let current = matches!(&page, SettingsPage::Engine(x) if *x == e.id);
                        let focused = cursor_item == Some(NavItem::Engine(e.id.clone()));
                        let tip: SharedString = status.title.clone().unwrap_or(status.label.clone()).into();
                        let fg = if current { t.fg } else { t.fg_soft };
                        sub.push(self.item(
                            SharedString::from(format!("settings-nav-engine-{}", e.id)),
                            Kind::Engine,
                            provider_icon(&e.id, 14.0, fg, cx),
                            current,
                            false,
                            focused,
                            None,
                            e.name.clone(),
                            move |this, _, cx| this.show(SettingsPage::Engine(id.clone()), cx),
                            vec![
                                div().min_w_0().flex_1().truncate().child(e.name.clone()).into_any_element(),
                                div()
                                    .id(SharedString::from(format!("settings-nav-dot-{}", e.id)))
                                    // La pastille n'a pas de texte : son état est celui de l'info-bulle.
                                    .role(gpui_kit::Role::Image)
                                    .aria_label(tip.clone())
                                    .flex()
                                    .flex_none()
                                    .size(px(16.0))
                                    .items_center()
                                    .justify_center()
                                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                                    .child(dot(status.dot, cx))
                                    .into_any_element(),
                            ],
                            cx,
                        ));
                    }
                    block = block.child(div().mt(px(1.0)).mb(px(4.0)).flex().flex_col().gap(px(1.0)).children(sub));
                }
                rows.push(block.into_any_element());
            }
            groups.push(nav_group(section.group, section.title, gi == 0, rows, cx));
        }

        // Les fondus du haut et du bas, là où la liste défile encore (comme les étapes du fil).
        let (offset, max) = (-self.scroll.offset().y, self.scroll.max_offset().y);
        let (fade_top, fade_bottom) = (offset > px(1.0), max - offset > px(1.0));
        // La barre latérale est posée sur le châssis.
        let base = t.chrome;
        let fade = |top: bool| {
            let clear = gpui_kit::Hsla { a: 0.0, ..base.into() };
            let (from, to) = if top { (base.into(), clear) } else { (clear, base.into()) };
            div()
                .absolute()
                .left_0()
                .right_0()
                .when(top, |d| d.top_0())
                .when(!top, |d| d.bottom_0())
                .h(px(28.0))
                .bg(gpui_kit::linear_gradient(180.0, gpui_kit::linear_color_stop(from, 0.0), gpui_kit::linear_color_stop(to, 1.0)))
        };
        let list = div()
            .id("agents-settings-nav")
            .role(gpui_kit::Role::TabList)
            .track_scroll(&self.scroll)
            // Les fondus suivent la molette.
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NavUp, w, cx| this.step(false, w, cx)))
            .on_action(cx.listener(|this, _: &NavDown, w, cx| this.step(true, w, cx)))
            .on_action(cx.listener(|this, _: &NavLeft, _, cx| this.on_left_right(false, cx)))
            .on_action(cx.listener(|this, _: &NavRight, _, cx| this.on_left_right(true, cx)))
            .on_action(cx.listener(|this, _: &NavBack, _, cx| this.back(cx)))
            // Alt+← ne revient en arrière que depuis la page d'un moteur.
            .on_action(cx.listener(|this, _: &NavBackFromEngine, _, cx| {
                let s = this.store.read(cx);
                if is_engine_page(&resolve_settings_page(&s.settings_page, s.settings_engines())) {
                    this.back(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &NavOpen, w, cx| {
                if this.on_back {
                    this.store.update(cx, |s, cx| s.close_settings(cx));
                    return;
                }
                let items = this.items(cx);
                if let Some(item) = this.cursor.and_then(|i| items.get(i)) {
                    this.activate(item.page(), w, cx);
                }
            }))
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .gap(px(1.0))
            .overflow_y_scroll()
            .text_role(typography::sidebar_nav(cx), cx)
            .child(back)
            .child(search)
            .when(sections.is_empty(), |d| {
                d.child(
                    div()
                        .id("settings-nav-empty")
                        .role(gpui_kit::Role::Label)
                        .aria_label(nav_empty(&self.query))
                        .mt(px(12.0))
                        .px(px(8.0))
                        .text_role(typography::LABEL, cx)
                        .text_color(t.fg_muted)
                        .child(nav_empty(&self.query)),
                )
            })
            .children(groups);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(list)
            .when(fade_top, |d| d.child(fade(true)))
            .when(fade_bottom, |d| {
                d.child(fade(false)).child(
                    // Sur le fondu du bas, à droite (hors des libellés) : descend jusqu'à la fin de la liste.
                    div().absolute().right(px(8.0)).bottom(px(4.0)).child(
                        div()
                            .id("settings-nav-scroll-down")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("Show more", "Voir la suite"))
                            .size(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(t.hairline)
                            .bg(t.raised)
                            .text_color(t.fg_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                            .tooltip(|w, cx| tooltip(tr("Show more", "Voir la suite"), w, cx))
                            // Posé sur la liste : le clic ne descend pas à la ligne qu'il couvre.
                            .occlude()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.scroll.scroll_to_bottom();
                                cx.notify();
                            }))
                            .child(Icon::new(Lucide::ArrowDown).with_size(px(13.0))),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};
    use inser_agents::settings::pages::{NamedPage, SettingsPage};
    use inser_agents::store::View;
    use inser_core::i18n::{Language, with_language};

    use super::*;
    use crate::test_support::{engine, fresh};

    fn setup(cx: &mut TestAppContext) -> (Entity<AgentsStore>, Entity<SettingsNav>, VisualTestContext) {
        let store = fresh(cx);
        store.update(cx, |s, cx| {
            s.link = inser_agents::store::HarnessLink::Ready;
            s.harness_methods = Some(NamedPage::ALL.into_iter().filter_map(inser_agents::settings::pages::required_method)
                .chain(["harness_engine_maintenance"]).map(str::to_string).collect());
            s.engines = vec![engine("claude", "Claude Code", "Anthropic"), engine("codex", "Codex", "ChatGPT")];
            s.open_settings(None, cx);
        });
        let (nav, vcx) = cx.add_window_view(SettingsNav::new);
        let vcx = vcx.clone();
        (store, nav, vcx)
    }

    fn labels(nav: &Entity<SettingsNav>, store: &Entity<AgentsStore>, cx: &mut VisualTestContext) -> Vec<String> {
        let items = nav.update(cx, |n, cx| n.items(cx));
        store.read_with(cx, |s, _| {
            items
                .iter()
                .map(|i| match i {
                    NavItem::Page(p) => inser_agents::settings::pages::nav_page(*p).title.to_string(),
                    NavItem::Engine(e) => s.engines.iter().find(|x| &x.id == e).map(|x| x.name.clone()).unwrap_or_default(),
                })
                .collect()
        })
    }

    #[gpui_kit::test]
    fn dev_ins_288_rechercher_le_moteur_met_le_champ_en_vue_sans_le_valider(cx: &mut TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::review::preview::settings::{self, Source};

        let store = fresh(cx);
        let settings = cx.update(|cx| settings::install(cx, Source::Profile, vec![]));
        store.update(cx, |s, cx| {
            s.link = inser_agents::store::HarnessLink::Ready;
            s.harness_methods = Some(["harness_engine_maintenance".into()].into());
            s.engines = (0..10).map(|i| engine(&format!("agent{i}"), "Agent", "Test")).collect();
            s.open_settings(Some(SettingsPage::Named(NamedPage::Defaults)), cx);
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(980.), px(420.)) })),
            ..Default::default()
        };
        let (window, screen) = cx.update(|cx| gpui_kit::open_window(options, cx, |w, cx| {
            cx.new(|cx| crate::AgentsSettings::new(w, cx))
        }).unwrap());
        let nav = screen.read_with(cx, |s, _| s.nav().clone());
        let frame = |cx: &mut TestAppContext| {
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            }
        };
        let query = |cx: &mut TestAppContext, text: &str| {
            frame(cx);
            cx.update_window(window, |_, w, cx| {
                nav.update(cx, |n, cx| {
                    n.set_query(text, w, cx);
                    w.focus(&n.field.focus_handle(cx), cx);
                });
            }).unwrap();
            frame(cx);
            cx.update_window(window, |_, w, _| {
                assert_eq!(w.find("settings-nav-engines").label(), Some(tr("Preview engine", "Moteur d’aperçu")));
            }).unwrap();
        };
        let path_visible = |cx: &mut TestAppContext| {
            frame(cx);
            cx.update_window(window, |_, w, _| {
                let path = w.find("preview-engine-path");
                path.visible() && path.bounds().top() >= px(0.) && path.bounds().bottom() <= w.viewport_size().height
            }).unwrap()
        };
        with_language(Language::French, || {
            query(cx, "aperçu");
            assert_eq!(store.read_with(cx, |s, _| s.settings_page.clone()), SettingsPage::Named(NamedPage::Defaults));
            cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
            assert!(path_visible(cx));
            cx.update_window(window, |_, w, cx| w.input("/chemin en cours", cx)).unwrap();
            frame(cx);
            cx.update_window(window, |_, w, _| assert_ne!(w.find("preview-engine-save").disabled(), Some(true))).unwrap();
        });
        with_language(Language::English, || {
            store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Defaults), cx));
            query(cx, "preview engine");
            cx.update_window(window, |_, w, cx| w.press("down", cx)).unwrap();
            assert!(!path_visible(cx), "les flèches parcourent encore la liste");
            cx.update_window(window, |_, w, cx| {
                assert!(nav.read(cx).focus.is_focused(w));
                w.click("settings-nav-engines", cx);
            }).unwrap();
            assert!(path_visible(cx), "même page, demande explicite");
            cx.update_window(window, |_, w, cx| {
                assert_ne!(w.find("preview-engine-save").disabled(), Some(true), "brouillon conservé");
                w.input(" suite", cx);
            }).unwrap();
            assert_eq!(nav.read_with(cx, |n, _| n.query().to_string()), "preview engine");
        });
        assert!(settings.read_with(cx, |s, _| s.path().is_none() && !s.can_clear()));
        assert!(!cx.did_prompt_for_paths());
    }

    /// « trois groupes ; toutes les pages, Agents déplié sur les moteurs proposés »
    #[gpui_kit::test]
    fn trois_groupes(cx: &mut TestAppContext) {
        let (store, nav, mut vcx) = setup(cx);
        let titles = store.read_with(&vcx, |s, _| inser_agents::settings::pages::filter_nav("", &s.engines).iter().map(|g| g.title).collect::<Vec<_>>());
        assert_eq!(titles, ["Account", "Sessions", "Application"]);
        let items = labels(&nav, &store, &mut vcx);
        for expected in ["Approvals", "Development", "Extensions", "Claude Code"] {
            assert!(items.iter().any(|i| i == expected), "{expected} absent de {items:?}");
        }
        vcx.run_until_parked();
    }

    /// « recherche : groupes vides masqués, Entrée ouvre la première page, Échap efface »
    #[gpui_kit::test]
    fn recherche(cx: &mut TestAppContext) {
        let (store, nav, mut vcx) = setup(cx);
        nav.update_in(&mut vcx, |n, w, cx| n.set_query("LOG", w, cx));
        assert_eq!(labels(&nav, &store, &mut vcx), ["Log", "Organization rules"]);
        nav.update_in(&mut vcx, |n, w, cx| n.open_first(w, cx));
        assert_eq!(store.read_with(&vcx, |s, _| s.settings_page.clone()), SettingsPage::Named(NamedPage::Journal));
        nav.update_in(&mut vcx, |n, w, cx| n.set_query("zzz", w, cx));
        assert!(labels(&nav, &store, &mut vcx).is_empty());
        assert_eq!(nav_empty("zzz"), "No settings found for “zzz”");
        // Échap dans le champ rempli l'efface sans quitter les réglages.
        nav.update_in(&mut vcx, |n, w, cx| {
            n.on_field_key(&KeyDownEvent { keystroke: gpui_kit::Keystroke::parse("escape").expect("touche"), is_held: false, prefer_character_input: false }, w, cx)
        });
        assert_eq!(nav.read_with(&vcx, |n, _| n.query.clone()), "");
        assert_eq!(store.read_with(&vcx, |s, _| s.view), View::Settings);
    }

    #[gpui_kit::test]
    fn recherche_en_francais(cx: &mut TestAppContext) {
        with_language(Language::French, || {
            let (store, nav, mut vcx) = setup(cx);
            nav.update_in(&mut vcx, |n, w, cx| n.set_query("JOURNAL", w, cx));
            assert_eq!(labels(&nav, &store, &mut vcx), ["Journal", "Règles de l’organisation"]);
            nav.update_in(&mut vcx, |n, w, cx| n.open_first(w, cx));
            assert_eq!(store.read_with(&vcx, |s, _| s.settings_page.clone()), SettingsPage::Named(NamedPage::Journal));
            assert_eq!(nav_empty("zzz"), "Aucun réglage pour « zzz »");
        });
    }

    #[gpui_kit::test]
    fn retrouver_la_langue_dans_les_deux_langues(cx: &mut TestAppContext) {
        let (store, nav, mut vcx) = setup(cx);
        for (language, page) in [(Language::English, "Appearance"), (Language::French, "Apparence")] {
            with_language(language, || {
                for query in ["Language", "Langue", "English", "Français"] {
                    nav.update_in(&mut vcx, |n, w, cx| n.set_query(query, w, cx));
                    assert_eq!(labels(&nav, &store, &mut vcx), [page], "{language:?} / {query}");
                    nav.update_in(&mut vcx, |n, w, cx| n.open_first(w, cx));
                    assert_eq!(store.read_with(&vcx, |s, _| s.settings_page.clone()), SettingsPage::Named(NamedPage::Appearance));
                }
            });
        }
    }

    /// « recherche d'un moteur : il apparaît sous « Agents », Entrée l'ouvre »
    #[gpui_kit::test]
    fn recherche_moteur(cx: &mut TestAppContext) {
        let (store, nav, mut vcx) = setup(cx);
        nav.update_in(&mut vcx, |n, w, cx| n.set_query("chatgpt", w, cx));
        assert_eq!(labels(&nav, &store, &mut vcx), ["Agents", "Codex"]);
        nav.update_in(&mut vcx, |n, w, cx| n.open_first(w, cx));
        assert_eq!(store.read_with(&vcx, |s, _| s.settings_page.clone()), SettingsPage::engine("codex"));
    }

    /// « ↓ depuis le champ va au premier item et ouvre sa page ; ↑ revient au champ »
    #[gpui_kit::test]
    fn fleches(cx: &mut TestAppContext) {
        let (store, nav, mut vcx) = setup(cx);
        nav.update_in(&mut vcx, |n, w, cx| n.step(true, w, cx));
        assert_eq!(nav.read_with(&vcx, |n, _| n.cursor), Some(0));
        assert_eq!(store.read_with(&vcx, |s, _| s.settings_page.clone()), SettingsPage::Named(NamedPage::Engines));
        nav.update_in(&mut vcx, |n, w, cx| n.step(false, w, cx));
        assert_eq!(nav.read_with(&vcx, |n, _| n.cursor), None);
        // ← sur « Agents » replie les moteurs, → les déplie.
        nav.update_in(&mut vcx, |n, w, cx| n.step(true, w, cx));
        nav.update(&mut vcx, |n, cx| n.on_left_right(false, cx));
        assert!(!store.read_with(&vcx, |s, _| s.settings_engines_open));
        nav.update(&mut vcx, |n, cx| n.on_left_right(true, cx));
        assert!(store.read_with(&vcx, |s, _| s.settings_engines_open));
    }

    /// La recherche ne liste que les moteurs proposés (un moteur d'essai n'apparaît pas).
    #[gpui_kit::test]
    fn recherche_moteurs_proposes(cx: &mut TestAppContext) {
        let (store, nav, mut vcx) = setup(cx);
        store.update(&mut vcx, |s, _| {
            let mut trial = engine("essai", "Essai Gemini", "Google");
            trial.trial = true;
            s.engines.push(trial);
        });
        nav.update_in(&mut vcx, |n, w, cx| n.set_query("gemini", w, cx));
        assert!(labels(&nav, &store, &mut vcx).is_empty());
        nav.update_in(&mut vcx, |n, w, cx| n.open_first(w, cx));
        assert_ne!(store.read_with(&vcx, |s, _| s.settings_page.clone()), SettingsPage::engine("essai"));
    }

    /// ↑ depuis le champ se pose sur « Retour à l'app » sans changer de page ; ↓ revient au champ.
    #[gpui_kit::test]
    fn fleche_haut_vers_retour(cx: &mut TestAppContext) {
        let (store, nav, mut vcx) = setup(cx);
        let before = store.read_with(&vcx, |s, _| s.settings_page.clone());
        nav.update_in(&mut vcx, |n, w, cx| n.step(false, w, cx));
        assert!(nav.read_with(&vcx, |n, _| n.on_back));
        assert_eq!(store.read_with(&vcx, |s, _| s.settings_page.clone()), before);
        // ↑ encore : on reste sur « Retour à l'app ».
        nav.update_in(&mut vcx, |n, w, cx| n.step(false, w, cx));
        assert!(nav.read_with(&vcx, |n, _| n.on_back));
        nav.update_in(&mut vcx, |n, w, cx| n.step(true, w, cx));
        assert!(!nav.read_with(&vcx, |n, _| n.on_back));
        assert_eq!(nav.read_with(&vcx, |n, _| n.cursor), None);
        // Puis ↓ : le premier item.
        nav.update_in(&mut vcx, |n, w, cx| n.step(true, w, cx));
        assert_eq!(nav.read_with(&vcx, |n, _| n.cursor), Some(0));
    }

    #[test]
    fn icones_des_pages() {
        assert_eq!(page_icon(NavIcon::Engines), Lucide::Sparkles);
        assert_eq!(page_icon(NavIcon::Dev), Lucide::FlaskConical);
    }
}
