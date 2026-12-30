//! Réglages du mode Agents (`AgentsSettings.tsx`), à la place du board ou des volets : le panneau
//! de la page choisie ([`SettingsPanel`]) et, pour l'écran complet, la navigation à sa gauche
//! ([`AgentsSettings`]). Dans l'app, la barre latérale du mode Agents pose elle-même [`SettingsNav`]
//! et le corps pose [`SettingsPanel`].

use gpui_kit::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window, actions, div, point,
    px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::settings::pages::{NamedPage, OPENCODE, SettingsPage, is_engine_page, nav_page, page_method, resolve_settings_page, settings_page_key};
use inser_agents::store::{AgentsStore, HarnessLink, View};
use inser_agents_ui::widgets::settings_ui::{Button, density, page_head, pending};
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::metrics::GAP;
use inser_ui::primitives::chassis;
use inser_ui::typography::{self, Typography as _};

use crate::nav::SettingsNav;
use crate::pages::{build_page, harness::{HarnessPage, Ssh}};
use crate::pages::schedules::{SchedulesPage, rules::LocalRules};
use crate::widgets::harness_diagnostic::HarnessDiagnostic;

actions!(agents_settings, [SettingsBack, SettingsBackFromEngine]);

const CONTEXT: &str = "AgentsSettingsPanel";

pub(crate) fn init(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", SettingsBack, ctx),
        KeyBinding::new("alt-left", SettingsBackFromEngine, ctx),
        // La confirmation en ligne gère Échap et restaure le focus avant le retour de page.
        KeyBinding::new("escape", gpui_kit::NoAction, Some("AgentsSettingsConfirm")),
        KeyBinding::new("escape", gpui_kit::NoAction, Some("AgentsSettingsEditor")),
    ]);
}

