//! Page « Fournisseurs » (`settings/ProvidersPage.tsx`) : les instances de fournisseur de la
//! machine (`harness_provider_instances`), groupées par moteur. Activer, renommer, retirer
//! (`_update`, `_remove`), ajouter une clé d'API (`_add`, méthode `api-key`). Un abonnement est un
//! compte du moteur : il s'ajoute sur la page du moteur, qui lance sa connexion. Une clé se saisit
//! dans un champ masqué, part au harness et n'entre jamais dans l'état de la page ; elle est lue à
//! l'envoi, le champ vidé aussitôt, jamais réaffichée ni gardée. Tant que le drapeau
//! `providers.declarative` est allumé sur la machine, un groupe « Compatible OpenAI » propose
//! `harness_provider_endpoint_add`.
//!
//! Le module porte aussi les petites briques communes aux pages Fournisseurs, Serveurs MCP,
//! Projets de confiance et Secrets (champs créés à la demande, bouton Relire, ligne-lien).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};
use inser_agents::harness::{
    ApiEndpointId, AuthMethod, EndpointAdd, EngineDescriptor, InstanceAdd, InstanceAvailability, InstanceUpdate, InstanceView,
};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::settings::providers::{
    DECLARATIVE_DRIVER, InstanceGroup, KeyState, driver_name, enabled_of, group_by_driver, group_summary, instance_name, key_state,
    method_label, model_ids, removable, remove_warning, takes_api_keys,
};
use inser_agents::store::{AgentsStore, ProviderOp};
use inser_agents_ui::widgets::settings_ui::{
    Button, Confirm, RowActions, Tone, action_error, add_row, failed, field, group, on_escape, page_head, pending, row, row_icon_button, section,
    WithFocus, focusable, selectable, tag, toggle,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use crate::controls::segmented;
use crate::roles;

// ---------- briques communes aux pages de cette série ----------

/// Longueur d'un nom (instance, point d'accès, serveur MCP) : `maxLength={64}`.
pub(crate) const NAME_MAX: usize = 64;

/// Réaction d'une page à un événement d'un de ses champs (clé du champ).
pub(crate) type FieldEvent<V> = fn(&mut V, &str, &InputEvent, &mut Window, &mut Context<V>);

/// Ce que rend un champ secret à l'envoi : la valeur intacte, `None` si vide (`trim` : des
/// espaces seuls comptent pour vide).
pub(crate) fn secret_value(value: String, trim: bool) -> Option<String> {
    let filled = if trim { !value.trim().is_empty() } else { !value.is_empty() };
    filled.then_some(value)
}

/// Donne le focus à `focus` au premier rendu de l'élément `key` (`autoFocus`) ; refermé puis
/// rouvert, il le reprend.
pub(crate) fn autofocus(key: impl Into<ElementId>, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    let focus = focus.clone();
    window.use_keyed_state(key, cx, move |window, cx| {
        window.defer(cx, move |w, cx| focus.focus(w, cx));
    });
}

/// Comme [`autofocus`], pour le premier contrôle d'un conteneur (`container` le suit, hors Tab) :
/// le focus passe au conteneur, puis au prochain arrêt de Tab, le premier dedans.
pub(crate) fn autofocus_first(key: impl Into<ElementId>, container: &FocusHandle, window: &mut Window, cx: &mut App) {
    let container = container.clone();
    window.use_keyed_state(key, cx, move |window, cx| {
        window.defer(cx, move |w, cx| {
            container.focus(w, cx);
            w.focus_next(cx);
        });
    });
}

/// Le texte coupé à `max` caractères, `None` s'il tient (`maxLength`).
pub(crate) fn capped(value: &str, max: usize) -> Option<String> {
    (value.chars().count() > max).then(|| value.chars().take(max).collect())
}

/// Les champs d'une page, créés à la demande par clé (`rename:<id>`, `key:<id>`…). Un champ
/// secret n'est lu qu'à l'envoi ([`Fields::take`]), qui le vide ; [`Fields::drop_field`] le vide
/// aussi avant de l'oublier (formulaire fermé sans envoi).
pub(crate) struct Fields {
    map: HashMap<String, (Entity<InputState>, Subscription)>,
}

impl Fields {
    pub(crate) fn new() -> Self {
        Self { map: HashMap::new() }
    }

    /// Le champ `key`, créé au premier appel (`build` règle masque et indication ; `autofocus`
    /// lui donne le focus à sa création ; `initial` : sa valeur de départ).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn get<V: 'static>(
        &mut self,
        key: &str,
        initial: Option<&str>,
        autofocus: bool,
        build: impl FnOnce(InputState) -> InputState,
        on_event: FieldEvent<V>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = self.map.get(key) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            let mut s = build(InputState::new(window, cx));
            if let Some(v) = initial {
                s.set_value(v.to_string(), window, cx);
            }
            s
        });
        if autofocus {
            input.update(cx, |s, cx| s.focus(window, cx));
        }
        let owned = key.to_string();
        let sub = cx.subscribe_in(&input, window, move |this, _, ev: &InputEvent, window, cx| on_event(this, &owned, ev, window, cx));
        self.map.insert(key.to_string(), (input.clone(), sub));
        input
    }

    /// Le texte d'un champ (vide s'il n'existe pas). Jamais appelé sur un champ secret hors envoi.
    pub(crate) fn value(&self, key: &str, cx: &App) -> String {
        self.map.get(key).map(|(i, _)| i.read(cx).value().to_string()).unwrap_or_default()
    }

    /// Le champ n'est pas vide (`trim` : des espaces comptent pour vide).
    pub(crate) fn filled(&self, key: &str, trim: bool, cx: &App) -> bool {
        self.map.get(key).is_some_and(|(i, _)| {
            let v = i.read(cx).value();
            if trim { !v.trim().is_empty() } else { !v.is_empty() }
        })
    }

    /// La valeur saisie telle quelle (`None` si vide ; `trim` : que des espaces comptent pour
    /// vide), prise dans le champ qui est vidé aussitôt. Jamais rognée (`useSecretField.take`).
    pub(crate) fn take(&mut self, key: &str, trim: bool, window: &mut Window, cx: &mut App) -> Option<String> {
        let (input, _) = self.map.get(key)?;
        let value = input.read(cx).value().to_string();
        input.update(cx, |s, cx| s.set_value("", window, cx));
        secret_value(value, trim)
    }

    /// Borne un champ à `max` caractères (`maxLength`) : l'excédent tapé ou collé est coupé.
    pub(crate) fn cap(&mut self, key: &str, max: usize, window: &mut Window, cx: &mut App) {
        let Some((input, _)) = self.map.get(key) else { return };
        let value = input.read(cx).value().to_string();
        if let Some(capped) = capped(&value, max) {
            input.update(cx, |s, cx| s.set_value(capped, window, cx));
        }
    }

    /// Pose la valeur d'un champ existant.
    pub(crate) fn set(&mut self, key: &str, value: &str, window: &mut Window, cx: &mut App) {
        if let Some((input, _)) = self.map.get(key) {
            input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
        }
    }

    /// Oublie un champ, vidé d'abord.
    pub(crate) fn drop_field(&mut self, key: &str, window: &mut Window, cx: &mut App) {
        if let Some((input, _)) = self.map.remove(key) {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    /// Oublie tous les champs dont la clé commence par `prefix`, vidés d'abord.
    pub(crate) fn drop_prefix(&mut self, prefix: &str, window: &mut Window, cx: &mut App) {
        let keys: Vec<String> = self.map.keys().filter(|k| k.starts_with(prefix)).cloned().collect();
        for k in keys {
            self.drop_field(&k, window, cx);
        }
    }
}

/// Champ des réglages en mono 12 px (clés, chemins, adresses).
pub(crate) fn mono_field(input: &Entity<InputState>, window: &Window, cx: &App) -> Div {
    field(input, window, cx).text_role(roles::MONO, cx)
}

/// Zone de texte au style des champs (arguments, identifiants un par ligne), en mono.
pub(crate) fn mono_area(area: &Entity<TextareaState>, cx: &App) -> Div {
    let t = *cx.tokens();
    div()
        .min_w_0()
        .rounded(px(6.0))
        .bg(t.fills().field)
        .px(px(10.0))
        .py(px(4.0))
        .text_role(roles::MONO, cx)
        .text_color(t.fg)
        .hover(move |s| s.bg(t.chrome_hover))
        .child(inser_ui::field::flush_textarea(Textarea::new(area).appearance(false).w_full(), roles::MONO, cx))
}

/// Bouton « Relire » de 24 px de l'en-tête : l'icône tourne pendant la lecture.
pub(crate) fn refresh_button(
    id: &'static str,
    label: &'static str,
    loading: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let _ = cx;
    WithFocus::new(id, move |focus, _, cx| {
    let t = *cx.tokens();
    let icon = Icon::new(Lucide::RefreshCw).with_size(px(13.0));
    let icon = if loading {
        inser_ui::primitives::spin(icon, Duration::from_millis(1000)).into_any_element()
    } else {
        icon.into_any_element()
    };
    focusable(div().id(id), &focus, !disabled, cx)
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.0))
        .rounded(px(6.0))
        .text_color(t.fg_muted)
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(on_click))
        .tooltip(move |w, cx| tooltip(label, w, cx))
        .child(icon)
        .into_any_element()
    })
    .into_any_element()
}

