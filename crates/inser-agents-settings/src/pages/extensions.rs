//! Page « Extensions » (DEV-INS-310) : des paquets écrits par d'autres, lus, montrés, puis chargés
//! depuis la copie acceptée. Lire une source ne lance rien d'elle ; l'accord porte sur l'empreinte
//! de la fiche affichée. La fiche a le clavier à l'ouverture : Échap la ferme, Entrée n'accorde rien.

use std::collections::HashSet;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::catalog::folder_key;
use inser_agents::harness::{
    EXTENSIONS_FLAG, ExtensionComponent, ExtensionContents, ExtensionEntry, ExtensionHook, ExtensionHookDecision, ExtensionHookState, ExtensionReview,
    ExtensionReviewCall, ExtensionScope, ExtensionState,
};
use inser_agents::settings::extensions::{
    HookPlace, change_lines, component_lines, format_label, hollow, hook_lines, hook_refusal, hook_state, hook_takes, hook_waits, hook_when, identity_line, ignored_line,
    installable, kind_label, left_out, refusal, remarks, risk_line, scope_line, server_lines, sheet_expired, source_line, source_of, state_line,
    summary, update_line, waiting_line, warning_line, weight,
};
use inser_agents::settings::trust::middle_ellipsis;
use inser_agents::settings::mcp::auth::AttemptEnd;
use inser_agents::store::{AgentsStore, ExtensionOp, RemoteServer, SignIn, SignPhase, remote_servers};
use inser_agents_ui::widgets::settings_ui::{
    Button, Confirm, Tone, action_error, failed, field, form_field, group, on_escape, page_head, pending, row, section, selectable, toggle_named,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use super::flag_switch::{Feature, FlagSwitch};
use super::mcp::authorize::{LinkOpener, system_opener};
use super::providers::{inline_panel, refresh_button, said};
use crate::roles;

const SWITCH: Feature = Feature {
    id: "extensions",
    flag: EXTENSIONS_FLAG,
    label: || tr("Load extensions", "Charger les extensions"),
    state: |on| {
        if on {
            tr("On. Each extension is loaded in the projects you choose.", "Allumé. Chaque extension est chargée dans les projets que tu choisis.")
        } else {
            tr("Off. Nothing written by others is loaded.", "Éteint. Rien d’écrit par d’autres n’est chargé.")
        }
    },
    enabled: |s| s.extensions_on() == Some(true),
    reload: |s, cx| s.load_extensions(true, cx).detach(),
};

/// Où charger une extension : rien n'est choisi d'avance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Scope {
    all: bool,
    projects: Vec<String>,
}

impl Scope {
    fn of(scope: &ExtensionScope) -> Self {
        match scope {
            ExtensionScope::All => Self { all: true, projects: vec![] },
            ExtensionScope::Projects { projects } => Self { all: false, projects: projects.clone() },
        }
    }

    fn chosen(&self) -> Option<ExtensionScope> {
        match (self.all, self.projects.is_empty()) {
            (true, _) => Some(ExtensionScope::All),
            (false, false) => Some(ExtensionScope::Projects { projects: self.projects.clone() }),
            (false, true) => None,
        }
    }

    fn has(&self, path: &str) -> bool {
        self.projects.iter().any(|p| folder_key(p) == folder_key(path))
    }

    fn toggle(&mut self, path: &str, on: bool) {
        self.projects.retain(|p| folder_key(p) != folder_key(path));
        if on {
            self.projects.push(path.to_string());
        }
    }
}

enum Shade {
    Good,
    Plain,
    Bad,
}

fn sign_text(phase: SignPhase) -> (SharedString, Shade) {
    match phase {
        SignPhase::Starting => (tr("Asking the service for its sign-in page…", "Demande de la page de connexion au service…").into(), Shade::Plain),
        SignPhase::Waiting => (tr("Finish in your browser. Inser waits for ten minutes.", "Termine dans ton navigateur. Inser attend dix minutes.").into(), Shade::Plain),
        SignPhase::SigningOut => (tr("Signing out…", "Déconnexion…").into(), Shade::Plain),
        SignPhase::SignedIn => (tr("Signed in. New sessions use it.", "Connecté. Les nouvelles sessions s’en servent.").into(), Shade::Good),
        SignPhase::SignedOut(true) => (tr("Signed out.", "Déconnecté.").into(), Shade::Plain),
        SignPhase::SignedOut(false) => (tr("There was no sign-in to remove.", "Il n’y avait aucune connexion à retirer.").into(), Shade::Plain),
        SignPhase::Ended(AttemptEnd::Cancelled) => (tr("Sign-in cancelled.", "Connexion annulée.").into(), Shade::Plain),
        SignPhase::Ended(AttemptEnd::Unsupported) => (tr("This Orcharness cannot sign in to a service.", "Cet Orcharness ne sait pas se connecter à un service.").into(), Shade::Bad),
        SignPhase::Ended(AttemptEnd::NotConfirmed) => (
            tr("The service did not give a sign-in page, or did not answer.", "Le service n’a pas donné de page de connexion, ou n’a pas répondu.").into(),
            Shade::Bad,
        ),
        SignPhase::Ended(end) => (end.text().into(), Shade::Bad),
    }
}

/// Une commande telle qu'elle est à l'écran : l'extension, sa révision, l'empreinte.
type Asked = (String, u64, String);

