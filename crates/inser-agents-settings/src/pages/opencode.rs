//! Page « OpenCode » (`settings/OpenCodePage.tsx`, lot 5, AC-5.3) : `harness_opencode_settings`
//! et `_save` (termorcharness 0.2.4). Identité, exécution, variables d'environnement, modèles
//! personnalisés. Les valeurs secrètes (mot de passe du serveur, valeur d'une variable) se
//! saisissent dans des champs masqués : elles ne vivent que dans le champ, sont lues à l'envoi,
//! confirmé d'abord, puis les champs sont vidés ; jamais relues du harness (il ne les rend pas),
//! ni gardées dans un état, une erreur ou un stockage. Un refus du harness s'affiche tel quel.

use inser_ui::control::{Control, ControlStyle as _};
use std::collections::{HashMap, HashSet};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{Focusable as _, InteractiveElement as _, StatefulInteractiveElement as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div, px,
};
use inser_agents::harness::{OpenCodeSettingsSave, OpenCodeSettingsView, harness_client, unknown_method};
use inser_agents::settings::opencode::{DraftVariable, OpenCodeDraft, changed, custom_model, draft_of, draft_problem, update_of};
use inser_agents::settings::page_models::{save_confirm_text, secret_count};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{
    Button, Tone, add_row, failed, field, form_field, group, inline_error, on_escape, pending, row, row_icon_button, section,
    toggle,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use crate::roles;

fn help() -> &'static str {
    tr(
        "Run OpenCode locally or connect to an OpenCode server. Passwords and variables are stored in this machine’s vault.",
        "OpenCode lancé sur ce PC, ou un serveur OpenCode à joindre. Mot de passe et variables vont au coffre de la machine.",
    )
}

/// Clé du champ du mot de passe parmi les champs secrets.
const PASSWORD: &str = "password";

/// Le moteur que règle cette page (`EngineDescriptor.id`).
const OPENCODE: &str = "opencode";

/// L'aide du mot de passe.
/// Longueur maximale du nom affiché (`maxLength={128}`).
pub const LABEL_MAX: usize = 128;

pub fn password_hint(remove: bool, set: bool) -> &'static str {
    if remove {
        tr("Saving will remove the stored password.", "Le mot de passe enregistré sera retiré à l'enregistrement.")
    } else if set {
        tr("Already in the vault. Leave blank to keep it.", "Déjà enregistré dans le coffre. Laisse le champ vide pour le garder.")
    } else {
        tr("Optional. Stored in this machine’s vault.", "Facultatif. Enregistré dans le coffre de cette machine.")
    }
}

/// La taille peut dépasser i64::MAX : conserver tous les chiffres avant de les grouper.
pub fn context_text(tokens: u64) -> String {
    let out = inser_agents::zone::group_digits(&tokens.to_string());
    tr_format!("{out} context tokens", "{out} tokens de contexte")
}

/// Lecture de la configuration.
enum Load {
    Reading,
    Failed(String),
    /// Harness sans `harness_opencode_settings`.
    Unsupported,
    Ready,
}

