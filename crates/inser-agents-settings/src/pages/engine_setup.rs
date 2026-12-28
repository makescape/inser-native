//! Sections « Programme » et « Comptes » de la page d'un moteur (`settings/EngineSetup.tsx`),
//! d'après termorcharness v0.2.2 : `harness_engine_maintenance` / `_install` /
//! `harness_install_cancel` / `harness_engine_update`, `harness_engine_accounts` / `_account_add` /
//! `_rename` / `_remove`, `harness_account`, `harness_login` (+ `_url`, `_code`, `_cancel`) et
//! `harness_logout`. Messages du harness tels quels. Une vue, [`EngineSetupSections`], garde l'état
//! local (renommage, retrait, ajout, code de connexion, confirmation de mise à jour).

use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use inser_agents::defaults::TaskDefaultsStore;
use inser_agents::harness::{
    AccountView, Compatibility, CompatibilityStatus, EngineDescriptor, EngineMaintenance, ListedAccount, ManifestOrigin, Owner, ProgramSource, UpdateAdvisory,
};
use inser_agents::settings::page_models::{ModelsBody, catalog_source};
use inser_agents::settings::setup::{
    EngineStatus, StatusDot, account_name, account_renamed, compatibility_notice, duplicate_name, installable, merged_with_cli, needs_sign_in, owner_label,
    program_ready, shown_accounts, source_label, update_notice, update_offered, version_label,
};
use inser_agents::store::{AgentsStore, EngineOp, EngineSetup, ONLY_ACCOUNT};
use inser_agents_ui::widgets::settings_ui::{
    Button, Confirm, CopyLine, RowActions, Tone, WithFocus, action_error, add_row, dot, failed, field, focusable, group, input_value, on_escape,
    pending, progress, row, section, selectable, tag,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use crate::roles;
use super::engines::maintenance_action;

// ---------- petites briques partagées par les pages des moteurs ----------

/// Icône Lucide qui tourne quand `spinning` (relecture, recherche, mise à jour).
pub(crate) fn spin_icon(id: impl Into<ElementId>, icon: Lucide, size: f32, spinning: bool) -> AnyElement {
    let icon = Icon::new(icon).with_size(px(size)).flex_none();
    if spinning {
        let _ = id; // gardé pour les appelants : Spin n'a pas besoin d'id
        inser_ui::primitives::spin(icon, Duration::from_millis(1000)).into_any_element()
    } else {
        icon.into_any_element()
    }
}

/// Bouton icône (24 px, ou 22 px dans une note de section), son nom en info-bulle.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    icon: AnyElement,
    label: impl Into<SharedString>,
    size: f32,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let _ = cx;
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    WithFocus::new(id.clone(), move |focus, _, cx| {
        let t = *cx.tokens();
        focusable(div().id(id), &focus, !disabled, cx)
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(6.0))
            .text_color(t.fg_muted)
            .when(disabled, |d| d.opacity(0.5))
            .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(on_click))
            .tooltip(move |w, cx| tooltip(label.clone(), w, cx))
            .child(icon)
            .into_any_element()
    })
    .into_any_element()
}

/// Statut d'un moteur sur une ligne (`StatusLine`) : point, libellé (jaune pour un compte à
/// reconnecter), puis `extra` (le résumé) à la suite, tronqués ensemble ; détail en info-bulle.
pub(crate) fn engine_status_line(id: impl Into<ElementId>, status: &EngineStatus, extra: String, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let title = status.title.clone();
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(format!("{}{extra}", status.label))
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(7.0))
        .text_role(typography::DESCRIPTION, cx)
        .text_color(t.fg_muted)
        .child(dot(status.dot, cx))
        .child(
            div()
                .flex()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(div().flex_none().when(status.dot == StatusDot::Warn, |d| d.text_color(t.diag_warning)).child(status.label.clone()))
                .child(div().min_w_0().truncate().child(extra)),
        )
        .when_some(title, |d, title| d.tooltip(move |w, cx| tooltip(title.clone(), w, cx)))
        .test_support()
        .into_any_element()
}

/// Ligne de texte secondaire ([`typography::DESCRIPTION`]) sous un titre de ligne.
pub(crate) fn note(content: impl IntoElement, color: Rgba, cx: &App) -> Div {
    div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(color).child(content)
}

/// Chemin en mono `fg-faint`, tronqué, entier en info-bulle.
pub(crate) fn path_line(id: impl Into<ElementId>, value: &str, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let tip: SharedString = value.to_string().into();
    div()
        .id(id)
        .min_w_0()
        .truncate()
        .text_role(roles::MONO_CAPTION, cx)
        .text_color(t.fg_faint)
        .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
        .child(value.to_string())
        .into_any_element()
}

// ---------- logique tirée des vues (pure) ----------

/// Origine du manifeste, en clair.
pub fn origin_label(origin: ManifestOrigin) -> &'static str {
    match origin {
        ManifestOrigin::Embedded => tr("built in", "intégré"),
        ManifestOrigin::Online => tr("online", "en ligne"),
        ManifestOrigin::Cache => tr("cached", "en cache"),
    }
}

/// L'installeur donne son avis et parfois sa dernière version. La cible
/// effectivement installable peut être épinglée à une autre version.
pub fn advisory_text(status: UpdateAdvisory, latest: Option<&str>) -> String {
    let state = match status {
        UpdateAdvisory::BehindLatest => tr("Update available", "Mise à jour disponible"),
        UpdateAdvisory::Current => tr("Up to date", "À jour"),
        UpdateAdvisory::Unknown => tr("Update status unknown", "État de la mise à jour inconnu"),
    };
    match version_label(latest) {
        Some(v) => tr_format!("{state} · Latest version reported by the installer {v}", "{state} · Dernière version signalée par l’installeur {v}"),
        None if status == UpdateAdvisory::Unknown => state.into(),
        None => tr_format!("{state} according to the installer", "{state} selon l’installeur"),
    }
}

/// Ton d'un texte d'état.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Muted,
    Faint,
    Warn,
    Error,
}

/// Deuxième ligne d'un compte : adresse et état lus par `harness_account`, ou son erreur.
pub fn account_state(view: Option<&AccountView>, view_error: Option<&str>, logging_in: bool) -> (String, Ink) {
    if logging_in {
        return (tr("Signing in…", "Connexion en cours…").into(), Ink::Muted);
    }
    if let Some(e) = view_error {
        return (inser_agents::usage::account_reason(e), Ink::Error);
    }
    let Some(view) = view else { return (tr("Loading…", "Lecture…").into(), Ink::Faint) };
    if let Some(e) = &view.error {
        return (inser_agents::usage::account_reason(e), Ink::Warn);
    }
    if !view.connected {
        return (tr("Signed out", "Déconnecté").into(), Ink::Warn);
    }
    let org = view.organization.as_ref().filter(|o| Some(*o) != view.email.as_ref());
    let who: Vec<&str> = [view.email.as_deref(), org.map(String::as_str)].into_iter().flatten().filter(|s| !s.is_empty()).collect();
    if who.is_empty() { (tr("Signed in", "Connecté").into(), Ink::Muted) } else { (who.join(" · "), Ink::Muted) }
}