/// Le panneau de la page affichée (`<main>` d'`AgentsSettings.tsx`) : `panel` cerclé `hairline`,
/// colonne centrée de 768 px, marges réglées par la densité.
pub struct SettingsPanel {
    store: Entity<AgentsStore>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    key: String,
    accounts_only: bool,
    page: Option<AnyView>,
    /// Le fil et sa saisie survivent au changement de rubrique dans cette fenêtre.
    ssh: Entity<Ssh>,
    /// Uniquement les règles locales déjà enregistrées, sans propriétaire ni formulaire actif.
    local_rules: LocalRules,
    /// À la place d'une page qui passe par le harness quand il est perdu (voir [`needs_harness`]).
    diagnostic: Entity<HarnessDiagnostic>,
    /// Moteurs proposés dont le programme et les comptes ont été demandés.
    engines_read: Vec<String>,
    /// Les réglages sont ouverts (vue `Settings`) ; ce qui avait le focus à leur ouverture.
    open: bool,
    previous: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let current = Self::current(&store, cx);
        let accounts_only = accounts_only(store.read(cx), &current);
        let ssh = cx.new(|_| Ssh::default());
        let local_rules = LocalRules::default();
        let page = page_offered(store.read(cx), &current).then(|| panel_page(&current, accounts_only, &ssh, &local_rules, window, cx));
        let focus = cx.focus_handle();
        // Le focus va à la page : Échap et Tab partent d'ici. À la fermeture, il revient là où
        // il était, sauf s'il a été posé ailleurs entre-temps.
        let previous = window.focused(cx);
        window.focus(&focus, cx);
        let open = store.read(cx).view == View::Settings;
        let subscriptions = vec![cx.observe_in(&store, window, |this, _, window, cx| this.sync(window, cx))];
        let mut this = Self {
            store,
            focus,
            scroll: ScrollHandle::new(),
            key: settings_page_key(&current),
            accounts_only,
            page,
            ssh,
            local_rules,
            diagnostic: cx.new(|cx| HarnessDiagnostic::new(window, cx)),
            engines_read: Vec::new(),
            open,
            previous,
            _subscriptions: subscriptions,
        };
        this.read_setups(cx);
        this
    }

    fn current(store: &Entity<AgentsStore>, cx: &App) -> SettingsPage {
        let s = store.read(cx);
        resolve_settings_page(&s.settings_page, s.settings_engines())
    }

    #[cfg(test)]
    pub(crate) fn application_page(&self) -> Option<Entity<HarnessPage>> {
        self.page.as_ref()?.clone().downcast::<HarnessPage>().ok()
    }

    /// La page affichée.
    pub fn page(&self, cx: &App) -> SettingsPage {
        Self::current(&self.store, cx)
    }

    /// Programme et comptes de chaque moteur proposé, lus une fois : liste, navigation et pages
    /// s'en servent. Un pilote d'API n'en a pas : son état vient de ses instances (Fournisseurs).
    fn read_setups(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        if !s.harness_announces("harness_engine_maintenance") {
            self.engines_read.clear();
            return;
        }
        let offered: Vec<(String, bool)> = offered_engines(s.settings_engines()).iter().map(|e| (e.id.clone(), e.is_api())).collect();
        let ids: Vec<String> = offered.iter().map(|(id, _)| id.clone()).collect();
        if ids == self.engines_read {
            return;
        }
        self.engines_read = ids;
        let any_api = offered.iter().any(|(_, api)| *api);
        self.store.update(cx, |s, cx| {
            for (id, _) in &offered {
                s.load_setup(id, false, cx).detach();
            }
            if any_api && s.harness_announces("harness_provider_instances") {
                s.load_providers(false, cx).detach();
            }
        });
    }

    /// Ouverture : le focus vient à la page ; fermeture : il revient à ce qui l'avait.
    fn track_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.store.read(cx).view == View::Settings;
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            self.previous = window.focused(cx).filter(|f| !self.focus.contains_focused(window, cx) && *f != self.focus);
            window.focus(&self.focus, cx);
            return;
        }
        let Some(previous) = self.previous.take() else { return };
        if window.focused(cx).is_none() || self.focus.contains_focused(window, cx) {
            previous.focus(window, cx);
            return;
        }
        // Les réglages gardent en vie le champ de recherche après sa disparition.
        // Son focus existe encore mais ne mène plus à aucune action de la fenêtre.
        // Laisser en revanche le focus à un contrôle visible choisi entre-temps.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                if window.focused(cx).is_none_or(|f| !f.is_rendered(window)) && previous.is_rendered(window) {
                    previous.focus(window, cx);
                }
            });
        });
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.track_open(window, cx);
        self.read_setups(cx);
        let current = Self::current(&self.store, cx);
        let key = settings_page_key(&current);
        let s = self.store.read(cx);
        let offered = page_offered(s, &current);
        let accounts_only = accounts_only(s, &current);
        // Une perte provisoire du lien ne doit effacer ni la sélection ni la saisie.
        let refresh_offer = matches!(s.link, HarnessLink::Ready) || is_engine_page(&current);
        if key != self.key || accounts_only != self.accounts_only || (refresh_offer && self.page.is_some() != offered) {
            // Changement de page : nouvelle vue, retour en haut ; un focus perdu revient au panneau.
            self.key = key;
            self.accounts_only = accounts_only;
            self.page = offered.then(|| panel_page(&current, accounts_only, &self.ssh, &self.local_rules, window, cx));
            self.scroll.set_offset(point(px(0.0), px(0.0)));
            if window.focused(cx).is_none() {
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }
}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Les pages lues ou écrites par le harness. Les autres (paquet, performance, apparence) restent
/// utilisables sans lui : c'est d'elles qu'on l'installe ou le surveille.
pub fn needs_harness(page: &SettingsPage) -> bool {
    !matches!(page, SettingsPage::Named(NamedPage::Harness | NamedPage::Performance | NamedPage::Voice | NamedPage::Policy | NamedPage::Appearance | NamedPage::Schedules | NamedPage::Engines))
}

/// Nouvelle session a déjà lu les comptes des anciens liens sans inventaire.
/// Monter cette section seule évite les lectures de la page complète du moteur.
fn accounts_only(store: &AgentsStore, page: &SettingsPage) -> bool {
    matches!(page, SettingsPage::Engine(id) if store.link == HarnessLink::Ready && !store.is_bash()
        && store.harness_methods.is_none() && store.setup.contains_key(id)
        && store.settings_engines().iter().any(|e| e.id == *id && !e.is_api()))
}