/// Le formulaire, construit sur une vue lue (ou enregistrée).
struct Form {
    view: OpenCodeSettingsView,
    draft: OpenCodeDraft,
    label: Entity<InputState>,
    binary: Entity<InputState>,
    server: Entity<InputState>,
    /// Champs secrets, par clé (`password`, ou la clé d'une variable) : masqués, jamais lus avant l'envoi.
    secrets: HashMap<String, Entity<InputState>>,
    /// Noms des nouvelles variables, par clé.
    names: HashMap<String, Entity<InputState>>,
    /// Clés des champs secrets remplis (jamais leur valeur).
    typed: HashSet<String>,
    confirming: bool,
    busy: bool,
    error: Option<String>,
    saved: bool,
    next: u32,
    model_id: Entity<InputState>,
    model_name: Entity<InputState>,
    model_context: Entity<InputState>,
    model_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub struct OpenCodePage {
    load: Load,
    form: Option<Form>,
    /// Vue lue, en attente d'une fenêtre pour construire le formulaire (au prochain rendu).
    fresh: Option<OpenCodeSettingsView>,
    /// « Annuler » de la confirmation (`autoFocus`), et ce qui avait le focus avant elle.
    confirm_cancel: FocusHandle,
    return_focus: Option<FocusHandle>,
}

impl OpenCodePage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this =
            Self { load: Load::Reading, form: None, fresh: None, confirm_cancel: cx.focus_handle().tab_stop(true), return_focus: None };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if let Load::Failed(_) = self.load {
            self.load = Load::Reading;
        }
        let call = harness_client(cx).opencode_settings();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(view) => {
                        this.load = Load::Ready;
                        this.fresh = Some(view);
                    }
                    Err(e) if unknown_method(&e, "harness_opencode_settings") => this.load = Load::Unsupported,
                    Err(e) => {
                        if this.form.is_none() {
                            this.load = Load::Failed(e);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Le formulaire neuf d'une vue : champs remplis, champs secrets vides.
    fn build(view: OpenCodeSettingsView, saved: bool, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let draft = draft_of(&view);
        let text_input = |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (value, placeholder) = (value.to_string(), placeholder.to_string());
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            })
        };
        let label = text_input(&draft.label, "", window, cx);
        // `maxLength={128}` du nom affiché.
        label.update(cx, |s, cx| s.set_validator(|text, _| text.chars().count() <= LABEL_MAX, cx));
        let binary = text_input(&draft.binary_path, "", window, cx);
        let server = text_input(&draft.server_url, "https://", window, cx);
        let model_id = text_input("", tr("provider/model", "fournisseur/modèle"), window, cx);
        let model_name = text_input("", tr("Model name", "Nom du modèle"), window, cx);
        let model_context = text_input("", tr("Context", "Contexte"), window, cx);
        let mut subscriptions = vec![
            cx.subscribe(&label, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let v = input.read(cx).value().to_string();
                    this.patch(cx, |d| d.label = v);
                }
            }),
            cx.subscribe(&binary, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let v = input.read(cx).value().to_string();
                    this.patch(cx, |d| d.binary_path = v);
                }
            }),
            cx.subscribe(&server, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let v = input.read(cx).value().to_string();
                    this.patch(cx, |d| d.server_url = v);
                }
            }),
        ];
        for input in [&model_id, &model_name, &model_context] {
            subscriptions.push(cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.add_model(window, cx);
                }
            }));
        }
        let mut form = Form {
            view: view.clone(),
            draft: draft.clone(),
            label,
            binary,
            server,
            secrets: HashMap::new(),
            names: HashMap::new(),
            typed: HashSet::new(),
            confirming: false,
            busy: false,
            error: None,
            saved,
            next: 0,
            model_id,
            model_name,
            model_context,
            model_error: None,
            _subscriptions: subscriptions,
        };
        let placeholder = if view.password_set { tr("Saved value", "Valeur enregistrée") } else { tr("Optional", "Facultatif") };
        Self::add_secret(&mut form, PASSWORD, placeholder, window, cx);
        for v in &draft.variables {
            Self::add_secret(&mut form, &v.key, tr("Saved value", "Valeur enregistrée"), window, cx);
        }
        form
    }

    /// Un champ secret masqué : seule sa présence (rempli ou non) est suivie.
    fn add_secret(form: &mut Form, key: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(placeholder));
        let k = key.to_string();
        form._subscriptions.push(cx.subscribe(&input, move |this, input, ev: &InputEvent, cx| {
            if let (InputEvent::Change, Some(f)) = (ev, this.form.as_mut()) {
                let filled = !input.read(cx).value().is_empty();
                if filled {
                    f.typed.insert(k.clone());
                } else {
                    f.typed.remove(&k);
                }
                f.saved = false;
                cx.notify();
            }
        }));
        form.secrets.insert(key.to_string(), input);
    }

    fn patch(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut OpenCodeDraft)) {
        if let Some(f) = self.form.as_mut() {
            edit(&mut f.draft);
            f.saved = false;
            f.confirming = false;
        }
        cx.notify();
    }

    /// « + Ajouter une variable » : un nom à saisir, une valeur masquée.
    pub fn add_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        let key = format!("new:{}", f.next);
        f.next += 1;
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("VARIABLE_NAME", "NOM_VARIABLE")));
        let k = key.clone();
        f._subscriptions.push(cx.subscribe(&name, move |this, input, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                let v = input.read(cx).value().to_string();
                let k = k.clone();
                this.patch(cx, |d| {
                    if let Some(x) = d.variables.iter_mut().find(|x| x.key == k) {
                        x.name = v;
                    }
                });
            }
        }));
        window.focus(&name.read(cx).focus_handle(cx), cx);
        f.names.insert(key.clone(), name);
        Self::add_secret(f, &key, tr("Value", "Valeur"), window, cx);
        self.patch(cx, |d| d.variables.push(DraftVariable { key, name: String::new(), stored: false }));
    }

    fn remove_variable(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        if let Some(input) = f.secrets.remove(key) {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        f.names.remove(key);
        f.typed.remove(key);
        let key = key.to_string();
        self.patch(cx, |d| d.variables.retain(|x| x.key != key));
    }

    fn add_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        let id = f.model_id.read(cx).value().to_string();
        let name = f.model_name.read(cx).value().to_string();
        let context = f.model_context.read(cx).value().to_string();
        match custom_model(&id, &name, &context, &f.draft.custom_models) {
            Err(e) => {
                f.model_error = Some(e);
                cx.notify();
            }
            Ok(model) => {
                f.model_error = None;
                let inputs = [f.model_id.clone(), f.model_name.clone(), f.model_context.clone()];
                self.patch(cx, |d| d.custom_models.push(model));
                for input in inputs {
                    input.update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
        }
    }

    /// « Enregistrer… » : ouvre la confirmation ; rien n'est écrit avant.
    /// Le focus va à « Annuler » (`autoFocus`).
    pub fn ask_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.form.as_mut()
            && draft_problem(&f.draft).is_none()
        {
            f.confirming = true;
            self.return_focus = window.focused(cx);
            let focus = self.confirm_cancel.clone();
            window.defer(cx, move |w, cx| focus.focus(w, cx));
            cx.notify();
        }
    }

    /// Ferme la confirmation sans rien écrire ; le focus revient à « Enregistrer… ».
    fn cancel_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.form.as_mut() {
            f.confirming = false;
        }
        if let Some(focus) = self.return_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Les valeurs secrètes saisies, lues ici seulement, puis les champs vidés.
    fn take_secrets(f: &mut Form, window: &mut Window, cx: &mut Context<Self>) -> (Option<String>, HashMap<String, Option<String>>) {
        let mut take = |key: &str| -> Option<String> {
            let input = f.secrets.get(key)?;
            let value = input.read(cx).value().to_string();
            if value.is_empty() {
                return None;
            }
            input.update(cx, |s, cx| s.set_value("", window, cx));
            Some(value)
        };
        let password = take(PASSWORD);
        let values = f.draft.variables.iter().map(|v| (v.key.clone(), take(&v.key))).collect();
        f.typed.clear();
        (password, values)
    }

    /// Envoi confirmé : `harness_opencode_settings_save`, puis un formulaire neuf sur la réponse.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        if f.busy || draft_problem(&f.draft).is_some() {
            return;
        }
        let (password, values) = Self::take_secrets(f, window, cx);
        let update = update_of(&f.draft, password.as_deref(), &values);
        drop(values);
        f.busy = true;
        f.error = None;
        let call = harness_client(cx).save_opencode_settings(OpenCodeSettingsSave { update });
        let store = AgentsStore::global(cx);
        // Numéroté à l'envoi, sur la connexion d'alors : une réponse d'une connexion abandonnée,
        // ou plus ancienne qu'une autre déjà appliquée (page remplacée), ne change rien.
        let ticket = store.update(cx, |s, _| s.begin_engine_save(OPENCODE));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = call.await;
            // Activé ou désactivé ici, OpenCode doit l'être aussi pour la nouvelle session (envoi,
            // avis, sélecteur), sans reconnexion ; le nom affiché vient aussi de la liste des
            // moteurs. Le store l'apprend même si la page a été fermée ou remplacée pendant l'appel.
            if let Ok(view) = &result {
                let enabled = view.enabled;
                store.update(cx, |s, cx| s.engine_save_applied(ticket, enabled, cx).detach());
            }
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(view) => {
                        this.form = Some(Self::build(view, true, window, cx));
                    }
                    Err(e) => {
                        // Le refus tel quel ; les valeurs saisies ne sont pas gardées : elles se ressaisissent.
                        if let Some(f) = this.form.as_mut() {
                            f.error = Some(e);
                            f.confirming = false;
                            f.busy = false;
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// « Réinitialiser » : champs secrets vidés, formulaire de la vue enregistrée.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_ref() else { return };
        for input in f.secrets.values() {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let view = f.view.clone();
        self.form = Some(Self::build(view, false, window, cx));
        cx.notify();
    }

    fn form_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(f) = self.form.as_ref() else { return div().into_any_element() };
        let d = &f.draft;
        let busy = f.busy;
        let problem = draft_problem(d);
        let dirty = changed(d, &f.view) || !f.typed.is_empty();
        let hint = |s: &str| div().child(s.to_string()).into_any_element();
        let mono = |input: &Entity<InputState>, cx: &App| field(input, window, cx).text_role(roles::MONO, cx);

        // Identité.
        let this = cx.entity().downgrade();
        let identity = group(
            [
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(12.0))
                    .child(form_field(tr("Display name", "Nom affiché"), None, false, field(&f.label, window, cx), cx))
                    .into_any_element(),
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(t.fg).child(tr("Enable OpenCode", "Activer OpenCode")))
                            .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr(
                                "Available to new sessions when enabled.",
                                "Proposé aux nouvelles sessions quand il est activé.",
                            ))),
                    )
                    .child(toggle(
                        "agents-opencode-enabled",
                        d.enabled,
                        busy,
                        None,
                        move |on, _, cx| {
                            this.update(cx, |this, cx| this.patch(cx, |d| d.enabled = on)).ok();
                        },
                        cx,
                    ))
                    .into_any_element(),
            ],
            cx,
        );

        // Exécution.
        let password = f.secrets.get(PASSWORD).cloned();
        let password_field = password.map(|p| {
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .child(secret_field(&p, d.remove_password, window, cx).flex_1())
                .when(f.view.password_set, |row| {
                    let remove = d.remove_password;
                    row.child(
                        Button::new("agents-opencode-password-remove")
                            .tone(if remove { Tone::Default } else { Tone::Ghost })
                            .label(if remove { tr("Keep", "Garder") } else { tr("Remove", "Retirer") })
                            .on_click(cx.listener(move |this, _, _, cx| this.patch(cx, |d| d.remove_password = !remove))),
                    )
                })
        });
        let run = group(
            [div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(12.0))
                .child(form_field(tr("Binary path", "Chemin du binaire"), Some(hint(tr(
                    "OpenCode executable used to start the local server.",
                    "Programme OpenCode utilisé pour démarrer le serveur local.",
                ))), false, mono(&f.binary, cx), cx))
                .child(form_field(tr("Server URL", "URL du serveur"), Some(hint(tr(
                    "Leave blank to start OpenCode locally on demand.",
                    "Laisse vide pour démarrer OpenCode localement à la demande.",
                ))), false, mono(&f.server, cx), cx))
                .child(form_field(
                    tr("Server password", "Mot de passe du serveur"),
                    Some(hint(password_hint(d.remove_password, f.view.password_set))),
                    false,
                    div().children(password_field),
                    cx,
                ))
                .into_any_element()],
            cx,
        );

        // Variables.
        let mut vars: Vec<AnyElement> = Vec::new();
        if d.variables.is_empty() {
            vars.push(pending(tr("No variables.", "Aucune variable."), cx));
        }
        for (i, v) in d.variables.iter().enumerate() {
            let name: AnyElement = if v.stored {
                div()
                    .w(px(200.0))
                    .flex_none()
                    .truncate()
                    .text_role(roles::MONO, cx)
                    .text_color(t.fg)
                    .child(v.name.clone())
                    .into_any_element()
            } else {
                match f.names.get(&v.key) {
                    Some(input) => mono(input, cx).w(px(200.0)).flex_none().into_any_element(),
                    None => div().w(px(200.0)).into_any_element(),
                }
            };
            let value = f.secrets.get(&v.key).map(|input| secret_field(input, false, window, cx).min_w_0().flex_1());
            let label = if v.name.is_empty() { tr_format!("variable {}", "la variable {}", i + 1) } else { v.name.clone() };
            let key = v.key.clone();
            vars.push(
                row()
                    .gap(px(8.0))
                    .child(name)
                    .children(value)
                    .child(row_icon_button(
                        SharedString::from(format!("agents-opencode-var-remove-{i}")),
                        Lucide::Trash,
                        tr_format!("Remove {label}", "Retirer {label}"),
                        false,
                        cx.listener(move |this, _, window, cx| this.remove_variable(&key, window, cx)),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        vars.push(add_row(
            "agents-opencode-var-add",
            tr("Add variable", "Ajouter une variable"),
            busy || d.variables.len() >= 64,
            cx.listener(|this, _, window, cx| this.add_variable(window, cx)),
            cx,
        ));

        // Modèles personnalisés.
        let mut models: Vec<AnyElement> = Vec::new();
        if d.custom_models.is_empty() {
            models.push(pending(tr("No custom models.", "Aucun modèle personnalisé."), cx));
        }
        for (i, m) in d.custom_models.iter().enumerate() {
            let id = m.id.clone();
            models.push(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x(px(8.0))
                            .child(div().text_color(t.fg).child(m.name.clone()))
                            .child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(m.id.clone()))
                            .when_some(m.context, |d, c| d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(context_text(c)))),
                    )
                    .child(row_icon_button(
                        SharedString::from(format!("agents-opencode-model-remove-{i}")),
                        Lucide::Trash,
                        tr_format!("Remove model {}", "Retirer le modèle {}", m.name),
                        busy,
                        cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.patch(cx, |d| d.custom_models.retain(|x| x.id != id));
                        }),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        models.push(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .py(px(10.0))
                .child(mono(&f.model_id, cx).w(px(200.0)))
                .child(field(&f.model_name, window, cx).min_w(px(128.0)).flex_1())
                .child(field(&f.model_context, window, cx).w(px(120.0)))
                .child(
                    Button::new("agents-opencode-model-add")
                        .icon(Lucide::Plus)
                        .label(tr("Add", "Ajouter"))
                        .disabled(busy || d.custom_models.len() >= 256)
                        .on_click(cx.listener(|this, _, window, cx| this.add_model(window, cx))),
                )
                .when_some(f.model_error.clone(), |row, e| {
                    row.child(
                        div()
                            .id("agents-opencode-model-error")
                            .role(gpui_kit::Role::Label)
                            .aria_label(e.clone())
                            .w_full()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.diag_error)
                            .child(e),
                    )
                })
                .into_any_element(),
        );

        // Pied : problème, « Enregistré », Réinitialiser, « Enregistrer… », puis la confirmation.
        let dismiss = cx.listener(|this: &mut Self, _, _, cx| {
            if let Some(f) = this.form.as_mut() {
                f.error = None;
            }
            cx.notify();
        });
        let footer: AnyElement = if f.confirming {
            let text_ = save_confirm_text(secret_count(d, &f.typed), d.remove_password);
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .rounded(px(8.0))
                .bg(t.group)
                .px(px(14.0))
                .py(px(10.0))
                .on_key_down(on_escape({
                    let this = cx.entity().downgrade();
                    move |w, cx| {
                        let _ = this.update(cx, |this, cx| this.cancel_save(w, cx));
                    }
                }))
                .child(div().min_w_0().flex_1().text_role(typography::LABEL, cx).text_color(t.fg).child(text_))
                .child(
                    Button::new("agents-opencode-confirm-cancel")
                        .tone(Tone::Ghost)
                        .label(tr("Cancel", "Annuler"))
                        .track_focus(&self.confirm_cancel)
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_save(window, cx))),
                )
                .child(
                    Button::new("agents-opencode-confirm-save")
                        .tone(Tone::Raised)
                        .label(if busy { tr("Saving…", "Enregistrement…") } else { tr("Save", "Enregistrer") })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(10.0))
                .when_some(problem.clone(), |d, p| {
                    d.child(
                        div()
                            .id("agents-opencode-problem")
                            .role(gpui_kit::Role::Label)
                            .aria_label(p.clone())
                            .mr_auto()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.diag_warning)
                            .child(p),
                    )
                })
                .when(f.saved && !dirty, |d| {
                    d.child(
                        div()
                            .mr_auto()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_muted)
                            .child(Icon::new(Lucide::Check).with_size(px(13.0)))
                            .child(tr("Saved", "Enregistré")),
                    )
                })
                .child(
                    Button::new("agents-opencode-reset")
                        .tone(Tone::Ghost)
                        .label(tr("Reset", "Réinitialiser"))
                        .disabled(!dirty || busy)
                        .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
                )
                .child(
                    Button::new("agents-opencode-save")
                        .tone(Tone::Raised)
                        .label(tr("Save…", "Enregistrer…"))
                        .disabled(!dirty || problem.is_some() || busy)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_save(window, cx))),
                )
                .into_any_element()
        };

        div()
            .child(section(
                "agents-opencode-identity",
                tr("Identity", "Identité"),
                Some(div().child(tr("the agent’s name and availability", "le nom de l'agent, et s'il est proposé")).into_any_element()),
                true,
                identity,
                cx,
            ))
            .child(section(
                "agents-opencode-run",
                tr("Program or server", "Programme ou serveur"),
                Some(div().child(tr("a local program or a server to connect to", "le programme de ce PC, ou un serveur à joindre")).into_any_element()),
                false,
                run,
                cx,
            ))
            .child(section(
                "agents-opencode-env",
                "Variables",
                Some(div().child(tr("passed to OpenCode, with values stored in the vault", "données à OpenCode ; leur valeur va au coffre")).into_any_element()),
                false,
                group(vars, cx),
                cx,
            ))
            .child(section(
                "agents-opencode-models",
                tr("Custom models", "Modèles personnalisés"),
                Some(div().child(tr("available alongside the models listed by OpenCode", "proposés en plus de ceux qu'OpenCode liste")).into_any_element()),
                false,
                group(models, cx),
                cx,
            ))
            .child(
                div()
                    .mt(px(24.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(inline_error("agents-opencode-error", f.error.as_deref(), dismiss, cx))
                    .child(footer),
            )
            .into_any_element()
    }
}

