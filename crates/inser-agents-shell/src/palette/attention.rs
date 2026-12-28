//! Le Board et la palette partagent le compteur et la clé de chaque demande.
//! Les entrées d’attention sont des actions. Les sessions restent uniques, y compris dans les archives.

use gpui_kit::App;
use inser_agents::attention::{AttentionKind, AttentionStore, KEY_PREFIX, activate_alert};
use inser_agents::derive::repo_name;
use inser_agents::palette::{PaletteAction, PaletteIcon, PaletteRow};
use inser_agents::search::PaletteKind;
use inser_core::i18n::tr;
use inser_core::tr_format;

/// La clé de la ligne qui ouvre le Board sur « À traiter ».
pub(crate) const FILTER_KEY: &str = "attention:filter";

/// Le groupe des lignes d'attention.
fn group() -> &'static str {
    tr("Needs attention", "À traiter")
}

/// Une ligne de l'attention (clé `attn:v1:…` ou le filtre).
pub(crate) fn is_attention(key: &str) -> bool {
    key == FILTER_KEY || key.starts_with(KEY_PREFIX)
}

/// Les lignes à ajouter aux actions : le filtre et son compteur, puis chaque demande, par clé distincte de celle de la session.
pub(crate) fn rows(cx: &App) -> Vec<PaletteRow> {
    let Some(store) = AttentionStore::try_global(cx) else {
        return Vec::new();
    };
    let a = store.read(cx);
    let count = a.count();
    if a.items().is_empty() {
        return Vec::new();
    }
    let mut out = vec![PaletteRow {
        kind: PaletteKind::Action,
        key: FILTER_KEY.into(),
        group: group(),
        label: tr("Needs attention", "À traiter").into(),
        texts: vec!["attention inbox reminders rappels décisions échéances".into()],
        session: None,
        icon: PaletteIcon::Lucide("CircleAlert"),
        hint: Some(count.to_string()),
        status: None,
        action: PaletteAction::ShowBoard,
    }];
    for item in a.active() {
        let project = repo_name(&item.source.project);
        out.push(PaletteRow {
            kind: PaletteKind::Action,
            key: item.id.clone(),
            group: group(),
            label: tr_format!("{} · {}", "{} · {}", item.kind().label(), item.source.title),
            texts: vec![project.clone(), item.kind().label().into(), group().into()],
            session: None,
            icon: PaletteIcon::Lucide(match item.kind() {
                AttentionKind::Due => "CalendarClock",
                AttentionKind::Permission | AttentionKind::Question => "CircleAlert",
                _ => "TriangleAlert",
            }),
            hint: Some(project),
            status: None,
            action: PaletteAction::ShowBoard,
        });
    }
    out
}