/// Ce que dit l'encadré de connexion.
/// DEV-INS-325 : le secours pour Claude, quand le harness ne donne pas la commande du compte
/// lui-même. Son code se colle dans le programme d'Anthropic, jamais dans un champ d'Inser ; la
/// connexion obtenue est celle du « Login du CLI ».
pub const CLAUDE_TERMINAL_LOGIN: &str = "claude auth login";

fn ink(ink: Ink, cx: &App) -> Rgba {
    let t = cx.tokens();
    match ink {
        Ink::Muted => t.fg_muted,
        Ink::Faint => t.fg_faint,
        Ink::Warn => t.diag_warning,
        Ink::Error => t.diag_error,
    }
}

// ---------- vue ----------

/// Longueur maximale d'un nom de compte (`maxLength={60}`).
pub(crate) const ACCOUNT_NAME_MAX: usize = 60;

/// Bandeau d'erreur, « Programme », puis « Comptes » (plusieurs comptes) ou « Compte » (un seul).
pub struct EngineSetupSections {
    engine: String,
    store: Entity<AgentsStore>,
    /// Confirmation d'une mise à jour `confirm` ouverte.
    confirming: bool,
    /// « Confirmer la mise à jour » (le focus y va à l'ouverture), et ce qui avait le focus avant.
    update_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// Compte en cours de renommage et son champ.
    editing: Option<(String, Entity<InputState>)>,
    /// Compte dont le retrait attend confirmation.
    removing: Option<String>,
    /// Champ « Nom du compte » ouvert.
    adding: Option<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
    _inputs: Vec<Subscription>,
}

impl EngineSetupSections {
    pub fn new(engine: String, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        // Le compte par défaut (« Utiliser par défaut ») vit dans les réglages des sessions.
        let defaults = TaskDefaultsStore::global(cx);
        let subscriptions = vec![cx.observe(&defaults, |_, _, cx| cx.notify()), cx.observe(&store, |_, _, cx| cx.notify())];
        Self {
            engine,
            store,
            confirming: false,
            update_focus: cx.focus_handle().tab_stop(true),
            return_focus: None,
            editing: None,
            removing: None,
            adding: None,
            _subscriptions: subscriptions,
            _inputs: Vec::new(),
        }
    }

