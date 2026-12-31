//! « Publier » (DEV-INS-92) : la fenêtre qui commite, pousse et ouvre la PR d'une session, sous
//! Kernel et sous Bash. L'utilisateur choisit les fichiers, relit la branche, la cible, le titre et
//! la description ; le bouton dit exactement ce qu'il fera et rien ne part avant lui. Elle se ferme
//! à tout moment : le travail commencé continue et son issue est notifiée.
//!
//! L'état et les actions vivent dans [`inser_agents::review::delivery`].

use gpui_kit::base::{FocusTrapElement as _, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::review::delivery::{Deliveries, Delivery, Plan, Pull, Source};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_agents_ui::widgets::settings_ui::{Button, Tone};
use inser_core::git::deliver::{Change, ChangeKind, Private};
use inser_core::forge_format as tr_format;
use inser_core::session_panel::forge::{self, ForgeKind, tr};
use inser_core::session_panel::publication::app::Forge;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_title, focus_ring, focus_ring_on_fill};
use inser_ui::typography::{self, Typography as _};

const WIDTH: f32 = 560.0;
/// Hauteur de la liste des fichiers ; au-delà, elle défile.
const FILES_HEIGHT: f32 = 190.0;
/// Commits déjà faits nommés au plus ; les autres sont comptés.
const COMMITS: usize = 3;

pub struct DeliveryDialog {
    /// Le dossier de la session, ou un seul de ses dossiers supplémentaires.
    source: Source,
    store: Entity<AgentsStore>,
    deliveries: Entity<Deliveries>,
    branch: Entity<InputState>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    /// Le titre est celui d'un commit de plus sur une PR ouverte.
    updates: bool,
    keys: ModalFocus,
    _events: Vec<Subscription>,
}

fn title_hint() -> &'static str {
    tr("What this changes", "Ce que cela change")
}

fn kind_label(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => tr("added", "ajouté"),
        ChangeKind::Modified => tr("modified", "modifié"),
        ChangeKind::Deleted => tr("deleted", "supprimé"),
        ChangeKind::Renamed => tr("renamed", "renommé"),
    }
}

fn private_label(private: Private) -> &'static str {
    match private {
        Private::Name => tr("private file", "fichier privé"),
        Private::Content => tr("may contain a key", "contient peut-être une clé"),
    }
}

/// Pourquoi le fichier n'est pas coché d'avance, s'il ne l'est pas.
fn aside(c: &Change, foreign: bool) -> Option<&'static str> {
    c.private.map(private_label).or_else(|| foreign.then(|| tr("not as the agent left it", "pas tel que l’agent l’a écrit"))).or_else(|| (!c.inside).then(|| tr("outside the session folder", "hors du dossier de la session")))
}

fn visibility_word(visibility: &str) -> &'static str {
    match visibility {
        "private" => tr("private", "privé"),
        "internal" => tr("internal", "interne"),
        _ => tr("public", "public"),
    }
}

/// Ce que devient la PR, en une phrase.
fn pull_text(pull: &Pull, ready: bool) -> Option<String> {
    match pull {
        Pull::Open(r) if ready => Some(tr_format!(
            "Opens a pull request, ready for review, into {} on {} ({}), as {}.",
            "Ouvre une pull request, prête pour la revue, vers {} sur {} ({}), avec le compte {}.",
            r.default,
            r.label(),
            visibility_word(&r.visibility),
            r.account
        )),
        Pull::Open(r) => Some(tr_format!(
            "Opens a draft pull request into {} on {} ({}), as {}.",
            "Ouvre une pull request brouillon vers {} sur {} ({}), avec le compte {}.",
            r.default,
            r.label(),
            visibility_word(&r.visibility),
            r.account
        )),
        Pull::Update(pr) => Some(tr_format!("Adds to {} into {}.", "S’ajoute à {} vers {}.", pr.pr.label(), pr.base_ref)),
        Pull::None(why) => why.clone(),
    }
}

