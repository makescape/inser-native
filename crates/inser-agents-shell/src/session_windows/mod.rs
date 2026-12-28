//! Les fenêtres des sessions partagent le même processus, le même store et le même abonnement.
//! Chaque fil a un seul propriétaire. Ouvrir la destination précède toujours le retrait à la source.

pub(crate) mod drag;
mod placement;
#[cfg(test)]
mod tests;
mod window;

use std::cell::Cell;
use std::collections::HashMap;

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Global, Pixels, Point, Subscription, WeakEntity,
    Window, WindowId, point, px,
};
use inser_agents::store::{AgentsEvent, AgentsStore, SessionEdge, View};
use inser_agents::thread::nav::ThreadNav;
use inser_agents::toasts::{Tone, toast};
use inser_agents_ui::thread::{ThreadView, view::ThreadPosition};
use inser_core::i18n::tr;

pub(crate) use self::placement::drop_surface;
use self::placement::{Target, Zone};
use self::window::SessionWindow;

struct Windows(Entity<Registry>);
impl Global for Windows {}

struct Reader {
    epoch: u64,
    view: WeakEntity<ThreadView>,
    transfer: Option<ThreadPosition>,
}

struct Registry {
    main: AnyWindowHandle,
    main_bounds: Cell<Bounds<Pixels>>,
    windows: Vec<(AnyWindowHandle, Entity<SessionWindow>)>,
    readers: HashMap<String, Reader>,
    search: Option<SessionSearch>,
    preview: Option<Target>,
    _subscriptions: [Subscription; 3],
}

fn registry(cx: &App) -> Option<Entity<Registry>> {
    cx.try_global::<Windows>().map(|r| r.0.clone())
}

pub(crate) fn init(main: &Window, cx: &mut App) {
    if registry(cx).is_some() {
        return;
    }
    let store = AgentsStore::global(cx);
    let main = main.window_handle();
    drag::init(cx);
    let set = cx.new(|cx: &mut Context<Registry>| {
        let events = cx.subscribe(&store, move |_, _, event, cx| {
            if let AgentsEvent::FocusDetached(task) = event {
                let task = task.clone();
                cx.defer(move |cx| focus_detached(&task, cx));
            } else if let AgentsEvent::RevealDecision(task) = event {
                let task = task.clone();
                cx.defer(move |cx| reveal_decision(task, None, cx));
            } else if let AgentsEvent::RevealRequest(key) = event {
                let key=key.clone();
                cx.defer(move |cx|reveal_decision(key.thread.clone(),Some(key),cx));
            } else if matches!(event, AgentsEvent::FocusMain) {
                cx.defer(move |cx| bring_main(main, cx));
            }
        });
        let changes = cx.observe(&store, |this, store, cx| {
            // Archivage, suppression et changement de harness. Pendant une simple
            // perte du lien la liste des tâches peut être vide, mais les onglets restent.
            let store = store.read(cx);
            this.readers.retain(|id, r| r.epoch == store.epoch && store.tasks.contains_key(id));
            if this.search.as_ref().is_some_and(|search| !search.current(store)) {
                this.search = None;
            }
            if this.windows.iter().any(|(_, w)| w.read(cx).ids().any(|id| !store.is_detached(id))) {
                cx.defer(reconcile);
            }
        });
        let closed = cx.on_window_closed(|cx, id| cx.defer(move |cx| window_closed(id, cx)));
        Registry {
            main,
            main_bounds: Cell::default(),
            windows: vec![],
            readers: HashMap::new(),
            search: None,
            preview: None,
            _subscriptions: [events, changes, closed],
        }
    });
    cx.set_global(Windows(set));
}

