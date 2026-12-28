//! Menu d'une session de la liste et menu d'une sélection (`SessionMenu.tsx`, lot 2, AC-2.2), sur
//! le menu flottant de la coquille (`inser_workbench::Menu`, `shell/Menu.tsx`) : au point du clic
//! droit ou sous la carte (Maj+F10). Les entrées viennent d'`inser_agents::session_list`
//! (`session_menu`, `selection_menu`) ; ici, leur traduction en éléments de menu et ce que fait
//! chaque action sur le store.

use std::rc::Rc;

use gpui_kit::{App, ClipboardItem, Entity, Window};
use inser_agents::derive::{DisplayState, display_state, shown_project};
use inser_agents::inbox::Shelf;
use inser_agents::session_list::{MenuAction, MenuEntry, SessionMenuInput, selection_menu, session_menu};
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{Tone, ToastOptions, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_workbench::MenuItem;

/// US21 · « Libérer la copie… » : entrée distincte d'« Archiver » et de « Supprimer… », aperçu et
/// confirmation fraîche.
pub mod release;
mod managed;
pub(crate) use managed::MenuRelease;
pub(crate) mod snooze;

/// Ce que fait le choix d'une entrée : l'action, lancée par la liste.
pub type RunAction = Rc<dyn Fn(MenuAction, &mut Window, &mut App)>;

/// Le menu d'une session, avec « Libérer la copie… » juste après « Archiver » et avant
/// « Supprimer… » (US21, T108). `open_release` ouvre l'aperçu ; sans « Archiver » (session
/// disparue), le menu est rendu tel quel.
pub fn session_items(
    s: &AgentsStore,
    id: &str,
    checkpoint: Option<Option<String>>,
    run: &RunAction,
    open_release: impl Fn(&mut Window, &mut App) + 'static,
) -> Vec<MenuItem> {
    session_items_reading(s, id, checkpoint, MenuRelease::None, run, open_release)
}

pub(crate) fn session_items_reading(
    s: &AgentsStore,
    id: &str,
    checkpoint: Option<Option<String>>,
    status: MenuRelease,
    run: &RunAction,
    open_release: impl Fn(&mut Window, &mut App) + 'static,
) -> Vec<MenuItem> {
    let entries = session_entries(s, id, checkpoint);
    let mut items = menu_items(&entries, run);
    // `menu_items` garde l'ordre des entrées, une pour une.
    let archive = entries.iter().position(|e| matches!(e, MenuEntry::Item { action: Some(MenuAction::Archive), .. }));
    let Some(at) = archive else { return items };
    if inser_agents::review::managed::CopyCheck::advertised(s) {
        let check = managed::menu_item(s, id);
        let release = managed::release_item(s, id, status, open_release);
        items.splice(at + 1..at + 1, check.into_iter().chain(release));
    } else if let Some(item) = release::release_menu_item(s, id, open_release) {
        // Garder la même place entre Archiver et Supprimer pendant la lecture.
        let row = if matches!(status, MenuRelease::Pending) {
            MenuItem::action(tr("Checking worktree…", "Vérification de la copie…"), |_, _| {}).disabled(true)
        } else {
            item
        };
        items.insert(at + 1, row);
    }
    // Avec ce qui sort une session de la liste (copier, déplacer), avant le trait qui précède Archiver.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Some(item) = crate::share_thread_dialog::menu_item(s, id) {
        let before = at - usize::from(at > 0 && matches!(items[at - 1], MenuItem::Separator));
        items.insert(before, item);
    }
    items
}

