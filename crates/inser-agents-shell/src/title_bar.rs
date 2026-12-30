//! Barre de titre du mode Agents (`AgentsTitleBar` de `shell/TitleBar.tsx`, AC-1.1).
//!
//! La fenêtre (`inser-app`) garde ses contrôles et le bouton vers l'éditeur. Elle pose les deux moitiés
//! fournies ici :
//!
//! - [`TitleLeading`] (à gauche) : le panneau latéral. Changer de session passe par le raccourci
//!   ou la palette ;
//! - [`TitleTrailing`] (avant les contrôles de fenêtre) : état du harness s'il n'est pas prêt (prêt,
//!   le harness lancé, Kernel ou Bash, quand le paquet offre les deux), qui suit ce poste, et
//!   en vue sessions la disposition des volets, le panneau de la session active et le panneau de contexte.
//!   La consommation d'inser est dans le pied de la barre latérale (`sidebar.rs`).

use inser_ui::control::Control;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Transformation, Window, div, px, size,
};
use inser_agents::harness::source::{HarnessSourceModel, badge};
use inser_agents::palette::TOGGLE_CONTEXT_SHORTCUT;
use inser_agents::review::panel::SessionPanel;
use inser_agents::store::{AgentsStore, HarnessLink, Layout, View, link_waiting};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{IconButton, Lucide};
use inser_ui::typography::{self, Typography as _};

use crate::followers::Followers;

/// Les deux moitiés de la barre de titre du mode Agents.
#[derive(Clone)]
pub struct AgentsTitleBar {
    pub leading: Entity<TitleLeading>,
    pub trailing: Entity<TitleTrailing>,
}

impl AgentsTitleBar {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            leading: cx.new(|cx| TitleLeading::new(window, cx)),
            trailing: cx.new(|cx| TitleTrailing::new(window, cx)),
        }
    }
}

/// Icône de repli (`.fold-flip` de theme.css) : retournée horizontalement quand le panneau
/// qu'elle commande est ouvert.
pub fn fold_flip(icon: Lucide, flipped: bool) -> Icon {
    let icon = Icon::new(icon);
    if flipped { icon.transform(Transformation::scale(size(-1.0, 1.0))) } else { icon }
}

/// Le nom du bouton du panneau de contexte : ce que fait le clic.
pub fn context_toggle_label(open: bool) -> &'static str {
    if open { tr("Hide context panel", "Masquer le panneau de contexte") } else { tr("Show context panel", "Afficher le panneau de contexte") }
}

/// Même avec une seule tâche, un deuxième volet peut accueillir une nouvelle session.
fn show_layout(s: &AgentsStore) -> bool {
    s.view == View::Sessions && (!s.panes.is_empty() || s.retained_pane_count() > 1)
}

/// À gauche de la barre de titre.
pub struct TitleLeading {
    store: Entity<AgentsStore>,
    _observe: Subscription,
}

impl TitleLeading {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _observe: observe }
    }
}

impl Render for TitleLeading {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let viewport = window.viewport_size().width.into();
        let nav_open = crate::view::nav_shown(s, viewport);
        let store = self.store.clone();
        div().flex().flex_none().h_full().items_center()
            .child(
                {
                    let label = tr("Sidebar", "Panneau latéral");
                    // Studio : l'icône de T3 Code dit ce que fait le clic, au ton de ses voisines.
                    if inser_ui::appearance::studio(cx) {
                        let icon = if nav_open { Lucide::PanelLeftClose } else { Lucide::PanelLeftOpen };
                        IconButton::new("agents-tb-nav", icon, label).size(Control::MD.size)
                    } else {
                        IconButton::new("agents-tb-nav", fold_flip(Lucide::PanelLeft, nav_open), label).pressed(nav_open)
                    }
                }
                    .on_chrome()
                    .on_click(move |_, w, cx| store.update(cx, |s, cx| crate::view::toggle_nav(s, w.viewport_size().width.into(), cx))),
            )
    }
}

