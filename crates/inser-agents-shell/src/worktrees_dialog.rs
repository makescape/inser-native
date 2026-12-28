//! La fenêtre de `/wt`, comme `/worktrees` d'OpenCode : les copies de travail du dépôt, en choisir
//! une pour la prochaine session, en annoncer une nouvelle par son nom, en retirer une. Le nouveau
//! worktree n'est créé qu'à l'envoi ; un retrait qui perdrait du travail le montre d'abord.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use gpui_kit::base::TestSupportExt as _;
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::mentions::normalize;
use inser_agents::derive::{repo_name, shown_project};
use inser_agents::harness::{TaskState, TaskView};
use inser_agents::store::{AgentsStore, WorktreesTarget, home_of};
use inser_agents::toasts::{ToastOptions, Tone as ToastTone, toast};
use inser_agents_ui::widgets::settings_ui::{Button, Tone};
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_core::git::worktrees::{self, Listing, Removal, Worktree};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::core::CoreHandle;
use inser_ui::primitives::{Lucide, dialog, dialog_title};
use inser_ui::typography::{self, Typography as _};

mod kept;

/// Fichiers nommés avant de supprimer ; le reste est compté.
const FILES: usize = 8;
/// Mots du message repris pour le nom proposé.
const NAME_WORDS: usize = 4;

enum Read {
    Loading,
    Failed(String),
    Ready(Listing),
}

/// Un worktree dont le retrait perdrait du travail : la seconde demande dit quoi.
struct Unfinished {
    path: String,
    name: String,
    files: Vec<String>,
    commits: usize,
    /// Ce que « Supprimer quand même » approuve : ce travail-là.
    seen: String,
}

pub struct WorktreesDialog {
    target: WorktreesTarget,
    store: Entity<AgentsStore>,
    read: Read,
    agent_copies: bool,
    inventory: Option<kept::Inventory>,
    name: Entity<InputState>,
    /// Le nom donné à un champ vide.
    suggested: String,
    /// La ligne atteinte au clavier ; `None` : le champ du nom.
    active: Option<usize>,
    /// Le worktree en cours de retrait.
    removing: Option<String>,
    unfinished: Option<Unfinished>,
    error: Option<String>,
    _keys: ModalFocus,
    keep_focus: FocusHandle,
    /// La carte, tant que le champ du nom n'est pas affiché : Échap la ferme.
    card_focus: FocusHandle,
    /// Le compositeur d'où vient `/wt` : la fermeture lui rend le clavier.
    previous: Option<FocusHandle>,
    scroll: ScrollHandle,
    _events: Subscription,
}

/// Le nom proposé : les premiers mots du message en cours, sinon « essai ».
pub fn suggested_name(text: &str) -> String {
    let words: Vec<String> = text.split_whitespace().filter_map(|w| worktrees::slug(&normalize(w))).take(NAME_WORDS).collect();
    worktrees::slug(&words.join("-")).unwrap_or_else(|| tr("try", "essai").into())
}