/// Pourquoi une nouvelle branche est demandée, et ce qu'elle change dans le dossier.
fn branch_hint(d: &Delivery) -> String {
    let current = d.outline.as_ref().and_then(|o| o.branch.as_deref());
    let why = match (d.pr().filter(|pr| pr.state != "OPEN"), current) {
        (Some(pr), _) => tr_format!("{} is already closed or merged.", "{} est déjà fermée ou fusionnée.", pr.pr.label()),
        (None, Some(branch)) => tr_format!("{branch} is the default branch: Inser never pushes to it.", "{branch} est la branche par défaut : Inser ne la pousse jamais."),
        (None, None) => tr("This folder is on no branch.", "Ce dossier n’est sur aucune branche.").into(),
    };
    tr_format!("{why} The folder switches to the new branch, your files do not change.", "{why} Le dossier passe sur la nouvelle branche, tes fichiers ne changent pas.")
}

/// Ce que montre le pied : l'étape ou ce qui manque, et le bouton.
struct Foot {
    working: bool,
    finished: bool,
    retry: bool,
    status: Option<SharedString>,
    label: SharedString,
    enabled: bool,
}

impl Foot {
    fn of(d: &Delivery, plan: &Result<Plan, String>, held: Option<String>) -> Self {
        let (working, finished) = (d.work.is_some(), d.receipt.is_some() && d.problem.is_none());
        let status = match (d.work, &held, plan) {
            _ if finished => None,
            // Le refus se lit déjà au-dessus.
            (None, None, _) if d.refused().is_some() => None,
            (Some(work), _, _) => Some(work.label().into()),
            (None, Some(why), _) | (None, None, Err(why)) => Some(why.clone().into()),
            _ => None,
        };
        Self {
            working,
            finished,
            retry: !working && !d.reading && !finished && (d.problem.is_some() || d.outline.is_some()),
            status,
            label: plan.as_ref().map_or(tr("Publish", "Publier"), Plan::label).into(),
            enabled: plan.is_ok() && held.is_none() && !working && !finished,
        }
    }
}

