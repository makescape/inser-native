//! Sélecteur d'agent, de modèle et d'effort (`thread/ModelPicker.tsx` ; référence visuelle : le
//! sélecteur de modèle du template BoardUI « AI Chat »). Deux puces : l'agent (logo et nom du
//! moteur, menu des moteurs `harness_engines`), puis le modèle « · effort » (menu des modèles
//! `harness_models` et effort en crans nommés). Moteur fixé (compositeur d'une tâche) : la puce de
//! l'agent n'est qu'un libellé. Servi aussi par la nouvelle session et les réglages par défaut.
//! Les modèles masqués dans « Modèles visibles » et ceux sortis il y a plus de quatre mois
//! (`model_age`) n'y sont pas, sauf celui en cours.

use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, BoxShadow, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    Div, MouseDownEvent, ParentElement, Pixels, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, anchored, deferred, div,
    point, px,
};
use inser_agents::harness::{EngineDescriptor, ModelInfo};
use inser_agents::model_choice::{ModelChoice, effort_label, effort_notches, notch_of, notches as notch_labels, resolve_choice, selected_model};
use inser_agents::model_age;
use inser_agents::model_visibility::{ModelVisibilityStore, hidden_with_retired, visible_models};
use inser_agents::settings::setup::account_name;
use inser_agents::store::{AgentsStore, HarnessLink, catalog_key};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::{Tokens, TokensExt};
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, size};

use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::menu::{MenuAlign, MenuSide, MenuState, TriggerBounds, trigger_layer};
use crate::widgets::provider_icon::provider_icon;

pub mod relay_preview;

/// Infobulle de la section Agent d'une tâche existante.
pub fn engine_locked() -> &'static str {
    tr("The engine is set when the session is created", "Le moteur est fixé à la création de la session")
}

/// Quel catalogue lire pour un moteur.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CatalogInstance {
    /// Le catalogue du moteur.
    #[default]
    Default,
    /// Le catalogue d'une instance (`harness_models` avec `instance`).
    Instance(String),
    /// Le moteur n'a pas de catalogue sans instance et aucune n'est choisie : rien n'est demandé.
    Off,
}

/// Le catalogue et le choix qui partira avec le message (`useModelChoice`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelChoiceState {
    /// `None` tant que le catalogue charge (ou `Off`).
    pub models: Option<Vec<ModelInfo>>,
    pub info: Option<ModelInfo>,
    pub model: Option<String>,
    /// Niveau résolu pour ce modèle, défaut du catalogue compris.
    pub effort: Option<String>,
    /// Seul un choix explicite encore valable peut suivre un changement de modèle.
    pub picked_effort: Option<String>,
    /// Pourquoi le moteur ne donne pas son catalogue (pas installé, pas connecté).
    pub refusal: Option<String>,
    /// La première lecture du catalogue est en cours : aucun modèle à nommer.
    pub loading: bool,
}

impl ModelChoiceState {
    /// Un identifiant OpenCode peut désigner un fournisseur différent de celui
    /// du premier modèle disponible. Seul un choix explicite peut le remplacer.
    pub fn opencode_notice(&self, engine: &str) -> Option<&'static str> {
        if engine != "opencode" || self.info.is_some() || self.model.as_deref().is_none_or(str::is_empty) {
            return None;
        }
        Some(if self.loading {
            tr("Checking the selected OpenCode model…", "Vérification du modèle OpenCode choisi…")
        } else {
            tr(
                "The selected OpenCode model is unavailable on this host. Choose another model.",
                "Le modèle OpenCode choisi est indisponible sur cet hôte. Choisis un autre modèle.",
            )
        })
    }
}

/// Résolution pure : un modèle choisi (celui d'une session, même masqué ou retiré) reste ; sans
/// choix valable, le premier visible. `hidden` compte déjà les retirés ([`hidden_with_retired`]).
pub fn resolve_model_choice(models: Option<&[ModelInfo]>, hidden: Option<&[String]>, choice: &ModelChoice) -> ModelChoiceState {
    resolve_picker_choice(models, hidden, choice, false)
}

fn resolve_picker_choice(models: Option<&[ModelInfo]>, hidden: Option<&[String]>, choice: &ModelChoice, opencode: bool) -> ModelChoiceState {
    let all = models.unwrap_or_default();
    let resolved = if let Some(model) = choice.model.as_deref().and_then(|id| selected_model(all, id)) {
        resolve_choice(std::slice::from_ref(model), choice)
    } else if choice.model.as_deref().is_some_and(|id| id.starts_with("claude-") || (opencode && !id.is_empty())) {
        // Un ancien hôte ne déclare pas les alias, et un alias peut changer de cible.
        // Garder le modèle concret du journal : le premier modèle peut coûter davantage.
        resolve_choice(&[], choice)
    } else {
        resolve_choice(&visible_models(all, hidden, None), choice)
    };
    let picked_effort = choice.effort.clone().filter(|e| resolved.effort.as_ref() == Some(e));
    ModelChoiceState {
        models: models.map(<[ModelInfo]>::to_vec),
        info: resolved.info,
        model: resolved.model,
        effort: resolved.effort,
        picked_effort,
        refusal: None,
        loading: false,
    }
}

/// Le catalogue d'un moteur (chargé à la demande) et le choix résolu.
pub fn model_choice(engine: &str, choice: &ModelChoice, instance: &CatalogInstance, cx: &mut App) -> ModelChoiceState {
    let off = *instance == CatalogInstance::Off;
    let inst = match instance {
        CatalogInstance::Instance(i) if !i.is_empty() => Some(i.clone()),
        _ => None,
    };
    let store = AgentsStore::global(cx);
    let (mut refusal, mut loading) = (None, false);
    let models = if engine.is_empty() || off {
        None
    } else {
        let key = catalog_key(engine, inst.as_deref());
        // Celui de Claude s'annonce par une alerte (`load_models`).
        if !matches!(engine, "claude" | "claude-bash") {
            refusal = store.read(cx).model_errors.get(&key).cloned();
        }
        let models = store.read(cx).models.get(&key).cloned();
        // Un catalogue refusé n'attend plus rien ; un harness arrêté non plus.
        loading = models.is_none() && !store.read(cx).model_errors.contains_key(&key) && !matches!(store.read(cx).link, HarnessLink::Lost { .. });
        if models.is_none() {
            let (engine, store) = (engine.to_string(), store.clone());
            cx.defer(move |cx| store.update(cx, |s, cx| s.load_models(&engine, false, inst.as_deref(), cx)).detach());
        }
        models
    };
    let hidden = ModelVisibilityStore::global(cx).read(cx).hidden_of(engine).map(<[String]>::to_vec);
    let hidden = hidden_with_retired(models.as_deref().unwrap_or_default(), hidden.as_deref(), model_age::today());
    let mut state = resolve_picker_choice(models.as_deref(), Some(&hidden), choice, engine == "opencode");
    if off {
        state.models = Some(Vec::new());
    }
    state.refusal = refusal;
    state.loading = loading;
    state
}

/// La puce compacte garde le nom complet dans son infobulle et dans le menu.
fn compact_engine_name<'a>(engine: &str, name: &'a str) -> &'a str {
    if engine == "claude-bash" { name.strip_suffix(" (Bash)").unwrap_or(name) } else { name }
}

/// Le résumé d'une puce : `Moteur · Modèle · effort X`.
pub fn summary(engine_name: &str, name: &str, effort: Option<&str>) -> String {
    match effort {
        Some(e) => tr_format!("{engine_name} · {name} · {} effort", "{engine_name} · {name} · effort {}", effort_label(e)),
        None => format!("{engine_name} · {name}"),
    }
}

/// La phrase des modèles masqués (`None` : aucun).
pub fn masked_text(masked: usize) -> Option<String> {
    (masked > 0).then(|| {
        let s = if masked > 1 { "s" } else { "" };
        tr_format!("{masked} hidden model{s} (Settings → Visible models)", "{masked} modèle{s} masqué{s} (Réglages, Modèles visibles)")
    })
}

type OnChoice = Rc<dyn Fn(ModelChoice, &mut Window, &mut App)>;
type OnEngine = Rc<dyn Fn(String, &mut Window, &mut App)>;
type OnAccount = Rc<dyn Fn(String, String, &mut Window, &mut App)>;
type OnFast = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Choix d'une ligne d'un menu, au clic ou au clavier (indice dans la liste affichée).
type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Un compte d'un moteur qui en a plusieurs, tel que le menu « Agent » le propose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountOption {
    pub engine: String,
    pub id: String,
    pub label: String,
}

