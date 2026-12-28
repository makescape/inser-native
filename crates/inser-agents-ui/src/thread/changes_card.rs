//! La carte des changements sous le dernier tour terminé (`thread/ChangesCard.tsx`, AC-3.5) :
//! titre, total, huit fichiers au plus ; un fichier ou « Ouvrir les changements » ouvre l'onglet
//! Changements du panneau de contexte. Source : `harness_changes`, déjà au store.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use inser_agents::harness::ChangesState;
use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
use inser_agents::store::{AgentsStore, ChangesSlot};
use inser_agents::thread::changes::{changes_card, partial_text};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, size};

use super::parts::{BtnKind, th_button};
use crate::theme::{ThreadTheme, ThreadTypography as _};

/// La carte, ou rien. `done` : un tour est fini ; `turning` : un tour tourne ; `asking` : une carte attend.
pub fn changes_card_view(task_id: &str, done: bool, turning: bool, asking: bool, th: &ThreadTheme, cx: &mut App) -> Option<AnyElement> {
    if !done || turning || asking {
        return None;
    }
    let store = AgentsStore::global(cx);
    // Lus une fois sous un tour terminé ; le store les relit ensuite à chaque fin de tour.
    let Some(slot) = store.read(cx).changes.get(task_id) else {
        let task = task_id.to_string();
        let s = store.clone();
        cx.defer(move |cx| {
            let current = s.read(cx);
            if current.session_connected(&task) && !current.changes.contains_key(&task) {
                s.update(cx, |s, cx| s.load_changes(&task, cx)).detach();
            }
        });
        return None;
    };
    let card = changes_card(slot.data(), done, turning, asking);
    let th = *th;
    let t = *cx.tokens();
    let connected = store.read(cx).session_connected(task_id);
    let issue = match slot {
        _ if !connected => None,
        ChangesSlot::Error { error, .. } => Some(error.clone()),
        ChangesSlot::Ready { data } if data.state == ChangesState::FolderMissing => Some(tr_format!("Folder not found · {}", "Dossier introuvable · {}", data.repo)),
        _ => None,
    };
    let loading = connected && matches!(slot, ChangesSlot::Loading { .. });
    let current = connected && matches!(slot, ChangesSlot::Ready { .. });
    // Une seule alerte et une seule action de reprise. Les autres volets et les autres
    // onglets (fichiers, terminal…) doivent garder l'erreur dans le fil concerné.
    let panel_error = (issue.is_some() || !connected) && {
        let tabs = ReviewTabs::global(cx);
        let s = store.read(cx);
        s.context_open && s.panes.get(s.active_pane()).is_some_and(|id| id == task_id)
            && matches!(active_tab(&tabs.read(cx).tabs(task_id)), ReviewTab::Changes)
    };
    let warning = issue.filter(|_| !panel_error).map(|error| {
        let task = task_id.to_string();
        let store = store.clone();
        let bash = store.read(cx).is_bash();
        let refreshing = bash && store.read(cx).refreshing_changes(task_id);
        let retry = if bash { tr("Retry Git diff", "Relire le diff Git") } else { tr("Retry", "Réessayer") };
        let title = if card.is_some() {
            tr("Changes · last successful refresh", "Changements · dernière lecture réussie")
        } else if bash {
            tr("Git diff unavailable", "Diff Git indisponible")
        } else {
            tr("Changes unavailable", "Changements indisponibles")
        };
        div()
            .id("changes-failure")
            .role(gpui_kit::Role::Alert)
            .aria_label(format!("{title} · {error}"))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .min_w_0()
            .th_role(typography::CAPTION, &th)
            .child(div().text_color(th.warning_fg).child(title))
            .child(div().text_color(th.foreground).child(error))
            .when(refreshing, |d| d.child(
                div().flex().items_center().h(th.rem(1.5)).text_color(th.muted_fg)
                    .child(tr("Refreshing Git diff…", "Relecture du diff Git…")),
            ))
            .when(!refreshing, |d| d.child(
                div().flex().child(
                    th_button(&th, "changes-retry", BtnKind::Secondary)
                        .aria_label(if bash { retry } else { tr("Retry loading changes", "Réessayer la lecture des changements") })
                        .child(retry)
                        .on_click(move |_, _, cx| {
                            if !store.read(cx).refreshing_changes(&task) {
                                store.update(cx, |s, cx| s.load_changes(&task, cx)).detach();
                            }
                        }),
                ),
            ))
    });
    let Some(card) = card else {
        return warning.map(|d| d.mb(px(8.0)).rounded(px(12.0)).border_1().border_color(th.border).bg(th.card).p(px(12.0)).into_any_element());
    };
    let counts = move |add: u64, del: u64| {
        div()
            .flex()
            .flex_none()
            .gap(px(6.0))
            .th_role(typography::CAPTION.mono(), &th)
            .child(div().text_color(t.git_added).child(format!("+{add}")))
            .child(div().text_color(t.git_deleted).child(format!("−{del}")))
    };
    let open_all = {
        let store = store.clone();
        let task = task_id.to_string();
        move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, cx: &mut App| store.update(cx, |s, cx| s.show_session_changes(&task, None, cx))
    };
    Some(
        div()
            .mb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .p(px(12.0))
            .children(warning)
            .when(!connected && !panel_error, |d| d.child(div().th_role(typography::CAPTION, &th).text_color(th.warning_fg).child(tr(
                "Offline · showing the last successful refresh",
                "Hors connexion · dernière lecture réussie",
            ))))
            .when(connected && panel_error, |d| d.child(div().th_role(typography::CAPTION, &th).text_color(th.warning_fg).child(tr("Last successful refresh", "Dernière lecture réussie"))))
            .when(loading, |d| d.child(div().th_role(typography::CAPTION, &th).text_color(th.muted_fg).child(tr("Refreshing…", "Actualisation en cours…"))))
            .when(card.partial, |d| {
                let label = partial_text();
                d.child(
                    div()
                        .id("changes-partial")
                        .role(gpui_kit::Role::Label)
                        .aria_label(label)
                        .th_role(typography::CAPTION, &th)
                        .text_color(th.warning_fg)
                        .child(label)
                        .test_support(),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w(px(160.0))
                            .flex_1()
                            .child(
                                div()
                                    .id("changes-title")
                                    .role(gpui_kit::Role::Heading)
                                    .aria_label(tr_format!("{}: {}", "{} : {}", card.heading, card.title))
                                    .th_role(typography::CAPTION, &th)
                                    .text_color(th.muted_fg)
                                    .child(card.heading),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .th_role(typography::BODY, &th)
                                    .child(div().font_weight(typography::BODY.weight(FontWeight::MEDIUM).rendered_weight()).text_color(th.foreground).child(card.title.clone()))
                                    .when(current && !card.partial && !card.files.is_empty(), |d| d.child(counts(card.add, card.del))),
                            ),
                    )
                    .child(
                        th_button(&th, "changes-open", BtnKind::Secondary)
                            .aria_label(tr("Open changes", "Ouvrir les changements"))
                            .child(tr("Open changes", "Ouvrir les changements"))
                            .on_click(open_all)
                            .test_support(),
                    ),
            )
            .when_some(card.folders.clone(), |d, folders| {
                let label = tr_format!("Also changed: {folders}", "Aussi modifié : {folders}");
                d.child(
                    div().id("changes-folders").role(gpui_kit::Role::Label).aria_label(label.clone())
                        .min_w_0().truncate().th_role(typography::CAPTION, &th).text_color(th.muted_fg).child(label).test_support(),
                )
            })
            .child(div().flex().flex_col().children(card.files.iter().map(|file| {
                let store = store.clone();
                let task = task_id.to_string();
                let path = file.path.clone();
                let tip: SharedString = file.label.clone().into();
                div()
                    .id(ElementId::Name(format!("changes-file-{}", file.path).into()))
                    .role(gpui_kit::Role::Button)
                    .aria_label(tip.clone())
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(th.accent))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(if file.repository { Lucide::FolderGit2 } else { Lucide::FileText }).with_size(th.rem(0.875))))
                    .child(div().min_w_0().flex_1().truncate().text_ellipsis_start().text_size(th.text(size::XS)).text_color(th.foreground).child(file.label.clone()))
                    .child(if file.repository {
                        div().flex_none().text_size(th.text(size::XS)).text_color(th.muted_fg).child(crate::review::diff_list::texts::repository_text()).into_any_element()
                    } else {
                        counts(file.add as u64, file.del as u64).into_any_element()
                    })
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.show_session_changes(&task, Some(path.clone()), cx)))
                    .test_support()
            })))
            .when(card.more > 0, |d| {
                let s = if card.more > 1 { "s" } else { "" };
                d.child(div().px(px(6.0)).th_role(typography::CAPTION, &th).text_color(th.muted_fg).child(tr_format!("and {} other{s}", "et {} autre{s}", card.more)))
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Context, Render, TestAppContext, Window, test::TestWindowExt as _};
    use inser_core::i18n::{Language, with_language};

    use super::*;

    struct Card;

    impl Render for Card {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let th = ThreadTheme::get(cx);
            div().children(changes_card_view("a", true, false, false, &th, cx))
        }
    }

    #[gpui_kit::test]
    fn dev_ins_88_carte_de_session_deux_noms_et_une_seule_cible(cx: &mut TestAppContext) {
        use inser_agents::persist::{Storage, set_storage};
        let window = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Card)).unwrap().0
        });
        for checkpoint in [Some("1111111bbb"), None] {
            for (old, lang, label) in [
                (Some("calculs.py"), Language::French, "calculs.py → tarifs printemps.py"),
                (None, Language::English, "previous path unknown → tarifs printemps.py"),
                (Some("../secret"), Language::French, "ancien chemin inconnu → tarifs printemps.py"),
            ] {
                with_language(lang, || {
                    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| {
                        let data = serde_json::from_value(serde_json::json!({
                            "state":"ready", "repo":"/r", "base":"0000000aaa", "checkpoint":checkpoint,
                            "files":[{"path":"tarifs printemps.py","status":"R","oldPath":old,"add":1,"del":1,"binary":false}],
                        })).unwrap();
                        s.changes.insert("a".into(), ChangesSlot::Ready { data });
                        s.changes_focus = None;
                        cx.notify();
                    }));
                    cx.update_window(window, |_, w, cx| {
                        w.refresh();
                        w.render_frame(cx);
                        let button = "changes-file-tarifs printemps.py";
                        assert_eq!(w.find(button).label(), Some(label));
                        w.click(button, cx);
                        let store = AgentsStore::global(cx);
                        assert_eq!(store.read(cx).changes_focus.as_ref().unwrap().path.as_deref(), Some("tarifs printemps.py"));
                    }).unwrap();
                });
            }
        }
    }

    #[gpui_kit::test]
    fn dev_ins_226_la_carte_ouvre_son_bilan_meme_si_le_panneau_est_ferme(cx: &mut TestAppContext) {
        use inser_agents::review::files::compare::{DiffCompare, DiffScope};
        use inser_agents::persist::{Storage, set_storage};
        let (window, compare) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                let data = serde_json::from_value(serde_json::json!({
                    "state": "ready", "repo": "/r", "base": "0000000aaa",
                    "files": [{"path":"remise.py","status":"M","add":1,"del":0,"binary":false,"lines":[]}],
                })).unwrap();
                s.changes.insert("a".into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store);
            (gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Card)).unwrap().0, DiffCompare::global(cx))
        });
        for (button, path) in [("changes-open", None), ("changes-file-remise.py", Some("remise.py"))] {
            compare.update(cx, |d, _| d.tasks.entry("a".into()).or_default().scope = DiffScope::Turn(1));
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click(button, cx);
                let store = AgentsStore::global(cx);
                assert_eq!(store.read(cx).changes_focus.as_ref().unwrap().path.as_deref(), path);
                assert_eq!(compare.read(cx).diff_of("a").scope, DiffScope::Session, "{button}");
            }).unwrap();
        }
    }

    /// Une liste incomplète le dit avec la phrase de l'onglet Changements ; complète, elle ne dit rien.
    #[gpui_kit::test]
    fn un_apercu_incomplet_se_dit_comme_dans_l_onglet(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Card)).unwrap().0
        });
        let said = |truncated: bool, cx: &mut TestAppContext| {
            cx.update(|cx| {
                AgentsStore::global(cx).update(cx, |s, cx| {
                    let data = serde_json::from_value(serde_json::json!({
                        "state": "ready", "repo": "/r", "base": "0000000aaa", "checkpoint": null, "truncated": truncated,
                        "files": [{"path": "a.rs", "status": "M", "add": 1, "del": 0, "binary": false, "lines": []}],
                    }))
                    .unwrap();
                    s.changes.insert("a".into(), ChangesSlot::Ready { data });
                    cx.notify();
                });
            });
            cx.update_window(window, |_, w, cx| {
                w.refresh();
                w.render_frame(cx);
                w.try_find("changes-partial").and_then(|e| e.label().map(str::to_string))
            })
            .unwrap()
        };
        assert_eq!(said(false, cx), None);
        assert_eq!(said(true, cx).as_deref(), Some("Partial preview. The harness could not list every change."));
        with_language(Language::French, || assert_eq!(said(true, cx).as_deref(), Some(partial_text())));
    }
}