// OpenCode désactivé n’a pas encore de compte chargé. Son réglage local
// existe aussi sur les anciens liens qui ne proposent pas la maintenance.
fn local_opencode(store: &AgentsStore, page: &SettingsPage) -> bool {
    matches!(page, SettingsPage::Engine(id) if id == OPENCODE)
        && store.harness_methods.is_none() && !store.is_bash()
        && store.settings_method_offered("harness_opencode_settings")
}

fn panel_page(page: &SettingsPage, accounts_only: bool, ssh: &Entity<Ssh>, rules: &LocalRules, window: &mut Window, cx: &mut App) -> AnyView {
    if matches!(page, SettingsPage::Named(NamedPage::Schedules)) {
        return cx.new(|cx| SchedulesPage::with_local(rules.clone(), window, cx)).into();
    }
    if matches!(page, SettingsPage::Named(NamedPage::Harness)) {
        return cx.new(|cx| HarnessPage::with_ssh(ssh.clone(), cx)).into();
    }
    if accounts_only && let SettingsPage::Engine(id) = page {
        return cx.new(|cx| crate::pages::engine_setup::EngineSetupSections::new(id.clone(), window, cx)).into();
    }
    if local_opencode(AgentsStore::global(cx).read(cx), page) {
        return cx.new(|cx| crate::pages::opencode::OpenCodePage::new(window, cx)).into();
    }
    build_page(page, window, cx)
}

/// Ne pas construire une page masquée : son constructeur lancerait déjà les appels RPC.
fn page_offered(store: &AgentsStore, page: &SettingsPage) -> bool {
    page_method(page).is_none_or(|method| {
        if is_engine_page(page) {
            store.harness_announces(method) || accounts_only(store, page) || local_opencode(store, page)
        } else {
            matches!(store.link, HarnessLink::Ready) && store.settings_method_offered(method)
        }
    })
}

impl SettingsPanel {
    /// La page telle qu'elle s'affiche : elle-même, ou, harness perdu, son titre et le diagnostic
    /// (« Aucun harness installé » sans paquet) plutôt que ses erreurs ou une lecture sans fin.
    fn shown(&self, cx: &App) -> gpui_kit::AnyElement {
        let page = self.page(cx);
        let lost = matches!(self.store.read(cx).link, HarnessLink::Lost { .. });
        if (!lost || !needs_harness(&page)) && let Some(view) = &self.page {
            if self.accounts_only && let SettingsPage::Engine(id) = &page {
                let name = self.store.read(cx).settings_engines().iter().find(|e| e.id == *id).map_or(id, |e| &e.name);
                return div()
                    .child(Button::new("engine-back").label(tr("Back to Agents", "Retour aux agents"))
                        .on_click(|_, _, cx| AgentsStore::global(cx).update(cx, |s, cx| s.settings_back(cx))))
                    .child(page_head(name.clone(), tr("Account settings", "Réglages des comptes"), None, cx))
                    .child(view.clone())
                    .into_any_element();
            }
            let kernel_only = matches!(page, SettingsPage::Named(named) if self.store.read(cx).kernel_only(named));
            if !kernel_only {
                return view.clone().into_any_element();
            }
            let t = *cx.tokens();
            let said = if page == SettingsPage::Named(NamedPage::Mcp) {
                tr(
                    "Bash is running your sessions and doesn’t use MCP servers yet. These settings apply to Kernel sessions.",
                    "Bash fait tourner tes sessions et n'utilise pas encore les serveurs MCP. Ces réglages valent pour les sessions Kernel.",
                )
            } else {
                tr(
                    "Bash is running your sessions. These settings apply to Kernel sessions.",
                    "Bash fait tourner tes sessions. Ces réglages valent pour les sessions Kernel.",
                )
            };
            return div()
                .child(
                    div()
                        .id("settings-kernel-only")
                        .role(gpui_kit::Role::Status)
                        .aria_label(said)
                        .mb(px(20.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(t.group)
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.fg_muted)
                        .child(said),
                )
                .child(view.clone())
                .into_any_element();
        }
        let nav = nav_page(match page {
            SettingsPage::Named(p) => p,
            SettingsPage::Engine(_) => NamedPage::Engines,
        });
        let detail = match &self.store.read(cx).link {
            HarnessLink::Lost { .. } => self.diagnostic.clone().into_any_element(),
            HarnessLink::Connecting { .. } => pending(tr("Connecting to the harness…", "Connexion au harness…"), cx),
            HarnessLink::Ready => pending(tr(
                "This setting is unavailable with the connected harness.",
                "Ce réglage est indisponible avec le harness connecté.",
            ), cx),
        };
        div().child(page_head(nav.title, nav.description, None, cx)).child(detail).into_any_element()
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let d = density(cx);
        let shown = self.shown(cx);
        let scroll = self.scroll.clone();
        div()
            .id("agents-settings")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SettingsBack, _, cx| this.store.update(cx, |s, cx| s.settings_back(cx))))
            .on_action(cx.listener(|this, _: &SettingsBackFromEngine, _, cx| {
                if is_engine_page(&this.page(cx)) {
                    this.store.update(cx, |s, cx| s.settings_back(cx));
                }
            }))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .rounded(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel)
            .text_role(typography::BODY, cx)
            .text_color(t.fg)
            .child(
                div().on_children_prepainted(move |_, w, cx| crate::reveal::into_view(&scroll, w, cx))
                    .id("agents-settings-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(
                    div()
                        .mx_auto()
                        .w_full()
                        .max_w(px(768.0))
                        .px(px(24.0 * d))
                        .pt(px(44.0 * d))
                        .pb(px(72.0 * d))
                        .child(shown),
                ),
            )
    }
}