/// Les comptes à proposer pour `engines` : seulement ceux des moteurs qui en ont plusieurs.
pub fn account_options(store: &AgentsStore, engines: &[EngineDescriptor]) -> Vec<AccountOption> {
    let mut out = Vec::new();
    for engine in engines {
        let accounts = store.session_accounts(&engine.id);
        if accounts.len() > 1 {
            out.extend(accounts.iter().map(|a| AccountOption {
                engine: engine.id.clone(),
                id: a.account.id.clone(),
                label: account_name(&a.account),
            }));
        }
    }
    out
}

/// Une ligne du menu « Agent » : un moteur, ou l'un de ses comptes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EngineRow {
    engine: String,
    name: String,
    account: Option<AccountOption>,
}

/// Les lignes du menu : un moteur à plusieurs comptes en a une par compte, sous le même nom.
fn engine_rows<'a>(engines: impl Iterator<Item = &'a EngineDescriptor>, accounts: &[AccountOption]) -> Vec<EngineRow> {
    let mut rows = Vec::new();
    for e in engines {
        let row = |account: Option<AccountOption>| EngineRow { engine: e.id.clone(), name: e.name.clone(), account };
        let own: Vec<_> = accounts.iter().filter(|a| a.engine == e.id).cloned().collect();
        if own.is_empty() {
            rows.push(row(None));
        } else {
            rows.extend(own.into_iter().map(|a| row(Some(a))));
        }
    }
    rows
}

/// État du choix pour une nouvelle session. Un moteur indisponible reste
/// sélectionnable pour accéder à sa configuration, sans requête au survol. Un moteur que
/// l'organisation refuse le reste aussi : la phrase sous le champ dit alors par qui.
fn start_hint(store: &AgentsStore, engine: &EngineDescriptor, account: Option<&str>) -> Option<&'static str> {
    use inser_agents::defaults::{Readiness, needs_instance, ready_instances_of};

    if store.engine_lock(&engine.id, account).is_some() {
        return Some(tr("Not allowed", "Non autorisé"));
    }
    if engine.is_api() {
        let p = &store.providers;
        let instances = p.instances.as_deref();
        return (!p.loading && p.error.is_none() && needs_instance(Some(engine), instances) == Some(true)
            && ready_instances_of(&engine.id, instances).is_empty())
            .then(|| tr("No ready instance", "Aucune instance prête"));
    }
    if store.is_bash() {
        return None;
    }
    match store.start_readiness(engine, account) {
        Readiness::Disabled => Some(tr("Disabled", "Désactivé")),
        Readiness::Program => Some(tr("Setup needed", "À configurer")),
        Readiness::SignIn => Some(tr("Sign in", "À connecter")),
        Readiness::Pending | Readiness::Unknown | Readiness::Usable => None,
    }
}

/// Deux puces, chacune avec son menu : l'agent (moteur), puis le modèle et son effort.
#[derive(IntoElement)]
pub struct ModelPicker {
    /// Le nom du modèle attend la lecture du catalogue.
    loading: bool,
    id: ElementId,
    engines: Vec<EngineDescriptor>,
    engine: String,
    models: Option<Vec<ModelInfo>>,
    info: Option<ModelInfo>,
    unlisted_model: Option<String>,
    effort: Option<String>,
    picked_effort: Option<String>,
    on_change: OnChoice,
    on_engine: Option<OnEngine>,
    /// Les comptes proposés sous leur moteur ([`account_options`]), et celui du moteur affiché.
    accounts: Vec<AccountOption>,
    account: Option<String>,
    on_account: Option<OnAccount>,
    fast: bool,
    on_fast: Option<OnFast>,
    block: bool,
    /// Le moteur par son seul logo, sans son nom (compositeur du fil).
    icon_only: bool,
    compact: bool,
    /// Le sélecteur du « Composer Panel » de BoardUI : une seule puce (le nom du modèle), et un
    /// menu au rail des moteurs à gauche, l'effort dans une puce de la ligne choisie.
    panel: bool,
    /// Les moteurs du rail qui ne se choisissent pas, avec la raison (agent natif, moteur API…).
    unavailable: Vec<(String, SharedString)>,
    new_session: Option<Entity<AgentsStore>>,
    /// Le libellé d'accessibilité et l'aide de la puce du moteur, à la place des défauts
    /// (`Agent : …`, ou [`engine_locked`] pour un moteur fixé).
    engine_tip: Option<SharedString>,
    /// Le moteur affiché n'est pas encore celui de la session : il part avec le prochain message.
    engine_pending: bool,
    side: MenuSide,
    align: MenuAlign,
    empty: SharedString,
    menu: Option<Entity<MenuState>>,
}

impl ModelPicker {
    /// `models` : `None` tant que le catalogue charge. Sans [`Self::on_engine`], le moteur est fixé.
    pub fn new(
        id: impl Into<ElementId>,
        engines: Vec<EngineDescriptor>,
        engine: impl Into<String>,
        state: &ModelChoiceState,
        on_change: impl Fn(ModelChoice, &mut Window, &mut App) + 'static,
    ) -> Self {
        let engine = engine.into();
        let unlisted_model = if state.opencode_notice(&engine).is_some() && !state.loading {
            Some(tr("Model unavailable", "Modèle indisponible").into())
        } else {
            state.model.clone().filter(|id| state.info.is_none() && id.starts_with("claude-"))
        };
        Self {
            id: id.into(),
            engines,
            engine,
            models: state.models.clone(),
            info: state.info.clone(),
            unlisted_model,
            effort: state.effort.clone(),
            picked_effort: state.picked_effort.clone(),
            on_change: Rc::new(on_change),
            on_engine: None,
            accounts: Vec::new(),
            account: None,
            on_account: None,
            fast: false,
            on_fast: None,
            block: false,
            icon_only: false,
            compact: false,
            panel: false,
            unavailable: Vec::new(),
            new_session: None,
            engine_tip: None,
            engine_pending: false,
            side: MenuSide::Top,
            align: MenuAlign::End,
            loading: state.loading,
            empty: state.refusal.clone().map_or_else(
                || tr("This engine has no models available", "Aucun modèle proposé par ce moteur").into(),
                SharedString::from,
            ),
            menu: None,
        }
    }

    /// Le moteur se choisit (nouvelle session).
    pub fn on_engine(mut self, f: impl Fn(String, &mut Window, &mut App) + 'static) -> Self {
        self.on_engine = Some(Rc::new(f));
        self
    }

    /// Les comptes proposés dans le menu « Agent » et celui du moteur affiché ; `f` reçoit le
    /// moteur et le compte choisis. Sans compte à proposer, rien ne change.
    pub fn accounts(
        mut self,
        accounts: Vec<AccountOption>,
        shown: Option<String>,
        f: impl Fn(String, String, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.accounts = accounts;
        self.account = shown;
        self.on_account = Some(Rc::new(f));
        self
    }

    /// Le nom du compte affiché, quand son moteur en propose plusieurs.
    fn account_label(&self) -> Option<String> {
        let shown = self.account.as_deref()?;
        self.accounts.iter().find(|a| a.engine == self.engine && a.id == shown).map(|a| a.label.clone())
    }

    /// Le mode rapide : son état et sa bascule (en tête de la section Effort, pour un modèle qui
    /// en a un). Sans lui, pas d'interrupteur (réglages par défaut).
    pub fn fast(mut self, on: bool, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.fast = on;
        self.on_fast = Some(Rc::new(f));
        self
    }

    /// Les puces remplissent le champ qui les entoure (formulaire, réglages).
    pub fn block(mut self, block: bool) -> Self {
        self.block = block;
        self
    }

    /// Priorité au modèle dans les volets étroits. L'effort reste dans le menu et le nom accessible.
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// Le moteur par son seul logo : son nom reste dans le libellé d'accessibilité.
    pub fn engine_icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }

    /// Le sélecteur du « Composer Panel » (compositeur du fil) : voir le champ `panel`.
    pub fn composer_panel(mut self, panel: bool) -> Self {
        self.panel = panel;
        self
    }

    pub fn for_new_session(mut self, store: Entity<AgentsStore>) -> Self {
        self.new_session = Some(store);
        self
    }

    /// Les moteurs du rail qui ne se choisissent pas pour cette session, avec la raison : ils y
    /// restent, grisés, pour qu'on sache pourquoi.
    pub fn unavailable_engines(mut self, unavailable: Vec<(String, SharedString)>) -> Self {
        self.unavailable = unavailable;
        self
    }

