//! « Ajouter un projet » (`AddProjectDialog.tsx`, lot 2, AC-2.5) : parcourir un dossier, cloner une
//! URL Git (ou `proprietaire/depot` de GitHub), créer un nouveau projet (dossier puis `git init`).
//! L'erreur de git s'affiche telle quelle ; un clone s'annule (bouton, Échap, fermeture) et ne
//! laisse rien de ce qu'il avait créé. Le projet est gardé au catalogue local, puis une nouvelle
//! session s'ouvre dessus. Logique : `inser_agents::add_project`.

use gpui_kit::base::{Button, FocusTrapElement as _, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div, point, px,
};
use inser_agents::add_project::{
    AddProjectForm, Choice, Escape, Step, Submit, added_toast, cancel_clone, choices, clone_project, create_project,
    default_parent, repo_folder_name,
};
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_description, dialog_title, focus_ring, focus_ring_bordered, kbd};
use inser_ui::typography::{self, Leading, Typography as _};

/// Le dialogue : monté en permanence dans `AgentsView`, le formulaire n'existe qu'ouvert.
pub struct AddProjectDialog {
    store: Entity<AgentsStore>,
    panel: Option<Entity<AddProjectPanel>>,
    _observe: Subscription,
}

impl AddProjectDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let observe = cx.observe_in(&store, window, |this, store, window, cx| {
            let open = store.read(cx).adding_project;
            if open && this.panel.is_none() {
                this.panel = Some(cx.new(|cx| AddProjectPanel::new(window, cx)));
                cx.notify();
            } else if !open && this.panel.is_some() {
                // Fermé pendant un clone : il s'arrête (Drop du formulaire).
                this.panel = None;
                cx.notify();
            }
        });
        let mut this = Self { store, panel: None, _observe: observe };
        if this.store.read(cx).adding_project {
            this.panel = Some(cx.new(|cx| AddProjectPanel::new(window, cx)));
        }
        this
    }
}

impl Render for AddProjectDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.panel {
            // Le formulaire se pose lui-même sur toute la fenêtre (`deferred`).
            Some(p) => div().child(p.clone()),
            None => div(),
        }
    }
}

/// Le libellé du bouton d'envoi d'une étape.
pub fn submit_label(step: Step, busy: bool) -> &'static str {
    match (step, busy) {
        (Step::Clone, true) => tr("Cloning…", "Clonage…"),
        (Step::Clone, false) => tr("Clone", "Cloner"),
        (_, true) => tr("Creating…", "Création…"),
        (_, false) => tr("Create project", "Créer le projet"),
    }
}

/// L'exemple du champ « Nom du dossier » / « Nom ».
pub fn name_placeholder(step: Step, url: &str) -> String {
    match step {
        Step::Clone if !url.trim().is_empty() => repo_folder_name(url),
        Step::Clone => tr("repository name", "nom du dépôt").into(),
        _ => tr("my-project", "mon-projet").into(),
    }
}

/// Sur macOS, le sélecteur de fichiers local ne connaît pas les dossiers du daemon Bash.
/// On ne résout ni les liens ni le répertoire personnel sur la mauvaise machine.
fn linux_project_path(value: &str) -> Option<&str> {
    let path = value.trim();
    (path.starts_with('/') && !path.starts_with("//") && path.len() > 1
        && !path.chars().any(char::is_control) && !path.split('/').any(|part| matches!(part, ".." | ".")))
        .then_some(path)
}