/// Lance une ligne d'attention : le filtre ouvre le Board, une clé passe par la même activation
/// que les avis système (relecture de l'état courant, aucune réponse).
pub(crate) fn run(key: &str, cx: &mut App) {
    if key == FILTER_KEY {
        let store = AttentionStore::global(cx);
        store.update(cx, |s, cx| s.set_filter(true, cx));
        let agents = inser_agents::store::AgentsStore::global(cx);
        agents.update(cx, |s, cx| s.show_board(cx));
    } else {
        activate_alert(key, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, TestAppContext};
    use inser_agents::backlog::Due;
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::mock::{MockHarness, MockOptions};
    use inser_agents::harness::{Card, HarnessClient, RequestKind, set_harness_client};
    use inser_agents::palette::SessionStatus;
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{AgentsStore, HarnessLink, View};
    use inser_agents::zone::FixedZone;

    use super::super::PaletteDialog;
    use super::*;

    const T0: i64 = 1_797_400_000_000;
    const A: &str = "desk-1795940000000-aaaaaa";
    const C: &str = "desk-1795942000000-cccccc";

    // T183 : même compteur que le Board, même clé que les avis ; une session en attente garde sa
    // seule ligne de session ; la recherche `#` des archives est préservée ; activer une échéance
    // ouvre le Board filtré, rien n'est répondu.
    #[gpui_kit::test]
    fn attention_palette_compteur_partage_cle_commune_et_archives(cx: &mut TestAppContext) {
        let mock = MockHarness::new(MockOptions::instant());
        let (store, attention) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                for id in [A, C] {
                    s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({
                        "taskId": id, "repo": "/synth/app", "engine": "claude", "instance": "claude", "state": "idle"
                    })).unwrap());
                }
                s.catalog.entry(C.into()).or_default().archived = Some(1);
                s.cards.insert(
                    "card-1".into(),
                    Card {
                        root: None,
                        id: "card-1".into(),
                        task_id: A.into(),
                        turn: 1,
                        kind: RequestKind::Tool,
                        name: "run_code".into(),
                        summary: String::new(),
                        input: serde_json::json!({}),
                        groupable: true,
                        taint: None,
                        secret_request: None,
                    },
                );
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let attention = AttentionStore::global(cx);
            attention.update(cx, |a, cx| {
                a.set_zone(Rc::new(FixedZone(60)));
                a.set_clock(Rc::new(|| T0), cx);
            });
            let id = store
                .update(cx, |s, cx| s.add_backlog_task("/synth/app", "Préparer la démo", "", cx))
                .expect("tâche");
            store
                .update(cx, |s, cx| {
                    s.set_backlog_due(&id, Some(Due::at(T0 - 60_000, &FixedZone(60))), cx)
                })
                .expect("échéance");
            store.update(cx, |s, _| s.palette_open = true);
            (store, attention)
        });
        cx.run_until_parked();
        let (count, due_key) = attention.read_with(cx, |a, _| {
            (
                a.count(),
                a.items()
                    .iter()
                    .find(|i| i.kind() == AttentionKind::Due)
                    .map(|i| i.id.clone())
                    .expect("échéance"),
            )
        });
        assert_eq!(count, 2);
        let (dialog, cx) = cx.add_window_view(PaletteDialog::new);
        dialog.update_in(cx, |p, w, cx| {
            let filter = p.rows.iter().find(|r| r.key == FILTER_KEY).expect("compteur");
            assert_eq!(filter.hint.as_deref(), Some("2"), "même compteur que le Board");
            let due = p.rows.iter().find(|r| r.key == due_key).expect("échéance");
            assert_eq!(due.key, due_key, "même clé que l'avis système");
            assert_eq!(due.label, "Due · Préparer la démo");
            assert!(due.session.is_none());
            // Une action par élément et une seule ligne de session, même en attente.
            let keys: Vec<_> = p
                .rows
                .iter()
                .filter(|r| r.key.starts_with(KEY_PREFIX))
                .map(|r| &r.key)
                .collect();
            assert_eq!(keys.len(), 2);
            assert!(attention.read(cx).active().all(|i| keys.contains(&&i.id)));
            assert_eq!(p.rows.iter().filter(|r| r.session.as_deref() == Some(A)).count(), 1);
            let waiting = p
                .rows
                .iter()
                .find(|r| r.session.as_deref() == Some(A))
                .expect("session");
            assert_eq!(waiting.status, Some(SessionStatus::Waiting));
            // `#` cherche toujours dans les archives, sans ligne d'attention.
            p.set_query("#".into(), cx);
            let found: Vec<_> = p.found.iter().map(|&i| p.rows[i].clone()).collect();
            assert!(found.iter().any(|r| r.session.as_deref() == Some(C)), "archive trouvée");
            assert!(found.iter().all(|r| !is_attention(&r.key)));
            p.set_query(String::new(), cx);
            let at = p
                .found
                .iter()
                .position(|&i| p.rows[i].key == due_key)
                .expect("échéance listée");
            p.accept(at, w, cx);
        });
        cx.run_until_parked();
        let (open, view, cards) = store.read_with(cx, |s, _| (s.palette_open, s.view, s.cards.len()));
        assert_eq!((open, view, cards), (false, View::Board, 1));
        assert!(
            attention.read_with(cx, |a, _| a.filter()),
            "Board filtré sur « À traiter »"
        );
        assert!(mock.calls_to("harness_answer").is_empty());
    }
}