/// Ce que le retrait perdrait : des fichiers, des commits sans branche, ou les deux.
fn what_is_lost(files: usize, commits: usize) -> String {
    let files = match files {
        0 => None,
        1 => Some(tr("1 file isn’t committed and will be lost.", "1 fichier n'est pas commité : il sera perdu.").to_string()),
        n => Some(tr_format!("{n} files aren’t committed and will be lost.", "{n} fichiers ne sont pas commités : ils seront perdus.")),
    };
    let commits = match commits {
        0 => None,
        1 => Some(tr("1 commit is on no branch and will be lost.", "1 commit n'est sur aucune branche : il sera perdu.").to_string()),
        n => Some(tr_format!("{n} commits are on no branch and will be lost.", "{n} commits ne sont sur aucune branche : ils seront perdus.")),
    };
    [files, commits].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

impl WorktreesDialog {
    pub fn new(target: WorktreesTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let text = target.slot.map(|slot| DraftsStore::global(cx).read(cx).draft(slot.key()).text).unwrap_or_default();
        let suggested = suggested_name(&text);
        let staged = target.slot.and_then(|slot| store.read(cx).staged_worktree(slot).cloned());
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(suggested.clone());
            input.set_value(staged.unwrap_or_default(), window, cx);
            input
        });
        let previous = window.focused(cx);
        let keys = ModalFocus::new(window, cx);
        let events = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                this.active = None;
                this.error = None;
                cx.notify();
            }
        });
        let mut this = Self {
            target,
            store,
            read: Read::Loading,
            agent_copies: false,
            inventory: None,
            name,
            suggested,
            active: None,
            removing: None,
            unfinished: None,
            error: None,
            keep_focus: keys.close().clone(),
            card_focus: keys.card().clone(),
            _keys: keys,
            previous,
            scroll: ScrollHandle::new(),
            _events: events,
        };
        this.load(window, cx);
        this
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.has_global::<CoreHandle>() {
            self.read = Read::Failed(tr("Git is unavailable here.", "Git est indisponible ici.").into());
            return;
        }
        let folder = self.target.folder.clone();
        let read = inser_ui::core::run(cx, |_| async move { worktrees::list(&folder).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            this.update_in(cx, |this, window, cx| {
                let first = !matches!(this.read, Read::Ready(_));
                this.read = match result {
                    Ok(mut listing) => {
                        let s = this.store.read(cx);
                        // Le harness gère aussi les copies conservées après suppression.
                        let count = listing.entries.len();
                        listing.entries.retain(|w| w.main || !s.session_copy(&repo_name(&w.path)));
                        this.agent_copies = count != listing.entries.len();
                        Read::Ready(listing)
                    }
                    Err(e) => Read::Failed(e),
                };
                match this.read {
                    Read::Ready(_) if first => window.focus(&this.name.focus_handle(cx), cx),
                    Read::Failed(_) => window.focus(&this.card_focus, cx),
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn give_back(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = &self.previous {
            window.focus(previous, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.give_back(window, cx);
        self.store.update(cx, |s, cx| s.close_worktrees(cx));
    }

    /// Revoir le rattachement au moment de la décision, y compris au second clic
    /// d'un retrait. Une ancienne ligne ne donne jamais droit à sa remplaçante.
    fn available(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let s = self.store.read(cx);
        if !s.bash_paths_remote() && !s.session_copy(&repo_name(path)) {
            return true;
        }
        self.active = None;
        self.unfinished = None;
        self.error = Some(tr(
            "The harness manages this copy. Choose another worktree.",
            "Le harness gère cette copie. Choisis un autre worktree.",
        ).into());
        window.focus(&self.name.focus_handle(cx), cx);
        self.load(window, cx);
        cx.notify();
        false
    }

    /// Travailler dans une copie déjà là.
    fn choose(&mut self, index: usize, clicked: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Read::Ready(listing) = &self.read else { return };
        let Some(entry) = listing.entries.get(index) else { return };
        if self.inventory.is_some() || self.removing.is_some() || self.unfinished.is_some() || clicked.is_some_and(|path| path != entry.path) {
            return;
        }
        let folder = entry.folder.clone();
        let path = entry.path.clone();
        if !entry.main && !self.available(&path, window, cx) {
            return;
        }
        self.give_back(window, cx);
        self.store.update(cx, |s, cx| s.work_in(folder, None, cx));
    }

    fn typed_name(&self, cx: &gpui_kit::App) -> Option<String> {
        let typed = self.name.read(cx).value().to_string();
        if typed.trim().is_empty() { Some(self.suggested.clone()) } else { worktrees::slug(&normalize(&typed)) }
    }

    /// Annoncer un nouveau worktree : l'envoi du brouillon le crée.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inventory.is_some() || !matches!(self.read, Read::Ready(_)) {
            return;
        }
        let Some(name) = self.typed_name(cx) else {
            self.error = Some(tr("Give the worktree a name with letters or digits.", "Donne au worktree un nom avec des lettres ou des chiffres.").into());
            cx.notify();
            return;
        };
        if let Some(reason) = worktrees::reserved_copy_reason(&name) {
            self.error = Some(reason.into());
            cx.notify();
            return;
        }
        let folder = self.target.folder.clone();
        self.give_back(window, cx);
        self.store.update(cx, |s, cx| s.work_in(folder, Some(name), cx));
    }

    /// Git finit même si la fenêtre se ferme : les brouillons et l'avis suivent sans elle.
    fn remove(&mut self, path: String, agreed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.inventory.is_some() || self.removing.is_some() || !cx.has_global::<CoreHandle>() {
            return;
        }
        let name = repo_name(&path);
        let Read::Ready(listing) = &self.read else { return };
        if !listing.entries.iter().any(|w| !w.main && w.path == path)
            || self.unfinished.as_ref().map(|u| (&u.path, &u.seen)) != agreed.as_ref().map(|seen| (&path, seen))
        {
            return;
        }
        let root = listing.root.clone();
        if !self.available(&path, window, cx) {
            return;
        }
        let in_use = tr_format!("A session is working in {name}. Stop it first.", "Une session travaille dans {name}. Arrête-la d'abord.");
        let busy = |t: &&TaskView| matches!(t.state, TaskState::Starting | TaskState::Running);
        let s = self.store.read(cx);
        if s.sessions_under(&path).iter().any(busy) {
            self.error = Some(in_use);
            cx.notify();
            return;
        }
        let working: Vec<String> = s.tasks.values().filter(busy).map(|t| t.repo.clone()).collect();
        self.error = None;
        self.removing = Some(path.clone());
        let work = {
            // Depuis le projet : git ne répond plus d'un dossier qu'il vient de retirer.
            let (folder, path) = (root.clone(), path.clone());
            inser_ui::core::run(cx, |_| async move { worktrees::remove(&folder, &path, agreed.as_deref(), &working).await })
        };
        let store = self.store.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            if let Ok(Removal::Done { kept }) = &result {
                let text = match kept {
                    Some(branch) => tr_format!("Worktree {name} removed. Its branch {branch} stays.", "Worktree {name} supprimé. Sa branche {branch} reste."),
                    None => tr_format!("Worktree {name} removed.", "Worktree {name} supprimé."),
                };
                store.update(cx, |s, cx| {
                    s.leave_worktree(&path, &root, cx);
                    toast(cx, text, ToastTone::Success, ToastOptions::default());
                });
            }
            let refused = match &result {
                Err(e) => Some(e.clone()),
                Ok(Removal::InUse) => Some(in_use),
                Ok(Removal::Unfinished { files, commits, .. }) => Some(what_is_lost(files.len(), *commits)),
                Ok(Removal::Done { .. }) => None,
            };
            let kept = tr_format!("Worktree {name} was not removed.", "Worktree {name} n'est pas supprimé.");
            let told = refused.clone();
            let open = this.update_in(cx, |this, window, cx| {
                this.removing = None;
                match result {
                    Ok(Removal::Unfinished { files, commits, seen }) => {
                        this.unfinished = Some(Unfinished { path, name, files, commits, seen });
                        window.focus(&this.keep_focus, cx);
                    }
                    Ok(Removal::Done { .. }) => {
                        if let Some(home) = home_of(&this.target.folder, &path, &root) {
                            this.target.folder = home;
                        }
                        (this.unfinished, this.active) = (None, None);
                        window.focus(&this.name.focus_handle(cx), cx);
                        this.load(window, cx);
                    }
                    Err(_) | Ok(Removal::InUse) => this.error = refused,
                }
                cx.notify();
            });
            if open.is_err() && let Some(why) = told {
                store.update(cx, |_, cx| toast(cx, format!("{kept} {why}"), ToastTone::Warning, ToastOptions::default()));
            }
        })
        .detach();
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unfinished = None;
        self.inventory = None;
        window.focus(&self.name.focus_handle(cx), cx);
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        if self.unfinished.is_some() || self.inventory.is_some() {
            if key == "escape" {
                cx.stop_propagation();
                self.back(window, cx);
            }
            return;
        }
        let count = match &self.read {
            Read::Ready(listing) => listing.entries.len(),
            _ => 0,
        };
        match key {
            "escape" => self.close(window, cx),
            "down" if count > 0 => self.active = Some(self.active.map_or(0, |i| (i + 1).min(count - 1))),
            "up" => self.active = self.active.and_then(|i| i.checked_sub(1)),
            "enter" => match self.active {
                Some(i) => self.choose(i, None, window, cx),
                None => self.create(window, cx),
            },
            _ => return,
        }
        if let Some(i) = self.active {
            self.scroll.scroll_to_item(i);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, i: usize, entry: &Worktree, listing: &Listing, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = if entry.main { shown_project(&repo_name(&entry.path)) } else { repo_name(&entry.path) };
        let current = entry.path == listing.current;
        let branch = entry.branch.clone().unwrap_or_else(|| tr_format!("no branch · {}", "sans branche · {}", entry.head));
        let sessions = if entry.main { 0 } else { self.store.read(cx).sessions_under(&entry.path).len() };
        let mut detail = branch;
        if sessions > 0 {
            detail.push_str(&if sessions == 1 { tr(" · 1 session", " · 1 session").to_string() } else { format!(" · {sessions} sessions") });
        }
        let removing = self.removing.as_deref() == Some(entry.path.as_str());
        let active = self.active == Some(i);
        let label: SharedString = if current {
            tr_format!("{name}, current, {detail}", "{name}, actuel, {detail}").into()
        } else {
            format!("{name}, {detail}").into()
        };
        let path = entry.path.clone();
        div()
            .id(("worktree", i))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .group("worktree")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .when(active, |d| d.bg(t.chrome_hover))
            .hover(move |s| s.bg(t.chrome_hover))
            .on_click(cx.listener({
                let path = path.clone();
                move |this, _, w, cx| this.choose(i, Some(&path), w, cx)
            }))
            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(if entry.main { Lucide::Folder } else { Lucide::GitBranch }).with_size(px(15.0))))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(name.clone()))
                    .child(div().truncate().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(if removing { tr("Removing…", "Suppression…").into() } else { detail })),
            )
            .when(current, |d| {
                d.child(div().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_faint).child(tr("Current", "Actuel")))
            })
            .when(!entry.main, |d| {
                d.child(
                    Button::new(("worktree-remove", i))
                        .tone(Tone::Ghost)
                        .icon(Lucide::Trash)
                        .name(tr_format!("Remove worktree {name}", "Supprimer le worktree {name}"))
                        .disabled(self.removing.is_some())
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.remove(path.clone(), None, w, cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn list_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let note = |text: String, color| div().px(px(16.0)).py(px(14.0)).text_role(typography::ROW_TITLE, cx).text_color(color).child(text);
        match &self.read {
            Read::Loading => note(tr("Reading worktrees…", "Lecture des worktrees…").into(), t.fg_muted).into_any_element(),
            Read::Failed(e) => note(e.clone(), t.fg_soft).id("worktrees-unavailable").test_support().role(gpui_kit::Role::Label).aria_label(e.clone()).into_any_element(),
            Read::Ready(listing) => {
                let rows: Vec<AnyElement> = listing.entries.iter().enumerate().map(|(i, w)| self.row(i, w, listing, cx)).collect();
                let name = self.typed_name(cx);
                let from = listing.entries.iter().find(|w| w.path == listing.current).and_then(|w| w.branch.clone()).unwrap_or_else(|| "HEAD".into());
                let hint = match &name {
                    Some(name) => tr_format!(
                        "Branch wt/{name}, from the last commit of {from}. Uncommitted changes stay where they are.",
                        "Branche wt/{name}, depuis le dernier commit de {from}. Les modifications en cours restent où elles sont."
                    ),
                    None => tr("Use letters or digits.", "Utilise des lettres ou des chiffres.").into(),
                };
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(
                        div()
                            .px(px(12.0))
                            .pt(px(12.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(30.0))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.0))
                                    .bg(t.fills().field)
                                    .px(px(10.0))
                                    .border_1()
                                    .border_color(t.hairline)
                                    .child(
                                        inser_ui::field::bare_input(&self.name, typography::INPUT, cx)
                                            .aria_label(tr("Name of the new worktree", "Nom du nouveau worktree"))
                                            .w_full(),
                                    ),
                            )
                            .child(
                                Button::new("worktree-create")
                                    .tone(Tone::Raised)
                                    .icon(Lucide::Plus)
                                    .label(tr("New worktree", "Nouveau worktree"))
                                    .disabled(name.is_none())
                                    .on_click(cx.listener(|this, _, w, cx| this.create(w, cx))),
                            ),
                    )
                    .child(div().px(px(16.0)).pt(px(6.0)).pb(px(8.0)).text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(hint))
                    .when(self.agent_copies, |d| {
                        let text = tr(
                            "Kernel and Bash manage session and sub-agent worktrees separately.",
                            "Kernel et Bash gèrent séparément les copies de sessions et de sous-agents.",
                        );
                        d.child(div().id("worktrees-agent-copies").test_support().role(gpui_kit::Role::Label)
                            .aria_label(text).px(px(16.0)).pb(px(8.0)).text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(text))
                    })
                    .when_some(self.store.read(cx).kept_inventory_connection(), |d, connection| {
                        let project = listing.root.clone();
                        d.child(div().flex().px(px(12.0)).pb(px(8.0)).child(
                            Button::new("worktrees-kept")
                                .label(tr("Find kept copies", "Retrouver les copies conservées"))
                                .disabled(self.removing.is_some())
                                .on_click(cx.listener(move |this, _, w, cx| this.show_kept(&project, &connection, w, cx))),
                        ))
                    })
                    .child(
                        div()
                            .id("worktrees-list")
                            .test_support()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .max_h(px(320.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .border_t_1()
                            .border_color(t.hairline)
                            .p(px(4.0))
                            .children(rows),
                    )
                    .into_any_element()
            }
        }
    }

    fn unfinished_body(&self, lost: &Unfinished, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let mut lines: Vec<String> = lost.files.iter().take(FILES).cloned().collect();
        if lost.files.len() > FILES {
            let more = lost.files.len() - FILES;
            lines.push(tr_format!("and {more} more", "et {more} autres"));
        }
        let what = what_is_lost(lost.files.len(), lost.commits);
        let (path, seen) = (lost.path.clone(), lost.seen.clone());
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .text_role(typography::ROW_TITLE, cx)
                    .text_color(t.fg_soft)
                    .child(div().id("worktree-unfinished").test_support().role(gpui_kit::Role::Label).aria_label(what.clone()).child(what))
                    .when(!lines.is_empty(), |d| {
                        d.child(
                            div()
                                .rounded(px(6.0))
                                .bg(t.panel)
                                .border_1()
                                .border_color(t.hairline)
                                .px(px(10.0))
                                .py(px(6.0))
                                .text_role(typography::CODE_INLINE, cx)
                                .text_color(t.fg_muted)
                                .children(lines.into_iter().map(|line| div().truncate().child(line))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(t.hairline)
                    .child(
                        Button::new("worktree-keep")
                            .track_focus(&self.keep_focus)
                            .label(tr("Keep", "Garder"))
                            .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
                    )
                    .child(
                        Button::new("worktree-discard")
                            .tone(Tone::Danger)
                            .label(tr("Remove anyway", "Supprimer quand même"))
                            .disabled(self.removing.is_some())
                            .on_click(cx.listener(move |this, _, w, cx| this.remove(path.clone(), Some(seen.clone()), w, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for WorktreesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let title = match &self.unfinished {
            Some(lost) => tr_format!("Remove {}?", "Supprimer {} ?", lost.name),
            None if self.inventory.is_some() => tr("Copies kept by Bash", "Copies conservées par Bash").into(),
            None => "Worktrees".to_string(),
        };
        let body = match (&self.unfinished, &self.inventory) {
            (Some(lost), _) => self.unfinished_body(lost, cx),
            (_, Some(view)) => self.kept_body(view, cx),
            _ => self.list_body(cx),
        };
        crate::view::beside_nav(div(), 520.0, window, cx)
            .id("worktrees-overlay")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(
                dialog(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::GitBranch).with_size(px(15.0))))
                        .child(dialog_title(title.clone(), cx).id("worktrees-title").role(gpui_kit::Role::Heading).aria_label(title)),
                    div().flex().flex_col().min_h_0().child(body).when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .id("worktrees-error")
                                .test_support()
                                .role(gpui_kit::Role::Label)
                                .aria_label(e.clone())
                                .px(px(16.0))
                                .pb(px(12.0))
                                .text_role(typography::CAPTION, cx)
                                .text_color(t.diag_error)
                                .child(e),
                        )
                    }),
                    cx,
                )
                .id("worktrees-card")
                .test_support()
                .track_focus(&self.card_focus)
                .w(px(520.0))
                .max_w_full()
                .mx(px(16.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(Self::on_key)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