    fn setup<'a>(&self, cx: &'a App) -> Option<&'a EngineSetup> {
        self.store.read(cx).setup.get(&self.engine)
    }

    #[allow(clippy::too_many_arguments)]
    fn input(
        &mut self,
        placeholder: &str,
        value: &str,
        max: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
        submit: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Entity<InputState> {
        let placeholder = placeholder.to_string();
        let value = value.to_string();
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(placeholder);
            // `maxLength` de l'original.
            if let Some(max) = max {
                s = s.validate(move |text, _| text.chars().count() <= max);
            }
            s.set_value(value, window, cx);
            s
        });
        self._inputs.push(cx.subscribe_in(&input, window, move |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                submit(this, window, cx);
            }
        }));
        input
    }

    // ----- actions -----

    fn start_rename(&mut self, account: String, label: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input("", &label, Some(ACCOUNT_NAME_MAX), window, cx, Self::submit_rename);
        window.focus(&input.focus_handle(cx), cx);
        self.editing = Some((account, input));
        cx.notify();
    }

    /// Une opération du moteur en cours : les formulaires ne partent pas (bouton désactivé,
    /// Entrée sans effet, comme l'envoi d'un `<form>` au bouton désactivé).
    fn busy(&self, cx: &App) -> bool {
        self.setup(cx).is_some_and(|s| s.op.is_some())
    }

    fn submit_rename(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let Some((account, input)) = self.editing.clone() else { return };
        let name = input_value(&input, cx);
        let engine = self.engine.clone();
        let task = self.store.update(cx, |s, cx| s.rename_account(&engine, &account, &name, cx));
        cx.spawn(async move |this, cx| {
            if task.await {
                let _ = this.update(cx, |this, cx| {
                    this.editing = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input(tr("Account name, e.g. Nova client", "Nom du compte, ex. Client Nova"), "", Some(ACCOUNT_NAME_MAX), window, cx, Self::submit_add);
        window.focus(&input.focus_handle(cx), cx);
        self.adding = Some(input);
        cx.notify();
    }

    fn submit_add(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.adding.clone() else { return };
        let name = input_value(&input, cx);
        if name.trim().is_empty() || self.busy(cx) {
            return;
        }
        let engine = self.engine.clone();
        let task = self.store.update(cx, |s, cx| s.add_account(&engine, &name, cx));
        cx.spawn(async move |this, cx| {
            if task.await {
                let _ = this.update(cx, |this, cx| {
                    this.adding = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Ouvre la confirmation d'une mise à jour : le focus va à « Confirmer la mise à jour »
    /// (`autoFocus`), et revient d'où il venait si elle se ferme sans suite.
    fn open_update_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = true;
        self.return_focus = window.focused(cx);
        let focus = self.update_focus.clone();
        window.defer(cx, move |w, cx| focus.focus(w, cx));
        cx.notify();
    }

    fn close_update_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = false;
        if let Some(f) = self.return_focus.take() {
            f.focus(window, cx);
        }
        cx.notify();
    }

    fn remove(&mut self, account: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let task = self.store.update(cx, |s, cx| s.remove_account(&engine, &account, cx));
        cx.spawn(async move |this, cx| {
            if !task.await {
                let _ = this.update(cx, |this, cx| {
                    this.removing = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ----- programme -----

    fn compat_note(&self, id: &'static str, compat: &Compatibility, cx: &App) -> Option<AnyElement> {
        let status = compat.status;
        let original = compat.message.as_deref().filter(|m| !m.trim().is_empty());
        let translated = self.store.read(cx).rpc_protocol == Some(4);
        let message = match (translated, status, original) {
            (false, _, Some(text)) => text.to_string(),
            (true, CompatibilityStatus::Supported, _) => tr("Supported version", "Version prise en charge").into(),
            _ => compatibility_notice(compat)?,
        };
        let diagnostic = original.filter(|s| *s != message).map(SharedString::from);
        let t = cx.tokens();
        let (icon, color) = match status {
            CompatibilityStatus::Supported => (Lucide::Check, t.fg_muted),
            CompatibilityStatus::Graceful | CompatibilityStatus::Unknown => (Lucide::TriangleAlert, t.diag_warning),
            CompatibilityStatus::Unsupported | CompatibilityStatus::Broken => (Lucide::CircleAlert, t.diag_error),
        };
        Some(
            div()
                .id(id)
                .role(gpui_kit::Role::Label)
                .aria_label(message.clone())
                .when_some(diagnostic, |d, text| d.tooltip(move |w, cx| tooltip(text.clone(), w, cx)))
                .mt(px(4.0))
                .flex()
                .items_start()
                .gap(px(6.0))
                .text_role(typography::DESCRIPTION, cx)
                .text_color(color)
                .child(div().flex_none().mt(px(1.0)).child(Icon::new(icon).with_size(px(13.0))))
                .child(div().min_w_0().child(message))
                .test_support()
                .into_any_element(),
        )
    }

    fn program_section(&self, e: &EngineDescriptor, setup: Option<&EngineSetup>, cx: &mut Context<Self>) -> AnyElement {
        // En cas d'échec de relecture, le store garde le dernier programme connu.
        // Seule l'installation en cours garde ses commandes, dont l'annulation.
        let program = setup
            .filter(|s| s.program_error.is_none() || s.op == Some(EngineOp::Install))
            .and_then(|s| s.program.as_ref());
        let engine = e.id.clone();
        let body: Vec<AnyElement> = match (setup, program) {
            (Some(s), None) if s.program_error.is_some() => {
                let err = s.program_error.clone().unwrap_or_default();
                vec![failed("program-retry", tr("Could not read program details", "Programme illisible"), &err, move |_, _, cx| {
                    maintenance_action(cx, "harness_engine_maintenance", |s, cx| s.load_setup(&engine, true, cx).detach());
                }, cx)]
            }
            (Some(s), Some(p)) => self.program_rows(e, p, s, cx),
            _ => vec![pending(tr("Loading program details…", "Lecture du programme…"), cx)],
        };
        let aside = program.map(|p| {
            let busy = setup.is_some_and(|s| s.op.is_some());
            let refreshing = setup.is_some_and(|s| s.op == Some(EngineOp::Refresh));
            let engine = e.id.clone();
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(tr_format!("manifest v{} · {}", "manifeste v{} · {}", p.manifest.version, origin_label(p.manifest.origin)))
                .child(div().my(px(-4.0)).child(icon_button(
                    "program-refresh",
                    spin_icon("program-refresh-spin", Lucide::RefreshCw, 12.0, refreshing),
                    tr("Check again", "Relire la machine"),
                    22.0,
                    busy,
                    move |_, _, cx| {
                        maintenance_action(cx, "harness_engine_maintenance", |s, cx| s.refresh_program(&engine, cx).detach());
                    },
                    cx,
                )))
                .into_any_element()
        });
        section("agents-engine-program", tr("Program", "Programme"), aside, false, group(body, cx), cx).test_support().into_any_element()
    }

    fn program_rows(&self, e: &EngineDescriptor, p: &EngineMaintenance, setup: &EngineSetup, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let busy_elsewhere = store.setup.iter().any(|(id, x)| *id != e.id && x.op == Some(EngineOp::Install));
        let installing = setup.op == Some(EngineOp::Install);
        let missing = p.source == ProgramSource::Missing;
        // Claude Code absent : termorcharness ne l'installe pas, le compte donne la commande officielle.
        let install_command = setup.views.values().find_map(|v| v.runtime.install_command.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        let head = |id: &'static str, title: String, v: Option<&str>, extra: String| {
            let version = version_label(v);
            let label = match &version {
                Some(v) => format!("{title} · {v} · {extra}"),
                None => format!("{title} · {extra}"),
            };
            div()
                .id(id)
                .role(gpui_kit::Role::Label)
                .aria_label(label)
                .flex()
                .min_w_0()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(8.0))
                .child(div().text_color(t.fg).child(title))
                .when_some(version, |d, v| d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_soft).child(v)))
                .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(extra))
                .test_support()
        };

        if store.is_bash() {
            let scope = tr(
                "Bash runs your sessions. Kernel reports which CLI it can use and which versions it supports.",
                "Bash exécute tes sessions. Le Kernel indique ici quel CLI il peut utiliser et quelles versions il prend en charge.",
            );
            rows.push(
                row()
                    .id("program-scope")
                    .role(gpui_kit::Role::Label)
                    .aria_label(scope)
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_muted)
                    .child(scope)
                    .test_support()
                    .into_any_element(),
            );
        }

        // Si le moteur n'a retenu aucun programme, son avis est celui de la version locale.
        // La ligne machine ci-dessous en donne déjà la version, le chemin et le diagnostic.
        if !missing {
            let state = if program_ready(setup) { tr("CLI ready", "CLI prêt") } else { tr("CLI selected", "CLI retenu") };
            rows.push(
                row()
                    .items_start()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(head("program-status", e.name.clone(), p.version.as_deref(), format!("{} · {state}", source_label(p.source))))
                            .when_some(p.path.as_deref(), |d, path| d.child(path_line("program-path", path, cx)))
                            .children(self.compat_note("program-compatibility", &p.compatibility, cx)),
                    )
                    .into_any_element(),
            );
        }

        if let Some(machine) = p.machine.as_ref().filter(|m| Some(&m.path) != p.path.as_ref()) {
            rows.push(
                row()
                    .items_start()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(head("machine-status", tr("System installation", "Programme de la machine").into(), machine.version.as_deref(), tr("unused", "non utilisé").into()))
                            .child(path_line("machine-path", &machine.path, cx))
                            .children(self.compat_note("machine-compatibility", &machine.compatibility, cx)),
                    )
                    .into_any_element(),
            );
        }

        if let Some(err) = &p.machine_error {
            rows.push(
                row()
                    .id("machine-error")
                    .role(gpui_kit::Role::Label)
                    .aria_label(err.clone())
                    .text_color(t.diag_error)
                    .child(err.clone())
                    .into_any_element(),
            );
        }

        if p.managed.available {
            let can_install = store.harness_announces("harness_engine_install") && installable(Some(p));
            let engine = e.id.clone();
            let action: Option<AnyElement> = if installing {
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("Installing…", "Installation…")))
                        .child(progress("program-install-progress", cx))
                        .when(store.harness_announces("harness_install_cancel"), |d| d.child(Button::new("program-install-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(|_, _, cx| {
                            maintenance_action(cx, "harness_install_cancel", |s, cx| s.cancel_install(cx).detach());
                        })))
                        .into_any_element(),
                )
            } else {
                can_install.then(|| {
                    Button::new("program-install")
                        .tone(Tone::Raised)
                        .icon(Lucide::Download)
                        .label(tr("Install", "Installer"))
                        .disabled(busy_elsewhere || setup.op.is_some())
                        .when(busy_elsewhere, |b| b.title(tr("Another installation is in progress", "Une autre installation est en cours")))
                        .on_click(move |_, _, cx| {
                            maintenance_action(cx, "harness_engine_install", |s, cx| s.install_engine(&engine, cx).detach());
                        })
                        .into_any_element()
                })
            };
            let managed_state = if p.managed.installed {
                tr("installed", "installée")
            } else if missing {
                tr("not installed", "non installée")
            } else {
                tr("optional · not installed", "facultative · non installée")
            };
            rows.push(
                row()
                    .items_start()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(head(
                                "managed-status",
                                tr("Managed copy", "Copie gérée").into(),
                                p.managed.version.as_deref(),
                                managed_state.into(),
                            ))
                            .when_some(p.managed.path.as_deref(), |d, path| d.child(path_line("managed-path", path, cx)))
                            .when(can_install && !installing, |d| {
                                d.child(note(
                                    tr(
                                        "The approved version installs separately. The system installation stays intact.",
                                        "La version validée sera installée séparément. Le programme de la machine restera intact.",
                                    ),
                                    t.fg_muted,
                                    cx,
                                ))
                            }),
                    )
                    .when_some(action, |d, a| d.child(div().self_center().child(a)))
                    .into_any_element(),
            );
        }

        if missing && !p.managed.available {
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .px(px(14.0))
                    .py(px(12.0))
                    .child(
                        div()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_muted)
                            .child(tr_format!(
                                "Install a compatible version of {} on this machine, then click “Check again”.",
                                "Installe une version compatible de {} sur la machine, puis clique sur « Relire la machine ».", e.name)),
                    )
                    .when_some(install_command, |d, c| d.child(CopyLine::new("install-command", c, tr("Copy command", "Copier la commande")).prompt(true)))
                    .into_any_element(),
            );
        }

        if p.update.is_some() {
            rows.push(self.update_rows(e, p, setup, cx));
        }
        rows
    }

    fn update_rows(&self, e: &EngineDescriptor, p: &EngineMaintenance, setup: &EngineSetup, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(u) = p.update.as_ref() else { return div().into_any_element() };
        let offered = self.store.read(cx).harness_announces("harness_engine_update") && update_offered(Some(p));
        let confirm_needed = u.target.confirm;
        let engine = e.id.clone();
        let small = |s: String, c: Rgba| div().text_role(typography::DESCRIPTION, cx).text_color(c).child(s);

        let action: Option<AnyElement> = if u.updating {
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(small(tr("Updating…", "Mise à jour…").into(), t.fg_muted))
                    .child(progress("update-progress", cx))
                    .into_any_element(),
            )
        } else if offered && !self.confirming {
            let label = match version_label(u.target.version.as_deref()) {
                Some(v) => tr_format!("Update to {v}", "Mettre à jour vers {v}"),
                None => tr("Update", "Mettre à jour").into(),
            };
            let engine = engine.clone();
            Some(
                Button::new("program-update")
                    .tone(Tone::Raised)
                    .icon(Lucide::RefreshCw)
                    .label(label)
                    .disabled(setup.op.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if confirm_needed {
                            this.open_update_confirm(window, cx);
                        } else {
                            let engine = engine.clone();
                            maintenance_action(cx, "harness_engine_update", |s, cx| s.update_engine(&engine, false, cx).detach());
                        }
                    }))
                    .into_any_element(),
            )
        } else {
            None
        };

        // La mise à jour vise toujours l'installation de la machine, même si
        // le programme retenu plus haut est une copie gérée.
        let title = if p.source == ProgramSource::Machine {
            tr("Update", "Mise à jour")
        } else {
            tr("System program update", "Mise à jour du programme de la machine")
        };
        let advisory = advisory_text(u.status, u.latest_version.as_deref());
        let mut col = div().flex().flex_col().gap(px(8.0)).px(px(14.0)).py(px(10.0)).child(
            div()
                .flex()
                .min_h(px(28.0))
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div().flex().flex_wrap().items_baseline().gap_x(px(8.0))
                                .child(div().text_color(t.fg).child(title))
                                .when(u.owner != Owner::Missing, |d| {
                                    d.child(small(tr_format!("Installed by {}", "Installé par {}", owner_label(&u.owner)), t.fg_muted))
                                }),
                        )
                        .child(
                            small(advisory.clone(), t.fg_muted)
                                .id("program-update-status")
                                .role(gpui_kit::Role::Label)
                                .aria_label(advisory)
                                .test_support(),
                        ),
                )
                .children(action),
        );

        if let Some(blocked) = &u.blocked {
            col = col.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(selectable("update-blocked", blocked, cx)));
        }

        let consequence = if self.store.read(cx).rpc_protocol == Some(4) { update_notice(p) } else { u.target.note.clone() };
        let diagnostic = u.target.note.as_ref().filter(|text| Some(*text) != consequence.as_ref()).cloned().map(SharedString::from);
        if self.confirming && offered {
            let note_text = consequence.unwrap_or_else(|| tr(
                "This update changes the program used here.",
                "Cette mise à jour change le programme utilisé ici.",
            ).into());
            let engine = engine.clone();
            let esc = cx.entity().downgrade();
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .rounded(px(8.0))
                    .bg(t.panel)
                    .px(px(12.0))
                    .py(px(10.0))
                    .on_key_down(on_escape(move |w, cx| {
                        let _ = esc.update(cx, |this, cx| this.close_update_confirm(w, cx));
                    }))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.0))
                            .text_role(typography::LABEL, cx)
                            .text_color(t.fg)
                            .child(div().mt(px(1.0)).text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(14.0))))
                            .child(div().id("update-note-detail").min_w_0()
                                .when_some(diagnostic, |d, text| d.tooltip(move |w, cx| tooltip(text.clone(), w, cx)))
                                .child(selectable("update-note", &note_text, cx))),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                Button::new("update-cancel")
                                    .tone(Tone::Ghost)
                                    .label(tr("Cancel", "Annuler"))
                                    .on_click(cx.listener(|this, _, w, cx| this.close_update_confirm(w, cx))),
                            )
                            .child(Button::new("update-confirm").tone(Tone::Raised).label(tr("Confirm update", "Confirmer la mise à jour")).track_focus(&self.update_focus).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.confirming = false;
                                    let engine = engine.clone();
                                    maintenance_action(cx, "harness_engine_update", |s, cx| s.update_engine(&engine, true, cx).detach());
                                },
                            ))),
                    ),
            );
        } else if offered && let Some(n) = consequence {
            col = col.child(small(n, t.fg_muted).id("update-consequence")
                .when_some(diagnostic, |d, text| d.tooltip(move |w, cx| tooltip(text.clone(), w, cx))));
        }

        if offered && let Some(cmd) = &u.update_command {
            let tip: SharedString = cmd.clone().into();
            col = col.child(
                div()
                    .id("update-command")
                    .flex()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_faint)
                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                    .child(tr("Run\u{a0}", "Lance\u{a0}"))
                    .child(div().min_w_0().truncate().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_muted).child(cmd.clone())),
            );
        }
        if !u.can_update && !u.updating && u.status != UpdateAdvisory::Current && let Some(cmd) = &u.manual_command {
            let hint = tr("Run this update in a terminal.", "Cette mise à jour se fait dans un terminal.");
            col = col
                .child(small(hint.into(), t.fg_muted).id("manual-update").role(gpui_kit::Role::Label).aria_label(hint).test_support())
                .child(CopyLine::new("manual-command", cmd.clone(), tr("Copy command", "Copier la commande")).prompt(true));
        }
        if let Some(last) = &u.last {
            if last.ok {
                col = col.child(small(
                    tr_format!(
                        "Last update: {} → {}",
                        "Dernière mise à jour : {} → {}",
                        version_label(last.before.as_deref()).unwrap_or_else(|| "?".into()),
                        version_label(last.after.as_deref()).unwrap_or_else(|| "?".into())
                    ),
                    t.fg_muted,
                ));
            } else {
                let err = last.error.as_ref().map(|e| tr_format!(": {e}", " : {e}")).unwrap_or_default();
                col = col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(small(tr_format!("Last update failed{err}", "Dernière mise à jour en échec{err}"), t.diag_error))
                        .when(!last.output.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("update-output")
                                    .max_h(px(160.0))
                                    .overflow_y_scroll()
                                    .rounded(px(8.0))
                                    .bg(t.panel)
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .text_role(roles::MONO_CAPTION, cx)
                                    .text_color(t.fg_muted)
                                    .child(last.output.clone()),
                            )
                        }),
                );
            }
        }
        col.into_any_element()
    }

    // ----- comptes -----

    fn accounts_section(&mut self, e: &EngineDescriptor, setup: Option<&EngineSetup>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let engine = e.id.clone();
        let mut body: Vec<AnyElement> = match setup {
            Some(s) if s.accounts_error.is_some() => {
                let err = s.accounts_error.clone().unwrap_or_default();
                vec![failed("accounts-retry", tr("Could not load accounts", "Comptes illisibles"), &err, move |_, _, cx| {
                    maintenance_action(cx, "harness_engine_maintenance", |s, cx| s.load_setup(&engine, true, cx).detach());
                }, cx)]
            }
            Some(s) => match &s.accounts {
                None => vec![pending(tr("Loading accounts…", "Lecture des comptes…"), cx)],
                Some(list) if list.is_empty() => vec![pending(tr("No accounts on this machine.", "Aucun compte sur cette machine."), cx)],
                Some(_) => shown_accounts(s).into_iter().map(|a| self.account_row(e, a, s, window, cx)).collect(),
            },
            None => vec![pending(tr("Loading accounts…", "Lecture des comptes…"), cx)],
        };
        if let Some(s) = setup.filter(|s| s.accounts.is_some() && !installable(s.program.as_ref())) {
            body.push(self.add_account(s.op.is_some(), window, cx));
        }
        let several = setup.is_some_and(|s| shown_accounts(s).len() > 1);
        let aside = several.then(|| div().child(tr("one subscription per account, selected per session", "un abonnement par compte, choisi par session")).into_any_element());
        section("agents-engine-accounts", tr("Accounts", "Comptes"), aside, false, group(body, cx), cx)
            .test_support()
            .into_any_element()
    }

    fn account_row(&mut self, e: &EngineDescriptor, listed: &ListedAccount, setup: &EngineSetup, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let a = &listed.account;
        let view = setup.views.get(&a.id);
        let view_error = setup.view_errors.get(&a.id);
        let busy = setup.op.is_some();
        let (logging_in, url, device_code) = match &setup.op {
            Some(EngineOp::Login { account, url, code }) if *account == a.id => (true, url.clone(), code.clone()),
            _ => (false, None, None),
        };
        let own = !a.borrowed;
        // Le programme fait la connexion : sans lui (Codex, OpenCode), l'installer d'abord.
        let uninstalled = installable(setup.program.as_ref());
        let name = account_name(a);
        // Le compte des nouvelles sessions : montré et choisi ici dès qu'il y en a plusieurs.
        let kept = TaskDefaultsStore::global(cx).read(cx).defaults.accounts.get(&e.id).cloned();
        let store = AgentsStore::global(cx).read(cx);
        let several = listed.duplicate_of.is_none() && store.accounts_of(&e.id).len() > 1;
        let by_default = several && inser_agents::usage::effective_account(&store.accounts_of(&e.id), kept.as_deref()).is_some_and(|d| d.account.id == a.id);
        let editing = self.editing.as_ref().filter(|(id, _)| *id == a.id).map(|(_, i)| i.clone());
        let group_name: SharedString = format!("acct-{}", a.id).into();
        let id = |s: &str| SharedString::from(format!("acct-{}-{s}", a.id));

        let title: AnyElement = if let Some(input) = &editing {
            let cancel = cx.entity().downgrade();
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .on_key_down(on_escape(move |_, cx| {
                    let _ = cancel.update(cx, |this, cx| {
                        this.editing = None;
                        cx.notify();
                    });
                }))
                .child(field(input, window, cx).w(px(224.0)))
                .child(Button::new(id("rename-do")).tone(Tone::Raised).label(tr("Rename", "Renommer")).disabled(busy).on_click(cx.listener(|this, _, w, cx| this.submit_rename(w, cx))))
                .child(Button::new(id("rename-cancel")).tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| {
                    this.editing = None;
                    cx.notify();
                })))
                .into_any_element()
        } else {
            let renamed = account_renamed(a);
            let main_tip = tr(
                "This is the harness account. You can sign out of it but can’t remove it.",
                "Le compte du harness : il ne se retire pas, il peut seulement se déconnecter.",
            );
            let cli_tip = tr(
                "The harness uses the system CLI account without signing in, signing out or removing it.",
                "Le login du programme de la machine : le harness s'en sert sans le connecter, le déconnecter ni le retirer.",
            );
            let tagged = |tid: SharedString, label: String, tip: String| {
                let tip: SharedString = tip.into();
                div().id(tid).child(tag(label, cx)).tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
            };
            div()
                .flex()
                .min_w_0()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(8.0))
                .gap_y(px(4.0))
                .child({
                    // Sans nom à lui, le nom du compte dit déjà l'étiquette : il en porte l'explication.
                    let tip = (!renamed).then(|| if a.borrowed { Some(cli_tip) } else { (a.id == "default").then_some(main_tip) }).flatten();
                    div().id(id("name")).truncate().text_color(t.fg).when_some(tip, |d, tip| d.tooltip(move |w, cx| tooltip(tip, w, cx))).child(name.clone())
                })
                .when_some(view.and_then(|v| v.plan.as_deref()), |d, plan| {
                    d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(inser_agents::usage::plan_label(plan).to_owned()))
                })
                .when(a.id == "default" && renamed, |d| d.child(tagged(id("tag-main"), tr("Main account", "principal").into(), main_tip.into())))
                .when(by_default, |d| {
                    d.child(tagged(id("tag-default"), tr("Default", "par défaut").into(), tr(
                        "New sessions use this account unless you choose another one.",
                        "Les nouvelles sessions partent sur ce compte, sauf si tu en choisis un autre.",
                    ).into()))
                })
                .when(a.borrowed && (renamed || a.id != "cli"), |d| d.child(tagged(id("tag-cli"), tr("CLI sign-in", "login du CLI").into(), cli_tip.into())))
                .when_some(listed.duplicate_of.clone(), |d, of| {
                    let of = duplicate_name(&e.id, &of, setup);
                    d.child(tagged(id("tag-dup"), tr_format!("same account as {of}", "même compte que {of}"), tr_format!(
                        "Both are signed in to the same subscription, so sessions offer only {of}.",
                        "Les deux sont connectés au même abonnement : les sessions ne proposent que {of}.")))
                })
                .into_any_element()
        };

        let (state, state_ink) = if own && uninstalled && needs_sign_in(view) {
            (tr_format!("Install {} to sign in.", "Installe {} pour te connecter.", e.name), Ink::Muted)
        } else {
            account_state(view, view_error.map(String::as_str), logging_in)
        };
        let actions: Option<AnyElement> = (!logging_in && editing.is_none()).then(|| {
            let engine = e.id.clone();
            let account = a.id.clone();
            let mut d = div().flex_none().flex().items_center().gap(px(4.0));
            if own && needs_sign_in(view) && !uninstalled {
                let (engine, account) = (engine.clone(), account.clone());
                d = d.child(Button::new(id("sign-in")).tone(Tone::Warn).icon(Lucide::LogIn).label(tr("Sign in", "Se connecter")).disabled(busy).on_click(
                    move |_, _, cx| {
                        AgentsStore::global(cx).update(cx, |s, cx| s.sign_in(&engine, &account, cx)).detach();
                    },
                ));
            }
            if several && !by_default && view.is_some_and(|v| v.connected) {
                let (engine, account) = (engine.clone(), account.clone());
                d = d.child(Button::new(id("use-default")).tone(Tone::Ghost).label(tr("Use by default", "Utiliser par défaut")).on_click(move |_, _, cx| {
                    TaskDefaultsStore::global(cx).update(cx, |s, cx| s.set_account(&engine, Some(&account), cx));
                }));
            }
            // Le compte principal, masqué parce qu'il double ce login, garde sa connexion : elle se
            // retire d'ici, sans toucher au CLI.
            if a.id == "cli" && merged_with_cli(setup) {
                let engine = engine.clone();
                d = d.child(RowActions::new(id("actions"), group_name.clone()).child(icon_button(
                    id("sign-out-copy"),
                    Icon::new(Lucide::LogOut).with_size(px(13.0)).into_any_element(),
                    tr("Remove the app’s own sign-in to this account. The CLI stays signed in.", "Retirer la connexion propre à l'app à ce compte. Le CLI reste connecté.").to_string(),
                    24.0,
                    busy,
                    move |_, _, cx| {
                        AgentsStore::global(cx).update(cx, |s, cx| s.sign_out(&engine, "default", cx)).detach();
                    },
                    cx,
                )));
            }
            if own {
                let label = a.label.clone().unwrap_or_default();
                let acc = account.clone();
                let rename = icon_button(
                    id("rename"),
                    Icon::new(Lucide::Pencil).with_size(px(13.0)).into_any_element(),
                    tr_format!("Rename {name}", "Renommer {name}"),
                    24.0,
                    busy,
                    cx.listener(move |this, _, w, cx| this.start_rename(acc.clone(), label.clone(), w, cx)),
                    cx,
                );
                let sign_out = view.is_some_and(|v| v.connected).then(|| {
                    let (engine, account) = (engine.clone(), account.clone());
                    icon_button(
                        id("sign-out"),
                        Icon::new(Lucide::LogOut).with_size(px(13.0)).into_any_element(),
                        tr_format!("Sign out of {name}", "Déconnecter {name}"),
                        24.0,
                        busy,
                        move |_, _, cx| {
                            AgentsStore::global(cx).update(cx, |s, cx| s.sign_out(&engine, &account, cx)).detach();
                        },
                        cx,
                    )
                });
                let remove = (a.id != "default").then(|| {
                    let acc = account.clone();
                    icon_button(
                        id("remove"),
                        Icon::new(Lucide::Trash).with_size(px(13.0)).into_any_element(),
                        tr_format!("Remove {name}", "Retirer {name}"),
                        24.0,
                        busy,
                        cx.listener(move |this, _, _, cx| {
                            this.removing = Some(acc.clone());
                            cx.notify();
                        }),
                        cx,
                    )
                });
                // Actions au survol de la ligne.
                // Visibles aussi quand le focus est dedans (`focus-within`).
                d = d.child(RowActions::new(id("actions"), group_name.clone()).child(rename).children(sign_out).children(remove));
            }
            d.into_any_element()
        });

        let removing = self.removing.as_deref() == Some(a.id.as_str());
        let account = a.id.clone();
        div()
            .group(group_name.clone())
            .child(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(title)
                            .child(if state_ink == Ink::Error {
                                // Le refus du harness, sélectionnable.
                                note(selectable(id("state-error"), &state, cx), ink(state_ink, cx), cx)
                            } else {
                                note(state, ink(state_ink, cx), cx).truncate()
                            })
                            .when_some(a.error.as_deref().map(inser_agents::usage::account_reason), |d, err| d.child(note(selectable(id("error"), &err, cx), t.fg_faint, cx))),
                    )
                    .children(actions),
            )
            .when(removing, |d| {
                let account = account.clone();
                let cancel = cx.entity().downgrade();
                // Le focus va à « Retirer » (`autoFocus`) ; Échap annule sans quitter la page.
                d.child(
                    Confirm::new(&format!("acct-{}-remove", a.id), tr_format!(
                        "Remove “{name}”? The harness will sign out of the account and delete its folder.",
                        "Retirer « {name} » ? Le harness le déconnecte puis supprime son dossier."), tr("Remove", "Retirer"))
                        .icon(Lucide::Trash)
                        .busy(busy)
                        .focus_action(true)
                        .on_cancel(move |_, cx| {
                            let _ = cancel.update(cx, |this, cx| {
                                this.removing = None;
                                cx.notify();
                            });
                        })
                        .on_confirm(cx.listener(move |this, _, _, cx| this.remove(account.clone(), cx))),
                )
            })
            .when(logging_in, |d| d.child(self.login_panel(e, &a.id, url, device_code, cx)))
            .into_any_element()
    }

    /// Connexion en cours : le navigateur répond seul au programme du moteur, sur le localhost.
    /// S'il ne s'est pas ouvert : le lien affiché, ou pour Claude, dont ce lien donne un code, la
    /// commande officielle à lancer dans un terminal.
    /// `device_code` : le code à saisir sur cette page, que le harness n'ouvre pas lui-même.
    fn login_panel(&self, e: &EngineDescriptor, account: &str, url: Option<String>, device_code: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let claude = e.provider == "claude";
        let store = AgentsStore::global(cx).read(cx);
        let own = store.setup.get(&e.id).and_then(|s| s.views.get(account)).and_then(|v| v.sign_in_command.clone());
        let (engine, acc) = (e.id.clone(), account.to_string());
        let cancel = move |cx: &mut App| {
            let (engine, acc) = (engine.clone(), acc.clone());
            AgentsStore::global(cx).update(cx, |s, cx| s.cancel_sign_in(&engine, &acc, cx)).detach();
        };
        div()
            .mx(px(14.0))
            .mb(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .rounded(px(8.0))
            .bg(t.panel)
            .px(px(12.0))
            .py(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().flex_none().size(px(6.0)).rounded_full().bg(t.diag_info).with_animation(
                        "login-pulse",
                        Animation::new(Duration::from_millis(2000)).repeat(),
                        |d, delta| d.opacity(0.5 + 0.5 * (delta * std::f32::consts::TAU).cos().abs()),
                    ))
                    .child(div().min_w_0().flex_1().text_role(typography::LABEL, cx).text_color(t.fg).child(if device_code.is_some() {
                        tr("Open this page and enter the code.", "Ouvre cette page et saisis le code.")
                    } else {
                        tr("Signing in with your browser…", "Connexion dans le navigateur…")
                    }))
                    .child(Button::new("login-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(move |_, _, cx| cancel(cx))),
            )
            .child(match url {
                _ if claude => div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(match &own {
                        Some(_) => tr(
                            "Browser didn’t open, or shows a code? Run this command in a terminal of the harness’s computer, then click Cancel: the account is read again.",
                            "Le navigateur ne s’ouvre pas, ou affiche un code ? Lance cette commande dans un terminal de la machine du harness, puis clique sur Annuler : le compte est relu.",
                        ),
                        None => tr(
                            "Browser didn’t open, or shows a code? Cancel, run this command in your terminal, then choose the “CLI sign-in” account here.",
                            "Le navigateur ne s’ouvre pas, ou affiche un code ? Annule, lance cette commande dans ton terminal, puis choisis ici le compte « Login du CLI ».",
                        ),
                    }))
                    .child({
                        let command = own.unwrap_or_else(|| CLAUDE_TERMINAL_LOGIN.to_owned());
                        div()
                            .id("login-terminal")
                            .role(gpui_kit::Role::Group)
                            .aria_label(command.clone())
                            .test_support()
                            .child(CopyLine::new("login-terminal-copy", command, tr("Copy command", "Copier la commande")))
                    })
                    .into_any_element(),
                Some(url) if device_code.is_some() => {
                    let page = url.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(CopyLine::new("login-device-code", device_code.unwrap_or_default(), tr("Copy code", "Copier le code")))
                        .child(CopyLine::new("login-url", url, tr("Copy link", "Copier le lien")))
                        // Le lien vient du harness : seule une page web s'ouvre.
                        .when(page.starts_with("https://"), |d| {
                            d.child(div().flex().child(
                                Button::new("login-open").tone(Tone::Raised).icon(Lucide::ExternalLink).label(tr("Open page", "Ouvrir la page")).on_click(
                                    move |_, _, cx| cx.open_url(&page),
                                ),
                            ))
                        })
                        .into_any_element()
                }
                Some(url) => div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr(
                        "If your browser didn’t open, follow this link.",
                        "Si le navigateur ne s'est pas ouvert, ouvre ce lien :",
                    )))
                    .child(CopyLine::new("login-url", url, tr("Copy link", "Copier le lien")))
                    .into_any_element(),
                None => div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(tr("Waiting for sign-in link…", "En attente du lien de connexion…")).into_any_element(),
            })
            .into_any_element()
    }

    fn add_account(&self, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(input) = self.adding.clone() else {
            return add_row("account-add", tr("Add account", "Ajouter un compte"), busy, cx.listener(|this, _, w, cx| this.start_add(w, cx)), cx);
        };
        let empty = input_value(&input, cx).trim().is_empty();
        let cancel = cx.entity().downgrade();
        row()
            .gap(px(6.0))
            .on_key_down(on_escape(move |_, cx| {
                let _ = cancel.update(cx, |this, cx| {
                    this.adding = None;
                    cx.notify();
                });
            }))
            .child(field(&input, window, cx).flex_1())
            .child(Button::new("account-add-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| {
                this.adding = None;
                cx.notify();
            })))
            .child(
                Button::new("account-add-do")
                    .tone(Tone::Raised)
                    .icon(Lucide::LogIn)
                    .label(tr("Add and sign in", "Ajouter et se connecter"))
                    .disabled(busy || empty)
                    .on_click(cx.listener(|this, _, w, cx| this.submit_add(w, cx))),
            )
            .into_any_element()
    }

    /// Moteur à un seul compte (OpenCode) : ce que `harness_account` en dit. Pas de connexion depuis inser.
    fn single_account_section(&self, e: &EngineDescriptor, setup: Option<&EngineSetup>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let program = setup.and_then(|s| s.program.as_ref());
        let view = setup.and_then(|s| s.views.get(ONLY_ACCOUNT));
        let error = setup.and_then(|s| s.view_errors.get(ONLY_ACCOUNT));
        let engine = e.id.clone();
        let body: Vec<AnyElement> = if program.is_none() {
            let illisible = setup.is_some_and(|s| s.program_error.is_some());
            vec![pending(if illisible { tr("Could not read program details. Account unknown.", "Programme illisible : compte inconnu.") } else { tr("Loading account…", "Lecture du compte…") }, cx)]
        } else if program.is_some_and(|p| p.source == ProgramSource::Missing) {
            vec![pending(tr_format!("Account details will load once {} is installed.", "Le compte se lit une fois {} installé.", e.name), cx)]
        } else if let Some(err) = error {
            vec![failed("account-retry", tr("Could not load account", "Compte illisible"), err, move |_, _, cx| {
                maintenance_action(cx, "harness_engine_maintenance", |s, cx| s.load_setup(&engine, true, cx).detach());
            }, cx)]
        } else if let Some(view) = view {
            let (state, state_ink) = account_state(Some(view), None, false);
            let mut rows = vec![
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(t.fg).child(e.provider_name.clone()))
                            .child(note(state, ink(state_ink, cx), cx).truncate())
                            .when_some(view.note.clone(), |d, n| d.child(note(n, t.fg_faint, cx))),
                    )
                    .into_any_element(),
            ];
            if let Some(conf) = &view.configured {
                rows.push(
                    row()
                        .items_start()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(div().text_color(t.fg).child(tr("Configured providers", "Fournisseurs configurés")))
                                .child(note(if conf.providers.is_empty() { tr("none", "aucun").to_string() } else { conf.providers.join(", ") }, t.fg_muted, cx))
                                .child(note(conf.file.clone(), t.fg_faint, cx)),
                        )
                        .into_any_element(),
                );
            }
            for p in view.connections.iter().flatten() {
                let conns = if p.connections.is_empty() {
                    tr("no connection", "aucune connexion").to_string()
                } else {
                    p.connections.iter().map(|c| c.label.clone().unwrap_or_else(|| c.id.clone())).collect::<Vec<_>>().join(", ")
                };
                rows.push(
                    row()
                        .child(div().min_w_0().flex_1().text_color(t.fg).child(if p.name.is_empty() { p.id.clone() } else { p.name.clone() }))
                        .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(conns))
                        .into_any_element(),
                );
            }
            rows
        } else {
            vec![pending(tr("Loading account…", "Lecture du compte…"), cx)]
        };
        section("agents-engine-account", tr("Account", "Compte"), Some(div().child(tr("a single account configured in the engine", "un seul compte, réglé dans le moteur")).into_any_element()), false, group(body, cx), cx)
            .into_any_element()
    }
}

