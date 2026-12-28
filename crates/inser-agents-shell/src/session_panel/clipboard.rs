//! Les deux lignes de la fiche et le chemin de la rubrique Session copient
//! uniquement la valeur confirmée pour la session encore visible.
use super::*;
use inser_agents::harness::ChangesState;
use inser_agents::toasts::{Tone, toast};
use inser_agents_ui::widgets::menu::{MenuItem, MenuKey, MenuPopup, MenuSide, MenuState};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Folder,
    Path,
    Branch { copy: bool },
}

impl Kind {
    fn button(self) -> (&'static str, &'static str) {
        match self {
            Self::Folder => ("agents-sp-copy-folder", tr("Copy full path", "Copier le chemin complet")),
            Self::Path => ("agents-sp-copy-path", tr("Copy path", "Copier le chemin")),
            Self::Branch { copy: false } => ("agents-sp-copy-branch", tr("Copy project branch name", "Copier le nom de la branche du projet")),
            Self::Branch { copy: true } => ("agents-sp-copy-branch", tr("Copy worktree branch name", "Copier le nom de la branche de la copie")),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    kind: Kind,
    opening: u64,
    profile: String,
    repo: String,
    value: String,
}

struct Menu {
    target: Target,
    state: MenuState,
    _blur: Subscription,
}

#[derive(Default)]
pub(super) struct Actions {
    menu: Option<Menu>,
    reading: Option<Task<()>>,
}

fn changed(cx: &mut App) {
    toast(cx, tr(
        "Nothing copied. Refresh the session panel and try again.",
        "Rien copié. Actualise la fiche de session et réessaie.",
    ), Tone::Info, Default::default());
}

impl SessionPanelView {
    fn copy_target(&self, kind: Kind, cx: &App) -> Option<Target> {
        let card = self.card.as_ref()?;
        let store = self.store.read(cx);
        let id = self.task(store)?;
        if AgentsStore::try_global(cx).as_ref() != Some(&self.store)
            || card.task_id != id || !self.shown(cx) || !matches!(self.cover, Cover::Nothing)
            || card.customizing || card.epoch != store.epoch || card.bash != store.is_bash()
            || card.remote != store.bash_paths_remote() || !store.session_connected(id)
            || card.waiting_for_folder || self.checking_copy(id, cx) || store.released_copy(id).is_some()
        {
            return None;
        }
        let repo = &store.tasks.get(id)?.repo;
        if !card.bash && store.works_in_copy(id) && self.folder(id, cx).is_none() {
            return None;
        }
        let value = match kind {
            Kind::Branch { copy } => {
                if !self.on_this_machine(cx) || self.project(id, cx).is_none() || copy != inser_agents::derive::worktree_of(repo).is_some() {
                    return None;
                }
                let Load::Ready { value: Branch::Name(name) } = &card.branch else { return None };
                if name == "HEAD" || name.chars().any(char::is_whitespace) {
                    return None;
                }
                name
            }
            Kind::Folder | Kind::Path => {
                // folder() peut afficher le projet en attendant le dossier. Ce repli
                // ne prouve ni le chemin d'une copie ni celui d'une session Bash.
                let changes = store.changes.get(id);
                if changes.and_then(ChangesSlot::data).is_some_and(|data| data.state != ChangesState::Ready) {
                    return None;
                }
                let path = match changes {
                    Some(ChangesSlot::Released { .. }) => return None,
                    Some(ChangesSlot::Ready { data }) if card.bash => &data.repo,
                    _ if card.bash => return None,
                    _ => {
                        let Load::Ready { value } = &card.folder else { return None };
                        value
                    }
                };
                let absolute = if card.remote {
                    path.starts_with('/')
                } else if current_harness_client(cx).is_some_and(|c| c.mock().is_some()) {
                    inser_agents::harness::mock::modules::is_absolute_path(path)
                } else {
                    std::path::Path::new(path).is_absolute()
                };
                if !absolute {
                    return None;
                }
                path
            }
        };
        if value.is_empty() || value.contains(char::REPLACEMENT_CHARACTER) || value.chars().any(char::is_control) {
            return None;
        }
        Some(Target { kind, opening: card.opening, profile: store.draft_profile(), repo: repo.clone(), value: value.clone() })
    }

    fn copy_confirmed(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_target(target.kind, cx).as_ref() != Some(&target) {
            return changed(cx);
        }
        let Some(card) = &mut self.card else { return };
        // Une relecture lente ne doit pas écraser le chemin copié entre-temps.
        card.clipboard.reading = None;
        let Kind::Branch { .. } = target.kind else {
            crate::session_menu::copy(&target.value, tr("Path copied", "Chemin copié"), cx);
            return;
        };
        // La branche peut avoir changé depuis le dernier relevé périodique.
        let branch = Self::read_project_branch(target.repo.clone(), cx);
        card.clipboard.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let result = branch.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !window.is_window_active() || this.copy_target(target.kind, cx).as_ref() != Some(&target) {
                    return;
                }
                if matches!(&result, Ok(Branch::Name(name)) if name == &target.value) {
                    crate::session_menu::copy(&target.value, tr("Branch name copied", "Nom de branche copié"), cx);
                } else {
                    if let Some(card) = &mut this.card {
                        card.branch = match result {
                            Ok(value) => Load::Ready { value },
                            Err(error) => Load::Error { error, value: None },
                        };
                        cx.notify();
                    }
                    changed(cx);
                }
            });
        }));
    }

    fn open_copy_menu(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.prevent_default();
        if self.copy_target(target.kind, cx).as_ref() != Some(&target) {
            return changed(cx);
        }
        let Some(card) = &mut self.card else { return };
        card.clipboard.menu = None;
        let mut state = MenuState::new(cx);
        state.open(Some(0), window, cx);
        let blur = cx.on_blur(&state.focus, window, |this, _, cx| {
            if let Some(card) = &mut this.card {
                card.clipboard.menu = None;
                cx.notify();
            }
        });
        card.clipboard.menu = Some(Menu { target, state, _blur: blur });
        cx.notify();
    }

    fn finish_copy_menu(&mut self, choose: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut menu) = self.card.as_mut().and_then(|c| c.clipboard.menu.take()) else { return };
        menu.state.close(None, window, cx);
        cx.notify();
        if choose {
            self.copy_confirmed(menu.target, window, cx);
        }
    }

    pub(super) fn with_copy(&self, kind: Kind, line: AnyElement, cx: &Context<Self>) -> AnyElement {
        let Some(target) = self.copy_target(kind, cx) else { return line };
        let (id, label) = kind.button();
        let click = target.clone();
        let weak = cx.weak_entity();
        let button = small(id.into(), Lucide::Copy, 12., label.into(), move |w, cx| {
            cx.stop_propagation();
            let _ = weak.update(cx, |this, cx| this.copy_confirmed(click.clone(), w, cx));
        }, cx);
        let menu = self.card.as_ref().and_then(|c| c.clipboard.menu.as_ref()).filter(|m| m.target == target);
        div().relative().flex().min_w_0().items_center()
            .child(div().min_w_0().flex_1().child(line))
            .child(button)
            .on_mouse_down(gpui_kit::MouseButton::Right, cx.listener(move |this, _, w, cx| this.open_copy_menu(target.clone(), w, cx)))
            .when_some(menu, |d, menu| {
                let (close, keys) = (cx.weak_entity(), cx.weak_entity());
                d.child(MenuPopup::localized("agents-sp-copy-menu", "Copy", "Copier")
                    .side(MenuSide::Bottom)
                    .width(typography::scaled(310., cx))
                    .track_focus(&menu.state.focus)
                    .active_index(Some(0))
                    .on_close(move |w, cx| {
                        let _ = close.update(cx, |this, cx| this.finish_copy_menu(false, w, cx));
                    })
                    .on_key(move |key, w, cx| {
                        if !matches!(key, MenuKey::Step(_)) {
                            let _ = keys.update(cx, |this, cx| this.finish_copy_menu(key == MenuKey::Activate, w, cx));
                        }
                    })
                    // Le menu survole les actions de la fiche. Le clic ne doit pas ouvrir la ligne du dessous.
                    .child(div().occlude().child(
                        MenuItem::new("agents-sp-copy-menu-item").name(label).active(true)
                            .child(label)
                            .on_select(cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                this.finish_copy_menu(true, w, cx);
                            }))
                    )))
            })
            .into_any_element()
    }
}