/// Ligne-bouton en bas d'un groupe, avec une icône autre que « + » (renvoi, choix d'un dossier).
pub(crate) fn link_row(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    WithFocus::new(id.clone(), move |focus, _, cx| {
        let t = *cx.tokens();
        focusable(div().id(id), &focus, !disabled, cx)
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .flex()
            .min_h(px(42.0))
            .w_full()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .text_role(typography::LABEL, cx)
            .text_color(t.fg_muted)
            .when(disabled, |d| d.opacity(0.5))
            .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.group_hover).text_color(t.fg)).on_click(on_click))
            .child(Icon::new(icon).with_size(px(13.0)))
            .child(label)
            .into_any_element()
    })
    .into_any_element()
}

/// Étiquette avec une info-bulle.
pub(crate) fn tag_with_title(id: impl Into<ElementId>, label: impl Into<SharedString>, title: impl Into<SharedString>, cx: &App) -> AnyElement {
    let title: SharedString = title.into();
    div()
        .id(id)
        .flex_none()
        .child(tag(label, cx))
        .tooltip(move |w, cx| tooltip(title.clone(), w, cx))
        .into_any_element()
}

/// Encadré `panel` d'un formulaire en ligne sous une ligne (clé, valeur, hôte…).
pub(crate) fn inline_panel(cx: &App) -> Div {
    let t = cx.tokens();
    div().mx(px(14.0)).mb(px(12.0)).flex().flex_col().gap(px(8.0)).rounded(px(8.0)).bg(t.panel).px(px(12.0)).py(px(10.0))
}