impl Render for EngineSetupSections {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let Some(e) = store.settings_engines().iter().find(|e| e.id == self.engine).cloned() else { return div() };
        if e.is_api() {
            return div();
        }
        let setup = store.setup.get(&self.engine).cloned();
        let account_waits = matches!(catalog_source(store, &e), Err(ModelsBody::NoProgram));
        let engine = self.engine.clone();
        let refused = setup.as_ref().and_then(|s| s.error.as_deref()).map(inser_agents::usage::account_reason);
        let banner = action_error("setup-error", refused.as_deref(), move |_, _, cx| {
            AgentsStore::global(cx).update(cx, |s, cx| s.dismiss_setup_error(&engine, cx));
        }, cx);
        // Un moteur sans programme (Grok) n'a que ses comptes.
        let no_program = setup.as_ref().is_some_and(|s| s.no_program);
        let program = (!no_program && store.harness_announces("harness_engine_maintenance")).then(|| self.program_section(&e, setup.as_ref(), cx));
        let accounts = if e.accounts {
            Some(self.accounts_section(&e, setup.as_ref(), window, cx))
        } else if account_waits {
            None
        } else {
            Some(self.single_account_section(&e, setup.as_ref(), cx))
        };
        div().children(banner).children(program).children(accounts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(connected: bool) -> AccountView {
        serde_json::from_value(serde_json::json!({
            "provider": "claude", "connected": connected, "live": true,
            "runtime": { "state": "ready", "expected": "" }
        }))
        .expect("vue de compte")
    }

    #[test]
    fn etat_d_un_compte() {
        assert_eq!(account_state(None, None, true), ("Signing in…".into(), Ink::Muted));
        assert_eq!(account_state(None, Some("refus"), false), ("refus".into(), Ink::Error));
        assert_eq!(account_state(None, None, false), ("Loading…".into(), Ink::Faint));
        assert_eq!(account_state(Some(&view(false)), None, false), ("Signed out".into(), Ink::Warn));
        assert_eq!(account_state(Some(&view(true)), None, false), ("Signed in".into(), Ink::Muted));
        let mut v = view(true);
        v.email = Some("a@b.c".into());
        v.organization = Some("a@b.c".into());
        assert_eq!(account_state(Some(&v), None, false).0, "a@b.c");
        v.organization = Some("Nova".into());
        assert_eq!(account_state(Some(&v), None, false).0, "a@b.c · Nova");
        v.error = Some("jeton expiré".into());
        assert_eq!(account_state(Some(&v), None, false), ("jeton expiré".into(), Ink::Warn));
    }

    #[test]
    fn textes_de_mise_a_jour() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(advisory_text(UpdateAdvisory::BehindLatest, Some("1.2.0")), "Update available · Latest version reported by the installer v1.2.0");
        assert_eq!(advisory_text(UpdateAdvisory::BehindLatest, None), "Update available according to the installer");
        assert_eq!(advisory_text(UpdateAdvisory::Current, None), "Up to date according to the installer");
        assert_eq!(advisory_text(UpdateAdvisory::Unknown, Some("  ")), "Update status unknown");
        assert_eq!(advisory_text(UpdateAdvisory::Unknown, Some("v1.2.0")), "Update status unknown · Latest version reported by the installer v1.2.0");
        with_language(Language::French, || {
            assert_eq!(advisory_text(UpdateAdvisory::Current, Some("1.2.0")), "À jour · Dernière version signalée par l’installeur v1.2.0");
            assert_eq!(advisory_text(UpdateAdvisory::Unknown, None), "État de la mise à jour inconnu");
        });
        assert_eq!(origin_label(ManifestOrigin::Cache), "cached");
    }

