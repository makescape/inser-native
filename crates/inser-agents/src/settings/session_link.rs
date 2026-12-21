//! Port de `settings/sessionLink.ts` — une tâche nommée par le harness (carte, fait, événement du
//! journal), telle que les pages de suivi la montrent et l'ouvrent : un chat latéral, caché de la
//! liste, se rattache à sa session mère.

use gpui_kit::App;

use crate::review::side::SideChats;
use crate::review::tabs::{ReviewTab, ReviewTabs};
use crate::search::project_name;
use crate::store::AgentsStore;

use super::follow::session_of;

/// Ce que les pages de suivi montrent d'une tâche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    /// La session à ouvrir (la mère d'un chat latéral).
    pub session: String,
    pub side: bool,
    /// La fenêtre connaît la session : elle peut l'ouvrir.
    pub known: bool,
    /// Titre de la session, sinon l'identifiant de la tâche.
    pub title: String,
    pub project: Option<String>,
    /// Le dossier de la tâche elle-même.
    pub repo: Option<String>,
}

/// La session mère d'un chat latéral, lue au catalogue du store.
pub fn side_of(store: &AgentsStore) -> impl Fn(&str) -> Option<String> + '_ {
    move |id| store.catalog.get(id).and_then(|e| e.side.clone())
}

/// [`TaskInfo`] d'une tâche, lue dans le store.
pub fn task_info(store: &AgentsStore, task_id: &str) -> TaskInfo {
    let session = session_of(side_of(store), task_id);
    let task = store.tasks.get(&session.id);
    TaskInfo {
        known: task.is_some(),
        title: if task.is_some() { store.title_of(&session.id) } else { task_id.to_string() },
        project: task.map(|t| project_name(&t.task_id, &t.repo)),
        repo: store.tasks.get(task_id).or(task).map(|t| t.repo.clone()),
        side: session.side,
        session: session.id,
    }
}

/// Ouvre la session d'une tâche ; pour un chat latéral, sa mère avec l'onglet « Chat latéral »
/// et le panneau de contexte ouvert. Une session inconnue : rien.
pub fn open_task(task_id: &str, cx: &mut App) {
    let store = AgentsStore::global(cx);
    let info = task_info(store.read(cx), task_id);
    if !info.known {
        return;
    }
    store.update(cx, |s, cx| s.open_session(&info.session, false, cx));
    if info.side {
        SideChats::global(cx).update(cx, |chats, cx| chats.select(&info.session, task_id, cx));
        let tabs = ReviewTabs::global(cx);
        tabs.update(cx, |t, cx| t.show(&info.session, ReviewTab::Side, cx));
        store.update(cx, |s, cx| s.set_session_context(&info.session, true, cx));
    }
}
