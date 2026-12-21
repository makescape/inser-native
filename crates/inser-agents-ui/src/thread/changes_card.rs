//! La carte des changements sous le dernier tour terminé (`thread/ChangesCard.tsx`, AC-3.5) :
//! titre, total, huit fichiers au plus ; un fichier ou « Ouvrir les changements » ouvre l'onglet
//! Changements du panneau de contexte. Source : `harness_changes`, déjà au store.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use inser_agents::harness::ChangesState;
use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
use inser_agents::store::{AgentsStore, ChangesSlot};
use inser_agents::thread::changes::changes_card;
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
        move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, cx: &mut App| store.update(cx, |s, cx| s.show_changes(&task, None, cx))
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
                let label = tr("Partial preview. The harness limited the size of the diff.", "Aperçu incomplet. Le harness a limité la taille du diff.");
                d.child(
                    div()
                        .id("changes-partial")
                        .role(gpui_kit::Role::Label)
                        .aria_label(label)
                        .th_role(typography::CAPTION, &th)
                        .text_color(th.warning_fg)
                        .child(label),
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
                                    .aria_label(tr_format!("Session changes: {}", "Changements de la session : {}", card.title))
                                    .th_role(typography::CAPTION, &th)
                                    .text_color(th.muted_fg)
                                    .child(tr("Session changes", "Changements de la session")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .th_role(typography::BODY, &th)
                                    .child(div().font_weight(typography::BODY.weight(FontWeight::MEDIUM).rendered_weight()).text_color(th.foreground).child(card.title.clone()))
                                    .when(current && !card.partial, |d| d.child(counts(card.add, card.del))),
                            ),
                    )
                    .child(
                        th_button(&th, "changes-open", BtnKind::Secondary)
                            .aria_label(tr("Open changes", "Ouvrir les changements"))
                            .child(tr("Open changes", "Ouvrir les changements"))
                            .on_click(open_all),
                    ),
            )
            .child(div().flex().flex_col().children(card.files.iter().map(|file| {
                let store = store.clone();
                let task = task_id.to_string();
                let path = file.path.clone();
                let tip: SharedString = file.path.clone().into();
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
                    .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::FileText).with_size(th.rem(0.875))))
                    .child(div().min_w_0().flex_1().truncate().text_size(th.text(size::XS)).text_color(th.foreground).child(file.path.clone()))
                    .child(counts(file.add as u64, file.del as u64))
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.show_changes(&task, Some(path.clone()), cx)))
            })))
            .when(card.more > 0, |d| {
                let s = if card.more > 1 { "s" } else { "" };
                d.child(div().px(px(6.0)).th_role(typography::CAPTION, &th).text_color(th.muted_fg).child(tr_format!("and {} other{s}", "et {} autre{s}", card.more)))
            })
            .into_any_element(),
    )
}
