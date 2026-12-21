//! Ouvrir la colonne depuis le fil (port de `review/open.ts`, lot 4, AC-4.2 ; lots B et C) : un
//! lien `fichier:ligne` ouvre l'onglet Fichiers de sa session sur l'aperçu, à la ligne ; une ligne
//! de sous-agent, l'onglet Agents sur sa fiche ; une ligne de mission, l'onglet Mission sur cet
//! appel. La colonne s'ouvre et le volet de la session devient actif. Le chemin part tel quel au
//! harness (`harness_read_file`) ; son refus s'affiche dans l'aperçu.

use gpui_kit::App;

use super::files::TaskFiles;
use super::links::FileTarget;
use super::tabs::{ReviewTab, ReviewTabs};
use crate::store::AgentsStore;

/// Un lien du fil : l'aperçu du fichier dans l'onglet Fichiers de `task_id`.
pub fn open_file_link(task_id: &str, target: &FileTarget, cx: &mut App) {
    if !ReviewTab::Files.offered(cx) {
        return;
    }
    ReviewTabs::global(cx).update(cx, |t, cx| t.show(task_id, ReviewTab::Files, cx));
    show_column(task_id, cx);
    TaskFiles::global(cx).update(cx, |f, cx| f.open_file(task_id, &target.path, target.line, cx)).detach();
}

/// Affiche uniquement les octets relus et rapprochés du commit lors du clic.
pub fn open_review_snapshot(
    task_id: &str,
    ticket: u64,
    revision: String,
    file: crate::harness::TaskFile,
    line: Option<u32>,
    cx: &mut App,
) -> bool {
    if !ReviewTab::Files.offered(cx)
        || !TaskFiles::global(cx).update(cx, |f, cx| f.show_review(task_id, ticket, revision, file, line, cx))
    {
        return false;
    }
    ReviewTabs::global(cx).update(cx, |t, cx| t.show(task_id, ReviewTab::Files, cx));
    show_column(task_id, cx);
    true
}

/// Une ligne de sous-agent : l'onglet Agents de sa session, sur sa fiche (ou la liste).
pub fn open_agents(task_id: &str, agent: Option<&str>, cx: &mut App) {
    open_agents_at(task_id, agent, None, cx);
}

/// Un id de sous-agent peut être réutilisé. La destination garde le tour du départ observé.
pub fn open_agents_at(task_id: &str, agent: Option<&str>, turn: Option<u32>, cx: &mut App) {
    let tab = ReviewTab::Agents { agent: agent.map(str::to_string), turn };
    if !tab.offered(cx) {
        return;
    }
    ReviewTabs::global(cx).update(cx, |t, cx| t.show(task_id, tab, cx));
    show_column(task_id, cx);
}

/// Une ligne de mission : l'onglet Mission de sa session, sur cet appel.
pub fn open_mission(task_id: &str, call: &str, turn: Option<i64>, cx: &mut App) {
    let tab = ReviewTab::Mission { call: Some(call.to_string()), turn };
    if !tab.offered(cx) {
        return;
    }
    ReviewTabs::global(cx).update(cx, |t, cx| t.show(task_id, tab, cx));
    show_column(task_id, cx);
}

/// US26 : l'onglet Appareils de `task_id`, seulement si un service d'appareils est installé et
/// qu'il s'agit d'une session (une réservation appartient à une session). `false` : rien n'a
/// été ouvert.
pub fn open_devices(task_id: &str, cx: &mut App) -> bool {
    if task_id == super::tabs::NO_SESSION || !ReviewTab::Devices.offered(cx) {
        return false;
    }
    ReviewTabs::global(cx).update(cx, |t, cx| t.show(task_id, ReviewTab::Devices, cx));
    show_column(task_id, cx);
    true
}