    #[gpui_kit::test]
    fn cli_a_jour_pret_mais_non_verifie_sous_bash(cx: &mut gpui_kit::TestAppContext) {
        use crate::test_support::{engine, fresh};
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::mock::fixtures::program_fixtures;
        use inser_agents::store::HarnessLink;
        use inser_core::i18n::{Language, with_language};

        let store = fresh(cx);
        let mut program = program_fixtures()["claude"].clone();
        let tested = version_label(program.compatibility.recommended_version.as_deref()).unwrap();
        let update = program.update.as_mut().unwrap();
        let latest = version_label(update.latest_version.as_deref()).unwrap();
        assert_ne!(tested, latest);
        update.can_update = false;
        assert!(update.manual_command.is_some());
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.bash = true;
            s.harness_methods = Some(["harness_engine_maintenance".into(), "harness_engine_update".into()].into());
            s.engines = vec![engine("claude", "Claude Code", "Claude")];
            let setup = s.setup.entry("claude".into()).or_default();
            setup.program = Some(program);
            setup.views.insert(ONLY_ACCOUNT.into(), view(true));
        });
        let (_, cx) = cx.add_window_view(|w, cx| EngineSetupSections::new("claude".into(), w, cx));
        with_language(Language::French, || {
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.render_frame(cx);
                let scope = w.find("program-scope");
                let scope = scope.label().unwrap();
                assert!(scope.contains("Bash") && scope.contains("Kernel"));
                assert!(w.find("program-status").label().unwrap().ends_with("CLI prêt"));
                assert_eq!(w.find("program-compatibility").label().unwrap(), format!("Compatibilité non vérifiée pour cette version · Version testée {tested}"));
                assert_eq!(w.find("program-update-status").label().unwrap(), format!("À jour · Dernière version signalée par l’installeur {latest}"));
                assert!(w.try_find("program-update").is_none());
                assert!(w.try_find("manual-update").is_none());
            });
        });
        store.update(cx, |s, cx| {
            s.bash = false;
            let p = s.setup.get_mut("claude").unwrap().program.as_mut().unwrap();
            p.compatibility.status = CompatibilityStatus::Supported;
            p.compatibility.message = None;
            p.update.as_mut().unwrap().status = UpdateAdvisory::BehindLatest;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("program-scope").is_none());
            assert_eq!(w.find("program-compatibility").label(), Some("Supported version"));
            assert!(w.find("program-update-status").label().unwrap().starts_with("Update available"));
            assert!(w.try_find("manual-update").is_some());
        });
        store.update(cx, |s, cx| {
            s.setup.get_mut("claude").unwrap().program_error = Some("lecture impossible".into());
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("program-retry").is_some());
            assert!(w.try_find("program-status").is_none());
            assert!(w.try_find("program-update-status").is_none());
            assert!(w.try_find("manual-update").is_none());
        });
    }

    /// DEV-INS-325 : aucun champ ne prend le code de Claude ; la commande officielle le remplace,
    /// pour ce moteur seulement.
    #[gpui_kit::test]
    fn dev_ins_325_la_connexion_claude_ne_demande_aucun_code(cx: &mut gpui_kit::TestAppContext) {
        use crate::test_support::{engine, fresh};
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::store::HarnessLink;

        let store = fresh(cx);
        let signing = |provider: &str, name: &str, engine_id: &str, cx: &mut gpui_kit::TestAppContext| {
            store.update(cx, |s, cx| {
                s.link = HarnessLink::Ready;
                s.engines = vec![EngineDescriptor { accounts: true, ..engine(engine_id, name, provider) }];
                let setup = s.setup.entry(engine_id.into()).or_default();
                setup.no_program = true;
                setup.accounts = Some(vec![serde_json::from_value(serde_json::json!({
                    "id": "default", "label": null, "createdAtMs": null, "error": null, "borrowed": false
                })).unwrap()]);
                setup.op = Some(EngineOp::Login { account: "default".into(), url: Some("https://exemple.invalid/lien".into()), code: None });
                cx.notify();
            });
        };
        signing("claude", "Claude Code", "claude", cx);
        let (_, window) = cx.add_window_view(|w, cx| EngineSetupSections::new("claude".into(), w, cx));
        window.run_until_parked();
        window.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("login-terminal").label(), Some("claude auth login"));
            assert!(w.try_find("login-code").is_none());
        });
        // Le harness donne la commande de ce compte précis : c'est elle qui est montrée.
        let own = "CLAUDE_CONFIG_DIR='/donnees/claude-home' claude auth login";
        window.update(|_, cx| store.update(cx, |s, cx| {
            let view = AccountView { sign_in_command: Some(own.into()), ..view(false) };
            s.setup.get_mut("claude").unwrap().views.insert("default".into(), view);
            cx.notify();
        }));
        window.run_until_parked();
        window.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("login-terminal").label(), Some(own));
        });
        signing("chatgpt", "Codex", "codex", cx);
        let (_, window) = cx.add_window_view(|w, cx| EngineSetupSections::new("codex".into(), w, cx));
        window.run_until_parked();
        window.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("login-terminal").is_none());
        });
    }
}