pub struct ExtensionsPage {
    store: Entity<AgentsStore>,
    switch: Entity<FlagSwitch>,
    address: Entity<InputState>,
    reference: Entity<InputState>,
    subdir: Entity<InputState>,
    /// L'extension dont la source est relue ; `None` : la fiche vient du formulaire.
    updating: Option<String>,
    /// La portée en cours de choix : celle de la fiche, ou de l'extension `scoping`.
    scope: Scope,
    scoping: Option<String>,
    removing: Option<String>,
    /// L'extension dont on règle la connexion à un service.
    signing: Option<String>,
    /// Le seul chemin qui ouvre un lien de connexion.
    opener: LinkOpener,
    /// Les extensions dont le contenu est déplié.
    open: HashSet<String>,
    /// La commande dont l'accord attend une confirmation : telle que montrée, sinon elle se ferme.
    allowing: Option<Asked>,
    /// Une confirmation vient de s'ouvrir : ce rendu l'amène en vue, elle peut être sous le bas de la fenêtre.
    reveal: bool,
    /// La dernière décidée : l'extension, puis l'empreinte.
    decided: Option<(String, String)>,
    /// Le bloc des hooks de cette extension : il reprend le clavier quand un bouton s'efface.
    hooks_focus: FocusHandle,
    /// La fiche entière, et non « Annuler » : sous le bas de la fenêtre, un bouton n'est pas dessiné et
    /// Échap quitterait les réglages.
    sheet: FocusHandle,
    /// Ce qui avait le clavier avant la fiche.
    from: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl ExtensionsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| {
            // Une fiche restée ouverte ailleurs ne vaut pas accord ici.
            s.close_extension_review(cx);
            s.load_extensions(true, cx).detach();
        });
        let switch = cx.new(|cx| FlagSwitch::new(SWITCH, cx));
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let address = input(tr("https://… or a folder", "https://… ou un dossier"), window, cx);
        let reference = input(tr("Default branch", "Branche par défaut"), window, cx);
        let subdir = input(tr("Repository root", "Racine du dépôt"), window, cx);
        let mut subscriptions = vec![cx.observe(&store, |this, _, cx| {
            if this.allowing.as_ref().is_some_and(|asked| !this.may(asked, ExtensionHookDecision::Allow, cx)) {
                this.allowing = None;
            }
            cx.notify();
        })];
        for one in [&address, &reference, &subdir] {
            subscriptions.push(cx.subscribe_in(one, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.read_source(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }));
        }
        Self {
            store, switch, address, reference, subdir, updating: None, scope: Scope::default(), scoping: None, removing: None, reveal: false, signing: None,
            opener: system_opener(), open: HashSet::new(), allowing: None, decided: None, hooks_focus: cx.focus_handle(),
            sheet: cx.focus_handle(), from: None, _subscriptions: subscriptions,
        }
    }

    fn reload(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.load_extensions(true, cx)).detach();
    }

    fn typed_source(&self, cx: &App) -> Option<inser_agents::harness::ExtensionSource> {
        let text = |field: &Entity<InputState>| field.read(cx).value().to_string();
        source_of(&text(&self.address), &text(&self.reference), &text(&self.subdir))
    }

    fn read_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.typed_source(cx) else { return };
        self.review(ExtensionReviewCall { source: Some(source), id: None }, window, cx);
    }

    fn review(&mut self, call: ExtensionReviewCall, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).extensions.op.is_some() {
            return;
        }
        self.updating = call.id.clone();
        self.scope = Scope::default();
        self.scoping = None;
        self.removing = None;
        (self.allowing, self.decided) = (None, None);
        self.from = window.focused(cx).filter(|focus| *focus != self.sheet).or(self.from.take());
        let task = self.store.update(cx, |s, cx| s.review_extension(call, cx));
        cx.spawn_in(window, async move |this, cx| {
            if task.await {
                let _ = this.update_in(cx, |this, window, cx| this.sheet.focus(window, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// Relit la même source : la fiche affichée ne vaut plus.
    fn review_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let call = match self.updating.clone() {
            Some(id) => ExtensionReviewCall { source: None, id: Some(id) },
            None => ExtensionReviewCall { source: self.store.read(cx).reviewed_source(), id: None },
        };
        self.review(call, window, cx);
    }

    fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.updating = None;
        if let Some(from) = self.from.take() {
            from.focus(window, cx);
        }
        self.store.update(cx, |s, cx| s.close_extension_review(cx));
        cx.notify();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let update = self.store.read(cx).extensions.review.as_ref().is_some_and(|r| r.installed.is_some());
        let scope = self.scope.chosen();
        if !update && scope.is_none() {
            return;
        }
        let id = self.store.read(cx).extensions.review.as_ref().map(|r| r.id.clone());
        // Une mise à jour garde ses projets.
        let task = self.store.update(cx, |s, cx| s.install_extension(if update { None } else { scope }, cx));
        cx.spawn_in(window, async move |this, cx| {
            if task.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.updating = None;
                    // Ses hooks attendent une décision : ils se montrent sans être cherchés.
                    let waits = |id: &String| this.store.read(cx).extensions.entry(id).and_then(|e| e.contents.as_ref()).is_some_and(|c| c.hooks.iter().any(hook_waits));
                    if let Some(id) = id.filter(waits) {
                        this.open.insert(id);
                    }
                    for one in [&this.address, &this.reference, &this.subdir] {
                        one.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set(&mut self, id: &str, enabled: Option<bool>, scope: Option<ExtensionScope>, cx: &mut Context<Self>) {
        self.decided = None;
        let scoped = scope.is_some();
        let task = self.store.update(cx, |s, cx| s.set_extension(id, enabled, scope, cx));
        cx.spawn(async move |this, cx| {
            if task.await && scoped {
                let _ = this.update(cx, |this, cx| {
                    this.scoping = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn remove(&mut self, id: String, cx: &mut Context<Self>) {
        self.decided = None;
        let task = self.store.update(cx, |s, cx| s.remove_extension(&id, cx));
        cx.spawn(async move |this, cx| {
            if task.await {
                let _ = this.update(cx, |this, cx| {
                    this.removing = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Le geste vaut encore : la même révision, la même commande, et un état qui l'admet.
    fn may(&self, (id, revision, digest): &Asked, decision: ExtensionHookDecision, cx: &App) -> bool {
        let slot = &self.store.read(cx).extensions;
        let entry = slot.entry(id).filter(|entry| entry.revision == *revision && !slot.unsure(id));
        let mut hooks = entry.into_iter().flat_map(|entry| &entry.contents).flat_map(|contents| &contents.hooks);
        hooks.any(|hook| hook.digest == *digest && hook_takes(hook, decision))
    }

    /// Une décision pour une seule commande. L'accord vient de sa confirmation, le refus de son bouton.
    fn decide(&mut self, asked: Asked, decision: ExtensionHookDecision, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may(&asked, decision, cx) {
            self.allowing = None;
            cx.notify();
            return;
        }
        let (id, revision, digest) = asked;
        self.decided = Some((id.clone(), digest.clone()));
        if decision == ExtensionHookDecision::Refuse {
            self.allowing = None;
        }
        let task = self.store.update(cx, |s, cx| s.decide_extension_hook(&id, revision, &digest, decision, cx));
        cx.spawn_in(window, async move |this, cx| {
            let done = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if done {
                    this.allowing = None;
                    this.hooks_focus.focus(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Choisit un dossier : la source à lire, ou un projet de plus.
    fn pick(&mut self, project: bool, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = if project { tr("Choose project folder", "Choisir le dossier du projet") } else { tr("Choose extension folder", "Choisir le dossier de l’extension") };
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(prompt.into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next().map(|p| p.to_string_lossy().to_string()) else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if project {
                    this.scope.toggle(&path, true);
                } else {
                    this.address.update(cx, |s, cx| s.set_value(path, window, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- rendu ----------

    fn form(&self, busy: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let source = self.typed_source(cx);
        let folder = matches!(source, Some(inser_agents::harness::ExtensionSource::Folder { .. }));
        let input = |id: &'static str, name: &'static str, state: &Entity<InputState>, cx: &App| {
            div().id(id).role(gpui_kit::Role::Group).aria_label(name).flex_1().min_w_0().child(field(state, window, cx)).test_support()
        };
        let (address, reference, subdir) = (tr("Address", "Adresse"), tr("Branch, tag, or commit", "Branche, tag ou commit"), tr("Folder inside", "Dossier interne"));
        let choose = Button::new("extensions-folder").tone(Tone::Ghost).icon(Lucide::FolderOpen).label(tr("Folder…", "Dossier…"))
            .disabled(busy).on_click(cx.listener(|this, _, w, cx| this.pick(false, w, cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .child(form_field(address, None, false, div().flex().items_center().gap(px(8.0)).child(input("extensions-address", address, &self.address, cx)).child(choose), cx))
            .when(!folder, |d| {
                d.child(form_field(reference, None, false, input("extensions-reference", reference, &self.reference, cx), cx))
                    .child(form_field(subdir, None, false, input("extensions-subdir", subdir, &self.subdir, cx), cx))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(div().min_w_0().flex_1().child(said("extensions-form-hint", tr("Reading a source starts nothing from it. You decide after.", "Lire une source ne lance rien d’elle. Tu décides ensuite."), cx.tokens().fg_faint, cx)))
                    .child(Button::new("extensions-read").tone(Tone::Raised).label(tr("Read the sheet", "Lire la fiche")).disabled(busy || source.is_none())
                        .on_click(cx.listener(|this, _, w, cx| this.read_source(w, cx)))),
            )
            .into_any_element()
    }

    fn reading(&self, cx: &mut Context<Self>) -> AnyElement {
        row()
            .child(div().min_w_0().flex_1().child(said("extensions-reading", tr("Reading the source. Nothing from it is started.", "Lecture de la source. Rien d’elle n’est lancé."), cx.tokens().fg_muted, cx)))
            .child(Button::new("extensions-reading-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, w, cx| this.close_review(w, cx))))
            .into_any_element()
    }

    fn block(&self, title: &'static str, lines: Vec<AnyElement>, cx: &App) -> Option<AnyElement> {
        (!lines.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(div().text_role(typography::ROW_TITLE, cx).text_color(cx.tokens().fg_soft).child(title))
                .children(lines)
                .into_any_element()
        })
    }

    /// Un élément chargé : ce qu'il exécute se lit en entier, sélectionnable.
    fn component(&self, key: &str, component: &ExtensionComponent, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let head = format!("{} · {}", kind_label(component.kind), component.name);
        let facts = component.server.iter().flat_map(server_lines).collect::<Vec<_>>();
        let id = format!("{key}-{}", component.name);
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .rounded(px(6.0))
            .bg(t.group)
            .px(px(10.0))
            .py(px(8.0))
            .child(said(id.clone(), head, t.fg, cx))
            .when(!component.description.is_empty(), |d| d.child(said(format!("{id}-about"), component.description.clone(), t.fg_muted, cx)))
            .children(facts.into_iter().enumerate().map(|(i, line)| {
                div()
                    .id(SharedString::from(format!("{id}-fact-{i}")))
                    .role(gpui_kit::Role::Label)
                    .aria_label(line.clone())
                    .text_role(roles::MONO_CAPTION, cx)
                    .text_color(t.fg_soft)
                    .child(selectable(SharedString::from(format!("{id}-text-{i}")), &line, cx))
                    .test_support()
            }))
            .children(component_lines(component).into_iter().enumerate().map(|(i, line)| said(format!("{id}-line-{i}"), line, t.fg_faint, cx)))
            .into_any_element()
    }

    /// Une commande que l'extension lancerait seule : entière, sélectionnable, avec son état. `entry` :
    /// l'extension installée, où l'on décide ; une fiche se lit seulement.
    fn hook(&self, key: &str, hook: &ExtensionHook, entry: Option<&ExtensionEntry>, place: HookPlace, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let id = format!("{key}-hook-{}", hook.digest);
        let color = match hook.state {
            _ if place == HookPlace::Unsure => t.fg_muted,
            // Le bleu de l'interface : l'accent du thème peut être orange.
            _ if hook_waits(hook) => t.diag_info,
            ExtensionHookState::Allowed if hook.blocked.is_none() && place == HookPlace::Kernel => t.git_added,
            _ => t.fg_muted,
        };
        let command = |id: String, cx: &App| {
            div()
                .id(SharedString::from(id.clone()))
                .role(gpui_kit::Role::Label)
                .aria_label(hook.command.clone())
                .min_w_0()
                .text_role(roles::MONO_CAPTION, cx)
                .text_color(t.fg_soft)
                .child(selectable(SharedString::from(format!("{id}-text")), &hook.command, cx))
                .test_support()
        };
        let target = entry.map(|entry| (entry.id.clone(), entry.revision, hook.digest.clone()));
        let refused = target.is_some().then(|| self.hook_refused(entry, hook, cx)).flatten();
        let actions = target.clone().map(|target| {
            // Le nom accessible dit quand part la commande, puis laquelle : plusieurs lignes offrent le
            // même geste, et la même commande peut servir à deux moments.
            let button = |key: &str, label: &'static str| {
                Button::new(SharedString::from(format!("{id}-{key}"))).tone(Tone::Ghost).label(label)
                    .name(SharedString::from(format!("{label} · {} · {}", hook_when(hook), hook.command))).disabled(busy)
            };
            let takes = |decision| place != HookPlace::Unsure && hook_takes(hook, decision);
            let (asked, other) = (target.clone(), target);
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .mt(px(4.0))
                .ml(px(-8.0))
                .when(takes(ExtensionHookDecision::Allow), |d| {
                    d.child(button("allow", tr("Allow…", "Autoriser…")).on_click(cx.listener(move |this, _, _, cx| {
                        // Une seule question à la fois.
                        (this.allowing, this.removing) = (Some(asked.clone()), None);
                        this.reveal = true;
                        this.decided = None;
                        cx.notify();
                    })))
                })
                .when(takes(ExtensionHookDecision::Refuse), |d| {
                    d.child(button("refuse", tr("Refuse", "Refuser")).on_click(cx.listener(move |this, _, w, cx| {
                        this.decide(other.clone(), ExtensionHookDecision::Refuse, w, cx);
                    })))
                })
        });
        let confirming = target.filter(|target| self.allowing.as_ref() == Some(target)).map(|target| {
            let weak = cx.entity().downgrade();
            Confirm::new(
                &format!("{id}-allow"),
                tr("This command runs by itself, with your rights, outside the sandbox.", "Cette commande part seule, avec tes droits, hors du bac à sable."),
                tr("Allow this command", "Autoriser cette commande"),
            )
            .busy(busy)
            .on_cancel(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.allowing = None;
                    cx.notify();
                });
            })
            .on_confirm(cx.listener(move |this, _, w, cx| this.decide(target.clone(), ExtensionHookDecision::Allow, w, cx)))
            .child(said(format!("{id}-asked-when"), hook_when(hook), t.fg, cx))
            .child(command(format!("{id}-asked"), cx))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .rounded(px(6.0))
            .bg(t.group)
            .px(px(10.0))
            .py(px(8.0))
            .child(said(format!("{id}-when"), hook_when(hook), t.fg, cx))
            .child(command(id.clone(), cx))
            .children(hook_lines(hook).into_iter().enumerate().map(|(i, line)| said(format!("{id}-line-{i}"), line, t.fg_faint, cx)))
            .child(said(format!("{id}-state"), hook_state(hook, place), color, cx))
            .children(actions)
            .children(refused.map(|line| said(format!("{id}-refused"), line, t.diag_error, cx)))
            .children(confirming.map(|confirm| div().relative().mt(px(6.0)).mb(px(-6.0)).mx(px(-14.0)).child(confirm).when(self.reveal, |d| d.child(crate::reveal::here(px(8.0))))))
            .into_any_element()
    }

    /// Le refus de la dernière décision, sous la commande qu'il concerne.
    fn hook_refused(&self, entry: Option<&ExtensionEntry>, hook: &ExtensionHook, cx: &App) -> Option<String> {
        let slot = &self.store.read(cx).extensions;
        let (id, digest) = self.decided.as_ref()?;
        let here = entry.is_some_and(|e| e.id == *id) && hook.digest == *digest && slot.refused.as_deref() == Some(id.as_str());
        slot.action_error.as_deref().filter(|_| here).map(hook_refusal)
    }

    /// Les commandes qui partiraient seules. Aucun geste n'en accorde plusieurs.
    fn hooks(&self, key: &str, contents: &ExtensionContents, entry: Option<&ExtensionEntry>, place: HookPlace, busy: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if contents.hooks.is_empty() {
            return None;
        }
        let t = *cx.tokens();
        let about = match entry {
            Some(_) => tr(
                "Commands this extension runs by itself, with your rights, outside the sandbox. None runs without your agreement.",
                "Des commandes que cette extension lance seule, avec tes droits, hors du bac à sable. Aucune ne part sans ton accord.",
            ),
            None => tr(
                "Commands this extension would run by itself, with your rights, outside the sandbox. Installing starts none: you decide on each one after.",
                "Des commandes que cette extension lancerait seule, avec tes droits, hors du bac à sable. L’installer n’en lance aucune : tu décides de chacune ensuite.",
            ),
        };
        // Avant les commandes sous Bash, qui n'en lance aucune ; après elles sous Kernel, pour mémoire.
        let bash = self.store.read(cx).is_bash();
        let limit = tr(
            "Not loaded with Bash, which has no point where a hook could be called. They run with Kernel only.",
            "Non chargés sous Bash, qui n’a aucun moment où appeler un hook. Ils partent sous Kernel seulement.",
        );
        let limit = said(format!("{key}-hooks-bash"), limit, if bash { t.fg } else { t.fg_faint }, cx);
        let mut lines = vec![said(format!("{key}-hooks-about"), about, t.fg_muted, cx)];
        lines.extend(contents.hooks.iter().map(|hook| self.hook(key, hook, entry, place, busy, cx)).collect::<Vec<_>>());
        lines.insert(if bash { 1 } else { lines.len() }, limit);
        let name = contents.title.as_ref().unwrap_or(&contents.name);
        let last = self.decided.as_ref().filter(|(id, _)| entry.is_some_and(|e| e.id == *id));
        Some(
            div()
                .id(SharedString::from(format!("{key}-hooks")))
                .role(gpui_kit::Role::Group)
                .aria_label(tr_format!("Hooks of {name}", "Hooks de {name}"))
                .when(last.is_some(), |d| d.track_focus(&self.hooks_focus))
                .children(self.block("Hooks", lines, cx))
                .into_any_element(),
        )
    }

    /// Ce que contient un paquet : chargé, hooks, non chargé et pourquoi, remarques. `entry` :
    /// l'extension installée, où l'on décide de ses hooks.
    fn contents(&self, key: &str, contents: &ExtensionContents, entry: Option<&ExtensionEntry>, place: HookPlace, busy: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let loaded = contents.components.iter().map(|c| self.component(key, c, cx)).collect::<Vec<_>>();
        let ignored = left_out(contents).enumerate().map(|(i, item)| said(format!("{key}-ignored-{i}"), ignored_line(item), t.fg_muted, cx)).collect();
        let warnings = remarks(contents).enumerate().map(|(i, w)| said(format!("{key}-warning-{i}"), warning_line(w), t.fg_muted, cx)).collect();
        [
            self.block(tr("Loaded", "Chargé"), loaded, cx),
            self.hooks(key, contents, entry, place, busy, cx),
            self.block(tr("Not loaded", "Non chargé"), ignored, cx),
            self.block(tr("Good to know", "À savoir"), warnings, cx),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn scope_rows(&self, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut known: Vec<String> = self.store.read(cx).known_repos(cx).into_iter().map(|repo| repo.path).collect();
        known.extend(self.scope.projects.iter().filter(|p| !known.iter().any(|k| folder_key(k) == folder_key(p))).cloned().collect::<Vec<_>>());
        let line = |id: String, label: String, on: bool, change: Box<dyn Fn(&mut Self, bool)>, cx: &mut Context<Self>| {
            let this = cx.entity().downgrade();
            let toggle = toggle_named(SharedString::from(id), label.clone(), on, busy, None, move |on, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    change(this, on);
                    cx.notify();
                });
            }, cx);
            div().flex().items_center().gap(px(10.0)).min_h(px(28.0)).child(div().min_w_0().flex_1().text_role(typography::ROW_TITLE, cx).child(label)).child(toggle).into_any_element()
        };
        let mut rows = vec![line("extensions-scope-all".into(), tr("All your projects", "Tous tes projets").into(), self.scope.all, Box::new(|this, on| this.scope.all = on), cx)];
        if !self.scope.all {
            for path in known {
                let target = path.clone();
                rows.push(line(format!("extensions-scope-{path}"), middle_ellipsis(&path, 56), self.scope.has(&path), Box::new(move |this, on| this.scope.toggle(&target, on)), cx));
            }
            rows.push(
                div().flex().child(Button::new("extensions-scope-pick").tone(Tone::Ghost).icon(Lucide::FolderOpen).label(tr("Another folder…", "Un autre dossier…"))
                    .disabled(busy).on_click(cx.listener(|this, _, w, cx| this.pick(true, w, cx)))).into_any_element(),
            );
        }
        div().flex().flex_col().gap(px(4.0)).child(div().text_role(typography::ROW_TITLE, cx).text_color(cx.tokens().fg_soft).child(tr("Load it in", "La charger dans"))).children(rows).into_any_element()
    }

    /// La fiche : ce que l'extension peut faire, avant tout accord.
    fn sheet(&self, review: &ExtensionReview, op: Option<&ExtensionOp>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let c = &review.contents;
        let busy = op.is_some();
        let s = self.store.read(cx);
        let error = s.extensions.action_error.clone();
        let expired = error.as_deref().is_some_and(sheet_expired);
        let name = c.title.clone().unwrap_or_else(|| c.name.clone());
        let title = c.version.as_ref().map_or_else(|| name.clone(), |v| format!("{name} · {v}"));
        let author = c.author.as_ref().map(|a| tr_format!("Says it is by {a}. Nobody checked.", "Se dit de {a}. Personne ne l’a vérifié."));
        let facts = [
            Some(source_line(&review.source)),
            Some(identity_line(review.commit.as_deref(), &review.digest)),
            Some(format!("{} · {}", format_label(c.format), weight(review.files, review.bytes))),
            author,
        ];
        let changes = review.installed.as_ref().and_then(|i| i.changes.as_ref()).filter(|_| review.installed.as_ref().is_some_and(|i| i.digest != review.digest));
        let changes = changes.map(change_lines).unwrap_or_default().into_iter().enumerate().map(|(i, line)| said(format!("extensions-change-{i}"), line, t.fg, cx)).collect();
        let first = review.installed.is_none();
        let can = installable(review) && !busy && !expired && (!first || self.scope.chosen().is_some());
        let empty = hollow(c).then(|| tr("Nothing in this source can be loaded.", "Rien dans cette source ne peut être chargé."));
        let hint = (installable(review) && first && self.scope.chosen().is_none()).then(|| tr("Choose at least one project.", "Choisis au moins un projet."));
        let install = match op {
            Some(ExtensionOp::Install) => tr("Installing…", "Installation…"),
            _ => tr("Install this version", "Installer cette version"),
        };
        let escape = cx.entity().downgrade();
        let scope = (first && installable(review)).then(|| self.scope_rows(busy, cx));
        div()
            .id("extensions-sheet")
            .role(gpui_kit::Role::Group)
            .aria_label(tr_format!("Sheet of {name}", "Fiche de {name}"))
            .key_context("AgentsSettingsEditor")
            .track_focus(&self.sheet)
            .on_key_down(on_escape(move |w, cx| {
                let _ = escape.update(cx, |this, cx| this.close_review(w, cx));
            }))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .px(px(14.0))
            .py(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(said("extensions-sheet-title", title, t.fg, cx))
                    .children(c.description.clone().map(|about| said("extensions-sheet-about", about, t.fg_muted, cx)))
                    .children(facts.into_iter().flatten().enumerate().map(|(i, line)| said(format!("extensions-sheet-fact-{i}"), line, t.fg_faint, cx))),
            )
            .child(said("extensions-sheet-risk", risk_line(c), t.diag_warning, cx))
            .children(update_line(review).map(|line| said("extensions-sheet-update", line, t.fg, cx)))
            .children(self.block(tr("What changes", "Ce qui change"), changes, cx))
            .children(self.contents("extensions-sheet", c, None, if self.store.read(cx).is_bash() { HookPlace::Bash } else { HookPlace::Kernel }, busy, cx))
            .children(empty.map(|line| said("extensions-sheet-empty", line, t.diag_warning, cx)))
            .children(review.taken.as_ref().map(|taken| said("extensions-sheet-taken", refusal(&format!("extension_name_taken: {taken}")), t.diag_error, cx)))
            .children(scope)
            .children(error.map(|e| said("extensions-sheet-refused", refusal(&e), t.diag_error, cx)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .children(hint.map(|line| div().min_w_0().flex_1().child(said("extensions-sheet-hint", line, t.fg_faint, cx))))
                    .child(Button::new("extensions-sheet-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler"))
                        .disabled(op == Some(&ExtensionOp::Install)).on_click(cx.listener(|this, _, w, cx| this.close_review(w, cx))))
                    .when(expired, |d| d.child(Button::new("extensions-sheet-again").tone(Tone::Raised).label(tr("Read again", "Relire")).disabled(busy)
                        .on_click(cx.listener(|this, _, w, cx| this.review_again(w, cx)))))
                    .when(!expired, |d| d.child(Button::new("extensions-install").tone(Tone::Raised).label(install).disabled(!can)
                        .on_click(cx.listener(|this, _, w, cx| this.install(w, cx))))),
            )
            .into_any_element()
    }

    /// Les services d'une extension où l'on se connecte. Le lien ne s'ouvre que sur son bouton.
    fn sign_panel(&self, entry: &ExtensionEntry, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let last = self.store.read(cx).extensions.sign_in.clone();
        let busy = last.as_ref().is_some_and(|s| s.phase.active());
        let rows = remote_servers(entry).into_iter().map(|RemoteServer { name: server, host, signed_in }| {
            let sign = last.clone().filter(|s| s.extension == entry.id && s.server == server);
            // La tentative en cours, ou juste finie, dit déjà où l'on en est.
            let state = signed_in.filter(|_| sign.is_none()).map(|on| match on {
                true => (tr("Signed in", "Connecté"), t.git_added),
                false => (tr("Not signed in", "Non connecté"), t.fg_muted),
            });
            let act = |key: &str, label: &'static str| {
                Button::new(SharedString::from(format!("extensions-{key}-{server}"))).tone(Tone::Ghost).label(label).name(SharedString::from(format!("{label} · {host}"))).disabled(busy)
            };
            let (extension, (first, second)) = (entry.id.clone(), (server.clone(), server.clone()));
            let other = extension.clone();
            let line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(div().min_w_0().flex_1().child(said(format!("extensions-service-{server}"), host.clone(), t.fg, cx)))
                .children(state.map(|(text, color)| div().flex_none().child(said(format!("extensions-service-state-{server}"), text, color, cx))))
                // Le seul geste utile. Un harness qui ne dit pas l'état garde les deux.
                .when(signed_in != Some(true), |d| d.child(act("sign-in", tr("Sign in", "Se connecter")).on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| s.sign_in_extension(&extension, &first, cx)).detach();
                }))))
                .when(signed_in != Some(false), |d| d.child(act("sign-out", tr("Sign out", "Se déconnecter")).on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| s.sign_out_extension(&other, &second, cx)).detach();
                }))));
            div().flex().flex_col().gap(px(4.0)).child(line).children(sign.map(|sign| self.sign_state(&sign, cx))).into_any_element()
        }).collect::<Vec<_>>();
        let escape = cx.entity().downgrade();
        inline_panel(cx)
            .key_context("AgentsSettingsEditor")
            .on_key_down(on_escape(move |_, cx| {
                let _ = escape.update(cx, |this, cx| {
                    this.signing = None;
                    cx.notify();
                });
            }))
            .gap(px(10.0))
            .child(said(
                "extensions-sign-about",
                tr(
                    "Only for a service that asks for an account. The sign-in is for this extension, in Kernel and Bash. Removing the extension erases it.",
                    "Seulement si le service demande un compte. La connexion vaut pour cette extension, sous Kernel et Bash. Retirer l’extension l’efface.",
                ),
                t.fg_muted,
                cx,
            ))
            .children(rows)
            .into_any_element()
    }

    fn sign_state(&self, sign: &SignIn, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (text, color) = sign_text(sign.phase);
        let color = match color {
            Shade::Good => t.git_added,
            Shade::Plain => t.fg_muted,
            Shade::Bad => t.diag_warning,
        };
        let link = sign.link().cloned();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div().id("extensions-sign-state").role(gpui_kit::Role::Status).aria_label(text.clone()).min_w_0().flex_1()
                    .text_role(typography::DESCRIPTION, cx).text_color(color).child(text).test_support(),
            )
            .children(link.map(|link| {
                let label = tr("Open in browser", "Ouvrir dans le navigateur");
                Button::new("extensions-sign-open").tone(Tone::Raised).icon(Lucide::ArrowUpRight).label(label)
                    .name(SharedString::from(format!("{label} · {}", link.host()))).title(tr_format!("Opens {}", "Ouvre {}", link.host()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        (this.opener)(&link, cx);
                    }))
            }))
            .when(matches!(sign.phase, SignPhase::Starting | SignPhase::Waiting), |d| {
                d.child(Button::new("extensions-sign-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler"))
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.cancel_extension_sign_in(cx)))))
            })
            .when(!sign.phase.active(), |d| {
                d.child(Button::new("extensions-sign-close").tone(Tone::Ghost).label(tr("Close", "Fermer"))
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_extension_sign_in(cx)))))
            })
            .into_any_element()
    }

    fn entry_row(&self, entry: &ExtensionEntry, op: Option<&ExtensionOp>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let id = entry.id.clone();
        let busy = op.is_some();
        let live = matches!(entry.state, ExtensionState::Active | ExtensionState::Off);
        let s = self.store.read(cx);
        // La fiche ouverte montre le refus elle-même.
        let refused = (s.extensions.review.is_none() && s.extensions.refused.as_deref() == Some(&id)).then(|| s.extensions.action_error.clone()).flatten();
        // Celui d'une décision se lit sous sa commande, tant qu'elle est à l'écran.
        let hooks = || entry.contents.iter().flat_map(|c| &c.hooks);
        let decided = self.decided.as_ref().filter(|(of, _)| *of == id);
        let shown = decided.is_some_and(|(_, digest)| self.open.contains(&id) && hooks().any(|hook| hook.digest == *digest));
        let refused = refused.filter(|_| !shown).map(|e| if decided.is_some() { hook_refusal(&e) } else { refusal(&e) });
        let review = s.extensions.review.clone().filter(|_| self.updating.as_deref() == Some(&id));
        let reading = matches!(op, Some(ExtensionOp::Review(Some(asked))) if *asked == id);
        let place = match entry.state {
            _ if s.extensions.unsure(&id) => HookPlace::Unsure,
            ExtensionState::Active if s.is_bash() => HookPlace::Bash,
            ExtensionState::Active => HookPlace::Kernel,
            _ => HookPlace::Unloaded,
        };
        let title = entry.version.as_ref().map_or_else(|| entry.name.clone(), |v| format!("{} · {v}", entry.name));
        let state_color = if live { t.fg_muted } else { t.diag_warning };
        let mut facts = vec![
            said(format!("extensions-name-{id}"), title, t.fg, cx),
            said(format!("extensions-state-{id}"), if live { format!("{} · {}", state_line(entry), scope_line(&entry.scope)) } else { state_line(entry) }, state_color, cx),
            said(format!("extensions-source-{id}"), format!("{} · {}", source_line(&entry.source), identity_line(entry.commit.as_deref(), &entry.digest)), t.fg_faint, cx),
        ];
        facts.extend(entry.contents.as_ref().map(|c| said(format!("extensions-summary-{id}"), summary(c), t.fg_faint, cx)));
        facts.extend(entry.contents.as_ref().filter(|_| live && place != HookPlace::Unsure).and_then(waiting_line).map(|line| said(format!("extensions-waiting-{id}"), line, t.diag_info, cx)));
        facts.extend(refused.map(|line| said(format!("extensions-refused-{id}"), line, t.diag_error, cx)));

        // Le nom accessible dit de quelle extension il s'agit : plusieurs lignes offrent le même geste.
        let button = |key: &str, label: &'static str| {
            Button::new(SharedString::from(format!("extensions-{key}-{id}"))).tone(Tone::Ghost).label(label)
                .name(SharedString::from(format!("{label} · {}", entry.name))).disabled(busy)
        };
        let unfolded = self.open.contains(&id);
        let (folded, asked, scoped, gone) = (id.clone(), id.clone(), id.clone(), id.clone());
        let was = Scope::of(&entry.scope);
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .when(entry.contents.is_some(), |d| {
                d.child(button("details", if unfolded { tr("Hide details", "Masquer le détail") } else { tr("Details", "Détail") }).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.open.remove(&folded) {
                        this.open.insert(folded.clone());
                    }
                    cx.notify();
                })))
            })
            .when(entry.state != ExtensionState::Removing, |d| {
                let label = if entry.state == ExtensionState::Suspended { tr("Reinstall…", "Réinstaller…") } else { tr("Check for update", "Chercher une mise à jour") };
                d.child(button("update", label).on_click(cx.listener(move |this, _, w, cx| this.review(ExtensionReviewCall { source: None, id: Some(asked.clone()) }, w, cx))))
            })
            .when(live, |d| {
                d.child(button("scope", tr("Projects…", "Projets…")).on_click(cx.listener(move |this, _, w, cx| {
                    this.close_review(w, cx);
                    this.scope = was.clone();
                    (this.removing, this.signing) = (None, None);
                    this.scoping = Some(scoped.clone());
                    cx.notify();
                })))
            })
            .when(live && !remote_servers(entry).is_empty() && self.store.read(cx).extension_sign_in_offered(), |d| {
                let signed = id.clone();
                d.child(button("sign", tr("Sign-in…", "Connexion…")).on_click(cx.listener(move |this, _, _, cx| {
                    (this.scoping, this.removing) = (None, None);
                    this.signing = (this.signing.as_ref() != Some(&signed)).then(|| signed.clone());
                    cx.notify();
                })))
            })
            .child(button("remove", if entry.state == ExtensionState::Removing { tr("Finish removal", "Finir le retrait") } else { tr("Remove…", "Retirer…") }).on_click(cx.listener(move |this, _, _, cx| {
                (this.scoping, this.signing) = (None, None);
                (this.allowing, this.removing) = (None, Some(gone.clone()));
                this.reveal = true;
                cx.notify();
            })));
        let toggle = live.then(|| {
            let (this, target) = (cx.entity().downgrade(), id.clone());
            let label = tr_format!("Load {}", "Charger {}", entry.name);
            toggle_named(SharedString::from(format!("extensions-on-{id}")), label, entry.state == ExtensionState::Active, busy, None, move |on, _, cx| {
                let _ = this.update(cx, |this, cx| this.set(&target, Some(on), None, cx));
            }, cx)
        });
        let details = unfolded.then_some(entry.contents.as_ref()).flatten().map(|c| {
            // Suspendue ou en cours de retrait, rien ne s'y décide.
            inline_panel(cx).gap(px(12.0)).children(self.contents(&format!("extensions-of-{id}"), c, live.then_some(entry), place, busy, cx)).into_any_element()
        });
        let scoping = (self.scoping.as_deref() == Some(&id)).then(|| {
            let (escape, target) = (cx.entity().downgrade(), id.clone());
            let chosen = self.scope.chosen();
            let same = self.scope == Scope::of(&entry.scope);
            inline_panel(cx)
                .key_context("AgentsSettingsEditor")
                .on_key_down(on_escape(move |_, cx| {
                    let _ = escape.update(cx, |this, cx| {
                        this.scoping = None;
                        cx.notify();
                    });
                }))
                .child(self.scope_rows(busy, cx))
                .child(
                    div().flex().justify_end().gap(px(6.0))
                        .child(Button::new("extensions-scope-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| {
                            this.scoping = None;
                            cx.notify();
                        })))
                        .child(Button::new("extensions-scope-save").tone(Tone::Raised).label(tr("Save", "Enregistrer")).disabled(busy || same || chosen.is_none())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let scope = this.scope.chosen();
                                this.set(&target, None, scope, cx);
                            }))),
                )
                .into_any_element()
        });
        let confirming = (self.removing.as_deref() == Some(&id)).then(|| {
            let (weak, target) = (cx.entity().downgrade(), id.clone());
            Confirm::new(
                &format!("extensions-remove-{id}"),
                tr(
                    "Its servers stop. Its copy, its data and its sign-ins are erased. Its servers may have written elsewhere: Inser cannot tell.",
                    "Ses serveurs s’arrêtent. Sa copie, ses données et ses connexions sont effacées. Ses serveurs ont pu écrire ailleurs : Inser ne le sait pas.",
                ),
                tr("Remove this extension", "Retirer cette extension"),
            )
            .icon(Lucide::Trash)
            .busy(busy)
            .on_cancel(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.removing = None;
                    cx.notify();
                });
            })
            .on_confirm(cx.listener(move |this, _, _, cx| this.remove(target.clone(), cx)))
        });
        div()
            .child(
                row()
                    .items_start()
                    .child(div().min_w_0().flex_1().flex().flex_col().gap(px(2.0)).children(facts).child(div().mt(px(6.0)).ml(px(-8.0)).child(actions)))
                    .children(toggle.map(|toggle| div().pt(px(2.0)).child(toggle))),
            )
            .children(scoping)
            .children((self.signing.as_deref() == Some(&id)).then(|| self.sign_panel(entry, cx)))
            .children(confirming.map(|confirm| div().relative().child(confirm).when(self.reveal, |d| d.child(crate::reveal::here(px(8.0))))))
            .children(reading.then(|| self.reading(cx)))
            .children(review.map(|review| div().mx(px(14.0)).mb(px(12.0)).rounded(px(8.0)).bg(t.panel).child(self.sheet(&review, op, cx))))
            // En dernier : ouvert, il est long, et ce qu'un bouton ouvre se lit juste sous lui.
            .children(details)
            .into_any_element()
    }
}