/// La colonne de droite ouverte, le volet de la session actif.
fn show_column(task_id: &str, cx: &mut App) {
    AgentsStore::global(cx).update(cx, |s, cx| s.set_session_context(task_id, true, cx));
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::review::files::PreviewState;
    use crate::review::links::file_link;
    use crate::review::tabs::active_tab;
    use crate::review::test_env::*;
    use crate::store::{Layout, View};

    const TASK: &str = "desk-1795942800000-abc123";

    #[gpui_kit::test]
    fn bash_ecarte_les_onglets_et_les_liens_non_pris_en_charge(cx: &mut TestAppContext) {
        use crate::review::tabs::{TabSet, home_tabs};
        let store = fresh_with(cx, options());
        let tabs = cx.update(ReviewTabs::global);
        let files = ReviewTab::Files;
        let shell = ReviewTab::Terminal { id: 8 };
        let set = TabSet { open: vec![files.clone(), ReviewTab::Changes, shell.clone(), ReviewTab::Side], active: 3 };
        for protocol in [1, 2, 4] {
            act(&store, cx, |s, _| s.rpc_protocol = Some(protocol));
            assert!(cx.update(|cx| set.available(cx)).is_none());
        }
        act(&store, cx, |s, _| {
            s.bash = true;
            s.context_open = false;
        });
        cx.update(|cx| {
            let shown = set.available(cx).unwrap();
            assert_eq!(shown.open, [ReviewTab::Changes, ReviewTab::Side]);
            assert_eq!(active_tab(&shown), &ReviewTab::Side);
            let stale = TabSet { open: vec![files.clone(), shell], active: 0 };
            assert_eq!(stale.available(cx), Some(home_tabs()));
            open_file_link(TASK, &file_link("README.md#L3").unwrap(), cx);
            open_agents(TASK, None, cx);
            open_mission(TASK, "appel", Some(1), cx);
            tabs.update(cx, |t, cx| t.show(TASK, files, cx));
        });
        assert!(!read(&store, cx, |s| s.context_open));
        assert!(tabs.read_with(cx, |t, _| t.sets.is_empty()));
        assert!(mock(cx).calls_to("harness_read_file").is_empty());
    }
    const OTHER: &str = "desk-1795942900000-def456";

    fn two_panes(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext) {
        act(s, cx, |s, _| {
            s.view = View::Sessions;
            s.layout = Layout::Cols;
            s.panes = vec![OTHER.into(), TASK.into()];
            s.active = 0;
            s.context_open = false;
        });
    }

    fn active(cx: &mut TestAppContext) -> ReviewTab {
        let tabs = cx.update(ReviewTabs::global);
        tabs.read_with(cx, |t, _| active_tab(&t.tabs(TASK)).clone())
    }

    /// « ouvre l'aperçu à la ligne, dans la colonne de la session du lien »
    #[gpui_kit::test]
    async fn apercu_a_la_ligne(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        connected(&s, cx).await;
        let m = mock(cx);
        let started = m.real_call(
            "harness_start",
            serde_json::json!({"attachments": [], "consigne": "x", "taskId": TASK, "repo": "C:/Projets/inser", "engine": "claude", "placement": "worktree", "permissionMode": "auto"}),
        );
        settle(cx);
        started.await.expect("démarrée");
        settle(cx);
        two_panes(&s, cx);
        cx.update(|cx| open_file_link(TASK, &file_link("README.md#L3").unwrap(), cx));
        assert_eq!(read(&s, cx, |s| (s.context_open, s.active)), (true, 1));
        assert_eq!(active(cx), ReviewTab::Files);
        settle(cx);
        let files = cx.update(TaskFiles::global);
        let p = files.read_with(cx, |f, _| f.files_of(TASK).preview.clone()).unwrap();
        assert_eq!((p.path.as_str(), p.line), ("README.md", Some(3)));
        assert!(matches!(p.state, PreviewState::Ready { .. }));
        cx.update(|cx| open_file_link(TASK, &file_link("file:///C:/Windows/win.ini").unwrap(), cx));
        settle(cx);
        let p = files.read_with(cx, |f, _| f.files_of(TASK).preview.clone()).unwrap();
        assert!(matches!(p.state, PreviewState::Error { ref error, .. } if error == "C:/Windows/win.ini est hors du dossier de la tâche"));
    }

    /// « US26 : l'onglet Appareils s'ouvre dans la colonne de sa session seulement avec un service
    /// d'appareils, jamais sans session »
    #[gpui_kit::test]
    fn us26_onglet_appareils_de_la_session_seulement_avec_service(cx: &mut TestAppContext) {
        use crate::review::tabs::{NO_SESSION, set_devices_offered};
        let s = fresh_with(cx, options());
        two_panes(&s, cx);
        assert!(!cx.update(|cx| open_devices(TASK, cx)), "sans service, rien ne s'ouvre");
        assert!(!read(&s, cx, |s| s.context_open));
        assert!(cx.update(ReviewTabs::global).read_with(cx, |t, _| t.sets.is_empty()));
        cx.update(|cx| set_devices_offered(true, cx));
        assert!(!cx.update(|cx| open_devices(NO_SESSION, cx)), "une réservation appartient à une session");
        assert!(cx.update(|cx| open_devices(TASK, cx)));
        assert_eq!(read(&s, cx, |s| (s.context_open, s.active)), (true, 1));
        assert_eq!(active(cx), ReviewTab::Devices);
        // L'autre session n'a rien reçu.
        let other = cx.update(ReviewTabs::global).read_with(cx, |t, _| t.sets.contains_key(OTHER));
        assert!(!other);
    }

    /// « une ligne de sous-agent ouvre sa fiche dans l'onglet Agents de sa session »
    #[gpui_kit::test]
    fn fiche_de_sous_agent(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        two_panes(&s, cx);
        cx.update(|cx| open_agents(TASK, Some("toolu_1-1"), cx));
        assert_eq!(read(&s, cx, |s| (s.context_open, s.active)), (true, 1));
        assert_eq!(active(cx), ReviewTab::Agents { agent: Some("toolu_1-1".into()), turn: None });
        // Deux tours peuvent réutiliser le même id, jusque dans un onglet déjà ouvert.
        for turn in [5, 4, 5] {
            cx.update(|cx| super::open_agents_at(TASK, Some("toolu_1-1"), Some(turn), cx));
            assert_eq!(active(cx), ReviewTab::Agents { agent: Some("toolu_1-1".into()), turn: Some(turn) });
        }
        cx.update(|cx| open_agents(TASK, None, cx));
        assert_eq!(active(cx), ReviewTab::Agents { agent: None, turn: None });
    }
}