/// Un bouton d'en-tête : 28 px et une icône de 16 en Classique, le cran moyen dans Studio.
fn header_button(button: IconButton, cx: &App) -> IconButton {
    if inser_ui::appearance::studio(cx) { button.size(Control::MD.size).icon_size(14.0).quiet() } else { button }
}

/// Le bouton de la fiche, commun à la barre et au volet actif.
pub(crate) fn session_trigger(open: bool, cx: &App) -> impl IntoElement {
    header_button(IconButton::new("agents-tb-session-panel", Lucide::SquareMenu, tr("Session panel", "Panneau de la session")), cx)
        .on_chrome()
        .toggled(open)
        .focusable()
        .shortcut(crate::TOGGLE_SESSION_SHORTCUT)
        .on_click(|_, w, cx| crate::view::toggle_session_panel(w, cx))
}

/// Même icône ouvert ou fermé (comme Claude et Codex) : l'état est l'enfoncement.
/// Un id par état : l'info-bulle affichée appartient à l'élément de l'état d'avant et disparaît
/// avec lui quand le panneau bascule (clic, ⌥⌘B, repli à la poignée), au lieu de garder l'ancien
/// libellé jusqu'au survol suivant.
pub(crate) fn context_trigger(store: &Entity<AgentsStore>, open: bool, cx: &App) -> impl IntoElement + use<> {
    let store = store.clone();
    header_button(IconButton::new(if open { "agents-tb-context-open" } else { "agents-tb-context" }, Lucide::PanelRight, context_toggle_label(open)), cx)
        .on_chrome()
        .toggled(open)
        .shortcut(TOGGLE_CONTEXT_SHORTCUT)
        .on_click(move |_, _, cx| store.update(cx, |s, cx| s.toggle_context(cx)))
}