/// Champ masqué au style `FIELD` ; figé (`disabled`) : estompé, sans saisie.
fn secret_field(input: &Entity<InputState>, disabled: bool, window: &Window, cx: &App) -> gpui_kit::Div {
    let t = *cx.tokens();
    let focused = !disabled && input.read(cx).focus_handle(cx).is_focused(window);
    div()
        .control(Control::LG, (30.0, 6.0), cx)
        .min_w_0()
        .flex()
        .items_center()
        .bg(t.fills().field)
        .px(px(10.0))
        .text_role(typography::INPUT, cx)
        .text_color(t.fg)
        .when(disabled, |d| d.opacity(0.5))
        .when(!focused && !disabled, |d| d.hover(move |s| s.bg(t.chrome_hover)))
        .child(inser_ui::field::bare_input(input, typography::INPUT, cx).disabled(disabled).w_full())
}

impl Render for OpenCodePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        if let Some(view) = self.fresh.take() {
            self.form = Some(Self::build(view, false, window, cx));
        }
        let body: AnyElement = match &self.load {
            Load::Unsupported => div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .rounded(px(12.0))
                .bg(t.group)
                .px(px(14.0))
                .py(px(10.0))
                .child(div().mt(px(2.0)).flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::Info).with_size(px(15.0))))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_wrap()
                        .text_role(typography::LABEL, cx)
                        .text_color(t.fg_soft)
                        .child(tr("Unavailable with this version of the harness (", "Non disponible avec cette version du harness ("))
                        .child(div().text_role(roles::MONO, cx).child("harness_opencode_settings"))
                        .child(")."),
                )
                .into_any_element(),
            Load::Reading => group([pending(tr("Loading settings…", "Lecture de la configuration…"), cx)], cx).into_any_element(),
            Load::Failed(e) => {
                let e = e.clone();
                group([failed("agents-opencode-retry", tr("Could not read OpenCode settings", "Configuration OpenCode illisible"), &e, cx.listener(|this, _, _, cx| this.read(cx)), cx)], cx)
                    .into_any_element()
            }
            Load::Ready => self.form_view(window, cx),
        };
        // Sous les réglages du moteur OpenCode (« Agents › OpenCode ») : un intertitre, pas une page.
        div()
            .mt(px(40.0))
            .child(
                div()
                    .id("agents-opencode-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(tr("OpenCode settings", "Configuration OpenCode"))
                    .text_role(typography::EMPTY_TITLE, cx)
                    .text_color(t.fg)
                    .child(tr("OpenCode settings", "Configuration OpenCode")),
            )
            .child(div().mt(px(4.0)).mb(px(18.0)).text_role(typography::ROW_TITLE, cx).text_color(t.fg_muted).child(help()))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use inser_agents::harness::mock::MockHarness;
    use serde_json::json;

    use crate::test_support::fresh;

    const SAVE: &str = "harness_opencode_settings_save";

    fn mock(cx: &mut VisualTestContext) -> MockHarness {
        cx.update(|_, cx| harness_client(cx).mock().cloned()).expect("mock")
    }

    /// Laisse répondre le harness simulé et redessine.
    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..8 {
            cx.run_until_parked();
            mock(cx).settle();
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
        }
    }

    fn page(cx: &mut TestAppContext) -> (Entity<OpenCodePage>, VisualTestContext) {
        fresh(cx);
        let (page, vcx) = cx.add_window_view(OpenCodePage::new);
        let mut vcx = vcx.clone();
        settle(&mut vcx);
        assert!(page.read_with(&vcx, |p, _| p.form.is_some()), "formulaire construit");
        (page, vcx)
    }

    /// Saisie dans un champ, comme au clavier (événement `Change`).
    fn type_in(page: &Entity<OpenCodePage>, cx: &mut VisualTestContext, pick: impl Fn(&Form) -> Entity<InputState>, text: &str) {
        let input = page.read_with(cx, |p, _| pick(p.form.as_ref().expect("formulaire")));
        input.update_in(cx, |s, w, cx| s.insert(text.to_string(), w, cx));
        cx.run_until_parked();
    }

    fn stored(cx: &mut VisualTestContext) -> serde_json::Value {
        MockHarness::block_on(mock(cx).real_call("harness_opencode_settings", json!({}))).expect("configuration")
    }

    /// « OpenCode : rien n'est écrit sans confirmation, un secret saisi ne reste pas dans la fenêtre »
    #[gpui_kit::test]
    fn rien_sans_confirmation(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        type_in(&page, &mut vcx, |f| f.secrets[PASSWORD].clone(), "mot-de-passe-123");
        page.update_in(&mut vcx, |p, w, cx| p.add_variable(w, cx));
        let key = page.read_with(&vcx, |p, _| p.form.as_ref().and_then(|f| f.draft.variables.last()).map(|v| v.key.clone())).expect("variable");
        type_in(&page, &mut vcx, |f| f.names[&key].clone(), "OPENROUTER_API_KEY");
        type_in(&page, &mut vcx, |f| f.secrets[&key].clone(), "sk-cle-456");

        page.update_in(&mut vcx, |p, w, cx| p.ask_save(w, cx));
        settle(&mut vcx);
        assert!(mock(&mut vcx).calls_to(SAVE).is_empty(), "rien n'est écrit avant la confirmation");
        let text = page.read_with(&vcx, |p, _| {
            let f = p.form.as_ref().expect("formulaire");
            assert!(f.confirming);
            save_confirm_text(secret_count(&f.draft, &f.typed), f.draft.remove_password)
        });
        assert!(text.contains("2 secrets will be stored in the vault"), "{text}");

        page.update_in(&mut vcx, |p, w, cx| p.save(w, cx));
        settle(&mut vcx);
        assert_eq!(mock(&mut vcx).calls_to(SAVE).len(), 1);
        let saved = stored(&mut vcx);
        assert_eq!(saved["passwordSet"], json!(true));
        assert_eq!(saved["environment"], json!(["OPENROUTER_API_KEY"]));
        // Champs vidés, rien de relu : seule la présence est dite.
        page.read_with(&vcx, |p, cx| {
            let f = p.form.as_ref().expect("formulaire");
            let password = f.secrets[PASSWORD].read(cx);
            assert_eq!(password.value().as_ref(), "");
            // Le champ dit « Valeur enregistrée » : le formulaire neuf est bâti sur `passwordSet`.
            assert!(f.view.password_set);
            assert!(f.saved);
            for input in f.secrets.values() {
                assert_eq!(input.read(cx).value().as_ref(), "");
            }
        });
    }

    /// Un réglage texte (`field`) et un champ secret gardent leur bordure au focus.
    #[gpui_kit::test]
    fn les_champs_des_reglages_gardent_leur_bordure_au_focus(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        for (what, pick) in [("réglage texte", (|f: &Form| f.label.clone()) as fn(&Form) -> Entity<InputState>), ("réglage secret", |f: &Form| f.secrets[PASSWORD].clone())] {
            let input = page.read_with(&vcx, |p, _| pick(p.form.as_ref().expect("formulaire")));
            vcx.update(|w, cx| {
                input.update(cx, |s, cx| s.focus(w, cx));
                inser_ui::assert_focus_keeps_borders!(what, w, cx);
            });
        }
    }

    /// « OpenCode : le refus du harness s'affiche tel quel »
    #[gpui_kit::test]
    fn refus_tel_quel(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        type_in(&page, &mut vcx, |f| f.server.clone(), "ftp://serveur");
        page.update_in(&mut vcx, |p, w, cx| p.ask_save(w, cx));
        page.update_in(&mut vcx, |p, w, cx| p.save(w, cx));
        settle(&mut vcx);
        let error = page.read_with(&vcx, |p, _| p.form.as_ref().and_then(|f| f.error.clone()));
        // Le harness simulé répond en français, même quand les réglages sont en anglais.
        assert_eq!(error.as_deref(), Some("URL de serveur HTTP(S) attendue, sans identifiants ni paramètres"));
        assert_eq!(stored(&mut vcx)["serverUrl"], json!(""));
    }

    #[gpui_kit::test]
    fn enregistrer_survit_au_remplacement_de_la_page(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        let store = vcx.update(|_, cx| AgentsStore::global(cx));
        store.update(&mut vcx, |s, _| {
            let mut engine = crate::test_support::engine(OPENCODE, "OpenCode", "OpenCode");
            engine.enabled = Some(false);
            s.engines.push(engine);
        });
        let (release, wait) = smol::channel::bounded(1);
        mock(&mut vcx).set_override(SAVE, Some(std::sync::Arc::new(move |params, mock| {
            let wait = wait.clone();
            let answer = mock.real_call(SAVE, params);
            Box::pin(async move {
                wait.recv().await.expect("réponse retardée");
                answer.await
            })
        })));
        page.update_in(&mut vcx, |p, w, cx| {
            p.patch(cx, |d| d.enabled = true);
            p.save(w, cx);
        });
        let weak = page.downgrade();
        drop(page);
        vcx.update(|w, cx| w.replace_root(cx, OpenCodePage::new));
        settle(&mut vcx);
        assert!(weak.upgrade().is_none());
        let enabled = |vcx: &VisualTestContext| {
            store.read_with(vcx, |s, _| s.engines.iter().find(|e| e.id == OPENCODE).and_then(|e| e.enabled))
        };
        assert_eq!(enabled(&vcx), Some(false));
        release.try_send(()).unwrap();
        settle(&mut vcx);
        assert_eq!(enabled(&vcx), Some(true));
    }

    /// Retient chaque réponse d'enregistrement ; `release(i)` relâche celle du `i`-ième envoi.
    struct Held(std::sync::Arc<std::sync::Mutex<Vec<smol::channel::Sender<()>>>>);

    impl Held {
        fn on(mock: &MockHarness) -> Held {
            let senders = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let list = senders.clone();
            mock.set_override(SAVE, Some(std::sync::Arc::new(move |params, mock| {
                let (tx, rx) = smol::channel::bounded(1);
                list.lock().unwrap().push(tx);
                let answer = mock.real_call(SAVE, params);
                Box::pin(async move {
                    rx.recv().await.expect("réponse retardée");
                    answer.await
                })
            })));
            Held(senders)
        }

        fn sent(&self) -> usize {
            self.0.lock().unwrap().len()
        }

        fn release(&self, i: usize) {
            self.0.lock().unwrap()[i].try_send(()).unwrap();
        }
    }

    /// Le store garde OpenCode, qui annonce `enabled`.
    fn opencode_shown(store: &Entity<AgentsStore>, cx: &mut VisualTestContext, enabled: bool) {
        store.update(cx, |s, _| {
            s.engines.retain(|e| e.id != OPENCODE);
            let mut engine = crate::test_support::engine(OPENCODE, "OpenCode", "OpenCode");
            engine.enabled = Some(enabled);
            s.engines.push(engine);
        });
    }

    fn opencode_enabled(store: &Entity<AgentsStore>, cx: &VisualTestContext) -> Option<bool> {
        store.read_with(cx, |s, _| s.engines.iter().find(|e| e.id == OPENCODE).and_then(|e| e.enabled))
    }

    /// Page remplacée puis reconnexion pendant l'enregistrement : sa réponse, de l'ancienne
    /// connexion, ne change pas le moteur gardé de la nouvelle ; un enregistrement de la nouvelle
    /// connexion s'applique.
    #[gpui_kit::test]
    fn reponse_d_une_connexion_abandonnee_ignoree(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        let store = vcx.update(|_, cx| AgentsStore::global(cx));
        opencode_shown(&store, &mut vcx, false);
        let held = Held::on(&mock(&mut vcx));
        page.update_in(&mut vcx, |p, w, cx| {
            p.patch(cx, |d| d.enabled = true);
            p.save(w, cx);
        });
        drop(page);
        vcx.update(|w, cx| w.replace_root(cx, OpenCodePage::new));
        store.update(&mut vcx, |s, cx| s.disconnect(cx));
        opencode_shown(&store, &mut vcx, false);
        settle(&mut vcx);
        held.release(0);
        settle(&mut vcx);
        assert_eq!(opencode_enabled(&store, &vcx), Some(false), "réponse de l'ancienne connexion écartée");

        let page = vcx.update(|w, _| w.root::<OpenCodePage>()).flatten().expect("page neuve");
        page.update_in(&mut vcx, |p, w, cx| {
            p.patch(cx, |d| d.enabled = true);
            p.save(w, cx);
        });
        settle(&mut vcx);
        held.release(1);
        settle(&mut vcx);
        assert_eq!(opencode_enabled(&store, &vcx), Some(true));
    }

    /// Deux enregistrements (page remplacée entre les deux) dont les réponses arrivent dans
    /// l'ordre inverse : la plus ancienne, arrivée après, ne remplace pas la plus récente.
    #[gpui_kit::test]
    fn deux_reponses_hors_ordre(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        let store = vcx.update(|_, cx| AgentsStore::global(cx));
        opencode_shown(&store, &mut vcx, false);
        let held = Held::on(&mock(&mut vcx));
        page.update_in(&mut vcx, |p, w, cx| {
            p.patch(cx, |d| d.enabled = true);
            p.save(w, cx);
        });
        drop(page);
        vcx.update(|w, cx| w.replace_root(cx, OpenCodePage::new));
        settle(&mut vcx);
        let page = vcx.update(|w, _| w.root::<OpenCodePage>()).flatten().expect("page neuve");
        page.update_in(&mut vcx, |p, w, cx| {
            p.patch(cx, |d| d.enabled = false);
            p.save(w, cx);
        });
        settle(&mut vcx);
        assert_eq!(held.sent(), 2);
        held.release(1);
        settle(&mut vcx);
        assert_eq!(opencode_enabled(&store, &vcx), Some(false));
        held.release(0);
        settle(&mut vcx);
        assert_eq!(opencode_enabled(&store, &vcx), Some(false), "la réponse la plus ancienne est écartée");
    }

    /// Fenêtre fermée pendant l'enregistrement : sa réponse met quand même le store à jour.
    #[gpui_kit::test]
    fn enregistrer_survit_a_la_fermeture_de_la_fenetre(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        let store = vcx.update(|_, cx| AgentsStore::global(cx));
        opencode_shown(&store, &mut vcx, false);
        let m = mock(&mut vcx);
        let held = Held::on(&m);
        page.update_in(&mut vcx, |p, w, cx| {
            p.patch(cx, |d| d.enabled = true);
            p.save(w, cx);
        });
        let weak = page.downgrade();
        drop(page);
        vcx.update(|w, _| w.remove_window());
        cx.run_until_parked();
        assert!(weak.upgrade().is_none());
        held.release(0);
        for _ in 0..8 {
            cx.run_until_parked();
            m.settle();
            cx.run_until_parked();
        }
        assert_eq!(store.read_with(cx, |s, _| s.engines.iter().find(|e| e.id == OPENCODE).and_then(|e| e.enabled)), Some(true));
    }

    /// Activer OpenCode ici le dit au moteur que garde le store (celui que lit la nouvelle
    /// session) ; un refus du harness n'y change rien.
    #[gpui_kit::test]
    fn activer_le_dit_au_store(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        let store = vcx.update(|_, cx| AgentsStore::global(cx));
        let enabled = |vcx: &mut VisualTestContext| {
            store.read_with(vcx, |s, _| s.engines.iter().find(|e| e.id == OPENCODE).and_then(|e| e.enabled))
        };
        store.update(&mut vcx, |s, _| {
            let mut opencode = crate::test_support::engine(OPENCODE, "OpenCode", "OpenCode");
            opencode.enabled = Some(false);
            s.engines.push(opencode);
        });
        // Refusé : rien ne change.
        type_in(&page, &mut vcx, |f| f.server.clone(), "ftp://serveur");
        page.update_in(&mut vcx, |p, _, cx| p.patch(cx, |d| d.enabled = true));
        page.update_in(&mut vcx, |p, w, cx| p.save(w, cx));
        settle(&mut vcx);
        assert!(page.read_with(&vcx, |p, _| p.form.as_ref().and_then(|f| f.error.clone())).is_some());
        assert_eq!(enabled(&mut vcx), Some(false));
        // Accepté : le moteur gardé est activé, puis désactivé de même.
        page.update_in(&mut vcx, |p, w, cx| {
            let input = p.form.as_ref().expect("formulaire").server.clone();
            input.update(cx, |s, cx| s.set_value("", w, cx));
            p.patch(cx, |d| d.server_url.clear());
            p.save(w, cx);
        });
        settle(&mut vcx);
        assert_eq!(stored(&mut vcx)["enabled"], json!(true));
        assert_eq!(enabled(&mut vcx), Some(true));
        page.update_in(&mut vcx, |p, w, cx| {
            p.patch(cx, |d| d.enabled = false);
            p.save(w, cx);
        });
        settle(&mut vcx);
        assert_eq!(enabled(&mut vcx), Some(false));
    }

    /// Le nom affiché garde 128 caractères au plus (`maxLength`).
    #[gpui_kit::test]
    fn nom_borne(cx: &mut TestAppContext) {
        let (page, mut vcx) = page(cx);
        let long = "x".repeat(LABEL_MAX + 1);
        type_in(&page, &mut vcx, |f| f.label.clone(), &long);
        let len = page.read_with(&vcx, |p, cx| p.form.as_ref().map(|f| f.label.read(cx).value().chars().count()));
        assert!(len.is_some_and(|n| n <= LABEL_MAX), "{len:?}");
    }

    #[test]
    fn aides() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(password_hint(true, true), "Saving will remove the stored password.");
        assert_eq!(password_hint(false, true), "Already in the vault. Leave blank to keep it.");
        assert_eq!(password_hint(false, false), "Optional. Stored in this machine’s vault.");
        assert_eq!(context_text(128000), "128,000 context tokens");
        assert_eq!(context_text(512), "512 context tokens");
        assert_eq!(context_text(u64::MAX), "18,446,744,073,709,551,615 context tokens");
        with_language(Language::French, || {
            assert_eq!(password_hint(false, true), "Déjà enregistré dans le coffre. Laisse le champ vide pour le garder.");
            assert_eq!(context_text(128000), "128\u{202f}000 tokens de contexte");
        });
    }
}