/// Une phrase qui se lit aussi au lecteur d'écran, sous `id`.
pub(crate) fn said(id: impl Into<SharedString>, text: impl Into<SharedString>, color: gpui_kit::Rgba, cx: &App) -> AnyElement {
    let (id, text): (SharedString, SharedString) = (id.into(), text.into());
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .min_w_0()
        .text_role(typography::DESCRIPTION, cx)
        .text_color(color)
        .child(text)
        .test_support()
        .into_any_element()
}

/// Petite note `fg-faint` sous un formulaire ([`typography::DESCRIPTION`]).
pub(crate) fn note(content: impl IntoElement, cx: &App) -> Div {
    div().text_role(typography::DESCRIPTION, cx).text_color(cx.tokens().fg_faint).child(content)
}

/// Le titre d'une confirmation de retrait d'une instance (`Retirer « nom » ? …`).
pub fn remove_message(label: &str, v: &InstanceView) -> String {
    tr_format!("Remove “{label}”? {}", "Retirer « {label} » ? {}", remove_warning(v))
}

/// L'info-bulle de l'interrupteur d'une instance.
pub fn enabled_title(enabled: bool) -> &'static str {
    if enabled {
        tr("Enabled. Sessions can start on this instance", "Activée : les sessions peuvent démarrer dessus")
    } else {
        tr(
            "Disabled. The instance is kept, but sessions cannot start on it",
            "Désactivée : gardée, aucune session ne démarre dessus",
        )
    }
}

/// Le titre du panneau de clé (`Clé de …` ou `Nouvelle clé pour …`) et son bouton.
pub fn key_panel_text(label: &str, missing: bool) -> (String, &'static str) {
    if missing {
        (tr_format!("Key for {label}", "Clé de {label}"), tr("Save key", "Enregistrer la clé"))
    } else {
        (tr_format!("New key for {label}", "Nouvelle clé pour {label}"), tr("Replace key", "Remplacer la clé"))
    }
}

/// La description d'une instance sous son nom : méthode, clé au coffre, désactivation.
pub fn instance_description(v: &InstanceView, engine: Option<&EngineDescriptor>) -> String {
    let mut s = method_label(v, engine);
    if key_state(v.auth, &v.availability) == Some(KeyState::Stored) {
        s.push_str(tr(" · key in this machine’s vault", " · clé dans le coffre de la machine"));
    }
    if v.availability == InstanceAvailability::Disabled {
        s.push_str(tr(" · disabled. Sessions cannot start on this instance", " · désactivée : aucune session ne démarre dessus"));
    }
    s
}

// ---------- la page ----------

/// Saisie ouverte sur une instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Rename,
    Key,
    Remove,
}

/// Modèles d'un point d'accès compatible OpenAI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Models {
    Discover,
    Declared,
}