/// Les deux fenêtres n'ont pas toujours une image commune. Le départ enregistre
/// l'ancre avant de libérer l'ancienne vue, l'arrivée la consomme une seule fois.
pub(crate) fn mount_thread(task: &str, window: &mut Window, cx: &mut App) -> Entity<ThreadView> {
    let view = cx.new(|cx| ThreadView::new(task.to_owned(), window, cx));
    if let Some(set) = registry(cx) {
        let epoch = AgentsStore::global(cx).read(cx).epoch;
        let old = set.update(cx, |r, _| {
            r.readers.retain(|_, reader| reader.transfer.is_some() || reader.view.upgrade().is_some());
            r.readers.insert(task.to_owned(), Reader { epoch, view: view.downgrade(), transfer: None })
        });
        if let Some(position) = old.filter(|r| r.epoch == epoch).and_then(|r| r.transfer) {
            view.update(cx, |thread, cx| thread.restore(position, window, cx));
            // Au retour, le champ qui avait le focus (souvent « Nouvelle session »)
            // disparaît dans cette image. Les raccourcis doivent suivre le fil monté.
            if set.read(cx).main == window.window_handle()
                && crate::active_thread(cx).as_deref() == Some(task)
                && !main_blocked(cx)
            {
                view.update(cx, |t, cx| t.resume_input(window, cx));
            }
        }
        if set.read(cx).search.as_ref().is_some_and(|search| search.task == task)
            && let Some(search) = set.update(cx, |r, _| r.search.take())
            && search.current(AgentsStore::global(cx).read(cx))
        {
            view.update(cx, |t, cx| t.find_passage(&search.passage, window, cx));
        }
    }
    view
}

fn remember_position(set: &Entity<Registry>, task: &str, cx: &mut App) {
    set.update(cx, |r, cx| {
        if let Some(reader) = r.readers.get_mut(task)
            && let Some(view) = reader.view.upgrade()
        {
            // Un transfert peut suivre un clic avant le prochain rendu. Consulter
            // la source tant qu'elle existe, sinon garder le dernier champ affiché.
            let position = cx
                .with_window(view.entity_id(), |window, cx| view.read(cx).position(Some(window), cx))
                .unwrap_or_else(|| view.read(cx).position(None, cx));
            reader.transfer = Some(position);
        }
    });
}

pub(crate) fn observe<T: 'static>(cx: &mut Context<T>) {
    if let Some(set) = registry(cx) {
        cx.observe(&set, |_, _, cx| cx.notify()).detach();
    }
}

impl Registry {
    fn owner(&self, task: &str, cx: &App) -> Option<(AnyWindowHandle, Entity<SessionWindow>)> {
        self.windows.iter().find(|(_, w)| w.read(cx).ids().any(|id| id == task)).cloned()
    }
}

fn window_closed(id: WindowId, cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    if set.read(cx).main.window_id() == id {
        // La coquille et sa garde de fermeture ont quitté. Aucun éditeur ou
        // raccourci global ne doit rester orphelin dans une fenêtre de session.
        let windows = set.read(cx).windows.clone();
        cx.remove_global::<Windows>();
        AgentsStore::global(cx).update(cx, |s, cx| {
            for (_, view) in &windows {
                for id in view.read(cx).ids().map(str::to_owned).collect::<Vec<_>>() {
                    s.forget_detached(&id, cx);
                }
            }
        });
        for (handle, _) in windows {
            close(handle, cx);
        }
        return;
    }
    let closed = set.update(cx, |r, _| {
        let index = r.windows.iter().position(|(w, _)| w.window_id() == id)?;
        Some(r.windows.remove(index).1)
    });
    let Some(closed) = closed else { return };
    let tasks =
        closed.read(cx).ids().filter(|id| set.read(cx).owner(id, cx).is_none()).map(str::to_owned).collect::<Vec<_>>();
    AgentsStore::global(cx).update(cx, |s, cx| {
        for id in tasks {
            s.forget_detached(&id, cx);
        }
    });
}

fn close(handle: AnyWindowHandle, cx: &mut App) {
    let _ = handle.update(cx, |_, w, _| w.remove_window());
}

fn reconcile(cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    let store = AgentsStore::global(cx);
    for (handle, view) in set.read(cx).windows.clone() {
        if view.update(cx, |w, cx| w.retain(|id, cx| store.read(cx).is_detached(id), cx)) {
            close(handle, cx);
        }
    }
}

