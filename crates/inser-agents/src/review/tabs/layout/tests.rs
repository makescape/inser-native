use crate::persist::{set_storage, Storage};
use crate::review::tabs::{active_tab, move_tab, show_tab, tab_key, ReviewTab, ReviewTabs, TabKind, TabSet};
use gpui_kit::{App, AppContext, Entity, TestAppContext};
use super::{Scope, watch};

fn local(id: &str, _: &App) -> Option<Scope> {
    matches!(id, "verger" | "jardin").then(|| Scope::new("kernel-a", id, &format!("/tests/{id}"), 1))
}

fn restart(cx: &mut TestAppContext) -> Entity<ReviewTabs> {
    cx.update(|cx| {
        let tabs = cx.new(|_| ReviewTabs::default());
        watch(&tabs, local, cx);
        tabs.update(cx, |tabs, cx| {
            for id in ["verger", "jardin"] {
                tabs.bind(id, local(id, cx).unwrap(), cx);
            }
        });
        tabs
    })
}

fn order(tabs: &ReviewTabs, id: &str) -> (Vec<&'static str>, usize) {
    let set = tabs.tabs(id);
    (set.open.iter().map(ReviewTab::kind).collect(), set.active)
}

#[gpui_kit::test]
fn dev_ins_264_deux_dispositions_distinctes_apres_relance(cx: &mut TestAppContext) {
    cx.update(|cx| set_storage(cx, Storage::memory()));
    let first = restart(cx);
    first.update(cx, |tabs, cx| {
        tabs.open_terminal("verger", cx);
        tabs.show("verger", ReviewTab::Preview { id: 77 }, cx);
        tabs.apply("verger", |set| move_tab(set, "preview-77", 1), cx);
        tabs.open_terminal("jardin", cx);
        tabs.show("jardin", ReviewTab::Preview { id: 78 }, cx);
        tabs.select("jardin", 1, cx);
    });
    let before = first.read_with(cx, |tabs, _| (order(tabs, "verger"), order(tabs, "jardin")));
    assert_eq!(before.0, (vec!["changes", "preview", "terminal"], 1));
    assert_eq!(before.1, (vec!["changes", "terminal", "preview"], 1));
    drop(first);
    restart(cx).read_with(cx, |tabs, _| {
        assert_eq!((order(tabs, "verger"), order(tabs, "jardin")), before);
        for id in ["verger", "jardin"] {
            let set = tabs.tabs(id);
            assert!(set.open[1..].iter().all(|t| matches!(t, ReviewTab::Inactive { .. })));
        }
        assert_eq!(tabs.next_terminal, 1);
    });
}

#[test]
fn dev_ins_264_fichier_borne_opaque_et_lie_au_dossier() {
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::dir(dir.path());
    let scope = Scope::new("kernel-original", "verger", "/tests/prive", 1);
    let set = TabSet {
        active: 3,
        open: vec![
            ReviewTab::Files,
            ReviewTab::Agents { agent: Some("delegue-prive".into()), turn: Some(233) },
            ReviewTab::Mission { call: Some("appel-prive".into()), turn: Some(233) },
            ReviewTab::Terminal { id: 9838 },
            ReviewTab::Preview { id: 6821 },
            ReviewTab::Side,
            ReviewTab::Devices,
        ],
    };
    scope.save(&store, &set).unwrap();
    let raw = store.get(&scope.key).unwrap();
    assert!(!scope.key.contains("verger") && !scope.key.contains("kernel"));
    let encoded = serde_json::from_str::<serde_json::Value>(&raw).unwrap();
    assert_eq!(encoded, serde_json::json!({
        "version":1, "place":scope.place, "active":3,
        "tabs":["files","agents","mission","terminal","preview","side","devices"]
    }));
    let again = Scope::new("kernel-original", "verger", "/tests/prive", 19);
    let restored = again.load(&store).unwrap();
    assert_eq!(restored.active, 3);
    assert!(restored.open.iter().all(|tab| matches!(tab, ReviewTab::Inactive { .. })));
    for other in [
        Scope::new("bash-original", "verger", "/tests/prive", 1),
        Scope::new("kernel-original", "verger", "/tests/autre", 1),
        Scope::new("kernel-original", "jardin", "/tests/prive", 1),
        Scope::new("kernel-autre", "verger", "/tests/prive", 1),
    ] {
        store.set(&other.key, &raw).unwrap();
        assert!(other.load(&store).is_none());
    }
}

#[test]
fn dev_ins_264_disposition_ambigue_ou_incomplete_ecartee_en_entier() {
    use serde_json::json;
    let scope = Scope::new("kernel-a", "verger", "/test", 1);
    let store = Storage::memory();
    for (tools, active) in [
        (vec![], 0), (vec!["files", "files"], 0), (vec!["changes", "home"], 2),
        (vec!["terminal", "commande"], 0), (vec!["preview"; super::MAX_TABS + 1], 0),
    ] {
        store.set_json(&scope.key, &json!({
            "version":1, "place":scope.place, "tabs":tools, "active":active
        })).unwrap();
        assert!(scope.load(&store).is_none());
    }
    let record = json!({"version":1, "place":scope.place, "tabs":["terminal"], "active":0});
    for (field, extra) in [("version", json!(2)), ("url", json!("adresse")), ("command", json!("texte"))] {
        let mut bad = record.clone();
        bad[field] = extra;
        store.set_json(&scope.key, &bad).unwrap();
        assert!(scope.load(&store).is_none());
    }
    store.set(&scope.key, "{").unwrap();
    assert!(scope.load(&store).is_none());
    store.set(&scope.key, &(record.to_string() + &" ".repeat(super::MAX_BYTES as usize))).unwrap();
    assert!(scope.load(&store).is_none());
}