pub struct ProvidersPage {
    store: Entity<AgentsStore>,
    fields: Fields,
    modes: HashMap<String, Mode>,
    /// Moteurs dont le formulaire « Ajouter une clé d'API » est ouvert, et le point d'accès choisi.
    adding: HashSet<String>,
    endpoints: HashMap<String, ApiEndpointId>,
    adding_endpoint: bool,
    models: Models,
    ids: Option<(Entity<TextareaState>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl ProvidersPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| {
            s.load_providers(false, cx).detach();
            s.load_flags(false, cx).detach();
        });
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self {
            store,
            fields: Fields::new(),
            modes: HashMap::new(),
            adding: HashSet::new(),
            endpoints: HashMap::new(),
            adding_endpoint: false,
            models: Models::Discover,
            ids: None,
            _subscriptions: subscriptions,
        }
    }

    fn on_field(&mut self, key: &str, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => {
                // Noms d'instance et de point d'accès : 64 caractères (`maxLength={64}`).
                if key.starts_with("rename:") || key.starts_with("add-name:") || key == "ep-name" {
                    self.fields.cap(key, NAME_MAX, window, cx);
                }
                cx.notify()
            }
            InputEvent::PressEnter { .. } => {
                if let Some(id) = key.strip_prefix("rename:") {
                    self.submit_rename(id.to_string(), window, cx);
                } else if let Some(id) = key.strip_prefix("key:") {
                    self.submit_key(id.to_string(), window, cx);
                } else if let Some(driver) = key.strip_prefix("add-") {
                    let driver = driver.split_once(':').map(|(_, d)| d.to_string()).unwrap_or_default();
                    self.submit_add(driver, window, cx);
                } else if key.starts_with("ep-") {
                    self.submit_endpoint(window, cx);
                }
            }
            _ => {}
        }
    }

    fn busy(&self, cx: &App) -> bool {
        self.store.read(cx).providers.op.is_some()
    }

    fn set_mode(&mut self, id: &str, mode: Option<Mode>, window: &mut Window, cx: &mut Context<Self>) {
        self.fields.drop_field(&format!("rename:{id}"), window, cx);
        self.fields.drop_field(&format!("key:{id}"), window, cx);
        match mode {
            Some(m) => self.modes.insert(id.to_string(), m),
            None => self.modes.remove(id),
        };
        cx.notify();
    }

    fn submit_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let key = format!("rename:{id}");
        let name = self.fields.value(&key, cx);
        if name.trim().is_empty() || self.busy(cx) {
            return;
        }
        let task = self.store.update(cx, |s, cx| s.update_provider_instance(InstanceUpdate { instance: id.clone(), label: Some(name), ..Default::default() }, cx));
        cx.spawn_in(window, async move |this, cx| {
            if task.await {
                let _ = this.update_in(cx, |this, window, cx| this.set_mode(&id, None, window, cx));
            }
        })
        .detach();
    }

    fn submit_key(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        // La clé quitte le champ au moment où l'appel part, réussi ou non.
        let Some(api_key) = self.fields.take(&format!("key:{id}"), true, window, cx) else { return };
        let task = self.store.update(cx, |s, cx| s.update_provider_instance(InstanceUpdate { instance: id.clone(), api_key: Some(api_key), ..Default::default() }, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            if task.await {
                let _ = this.update_in(cx, |this, window, cx| this.set_mode(&id, None, window, cx));
            }
        })
        .detach();
    }

    fn remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.store.update(cx, |s, cx| s.remove_provider_instance(&id, cx));
        cx.spawn_in(window, async move |this, cx| {
            if !task.await {
                let _ = this.update_in(cx, |this, window, cx| this.set_mode(&id, None, window, cx));
            }
        })
        .detach();
    }

    fn close_add(&mut self, driver: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.adding.remove(driver);
        self.fields.drop_field(&format!("add-name:{driver}"), window, cx);
        self.fields.drop_field(&format!("add-key:{driver}"), window, cx);
        cx.notify();
    }

    fn submit_add(&mut self, driver: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.fields.value(&format!("add-name:{driver}"), cx);
        let key_field = format!("add-key:{driver}");
        if name.trim().is_empty() || !self.fields.filled(&key_field, true, cx) || self.busy(cx) {
            return;
        }
        let engine = self.store.read(cx).settings_engines().iter().find(|e| e.id == driver).cloned();
        let endpoint = self.endpoints.get(&driver).copied().or_else(|| engine.as_ref().and_then(|e| e.api_endpoints.first().map(|a| a.id)));
        // La clé quitte le champ avant même la réponse ; « Annuler » ou un refus le laissent vide.
        let Some(api_key) = self.fields.take(&key_field, true, window, cx) else { return };
        let add = InstanceAdd { driver: driver.clone(), label: name, auth: AuthMethod::ApiKey, endpoint, api_key: Some(api_key) };
        let task = self.store.update(cx, |s, cx| s.add_provider_instance(add, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            if task.await.is_some() {
                let _ = this.update_in(cx, |this, window, cx| this.close_add(&driver, window, cx));
            }
        })
        .detach();
    }

    fn close_endpoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding_endpoint = false;
        self.fields.drop_prefix("ep-", window, cx);
        self.ids = None;
        self.models = Models::Discover;
        cx.notify();
    }

    fn declared_text(&self, cx: &App) -> String {
        self.ids.as_ref().map(|(a, _)| a.read(cx).value().to_string()).unwrap_or_default()
    }

    fn endpoint_ready(&self, cx: &App) -> bool {
        !self.fields.value("ep-name", cx).trim().is_empty()
            && !self.fields.value("ep-url", cx).trim().is_empty()
            && self.fields.filled("ep-key", true, cx)
            && (self.models == Models::Discover || model_ids(&self.declared_text(cx)).is_some())
    }

    fn submit_endpoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.endpoint_ready(cx) || self.busy(cx) {
            return;
        }
        let declared = if self.models == Models::Declared { model_ids(&self.declared_text(cx)) } else { None };
        let label = self.fields.value("ep-name", cx);
        let base_url = self.fields.value("ep-url", cx);
        let Some(api_key) = self.fields.take("ep-key", true, window, cx) else { return };
        let task = self.store.update(cx, |s, cx| s.add_provider_endpoint(EndpointAdd { label, base_url, models: declared, api_key }, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            if task.await.is_some() {
                let _ = this.update_in(cx, |this, window, cx| this.close_endpoint(window, cx));
            }
        })
        .detach();
    }

    // ---------- rendu ----------

    fn instance_row(&mut self, v: &InstanceView, engine: Option<&EngineDescriptor>, op: Option<&ProviderOp>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let busy = op.is_some();
        let mine = matches!(op, Some(ProviderOp::Update { instance } | ProviderOp::Remove { instance }) if *instance == v.id);
        let label = instance_name(v, engine);
        let enabled = enabled_of(&v.availability);
        let key = key_state(v.auth, &v.availability);
        let mode = self.modes.get(&v.id).copied();
        let ruled = AgentsStore::global(cx).read(cx).engine_lock(&v.driver, Some(&v.id));
        let id = v.id.clone();
        let group_name: SharedString = format!("inst-{}", v.id).into();

        let head = if mode == Some(Mode::Rename) {
            let rename_key = format!("rename:{id}");
            let input = self.fields.get(&rename_key, Some(v.label.as_deref().unwrap_or("")), true, |s| s.placeholder(tr_format!(
                "New name for {label}",
                "Nouveau nom de {label}")), Self::on_field, window, cx);
            let filled = self.fields.filled(&rename_key, true, cx);
            let (rid, cid) = (id.clone(), id.clone());
            let esc = cx.entity().downgrade();
            let esc_id = id.clone();
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .on_key_down(on_escape(move |w, cx| {
                    let _ = esc.update(cx, |this, cx| this.set_mode(&esc_id, None, w, cx));
                }))
                .child(field(&input, window, cx).w(px(224.0)))
                .child(
                    Button::new(SharedString::from(format!("{id}-rename-do")))
                        .tone(Tone::Raised)
                        .label(tr("Rename", "Renommer"))
                        .disabled(busy || !filled)
                        .on_click(cx.listener(move |this, _, w, cx| this.submit_rename(rid.clone(), w, cx))),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}-rename-cancel")))
                        .tone(Tone::Ghost)
                        .label(tr("Cancel", "Annuler"))
                        .on_click(cx.listener(move |this, _, w, cx| this.set_mode(&cid, None, w, cx))),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .min_w_0()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(8.0))
                .gap_y(px(4.0))
                .child(div().min_w_0().truncate().text_color(t.fg).child(label.clone()))
                .when(v.default, |d| {
                    d.child(tag_with_title(
                        SharedString::from(format!("{id}-default")),
                        tr("default", "par défaut"),
                        tr(
                            "The engine’s default instance can be renamed or disabled, but can’t be removed.",
                            "L'instance par défaut du moteur : elle ne se retire pas, elle se renomme ou se désactive.",
                        ),
                        cx,
                    ))
                })
                // Sans nom à elle, l'instance s'appelle déjà ainsi.
                .when(v.borrowed && !label.eq_ignore_ascii_case(tr("CLI sign-in", "login du CLI")), |d| {
                    d.child(tag_with_title(
                        SharedString::from(format!("{id}-borrowed")),
                        tr("CLI sign-in", "login du CLI"),
                        tr(
                            "The harness uses the system CLI account without signing in, signing out or removing it.",
                            "Le login du programme de la machine : le harness s'en sert sans le connecter, le déconnecter ni le retirer.",
                        ),
                        cx,
                    ))
                })
                .when_some(v.duplicate_of.clone(), |d, dup| {
                    d.child(tag_with_title(
                        SharedString::from(format!("{id}-dup")),
                        tr_format!("duplicate of {dup}", "doublon de {dup}"),
                        tr_format!("Signed in to the same account as {dup}", "Connectée au même compte que {dup}"),
                        cx,
                    ))
                })
                .when(label != v.id, |d| d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(v.id.clone())))
                .into_any_element()
        };

        let unavailable = match &v.availability {
            InstanceAvailability::Unavailable(reason) => Some(reason.clone()),
            _ => None,
        };
        let left = div()
            .min_w_0()
            .flex_1()
            .child(head)
            .child(div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(instance_description(v, engine)))
            .children(ruled.map(|why| div().mt(px(1.0)).child(said(format!("{id}-ruled"), why, t.fg_muted, cx))))
            .when_some(unavailable, |d, reason| {
                d.child(
                    div()
                        .mt(px(1.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(if key == Some(KeyState::Missing) { t.diag_warning } else { t.diag_error })
                        .child(selectable(SharedString::from(format!("{id}-unavailable")), &tr_format!("Unavailable: {reason}", "Indisponible : {reason}"), cx)),
                )
            });

        let actions = (mode != Some(Mode::Rename)).then(|| {
            let mut hover: Vec<AnyElement> = Vec::new();
            let (rid, rlabel) = (id.clone(), v.label.clone().unwrap_or_default());
            hover.push(row_icon_button(
                SharedString::from(format!("{id}-rename")),
                Lucide::Pencil,
                tr_format!("Rename {label}", "Renommer {label}"),
                busy,
                cx.listener(move |this, _, w, cx| {
                    this.set_mode(&rid, Some(Mode::Rename), w, cx);
                    let key = format!("rename:{rid}");
                    let _ = this.fields.get(&key, Some(&rlabel), true, |s| s, Self::on_field, w, cx);
                    this.fields.set(&key, &rlabel, w, cx);
                }),
                cx,
            ));
            if v.auth == AuthMethod::ApiKey && key != Some(KeyState::Missing) {
                let kid = id.clone();
                hover.push(row_icon_button(
                    SharedString::from(format!("{id}-key")),
                    Lucide::KeyRound,
                    tr_format!("Replace key for {label}", "Remplacer la clé de {label}"),
                    busy,
                    cx.listener(move |this, _, w, cx| this.set_mode(&kid, Some(Mode::Key), w, cx)),
                    cx,
                ));
            }
            if removable(v) {
                let did = id.clone();
                hover.push(row_icon_button(
                    SharedString::from(format!("{id}-remove")),
                    Lucide::Trash,
                    tr_format!("Remove {label}", "Retirer {label}"),
                    busy,
                    cx.listener(move |this, _, w, cx| this.set_mode(&did, Some(Mode::Remove), w, cx)),
                    cx,
                ));
            }
            let gn = group_name.clone();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .when(key == Some(KeyState::Missing) && mode != Some(Mode::Key), |d| {
                    let kid = id.clone();
                    d.child(
                        Button::new(SharedString::from(format!("{id}-enter-key")))
                            .tone(Tone::Warn)
                            .icon(Lucide::KeyRound)
                            .label(tr("Enter key", "Saisir la clé"))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, w, cx| this.set_mode(&kid, Some(Mode::Key), w, cx))),
                    )
                })
                .child(RowActions::new(SharedString::from(format!("{id}-actions")), gn).children(hover))
                .when_some(enabled, |d, on| {
                    let tid = id.clone();
                    let l = cx.listener(move |this, on: &bool, _, cx| {
                        if !this.busy(cx) {
                            let instance = tid.clone();
                            this.store.update(cx, |s, cx| s.update_provider_instance(InstanceUpdate { instance, enabled: Some(*on), ..Default::default() }, cx)).detach();
                        }
                    });
                    d.child(div().when(mine, |d| d.opacity(0.6)).child(toggle(
                        SharedString::from(format!("{id}-enabled")),
                        on,
                        false,
                        Some(enabled_title(on).into()),
                        move |on, w, cx| l(&on, w, cx),
                        cx,
                    )))
                })
        });

        let below: Option<AnyElement> = match mode {
            Some(Mode::Key) => {
                let (title, submit) = key_panel_text(&label, key == Some(KeyState::Missing));
                let field_key = format!("key:{id}");
                let input = self.fields.get(&field_key, None, true, |s| s.masked(true).placeholder(tr("API key", "Clé d'API")), Self::on_field, window, cx);
                let filled = self.fields.filled(&field_key, true, cx);
                let (sid, cid) = (id.clone(), id.clone());
                let esc = cx.entity().downgrade();
                let esc_id = id.clone();
                Some(
                    inline_panel(cx)
                        .on_key_down(on_escape(move |w, cx| {
                            let _ = esc.update(cx, |this, cx| this.set_mode(&esc_id, None, w, cx));
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(mono_field(&input, window, cx).flex_1())
                                .child(
                                    Button::new(SharedString::from(format!("{id}-key-cancel")))
                                        .tone(Tone::Ghost)
                                        .label(tr("Cancel", "Annuler"))
                                        .on_click(cx.listener(move |this, _, w, cx| this.set_mode(&cid, None, w, cx))),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("{id}-key-do")))
                                        .tone(Tone::Raised)
                                        .label(submit)
                                        .title(title)
                                        .disabled(busy || !filled)
                                        .on_click(cx.listener(move |this, _, w, cx| this.submit_key(sid.clone(), w, cx))),
                                ),
                        )
                        .child(note(tr(
                            "The vault keeps the same reference. The old value will be lost.",
                            "Remplacée dans le coffre sous la même référence ; l'ancienne valeur est perdue.",
                        ), cx))
                        .into_any_element(),
                )
            }
            Some(Mode::Remove) => {
                let (cid, did) = (id.clone(), id.clone());
                let cancel = cx.entity().downgrade();
                // Le focus va au bouton « Retirer » (`autoFocus` de l'original).
                Some(
                    Confirm::new(&format!("provider-{id}-remove"), remove_message(&label, v), tr("Remove", "Retirer"))
                        .icon(Lucide::Trash)
                        .busy(busy)
                        .focus_action(true)
                        .on_cancel(move |w, cx| {
                            let _ = cancel.update(cx, |this, cx| this.set_mode(&cid, None, w, cx));
                        })
                        .on_confirm(cx.listener(move |this, _, w, cx| this.remove(did.clone(), w, cx)))
                        .into_any_element(),
                )
            }
            _ => None,
        };

        div()
            .group(group_name)
            .child(row().child(left).children(actions))
            .children(below)
            .into_any_element()
    }

    fn add_api_key(&mut self, engine: &EngineDescriptor, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let driver = engine.id.clone();
        let name_key = format!("add-name:{driver}");
        let key_key = format!("add-key:{driver}");
        let endpoint = self.endpoints.get(&driver).copied().or_else(|| engine.api_endpoints.first().map(|a| a.id));
        let variable = engine.api_endpoints.iter().find(|a| Some(a.id) == endpoint).map(|a| a.variable.clone());
        let name = self.fields.get(&name_key, None, true, |s| s.placeholder(tr("Name, e.g. Team key", "Nom, ex. Clé équipe")), Self::on_field, window, cx);
        let placeholder = match &variable {
            Some(v) => tr_format!("API key ({v})", "Clé d'API ({v})"),
            None => tr("API key", "Clé d'API").to_string(),
        };
        let key = self.fields.get(&key_key, None, false, |s| s.masked(true).placeholder(placeholder), Self::on_field, window, cx);
        let ready = !self.fields.value(&name_key, cx).trim().is_empty() && self.fields.filled(&key_key, true, cx);
        let t = *cx.tokens();
        let esc = cx.entity().downgrade();
        let (d1, d2, d3) = (driver.clone(), driver.clone(), driver.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |w, cx| {
                let _ = esc.update(cx, |this, cx| this.close_add(&d1, w, cx));
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(12.0))
                    .gap_y(px(8.0))
                    .child(field(&name, window, cx).w(px(224.0)))
                    .when(engine.api_endpoints.len() > 1, |d| {
                        let l = cx.listener(move |this, v: &ApiEndpointId, _, cx| {
                            this.endpoints.insert(d2.clone(), *v);
                            cx.notify();
                        });
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("Endpoint", "Point d'accès")))
                                .child(segmented(
                                    format!("agents-provider-add-{}", engine.id),
                                    &endpoint.unwrap_or(ApiEndpointId::Anthropic),
                                    engine.api_endpoints.iter().map(|a| (a.id, SharedString::from(a.name.clone()))).collect(),
                                    move |v, w, cx| l(&v, w, cx),
                                    cx,
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(mono_field(&key, window, cx).flex_1())
                    .child(Button::new(SharedString::from(format!("add-{driver}-cancel"))).tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(
                        {
                            let d = driver.clone();
                            move |this, _, w, cx| this.close_add(&d, w, cx)
                        },
                    )))
                    .child(
                        Button::new(SharedString::from(format!("add-{driver}-do")))
                            .tone(Tone::Raised)
                            .label(tr("Add", "Ajouter"))
                            .disabled(busy || !ready)
                            .on_click(cx.listener(move |this, _, w, cx| this.submit_add(d3.clone(), w, cx))),
                    ),
            )
            .child(note(tr(
                "Billed by usage. The key is stored in this machine’s vault and won’t be shown again. Replace it to make changes.",
                "Facturée à l'usage. La clé part au coffre de la machine et n'est plus jamais affichée ; pour la changer, on la remplace.",
            ), cx))
            .into_any_element()
    }

    fn driver_footer(&mut self, engine: Option<&EngineDescriptor>, driver: &str, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(engine) = engine else { return vec![] };
        let mut out = Vec::new();
        if takes_api_keys(Some(engine)) {
            if self.adding.contains(driver) {
                out.push(self.add_api_key(engine, busy, window, cx));
            } else {
                let d = driver.to_string();
                out.push(add_row(
                    SharedString::from(format!("add-key-{driver}")),
                    tr("Add API key", "Ajouter une clé d'API"),
                    busy,
                    cx.listener(move |this, _, _, cx| {
                        this.adding.insert(d.clone());
                        cx.notify();
                    }),
                    cx,
                ));
            }
        }
        if engine.accounts && !engine.trial {
            let d = driver.to_string();
            out.push(link_row(
                SharedString::from(format!("add-sub-{driver}")),
                Lucide::ArrowUpRight,
                tr_format!("Add a subscription by adding an account on the {} page", "Ajouter un abonnement : un compte, sur la page de {}", engine.name),
                false,
                cx.listener(move |this, _, _, cx| this.store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Engine(d.clone()), cx))),
                cx,
            ));
        }
        if !takes_api_keys(Some(engine)) && !engine.accounts {
            out.push(
                row()
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(cx.tokens().fg_muted)
                    .child(tr_format!(
                        "Connect providers in the {} terminal. There’s nothing to add here.",
                        "Les fournisseurs de {} se connectent dans son terminal : rien à ajouter ici.", engine.name))
                    .into_any_element(),
            );
        }
        out
    }

    fn add_endpoint(&mut self, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = self.fields.get("ep-name", None, true, |s| s.placeholder(tr("Name, e.g. Internal gateway", "Nom, ex. Passerelle interne")), Self::on_field, window, cx);
        let url = self.fields.get("ep-url", None, false, |s| s.placeholder(tr("https://llm.example.dev/v1", "https://llm.exemple.dev/v1")), Self::on_field, window, cx);
        let key = self.fields.get("ep-key", None, false, |s| s.masked(true).placeholder(tr("API key (OPENAI_COMPATIBLE_API_KEY)", "Clé d'API (OPENAI_COMPATIBLE_API_KEY)")), Self::on_field, window, cx);
        if self.models == Models::Declared && self.ids.is_none() {
            let area = cx.new(|cx| TextareaState::new(window, cx).rows(3).placeholder(tr(
                "One ID per line\nmistral-large-latest",
                "Un identifiant par ligne\nmistral-large-latest",
            )));
            let sub = cx.subscribe(&area, |_, _, _: &InputEvent, cx| cx.notify());
            self.ids = Some((area, sub));
        }
        let ready = self.endpoint_ready(cx);
        let esc = cx.entity().downgrade();
        let l = cx.listener(|this, v: &Models, _, cx| {
            this.models = *v;
            cx.notify();
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |w, cx| {
                let _ = esc.update(cx, |this, cx| this.close_endpoint(w, cx));
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(12.0))
                    .gap_y(px(8.0))
                    .child(field(&name, window, cx).w(px(224.0)))
                    .child(mono_field(&url, window, cx).min_w_0().flex_1()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_x(px(12.0))
                    .gap_y(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("Models", "Modèles")))
                            .child(segmented(
                                "agents-provider-add-endpoint",
                                &self.models,
                                vec![(Models::Discover, tr("Discovered", "Découverts").into()), (Models::Declared, tr("Declared", "Déclarés").into())],
                                move |v, w, cx| l(&v, w, cx),
                                cx,
                            )),
                    )
                    .when_some(self.ids.as_ref().filter(|_| self.models == Models::Declared), |d, (area, _)| d.child(mono_area(area, cx).flex_1())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(mono_field(&key, window, cx).flex_1())
                    .child(Button::new("ep-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, w, cx| this.close_endpoint(w, cx))))
                    .child(
                        Button::new("ep-do")
                            .tone(Tone::Raised)
                            .label(tr("Add", "Ajouter"))
                            .disabled(busy || !ready)
                            .on_click(cx.listener(|this, _, w, cx| this.submit_endpoint(w, cx))),
                    ),
            )
            .child(note(
                tr(
                    "Use HTTPS with no credentials or query parameters in the URL. The key goes into the vault and won’t be shown again.",
                    "HTTPS seulement, sans identifiants ni paramètres dans l'adresse. La clé part au coffre et ne se réaffiche plus.",
                ),
                cx,
            ))
            .into_any_element()
    }

    fn endpoint_footer(&mut self, on: bool, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !on {
            return link_row(
                "endpoint-flag",
                Lucide::ArrowUpRight,
                tr(
                    "The providers.declarative flag is off. These instances are listed but unavailable",
                    "Drapeau providers.declarative éteint : ces instances restent listées, indisponibles",
                ),
                false,
                cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Flags), cx))),
                cx,
            );
        }
        if self.adding_endpoint {
            self.add_endpoint(busy, window, cx)
        } else {
            add_row(
                "endpoint-add",
                tr("Add OpenAI-compatible endpoint", "Ajouter un point d'accès compatible OpenAI"),
                busy,
                cx.listener(|this, _, _, cx| {
                    this.adding_endpoint = true;
                    cx.notify();
                }),
                cx,
            )
        }
    }
}