fn activate(window: &Window) {
    if std::env::var_os("MCP_APP_DESKTOP_BRIDGE_PORT").is_none() {
        window.activate_window();
    }
}

fn bring_main(main: AnyWindowHandle, cx: &mut App) {
    let _ = main.update(cx, |_, window, cx| {
        if !inser_ui::mode::AppMode::is_agents(cx) {
            window.dispatch_action(Box::new(inser_ui::actions::SwitchToAgents), cx);
        }
        activate(window);
    });
}

fn main_blocked(cx: &mut App) -> bool {
    if crate::app_update::screen_shown(cx) || crate::harness_update::screen_shown(cx) {
        return true;
    }
    let dialogs = crate::dialogs::Dialogs::global(cx);
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    s.adding_project || s.palette_open || s.worktrees.is_some() || s.delivery.is_some() || dialogs.read(cx).open.is_some()
}

fn main_command(command: impl FnOnce(&mut Window, &mut App) + 'static, cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    let main = set.read(cx).main;
    cx.defer(move |cx| {
        let _ = main.update(cx, |_, w, cx| {
            activate(w);
            if !main_blocked(cx) {
                command(w, cx);
            }
        });
    });
}

fn focus_detached(task: &str, cx: &mut App) {
    let Some((handle, view)) = registry(cx).and_then(|r| r.read(cx).owner(task, cx)) else { return };
    let _ = handle.update(cx, |_, window, cx| {
        view.update(cx, |w, cx| w.select(task, window, cx));
        activate(window);
    });
}

struct SessionSearch {
    task: String,
    passage: inser_agents::search::Passage,
    source: String,
    version: inser_agents::search::ThreadVersion,
}

impl SessionSearch {
    fn current(&self, store: &AgentsStore) -> bool {
        store.session_query == self.source && store.tasks.contains_key(&self.task)
            && self.version == inser_agents::search::ThreadVersion::read(store, &self.task)
            && (store.is_detached(&self.task) || (store.view == View::Sessions && store.shown_panes().get(store.active_pane()) == Some(&self.task)))
    }
}

/// Le lecteur ouvert reçoit la recherche dès la fin du clic. Un lecteur neuf
/// la prend au montage, même si la fenêtre n'a aucune animation en cours.
pub(crate) fn find_passage(task: &str, passage: inser_agents::search::Passage, cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    let main = set.read(cx).main;
    let handle = set.read(cx).owner(task, cx).map_or(main, |(h, _)| h);
    let store = AgentsStore::global(cx);
    let search = SessionSearch {
        task: task.to_owned(), passage, source: store.read(cx).session_query.clone(),
        version: inser_agents::search::ThreadVersion::read(store.read(cx), task),
    };
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, w, cx| {
            if !search.current(store.read(cx)) {
                return;
            }
            if handle != main {
                if let Some((owner, tab)) = set.read(cx).owner(&search.task, cx)
                    && owner == handle
                {
                    tab.update(cx, |v, cx| {
                        if v.active_id() != search.task {
                            v.select(&search.task, w, cx);
                        }
                        v.find_text(Some(&search.passage), w, cx);
                    });
                }
            } else if !main_blocked(cx) {
                if let Some(view) = set.read(cx).readers.get(&search.task).and_then(|r| r.view.upgrade()) {
                    view.update(cx, |t, cx| t.find_passage(&search.passage, w, cx));
                } else {
                    set.update(cx, |r, _| r.search = Some(search));
                }
            }
        });
    });
}