/// L'écran complet des réglages : navigation (263 px, sur le châssis) et panneau de la page.
pub struct AgentsSettings {
    nav: Entity<SettingsNav>,
    panel: Entity<SettingsPanel>,
}

impl AgentsSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let nav = cx.new(|cx| SettingsNav::new(window, cx));
        let panel = cx.new(|cx| SettingsPanel::new(window, cx));
        Self { nav, panel }
    }

    /// Ouvre les réglages du mode Agents sur `page` (ou change de page s'ils sont ouverts).
    pub fn open_page(page: SettingsPage, cx: &mut App) {
        AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(Some(page), cx));
    }

    pub fn nav(&self) -> &Entity<SettingsNav> {
        &self.nav
    }

    pub fn panel(&self) -> &Entity<SettingsPanel> {
        &self.panel
    }
}

impl Focusable for AgentsSettings {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.panel.read(cx).focus_handle(cx)
    }
}

impl Render for AgentsSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chassis(cx)
            .size_full()
            .flex()
            .gap(px(GAP))
            .p(px(GAP))
            .child(div().w(px(263.0)).flex_none().flex().flex_col().min_h_0().px(px(2.0)).pt(px(2.0)).child(self.nav.clone()))
            .child(self.panel.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_un_reglage_de_kernel_reste_selectionne_sans_lancer_sa_lecture() {
        let mut s = AgentsStore::empty();
        s.link = HarnessLink::Ready;
        s.rpc_protocol = Some(4);
        s.bash = true;
        use NamedPage as P;
        for page in [P::Usage, P::Providers, P::Mcp, P::Trust, P::Secrets, P::Flags,
            P::Slots, P::Budgets, P::Fallbacks] {
            s.settings_page = SettingsPage::Named(page);
            assert!(!page_offered(&s, &s.settings_page), "{page:?}");
            assert_eq!(s.settings_page, SettingsPage::Named(page));
        }
        assert!(!page_offered(&s, &SettingsPage::Engine("codex".into())));
        for page in [P::Harness, P::Performance, P::Appearance, P::Engines, P::Journal, P::Approvals, P::Models, P::Defaults, P::Schedules] {
            assert!(page_offered(&s, &SettingsPage::Named(page)), "{page:?}");
        }
        s.bash = false;
        assert!(!page_offered(&s, &s.settings_page));
        s.harness_methods = Some(["harness_quota_fallbacks".to_string()].into());
        assert!(page_offered(&s, &s.settings_page));
    }

    #[test]
    fn seules_les_pages_locales_restent_sans_harness() {
        use NamedPage as P;
        for local in [P::Harness, P::Performance, P::Voice, P::Appearance, P::Engines, P::Schedules] {
            assert!(!needs_harness(&SettingsPage::Named(local)), "{local:?}");
        }
        for page in [P::Models, P::Mcp, P::Flags, P::Archived] {
            assert!(needs_harness(&SettingsPage::Named(page)), "{page:?}");
        }
        assert!(needs_harness(&SettingsPage::Engine("claude".into())));
    }

    /// Vu dans l'app : « Ouvrir Développement » arrivait en haut de la page, `runtime.goal` sous le
    /// pli, et sa confirmation s'ouvrait hors de l'écran.
    #[gpui_kit::test]
    fn ouvrir_developpement_amene_le_drapeau_et_sa_confirmation_en_vue(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, cx| s.connect(cx)).detach();
        cx.run_until_parked();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1000.0), px(420.0)) })),
            ..Default::default()
        };
        store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Flags)), cx));
        let (window, screen) = cx.update(|cx| gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| AgentsSettings::new(w, cx))).unwrap());
        let panel = screen.read_with(cx, |s, _| s.panel().clone());
        let frames = |cx: &mut gpui_kit::TestAppContext| {
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            }
        };
        // `id` tient dans la zone qui défile.
        let visible = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
            let area = panel.read_with(cx, |p, _| p.scroll.bounds());
            cx.update_window(window, |_, w, _| {
                let at = w.find(id).bounds();
                at.top() >= area.top() && at.bottom() <= area.bottom()
            })
            .unwrap()
        };
        frames(cx);
        let row = "flag-row-runtime.goal";
        assert!(!visible(cx, row), "le cas à corriger : la ligne est sous le pli");
        assert!(panel.read_with(cx, |p, _| p.scroll.offset().y) == px(0.0));

        // La page est déjà ouverte : elle va quand même au drapeau.
        store.update(cx, |s, cx| s.open_settings_flag("runtime.goal", cx));
        frames(cx);
        assert!(visible(cx, row));
        assert!(store.read_with(cx, |s, _| s.settings_flag.is_none()), "pris une fois");
        // La molette reste libre : rien ne ramène la ligne ensuite.
        panel.update(cx, |p, cx| {
            p.scroll.set_offset(point(px(0.0), px(0.0)));
            cx.notify();
        });
        frames(cx);
        assert!(panel.read_with(cx, |p, _| p.scroll.offset().y) == px(0.0));

        // La ligne au ras du bas, son interrupteur ouvre la confirmation dessous : elle vient en vue.
        store.update(cx, |s, cx| s.open_settings_flag("runtime.goal", cx));
        frames(cx);
        panel.update(cx, |p, cx| {
            let offset = p.scroll.offset();
            p.scroll.set_offset(point(offset.x, offset.y + px(90.0)));
            cx.notify();
        });
        frames(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            // L'interrupteur, au bout de la ligne.
            let line = w.find(row).bounds();
            w.click_at(row, point(line.size.width - px(30.0), line.size.height / 2.0), cx);
        })
        .unwrap();
        frames(cx);
        assert!(visible(cx, "flag-confirm-runtime.goal"));
        assert!(visible(cx, "flag-confirm-do-runtime.goal"));

        // Depuis une autre page : même arrivée.
        store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Appearance), cx));
        frames(cx);
        store.update(cx, |s, cx| s.open_settings_flag("runtime.goal", cx));
        frames(cx);
        assert!(visible(cx, row));
    }

    #[cfg(target_os = "macos")]
    #[gpui_kit::test]
    fn us79_moteur_ecran_complet_hors_ligne(cx: &mut gpui_kit::TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::review::preview::settings::{self, Source};
        use inser_core::i18n::{Language, with_language};
        let store = crate::test_support::fresh(cx);
        let settings = cx.update(|cx| settings::install(cx, Source::Profile, vec![]));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chrome-headless-shell");
        std::fs::write(&path, "inerte").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        store.update(cx, |s, cx| {
            s.link = HarnessLink::Lost { reason: "arrêt".into(), attempts: None };
            s.open_settings(Some(SettingsPage::Named(NamedPage::Appearance)), cx);
        });

        for lang in Language::ALL {
            with_language(lang, || {
                store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Appearance), cx));
                let (window, screen) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
                    cx.new(|cx| AgentsSettings::new(w, cx))
                }).unwrap());
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    w.click("settings-nav-engines", cx);
                }).unwrap();
                cx.run_until_parked();
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    assert_eq!(w.find("preview-engine-path").label(), Some(tr("Preview engine", "Moteur d’aperçu")));
                    assert_eq!(w.find("preview-engine-save").label(), Some(tr("Save", "Enregistrer")));
                    w.click("preview-engine-path", cx);
                }).unwrap();
                cx.update_window(window, |_, w, cx| w.input(path.to_str().unwrap(), cx)).unwrap();
                cx.run_until_parked();
                assert!(settings.read_with(cx, |s, _| s.path().is_none()));
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    w.click("preview-engine-save", cx);
                }).unwrap();
                cx.run_until_parked();
                assert!(settings.read_with(cx, |s, _| s.path() == Some(path.as_path())));
                let nav = screen.read_with(cx, |s, _| s.nav().clone());
                store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Appearance), cx));
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    w.focus(&nav.focus_handle(cx), cx);
                    w.press("down", cx);
                }).unwrap();
                cx.run_until_parked();
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    assert_eq!(w.find("preview-engine-clear").label(), Some(tr("Clear", "Effacer")));
                    for _ in 0..15 {
                        w.press("tab", cx);
                        if w.find("preview-engine-save").focused() == Some(true) { break }
                    }
                    assert_eq!(w.find("preview-engine-save").focused(), Some(true));
                    w.press("tab", cx);
                    assert_eq!(w.find("preview-engine-clear").focused(), Some(true));
                    w.press("enter", cx);
                }).unwrap();
                cx.run_until_parked();
                assert!(settings.read_with(cx, |s, _| s.path().is_none()));
                cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
            });
        }
    }

    #[gpui_kit::test]
    fn us79_moteur_panneau_et_navigation_suivent_le_contrat(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::review::preview::settings::{self, Source};
        use inser_agents::harness::{ProgramSource, harness_client, mock::fixtures::program_fixtures};
        let store = crate::test_support::fresh(cx);
        cx.update(|cx| settings::install(cx, Source::Profile, vec![]));
        let mock = cx.update(harness_client).mock().unwrap().clone();
        store.update(cx, |s, cx| {
            s.link = HarnessLink::Ready;
            s.harness_methods = None;
            s.engines = vec![crate::test_support::engine("codex", "Codex", "ChatGPT")];
            s.settings_engines_open = true;
            s.open_settings(Some(SettingsPage::Named(NamedPage::Engines)), cx);
        });
        let (_, cx) = cx.add_window_view(AgentsSettings::new);
        let check = |cx: &mut gpui_kit::VisualTestContext, rows, install| {
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("preview-engine-path").is_some());
                for id in ["settings-nav-engine-codex", "engine-row-codex"] {
                    assert_eq!(w.try_find(id).is_some(), rows, "{id}");
                }
                assert_eq!(w.try_find("install-btn-codex").is_some(), install);
            });
        };
        check(cx, false, false);
        assert!(mock.calls_to("harness_engine_maintenance").is_empty());
        store.update(cx, |s, cx| {
            s.harness_methods = Some(Default::default());
            cx.notify();
        });
        check(cx, false, false);
        assert!(mock.calls_to("harness_engine_maintenance").is_empty());
        store.update(cx, |s, cx| {
            s.harness_methods = Some(["harness_engine_maintenance".into()].into());
            cx.notify();
        });
        check(cx, true, false);
        assert_eq!(mock.calls_to("harness_engine_maintenance").len(), 1);
        store.update(cx, |s, cx| {
            let mut p = program_fixtures()["codex"].clone();
            p.source = ProgramSource::Missing;
            p.managed.available = true;
            p.managed.installed = false;
            s.setup.entry("codex".into()).or_default().program = Some(p);
            cx.notify();
        });
        check(cx, true, false);
        store.update(cx, |s, cx| {
            s.harness_methods.as_mut().unwrap().insert("harness_engine_install".into());
            cx.notify();
        });
        check(cx, true, true);
        store.update(cx, |s, cx| s.show_settings_page(SettingsPage::engine("codex"), cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("program-install").is_some());
            assert!(w.try_find("program-update").is_none());
        });
        store.update(cx, |s, cx| {
            s.harness_methods.as_mut().unwrap().insert("harness_engine_update".into());
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("program-update").is_some());
        });
        store.update(cx, |s, cx| {
            s.setup.get_mut("codex").unwrap().op = Some(inser_agents::store::EngineOp::Install);
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("program-install-cancel").is_none());
        });
        store.update(cx, |s, cx| {
            s.harness_methods.as_mut().unwrap().insert("harness_install_cancel".into());
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("program-install-cancel").is_some());
        });
        store.update(cx, |s, cx| {
            s.link = HarnessLink::Connecting { attempt: 1 };
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("program-install-cancel").is_none());
            assert!(w.try_find("program-install").is_none());
            assert!(w.try_find("program-update").is_none());
        });
        store.update(cx, |s, cx| {
            s.link = HarnessLink::Lost { reason: "arrêt".into(), attempts: None };
            s.show_settings_page(SettingsPage::Named(NamedPage::Engines), cx);
        });
        check(cx, false, false);
        store.update(cx, |s, cx| {
            s.link = HarnessLink::Ready;
            s.harness_methods = Some(["harness_engine_maintenance".into()].into());
            cx.notify();
        });
        check(cx, true, false);
        store.update(cx, |s, cx| s.disconnect(cx));
        check(cx, false, false);
        assert!(mock.calls_to("harness_install_cancel").is_empty());
        assert!(mock.calls_to("harness_engine_install").is_empty());
        assert!(mock.calls_to("harness_engine_update").is_empty());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[gpui_kit::test]