/// Le formulaire ouvert.
pub struct AddProjectPanel {
    store: Entity<AgentsStore>,
    bash_path: bool,
    form: AddProjectForm,
    url: Entity<InputState>,
    name: Entity<InputState>,
    parent: Entity<InputState>,
    focus: FocusHandle,
    /// Création : l'emplacement déplié sous le résumé.
    location_open: bool,
    /// Le focus d'avant lui revient à la fermeture.
    previous: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for AddProjectPanel {
    fn drop(&mut self) {
        // Fermé pendant un clone : il s'arrête et ne laisse rien.
        if let Some(id) = self.form.busy.as_ref().and_then(|b| b.clone) {
            cancel_clone(id);
        }
    }
}

impl AddProjectPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let previous = window.focused(cx);
        let bash_path = store.read(cx).bash_paths_remote();
        // Par défaut, à côté du projet le plus récent.
        let parent = if bash_path { String::new() } else {
            let s = store.read(cx);
            let tasks: Vec<_> = s.tasks.values().cloned().collect();
            default_parent(&tasks, |id| s.logs.get(id).map(|l| l.entries.as_slice()), &s.projects)
        };
        let field = |placeholder: &str, value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (placeholder, value) = (placeholder.to_string(), value.to_string());
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            })
        };
        let placeholder = if bash_path { tr("/home/me/project", "/home/moi/projet") } else { tr(
            "https://github.com/owner/repo.git or owner/repo",
            "https://github.com/proprietaire/depot.git ou proprietaire/depot",
        ) };
        let url = field(placeholder, "", window, cx);
        let name = field(tr("my-project", "mon-projet"), "", window, cx);
        let parent_input = field("", &parent, window, cx);
        let location_open = parent.trim().is_empty();
        let mut subscriptions = Vec::new();
        for input in [&url, &name, &parent_input] {
            subscriptions.push(cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.sync(window, cx),
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                _ => {}
            }));
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        if bash_path {
            url.update(cx, |s, cx| s.focus(window, cx));
        }
        Self {
            store,
            bash_path,
            form: AddProjectForm::new(parent),
            url,
            name,
            parent: parent_input,
            focus,
            location_open,
            previous,
            _subscriptions: subscriptions,
        }
    }

    /// Relit les champs dans le formulaire ; l'exemple du nom suit l'URL.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.url = self.url.read(cx).value().to_string();
        self.form.name = self.name.read(cx).value().to_string();
        self.form.parent = self.parent.read(cx).value().to_string();
        let placeholder = name_placeholder(self.form.step, &self.form.url);
        self.name.update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = &self.previous {
            window.focus(prev, cx);
        }
        self.store.update(cx, |s, cx| s.set_adding_project(false, cx));
    }

    /// Le projet est là : gardé au catalogue, une nouvelle session s'ouvre dessus.
    fn done(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.store.update(cx, |s, cx| s.try_add_project(&path, cx)) {
            // Le dossier peut déjà avoir été créé. Revenir au choix du dossier
            // pour ne pas relancer un clone ou une création à la prochaine entrée.
            self.go(Step::Start, window, cx);
            self.form.selected = 0;
            self.form.error = Some(error.into());
            return;
        }
        if let Some(prev) = &self.previous {
            window.focus(prev, cx);
        }
        self.store.update(cx, |s, cx| {
            s.set_adding_project(false, cx);
            s.new_session(Some(path.clone()), cx);
        });
        toast(cx, added_toast(&path), Tone::Success, ToastOptions::default());
    }

    fn go(&mut self, to: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.form.go(to);
        match to {
            Step::Clone => self.url.update(cx, |s, cx| s.focus(window, cx)),
            Step::Create => self.name.update(cx, |s, cx| s.focus(window, cx)),
            Step::Start => window.focus(&self.focus, cx),
        }
        self.sync(window, cx);
    }

    /// Le sélecteur de dossiers du système ; `then` reçoit le dossier choisi.
    fn pick_folder(
        &mut self,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(title.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.into_iter().next() {
                        then(this, p.to_string_lossy().into_owned(), window, cx);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => {
                    this.form.picker_error(&e.to_string());
                    cx.notify();
                }
                Err(e) => {
                    this.form.picker_error(&e.to_string());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.form.selected = i;
        match choices()[i].0 {
            Choice::Browse => {
                self.form.error = None;
                self.pick_folder(tr("Choose the project folder", "Choisir le dossier du projet"), window, cx, |this, path, window, cx| {
                    this.done(path, window, cx)
                });
            }
            Choice::Clone => self.go(Step::Clone, window, cx),
            Choice::Create => self.go(Step::Create, window, cx),
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync(window, cx);
        if self.bash_path != self.store.read(cx).bash_paths_remote() {
            self.form.error = Some(tr(
                "The harness changed. Close this window and select your project again.",
                "Le harness a changé. Ferme cette fenêtre et choisis à nouveau ton projet.",
            ).into());
            return;
        }
        if self.bash_path {
            let Some(path) = linux_project_path(&self.form.url).map(str::to_owned) else {
                self.form.error = Some(tr(
                    "Enter an absolute path such as /home/me/project without . or ..",
                    "Indique un chemin absolu comme /home/moi/projet, sans . ni ..",
                ).into());
                return;
            };
            // Le chemin ne rejoint pas le catalogue local. Bash le vérifiera au démarrage.
            self.close(window, cx);
            self.store.update(cx, |s, cx| {
                if let Some(slot) = s.draft_slot(s.active_pane()) && s.view == inser_agents::store::View::Sessions {
                    s.set_draft_project(slot, Some(path), cx);
                } else {
                    s.new_session(Some(path), cx);
                }
            });
            return;
        }
        let submit = self.form.submit();
        // Désactivés pendant l'opération, les champs perdent le focus : le dialogue le reprend,
        // sinon Échap (annuler, revenir, fermer) ne l'atteint plus.
        if let Some(busy) = &self.form.busy {
            window.focus(&self.focus, cx);
            if matches!(submit, Submit::Clone { .. } | Submit::Create { .. }) {
                let clone = busy.clone;
                let check = self.store.read(cx).check_projects(cx);
                cx.spawn_in(window, async move |this, cx| {
                    let result = check.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.form.busy.as_ref().map(|b| b.clone) != Some(clone) {
                            return;
                        }
                        if let Err(error) = result {
                            this.form.finished(clone, Err(error.into()));
                            cx.notify();
                        } else {
                            this.launch(submit, window, cx);
                        }
                    });
                }).detach();
                cx.notify();
                return;
            }
        }
        self.launch(submit, window, cx);
    }

    fn launch(&mut self, submit: Submit, window: &mut Window, cx: &mut Context<Self>) {
        match submit {
            Submit::Nothing | Submit::Refused => {}
            Submit::Done { path } => self.done(path, window, cx),
            Submit::Clone { id, url, dest } => {
                let task = clone_project(cx, id, url, dest.clone());
                cx.spawn_in(window, async move |this, cx| {
                    let result = task.await.map(|_| dest);
                    this.update_in(cx, |this, window, cx| {
                        if let Some(path) = this.form.finished(Some(id), result) {
                            this.done(path, window, cx);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Submit::Create { path } => {
                let task = create_project(cx, path.clone());
                cx.spawn_in(window, async move |this, cx| {
                    let result = task.await.map(|_| path);
                    this.update_in(cx, |this, window, cx| {
                        if let Some(path) = this.form.finished(None, result) {
                            this.done(path, window, cx);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn cancel_clone(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.form.cancel_clone() {
            cancel_clone(id);
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                // Un clone en cours s'arrête d'abord ; une étape revient au début ; le début ferme.
                match self.form.escape() {
                    Escape::CancelClone(id) => cancel_clone(id),
                    Escape::Ignore => {}
                    Escape::Back => self.go(Step::Start, window, cx),
                    Escape::Close => self.close(window, cx),
                }
                cx.notify();
            }
            "up" | "down" if !self.bash_path && self.form.step == Step::Start => {
                cx.stop_propagation();
                self.form.move_selection(e.keystroke.key == "down");
                cx.notify();
            }
            "enter" | "space" if !self.bash_path && self.form.step == Step::Start && self.focus.is_focused(window) => {
                cx.stop_propagation();
                self.choose(self.form.selected, window, cx);
            }
            _ => {}
        }
    }

    /// Un champ mono `chrome` cerclé `hairline` (le même au focus), grisé pendant l'opération.
    fn field(&self, input: &Entity<InputState>, height: f32, _window: &Window, cx: &App) -> gpui_kit::Div {
        let t = cx.tokens();
        let busy = self.form.busy.is_some();
        div()
            .h(px(height))
            .min_w_0()
            .flex()
            .items_center()
            .rounded(px(6.0))
            .bg(t.fills().field)
            .px(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .text_role(typography::INPUT.mono(), cx)
            .text_color(t.fg)
            .when(busy, |d| d.opacity(0.6))
            .child(div().flex_1().min_w_0().child(inser_ui::field::bare_input(input, typography::INPUT.mono(), cx).disabled(busy)))
    }

    /// Un champ et son libellé (en-tête de section, 12 px medium, `fg-muted`).
    fn labeled(label: &'static str, field: impl IntoElement, cx: &App) -> gpui_kit::Div {
        let t = cx.tokens();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(div().text_role(typography::SECTION_HEADER, cx).text_color(t.fg_muted).child(label))
            .child(field)
    }

    /// Le bouton d'envoi, sur toute la largeur, au style « Ouvrir un dossier » (sans aplat d'accent).
    fn primary_button(
        id: &'static str,
        label: impl Into<SharedString>,
        disabled: bool,
        cx: &App,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = label.into();
        Button::new(id)
            .accessibility_label(label.clone())
            .disabled(disabled)
            .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
            .w_full()
            .h(px(34.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel_active)
            .text_color(t.fg)
            .text_role(typography::BUTTON_PRIMARY, cx)
            .when(disabled, |d| d.opacity(0.5))
            .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).on_click(on_click))
            .child(label)
            .into_any_element()
    }

    /// Un bouton fantôme (Annuler le clone).
    fn ghost_button(
        id: &'static str,
        label: impl Into<SharedString>,
        cx: &App,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = label.into();
        div()
            .id(id)
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .h(px(26.0))
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(6.0))
            .px(px(10.0))
            .text_role(typography::BUTTON, cx)
            .text_color(t.fg_soft)
            .cursor_pointer()
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .on_click(on_click)
            .child(label)
            .into_any_element()
    }

    /// Le sélecteur du dossier parent : bouton carré cerclé d'un filet, à côté du champ.
    fn pick_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let busy = self.form.busy.is_some();
        let this = cx.entity();
        div()
            .id("add-project-pick")
            .role(gpui_kit::Role::Button)
            .aria_label(tr("Choose parent folder…", "Choisir le dossier parent…"))
            .size(px(32.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(t.hairline)
            .text_color(t.fg_muted)
            .when(busy, |d| d.opacity(0.5))
            .when(!busy, |d| {
                d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(move |_, window, cx| {
                    this.update(cx, |p, cx| {
                        p.pick_folder(tr("Choose parent folder", "Choisir le dossier parent"), window, cx, |this, path, window, cx| {
                            this.parent.update(cx, |s, cx| s.set_value(path, window, cx));
                            this.sync(window, cx);
                        })
                    })
                })
            })
            .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Choose parent folder…", "Choisir le dossier parent…"), w, cx))
            .child(Icon::new(Lucide::Folder).with_size(px(14.0)))
            .into_any_element()
    }

    /// Le dossier parent : champ et sélecteur.
    fn parent_row(&self, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        div().flex().gap(px(6.0)).child(self.field(&self.parent, 32.0, window, cx).flex_1()).child(self.pick_button(cx))
    }

    /// En-tête : Retour (dans une étape), titre et description ; la croix est posée sur la carte.
    fn header(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let t = *cx.tokens();
        let step = self.form.step;
        let busy = self.form.busy.is_some();
        let title = if self.bash_path { tr("Bash project", "Projet Bash") } else { self.form.title() };
        let description = if self.bash_path {
            tr(
                "Enter the absolute path of an existing folder on the Linux machine. Bash will check it when you send your message.",
                "Saisis le chemin absolu d’un dossier existant sur la machine Linux. Bash le vérifiera à l’envoi.",
            )
        } else {
            description(step)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            // La place de la croix.
            .pr(px(28.0))
            .when(step != Step::Start, |d| {
                d.child(
                    div().flex().mt(px(-4.0)).mb(px(2.0)).child(
                        div()
                            .id("add-project-back")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("Back (Esc)", "Retour (Échap)"))
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_role(typography::BUTTON_SM, cx)
                            .text_color(t.fg_muted)
                            .when(busy, |d| d.opacity(0.4))
                            .when(!busy, |d| {
                                d.cursor_pointer()
                                    .hover(move |s| s.text_color(t.fg))
                                    .on_click(cx.listener(|this, _, window, cx| this.go(Step::Start, window, cx)))
                            })
                            .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Back (Esc)", "Retour (Échap)"), w, cx))
                            .child(Icon::new(Lucide::ArrowLeft).with_size(px(12.0)))
                            .child(tr("Back", "Retour")),
                    ),
                )
            })
            .child(dialog_title(title, cx).id("add-project-title").role(gpui_kit::Role::Heading).aria_label(title))
            .child(
                dialog_description(description, cx)
                    .id("add-project-description")
                    .role(gpui_kit::Role::Label)
                    .aria_label(description),
            )
    }

    /// Un choix du début : le premier en carte cerclée, les autres en lignes d'une liste cerclée.
    /// En surbrillance (dialogue focalisé) : `selection` et le rappel « Entrée ».
    fn choice(&self, i: usize, primary: bool, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let t = *cx.tokens();
        let (choice, label, hint) = choices()[i];
        let icon = match choice {
            Choice::Browse => Lucide::FolderOpen,
            Choice::Clone => Lucide::Globe,
            Choice::Create => Lucide::Plus,
        };
        let on = self.focus.is_focused(window) && i == self.form.selected;
        div()
            .id(ElementId::NamedInteger("add-project-choice".into(), i as u64))
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .aria_description(hint)
            .min_h(px(if primary { 60.0 } else { 52.0 }))
            .flex()
            .items_center()
            .gap(px(12.0))
            .px(px(12.0))
            .py(px(8.0))
            .cursor_pointer()
            .when(primary, |d| d.rounded(px(8.0)).border_1().border_color(t.hairline))
            .map(|d| if on { d.bg(t.selection) } else { d.hover(move |s| s.bg(t.chrome_hover)) })
            .on_click(cx.listener(move |this, _, window, cx| this.choose(i, window, cx)))
            .child(
                div()
                    .size(px(28.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .when(primary || on, |d| d.bg(t.panel_active))
                    .text_color(if primary || on { t.fg } else { t.fg_muted })
                    .child(Icon::new(icon).with_size(px(16.0))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(div().text_role(typography::BUTTON_PRIMARY, cx).text_color(t.fg).child(label))
                    .child(
                        div()
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .line_height(typography::scaled(typography::leading::COMPACT_PX, cx))
                            .text_color(t.fg_muted)
                            .child(hint),
                    ),
            )
            .when(on, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(5.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(t.hairline)
                        .child(kbd(tr("Enter", "Entrée"), cx)),
                )
            })
    }

    fn start(&self, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let t = *cx.tokens();
        let last = choices().len() - 1;
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.choice(0, true, window, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_role(typography::SECTION_HEADER, cx).text_color(t.fg_faint).child(tr("More ways to add a project", "Autres façons d'ajouter")))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(t.hairline)
                            .children((1..choices().len()).map(|i| {
                                // Les coins suivent ceux de la liste : la surbrillance n'en déborde pas.
                                self.choice(i, false, window, cx)
                                    .when(i == 1, |d| d.rounded_t(px(7.0)))
                                    .when(i > 1, |d| d.border_t_1().border_color(t.hairline))
                                    .when(i == last, |d| d.rounded_b(px(7.0)))
                            })),
                    ),
            )
            .when_some(self.form.error.clone(), |d, e| {
                d.child(div().id("add-project-error").test_support().role(gpui_kit::Role::Label).aria_label(e.clone()).text_color(t.diag_error).child(e))
            })
    }

    /// Le pied d'une étape : l'erreur, l'envoi, puis l'opération en cours (et Annuler pour un
    /// clone), sous le bouton pour qu'elle ne le déplace pas.
    fn footer(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let t = *cx.tokens();
        let busy = self.form.busy.is_some();
        let can_cancel = self.form.busy.as_ref().and_then(|b| b.clone).is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pt(px(4.0))
            .when_some(self.form.error.clone(), |d, e| {
                d.child(div().id("add-project-error").test_support().role(gpui_kit::Role::Label).aria_label(e.clone()).text_color(t.diag_error).child(e))
            })
            .child({
                let this = cx.entity();
                let label = if self.bash_path { tr("Choose this folder", "Choisir ce dossier") } else { submit_label(self.form.step, busy) };
                Self::primary_button("add-project-submit", label, busy, cx, move |_, window, cx| {
                    this.update(cx, |p, cx| p.submit(window, cx))
                })
            })
            .when_some(self.form.busy.as_ref().map(|b| b.what.clone()), |d, what| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("add-project-busy")
                                .role(gpui_kit::Role::Label)
                                .aria_label(what.clone())
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(typography::scaled(typography::size::XS, cx))
                                .text_color(t.fg_muted)
                                .child(what),
                        )
                        .when(can_cancel, |d| {
                            let this = cx.entity();
                            d.child(Self::ghost_button("add-project-cancel", tr("Cancel", "Annuler"), cx, move |_, _, cx| {
                                this.update(cx, |p, cx| p.cancel_clone(cx))
                            }))
                        }),
                )
            })
    }

    /// Cloner : URL, dossier parent, nom du dossier facultatif, destination.
    fn clone_form(&self, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let t = *cx.tokens();
        let target = self.form.target();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(Self::labeled(tr("Git URL", "URL Git"), self.field(&self.url, 32.0, window, cx), cx))
            .child(Self::labeled(tr("Parent folder", "Dossier parent"), self.parent_row(window, cx), cx))
            .child(Self::labeled(tr("Folder name (optional)", "Nom du dossier (facultatif)"), self.field(&self.name, 32.0, window, cx), cx))
            .when(!target.is_empty(), |d| {
                let tip: SharedString = target.clone().into();
                d.child(
                    div()
                        .id("add-project-target")
                        .role(gpui_kit::Role::Label)
                        .aria_label(format!("→ {target}"))
                        .truncate()
                        .text_role(typography::CAPTION.mono(), cx)
                        .text_color(t.fg_faint)
                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                        .child(format!("→ {target}")),
                )
            })
            .child(self.footer(cx))
    }

    /// Créer : le nom en grand, puis le résumé de l'emplacement, qui se déplie sur le dossier
    /// parent (déplié d'office tant qu'il n'y en a pas).
    fn create_form(&self, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let t = *cx.tokens();
        let open = self.location_open || self.form.parent.trim().is_empty();
        let summary = tr_format!("Git repository in {}", "Dépôt Git dans {}", parent_summary(&self.form.parent));
        let target = self.form.target();
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(Self::labeled(tr("Name", "Nom"), self.field(&self.name, 40.0, window, cx), cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(t.hairline)
                    .child(
                        div()
                            .id("add-project-location")
                            .role(gpui_kit::Role::Button)
                            .aria_label(summary.clone())
                            .aria_expanded(open)
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.chrome_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.location_open = !this.location_open;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .size(px(24.0))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(t.hairline)
                                    .text_color(t.fg_muted)
                                    .child(Icon::new(Lucide::GitBranch).with_size(px(13.0))),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().text_role(typography::BUTTON_PRIMARY, cx).child(summary))
                                    .when(!target.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .id("add-project-target")
                                                .role(gpui_kit::Role::Label)
                                                .aria_label(format!("→ {target}"))
                                                .truncate()
                                                .text_role(typography::CAPTION.mono().leading(Leading::Px(typography::leading::COMPACT_PX)), cx)
                                                .text_color(t.fg_muted)
                                                .child(target.clone()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(t.fg_muted)
                                    .child(Icon::new(if open { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(px(14.0))),
                            ),
                    )
                    .when(open, |d| {
                        d.child(
                            div()
                                .border_t_1()
                                .border_color(t.hairline)
                                .p(px(12.0))
                                .child(Self::labeled(tr("Location", "Emplacement"), self.parent_row(window, cx), cx)),
                        )
                    }),
            )
            .child(self.footer(cx))
    }
}

/// La description sous le titre de chaque étape.
pub fn description(step: Step) -> &'static str {
    match step {
        Step::Start => tr("Open an existing folder, clone a repository, or start from scratch.", "Ouvre un dossier existant, clone un dépôt ou pars de zéro."),
        Step::Clone => tr("Paste the Git URL and choose where to clone the repository.", "Colle l'adresse Git du dépôt et choisis où le cloner."),
        Step::Create => tr(
            "Give your project a name. Inser will create the folder and initialize a Git repository.",
            "Donne-lui un nom : le dossier est créé puis initialisé avec Git.",
        ),
    }
}

/// Le dernier dossier d'un chemin (« Projets » pour `C:\Projets\`), pour le résumé de
/// l'emplacement ; sans chemin, l'emplacement reste à choisir.
pub fn parent_summary(parent: &str) -> String {
    let parent = parent.trim();
    let trimmed = parent.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        // Vide, ou la racine seule (« / »).
        return if parent.is_empty() { tr("no location selected", "emplacement non choisi").into() } else { parent.into() };
    }
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).to_string()
}

/// Opacité du voile noir derrière la carte (le `bg-black/55` de la référence).
const SCRIM_ALPHA: f32 = 0.55;
/// Largeur de la carte ; dans une petite fenêtre, elle garde 16 px de chaque côté et défile.
const CARD_WIDTH: f32 = 512.0;
const CARD_MARGIN: f32 = 16.0;

impl Render for AddProjectPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let viewport = window.viewport_size();
        let body = match self.form.step {
            Step::Start if self.bash_path => div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(Self::labeled(tr("Linux folder", "Dossier Linux"), self.field(&self.url, 32.0, window, cx), cx))
                .child(self.footer(cx)),
            Step::Start => self.start(window, cx),
            Step::Clone => self.clone_form(window, cx),
            Step::Create => self.create_form(window, cx),
        };
        // Fermer pendant un clone l'arrête (Drop) ; une création en cours, elle, va au bout.
        let can_close = self.form.busy.as_ref().is_none_or(|b| b.clone.is_some());
        // À l'accueil local ce focus porte les trois choix aux flèches.
        // Le formulaire Bash commence directement dans son champ.
        let dialog_focus = self.focus.clone().tab_stop(!self.bash_path && self.form.step == Step::Start);
        let backdrop = cx.entity();
        let margin = px(2.0 * CARD_MARGIN);
        // Posé sur toute la fenêtre (barre de titre comprise), au-dessus du reste. La carte est
        // centrée sur toute la hauteur, et en largeur sur la zone de travail.
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                crate::view::beside_nav(div(), CARD_WIDTH, window, cx)
                    .id("add-project-backdrop")
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::hsla(0.0, 0.0, 0.0, SCRIM_ALPHA))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        backdrop.update(cx, |p, cx| {
                            if p.form.busy.is_none() {
                                p.close(window, cx);
                            }
                        })
                    })
                    .child(
                        dialog(
                            self.header(cx),
                            // Seul le contenu défile : le titre reste en vue dans une petite fenêtre.
                            div().id("add-project-body").min_h_0().overflow_y_scroll().p(px(20.0)).child(body),
                            cx,
                        )
                            .id("add-project")
                            .role(gpui_kit::Role::Dialog)
                            .aria_label(if self.bash_path { tr("Bash project", "Projet Bash") } else { self.form.title() })
                            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
                            .key_context("AgentsOverlay")
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                                if e.keystroke.key == "escape" {
                                    this.on_key(e, window, cx);
                                }
                            }))
                            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.on_key(e, window, cx)))
                            .relative()
                            .w(px(CARD_WIDTH).min((viewport.width - margin).max(px(0.0))))
                            .max_h((viewport.height - margin).max(px(0.0)))
                            .text_role(typography::ROW_TITLE, cx)
                            .text_color(t.fg)
                            .child(
                                Button::new("add-project-close")
                                    .accessibility_label(tr("Close", "Fermer"))
                                    .disabled(!can_close)
                                    .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                                    .absolute()
                                    .top(px(14.0))
                                    .right(px(14.0))
                                    .size(px(26.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.0))
                                    .text_color(t.fg_muted)
                                    .when(!can_close, |d| d.opacity(0.4))
                                    .when(can_close, |d| {
                                        d.cursor_pointer()
                                            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                                    })
                                    .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Close", "Fermer"), w, cx))
                                    .child(Icon::new(Lucide::X).with_size(px(15.0))),
                            )
                            .focus_trap("add-project-trap", &dialog_focus),
                    ),
            ),
        )
        .with_priority(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn us79_moteur_p06_catalogue_avant_creation_et_clone(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::catalog::PROJECTS_KEY;
        let disk = Storage::memory();
        let (window, panel) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, disk.clone());
            AgentsStore::global(cx).update(cx, |s, cx| s.set_adding_project(true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| AddProjectPanel::new(w, cx))).unwrap()
        });
        // Sans Core, atteindre create_project ou clone_project échouerait immédiatement.
        for step in [Step::Create, Step::Clone] {
            disk.set(PROJECTS_KEY, "{").unwrap();
            cx.update_window(window, |_, w, cx| {
                panel.update(cx, |p, cx| {
                    p.go(step, w, cx);
                    p.parent.update(cx, |i, cx| i.set_value("/exemple", w, cx));
                    p.name.update(cx, |i, cx| i.set_value("atelier", w, cx));
                    p.url.update(cx, |i, cx| i.set_value("essai/atelier", w, cx));
                    p.submit(w, cx);
                });
            }).unwrap();
            cx.run_until_parked();
            panel.read_with(cx, |p, _| {
                assert!(p.form.busy.is_none());
                assert_eq!(p.form.error.as_deref(), Some("Could not update the project list. Check the local profile and reopen the window."));
            });
            assert_eq!(disk.get(PROJECTS_KEY).as_deref(), Some("{"));
        }
    }

    #[gpui_kit::test]
    fn us79_moteur_p04_dialogue_catalogue_illisible(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::catalog::PROJECTS_KEY;
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        let disk = Storage::memory();
        disk.set(PROJECTS_KEY, "{").unwrap();
        let (window, panel) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, disk.clone());
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            AgentsStore::global(cx).update(cx, |s, cx| s.set_adding_project(true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| AddProjectPanel::new(w, cx))).unwrap()
        });
        cx.simulate_window_resize(window, gpui_kit::size(px(720.), px(640.)));
        cx.update_window(window, |_, w, cx| {
            panel.update(cx, |p, cx| p.done("/atelier".into(), w, cx));
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(disk.get(PROJECTS_KEY).as_deref(), Some("{"));
            assert!(AgentsStore::global(cx).read(cx).adding_project);
            assert!(AgentsStore::global(cx).read(cx).draft_repo.is_none());
            assert_eq!(w.find("add-project-error").label(), Some(
                "Could not update the project list. Check the local profile and reopen the window."));
            disk.remove(PROJECTS_KEY).unwrap();
            panel.update(cx, |p, cx| p.done("/atelier".into(), w, cx));
            assert_eq!(disk.get_json(PROJECTS_KEY), serde_json::json!(["/atelier"]));
            assert!(!AgentsStore::global(cx).read(cx).adding_project);
        }).unwrap();
    }

    // « les libellés suivent l'étape et l'opération en cours »
    #[test]
    fn linux_project_uses_a_remote_absolute_path() {
        assert_eq!(linux_project_path(" /home/moi/éditeur de code "), Some("/home/moi/éditeur de code"));
        for path in ["", "/", "../dépôt", "~/repo", "//machine/path", "C:\\repo", "/root/..", "/a\nb"] {
            assert_eq!(linux_project_path(path), None, "{path}");
        }
    }

    #[test]
    fn labels_follow_step() {
        assert_eq!(submit_label(Step::Clone, false), "Clone");
        assert_eq!(submit_label(Step::Clone, true), "Cloning…");
        assert_eq!(submit_label(Step::Create, false), "Create project");
        assert_eq!(submit_label(Step::Create, true), "Creating…");
        assert_eq!(name_placeholder(Step::Clone, ""), "repository name");
        assert_eq!(name_placeholder(Step::Clone, "https://github.com/a/mon-app.git"), "mon-app");
        assert_eq!(name_placeholder(Step::Create, "x"), "my-project");
    }

    // « le résumé de l'emplacement nomme le dernier dossier du parent »
    #[test]
    fn parent_summary_names_last_folder() {
        assert_eq!(parent_summary("C:\\Projets"), "Projets");
        assert_eq!(parent_summary("/Users/moi/dev/"), "dev");
        assert_eq!(parent_summary("  ~/code  "), "code");
        assert_eq!(parent_summary("/"), "/");
        assert_eq!(parent_summary("   "), "no location selected");
    }

    // « cloner : URL après le parent proposé ; destination affichée ; Échap annule puis revient »
    #[test]
    fn clone_flow_through_the_form() {
        let mut f = AddProjectForm::new("C:\\Projets".into());
        f.go(Step::Clone);
        f.url = "a/b".into();
        assert_eq!(f.target(), "C:\\Projets\\b");
        let Submit::Clone { id, dest, .. } = f.submit() else { panic!("clone attendu") };
        assert_eq!(dest, "C:\\Projets\\b");
        assert_eq!(f.busy.as_ref().map(|b| b.what.as_str()), Some("Cloning into C:\\Projets\\b…"));
        assert_eq!(f.escape(), Escape::CancelClone(id));
        assert_eq!(f.error.as_deref(), Some("Clone canceled."));
        // La réponse du clone annulé est ignorée.
        assert_eq!(f.finished(Some(id), Ok(dest)), None);
        assert_eq!(f.escape(), Escape::Back);
        assert_eq!(f.step, Step::Start);
        assert_eq!(f.escape(), Escape::Close);
    }

    // « créer : nom vérifié avant l'appel »
    #[test]
    fn create_checks_name() {
        let mut f = AddProjectForm::new("C:\\Projets".into());
        f.go(Step::Create);
        assert_eq!(f.submit(), Submit::Refused);
        assert_eq!(f.error.as_deref(), Some("Enter a project name."));
        f.name = "neuf".into();
        assert_eq!(f.submit(), Submit::Create { path: "C:\\Projets\\neuf".into() });
        assert_eq!(f.finished(None, Ok("C:\\Projets\\neuf".into())), Some("C:\\Projets\\neuf".into()));
    }

    /// Le champ de l'URL, focalisé à l'ouverture du formulaire de clonage, garde sa bordure.
    #[gpui_kit::test]
    fn le_champ_du_dialogue_garde_sa_bordure_au_focus(cx: &mut gpui_kit::TestAppContext) {
        let (window, panel) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |w, cx| cx.new(|cx| AddProjectPanel::new(w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            panel.update(cx, |p, cx| p.go(Step::Clone, w, cx));
            assert!(gpui_kit::Focusable::focus_handle(panel.read(cx).url.read(cx), cx).is_focused(w), "URL focalisée");
            inser_ui::assert_focus_keeps_borders!("ajout de projet", w, cx);
        }).unwrap();
    }
}