impl Render for ProvidersPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let slot = s.providers.clone();
        let engines = s.settings_engines().to_vec();
        let declarative = s.flags.flags.as_ref().and_then(|f| f.iter().find(|f| f.name == "providers.declarative")).is_some_and(|f| f.next);
        let busy = slot.op.is_some();

        let aside = slot.instances.as_ref().map(|_| {
            refresh_button(
                "providers-reload",
                tr("Refresh providers", "Relire les fournisseurs"),
                slot.loading,
                slot.loading || busy,
                cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.load_providers(true, cx)).detach()),
                cx,
            )
        });
        let reload = cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.load_providers(true, cx)).detach());

        let mut body: Vec<AnyElement> = Vec::new();
        match &slot.instances {
            None => {
                let inner = match &slot.error {
                    Some(e) => failed("providers-retry", tr("Could not load providers", "Fournisseurs illisibles"), e, reload, cx),
                    None => pending(tr("Loading providers…", "Lecture des fournisseurs…"), cx),
                };
                body.push(group([inner], cx).into_any_element());
            }
            Some(list) if list.is_empty() => body.push(group([pending(tr("No instances on this machine.", "Aucune instance sur cette machine."), cx)], cx).into_any_element()),
            Some(list) => {
                let mut groups = group_by_driver(list, &engines);
                if declarative && !groups.iter().any(|g| g.driver == DECLARATIVE_DRIVER) {
                    groups.push(InstanceGroup { driver: DECLARATIVE_DRIVER.to_string(), engine: None, instances: vec![] });
                }
                for (i, g) in groups.iter().enumerate() {
                    let engine = g.engine.clone();
                    let mut rows: Vec<AnyElement> =
                        g.instances.iter().map(|v| self.instance_row(v, engine.as_ref(), slot.op.as_ref(), window, cx)).collect();
                    if g.driver == DECLARATIVE_DRIVER {
                        rows.push(self.endpoint_footer(declarative, busy, window, cx));
                    } else {
                        rows.extend(self.driver_footer(engine.as_ref(), &g.driver, busy, window, cx));
                    }
                    let aside = if g.instances.is_empty() { tr("providers.declarative flag", "drapeau providers.declarative").to_string() } else { group_summary(&g.instances) };
                    body.push(
                        section(
                            SharedString::from(format!("agents-providers-{}", g.driver)),
                            driver_name(&g.driver, engine.as_ref()),
                            Some(div().child(aside).into_any_element()),
                            i == 0,
                            group(rows, cx),
                            cx,
                        )
                        .into_any_element(),
                    );
                }
            }
        }

        let refetch_failed = match (&slot.instances, &slot.error) {
            (Some(_), Some(e)) => Some(
                div()
                    .mb(px(24.0))
                    .child(group([failed("providers-refetch", tr("Refresh failed", "Relecture en échec"), e, cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.load_providers(true, cx)).detach()), cx)], cx))
                    .into_any_element(),
            ),
            _ => None,
        };

        div()
            .child(page_head(
                tr("Providers", "Fournisseurs"),
                tr(
                    "Engines use these subscription accounts and API keys. Keys are stored in this machine’s vault and won’t be shown again.",
                    "Les comptes d'abonnement et les clés d'API sur lesquels travaillent les moteurs. Une clé part au coffre de la machine et ne se réaffiche pas.",
                ),
                aside,
                cx,
            ))
            .children(action_error(
                "providers-error",
                slot.action_error.as_deref(),
                cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_providers_error(cx))),
                cx,
            ))
            .children(refetch_failed)
            .children(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nom_borne() {
        assert_eq!(capped("abc", 3), None);
        assert_eq!(capped("abcé", 3).as_deref(), Some("abc"));
        assert_eq!(capped(&"é".repeat(70), NAME_MAX).map(|s| s.chars().count()), Some(64));
    }

    #[test]
    fn cle_envoyee_telle_quelle() {
        assert_eq!(secret_value("  sk-1 ".into(), true), Some("  sk-1 ".into()));
        assert_eq!(secret_value("   ".into(), true), None);
        assert_eq!(secret_value("   ".into(), false), Some("   ".into()));
        assert_eq!(secret_value(String::new(), false), None);
    }

    fn instance(auth: AuthMethod, availability: InstanceAvailability) -> InstanceView {
        InstanceView {
            id: "claude-2".into(),
            driver: "claude".into(),
            label: Some("Clé équipe".into()),
            auth,
            borrowed: false,
            default: false,
            availability,
            created_at_ms: None,
            legacy_account: None,
            duplicate_of: None,
            endpoint: None,
            base_url: None,
        }
    }

    #[test]
    fn description_d_une_instance() {
        let v = instance(AuthMethod::ApiKey, InstanceAvailability::Ready);
        assert_eq!(instance_description(&v, None), "API key · key in this machine’s vault");
        let off = instance(AuthMethod::Subscription, InstanceAvailability::Disabled);
        assert_eq!(instance_description(&off, None), "Subscription · disabled. Sessions cannot start on this instance");
        let missing = instance(AuthMethod::ApiKey, InstanceAvailability::Unavailable("claude-2 : clé absente du coffre de la machine".into()));
        assert_eq!(instance_description(&missing, None), "API key");
    }

    #[test]
    fn textes_de_la_cle_et_du_retrait() {
        assert_eq!(key_panel_text("Clé équipe", true), ("Key for Clé équipe".to_string(), "Save key"));
        assert_eq!(key_panel_text("Clé équipe", false), ("New key for Clé équipe".to_string(), "Replace key"));
        let v = instance(AuthMethod::ApiKey, InstanceAvailability::Ready);
        assert!(remove_message("Clé équipe", &v).starts_with("Remove “Clé équipe”? The key will be removed from this machine’s vault"));
        assert!(enabled_title(true).starts_with("Enabled"));
        assert!(enabled_title(false).starts_with("Disabled"));
    }
}