#[gpui_kit::test]
fn dev_ins_264_reouvrir_une_place_fermer_et_relancer(cx: &mut TestAppContext) {
    cx.update(|cx| set_storage(cx, Storage::memory()));
    let tabs = restart(cx);
    tabs.update(cx, |tabs, cx| {
        tabs.open_terminal("verger", cx);
        tabs.open_terminal("verger", cx);
        tabs.show("verger", ReviewTab::Preview { id: 5 }, cx);
        tabs.select("verger", 2, cx);
    });
    restart(cx).update(cx, |tabs, cx| {
        let before = tabs.tabs("verger");
        let second = active_tab(&before).clone();
        assert_ne!(tab_key(&before.open[1]), tab_key(&second));
        let id = tabs.open_terminal("verger", cx);
        let set = tabs.tabs("verger");
        assert_eq!(set.open.len(), 4);
        assert_eq!(set.open[1], before.open[1]);
        assert_eq!(active_tab(&set), &ReviewTab::Terminal { id });
        assert!(tabs.inactive_target("verger", &second, cx).is_none());
        tabs.select("verger", 3, cx);
        tabs.show("verger", ReviewTab::Preview { id: 6 }, cx);
        assert_eq!(tabs.tabs("verger").open.len(), 4);
        tabs.close("verger", "preview-6", cx);
        tabs.close("verger", &tab_key(&before.open[1]), cx);
    });
    restart(cx).read_with(cx, |tabs, _| {
        assert_eq!(order(tabs, "verger"), (vec!["changes", "terminal"], 1));
    });
}

#[test]
fn dev_ins_264_un_outil_unique_ne_dedouble_pas_sa_place() {
    let set = TabSet {
        active: 2,
        open: vec![ReviewTab::Changes, ReviewTab::Inactive { tool: TabKind::Files, slot: 1 }, ReviewTab::Home],
    };
    let opened = show_tab(&set, ReviewTab::Files);
    assert_eq!(opened.open, [ReviewTab::Changes, ReviewTab::Files]);
    assert_eq!(opened.active, 1);
}

#[gpui_kit::test]
fn dev_ins_264_la_carte_choisie_avant_l_affichage_prime_sur_l_ancienne_selection(cx: &mut TestAppContext) {
    cx.update(|cx| set_storage(cx, Storage::memory()));
    restart(cx).update(cx, |tabs, cx| {
        tabs.open_terminal("verger", cx);
    });
    let tabs = cx.new(|_| ReviewTabs::default());
    tabs.update(cx, |tabs, cx| {
        tabs.show("verger", ReviewTab::Changes, cx);
        tabs.bind("verger", local("verger", cx).unwrap(), cx);
        assert_eq!(order(tabs, "verger"), (vec!["changes", "terminal"], 0));
        let old = tabs.bind("verger", Scope::new("bash-b", "verger", "/tests/verger", 3), cx).unwrap();
        assert_eq!(old.open.len(), 2);
        assert_eq!(order(tabs, "verger"), (vec!["changes"], 0));
        assert!(tabs.inactive_target("verger", &old.open[1], cx).is_none());
    });
}

#[gpui_kit::test]
fn dev_ins_264_suppression_avant_la_premiere_ouverture_et_changement_de_lien(cx: &mut TestAppContext) {
    let store = Storage::memory();
    cx.update(|cx| set_storage(cx, store.clone()));
    let saved = TabSet { open: vec![ReviewTab::Terminal { id: 5 }], active: 0 };
    let old = Scope::new("kernel-a", "verger", "/tests/verger", 1);
    let other = Scope::new("bash-b", "verger", "/tests/verger", 2);
    old.save(&store, &saved).unwrap();
    other.save(&store, &saved).unwrap();
    let tabs = cx.new(|_| ReviewTabs::default());
    tabs.update(cx, |tabs, cx| tabs.forget_session("verger", Some("kernel-a"), cx));
    assert!(old.load(&store).is_none());
    assert!(other.load(&store).is_some());
    // L'événement d'une session du même nom arrive après le retour au profil initial.
    let tabs = restart(cx);
    tabs.update(cx, |tabs, cx| {
        tabs.bind("verger", other.clone(), cx);
        tabs.new_tab("verger", cx);
    });
    assert_eq!(other.load(&store).unwrap().open.len(), 1);
    assert!(old.load(&store).is_none());
    tabs.update(cx, |tabs, cx| {
        tabs.bind("verger", old.clone(), cx);
        tabs.new_tab("verger", cx);
        tabs.forget_session("verger", Some("kernel-a"), cx);
    });
    assert!(old.load(&store).is_none());
    assert!(other.load(&store).is_some());
}