/// Les entrées du modèle en éléments du menu flottant (même ordre, mêmes lettres, mêmes états).
pub fn menu_items(entries: &[MenuEntry], run: &RunAction) -> Vec<MenuItem> {
    entries
        .iter()
        .map(|entry| match entry {
            MenuEntry::Separator => MenuItem::Separator,
            MenuEntry::Heading(text) => MenuItem::Heading(text.clone().into()),
            MenuEntry::Item { label, shortcut, disabled, title, danger, action, items } => {
                if !items.is_empty() {
                    return MenuItem::submenu(label.clone(), menu_items(items, run)).disabled(*disabled);
                }
                let icon = match action {
                    Some(MenuAction::MoveToNewWindow) => Some(Lucide::ExternalLink),
                    Some(MenuAction::MoveToMainWindow) => Some(Lucide::PanelLeftOpen),
                    _ => None,
                };
                let run = run.clone();
                let to_run = action.clone();
                let mut item = MenuItem::action(label.clone(), move |window, cx| {
                    if let Some(action) = to_run.clone() {
                        run(action, window, cx);
                    }
                })
                .disabled(*disabled);
                if let Some(icon) = icon {
                    item = item.icon(icon);
                }
                if let Some(s) = shortcut {
                    item = item.shortcut(*s);
                }
                if let (Some(MenuAction::Snooze(_)), Some(when)) = (action, title) {
                    // L'heure du retour se lit dans la ligne.
                    item = item.hint(when.clone());
                } else if let Some(t) = title {
                    item = item.title(match action {
                        Some(MenuAction::CopyPath | MenuAction::OpenInEditor(_)) => shown_project(t),
                        _ => t.clone(),
                    });
                }
                if *danger {
                    item = item.danger();
                }
                item
            }
        })
        .collect()
}

/// Les actions qui ne dépendent pas de la vue d'où elles partent (la liste ou l'en-tête d'un volet).
/// Ouvrir, renommer et supprimer restent à la vue : `false`, rien n'est fait.
pub(crate) fn run_shared(action: &MenuAction, ids: &[String], store: &Entity<AgentsStore>, window: &mut Window, cx: &mut App) -> bool {
    let Some(first) = ids.first() else { return false };
    match action {
        MenuAction::OpenInEditor(path) => open_in_editor(path, window, cx),
        MenuAction::MoveToNewWindow => crate::session_windows::move_to_new_window(first, window, cx),
        MenuAction::MoveToMainWindow => crate::session_windows::move_to_main_window(first, window, cx),
        MenuAction::Pin(on) => store.update(cx, |s, cx| ids.iter().for_each(|id| s.pin_session(id, *on, cx))),
        MenuAction::Settle(true) => {
            store.update(cx, |s, cx| s.settle_sessions(ids, cx));
        }
        MenuAction::Settle(false) => store.update(cx, |s, cx| s.unsettle_sessions(ids, cx)),
        MenuAction::Snooze(until) => {
            store.update(cx, |s, cx| s.snooze_sessions(ids, *until, cx));
        }
        MenuAction::CustomSnooze => {
            let epoch = store.read(cx).epoch;
            crate::dialogs::show_dialog(crate::dialogs::Dialog::Snooze { ids: ids.to_vec(), list: None, epoch }, cx)
        }
        MenuAction::Wake => store.update(cx, |s, cx| s.wake_sessions(ids, cx)),
        MenuAction::MarkUnread => store.update(cx, |s, cx| ids.iter().for_each(|id| s.mark_unread(id, cx))),
        MenuAction::Fork(checkpoint) => store.update(cx, |s, cx| s.fork_session(first, checkpoint, cx)).detach(),
        MenuAction::CopyId | MenuAction::CopyPath => {
            let value = match action {
                MenuAction::CopyId => Some(first.clone()),
                _ => store.read(cx).tasks.get(first).map(|t| t.repo.clone()),
            };
            if let Some(value) = value
                && let Some(done) = copied_text(action, &value)
            {
                copy(&value, done, cx);
            }
        }
        MenuAction::Archive if ids.len() > 1 => {
            store.update(cx, |s, cx| s.archive_sessions(ids, cx));
        }
        MenuAction::Archive => {
            store.update(cx, |s, cx| s.archive_session(first, cx));
        }
        MenuAction::Open { .. } | MenuAction::Rename | MenuAction::Delete => return false,
    }
    true
}

/// Le menu du titre d'un volet : la session, déjà ouverte, ne s'y rouvre pas, et la duplication
/// reste à la liste, qui lit son checkpoint.
pub(crate) fn title_items(
    s: &AgentsStore, id: &str, status: MenuRelease, run: &RunAction, open_release: impl Fn(&mut Window, &mut App) + 'static,
) -> Vec<MenuItem> {
    let mut items = session_items_reading(s, id, None, status, run, open_release);
    let (fork, open) = (tr("Fork", "Dupliquer"), tr("Open in", "Ouvrir dans"));
    items.retain(|item| match item {
        MenuItem::Submenu { label, .. } => label.as_ref() != open,
        MenuItem::Action { label, .. } => label.as_ref() != fork,
        _ => true,
    });
    while matches!(items.first(), Some(MenuItem::Separator)) {
        items.remove(0);
    }
    items
}