impl DeliveryDialog {
    pub fn new(source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let deliveries = Deliveries::global(cx);
        let branch = cx.new(|cx| InputState::new(window, cx).placeholder(tr("inser/my-change", "inser/mon-changement")));
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(title_hint()));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(3, 8).placeholder(tr("Why, and how it was checked (optional)", "Pourquoi, et comment c’est vérifié (facultatif)"))
        });
        let keys = ModalFocus::new(window, cx);
        let events = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe_in(&deliveries, window, |this, _, window, cx| {
                this.fill(window, cx);
                cx.notify();
            }),
            cx.subscribe(&branch, |this, input, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    let text = input.read(cx).value().to_string();
                    this.edit(cx, |form| form.branch = text);
                }
            }),
            cx.subscribe(&title, |this, input, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    let text = input.read(cx).value().to_string();
                    this.edit(cx, |form| form.title = text);
                }
            }),
            cx.subscribe(&body, |this, input, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    let text = input.read(cx).value().to_string();
                    this.edit(cx, |form| form.body = text);
                }
            }),
        ];
        deliveries.update(cx, |d, cx| d.open(&source, cx));
        let mut this = Self { source, store, deliveries, branch, title, body, updates: false, keys, _events: events };
        this.fill(window, cx);
        this
    }

    fn edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut inser_agents::review::delivery::Form)) {
        let id = self.source.clone();
        self.deliveries.update(cx, |d, cx| d.edit(&id, edit, cx));
    }

    /// Les champs montrent ce que la lecture a proposé, ou ce qui était déjà écrit.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.deliveries.read(cx).get(&self.source).map(|d| d.form.clone()) else { return };
        if *self.branch.read(cx).value() != *form.branch {
            self.branch.update(cx, |i, cx| i.set_value(form.branch, window, cx));
        }
        // Sur une PR ouverte, le titre est celui du commit : un exemple, pas le titre de la PR.
        let updates = self.deliveries.read(cx).get(&self.source).is_some_and(Delivery::updates);
        if self.updates != updates {
            self.updates = updates;
            let hint = if updates { tr("For example: Handle an empty list", "Par exemple : Gère une liste vide") } else { title_hint() };
            self.title.update(cx, |i, cx| i.set_placeholder(hint, window, cx));
        }
        if *self.title.read(cx).value() != *form.title {
            self.title.update(cx, |i, cx| i.set_value(form.title, window, cx));
        }
        if *self.body.read(cx).value() != *form.body {
            self.body.update(cx, |i, cx| i.set_value(form.body, window, cx));
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.close_delivery(cx));
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
            cx.stop_propagation();
            self.close(cx);
        }
    }

    /// Une action sur la publication de ce dossier.
    fn act(&self, f: impl Fn(&mut Deliveries, &Source, &mut Context<Deliveries>) + 'static) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let (deliveries, id) = (self.deliveries.clone(), self.source.clone());
        move |_, _, cx| deliveries.update(cx, |d, cx| f(d, &id, cx))
    }

    fn file(&self, i: usize, c: &Change, d: &Delivery, enabled: bool, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let on = d.is_chosen(&c.path);
        let name: SharedString = match &c.from {
            Some(from) => format!("{from} → {}", c.path).into(),
            None => c.path.clone().into(),
        };
        let aside = aside(c, d.is_foreign(c));
        let label = match aside {
            Some(aside) => format!("{name}, {}, {aside}", kind_label(c.kind)),
            None => format!("{name}, {}", kind_label(c.kind)),
        };
        let path = c.path.clone();
        gpui_kit::base::Button::new(("delivery-file", i))
            .accessibility_label(SharedString::from(label))
            .role(gpui_kit::Role::CheckBox)
            .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
            .disabled(!enabled)
            .focus_visible(move |d| d.bg(t.raised).shadow(vec![focus_ring(t.fg_soft)]))
            .flex()
            .flex_none()
            .items_center()
            .justify_start()
            .gap(px(9.0))
            .min_h(px(28.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .text_role(typography::MENU_ITEM, cx)
            .when(enabled, |d| d.cursor_pointer().hover(move |d| d.bg(t.chrome_hover)))
            .on_click(self.act(move |d, id, cx| d.toggle(id, &path, cx)))
            .child(
                div()
                    .size(px(14.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .border_1()
                    .when(!on, |d| d.border_color(t.fg_faint))
                    .when(on, |d| d.bg(t.fg).border_color(t.fg).text_color(t.raised).child(Icon::new(Lucide::Check).with_size(px(11.0)))),
            )
            .child(div().min_w_0().flex_1().truncate().text_color(if on { t.fg } else { t.fg_soft }).child(name))
            .when_some(aside, |d, aside| d.child(div().flex_none().text_role(typography::CAPTION, cx).text_color(t.diag_warning).child(aside)))
            .child(
                div()
                    .flex_none()
                    .text_role(typography::CAPTION, cx)
                    .text_color(match c.kind {
                        ChangeKind::Added => t.git_added,
                        ChangeKind::Deleted => t.git_deleted,
                        _ => t.fg_muted,
                    })
                    .child(kind_label(c.kind)),
            )
            .into_any_element()
    }

    fn caption(&self, text: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
        div().text_role(typography::CAPTION, cx).text_color(cx.tokens().fg_muted).child(text.into())
    }

    fn frame(&self, cx: &App) -> gpui_kit::Div {
        let t = *cx.tokens();
        div().px(px(10.0)).rounded(px(6.0)).bg(t.fills().field).border_1().border_color(t.hairline).text_color(t.fg)
    }

    fn form(&self, d: &Delivery, cx: &App) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let Some(o) = &d.outline else {
            return if d.reading { vec![self.note("delivery-reading", tr("Reading the folder…", "Lecture du dossier…"), cx)] } else { Vec::new() };
        };
        let enabled = d.work.is_none() && !d.reading;
        let needs_branch = d.needs_branch();
        let mut rows = Vec::new();
        // La branche et sa cible, toujours visibles.
        let into = match d.target().filter(|_| o.remote.is_some()) {
            Some(target) => tr_format!("into {target}", "vers {target}"),
            None => String::new(),
        };
        rows.push(if needs_branch {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(self.caption(tr("New branch", "Nouvelle branche"), cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            self.frame(cx).flex_1().min_w_0().h(px(30.0)).flex().items_center().child(
                                inser_ui::field::bare_input(&self.branch, typography::INPUT, cx).aria_label(tr("New branch", "Nouvelle branche")).w_full(),
                            ),
                        )
                        .child(self.caption(into, cx).flex_none()),
                )
                .child(self.caption(branch_hint(d), cx))
                .into_any_element()
        } else {
            let branch = o.branch.clone().unwrap_or_default();
            let label: SharedString = tr_format!("Branch {branch} {into}", "Branche {branch} {into}").trim().to_string().into();
            div()
                .id("delivery-branch")
                .role(gpui_kit::Role::Label)
                .aria_label(label)
                .test_support()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_role(typography::ROW_TITLE, cx)
                .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::GitBranch).with_size(px(14.0))))
                .child(div().min_w_0().truncate().text_color(t.fg).child(branch))
                .child(self.caption(into, cx).flex_none())
                .into_any_element()
        });
        // Titre et description servent au commit et à la PR ; inutiles pour un simple push.
        if d.writes_text() {
            let (title, body) = if d.updates() {
                (tr("Commit title", "Titre du commit"), tr("Commit description", "Description du commit"))
            } else {
                (tr("Title", "Titre"), tr("Description", "Description"))
            };
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(self.caption(title, cx))
                    .child(
                        self.frame(cx).h(px(30.0)).flex().items_center().child(
                            inser_ui::field::bare_input(&self.title, typography::INPUT, cx).aria_label(title).w_full(),
                        ),
                    )
                    .into_any_element(),
            );
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(self.caption(body, cx))
                    .child(self.frame(cx).py(px(6.0)).child(inser_ui::field::flush_textarea(
                        Textarea::new(&self.body).appearance(false).aria_label(body),
                        typography::INPUT,
                        cx,
                    )))
                    .into_any_element(),
            );
        }
        if !o.changes.is_empty() {
            let (chosen, total) = (d.chosen(), o.changes.len());
            let all = o.changes.iter().filter(|c| c.private.is_none()).all(|c| d.is_chosen(&c.path));
            let files: Vec<AnyElement> = o.changes.iter().enumerate().map(|(i, c)| self.file(i, c, d, enabled, cx)).collect();
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(self.caption(tr_format!("Files to commit · {chosen} of {total}", "Fichiers à committer · {chosen} sur {total}"), cx))
                            .child(
                                Button::new("delivery-all")
                                    .tone(Tone::Ghost)
                                    .label(if all { tr("Clear", "Tout décocher") } else { tr("Select all", "Tout cocher") })
                                    .title(tr("Private files are selected one by one", "Les fichiers privés se cochent un par un"))
                                    .disabled(!enabled)
                                    .on_click(self.act(move |d, id, cx| d.choose_all(id, !all, cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("delivery-files")
                            .role(gpui_kit::Role::ScrollView)
                            .aria_label(tr("Files to commit", "Fichiers à committer"))
                            .test_support()
                            .flex()
                            .flex_col()
                            .max_h(px(FILES_HEIGHT))
                            .overflow_y_scroll()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(t.hairline)
                            .p(px(4.0))
                            .children(files),
                    )
                    .into_any_element(),
            );
        }
        if self.source.root.is_some() && !o.changes.is_empty() {
            rows.push(self.note(
                "delivery-folder",
                tr(
                    "Only files as the agent left them are selected. Each file is committed whole, with any change you had made in it.",
                    "Seuls les fichiers tels que l’agent les a écrits sont cochés. Chaque fichier part en entier, avec tes propres modifications s’il en avait.",
                ),
                cx,
            ));
        }
        if o.skipped > 0 {
            rows.push(self.note(
                "delivery-skipped",
                tr_format!("{} items can’t be committed from here (nested repository or unreadable name).", "{} éléments ne se commitent pas d’ici (dépôt imbriqué ou nom illisible).", o.skipped),
                cx,
            ));
        }
        if o.ahead > 0 {
            let mut names: Vec<String> = o.commits.iter().take(COMMITS).map(|c| format!("{} {}", c.id, c.subject)).collect();
            if o.ahead > names.len() {
                names.push(tr_format!("and {} more", "et {} autres", o.ahead - names.len()));
            }
            rows.push(self.note(
                "delivery-commits",
                tr_format!("Already committed, sent too: {}", "Déjà commités, partent aussi : {}", names.join(" · ")),
                cx,
            ));
        }
        let pull = d.pull();
        if matches!(pull, Some(Pull::Open(_))) {
            rows.push(self.review_choice(d.form.ready, enabled, cx));
        }
        if d.reading_forge {
            rows.push(self.note("delivery-pull", tr("Reading GitHub…", "Lecture de GitHub…"), cx));
        } else if let Some(text) = pull.and_then(|p| pull_text(&p, d.form.ready)) {
            rows.push(self.note("delivery-pull", text, cx));
        }
        rows
    }

    /// L'état de la PR à ouvrir : brouillon, ou prête pour la revue.
    fn review_choice(&self, ready: bool, enabled: bool, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let caption = tr("Open as", "Ouvrir comme");
        let options = [
            (
                "delivery-as-draft",
                false,
                tr("Draft", "Brouillon"),
                tr("Can’t be merged until you mark it as ready for review", "Ne peut pas être fusionnée avant d’être marquée prête pour la revue"),
            ),
            (
                "delivery-as-ready",
                true,
                tr("Ready for review", "Prête pour la revue"),
                tr("GitHub notifies the reviewers as soon as it opens", "GitHub prévient les relecteurs dès l’ouverture"),
            ),
        ];
        let segments = options.map(|(id, value, label, tip)| {
            let on = ready == value;
            gpui_kit::base::Button::new(id)
                .accessibility_label(label)
                .aria_description(tip)
                .role(gpui_kit::Role::RadioButton)
                .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                .disabled(!enabled)
                .focus_visible(move |d| d.bg(t.raised).shadow(vec![focus_ring(t.fg_soft)]))
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip, w, cx))
                .flex_none()
                .h(px(22.0))
                .flex()
                .items_center()
                .px(px(8.0))
                .rounded(px(5.0))
                .text_role(typography::BUTTON_SM, cx)
                .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
                .when(!on, |d| d.text_color(t.fg_muted))
                .when(enabled, |d| d.cursor_pointer().hover(move |d| d.text_color(t.fg)))
                .on_click(self.act(move |d, id, cx| d.edit(id, |form| form.ready = value, cx)))
                .child(label)
        });
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(self.caption(caption, cx).flex_none())
            .child(
                div()
                    .id("delivery-review-choice")
                    .role(gpui_kit::Role::RadioGroup)
                    .aria_label(caption)
                    .flex_none()
                    .flex()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(t.fills().field)
                    .children(segments),
            )
            .into_any_element()
    }

    fn note(&self, id: &'static str, text: impl Into<SharedString>, cx: &App) -> AnyElement {
        let text = text.into();
        self.caption(text.clone(), cx).id(id).role(gpui_kit::Role::Label).aria_label(text).test_support().into_any_element()
    }

    fn receipt(&self, d: &Delivery, cx: &App) -> Option<AnyElement> {
        let t = *cx.tokens();
        let r = d.receipt.as_ref()?;
        let text: SharedString = r.text().into();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .id("delivery-done")
                        .role(gpui_kit::Role::Status)
                        .aria_label(text.clone())
                        .test_support()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .text_role(typography::ROW_TITLE, cx)
                        .text_color(t.fg)
                        .child(div().flex_none().mt(px(2.0)).text_color(t.git_added).child(Icon::new(Lucide::Check).with_size(px(14.0))))
                        .child(div().min_w_0().child(text)),
                )
                .when_some(r.pr.as_ref().map(|pr| pr.url.clone()), |el, url| {
                    let copied = url.clone();
                    el.child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                Button::new("delivery-open-pr")
                                    .track_focus(self.keys.main())
                                    .icon(Lucide::ExternalLink)
                                    .label(tr("Open on GitHub", "Ouvrir sur GitHub"))
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                            .child(
                                Button::new("delivery-copy-pr")
                                    .tone(Tone::Ghost)
                                    .icon(Lucide::Copy)
                                    .label(tr("Copy link", "Copier le lien"))
                                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    fn problem(&self, d: &Delivery, cx: &App) -> Option<AnyElement> {
        let t = *cx.tokens();
        let p = d.problem.as_ref()?;
        let text: SharedString = p.text.clone().into();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .id("delivery-problem")
                        .role(gpui_kit::Role::Alert)
                        .aria_label(text.clone())
                        .test_support()
                        .text_role(typography::ROW_TITLE, cx)
                        .text_color(t.diag_error)
                        .child(text),
                )
                .when_some(p.detail.clone(), |el, detail| {
                    let detail: SharedString = detail.into();
                    el.child(
                        div()
                            .id("delivery-detail")
                            .role(gpui_kit::Role::Label)
                            .aria_label(detail.clone())
                            .test_support()
                            .max_h(px(140.0))
                            .overflow_y_scroll()
                            .rounded(px(6.0))
                            .bg(t.panel)
                            .border_1()
                            .border_color(t.hairline)
                            .px(px(10.0))
                            .py(px(6.0))
                            .text_role(typography::CODE_INLINE, cx)
                            .text_color(t.fg_muted)
                            .child(detail),
                    )
                })
                .into_any_element(),
        )
    }

    fn foot(&self, f: Foot, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Foot { working, finished, retry, status, label, enabled } = f;
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(t.hairline)
            .child(
                div()
                    .id("delivery-status")
                    .role(gpui_kit::Role::Status)
                    .aria_label(status.clone().unwrap_or_default())
                    .test_support()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_role(typography::CAPTION, cx)
                    .text_color(t.fg_muted)
                    .when(working, |el| el.child(div().flex_none().child(crate::ui::spinning("delivery-spin", Lucide::LoaderCircle, 13.0))))
                    .children(status.map(|s| div().min_w_0().child(s))),
            )
            .when(retry, |el| {
                el.child(
                    Button::new("delivery-reread")
                        .tone(Tone::Ghost)
                        .icon(Lucide::RefreshCw)
                        .title(tr("Read the folder and GitHub again", "Relire le dossier et GitHub"))
                        .on_click(self.act(|d, id, cx| d.open(id, cx))),
                )
            })
            .child(
                Button::new("delivery-close")
                    .track_focus(self.keys.close())
                    .label(if finished || working { tr("Close", "Fermer") } else { tr("Cancel", "Annuler") })
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .when(!finished, |el| {
                el.child(
                    gpui_kit::base::Button::new("delivery-confirm")
                        .disabled(!enabled)
                        .tab_stop(enabled)
                        .focusable(enabled)
                        .when(enabled, |b| b.track_focus(self.keys.main()))
                        .accessibility_label(label.clone())
                        .focus_visible(move |d| d.bg(t.fg).shadow(focus_ring_on_fill(t.accent, t.raised)))
                        .flex_none()
                        .h(px(28.0))
                        .flex()
                        .items_center()
                        .px(px(12.0))
                        .rounded(px(6.0))
                        .text_role(typography::BUTTON_PRIMARY, cx)
                        .when(enabled, |d| d.bg(t.fg).text_color(t.raised).cursor_pointer().hover(move |d| d.opacity(0.88)))
                        .when(!enabled, |d| d.bg(t.fills().field).text_color(t.fg_muted))
                        .on_click(self.act(|d, id, cx| d.confirm(id, cx)))
                        .child(label),
                )
            })
            .into_any_element()
    }
}

impl Render for DeliveryDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let empty = Delivery::default();
        let deliveries = self.deliveries.clone();
        let read = deliveries.read(cx);
        let d = read.get(&self.source).unwrap_or(&empty);
        // Avant la réponse de la forge, celle de la fiche qui a ouvert cette fenêtre.
        if let Some(Forge::Ready { repository, .. }) = &d.forge {
            forge::speak(ForgeKind::of_host(&repository.host));
        }
        let held = read.held(&self.source, cx);
        let plan = d.plan();
        let finished = d.receipt.is_some() && d.problem.is_none();
        let working = d.work.is_some();
        let mut rows = Vec::new();
        rows.extend(self.problem(d, cx));
        if finished {
            rows.extend(self.receipt(d, cx));
        } else {
            rows.extend(self.form(d, cx));
        }
        let foot = Foot::of(d, &plan, held);
        let foot = self.foot(foot, cx);
        self.keys.show((working, finished), window, cx);
        let title: SharedString = match self.source.name(cx) {
            Some(name) => tr_format!("Publish · {name}", "Publier · {name}").into(),
            None => tr("Publish", "Publier").into(),
        };
        let height = f32::from(window.viewport_size().height);
        crate::view::beside_nav(div(), WIDTH, window, cx)
            .id("delivery-overlay")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .child(
                dialog(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::CloudUpload).with_size(px(15.0))))
                        .child(dialog_title(title.clone(), cx).id("delivery-heading").role(gpui_kit::Role::Heading).aria_label(title.clone())),
                    div()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .child(
                            div()
                                .id("delivery-body-scroll")
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                .px(px(16.0))
                                .py(px(12.0))
                                .children(rows),
                        )
                        .child(foot),
                    cx,
                )
                .id("delivery-card")
                .role(gpui_kit::Role::Dialog)
                .aria_label(title)
                .test_support()
                .w(px(WIDTH))
                .max_w_full()
                .max_h(px((height - 48.0).max(240.0)))
                .mx(px(16.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(Self::on_key))
                .focus_trap("delivery-card", self.keys.card()),
            )
    }
}

#[cfg(test)]
mod tests;