impl Render for ExtensionsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let slot = &s.extensions;
        let (list, loading, error, op, review) = (slot.list.clone(), slot.loading, slot.error.clone(), slot.op.clone(), slot.review.clone());
        let on = s.extensions_on() == Some(true);
        let entry_refused = slot.refused.as_deref().is_some_and(|id| slot.entry(id).is_some());
        let refused = slot.action_error.as_deref().filter(|_| !entry_refused).map(refusal);
        let flag_refused = s.flags.action_error.clone();
        let busy = op.is_some();

        let aside = list.as_ref().map(|_| refresh_button("extensions-reload", tr("Refresh extensions", "Relire les extensions"), loading, loading || busy, cx.listener(Self::reload), cx));
        let mut body: Vec<AnyElement> = Vec::new();
        body.extend(action_error("extensions-flag-error", flag_refused.as_deref(), cx.listener(|this, _: &ClickEvent, _, cx| this.store.update(cx, |s, cx| s.dismiss_flags_error(cx))), cx));
        body.push(section("agents-extensions-switch", "Extensions", None, true, self.switch.clone(), cx).into_any_element());
        if on {
            // La fiche d'une source prend la place du formulaire : l'accord porte sur ce qui est affiché.
            let add = match (&op, review.as_ref().filter(|_| self.updating.is_none())) {
                (Some(ExtensionOp::Review(None)), _) => vec![self.reading(cx)],
                (op, Some(review)) => vec![self.sheet(review, op.as_ref(), cx)],
                _ => {
                    let mut rows = vec![self.form(busy, window, cx)];
                    rows.extend(refused.map(|line| {
                        row().child(div().min_w_0().flex_1().child(said("extensions-refused", line, cx.tokens().diag_error, cx)))
                            .child(Button::new("extensions-refused-close").tone(Tone::Ghost).label(tr("Close", "Fermer")).on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_extension_error(cx)))))
                            .into_any_element()
                    }));
                    rows
                }
            };
            body.push(section("agents-extensions-add", tr("Add an extension", "Ajouter une extension"), None, false, group(add, cx), cx).into_any_element());
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(e) = &error {
                rows.push(failed("extensions-retry", tr("Could not load extensions", "Extensions illisibles"), &refusal(e), cx.listener(Self::reload), cx));
            }
            match &list {
                Some(list) if list.is_empty() && error.is_none() => {
                    let empty = tr("No extensions. Add a Git repository or a folder.", "Aucune extension. Ajoute un dépôt Git ou un dossier.");
                    rows.push(row().child(said("extensions-empty", empty, cx.tokens().fg_muted, cx)).into_any_element());
                }
                Some(list) => rows.extend(list.iter().map(|entry| self.entry_row(entry, op.as_ref(), cx)).collect::<Vec<_>>()),
                None if error.is_none() => rows.push(pending(tr("Loading extensions…", "Lecture des extensions…"), cx)),
                None => {}
            }
            body.push(section("agents-extensions-list", tr("Installed", "Installées"), None, false, group(rows, cx), cx).into_any_element());
        }
        self.reveal = false;
        div()
            .child(page_head(
                "Extensions",
                tr(
                    "Skills, commands, and MCP servers written by others. You read what an extension can do, then choose its projects. Kernel and Bash load the copy you accepted, never a newer one.",
                    "Des skills, des commandes et des serveurs MCP écrits par d’autres. Tu lis ce qu’une extension peut faire, puis tu choisis ses projets. Kernel et Bash chargent la copie que tu as acceptée, jamais une plus récente.",
                ),
                aside,
                cx,
            ))
            .children(body)
    }
}

#[cfg(test)]
#[path = "extensions/tests.rs"]
mod tests;