fn reveal_decision(task: String, target: Option<inser_agents::attention::AttentionKey>, cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    let main = set.read(cx).main;
    let store = AgentsStore::global(cx);
    if !store.read(cx).waiting(&task) {
        return;
    }
    let owner = set.read(cx).owner(&task, cx);
    let handle = owner.as_ref().map_or(main, |(h, _)| *h);
    if handle == main {
        bring_main(main, cx);
    }
    let _ = handle.update(cx, |_, w, cx| {
        if let Some((_, view)) = owner {
            view.update(cx, |v, cx| v.reveal_decision(&task, w, cx));
            activate(w);
        }
        // GPUI dépile les rappels avant le dessin. Laisser passer une image
        // pour que le nouveau fil s'abonne, puis vérifier qu'il est toujours actif.
        w.on_next_frame(move |w, _| {
            w.on_next_frame(move |_, cx| {
                let s = store.read(cx);
                let active = if handle == main {
                    s.view == View::Sessions && s.shown_panes().get(s.active_pane()) == Some(&task)
                } else {
                    set.read(cx).owner(&task, cx).is_some_and(|(h, v)| h == handle && v.read(cx).active_id() == task)
                };
                if active && s.waiting(&task) {
                    match target {
                        Some(k) if s.session_connected(&task) && s.draft_profile()==k.profile &&
                            (s.cards.get(&k.request).is_some_and(|c|k.matches_card(c)) ||
                             s.questions.get(&k.request).is_some_and(|q|k.matches_question(q))) => {
                            ThreadNav::global(cx).update(cx,|n,cx|n.request_exact(k,cx));
                        }
                        Some(_) => (),
                        None => ThreadNav::global(cx).update(cx, |n, cx| n.request_decision(&task, cx)),
                    }
                }
            })
        });
    });
}

/// Tests : la fenêtre détachée qui montre `task`, et sa fiche.
#[cfg(test)]
pub(crate) fn detached_panel(task: &str, cx: &App) -> Option<(AnyWindowHandle, Entity<crate::session_panel::SessionPanelView>)> {
    let (handle, window) = registry(cx)?.read(cx).owner(task, cx)?;
    Some((handle, window.read(cx).panel_view()))
}

pub(crate) fn move_to_new_window(task: &str, window: &mut Window, cx: &mut App) {
    let n = registry(cx).map_or(0, |set| set.read(cx).windows.len());
    let offset = px(28. * (1 + n % 5) as f32);
    let at = drag::screen_bounds(window, cx).center() + point(offset, offset);
    let task = task.to_owned();
    cx.defer(move |cx| open(&task, at, cx));
}

pub(crate) fn move_to_main_window(task: &str, _: &mut Window, cx: &mut App) {
    let task = task.to_owned();
    cx.defer(move |cx| dock(&task, None, cx));
}

fn dock(task: &str, target: Option<(usize, Option<SessionEdge>)>, cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    let main = set.read(cx).main;
    if main_blocked(cx) {
        bring_main(main, cx);
        return;
    }
    if cx.windows().contains(&main) && AgentsStore::global(cx).update(cx, |s, cx| match target {
        Some((at, edge)) => s.dock_session_at(task, at, edge, cx),
        None => s.dock_session(task, None, cx),
    }) {
        if set.read(cx).owner(task, cx).is_some() {
            remember_position(&set, task, cx);
        }
        bring_main(main, cx);
    }
}

fn open(task: &str, at: Point<Pixels>, cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    let store = AgentsStore::global(cx);
    if !store.read(cx).can_move_session(task) {
        return;
    }
    let old = set.read(cx).owner(task, cx);
    let (display, bounds) = drag::detached_bounds(at, cx);
    remember_position(&set, task, cx);
    let Some((handle, view)) = window::open(task, display, bounds, cx) else {
        set.update(cx, |r, _| {
            if let Some(reader) = r.readers.get_mut(task) {
                reader.transfer = None;
            }
        });
        toast(
            cx,
            tr(
                "Could not open a window. The session stayed in place.",
                "Ouverture impossible. La session est restée en place.",
            ),
            Tone::Error,
            Default::default(),
        );
        return;
    };
    if old.is_none() && !store.update(cx, |s, cx| s.detach_session(task, cx)) {
        close(handle, cx);
        return;
    }
    set.update(cx, |r, _| r.windows.push((handle, view)));
    if let Some((source, source_view)) = old {
        remove_tab(source, source_view, task, cx);
    }
}