/// La section d'une session dans la liste, pour ce que son menu propose.
fn shelf_of(s: &AgentsStore, id: &str) -> Shelf {
    let state = s.tasks.get(id).map_or(DisplayState::Closed, |t| display_state(t.state, s.waiting(id)));
    s.inbox_facts(id, state, None).shelf(inser_agents::now_ms())
}

/// Ce que le menu d'une session lit d'elle ; `checkpoint` : `None` en lecture, `Some(None)` aucun.
pub fn session_menu_input(s: &AgentsStore, id: &str, checkpoint: Option<Option<String>>) -> Option<SessionMenuInput> {
    let task = s.tasks.get(id)?;
    let entry = s.catalog.get(id);
    Some(SessionMenuInput {
        id: id.to_string(),
        repo: task.repo.clone(),
        state: task.state,
        detached: s.is_detached(id),
        pinned: entry.is_some_and(|e| e.pinned),
        unread: entry.is_some_and(|e| e.unread),
        shelf: shelf_of(s, id),
        waiting: s.waiting(id),
        checkpoint,
    })
}

pub(crate) fn action_offered(s: &AgentsStore, action: &MenuAction) -> bool {
    match action {
        MenuAction::OpenInEditor(_) => !s.bash_paths_remote(),
        MenuAction::Fork(_) => s.harness_offers("harness_fork_task"),
        MenuAction::Delete => s.harness_offers("harness_delete"),
        _ => true,
    }
}

fn filter_actions(s: &AgentsStore, entries: &mut Vec<MenuEntry>) {
    entries.retain_mut(|entry| match entry {
        MenuEntry::Item { action: Some(action), .. } => action_offered(s, action),
        MenuEntry::Item { items, .. } => {
            filter_actions(s, items);
            !items.is_empty()
        }
        _ => true,
    });
}

/// Les entrées du menu d'une session (vide si elle n'existe plus).
pub fn session_entries(s: &AgentsStore, id: &str, checkpoint: Option<Option<String>>) -> Vec<MenuEntry> {
    let mut entries = session_menu_input(s, id, checkpoint).map(|input| session_menu(&input)).unwrap_or_default();
    filter_actions(s, &mut entries);
    entries
}

/// Les entrées du menu d'une sélection de plusieurs sessions.
pub fn selection_entries(s: &AgentsStore, ids: &[String]) -> Vec<MenuEntry> {
    let all_pinned = ids.iter().all(|id| s.catalog.get(id).is_some_and(|e| e.pinned));
    let all_unread = ids.iter().all(|id| s.catalog.get(id).is_some_and(|e| e.unread));
    let waiting = ids.iter().filter(|id| s.waiting(id)).count();
    let shelf = ids.first().map(|id| shelf_of(s, id)).filter(|shelf| ids.iter().all(|id| shelf_of(s, id) == *shelf));
    let mut entries = selection_menu(ids.len(), all_pinned, all_unread, waiting, shelf.unwrap_or(Shelf::Active));
    filter_actions(s, &mut entries);
    entries
}

/// Le dossier de la session (le projet, ou son dossier sans projet) dans le mode Editor.
/// La fenêtre de l'éditeur s'ouvre, ou passe devant, sur ce dossier (`OpenFolderAlone`).
pub fn open_in_editor(path: &str, window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(inser_ui::actions::OpenFolderAlone { path: path.to_string() }), cx);
}

/// Copie dans le presse-papiers ; la notification dit ce qui a été copié.
pub fn copy(text: &str, done: impl Into<String>, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    toast(cx, done, Tone::Success, ToastOptions::default());
}