/// Les dispositions possibles pour `height` px de volets, et celle en cours. Masquer le doublon
/// « empilés » quand quatre lignes donneraient la même grille.
pub(crate) fn layouts(s: &AgentsStore, height: f32) -> (Vec<(Layout, &'static str, Lucide)>, Layout) {
    let count = s.retained_pane_count();
    let stacked = count < 4 || crate::pane_layout::PaneLayout::fits_rows(px(height), count);
    let current = if !s.is_split() { Layout::One } else if !stacked && s.layout == Layout::Rows { Layout::Grid } else { s.layout };
    let offered = [
        (Layout::One, tr("Single pane", "Un volet"), Lucide::Square),
        (Layout::Cols, tr("Side by side", "Côte à côte"), Lucide::Columns2),
        (Layout::Rows, tr("Stacked", "Empilés"), Lucide::Rows2),
        (Layout::Grid, tr("Grid", "Grille"), Lucide::Grid2x2),
        (Layout::TwoLeft, tr("Two panes on the left", "Deux volets à gauche"), Lucide::PanelRight),
    ]
    .into_iter()
    .filter(|(layout, ..)| match layout {
        Layout::Rows => stacked,
        Layout::Grid => count >= 3,
        Layout::TwoLeft => count == 3,
        _ => true,
    })
    .collect();
    (offered, current)
}

/// Un repère du harness qui tourne : son nom court, le détail en infobulle ; en jaune avec une
/// icône s'il y a quelque chose à y lire.
fn harness_chip(id: &'static str, label: &'static str, name: String, tip: String, warned: bool, cx: &App) -> gpui_kit::AnyElement {
    let t = *cx.tokens();
    let tip = SharedString::from(tip);
    div()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(name)
        .aria_description(tip.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(px(20.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(t.hairline)
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(if warned { t.diag_warning } else { t.fg_muted })
        .when(warned, |d| d.child(Icon::new(Lucide::CircleAlert).with_size(px(12.0))))
        .child(label)
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
        .into_any_element()
}

/// À droite de la barre de titre.
pub struct TitleTrailing {
    store: Entity<AgentsStore>,
    followers: Entity<Followers>,
    _observe: [Subscription; 4],
}

impl TitleTrailing {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let panel = SessionPanel::global(cx);
        let source = HarnessSourceModel::global(cx);
        let followers = cx.new(Followers::new);
        let observe = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&panel, |_, _, cx| cx.notify()),
            cx.observe(&source, |_, _, cx| cx.notify()),
            cx.observe(&followers, |_, _, cx| cx.notify()),
        ];
        Self { store, followers, _observe: observe }
    }

    /// Le harness lancé, quand le paquet offre Kernel et Bash : de quoi savoir, pendant une
    /// comparaison, lequel répond. Bash choisi mais remplacé par le Kernel : en jaune, la raison
    /// en infobulle. Rien sous le harness simulé ni pour un paquet sans Bash.
    fn harness_kind(store: &Entity<AgentsStore>, cx: &App) -> Option<gpui_kit::AnyElement> {
        let launch = store.read(cx).harness_launch.clone().filter(|l| l.bash || l.notice.is_some())?;
        let name = launch.kind.name();
        let warned = launch.notice.is_some();
        let tip = launch.notice.or(launch.version).unwrap_or_else(|| name.to_owned());
        Some(harness_chip("agents-tb-harness", name, tr_format!("Harness: {name}", "Harness : {name}"), tip, warned, cx))
    }

    /// Un harness de développement tourne, ou Dev est choisi et la version publiée tourne encore à
    /// sa place ; la build et ce qui l'attend en infobulle. Rien dans une build de release, ni
    /// quand la version publiée est celle choisie.
    fn harness_source(cx: &App) -> Option<gpui_kit::AnyElement> {
        let badge = HarnessSourceModel::status_of(cx).and_then(badge)?;
        Some(harness_chip("agents-tb-harness-source", badge.label, badge.name, badge.tip, badge.warned, cx))
    }

    /// La largeur des repères d'un harness prêt, mesurée dans leur police ; `None` sans repère.
    pub(crate) fn chips_width(store: &Entity<AgentsStore>, window: &Window, cx: &App) -> Option<f32> {
        if store.read(cx).link != HarnessLink::Ready {
            return None;
        }
        let kind = store.read(cx).harness_launch.as_ref().filter(|l| l.bash || l.notice.is_some());
        let labels = HarnessSourceModel::status_of(cx).and_then(badge).map(|b| (b.label, b.warned)).into_iter()
            .chain(kind.map(|l| (l.kind.name(), l.notice.is_some())));
        let (font, size) = (typography::BODY.font(), typography::scaled(typography::size::XS, cx));
        let widths: Vec<f32> = labels
            .map(|(label, warned)| {
                let run = gpui_kit::TextRun { len: label.len(), font: font.clone(), color: gpui_kit::black(), background_color: None, underline: None, strikethrough: None };
                let text = f32::from(window.text_system().shape_line(label.into(), size, &[run], None).width);
                // Marges et filets de `harness_chip`, et son icône d'alerte.
                text + 14.0 + if warned { 16.0 } else { 0.0 }
            })
            .collect();
        (!widths.is_empty()).then(|| widths.iter().sum::<f32>().ceil() + 6.0 * (widths.len() - 1) as f32)
    }

    /// Le harness n'est pas prêt (AC-1.5) : connexion en cours, ou perdu avec sa raison et « Relancer ».
    /// Sans paquet installé, rien : la barre de titre ne pousse pas l'installation. Prêt : le
    /// harness lancé, quand le choix existe ([`Self::harness_kind`]).
    pub(crate) fn harness_link(store: &Entity<AgentsStore>, cx: &App) -> Option<gpui_kit::AnyElement> {
        let t = *cx.tokens();
        let link = store.read(cx).link.clone();
        match &link {
            HarnessLink::Ready => {
                let chips = [Self::harness_source(cx), Self::harness_kind(store, cx)];
                chips.iter().any(Option::is_some).then(|| {
                    div().flex().flex_none().items_center().gap(px(6.0)).children(chips.into_iter().flatten()).into_any_element()
                })
            }
            _ if link.missing_package() || inser_agents::harness::diagnostic::recovery_offer(cx).is_some() => None,
            HarnessLink::Connecting { .. } => Some(
                div()
                    .id("agents-tb-link")
                    .role(gpui_kit::Role::Label)
                    .aria_label(link_waiting(&link))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .text_color(t.fg_muted)
                    .child(crate::ui::spinning("agents-tb-link-spin", Lucide::LoaderCircle, 13.0))
                    .child(link_waiting(&link))
                    .into_any_element(),
            ),
            HarnessLink::Lost { reason, .. } => {
                let reason: SharedString = reason.clone().into();
                let tip = reason.clone();
                let store = store.clone();
                Some(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .child(div().text_color(t.diag_error).child(Icon::new(Lucide::CircleAlert).with_size(px(13.0))))
                        .child(
                            div()
                                .id("agents-tb-lost")
                                .role(gpui_kit::Role::Label)
                                .aria_label(link_waiting(&link))
                                .aria_description(tip.clone())
                                .flex_none()
                                .whitespace_nowrap()
                                .text_color(t.fg_soft)
                                .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                                .child(link_waiting(&link)),
                        )
                        .child(
                            div()
                                .id("agents-tb-relaunch")
                                .role(gpui_kit::Role::Button)
                                .aria_label(tr("Restart", "Relancer"))
                                .aria_description(reason)
                                .h(px(24.0))
                                .flex()
                                .flex_none()
                                .items_center()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(t.hairline)
                                .px(px(8.0))
                                .text_role(typography::BUTTON_SM, cx)
                                .text_color(t.fg)
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.chrome_hover))
                                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.connect(cx)).detach())
                                // Dans la barre de titre : l'appui ne déplace pas la fenêtre (macOS).
                                .map(inser_ui::primitives::holds_press)
                                .child(tr("Restart", "Relancer")),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    fn layout_group(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let height = f32::from(window.viewport_size().height) - crate::view::bar_height(cx) - crate::view::OUTER;
        let (layouts, current) = layouts(s, height);
        div()
            .id("agents-tb-layouts")
            .role(gpui_kit::Role::RadioGroup)
            .aria_label(tr("Pane layout", "Disposition des volets"))
            .flex()
            .flex_none()
            .h(px(28.0))
            .gap(px(2.0))
            .p(px(3.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(t.hairline)
            .children(layouts.into_iter().enumerate().map(|(i, (layout, label, icon))| {
                let on = current == layout;
                let store = self.store.clone();
                div()
                    .id(("agents-tb-layout", i))
                    // Un seul choix à la fois : des boutons radio, l'état est celui de la disposition courante.
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(20.0))
                    .w(px(26.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.chrome_hover).text_color(t.fg))
                    .when(!on, |d| d.text_color(t.fg_muted).hover(move |s| s.text_color(t.fg)))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_layout(layout, cx)))
                    .map(inser_ui::primitives::holds_press)
                    .child(Icon::new(icon).with_size(px(14.0)))
            }))
    }
}

impl Render for TitleTrailing {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let sessions = s.view == View::Sessions;
        // Studio range la disposition dans le menu de chaque volet.
        let layout = show_layout(s) && !inser_ui::appearance::studio(cx);
        let context_open = s.context_open;
        let panel_open = crate::view::session_shown(s, cx);
        // Revue ouverte, il passe dans l'en-tête du volet actif.
        let show_trigger = sessions && !context_open && crate::view::session_available(s, cx);
        let link = Self::harness_link(&self.store, cx);
        div()
            .key_context("AgentsTitleBar")
            .flex()
            .flex_1()
            .min_w(px(48.0))
            .h_full()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .pl(px(12.0))
            .pr(px(8.0))
            .children(Followers::shown(&self.followers, cx))
            .children(link)
            .when(layout, |d| d.child(self.layout_group(_window, cx)))
            .when(show_trigger, |d| d.child(session_trigger(panel_open, cx)))
            .when(sessions, |d| d.child(context_trigger(&self.store, context_open, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La documentation distingue le fil étroit du fil masqué.
    #[test]
    fn flo_a01_l_api_decrit_la_fiche_sur_demande() {
        let api = include_str!("../API.md");
        let start = api.find("### Fiche de session").expect("section de la fiche");
        let section = &api[start..];
        let section = &section[..section[4..].find("\n### ").map_or(section.len(), |end| end + 4)];
        assert!(section.contains("fiche flottante s’ouvre sur demande"), "{section}");
        assert!(section.contains("n’est pas rendu"), "{section}");
    }

    /// Le bouton de la barre globale existe dès que le fil est mesuré. Revue
    /// ouverte, l'en-tête du volet le reprend. SP-A02 : sans session, il n'existe pas non plus.
    #[gpui_kit::test]
    fn flo_a01_bouton_du_fil_mesure(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::{TaskState, TaskView};
        use inser_agents::persist::{Storage, set_storage};
        use inser_core::i18n::{Language, with_language};

        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            let store = AgentsStore::global(cx);
            store.update(cx, |s, _| {
                s.link = HarnessLink::Ready;
                let task = TaskView {
                    task_id: "session".into(),
                    repo: "/tmp".into(),
                    engine: "codex".into(),
                    account: None,
                    instance: "codex".into(),
                    isolation: None,
                    state: TaskState::Idle,
                    error: None,
                };
                s.panes.push(task.task_id.clone());
                s.tasks.insert(task.task_id.clone(), task);
            });
            store
        });
        let (_, cx) = cx.add_window_view(TitleTrailing::new);
        let seen = |cx: &mut gpui_kit::VisualTestContext, language: Language| {
            cx.update(|w, cx| {
                with_language(language, || w.render_frame(cx));
                w.try_find("agents-tb-session-panel").map(|b| b.label().unwrap_or_default().to_owned())
            })
        };
        assert_eq!(seen(cx, Language::English), None, "pas encore mesurée : pas de bouton");
        let panel = cx.update(|_, cx| SessionPanel::global(cx));
        panel.update(cx, |p, cx| p.set_inline("session", true, cx));
        assert_eq!(seen(cx, Language::English).as_deref(), Some("Session panel"));
        assert_eq!(seen(cx, Language::French).as_deref(), Some("Panneau de la session"));
        panel.update(cx, |p, cx| p.set_inline("session", false, cx));
        assert_eq!(seen(cx, Language::French).as_deref(), Some("Panneau de la session"));
        panel.update(cx, |p, cx| p.set_inline("session", true, cx));
        // Cette fenêtre ne monte que la barre globale, sans en-tête de volet qui reprenne le bouton.
        store.update(cx, |s, cx| {
            s.context_open = true;
            cx.notify();
        });
        assert_eq!(seen(cx, Language::English), None);
        // SP-A02 : sans session, aucune colonne de fiche, donc aucun bouton, même revue fermée.
        store.update(cx, |s, cx| {
            s.panes.clear();
            s.context_open = false;
            cx.notify();
        });
        assert_eq!(seen(cx, Language::English), None);
        assert_eq!(seen(cx, Language::French), None);
        store.update(cx, |s, cx| {
            s.view = View::Board;
            cx.notify();
        });
        assert_eq!(seen(cx, Language::English), None);
    }

    /// Le repère « Dev » paraît à côté de celui de Bash, et seulement si le harness du dépôt
    /// voisin est en jeu : une build de release n'a pas d'état du lien.
    #[gpui_kit::test]
    fn le_harness_de_developpement_se_voit_d_un_coup_d_oeil(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::core::{DevRunning, DevStatus, HarnessKind, HarnessSource, Launched};
        use inser_agents::persist::{Storage, set_storage};
        use inser_core::i18n::{Language, with_language};

        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            AgentsStore::global(cx).update(cx, |s, _| {
                s.link = HarnessLink::Ready;
                s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
            });
        });
        let (_, cx) = cx.add_window_view(TitleTrailing::new);
        let seen = |cx: &mut gpui_kit::VisualTestContext, id: &'static str, language: Language| {
            cx.update(|w, cx| {
                with_language(language, || w.render_frame(cx));
                w.try_find(id).map(|b| b.label().unwrap_or_default().to_owned())
            })
        };
        const SOURCE: &str = "agents-tb-harness-source";
        assert_eq!(seen(cx, SOURCE, Language::English), None);
        assert_eq!(seen(cx, "agents-tb-harness", Language::English).as_deref(), Some("Harness: Bash"));
        let status = |source: HarnessSource| DevStatus {
            choice: source,
            active: source,
            build: None,
            linked: true,
            builder: None,
            running: Some(DevRunning { source, build: "0.0.2+a161c85".into(), dirty: false }),
            waiting: None,
            trouble: None,
        };
        let model = cx.update(|_, cx| HarnessSourceModel::global(cx));
        model.update(cx, |m, cx| m.on_status(status(HarnessSource::Dev), cx));
        assert_eq!(seen(cx, SOURCE, Language::English).as_deref(), Some("Harness source: Dev 0.0.2+a161c85"));
        assert_eq!(seen(cx, SOURCE, Language::French).as_deref(), Some("Source du harness : Dev 0.0.2+a161c85"));
        assert_eq!(seen(cx, "agents-tb-harness", Language::French).as_deref(), Some("Harness : Bash"));
        model.update(cx, |m, cx| m.on_status(status(HarnessSource::Latest), cx));
        assert_eq!(seen(cx, SOURCE, Language::English), None);
    }

    #[test]
    fn le_bouton_du_panneau_de_contexte_dit_ce_qu_il_fait() {
        assert_eq!(context_toggle_label(false), "Show context panel");
        assert_eq!(context_toggle_label(true), "Hide context panel");
    }

    #[test]
    fn dev_ins_291_deux_volets_a_gauche_uniquement_pour_trois_emplacements() {
        use inser_core::i18n::{Language, with_language};

        let mut s = AgentsStore::empty();
        for count in 1..=4 {
            s.panes = (0..count).map(|i| format!("desk-volet-{i}")).collect();
            for (lang, label) in [(Language::French, "Deux volets à gauche"), (Language::English, "Two panes on the left")] {
                with_language(lang, || {
                    let (options, _) = layouts(&s, 980.);
                    assert_eq!(options.iter().filter(|(_, name, _)| *name == label).count(), usize::from(count == 3));
                    assert_eq!(options.iter().any(|(axis, ..)| *axis == Layout::Grid), count >= 3);
                });
            }
        }
        s.panes.pop();
        s.layout = Layout::One;
        assert!(layouts(&s, 430.).0.iter().any(|(axis, ..)| *axis == Layout::TwoLeft));
        s.layout = Layout::TwoLeft;
        assert_eq!(layouts(&s, 430.).1, Layout::TwoLeft);
    }

    #[test]
    fn disposition_possible_et_deuxieme_volet_memorise() {
        let mut s = AgentsStore::empty();
        assert!(!show_layout(&s));
        s.panes.push("a".into());
        assert!(show_layout(&s));
        s.layout = Layout::One;
        s.panes.push("b".into());
        assert!(show_layout(&s));
        s.view = View::Board;
        assert!(!show_layout(&s));
    }
}