fn remove_tab(handle: AnyWindowHandle, view: Entity<SessionWindow>, task: &str, cx: &mut App) {
    if view.update(cx, |w, cx| w.retain(|id, _| id != task, cx)) {
        close(handle, cx);
    }
}

fn join(task: &str, into: AnyWindowHandle, slot: Option<usize>, cx: &mut App) {
    let Some(set) = registry(cx) else { return };
    let Some((_, view)) = set.read(cx).windows.iter().find(|(h, _)| *h == into).cloned() else { return };
    let old = set.read(cx).owner(task, cx);
    let store = AgentsStore::global(cx);
    if !store.read(cx).can_move_session(task) {
        return;
    }
    let moved = into.update(cx, |_, window, cx| {
        if old.is_none() && !store.update(cx, |s, cx| s.detach_session(task, cx)) {
            return false;
        }
        if old.as_ref().is_none_or(|(w, _)| *w != into) {
            remember_position(&set, task, cx);
        }
        view.update(cx, |w, cx| w.insert(task, slot, window, cx));
        activate(window);
        true
    });
    if let Some((source, source_view)) = old
        && source != into
        && moved.unwrap_or(false)
    {
        remove_tab(source, source_view, task, cx);
    }
}

fn preview(target: Option<Target>, cx: &mut App) {
    if let Some(set) = registry(cx)
        && set.read(cx).preview != target
    {
        set.update(cx, |r, cx| {
            r.preview = target;
            cx.notify();
        });
    }
}

fn cancel_drag(cx: &mut App) {
    preview(None, cx);
}

pub(crate) fn inbox_preview(window: &Window, cx: &App) -> Option<crate::session_list::InboxDrop> {
    match placement::current(window, cx) {
        Some(Zone::Inbox(target)) => Some(target),
        _ => None,
    }
}

fn track_drag(
    item: &drag::Item, source: AnyWindowHandle, position: Point<Pixels>, finished: bool,
    inbox: Option<Entity<crate::session_list::SessionList>>, cx: &mut App,
) {
    let Some(set) = registry(cx) else { return };
    let main = set.read(cx).main;
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    let valid = match item {
        drag::Item::Task { id, grip } => s.can_move_session(id)
            && (source == main || set.read(cx).owner(id, cx).is_some_and(|(w, _)| w == source))
            && grip.is_none_or(|i| {
                s.view == View::Sessions && (i == 0 || s.is_split()) && s.panes.get(i).is_some_and(|task| task == id.as_str())
            }),
        drag::Item::Draft { slot, index } => source == main && s.view == View::Sessions
            && s.has_draft_pane() && s.draft_slot(*index) == Some(*slot),
    };
    if !valid || !cx.windows().contains(&source) {
        cancel_drag(cx);
        return;
    }
    let target = placement::target(item, source, position, inbox.as_ref(), cx);
    if !finished {
        preview(target, cx);
        return;
    }
    cancel_drag(cx);
    let Some(Target { window, zone }) = target else { return };
    match (zone, item) {
        (Zone::Inbox(target), drag::Item::Task { id, .. }) => {
            if let Some(list) = inbox {
                list.update(cx, |list, cx| list.drop_inbox_card(id, target, cx));
            }
        }
        (Zone::Pane { from: Some(from), to, edge, .. }, _) => store.update(cx, |s, cx| {
            let layout = edge.map_or(s.layout, SessionEdge::layout);
            s.move_pane(from, to, layout, cx);
        }),
        (Zone::Pane { from: None, to, edge, .. }, drag::Item::Task { id, .. }) => dock(id, Some((to, edge)), cx),
        (Zone::Main, drag::Item::Task { id, .. }) => dock(id, None, cx),
        (Zone::Tab(slot), drag::Item::Task { id, .. }) => join(id, window, slot, cx),
        (Zone::Outside, drag::Item::Task { id, .. }) => open(id, position, cx),
        (_, drag::Item::Draft { .. }) => {}
    }
}
