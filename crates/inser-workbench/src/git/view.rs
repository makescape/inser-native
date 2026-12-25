//! Vue Git du panneau latéral, aux mesures du « Source Control » de VS Code : titre et Pull / Push /
//! Actualiser, choix du dépôt, branche, message de commit, sortie, sections de fichiers, états vides.

use std::collections::HashSet;

use gpui_kit::base::{A11yDisabledExt as _, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::searchable_list::{SearchableGroup, SearchableListDelegate, SearchableListItem, SearchableVec};
use gpui_kit::component::IndexPath;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::git::FileStatus;
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_SANS;
use inser_ui::typography::{self, Typography as _};
use inser_ui::vscode::{self, Codicon};
use inser_ui::workspace::{FileKey, Folder, WorkspaceHandle};

use super::model::{GitHandle, GitModel, OpenDiscard, mounted_folders};
use super::repos::{
    DiscoveryPhase, GitPhase, Section, branch_label, can_discard, discard_location, discard_prompt, letter_label, letter_of, publish_label,
    publish_question, publish_skipped, row_tone, sync_label,
};
use crate::file_icon::file_icon;
use crate::paths::split_relative;
use crate::search::groups::number;
use crate::ui::{chevron, field_frame, mini_button, mono_message, pill_count, primary_button, small_button};

/// Au-delà, une section n'affiche que le début de sa liste.
const MAX_ROWS: usize = 500;

/// Un dépôt dans la liste déroulante.
#[derive(Clone)]
struct RepoChoice {
    name: SharedString,
    key: FileKey,
}

impl SearchableListItem for RepoChoice {
    type Value = FileKey;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &FileKey {
        &self.key
    }
}

/// Bouton d'un état vide : son libellé et ce qu'il fait sur le modèle.
type NoticeAction = Box<dyn Fn(&mut GitModel, &mut Context<GitModel>)>;

/// Dépôts du sélecteur, groupés par dossier seulement s'il y en a plusieurs (RepoPicker, AC-4.4).
struct RepoList {
    groups: SearchableVec<SearchableGroup<RepoChoice>>,
    grouped: bool,
}

impl RepoList {
    fn new(groups: Vec<SearchableGroup<RepoChoice>>) -> Self {
        let grouped = groups.len() > 1;
        Self { groups: SearchableVec::new(groups), grouped }
    }
}

impl SearchableListDelegate for RepoList {
    type Item = RepoChoice;

    fn sections_count(&self, cx: &App) -> usize {
        self.groups.sections_count(cx)
    }

    #[allow(deprecated)]
    fn section(&self, section: usize) -> Option<AnyElement> {
        if self.grouped { self.groups.section(section) } else { None }
    }

    fn items_count(&self, section: usize) -> usize {
        self.groups.items_count(section)
    }

    fn item(&self, ix: IndexPath) -> Option<&RepoChoice> {
        self.groups.item(ix)
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        RepoChoice: SearchableListItem<Value = V>,
        V: PartialEq,
    {
        self.groups.position(value)
    }

    fn perform_search(&mut self, query: &str, window: &mut Window, cx: &mut App) -> gpui_kit::Task<()> {
        self.groups.perform_search(query, window, cx)
    }
}

/// Nom d'une racine, avec son hôte si elle est distante.
fn folder_title(folder: &Folder) -> String {
    match &folder.remote {
        Some(r) => format!("{} ({})", folder.name, r.alias),
        None => folder.name.clone(),
    }
}

pub struct GitPanel {
    model: Entity<GitModel>,
    message: Entity<TextareaState>,
    message_repo: Option<FileKey>,
    picker: Entity<SelectState<RepoList>>,
    /// Signature des dépôts listés dans le sélecteur.
    picker_repos: Vec<FileKey>,
    collapsed: HashSet<Section>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl GitPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = GitHandle::get(cx);
        let message = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(3, 8).placeholder(tr("Short summary", "Résumé des modifications"))
        });
        let picker = cx.new(|cx| SelectState::new(RepoList::new(Vec::new()), None, window, cx));
        let ws = WorkspaceHandle::get(cx);
        let subscriptions = vec![
            cx.subscribe(&message, |this, input, ev: &InputEvent, cx| {
                if this.message_repo != this.model.read(cx).repo {
                    return;
                }
                match ev {
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        this.model.update(cx, |m, cx| m.set_commit_message(value, cx));
                    }
                    InputEvent::PressEnter { secondary: true, .. } => this.model.update(cx, |m, cx| m.commit(cx)),
                    _ => {}
                }
            }),
            cx.subscribe(&picker, |this, _, ev: &SelectEvent<RepoList>, cx| {
                let SelectEvent::Confirm(Some(key)) = ev else { return };
                let key = key.clone();
                this.model.update(cx, |m, cx| m.select_repo(key, cx));
            }),
            cx.observe_in(&model, window, |this, model, window, cx| {
                this.sync(&model, window, cx);
                cx.notify();
            }),
            cx.observe(&ws, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            model: model.clone(),
            message,
            message_repo: None,
            picker,
            picker_repos: Vec::new(),
            collapsed: HashSet::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.sync(&model, window, cx);
        this
    }

    /// Champ de message et sélecteur suivent le modèle.
    fn sync(&mut self, model: &Entity<GitModel>, window: &mut Window, cx: &mut Context<Self>) {
        let m = model.read(cx);
        let text = m.commit_message.clone();
        let repos: Vec<FileKey> = m.repos.iter().map(|r| r.key()).collect();
        let selected = m.repo.clone();
        // Réinitialiser aussi l'historique Annuler quand deux dépôts ont le même texte.
        if self.message_repo != selected || self.message.read(cx).value().as_ref() != text {
            self.message_repo = selected.clone();
            self.message.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        if repos != self.picker_repos {
            self.picker_repos = repos;
            let mounted = mounted_folders(cx);
            let m = model.read(cx);
            let groups: Vec<SearchableGroup<RepoChoice>> = mounted
                .iter()
                .filter_map(|f| {
                    let list: Vec<RepoChoice> = m
                        .repos
                        .iter()
                        .filter(|r| r.folder_id == f.id)
                        .map(|r| RepoChoice { name: r.name.clone().into(), key: r.key() })
                        .collect();
                    (!list.is_empty()).then(|| SearchableGroup::new(folder_title(f)).items(list))
                })
                .collect();
            self.picker.update(cx, |s, cx| s.set_items(RepoList::new(groups), window, cx));
        }
        if let Some(key) = selected {
            self.picker.update(cx, |s, cx| s.set_selected_value(&key, window, cx));
        }
    }

    /// Focus au champ de message (commande « Git : valider » sans message).
    pub fn focus_message(&self, window: &mut Window, cx: &mut App) {
        self.message.update(cx, |s, cx| s.focus(window, cx));
    }

    fn notice(
        &self,
        title: Option<&'static str>,
        body: AnyElement,
        action: Option<(&'static str, NoticeAction)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        let model = self.model.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(12.0))
            .pt(px(16.0))
            .child(
                div()
                    .when_some(title, |d, title| {
                        d.child(
                            div()
                                .id("git-notice-title")
                                .role(gpui_kit::Role::Heading)
                                .aria_label(title)
                                .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                                .text_color(t.fg)
                                .child(title),
                        )
                    })
                    .child(div().when(title.is_some(), |d| d.mt(px(4.0))).line_height(typography::scaled(typography::leading::ROW_PX, cx)).text_color(t.fg_muted).child(body)),
            )
            .when_some(action, |d, (label, run)| {
                d.child(
                    primary_button(ElementId::Name(format!("git-notice-{label}").into()), true, cx)
                        .aria_label(label)
                        .child(label)
                        .on_click(move |_, _, cx| model.update(cx, |m, cx| run(m, cx))),
                )
            })
            .into_any_element()
    }

    /// Racines sans dépôt, chacune avec « Initialiser ».
    fn without_repo(&self, folders: Vec<Folder>, cx: &mut Context<Self>) -> Option<AnyElement> {
        if folders.is_empty() {
            return None;
        }
        let t = *cx.tokens();
        Some(
            div()
                .mt(px(12.0))
                .border_t_1()
                .border_color(t.divider)
                .px(px(6.0))
                .pt(px(8.0))
                .pb(px(8.0))
                .child(
                    div()
                        .id("git-norepo-title")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(tr("Folders without a repository", "Dossiers sans dépôt"))
                        .px(px(6.0))
                        .pb(px(4.0))
                        .text_role(typography::SECTION_HEADER, cx)
                        .text_color(t.fg_muted)
                        .child(tr("Folders without a repository", "Dossiers sans dépôt")),
                )
                .children(folders.into_iter().map(|folder| {
                    let model = self.model.clone();
                    let id = folder.id;
                    let path: SharedString = folder.root.path.clone().into();
                    div()
                        .id(ElementId::Name(format!("git-norepo-{id}").into()))
                        // Ligne nommée : situe son bouton « Initialiser » parmi ceux des autres dossiers.
                        .role(gpui_kit::Role::ListItem)
                        .aria_label(folder_title(&folder))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(26.0))
                        .pl(px(6.0))
                        .pr(px(4.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(t.panel_hover))
                        .child(
                            div()
                                .id(ElementId::Name(format!("git-norepo-name-{id}").into()))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(t.fg)
                                .child(folder_title(&folder))
                                .tooltip(move |window, cx| inser_ui::primitives::tooltip(path.clone(), window, cx)),
                        )
                        .child(
                            mini_button(ElementId::Name(format!("git-init-{id}").into()), 22.0, true, cx)
                                .aria_label(tr("Initialize", "Initialiser"))
                                .child(tr("Initialize", "Initialiser"))
                                .on_click(move |_, _, cx| {
                                    model.update(cx, |m, cx| {
                                        m.init_repo(Some(id), cx);
                                    })
                                }),
                        )
                }))
                .into_any_element(),
        )
    }

    fn repo_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.model.read(cx).repos.len() < 2 {
            return None;
        }
        Some(
            div()
                .flex_none()
                .px(px(8.0))
                .pt(px(10.0))
                .child(Select::new(&self.picker).small().placeholder(tr("Choose a repository", "Choisir un dépôt")).accessibility_label(tr("Repository", "Dépôt")))
                .into_any_element(),
        )
    }

    /// Le titre de la vue ; les actions du dépôt n'y sont qu'avec un état lu.
    fn title(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = self.model.read(cx);
        let (ready, busy) = (m.status.is_some(), m.busy.is_some());
        let (pull, push, refresh) = (self.model.clone(), self.model.clone(), self.model.clone());
        vscode::view_title("git-title", tr("Source Control", "Contrôle de code source"), cx)
            .when(ready, |d| {
                d.child(
                    vscode::action("git-pull", Codicon::RepoPull, tr("Pull", "Tirer (pull)"))
                        .disabled(busy)
                        .on_click(move |_, _, cx| pull.update(cx, |m, cx| m.pull(cx))),
                )
                .child(
                    vscode::action("git-push", Codicon::RepoPush, tr("Push", "Pousser (push)"))
                        .disabled(busy)
                        .on_click(move |_, _, cx| push.update(cx, |m, cx| m.push(cx))),
                )
                .child(
                    vscode::action("git-refresh", Codicon::Refresh, tr("Refresh", "Actualiser"))
                        .on_click(move |_, _, cx| refresh.update(cx, |m, cx| m.refresh(None, cx))),
                )
            })
            .into_any_element()
    }

    fn branch_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let m = self.model.read(cx);
        let branch = m.status.as_ref()?.branch.clone();
        let label = branch_label(&branch);
        let title: SharedString = match &branch.upstream {
            Some(u) => format!("{label} → {u}").into(),
            None => label.clone().into(),
        };
        let sync = sync_label(&branch);
        let sync_title: SharedString =
            tr_format!("{} ahead, {} behind", "{} commit(s) à pousser, {} à tirer", branch.ahead, branch.behind).into();
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .h(px(vscode::ROW))
                .px(px(12.0))
                .child(Icon::from(Codicon::GitBranch).with_size(px(16.0)).text_color(t.fg_muted).flex_none())
                .child(
                    div()
                        .id("git-branch")
                        .test_support()
                        .role(gpui_kit::Role::Label)
                        .aria_label(label.clone())
                        .min_w_0()
                        .truncate()
                        .text_color(t.fg)
                        .child(label)
                        .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx)),
                )
                .when(!sync.is_empty(), |d| {
                    d.child(
                        div()
                            .id("git-sync")
                            .role(gpui_kit::Role::Label)
                            .aria_label(sync.clone())
                            .flex_none()
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .tabular_nums()
                            .text_color(t.fg_muted)
                            .child(sync)
                            .tooltip(move |window, cx| inser_ui::primitives::tooltip(sync_title.clone(), window, cx)),
                    )
                })
                .into_any_element(),
        )
    }

    fn commit_box(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let m = self.model.read(cx);
        let staged = m.groups.staged.len();
        let submission = m.submission();
        let ready = submission.is_some();
        let hint = m.commit_hint();
        let heading = tr("Commit message", "Message de commit");
        let length = super::model::commit::subject_length(&m.commit_message);
        let count = if length == 1 {
            tr("1 character in the subject", "1 caractère dans le titre").to_string()
        } else {
            tr_format!("{length} characters in the subject", "{length} caractères dans le titre")
        };
        let unit = if length == 1 { tr("char", "car.") } else { tr("chars", "car.") };
        let short_count = format!("{} {unit}", number(length));
        let label = if m.committing_here() {
            tr("Committing…", "Validation…").to_string()
        } else if staged > 0 {
            tr_format!("Commit {staged} file{}", "Valider {staged} fichier{}", if staged > 1 { "s" } else { "" })
        } else {
            tr("Commit", "Valider").to_string()
        };
        let description: SharedString = if ready {
            let branch = m.status.as_ref().map(|s| branch_label(&s.branch)).unwrap_or_default();
            tr_format!("Commit only staged changes on “{branch}”.", "Valider uniquement les modifications indexées sur « {branch} ».").into()
        } else {
            hint.into()
        };
        let hint_id = if m.discard_preparing() { "git-discard-preparing" } else if m.busy.is_some() { "git-busy" } else { "git-commit-hint" };
        let model = self.model.clone();
        let focused = self.message.focus_handle(cx).is_focused(window);
        let fill_fg = cx.workbench().button_fg;
        let input = Textarea::new(&self.message).appearance(false).accessibility_id("git-commit-message").aria_label(heading);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.))
            .px(px(12.))
            .pt(px(6.))
            .pb(px(10.))
            .child(
                div()
                    .flex().items_center().justify_between().gap(px(4.)).px(px(2.))
                    .text_role(typography::SECTION_HEADER, cx)
                    .text_color(t.fg_muted)
                    .child(div().min_w_0().truncate().child(heading))
                    .when(length > 0, |d| d.child(
                        div().id("git-subject-count").test_support().role(gpui_kit::Role::Label)
                            .aria_label(count.clone()).flex_none().tabular_nums().text_role(typography::CAPTION, cx)
                            .child(short_count)
                            .tooltip(move |window, cx| inser_ui::primitives::tooltip(count.clone(), window, cx))
                    )),
            )
            .child(
                field_frame(cx)
                    .items_start().min_h(px(60.)).px(px(8.)).py(px(2.))
                    .when(focused, |d| d.border_color(t.accent))
                    .child(div().flex_1().min_w_0().child(inser_ui::field::flush_textarea(input, typography::INPUT, cx))),
            )
            .child(
                primary_button("git-commit", ready, cx)
                    .w_full().gap(px(6.))
                    .aria_label(label.clone()).aria_description(description.clone())
                    .child(Icon::from(Codicon::Check).with_size(px(16.0)).flex_none())
                    .child(div().min_w_0().truncate().child(label))
                    .tooltip({
                        let tip = SharedString::from(format!("{description} ({})", inser_ui::keys::label(tr("Ctrl+Enter", "Ctrl+Entrée"))));
                        move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx)
                    })
                    .when_some(submission, |d, shown| {
                        d.tab_index(0).focus_visible(move |s| s.shadow(inser_ui::primitives::focus_ring_on_fill(t.accent, fill_fg)))
                            .on_click(move |_, _, cx| model.update(cx, |m, cx| m.submit(shown.clone(), cx)))
                    })
                    .test_support()
                    .a11y_disabled(!ready),
            )
            .child(
                div().id(hint_id).test_support().role(gpui_kit::Role::Label).aria_label(hint)
                    .px(px(2.)).text_role(typography::CAPTION, cx).text_color(t.fg_muted)
                    .child(hint),
            )
            .into_any_element()
    }

    /// Première publication d'une branche sans amont : un bouton par dépôt distant, rien
    /// de choisi d'office.
    fn publish_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let m = self.model.read(cx);
        let prompt = m.publish.clone()?;
        let busy = m.busy.is_some();
        let question = publish_question(prompt.branch());
        let skipped = publish_skipped(&prompt.skipped);
        let cancel = self.model.clone();
        Some(
            div()
                .id("git-publish")
                .role(gpui_kit::Role::Group)
                .aria_label(question.clone())
                .flex_none()
                .mx(px(8.0))
                .mb(px(10.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(t.hairline)
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .line_height(typography::scaled(typography::leading::ROW_PX, cx))
                        .text_color(t.fg)
                        .child(question),
                )
                .when_some(skipped, |d, note| {
                    d.child(
                        div()
                            .id("git-publish-skipped")
                            .role(gpui_kit::Role::Label)
                            .aria_label(note.clone())
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .line_height(typography::scaled(typography::leading::ROW_PX, cx))
                            .text_color(t.fg_muted)
                            .child(note),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(prompt.choices.iter().map(|choice| {
                            let model = self.model.clone();
                            let label = publish_label(&choice.remote);
                            let remote = choice.remote.clone();
                            mini_button(ElementId::Name(format!("git-publish-{remote}").into()), 22.0, !busy, cx)
                                .aria_label(label.clone())
                                .child(label)
                                .on_click(move |_, _, cx| {
                                    let remote = remote.clone();
                                    model.update(cx, |m, cx| m.publish(remote, cx))
                                })
                        }))
                        .child(
                            mini_button("git-publish-cancel", 22.0, true, cx)
                                .aria_label(tr("Cancel", "Annuler"))
                                .child(tr("Cancel", "Annuler"))
                                .on_click(move |_, _, cx| cancel.update(cx, |m, cx| m.cancel_publish(cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn output(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let out = self.model.read(cx).output.clone()?;
        let model = self.model.clone();
        let outcome = format!("{} {}", out.title, if out.ok { tr("completed", "terminé") } else { tr("failed", "a échoué") });
        Some(
            div()
                .flex_none()
                .mx(px(8.0))
                .mb(px(10.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(t.hairline)
                .py(px(6.0))
                .pr(px(4.0))
                .pl(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("git-output-title")
                                .test_support()
                                .role(gpui_kit::Role::Label)
                                .aria_label(outcome.clone())
                                .flex_1()
                                .text_size(typography::scaled(typography::size::XS, cx))
                                .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                                .text_color(if out.ok { t.fg } else { t.danger })
                                .child(outcome),
                        )
                        .child(small_button(
                            "git-output-close",
                            Codicon::Close,
                            tr("Dismiss message", "Fermer le message"),
                            false,
                            false,
                            move |_, _, cx| model.update(cx, |m, cx| m.dismiss_output(cx)),
                            cx,
                        )),
                )
                .when(!out.text.is_empty(), |d| {
                    d.child(
                        div()
                            .id("git-output-text")
                            .test_support()
                            .role(gpui_kit::Role::Label)
                            .aria_label(out.text.clone())
                            .mt(px(4.0))
                            .max_h(px(160.0))
                            .overflow_y_scroll()
                            .pr(px(6.0))
                            .child(mono_message(out.text.clone(), cx)),
                    )
                })
                .into_any_element(),
        )
    }

    fn file_section(&self, section: Section, entries: &[FileStatus], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let collapsed = self.collapsed.contains(&section);
        let group: SharedString = format!("git-section-{section:?}").into();
        let model = self.model.clone();
        let all = entries.to_vec();
        let action = if section == Section::Staged {
            small_button("git-unstage-all", Codicon::Remove, tr("Unstage all", "Tout désindexer"), false, false, move |_, _, cx| {
                model.update(cx, |m, cx| m.unstage_all(cx))
            }, cx)
        } else {
            small_button(
                ElementId::Name(format!("git-stage-section-{section:?}").into()),
                Codicon::Add,
                tr("Stage all changes in this section", "Tout indexer dans cette section"),
                false,
                false,
                move |_, _, cx| model.update(cx, |m, cx| m.stage(all.clone(), cx)),
                cx,
            )
        };
        let shown = entries.len().min(MAX_ROWS);
        div()
            .mt(px(4.0))
            .child(
                div()
                    .id(ElementId::Name(group.clone()))
                    .role(gpui_kit::Role::Button)
                    .aria_label(section.title())
                    .aria_expanded(!collapsed)
                    .group(group.clone())
                    .mx(px(4.0))
                    .h(px(vscode::ROW))
                    .flex()
                    .items_center()
                    .pr(px(4.0))
                    .rounded(px(vscode::RADIUS_SMALL))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.panel_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&section) {
                            this.collapsed.insert(section);
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .pl(px(4.0))
                            .text_role(typography::BODY, cx)
                            .text_color(t.fg)
                            .child(chevron(!collapsed, true, cx))
                            .child(div().truncate().child(section.title())),
                    )
                    .when(self.model.read(cx).can_edit_index(), |d| {
                        d.child(div().flex().items_center().opacity(0.0).group_hover(group, |s| s.opacity(1.0)).child(action))
                    })
                    .child(div().ml(px(4.0)).child(pill_count(entries.len(), cx))),
            )
            .when(!collapsed, |d| {
                d.children(entries[..shown].iter().map(|e| self.file_row(e, section, cx)))
                    .when(entries.len() > shown, |d| {
                        d.child(
                            div()
                                .px(px(12.0))
                                .py(px(4.0))
                                .text_size(typography::scaled(typography::size::XS, cx))
                                .text_color(t.fg_faint)
                                .child(tr_format!("… and {} more", "… et {} autres", number(entries.len() - shown))),
                        )
                    })
            })
            .into_any_element()
    }

    fn file_row(&self, entry: &FileStatus, section: Section, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (dir, name) = split_relative(&entry.entry.path);
        let letter = letter_of(entry, section);
        let tone = row_tone(entry, section);
        let status = letter_label(letter);
        let title = match &entry.entry.orig_path {
            Some(o) => format!("{o} → {}", entry.entry.path),
            None => entry.entry.path.clone(),
        };
        let tip: SharedString = format!("{title} — {status}").into();
        let row_id = format!("git-row-{section:?}-{}", entry.entry.path);
        let group: SharedString = row_id.clone().into();
        let file = self.model.read(cx).entry_key(entry);
        let active = file.as_ref().is_some_and(|f| {
            self.model.read(cx).is_active_diff(f, section, WorkspaceHandle::get(cx).read(cx).active_file.as_ref())
        });
        let mut actions: Vec<AnyElement> = Vec::new();
        // Jamais pour un dossier (dépôt imbriqué `x/`) : inser-core le refuserait.
        if matches!(section, Section::Unstaged | Section::Untracked) && can_discard(entry) {
            let model = self.model.clone();
            let e = entry.clone();
            let label = if section == Section::Untracked { tr("Delete file", "Supprimer le fichier") } else { tr("Discard changes", "Abandonner les modifications") };
            actions.push(small_button(
                ElementId::Name(format!("{row_id}-discard").into()),
                Codicon::Discard,
                label,
                false,
                false,
                move |_, window, cx| confirm_discard(&model, vec![e.clone()], window, cx),
                cx,
            ));
        }
        let model = self.model.clone();
        let e = entry.clone();
        actions.push(if section == Section::Staged {
            small_button(ElementId::Name(format!("{row_id}-unstage").into()), Codicon::Remove, tr("Unstage", "Désindexer"), false, false, move |_, _, cx| {
                model.update(cx, |m, cx| m.unstage(vec![e.clone()], cx))
            }, cx)
        } else {
            let label = if section == Section::Conflicted { tr("Mark as resolved (stage)", "Marquer comme résolu (indexer)") } else { tr("Stage", "Indexer") };
            small_button(ElementId::Name(format!("{row_id}-stage").into()), Codicon::Add, label, false, false, move |_, _, cx| {
                model.update(cx, |m, cx| m.stage(vec![e.clone()], cx))
            }, cx)
        });
        div()
            .id(ElementId::Name(row_id.into()))
            // Ligne nommée : situe ses boutons (« Indexer », « Désindexer »…) parmi ceux des autres fichiers.
            .role(gpui_kit::Role::ListItem)
            .aria_label(title.clone())
            .group(group.clone())
            .mx(px(4.0))
            .h(px(vscode::ROW))
            .flex()
            .items_center()
            .pr(px(4.0))
            .rounded(px(vscode::RADIUS_SMALL))
            .when(active, |d| d.bg(t.panel_active))
            .when(!active, |d| d.hover(move |s| s.bg(t.panel_hover)))
            .child(
                div()
                    .id(ElementId::Name(format!("{group}-open").into()))
                    .role(gpui_kit::Role::Button)
                    .aria_label(title)
                    .aria_description(tip.clone())
                    .aria_selected(active)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(22.0))
                    .cursor_pointer()
                    .child(file_icon(name, 16.0, cx))
                    .child(div().flex_none().truncate().text_color(t.fg).when(letter == 'D', |d| d.line_through()).child(name.to_string()))
                    .child(div().flex_1().min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(dir.to_string()))
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
                    .when(file.is_some(), |d| {
                        let model = self.model.clone();
                        let e = entry.clone();
                        d.on_click(move |_, window, cx| model.update(cx, |m, cx| m.open_diff(&e, section, window, cx)))
                    }),
            )
            .when(self.model.read(cx).can_edit_index(), |d| {
                d.child(div().flex().items_center().opacity(0.0).group_hover(group, |s| s.opacity(1.0)).children(actions))
            })
            .child(
                div()
                    .w(px(16.0))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_size(typography::scaled(11.0, cx))
                    .text_color(tone.color(&t))
                    .child(letter.to_string()),
            )
            .into_any_element()
    }

    fn repository(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let mounted = mounted_folders(cx);
        let m = self.model.read(cx);
        let groups = m.groups.clone();
        let changed = m.changed_count;
        let error = (m.phase == GitPhase::Error).then(|| m.message.clone()).flatten();
        let without: Vec<Folder> = if mounted.len() > 1 {
            mounted
                .into_iter()
                .filter(|f| m.discoveries.get(&f.id).is_some_and(|d| d.phase == DiscoveryPhase::NotRepo))
                .collect()
        } else {
            Vec::new()
        };
        // À petite hauteur, un message multiligne ou la sortie d'un hook peut occuper tout
        // le panneau. Le formulaire défile alors aussi, pour laisser la liste accessible.
        div()
            .id("git-repository")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(self.repo_picker(cx))
            .children(self.branch_bar(cx))
            .child(self.commit_box(window, cx))
            .children(self.publish_prompt(cx))
            .children(self.output(cx))
            .when_some(error, |d, e| {
                d.child(
                    div()
                        .id("git-error")
                        .role(gpui_kit::Role::Label)
                        .aria_label(e.clone())
                        .mx(px(12.0))
                        .mb(px(8.0))
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .line_height(typography::scaled(typography::leading::ROW_PX, cx))
                        .text_color(t.danger)
                        .child(e),
                )
            })
            .child(
                div()
                    .id("git-files")
                    .test_support()
                    .flex_1()
                    .min_h(px(88.))
                    .overflow_y_scroll()
                    .pb(px(8.0))
                    .when(changed == 0, |d| {
                        d.child(
                            div()
                                .id("git-empty")
                                .role(gpui_kit::Role::Label)
                                .aria_label(tr("No changes.", "Aucune modification."))
                                .px(px(12.0))
                                .pt(px(4.0))
                                .line_height(typography::scaled(typography::leading::ROW_PX, cx))
                                .text_color(t.fg_muted)
                                .child(tr("No changes.", "Aucune modification.")),
                        )
                    })
                    .when(changed > 0, |d| {
                        d.children(Section::ALL.iter().filter_map(|s| {
                            let list = groups.get(*s);
                            (!list.is_empty()).then(|| self.file_section(*s, list, cx))
                        }))
                    })
                    .children(self.without_repo(without, cx)),
            )
            .into_any_element()
    }
}

impl Focusable for GitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mounted = mounted_folders(cx);
        let m = self.model.read(cx);
        let phase = m.phase;
        let message = m.message.clone();
        let has_status = m.status.is_some();
        let without: Vec<Folder> = mounted
            .iter()
            .filter(|f| m.discoveries.get(&f.id).is_some_and(|d| d.phase == DiscoveryPhase::NotRepo))
            .cloned()
            .collect();
        let title = self.title(cx);
        let text = |s: &'static str| div().id("git-notice-text").role(gpui_kit::Role::Label).aria_label(s).child(s).into_any_element();
        // Hors dépôt (dernier dépôt déconnecté ou fermé), le dernier résultat reste visible :
        // une action confirmée puis annulée dit pourquoi.
        let mut in_repo = false;
        let body = if mounted.is_empty() {
            self.notice(None, text(tr("Open a folder to see its Git status.", "Ouvrez un dossier pour voir son état Git.")), None, cx)
        } else if phase == GitPhase::Missing {
            self.notice(
                Some(tr("Git is not installed", "Git n'est pas installé")),
                text(tr("Install Git, make sure it’s on your PATH, then try again.", "Installez Git et vérifiez qu'il est accessible dans le PATH, puis réessayez.")),
                Some((tr("Retry", "Réessayer"), Box::new(|m, cx| m.discover(None, cx)))),
                cx,
            )
        } else if phase == GitPhase::NotRepo && mounted.len() == 1 {
            let id = mounted[0].id;
            self.notice(
                Some(tr("This folder is not a Git repository", "Ce dossier n'est pas un dépôt Git")),
                text(tr("Initialize a repository to track changes in this folder.", "Initialisez un dépôt pour suivre les modifications de ce dossier.")),
                Some((
                    tr("Initialize repository", "Initialiser un dépôt"),
                    Box::new(move |m, cx| {
                        m.init_repo(Some(id), cx);
                    }),
                )),
                cx,
            )
        } else if phase == GitPhase::NotRepo {
            div()
                .flex()
                .flex_col()
                .child(self.notice(
                    Some(tr("None of the folders are Git repositories", "Aucun dossier n'est un dépôt Git")),
                    text(tr(
                        "Initialize a repository in a workspace folder to track its changes.",
                        "Initialisez un dépôt dans un dossier du workspace pour suivre ses modifications.",
                    )),
                    None,
                    cx,
                ))
                .children(self.without_repo(without, cx))
                .into_any_element()
        } else if phase == GitPhase::Error && !has_status {
            let body = match message {
                Some(msg) => mono_message(msg.clone(), cx).id("git-notice-text").role(gpui_kit::Role::Label).aria_label(msg).mt(px(6.0)).into_any_element(),
                None => div().into_any_element(),
            };
            self.notice(Some(tr("Git returned an error", "Git a renvoyé une erreur")), body, Some((tr("Retry", "Réessayer"), Box::new(|m, cx| m.discover(None, cx)))), cx)
        } else if phase == GitPhase::Idle || (phase == GitPhase::Loading && !has_status) {
            self.notice(None, text(tr("Loading repository…", "Lecture du dépôt…")), None, cx)
        } else {
            in_repo = true;
            self.repository(window, cx)
        };
        let output = if in_repo { None } else { self.output(cx) };
        div()
            .id("git-view")
            .key_context("InserGit")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .text_role(typography::BODY, cx)
            .child(title)
            .when_some(output, |d, out| d.child(div().flex_none().pt(px(10.0)).child(out)))
            .child(body)
    }
}

/// Demande confirmation avant d'abandonner des modifications (définitif). Le dépôt, les
/// entrées, la version de l'index et la copie de travail sont d'abord retenus (lecture
/// sans blocage de l'interface) ; la confirmation n'est proposée qu'ensuite : l'abandon
/// ne vise qu'eux, et rien n'est fait s'ils ont changé (voir `GitModel::discard`).
fn confirm_discard(model: &Entity<GitModel>, entries: Vec<FileStatus>, window: &mut Window, cx: &mut App) {
    let Some(target) = model.read(cx).selected_target() else { return };
    let (mut message, ok) = discard_prompt(&entries);
    let remote = mounted_folders(cx).into_iter().find(|f| f.id == target.folder_id).and_then(|f| f.remote);
    if remote.is_some() || model.read(cx).repos.len() > 1 {
        message = discard_location(&message, &target.root, remote.as_ref().map(|r| r.alias.as_str()));
    }
    let dialog = model.clone();
    let open: OpenDiscard = Box::new(move |seq, window, cx| {
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (confirm, cancel) = (dialog.clone(), dialog.clone());
            alert
                .title(tr("Discard changes", "Abandonner les modifications"))
                .description(message.clone())
                .ok_text(ok)
                .cancel_text(tr("Cancel", "Annuler"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    confirm.update(cx, |m, cx| m.discard(seq, cx));
                    true
                })
                .on_cancel(move |_, _, cx| {
                    cancel.update(cx, |m, cx| m.cancel_discard(seq, cx));
                    true
                })
        });
    });
    model.update(cx, |m, cx| m.prepare_discard(target, entries, window, cx, open));
}