/// La notification d'une copie d'identifiant ou de chemin.
pub fn copied_text(action: &MenuAction, value: &str) -> Option<String> {
    match action {
        MenuAction::CopyId => Some(tr_format!("Copied ID · {value}", "Identifiant copié : {value}")),
        MenuAction::CopyPath => Some(tr_format!("Copied path · {}", "Chemin copié : {}", shown_project(value))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{TaskState, TaskView};

    const A: &str = "desk-1795940000000-aaaaaa";

    fn store_with(state: TaskState) -> AgentsStore {
        let mut s = AgentsStore::empty();
        s.tasks.insert(
            A.into(),
            TaskView {
                task_id: A.into(),
                repo: "C:/Projets/inser".into(),
                engine: "claude".into(),
                account: None,
                instance: "claude".into(),
                isolation: None,
                state,
                error: None,
            },
        );
        s
    }

    fn labels(items: &[MenuItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                MenuItem::Separator => "—".into(),
                MenuItem::Heading(h) => h.to_string(),
                MenuItem::Action { label, .. } | MenuItem::Submenu { label, .. } => label.to_string(),
            })
            .collect()
    }

    #[test]
    fn dev_ins_90_s66_verifier_et_liberer_sont_distincts_une_preuve_est_obligatoire() {
        use inser_agents::harness::Placement;
        use inser_core::i18n::{Language, with_language};
        let run: RunAction = Rc::new(|_, _, _| panic!("aucune action de session"));
        let open = |_: &mut Window, _: &mut App| panic!("aucune libération");
        let mut s = store_with(TaskState::Idle);
        s.bash = true;
        s.tasks.get_mut(A).unwrap().engine = "claude-bash".into();
        s.meta.entry(A.into()).or_default().placement = Some(Placement::Worktree);
        s.rpc_protocol = Some(4);
        s.session_protocols.managed_worktree_protocol = Some(1);
        s.session_protocols.managed_resume_protocol = Some(1);
        s.session_protocols.worktree_release_protocol = Some(1);
        for (language, check, release) in [
            (Language::French, "Vérifier la copie…", "Libérer la copie…"),
            (Language::English, "Check worktree…", "Free worktree…"),
        ] {
            with_language(language, || {
                for items in [session_items(&s, A, None, &run, open), title_items(&s, A, MenuRelease::None, &run, open)] {
                    let names = labels(&items);
                    let at = names.iter().position(|l| l == check).expect("vérification absente");
                    assert_eq!(names.get(at + 1).map(String::as_str), Some(release), "libération absente");
                    assert!(matches!(&items[at + 1], MenuItem::Action {
                        disabled: true, title: Some(_), danger: false, shortcut: None, ..
                    }), "aucun retrait autorisé sans preuve de la création");
                }
            });
        }
        s.meta.get_mut(A).unwrap().placement = Some(Placement::Folder);
        assert!(!labels(&session_items(&s, A, None, &run, open)).iter().any(|l| l.contains("worktree")));
    }

    #[test]
    fn dev_ins_240_bash_propose_un_controle_seul_sans_liberation() {
        use inser_agents::harness::Placement;
        use inser_core::i18n::{Language, with_language};
        let run: RunAction = Rc::new(|_, _, _| panic!("aucune action de session"));
        let open = |_: &mut Window, _: &mut App| panic!("aucune libération");
        let mut s = store_with(TaskState::Closed);
        s.bash = true;
        s.tasks.get_mut(A).unwrap().engine = "claude-bash".into();
        s.meta.entry(A.into()).or_default().placement = Some(Placement::Worktree);
        // L’ancien menu comporte une libération indisponible. Une
        // configuration de Kernel voisine ne doit pas l’activer.
        let legacy = session_items(&s, A, None, &run, open);
        assert!(legacy.iter().any(|item| matches!(
            item, MenuItem::Action { label, disabled: true, .. } if label.as_ref() == "Free worktree…"
        )));
        s.rpc_protocol = Some(4);
        s.session_protocols.managed_worktree_protocol = Some(1);
        for (language, check, release) in [
            (Language::French, "Vérifier la copie…", "Libérer la copie…"),
            (Language::English, "Check worktree…", "Free worktree…"),
        ] {
            with_language(language, || {
                for items in [session_items(&s, A, None, &run, open), title_items(&s, A, MenuRelease::None, &run, open)] {
                    let names = labels(&items);
                    let at = names.iter().position(|l| l == check).expect("vérification de la copie absente");
                    assert!(!names.iter().any(|l| l == release));
                    assert!(matches!(&items[at], MenuItem::Action {
                        disabled: true, title: Some(_), danger: false, shortcut: None, ..
                    }), "pas de profil vérifié");
                }
                assert!(release::release_menu_item(&s, A, open).is_none());
            });
        }
        for placement in [Some(Placement::Folder), None] {
            s.meta.get_mut(A).unwrap().placement = placement;
            let items = session_items(&s, A, None, &run, open);
            assert!(!labels(&items).iter().any(|l| l.contains("worktree")));
        }
    }

    // « clic droit : le menu de la session, dans l'ordre voulu » (traduction fidèle des entrées)
    #[test]
    fn le_menu_d_une_session_garde_ordre_lettres_et_etats() {
        let mut s = store_with(TaskState::Idle);
        // Remise en vue : sans cela, son âge la range d'elle-même.
        s.catalog.insert(A.into(), inser_agents::catalog::CatalogEntry { kept: Some(inser_agents::now_ms()), ..Default::default() });
        let run: RunAction = Rc::new(|_, _, _| {});
        let items = menu_items(&session_entries(&s, A, Some(None)), &run);
        assert_eq!(
            labels(&items),
            [
                "Pin", "Snooze", "Settle", "Mark unread", "—", "Rename…", "Fork", "—", "Open in", "Move to new window",
                "Copy ID", "Copy path", "—", "Archive", "Delete…"
            ]
        );
        let MenuItem::Submenu { items: sub, .. } = &items[8] else { panic!("sous-menu attendu") };
        assert_eq!(labels(sub), ["Current pane", "Other pane", "IDE"]);
        // Le report dit l'heure du retour dans la ligne ; « Indéfiniment » n'en a pas.
        let MenuItem::Submenu { items: snoozes, .. } = &items[1] else { panic!("sous-menu attendu") };
        assert!(matches!(&snoozes[0], MenuItem::Action { hint: Some(_), title: None, .. }));
        assert!(matches!(snoozes.last(), Some(MenuItem::Action { hint: None, .. })));
        assert!(matches!(&items[9], MenuItem::Action { icon: Some(Lucide::ExternalLink), disabled: false, shortcut: None, .. }));
        // Dupliquer grisé sans checkpoint ; Supprimer… destructrice, lettre D.
        assert!(matches!(&items[6], MenuItem::Action { disabled: true, shortcut: Some('F'), .. }));
        assert!(matches!(&items[14], MenuItem::Action { danger: true, shortcut: Some('D'), .. }));
        assert!(inser_workbench::menu::entry_for_letter(&items, 'f').is_none());
        assert_eq!(inser_workbench::menu::entry_for_letter(&items, 'p'), Some(0));
    }

    /// US21 · Trois décisions séparées : « Archiver », « Libérer la copie… », « Supprimer… ». Choisir
    /// « Libérer la copie… » ouvre l'aperçu, jamais l'action d'archivage ou de suppression.
    #[test]
    fn release_le_menu_separe_archiver_liberer_et_supprimer() {
        use std::cell::Cell;
        let mut s = store_with(TaskState::Closed);
        s.link = inser_agents::store::HarnessLink::Ready;
        s.harness_methods = Some(
            [inser_agents::harness::release::PREVIEW_METHOD, inser_agents::harness::release::RELEASE_METHOD, "harness_delete"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
        let actions: Rc<std::cell::RefCell<Vec<MenuAction>>> = Rc::default();
        let log = actions.clone();
        let run: RunAction = Rc::new(move |a, _, _| log.borrow_mut().push(a));
        let opened = Rc::new(Cell::new(0));
        let count = opened.clone();
        let items = session_items(&s, A, Some(None), &run, move |_, _| count.set(count.get() + 1));
        let names = labels(&items);
        let at = names.iter().position(|l| l == "Archive").expect("Archiver");
        assert_eq!(names[at..], ["Archive", "Free worktree…", "Delete…"]);
        assert!(matches!(&items[at + 1], MenuItem::Action { disabled: false, danger: false, shortcut: None, .. }));
        // Sans les deux méthodes annoncées : grisée, avec la raison.
        s.harness_methods = Some(["harness_delete".to_string()].into_iter().collect());
        let items = session_items(&s, A, Some(None), &run, |_, _| {});
        assert!(matches!(&items[at + 1], MenuItem::Action { disabled: true, title: Some(t), .. } if t.contains("doesn’t announce")));
        assert!(actions.borrow().is_empty() && opened.get() == 0, "construire le menu ne lance rien");
        // Une session disparue : aucun menu.
        assert!(session_items(&AgentsStore::empty(), A, None, &run, |_, _| {}).is_empty());
    }

    /// Un Bash qui annonce la suppression la propose, un plus ancien non, quoi qu'en dise le Kernel
    /// lancé à côté.
    #[test]
    fn bash_propose_de_supprimer_s_il_l_annonce() {
        let mut s = store_with(TaskState::Closed);
        s.bash = true;
        s.harness_methods = Some(["harness_delete".to_string()].into_iter().collect());
        let offered = |s: &AgentsStore| {
            let one = inser_agents::session_list::menu_labels(&session_entries(s, A, None)).iter().any(|l| l == "Delete…");
            assert_eq!(inser_agents::session_list::menu_labels(&selection_entries(s, &[A.to_string()])).iter().any(|l| l.starts_with("Delete")), one);
            one
        };
        assert!(!offered(&s));
        s.bash_delete = true;
        assert!(offered(&s));
    }

    #[test]
    fn une_session_disparue_n_a_pas_de_menu() {
        assert!(session_entries(&AgentsStore::empty(), A, None).is_empty());
    }

    // « AC-2.2 : le menu d'une sélection agit sur « N sessions » »
    #[test]
    fn le_menu_d_une_selection() {
        let mut s = store_with(TaskState::Idle);
        s.catalog.insert(A.into(), inser_agents::catalog::CatalogEntry { pinned: true, ..Default::default() });
        let entries = selection_entries(&s, &[A.to_string(), "absente".to_string()]);
        let run: RunAction = Rc::new(|_, _, _| {});
        let items = menu_items(&entries, &run);
        // Une seule épinglée sur deux : « Épingler ».
        assert_eq!(labels(&items), ["2 sessions", "Pin", "Snooze", "Settle", "Mark unread", "—", "Archive", "Delete 2 sessions…"]);
    }

    #[test]
    fn bash_garde_les_volets_et_l_archivage_sans_commandes_locales_ni_raccourcis_fantomes() {
        use inser_agents::session_list::by_shortcut;
        let mut s = store_with(TaskState::Idle);
        s.catalog.insert(A.into(), inser_agents::catalog::CatalogEntry { kept: Some(inser_agents::now_ms()), ..Default::default() });
        s.bash = true;
        s.rpc_protocol = Some(4);
        let entries = session_entries(&s, A, Some(Some("42".into())));
        let run: RunAction = Rc::new(|_, _, _| {});
        let items = menu_items(&entries, &run);
        let MenuItem::Submenu { items: sub, .. } = &items[7] else { panic!("sous-menu attendu") };
        assert_eq!(labels(sub), ["Current pane", "Other pane"]);
        assert_eq!(
            labels(&items),
            ["Pin", "Snooze", "Settle", "Mark unread", "—", "Rename…", "—", "Open in", "Move to new window", "Copy ID", "Copy path", "—", "Archive"]
        );
        for menu in [entries, selection_entries(&s, &[A.into(), "autre".into()])] {
            assert_eq!(by_shortcut(&menu, 'd'), None);
            assert_eq!(by_shortcut(&menu, 'f'), None);
            assert_eq!(by_shortcut(&menu, 'a'), Some(&MenuAction::Archive));
        }
    }

    #[test]
    fn les_copies_disent_ce_qui_est_copie() {
        assert_eq!(copied_text(&MenuAction::CopyId, A).as_deref(), Some(format!("Copied ID · {A}").as_str()));
        assert_eq!(copied_text(&MenuAction::CopyPath, "C:/p").as_deref(), Some("Copied path · C:/p"));
        assert_eq!(copied_text(&MenuAction::Archive, "x"), None);
    }
}