fn us79_moteur_p06_sans_paquet(cx: &mut gpui_kit::TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::harness::{self, HarnessClient, HarnessFuture, HarnessTransport};
    use inser_agents::review::preview::settings::{self, Source};
    use inser_core::i18n::{Language, with_language};
    struct Missing;
    impl HarnessTransport for Missing {
        fn call(&self, _: &str, _: serde_json::Value) -> HarnessFuture<serde_json::Value> {
            Box::pin(async { Err(harness::core::NO_PACKAGE.into()) })
        }
        fn subscribe(&self, _: harness::EventSink) -> HarnessFuture<harness::Subscription> {
            Box::pin(async { Err(harness::core::NO_PACKAGE.into()) })
        }
    }
    let store = crate::test_support::fresh(cx);
    let settings = cx.update(|cx| {
        harness::set_harness_client(cx, Some(HarnessClient::new(Missing)));
        settings::install(cx, Source::Profile, vec![])
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chrome-headless-shell");
    std::fs::write(&path, "inerte").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    store.update(cx, |s, cx| s.connect(cx)).detach();
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| matches!(&s.link, HarnessLink::Lost { reason, .. } if reason == harness::core::NO_PACKAGE)));
    for lang in Language::ALL {
        with_language(lang, || {
            store.update(cx, |s, cx| s.open_settings(None, cx));
            let (window, _screen) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
                cx.new(|cx| AgentsSettings::new(w, cx))
            }).unwrap());
            let click = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    w.click(id, cx);
                }).unwrap();
                cx.run_until_parked();
            };
            click(cx, "settings-nav-engines");
            click(cx, "preview-engine-path");
            cx.update_window(window, |_, w, cx| w.input(path.to_str().unwrap(), cx)).unwrap();
            cx.run_until_parked();
            click(cx, "preview-engine-save");
            assert!(settings.read_with(cx, |s, _| s.path() == Some(path.as_path()) && s.engine_source().check().is_err()));
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("preview-engine-status").label(), Some(tr(
                    "Saved. Connect the harness to verify the profile before using this engine.",
                    "Enregistré. Connecte le harness pour vérifier le profil avant d’utiliser ce moteur.",
                )));
            }).unwrap();
            click(cx, "preview-engine-clear");
            assert!(settings.read_with(cx, |s, _| s.path().is_none()));
            store.update(cx, |s, cx| s.toggle_settings(cx));
        });
    }
}