    /// Le libellé d'accessibilité et l'aide de la puce du moteur (compositeur d'une session :
    /// pourquoi le moteur est fixé, ou qu'il change au prochain message).
    pub fn engine_tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.engine_tip = Some(tip.into());
        self
    }

    /// Le moteur affiché part avec le prochain message (un point le dit, comme pour le mode).
    pub fn engine_pending(mut self, pending: bool) -> Self {
        self.engine_pending = pending;
        self
    }

    pub fn side(mut self, side: MenuSide) -> Self {
        self.side = side;
        self
    }

    pub fn align(mut self, align: MenuAlign) -> Self {
        self.align = align;
        self
    }

    /// Texte d'un catalogue vide.
    pub fn empty(mut self, text: impl Into<SharedString>) -> Self {
        self.empty = text.into();
        self
    }

    /// L'état d'ouverture du menu des modèles, gardé par l'appelant (pour l'ouvrir d'ailleurs :
    /// commande `/model`).
    pub fn menu(mut self, menu: Entity<MenuState>) -> Self {
        self.menu = Some(menu);
        self
    }
}

/// Le cadre commun aux deux puces. `interactive` : survol et curseur (pas pour un moteur fixé).
fn chip_frame(id: &'static str, open: bool, block: bool, interactive: bool, th: &ThreadTheme, t: &Tokens) -> Stateful<Div> {
    let (th, t) = (*th, *t);
    let fg80 = alpha(th.foreground, 0.8);
    div()
        .id(id)
        .when(interactive, |d| d.on_mouse_down(gpui_kit::MouseButton::Left, |_, w, _| w.prevent_default()))
        .flex()
        .min_w_0()
        .map(|d| if block { d.h_full() } else { d.h(th.rem(if th.studio { 1.5 } else { 1.75 })) })
        .items_center()
        .gap(px(if th.studio { 4.0 } else { 6.0 }))
        .pl(px(if th.studio { 6.0 } else { 8.0 }))
        .pr(px(if th.studio { 4.0 } else { 6.0 }))
        .rounded(px(if th.studio && !block { 6.0 } else { 8.0 }))
        .map(|d| {
            if block {
                // Champ de formulaire : texte et survol de la liste déroulante de l'app.
                d.th_role(typography::INPUT, &th)
                    .text_color(t.fg)
                    .when(interactive, |d| d.cursor_pointer().when(open, |d| d.bg(t.chrome_hover)).hover(move |s| s.bg(t.chrome_hover)))
            } else {
                let (hover, fg) = (th.accent, th.foreground);
                // Contrôle de la barre du compositeur : 13 px medium.
                d.th_role(typography::BUTTON.weight(FontWeight::MEDIUM), &th)
                    .text_color(if open { fg } else { fg80 })
                    .when(interactive, |d| d.cursor_pointer().when(open, |d| d.bg(hover)).hover(move |s| s.bg(hover).text_color(fg)))
            }
        })
}

fn chevron(fill: bool, block: bool, th: &ThreadTheme, t: &Tokens) -> Div {
    div()
        .flex_none()
        .when(fill, |d| d.ml_auto())
        .text_color(if block { t.fg_muted } else { th.muted_fg })
        .child(Icon::new(Lucide::ChevronDown).with_size(th.rem(0.875)))
}

fn section_label(text: &'static str, th: &ThreadTheme) -> Div {
    div().px(px(6.0)).py(px(3.0)).th_role(typography::MENU_GROUP_LABEL, th).text_color(th.muted_fg).child(text)
}

fn separator(th: &ThreadTheme) -> Div {
    div().h(px(1.0)).mx(px(-4.0)).my(px(4.0)).bg(alpha(th.veil, 0.08))
}

/// Une ligne à bouton radio d'un menu (moteur ou modèle).
fn option_row(id: SharedString, name: String, checked: bool, active: bool, th: &ThreadTheme) -> Stateful<Div> {
    let veil = th.veil;
    div()
        .id(id)
        .role(gpui_kit::Role::RadioButton)
        .aria_label(name)
        .aria_toggled(if checked { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
        .flex()
        .w_full()
        .h(px(26.0))
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(6.0))
        .rounded(px(6.0))
        .text_color(th.foreground)
        .cursor_pointer()
        .when(active, |d| d.bg(alpha(veil, 0.05)))
        .hover(move |s| s.bg(alpha(veil, 0.05)))
}

fn radio(checked: bool, th: &ThreadTheme) -> Div {
    div()
        .flex_none()
        .size(px(12.0))
        .rounded_full()
        .map(|d| if checked { d.border(px(3.5)).border_color(th.primary) } else { d.border(px(1.5)).border_color(alpha(th.veil, 0.28)) })
}

impl RenderOnce for ModelPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let t = *cx.tokens();
        let menu = self.menu.clone().unwrap_or_else(|| {
            window.use_keyed_state(ElementId::Name(format!("{:?}-menu", self.id).into()), cx, |_, cx| MenuState::new(cx))
        });
        let engine_menu = window.use_keyed_state(ElementId::Name(format!("{:?}-engine-menu", self.id).into()), cx, |_, cx| MenuState::new(cx));
        let open = menu.read(cx).open;
        let engine_open = engine_menu.read(cx).open;
        let today = model_age::today();
        let hidden = ModelVisibilityStore::global(cx).read(cx).hidden_of(&self.engine).map(<[String]>::to_vec);
        let hidden = hidden_with_retired(self.models.as_deref().unwrap_or_default(), hidden.as_deref(), today);
        let listed = self.models.as_ref().map(|m| visible_models(m, Some(&hidden), self.info.as_ref().map(|i| i.id.as_str())));
        // Seuls les masqués par l'utilisateur sont comptés : un retiré ne se réaffiche pas.
        let masked = match (&self.models, &listed) {
            (Some(m), Some(l)) => m.iter().filter(|x| !model_age::is_retired(&x.id, today) && !l.iter().any(|y| y.id == x.id)).count(),
            _ => 0,
        };
        let descriptor = self.engines.iter().find(|e| e.id == self.engine);
        let engine_name = descriptor
            .map(|d| d.name.clone())
            .unwrap_or_else(|| if self.engine.is_empty() { tr("Choose an engine", "Choisir un moteur").into() } else { self.engine.clone() });
        let name = self.info.as_ref().map(|i| &i.name).or(self.unlisted_model.as_ref()).cloned().unwrap_or_else(|| tr("Model", "Modèle").into());
        let account = self.account_label();
        let engine_name = match &account {
            Some(account) => format!("{engine_name} · {account}"),
            None => engine_name,
        };
        let title: SharedString = summary(&engine_name, &name, self.effort.as_deref()).into();
        let block = self.block;
        if self.panel {
            return self.panel_picker(&menu, listed, masked, name, title, window, cx);
        }

        // Agent : une puce qui ouvre la liste des moteurs, ou un simple libellé quand il est fixé.
        let short = compact_engine_name(&self.engine, &engine_name);
        // Par son seul logo, un moteur à plusieurs comptes garde le nom du compte : c'est lui qui change.
        let engine_label = match (self.icon_only, &account) {
            (false, _) => Some(short.to_owned()),
            (true, Some(account)) if !self.compact => Some(account.clone()),
            (true, _) => None,
        }
        .map(|label| div().min_w_0().max_w(th.rem(if account.is_some() { 11.0 } else { 8.0 })).truncate().child(label));
        // Choisi, pas encore parti : un point après le logo, l'aide dit le moteur de la session.
        let pending_dot = self.engine_pending.then(|| div().size(px(6.0)).flex_none().rounded_full().bg(th.primary));
        let engine_part = match self.on_engine.clone() {
            None => {
                let tip: SharedString = self.engine_tip.clone().unwrap_or_else(|| engine_locked().into());
                let label: SharedString = match &self.engine_tip {
                    Some(t) => format!("{engine_name} · {t}").into(),
                    None => engine_name.clone().into(),
                };
                chip_frame("engine-chip", false, block, false, &th, &t)
                    .flex_shrink(1.0)
                    // Un libellé, pas un bouton : lu avec la raison pour laquelle il est figé.
                    .role(gpui_kit::Role::Label)
                    .aria_label(label)
                    .text_color(th.muted_fg)
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .child(provider_icon(&self.engine, 14.0, th.foreground, cx))
                    .children(engine_label)
                    .test_support()
                    .into_any_element()
            }
            Some(on_engine) => {
                let toggle = engine_menu.clone();
                let label: SharedString = self.engine_tip.clone().unwrap_or_else(|| tr_format!("Agent: {engine_name}", "Agent : {engine_name}").into());
                let tip = self.engine_tip.clone().or_else(|| (self.icon_only || short != engine_name).then(|| engine_name.clone().into()));
                let chip = chip_frame("engine-chip", engine_open, block, true, &th, &t)
                    .role(gpui_kit::Role::Button)
                    .aria_label(label)
                    .aria_expanded(engine_open)
                    // L'infobulle se tait menu ouvert : elle le recouvrirait.
                    .when_some(tip.filter(|_| !engine_open), |d, tip| {
                        d.tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    })
                    .on_click(move |_, window, cx| {
                        toggle.update(cx, |m, cx| m.toggle_popup(None, window, cx))
                    })
                    .child(provider_icon(&self.engine, 14.0, th.foreground, cx))
                    .children(engine_label)
                    .children(pending_dot)
                    .when(!self.compact, |d| d.child(chevron(false, block, &th, &t)))
                    .test_support();
                let popover = engine_open.then(|| self.engine_popover(&engine_menu, on_engine, &th, cx));
                div().relative().flex().min_w_0().flex_shrink(if self.compact { 0. } else { 1. })
                    .when(block, |d| d.h_full()).child(chip).children(popover).into_any_element()
            }
        };

        // Sans moteur identifié dans le journal, aucun catalogue ne peut encore être lu.
        if self.engine.is_empty() {
            return engine_part;
        }

        // Le nom complet reste accessible si la puce le tronque.
        let fast_on = self.fast && self.on_fast.is_some() && self.info.as_ref().is_some_and(|i| i.fast.is_some());
        let toggle = menu.clone();
        // Le logo suffit à identifier le fournisseur quand la largeur manque.
        let name = if self.compact { name.strip_prefix("Claude ").unwrap_or(&name).to_owned() } else { name };
        let model_chip = chip_frame("model-chip", open, block, true, &th, &t)
            .when(self.compact, |d| d.gap(px(3.)).px(px(3.)))
            .role(gpui_kit::Role::Button)
            .aria_label(title)
            .aria_expanded(open)
            .max_w_full()
            .flex_shrink(1.0)
            .when(block, |d| d.w_full().justify_start())
            .on_click(move |_, window, cx| {
                toggle.update(cx, |m, cx| m.toggle_popup(None, window, cx))
            })
            .when(fast_on, |d| d.child(div().flex_none().text_color(th.primary).child(Icon::new(Lucide::Zap).with_size(th.rem(0.8125)))))
            .child(div().min_w_0().max_w(th.rem(12.0)).truncate().map(|d| {
                if self.loading { d.child(inser_ui::primitives::skeleton("model-name-loading", div().h(px(12.0)).w(px(72.0)), cx)) } else if open { d.child(name) } else { d.child(crate::widgets::overflow_text("model-name", name)) }
            }))
            .when_some(self.effort.clone().filter(|_| !self.compact), |d, e| {
                d.child(div().flex_none().font_weight(FontWeight::NORMAL).text_color(th.muted_fg).child(format!("· {}", effort_label(&e))))
            })
            .child(chevron(block, block, &th, &t))
            .test_support();
        let popover = open.then(|| self.model_popover(&menu, listed, masked, &th, cx));
        let model_part = div()
            .relative()
            .flex()
            .min_w_0()
            .flex_shrink(1.0)
            .when(block, |d| d.flex_1().h_full())
            .child(model_chip)
            .children(popover);

        div()
            .flex()
            .min_w_0()
            .flex_shrink(1.0)
            .items_center()
            .when(!block, |d| d.gap(px(2.0)))
            .when(block, |d| d.w_full().h_full())
            .child(engine_part)
            .when(block, |d| d.child(div().flex_none().w(px(1.0)).h(px(16.0)).bg(t.hairline)))
            .child(model_part)
            .into_any_element()
    }
}

impl ModelPicker {
    fn engine_popover(&self, menu: &Entity<MenuState>, on_engine: OnEngine, th: &ThreadTheme, cx: &mut App) -> AnyElement {
        let th = *th;
        let active = menu.read(cx).active;
        let accounts = if self.on_account.is_some() { self.accounts.as_slice() } else { &[] };
        let list = engine_rows(self.engines.iter().filter(|e| !e.trial || e.id == self.engine), accounts);
        let (current, shown) = (self.engine.clone(), self.account.clone());
        let is_current = move |row: &EngineRow| row.engine == current && row.account.as_ref().is_none_or(|a| Some(&a.id) == shown.as_ref());
        let pick: OnPick = {
            let (rows, menu, on_account, is_current) = (list.clone(), menu.clone(), self.on_account.clone(), is_current.clone());
            Rc::new(move |i, w, cx| {
                let Some(row) = rows.get(i) else { return };
                menu.update(cx, |m, cx| m.close(None, w, cx));
                if is_current(row) {
                    return;
                }
                match (&row.account, &on_account) {
                    (Some(a), Some(on_account)) => on_account(a.engine.clone(), a.id.clone(), w, cx),
                    _ => on_engine(row.engine.clone(), w, cx),
                }
            })
        };
        let hints: Vec<_> = list.iter().map(|row| {
            let store = self.new_session.as_ref()?.read(cx);
            let engine = self.engines.iter().find(|e| e.id == row.engine)?;
            start_hint(store, engine, row.account.as_ref().map(|a| a.id.as_str()))
        }).collect();
        // Un compte et une remarque sur la même ligne : les deux restent lisibles.
        let both = list.iter().zip(&hints).any(|(row, hint)| row.account.is_some() && hint.is_some());
        let width = if both { 336.0 } else if hints.iter().any(Option::is_some) { 272.0 } else if list.iter().any(|r| r.account.is_some()) { 248.0 } else { 196.0 };
        let rows = div().flex().flex_col().children(list.iter().enumerate().map(|(i, row)| {
            let checked = is_current(row);
            let pick = pick.clone();
            let (id, label) = match &row.account {
                Some(a) => (format!("engine-{}-{}", row.engine, a.id), format!("{} · {}", row.name, a.label)),
                None => (format!("engine-{}", row.engine), row.name.clone()),
            };
            let hint = hints[i];
            let label = if let Some(hint) = hint { format!("{label} · {hint}") } else { label };
            option_row(id.into(), label, checked, active == Some(i), &th)
                .on_click(move |_, w, cx| pick(i, w, cx))
                .child(provider_icon(&row.engine, 12.0, th.foreground, cx))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .flex_1()
                        .gap(px(6.0))
                        .child(div().min_w_0().truncate().child(row.name.clone()))
                        .children(row.account.as_ref().map(|a| div().min_w_0().truncate().text_color(th.muted_fg).child(a.label.clone()))),
                )
                .children(hint.map(|s| div().flex_none().text_size(th.text(size::XS)).text_color(th.muted_fg).child(s)))
                .child(radio(checked, &th))
                .test_support()
        }));
        // Dans un champ, la puce de l'agent est à gauche : son menu s'ouvre vers la droite.
        let align = if self.block { MenuAlign::Start } else { self.align };
        self.panel("engine-picker", menu, th.text(width), align, list.len(), pick, &th, vec![section_label("Agent", &th).into_any_element(), rows.into_any_element()], cx)
    }

    /// Un changement de modèle sans cran choisi laisse le catalogue du nouveau modèle
    /// donner son défaut, y compris si l'ancien défaut était un cran compatible.
    fn model_pick(&self, menu: &Entity<MenuState>, listed: Option<&[ModelInfo]>) -> OnPick {
        let choices: Vec<_> = listed.unwrap_or_default().iter().map(|m| ModelChoice {
            model: Some(m.id.clone()),
            effort: self.picked_effort.clone().filter(|e| m.efforts.contains(e)),
        }).collect();
        let (menu, on_change) = (menu.clone(), self.on_change.clone());
        Rc::new(move |i, w, cx| {
            let Some(choice) = choices.get(i) else { return };
            menu.update(cx, |s, cx| s.close(None, w, cx));
            on_change(choice.clone(), w, cx);
        })
    }

    fn model_popover(&self, menu: &Entity<MenuState>, listed: Option<Vec<ModelInfo>>, masked: usize, th: &ThreadTheme, cx: &mut App) -> AnyElement {
        let th = *th;
        let active = menu.read(cx).active;
        let veil = th.veil;
        let empty = |text: String| div().px(px(8.0)).py(px(6.0)).text_size(th.text(size::XS)).text_color(th.muted_fg).child(text);
        let pick = self.model_pick(menu, listed.as_deref());

        let models = match &listed {
            None => empty(tr("Loading…", "Chargement…").into()).into_any_element(),
            Some(l) if l.is_empty() => empty(self.empty.to_string()).into_any_element(),
            Some(l) => {
                div()
                    .flex()
                    .flex_col()
                    .children(l.iter().enumerate().map(|(i, m)| {
                        let selected = self.info.as_ref().is_some_and(|x| x.id == m.id);
                        let pick = pick.clone();
                        option_row(format!("model-{}", m.id).into(), m.name.clone(), selected, active == Some(i), &th)
                            .on_click(move |_, w, cx| pick(i, w, cx))
                            .child(div().min_w_0().flex_1().truncate().child(m.name.clone()))
                            .when(m.fast.is_some(), |d| {
                                d.child(div().flex_none().text_color(alpha(th.muted_fg, 0.6)).child(Icon::new(Lucide::Zap).with_size(th.rem(0.75))))
                            })
                            .child(radio(selected, &th))
                            .test_support()
                    }))
                    .into_any_element()
            }
        };

        // Effort : en tête, l'interrupteur du mode rapide (coupé par défaut ; pour un modèle qui en a
        // un), puis le contrôle segmenté aux crans nommés ; un cran que le modèle ne propose pas
        // reste visible, éteint.
        let effort_block = self.info.as_ref().and_then(|info| {
            let notches = effort_notches(&info.efforts);
            let fast_toggle = info.fast.clone().zip(self.on_fast.clone());
            if notches.is_empty() && fast_toggle.is_none() {
                return None;
            }
            let at = notch_of(&info.efforts, self.effort.as_deref());
            let fg = th.foreground;
            let fast_on = self.fast && fast_toggle.is_some();
            let header = div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(6.0))
                .pt(px(3.0))
                .pb(px(3.0))
                .th_role(typography::MENU_GROUP_LABEL, &th)
                .text_color(th.muted_fg)
                .when_some(fast_toggle, |d, (tier, on_fast)| {
                    let tip: SharedString =
                        if tier.description.is_empty() { tr("Fast mode", "Mode rapide").into() } else { tr_format!("Fast mode: {}", "Mode rapide : {}", tier.description).into() };
                    let primary = th.primary;
                    d.child(
                        div()
                            .id("fast-toggle")
                            .role(gpui_kit::Role::Switch)
                            .aria_label(tr("Fast mode", "Mode rapide"))
                            .aria_toggled(if fast_on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                            .flex()
                            .flex_none()
                            .size(px(20.0))
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .map(|d| {
                                if fast_on {
                                    d.bg(alpha(primary, 0.16)).text_color(primary)
                                } else {
                                    d.bg(alpha(veil, 0.06)).text_color(th.muted_fg).hover(move |s| s.bg(alpha(veil, 0.10)).text_color(fg))
                                }
                            })
                            .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                            .on_click(move |_, w, cx| on_fast(!fast_on, w, cx))
                            .child(Icon::new(Lucide::Zap).with_size(th.rem(0.75))),
                    )
                })
                .child(match (fast_on, notches.is_empty()) {
                    (true, _) => div().text_color(fg).child(tr("Fast", "Rapide")),
                    (false, true) => div().child(tr("Fast mode", "Mode rapide")),
                    (false, false) => div().child("Effort"),
                });
            let segments = (!notches.is_empty()).then(|| {
                    div().flex().gap(px(2.0)).p(px(2.0)).mb(px(2.0)).rounded(px(8.0)).bg(alpha(veil, 0.04)).children(notch_labels().iter().enumerate().map(
                        |(i, label)| {
                            let value = notches.get(i).cloned().flatten();
                            let checked = Some(i) == at;
                            let name: SharedString = match &value {
                                Some(v) => format!("{label} ({v})").into(),
                                None => tr_format!("{label} isn’t available for {}", "{label} : non proposé par {}", info.name).into(),
                            };
                            let (on_change, model) = (self.on_change.clone(), info.id.clone());
                            div()
                                .id(("notch", i))
                                .role(gpui_kit::Role::RadioButton)
                                .aria_label(name.clone())
                                .aria_toggled(if checked { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                                .flex()
                                // Chaque cran part de son libellé : à largeurs égales, « Medium » était coupé.
                                .flex_auto()
                                .min_w_0()
                                .h(px(22.0))
                                .items_center()
                                .justify_center()
                                .px(px(4.0))
                                .rounded(px(5.0))
                                // Sélecteur segmenté : 12 / 16 px, medium sur le cran choisi.
                                .th_role(typography::TAB_COMPACT.weight(FontWeight::NORMAL), &th)
                                .map(|d| match (&value, checked) {
                                    (_, true) => d.bg(alpha(veil, 0.10)).text_color(fg).font_weight(typography::TAB_COMPACT.rendered_weight()),
                                    (None, _) => d.text_color(alpha(th.muted_fg, 0.45)).tooltip(move |w, cx| inser_ui::primitives::tooltip(name.clone(), w, cx)),
                                    (Some(_), _) => d.text_color(th.muted_fg).cursor_pointer().hover(move |s| s.bg(alpha(veil, 0.05)).text_color(fg)),
                                })
                                .when_some(value.filter(|_| !checked), |d, v| {
                                    d.on_click(move |_, w, cx| on_change(ModelChoice { model: Some(model.clone()), effort: Some(v.clone()) }, w, cx))
                                })
                                .child(div().min_w_0().truncate().child(*label))
                                .test_support()
                        },
                    ))
            });
            Some(div().child(separator(&th)).child(header).children(segments))
        });

        let count = listed.as_ref().map_or(0, Vec::len);
        let mut children = vec![section_label(tr("Models", "Modèles"), &th).into_any_element(), models];
        if let Some(text) = masked_text(masked) {
            children.push(empty(text).into_any_element());
        }
        children.extend(effort_block.map(IntoElement::into_any_element));
        // Largeur à l'échelle du texte : à 17 px, les crans d'effort (12 px) tiennent encore.
        self.panel("model-picker", menu, th.text(if self.compact { 248. } else { 208. }), self.align, count, pick, &th, children, cx)
    }

    /// Le panneau flottant d'un menu, ancré à sa puce, avec la navigation au clavier.
    #[allow(clippy::too_many_arguments)]
    fn panel(
        &self,
        id: &'static str,
        menu: &Entity<MenuState>,
        width: Pixels,
        align: MenuAlign,
        count: usize,
        pick: OnPick,
        th: &ThreadTheme,
        children: Vec<AnyElement>,
        cx: &App,
    ) -> AnyElement {
        let th = *th;
        let veil = th.veil;
        let focus = menu.read(cx).focus.clone();
        let (key_menu, close_menu) = (menu.clone(), menu.clone());
        let trigger = TriggerBounds::default();
        let over_trigger = trigger.clone();
        let corner = match (self.side, align) {
            (MenuSide::Top, MenuAlign::Start) => Anchor::BottomLeft,
            (MenuSide::Top, MenuAlign::End) => Anchor::BottomRight,
            (MenuSide::Bottom, MenuAlign::Start) => Anchor::TopLeft,
            (MenuSide::Bottom, MenuAlign::End) => Anchor::TopRight,
        };
        let offset = if self.side == MenuSide::Top { point(px(0.0), px(-8.0)) } else { point(px(0.0), px(8.0)) };
        let panel = div()
            .id(id)
            .key_context("AgentsOverlay AgentsMenu")
            .track_focus(&focus)
            // Le menu masque ce qu'il recouvre : la molette n'y fait pas défiler le fil.
            .occlude()
            .flex()
            .w(width)
            .border_1()
            .text_color(th.foreground)
            .map(|d| {
                if self.panel {
                    // Le menu du « Composer Panel » : rail à gauche, modèles à droite ; 14 / 20 px medium.
                    d.rounded(px(16.0))
                        .bg(th.panel_card)
                        .border_color(th.panel_line)
                        .shadow(panel_shadow(&th))
                        .th_role(typography::BUTTON_PRIMARY, &th)
                } else {
                    d.flex_col()
                        .p(px(4.0))
                        .rounded(px(10.0))
                        .bg(th.popover)
                        .border_color(alpha(veil, 0.10))
                        .shadow(vec![
                            BoxShadow { color: th.shadow.into(), offset: point(px(0.0), px(18.0)), blur_radius: px(44.0), spread_radius: px(-18.0), inset: false },
                            BoxShadow { color: th.shadow_soft.into(), offset: point(px(0.0), px(4.0)), blur_radius: px(12.0), spread_radius: px(-4.0), inset: false },
                        ])
                        .th_role(typography::MENU_ITEM, &th)
                }
            })
            // Le déclencheur est épargné : son clic referme le menu (voir `TriggerBounds`).
            .on_mouse_down_out(move |e: &MouseDownEvent, w, cx| {
                if over_trigger.get().contains(&e.position) {
                    return;
                }
                close_menu.update(cx, |m, cx| {
                    m.close(None, w, cx);
                    cx.notify();
                })
            })
            .on_key_down(move |e: &KeyDownEvent, w, cx| {
                let key = e.keystroke.key.as_str();
                match key {
                    "escape" | "tab" => key_menu.update(cx, |m, cx| {
                        m.close(None, w, cx);
                        cx.notify();
                    }),
                    "down" | "up" if count > 0 => key_menu.update(cx, |m, cx| {
                        let step = if key == "down" { 1 } else { -1 };
                        m.active = crate::widgets::menu::step_index(&vec![true; count], m.active, step);
                        cx.notify();
                    }),
                    "enter" | "space" => {
                        let Some(i) = key_menu.read(cx).active else { return };
                        pick(i, w, cx);
                    }
                    _ => return,
                }
                cx.stop_propagation();
            })
            .children(children);
        let anchor = div().absolute().size_0().map(|d| match self.side {
            MenuSide::Top => d.top_0(),
            MenuSide::Bottom => d.bottom_0(),
        });
        let anchor = match align {
            MenuAlign::Start => anchor.left_0(),
            MenuAlign::End => anchor.right_0(),
        };
        trigger_layer(trigger)
            .child(anchor.child(deferred(anchored().anchor(corner).offset(offset).snap_to_window_with_margin(px(8.0)).child(panel)).with_priority(2)))
            .into_any_element()
    }
}

/// Le dégradé du bouton principal du panneau (`bg-button-primary` de BoardUI : du bleu 500 au
/// bleu 600) : de la couleur principale éclaircie à elle-même, de haut en bas.
pub fn panel_primary_fill(th: &ThreadTheme) -> gpui_kit::Background {
    gpui_kit::linear_gradient(
        180.0,
        gpui_kit::linear_color_stop(inser_ui::tokens::mix(th.primary, 0.82, gpui_kit::white().into()), 0.0),
        gpui_kit::linear_color_stop(th.primary, 1.0),
    )
}

/// Le bouton radio du panneau (14 px) : vide, un disque au filet fin ; choisi, le dégradé
/// principal et un point blanc de 5 px.
fn panel_radio(checked: bool, th: &ThreadTheme) -> Div {
    let size = th.rem(0.75);
    div()
        .flex()
        .flex_none()
        .size(size)
        .items_center()
        .justify_center()
        .rounded_full()
        .map(|d| {
            if checked {
                d.bg(panel_primary_fill(th)).child(div().size(th.rem(4.0 / 16.0)).rounded_full().bg(gpui_kit::white()))
            } else {
                d.bg(th.panel_card).border(px(0.5)).border_color(th.panel_line).shadow(vec![BoxShadow {
                    color: gpui_kit::black().opacity(if th.light { 0.05 } else { 0.18 }),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
            }
        })
}

/// Les ombres d'un menu flottant du panneau (`shadow-sm` de BoardUI).
fn panel_shadow(th: &ThreadTheme) -> Vec<BoxShadow> {
    let dark = if th.light { 1.0 } else { 3.0 };
    vec![
        BoxShadow { color: gpui_kit::black().opacity(0.04 * dark), offset: point(px(0.0), px(1.0)), blur_radius: px(2.0), spread_radius: px(0.0), inset: false },
        BoxShadow { color: gpui_kit::black().opacity(0.02 * dark), offset: point(px(0.0), px(4.0)), blur_radius: px(8.0), spread_radius: px(0.0), inset: false },
    ]
}

impl ModelPicker {
    /// La puce et le menu du « Composer Panel ».
    #[allow(clippy::too_many_arguments)]
    fn panel_picker(
        &self,
        menu: &Entity<MenuState>,
        listed: Option<Vec<ModelInfo>>,
        masked: usize,
        name: String,
        title: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let th = ThreadTheme::get(cx);
        let open = menu.read(cx).open;
        // L'effort se règle dans un second menu, ouvert depuis la ligne du modèle choisi ; il se
        // referme avec le menu des modèles.
        let effort_open = window.use_keyed_state(ElementId::Name(format!("{:?}-effort", self.id).into()), cx, |_, _| false);
        if !open && *effort_open.read(cx) {
            effort_open.update(cx, |o, _| *o = false);
        }
        let fast_on = self.fast && self.on_fast.is_some() && self.info.as_ref().is_some_and(|i| i.fast.is_some());
        let (row, muted, fg) = (th.panel_row, th.panel_muted, th.foreground);
        let toggle = menu.clone();
        let tip = title.clone();
        // La puce : le nom du modèle et un chevron, en gris ; 32 px de haut, rayon 12.
        let chip = div()
            .id("model-chip")
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, w, _| w.prevent_default())
            .role(gpui_kit::Role::Button)
            .aria_label(title)
            .aria_expanded(open)
            .flex()
            .min_w_0()
            .flex_shrink(1.0)
            .h(th.rem(2.0))
            .items_center()
            .gap(px(2.0))
            .pl(px(8.0))
            .pr(px(4.0))
            .rounded(th.rem(0.75))
            .th_role(typography::BUTTON_PRIMARY, &th)
            .text_color(if open { fg } else { muted })
            .cursor_pointer()
            .when(open, |d| d.bg(row))
            .hover(move |s| s.bg(row))
            .when(!open, |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx)))
            .on_click(move |_, window, cx| {
                toggle.update(cx, |m, cx| m.toggle_popup(None, window, cx))
            })
            .when(fast_on, |d| d.child(div().flex_none().text_color(th.primary).child(Icon::new(Lucide::Zap).with_size(th.rem(0.8125)))))
            .child(div().min_w_0().max_w(th.rem(12.0)).px(px(2.0)).truncate().child(name))
            // Le moteur choisi n'est pas encore parti : un point, l'aide dit celui de la session.
            .when(self.engine_pending, |d| d.child(div().size(px(6.0)).flex_none().rounded_full().bg(th.primary)))
            .child(div().flex_none().child(Icon::new(if open { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(th.rem(1.125))));
        let popover = open.then(|| self.panel_popover(menu, &effort_open, listed, masked, &th, cx));
        div().relative().flex().min_w_0().flex_shrink(1.0).child(chip).children(popover).into_any_element()
    }

    /// Le menu du panneau : le rail des moteurs, puis les modèles du moteur affiché.
    fn panel_popover(
        &self,
        menu: &Entity<MenuState>,
        effort_open: &Entity<bool>,
        listed: Option<Vec<ModelInfo>>,
        masked: usize,
        th: &ThreadTheme,
        cx: &mut App,
    ) -> AnyElement {
        let th = *th;
        let active = menu.read(cx).active;
        let (row, muted, fg) = (th.panel_row, th.panel_muted, th.foreground);
        let pick = self.model_pick(menu, listed.as_deref());

        // Le rail : un logo par moteur, le moteur affiché sur une pastille. Un moteur qui ne se
        // choisit pas (moteur de la session fixé, agent natif…) reste visible, grisé, avec la raison.
        let locked: Option<SharedString> = self.on_engine.is_none().then(|| self.engine_tip.clone().unwrap_or_else(|| engine_locked().into()));
        let engines: Vec<(String, String, Option<SharedString>)> = self
            .engines
            .iter()
            .filter(|e| !e.trial || e.id == self.engine)
            .map(|e| {
                let reason = (e.id != self.engine)
                    .then(|| {
                        let given = || self.unavailable.iter().find(|(id, _)| *id == e.id).map(|(_, r)| r.clone());
                        let ruled = || AgentsStore::try_global(cx).and_then(|s| s.read(cx).engine_lock(&e.id, None)).map(SharedString::from);
                        locked.clone().or_else(given).or_else(ruled)
                    })
                    .flatten();
                (e.id.clone(), e.name.clone(), reason)
            })
            .collect();
        let rail = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.0))
            .m(px(3.0))
            .p(px(2.0))
            .rounded(px(14.0))
            .bg(th.panel_rail)
            .children(engines.iter().map(|(id, engine_name, reason)| {
                let current = *id == self.engine;
                let label: SharedString = match (current, reason) {
                    (true, _) => self.engine_tip.clone().unwrap_or_else(|| tr_format!("Agent: {engine_name}", "Agent : {engine_name}").into()),
                    (false, Some(r)) => tr_format!("{engine_name}: {r}", "{engine_name} : {r}").into(),
                    (false, None) => tr_format!("Switch to {engine_name}", "Passer à {engine_name}").into(),
                };
                let tip = label.clone();
                let on_engine = self.on_engine.clone().filter(|_| !current && reason.is_none());
                let (id_owned, card) = (id.clone(), th.panel_card);
                div()
                    .id(SharedString::from(format!("rail-{id}")))
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled(if current { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .flex()
                    .flex_none()
                    .w(th.rem(1.875))
                    .h(th.rem(1.625))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(current, |d| d.bg(card))
                    .when(reason.is_some(), |d| d.opacity(0.35))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .when_some(on_engine, |d, on_engine| {
                        d.cursor_pointer().hover(move |s| s.bg(alpha(card, 0.6))).on_click(move |_, w, cx| on_engine(id_owned.clone(), w, cx))
                    })
                    .child(provider_icon(id, 15.0 * th.scale, if current { fg } else { muted }, cx))
            }));
        // Moteur fixé avec d'autres moteurs au rail : la raison, en clair sous la liste.
        let locked_note = locked.filter(|_| engines.len() > 1);

        let empty = |text: String| div().px(px(8.0)).py(px(8.0)).text_size(th.text(13.0)).text_color(muted).child(text);
        let models = match &listed {
            None => empty(tr("Loading…", "Chargement…").into()).into_any_element(),
            Some(l) if l.is_empty() => empty(self.empty.to_string()).into_any_element(),
            Some(l) => div()
                .id("panel-models")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .max_h(th.rem(13.0))
                .overflow_y_scroll()
                .pb(px(4.0))
                .children(l.iter().enumerate().flat_map(|(i, m)| {
                    let selected = self.info.as_ref().is_some_and(|x| x.id == m.id);
                    let pick = pick.clone();
                    // L'effort s'ouvre sous la ligne choisie, dans le menu : rien ne la recouvre.
                    let (effort_chip, effort_block) = selected.then(|| self.panel_effort(effort_open, &th, cx)).flatten().unzip();
                    let row = div()
                        .id(SharedString::from(format!("model-{}", m.id)))
                        .role(gpui_kit::Role::RadioButton)
                        .aria_label(m.name.clone())
                        .aria_toggled(if selected { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                        .flex()
                        .flex_none()
                        .w_full()
                        .h(th.rem(1.875))
                        .items_center()
                        .gap(px(10.0))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(selected || active == Some(i), |d| d.bg(row))
                        .hover(move |s| s.bg(row))
                        .on_click(move |_, w, cx| pick(i, w, cx))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(6.0))
                                .child(provider_icon(&self.engine, 14.0 * th.scale, fg, cx))
                                .child(div().flex_1().min_w_0().truncate().child(m.name.clone()))
                                .when(m.fast.is_some() && !selected, |d| {
                                    d.child(div().flex_none().text_color(alpha(muted, 0.8)).child(Icon::new(Lucide::Zap).with_size(th.rem(0.75))))
                                })
                                .children(effort_chip),
                        )
                        .child(panel_radio(selected, &th))
                        .into_any_element();
                    std::iter::once(row).chain(effort_block.flatten())
                }))
                .into_any_element(),
        };

        let engine_name = self.engines.iter().find(|e| e.id == self.engine).map_or_else(|| self.engine.clone(), |e| e.name.clone());
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(5.0))
            .px(px(2.0))
            .mb(px(2.0))
            .text_size(th.text(12.0))
            .line_height(th.text(16.0))
            .text_color(alpha(muted, 0.75))
            .child(tr("Models", "Modèles"))
            .child(div().min_w_0().truncate().text_color(muted).child(engine_name));
        let mut column = vec![header.into_any_element(), models];
        if let Some(text) = masked_text(masked) {
            column.push(empty(text).into_any_element());
        }
        if let Some(note) = locked_note {
            // Une ligne : « Moteur fixé », la raison complète en info-bulle.
            let tip = note.clone();
            column.push(
                div()
                    .id("engine-locked-note")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .pt(px(2.0))
                    .pb(px(6.0))
                    .text_size(th.text(11.0))
                    .line_height(th.text(14.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(alpha(muted, 0.85))
                    .aria_label(note)
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .child(Icon::new(Lucide::Lock).with_size(th.rem(0.6875)))
                    .child(div().min_w_0().truncate().child(tr("Engine fixed for this session", "Moteur fixé pour cette session")))
                    .into_any_element(),
            );
        }
        let count = listed.as_ref().map_or(0, Vec::len);
        let body = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_col()
            .pt(px(6.0))
            .pr(px(6.0))
            .pl(px(4.0))
            .children(column);
        self.panel("model-picker", menu, th.rem(18.0), self.align, count, pick, &th, vec![rail.into_any_element(), body.into_any_element()], cx)
    }

    /// La puce d'effort de la ligne choisie (« Moyen › ») et, ouvert, son réglage à poser sous la
    /// ligne : la piste aux crans, de « Plus rapide » à « Plus réfléchi », et le mode rapide pour
    /// un modèle qui en a un.
    fn panel_effort(&self, effort_open: &Entity<bool>, th: &ThreadTheme, cx: &mut App) -> Option<(AnyElement, Option<AnyElement>)> {
        let th = *th;
        let info = self.info.clone()?;
        let notches = effort_notches(&info.efforts);
        let fast_toggle = info.fast.clone().zip(self.on_fast.clone());
        if notches.is_empty() && fast_toggle.is_none() {
            return None;
        }
        let open = *effort_open.read(cx);
        let (muted, fg, row) = (th.panel_muted, th.foreground, th.panel_row);
        let fast_on = self.fast && fast_toggle.is_some();
        let label: String = match (&self.effort, fast_on) {
            (_, true) if notches.is_empty() => tr("Fast", "Rapide").into(),
            (Some(e), _) => effort_label(e),
            (None, _) => "Effort".into(),
        };
        let toggle = effort_open.clone();
        let chip = div()
            .id("effort-chip")
            .role(gpui_kit::Role::Button)
            .aria_label(tr_format!("Effort: {label}", "Effort : {label}"))
            .aria_expanded(open)
            .flex()
            .flex_none()
            .h(th.rem(1.375))
            .items_center()
            .pl(px(7.0))
            .pr(px(3.0))
            .rounded_full()
            .bg(th.panel_card)
            .text_size(th.text(12.0))
            .line_height(th.text(16.0))
            .text_color(if open { fg } else { muted })
            .cursor_pointer()
            .hover(move |s| s.text_color(fg))
            .on_click(move |_, _, cx| {
                // Le clic choisirait aussi la ligne : il s'arrête à la puce.
                cx.stop_propagation();
                toggle.update(cx, |o, cx| {
                    *o = !*o;
                    cx.notify();
                })
            })
            .child(label.clone())
            .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(th.rem(0.875)));
        if !open {
            return Some((chip.into_any_element(), None));
        }

        let at = notch_of(&info.efforts, self.effort.as_deref());
        let fast_switch = fast_toggle.map(|(tier, on_fast)| {
            let tip: SharedString = if tier.description.is_empty() { tr("Fast mode", "Mode rapide").into() } else { tr_format!("Fast mode: {}", "Mode rapide : {}", tier.description).into() };
            let primary = th.primary;
            div()
                .id("fast-toggle")
                .role(gpui_kit::Role::Switch)
                .aria_label(tr("Fast mode", "Mode rapide"))
                .aria_toggled(if fast_on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                .flex()
                .flex_none()
                .h(th.rem(1.375))
                .items_center()
                .gap(px(4.0))
                .px(px(6.0))
                .rounded_full()
                .cursor_pointer()
                .map(|d| if fast_on { d.bg(alpha(primary, 0.16)).text_color(primary) } else { d.text_color(muted).hover(move |s| s.bg(row).text_color(fg)) })
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                .on_click(move |_, w, cx| on_fast(!fast_on, w, cx))
                .child(Icon::new(Lucide::Zap).with_size(th.rem(0.75)))
                .child(tr("Fast", "Rapide"))
        });
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pl(px(8.0))
            .pr(px(4.0))
            .text_size(th.text(12.0))
            .line_height(th.text(16.0))
            .text_color(muted)
            .child(div().flex().gap(px(4.0)).child("Effort").when_some(at.map(|i| notch_labels()[i]), |d, n| d.child(div().text_color(fg).child(n))))
            .children(fast_switch);
        // La piste : un segment par cran, le cran choisi en relief ; un cran que le modèle ne
        // propose pas reste visible, éteint.
        let track = (!notches.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .px(px(8.0))
                        .pt(px(4.0))
                        .pb(px(2.0))
                        .text_size(th.text(11.0))
                        .line_height(th.text(14.0))
                        .text_color(muted)
                        .child(tr("Faster", "Plus rapide"))
                        .child(tr("More thorough", "Plus réfléchi")),
                )
                .child(
                    div().px(px(8.0)).pb(px(6.0)).child(
                        div().flex().h(th.rem(1.375)).rounded(px(8.0)).bg(th.panel_track).children(notch_labels().iter().enumerate().map(|(i, notch)| {
                            let value = notches.get(i).cloned().flatten();
                            let checked = Some(i) == at;
                            let name: SharedString = match &value {
                                Some(v) => format!("{notch} ({v})").into(),
                                None => tr_format!("{notch} isn’t available for {}", "{notch} : non proposé par {}", info.name).into(),
                            };
                            let (on_change, model, close) = (self.on_change.clone(), info.id.clone(), effort_open.clone());
                            let tick = th.panel_tick;
                            div()
                                .id(("notch", i))
                                .role(gpui_kit::Role::RadioButton)
                                .aria_label(name.clone())
                                .aria_toggled(if checked { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                                .flex()
                                .flex_1()
                                .items_center()
                                .justify_center()
                                .rounded(px(8.0))
                                .when(checked, |d| d.bg(th.panel_control))
                                .tooltip(move |w, cx| inser_ui::primitives::tooltip(name.clone(), w, cx))
                                .map(|d| match &value {
                                    None => d.opacity(0.4),
                                    Some(_) if checked => d,
                                    Some(_) => d.cursor_pointer().hover(move |s| s.bg(alpha(tick, 0.35))),
                                })
                                .when_some(value.filter(|_| !checked), |d, v| {
                                    d.on_click(move |_, w, cx| {
                                        close.update(cx, |o, _| *o = false);
                                        on_change(ModelChoice { model: Some(model.clone()), effort: Some(v.clone()) }, w, cx)
                                    })
                                })
                                .child(div().w(px(2.0)).h(th.rem(0.625)).rounded(px(2.0)).bg(if checked { alpha(fg, 0.5) } else { tick }))
                        })),
                    ),
                )
        });
        let block = div()
            .id("effort-panel")
            .flex_none()
            .mx(px(4.0))
            .p(px(4.0))
            .rounded(px(12.0))
            .bg(th.panel_rail)
            .child(div().pt(px(4.0)).child(header).children(track));
        Some((chip.into_any_element(), Some(block.into_any_element())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_nom_court_de_la_puce_garde_le_nom_complet_du_catalogue() {
        let name = "Claude Code (Bash)";
        assert_eq!(compact_engine_name("claude-bash", name), "Claude Code");
        assert_eq!(compact_engine_name("claude", "Claude Code"), "Claude Code");
        assert_eq!(compact_engine_name("autre", name), name);
        assert!(summary(name, "Opus", None).starts_with(name));
    }

    fn model(id: &str, efforts: &[&str]) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            resolved_id: None,
            name: id.to_uppercase(),
            description: String::new(),
            context_window: None,
            efforts: efforts.iter().map(|e| e.to_string()).collect(),
            default_effort: efforts.first().map(|e| e.to_string()),
            fast: None,
            modes: vec![],
        }
    }

    #[test]
    fn les_autres_moteurs_choisissent_le_premier_modele_visible_si_le_modele_a_disparu() {
        let kernel = "a";
        let bash = "b";
        for (old, current) in [(kernel, bash), (bash, kernel)] {
            let saved = ModelChoice { model: Some(old.into()), effort: Some("high".into()) };
            let here = [model(current, &[])];
            let shown = resolve_model_choice(Some(&here), None, &saved);
            assert_eq!(shown.models.as_deref(), Some(here.as_slice()));
            assert_eq!(shown.info.as_ref().unwrap().id, current);
            assert_eq!(shown.model.as_deref(), Some(current));
            assert_eq!(shown.effort, None);
            assert_eq!(saved.model.as_deref(), Some(old));
            let back = resolve_model_choice(Some(&[model(old, &["low", "high"])]), None, &saved);
            assert_eq!(back.model.as_deref(), Some(old));
            assert_eq!(back.effort, saved.effort);
        }
    }

    #[gpui_kit::test]
    fn dev_286_opencode_ne_remplace_pas_un_choix_explicite_par_le_premier_modele(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        use inser_agents::persist::{Storage, set_storage};
        cx.update(|cx| {
            set_storage(cx, Storage::memory());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            let kernel = "recette/qwen3-06b";
            let bash = "orcharness-local/qwen3-06b";
            let remote = "opencode/big-pickle";
            for (old, current) in [(kernel, bash), (bash, kernel)] {
                let listed = vec![model(remote, &[]), model(current, &[])];
                store.update(cx, |s, _| { s.models.insert("opencode".into(), listed.clone()); });
                let select = |id: Option<&str>, cx: &mut App| {
                    let saved = ModelChoice { model: id.map(str::to_string), effort: None };
                    model_choice("opencode", &saved, &CatalogInstance::Default, cx)
                };
                let stale = select(Some(old), cx);
                assert_eq!(stale.model.as_deref(), Some(old));
                assert!(stale.info.is_none());
                assert_eq!(stale.models.as_deref(), Some(listed.as_slice()));
                assert_eq!(select(Some(current), cx).info.unwrap().id, current);
                assert_eq!(select(None, cx).info.unwrap().id, remote);
            }
        });
    }

    #[test]
    fn le_modele_confirme_du_journal_garde_son_alias_meme_masque() {
        let catalog: Vec<ModelInfo> = serde_json::from_value(serde_json::json!([
            {"id":"opus","name":"Opus 5.6","resolvedId":"claude-opus-5-6","efforts":["high"],"defaultEffort":"high"},
            {"id":"haiku","name":"Haiku 5.5","resolvedId":"claude-haiku-5-5"}
        ])).unwrap();
        let saved = ModelChoice { model: Some("claude-haiku-5-5".into()), effort: None };
        let shown = resolve_model_choice(Some(&catalog), Some(&["haiku".into()]), &saved);
        assert_eq!(shown.info.unwrap().name, "Haiku 5.5");
        assert_eq!(shown.model.as_deref(), Some("haiku"));
        assert_eq!(shown.effort, None);
    }

    #[test]
    fn un_ancien_hote_sans_identifiants_resolus_ne_change_pas_de_modele() {
        let catalog: Vec<ModelInfo> = serde_json::from_value(serde_json::json!([
            {"id":"opus","name":"Opus 5.6","efforts":["high"],"defaultEffort":"high"},
            {"id":"haiku","name":"Haiku 5.5"}
        ])).unwrap();
        let saved = ModelChoice { model: Some("claude-haiku-5-5".into()), effort: None };
        let shown = resolve_model_choice(Some(&catalog), None, &saved);
        assert_eq!(shown.info, None);
        assert_eq!(shown.model, saved.model);
        assert_eq!(shown.effort, None);
        assert!(serde_json::to_value(&catalog[0]).unwrap().get("resolvedId").is_none());
    }

    /// « un modèle choisi reste, même masqué ; sinon le premier visible »
    #[test]
    fn choix_resolu() {
        let models = vec![model("a", &[]), model("b", &["low", "high"])];
        let hidden = vec!["a".to_string()];
        let none = resolve_model_choice(Some(&models), Some(&hidden), &ModelChoice::default());
        assert_eq!(none.model.as_deref(), Some("b"));
        assert_eq!(none.effort.as_deref(), Some("low"));
        let kept = resolve_model_choice(Some(&models), Some(&hidden), &ModelChoice { model: Some("a".into()), effort: None });
        assert_eq!(kept.model.as_deref(), Some("a"));
        let loading = resolve_model_choice(None, None, &ModelChoice::default());
        assert_eq!(loading.models, None);
    }

    #[test]
    fn textes() {
        assert_eq!(summary("Claude", "Opus", None), "Claude · Opus");
        assert_eq!(summary("Claude", "Opus", Some("high")), "Claude · Opus · High effort");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(summary("Claude", "Opus", Some("high")), "Claude · Opus · effort Élevé");
            assert_eq!(masked_text(3).as_deref(), Some("3 modèles masqués (Réglages, Modèles visibles)"));
        });
        assert_eq!(masked_text(0), None);
        assert_eq!(masked_text(1).as_deref(), Some("1 hidden model (Settings → Visible models)"));
        assert_eq!(masked_text(3).as_deref(), Some("3 hidden models (Settings → Visible models)"));
    }
}
