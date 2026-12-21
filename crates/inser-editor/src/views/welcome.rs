//! Écran d'accueil (shell/Welcome.tsx, editor/EditorWelcome.tsx), à la manière de celui de
//! Cursor : en-tête, trois cartes d'action, récents compacts. Montré par le seul groupe sans
//! onglet, et par-dessus le corps de l'éditeur sans workspace ou à la demande.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, ElementId, FocusHandle, Global, Image, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, TextRun, Window, div, img, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Leading, Typography as _};
use inser_ui::actions::{OpenFolder, OpenSettings, ShowRemote};
use inser_ui::primitives::Lucide;

use super::common::icon;
use super::editor_area::EditorArea;
use crate::recents::{RECENTS_SHOWN, recent_item, relative_date};

static LOGO: LazyLock<Arc<Image>> =
    LazyLock::new(inser_ui::fonts::logo);

const COLUMN_WIDTH: f32 = 480.0;
const SIDE_PADDING: f32 = 16.0;
const CARD_GAP: f32 = 12.0;
const CARD_PADDING: f32 = 10.0;

fn action_labels() -> [&'static str; 3] {
    [tr("Open folder", "Ouvrir un dossier"), tr("Connect via SSH", "Se connecter en SSH"), tr("Open workspace", "Ouvrir un workspace")]
}

/// La grille dépend du panneau mesuré, pas de la fenêtre avec ses barres latérales.
/// Au-dessus de 29 rem, une traduction peut encore dépasser une carte.
fn stack_actions(editor_width: f32, scale: f32, labels: [&'static str; 3], measure: impl Fn(&'static str) -> f32) -> bool {
    let available = (editor_width - 2.0 * (SIDE_PADDING + 1.0)).min(COLUMN_WIDTH);
    if available < 29.0 * typography::CSS_REM * scale {
        return true;
    }
    let card = (available - 2.0 * CARD_GAP) / 3.0;
    let inner = card.floor() - 2.0 * (CARD_PADDING + 1.0);
    labels.into_iter().any(|label| measure(label).ceil() > inner)
}

/// Focus des lignes de récents (↑↓ les parcourent) et écoute d'Échap (l'accueil par-dessus
/// le workspace se ferme), partagés par les accueils affichés.
#[derive(Default)]
struct WelcomeKeys {
    rows: HashMap<i64, FocusHandle>,
    escape: Option<Subscription>,
}

impl Global for WelcomeKeys {}

/// Échap, quand rien d'autre ne l'a pris, ferme l'accueil affiché par-dessus le workspace.
fn ensure_escape(cx: &mut App) {
    if cx.try_global::<WelcomeKeys>().is_some_and(|k| k.escape.is_some()) {
        return;
    }
    let sub = cx.observe_keystrokes(|ev, _, cx| {
        if ev.keystroke.key != "escape" || ev.action.is_some() || ev.keystroke.modifiers.modified() {
            return;
        }
        let Some(store) = crate::store::EditorHandle::try_get(cx) else { return };
        let s = store.read(cx);
        if s.welcome_open && s.info.is_some() {
            store.update(cx, |s, cx| s.hide_welcome(cx));
        }
    });
    cx.default_global::<WelcomeKeys>().escape = Some(sub);
}

/// Poignée de focus de la ligne du récent `id`.
fn row_focus(id: i64, cx: &mut App) -> FocusHandle {
    if let Some(h) = cx.try_global::<WelcomeKeys>().and_then(|k| k.rows.get(&id)) {
        return h.clone();
    }
    let h = cx.focus_handle();
    cx.default_global::<WelcomeKeys>().rows.insert(id, h.clone());
    h
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Carte d'action : icône en haut à gauche, libellé dessous.
fn action_card(
    id: &'static str,
    glyph: Lucide,
    label: &'static str,
    title: &'static str,
    stacked: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .flex()
        .flex_col()
        .map(|d| if stacked { d.flex_none().w_full() } else { d.flex_1() })
        .min_w_0()
        .justify_between()
        .min_h(px(60.0))
        .px(px(CARD_PADDING))
        .py(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.hairline)
        .bg(t.panel_hover)
        .text_role(typography::BODY, cx)
        .text_color(t.fg)
        .cursor_pointer()
        .hover(move |s| s.bg(t.panel_active))
        .child(icon(glyph, 16.0, t.fg_muted))
        .child(div().w_full().child(label))
        // Le raccourci de l'info-bulle suit la plateforme.
        .tooltip(move |window, cx| inser_ui::primitives::tooltip(inser_ui::keys::in_text(title), window, cx))
        .on_click(on_click)
        .into_any_element()
}

/// L'accueil ; `overlay` : affiché par-dessus le workspace ouvert, avec un retour.
pub fn render(area: &mut EditorArea, overlay: bool, window: &Window, cx: &mut Context<EditorArea>) -> AnyElement {
    let t = *cx.tokens();
    let store = crate::store::EditorHandle::get(cx);
    let s = store.read(cx);
    let editor_width = s.groups_box.map_or(0.0, |b| b.width as f32);
    let current = s.info.as_ref().and_then(|i| i.id);
    // Par-dessus le workspace, il figure dans la liste, marqué « ouvert » ; dans un groupe
    // vide, on y est déjà : il n'est pas listé.
    let items: Vec<_> = s.recents.iter().filter(|r| overlay || Some(r.workspace.id) != current).map(|r| recent_item(r, current)).collect();
    let warning = s.warning.clone();
    let expanded = area.recents_expanded;
    let shown: Vec<_> = if expanded { items.clone() } else { items.iter().take(RECENTS_SHOWN).cloned().collect() };
    let more = items.len() > RECENTS_SHOWN;
    let now = now_ms();
    ensure_escape(cx);
    // Ordre des lignes montrées et leur focus : ↑↓ passent de l'une à l'autre.
    let order: Vec<(i64, bool, FocusHandle)> = shown.iter().map(|i| (i.id, i.current, row_focus(i.id, cx))).collect();
    if let Some(keys) = cx.try_global::<WelcomeKeys>()
        && keys.rows.len() > 64
    {
        // Récents disparus : leurs poignées sont oubliées.
        let known: std::collections::HashSet<i64> = store.read(cx).recents.iter().map(|r| r.workspace.id).collect();
        cx.global_mut::<WelcomeKeys>().rows.retain(|id, _| known.contains(id));
    }

    let header = div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(img(LOGO.clone()).size(px(30.0)).flex_none())
        .child(
            div()
                .min_w_0()
                .child(
                    div()
                        .id("welcome-title")
                        .role(gpui_kit::Role::Heading)
                        .aria_label("Inser")
                        // Logotype : 22 px gras, interligne serré à 24 px contre le logo de 30 px.
                        .text_role(
                            typography::PAGE_TITLE
                                .size(typography::size::HEADING_LG)
                                .leading(Leading::Px(24.0))
                                .weight(gpui_kit::FontWeight::BOLD),
                            cx,
                        )
                        .text_color(t.fg)
                        .child("Inser"),
                )
                .child(
                    div()
                        .id("welcome-settings")
                        .role(gpui_kit::Role::Link)
                        .aria_label(tr("Settings", "Réglages"))
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .line_height(typography::scaled(typography::leading::COMPACT_PX, cx))
                        .text_color(t.accent)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(tr("Settings", "Réglages"))
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx)),
                ),
        );

    let [open, connect, import] = action_labels();
    let scale = inser_ui::InserTheme::get(cx).text_scale();
    let stacked = stack_actions(editor_width, scale, [open, connect, import], |label| {
        let run = TextRun {
            len: label.len(), font: typography::BODY.font(), color: t.fg.into(),
            background_color: None, underline: None, strikethrough: None,
        };
        f32::from(window.text_system().shape_line(label.into(), typography::BODY.text_size(cx), &[run], None).width)
    });
    let leave_store = store.clone();
    let actions = div()
        .mt(px(24.0))
        .flex()
        .when(stacked, |d| d.flex_col())
        .gap(px(CARD_GAP))
        .child(action_card(
            "welcome-open-folder",
            Lucide::FolderOpen,
            open,
            tr("Open folder (Ctrl+O)", "Ouvrir un dossier (Ctrl+O)"),
            stacked,
            move |_, window, cx| {
                leave_store.update(cx, |s, cx| s.hide_welcome(cx));
                window.dispatch_action(Box::new(OpenFolder), cx);
            },
            cx,
        ))
        .child(action_card(
            "welcome-connect",
            Lucide::Server,
            connect,
            tr("Connect to an SSH host", "Se connecter à un hôte SSH"),
            stacked,
            {
                let store = store.clone();
                move |_, window, cx| {
                    store.update(cx, |s, cx| s.hide_welcome(cx));
                    window.dispatch_action(Box::new(ShowRemote), cx);
                }
            },
            cx,
        ))
        .child(action_card(
            "welcome-import",
            Lucide::FileInput,
            import,
            tr("Open an .inser-workspace file", "Ouvrir un fichier .inser-workspace"),
            stacked,
            {
                let store = store.clone();
                move |_, _, cx| store.update(cx, |s, cx| s.import_workspace(cx))
            },
            cx,
        ));

    let entity = cx.entity().downgrade();
    let mut list = div().flex().flex_col();
    for (index, item) in shown.into_iter().enumerate() {
        let when = relative_date(item.last_opened, now);
        let tip: SharedString = [
            Some(match &item.tag {
                Some(tag) => format!("{} [{tag}]", item.title),
                None => item.title.clone(),
            }),
            Some(item.detail.clone()).filter(|d| !d.is_empty()),
            Some(if item.current { tr("Open", "Ouvert").to_string() } else { tr_format!("Opened {when}", "Ouvert {when}") }),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
        .into();
        let id = item.id;
        let row_group = SharedString::from(format!("recent-{id}"));
        let open_store = store.clone();
        let remove_store = store.clone();
        let key_store = store.clone();
        let focus = order[index].2.clone();
        let order = order.clone();
        list = list.child(
            div()
                .id(ElementId::Name(format!("recent-row-{id}").into()))
                // Ligne nommée : situe son bouton « Retirer des récents » parmi ceux des autres lignes.
                .role(gpui_kit::Role::ListItem)
                .aria_label(item.title.clone())
                .group(row_group.clone())
                .relative()
                .child(
                    div()
                        .id(ElementId::Name(format!("recent-open-{id}").into()))
                        // Nom : le titre du récent ; l'info-bulle (étiquette, emplacement, date) le départage.
                        .role(gpui_kit::Role::Button)
                        .aria_label(item.title.clone())
                        .aria_description(tip.clone())
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .h(px(24.0))
                        .w_full()
                        .min_w_0()
                        .pl(px(8.0))
                        .pr(px(8.0))
                        .rounded(px(5.0))
                        .text_size(typography::scaled(typography::size::CONTROL, cx))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.panel_hover))
                        .when(!item.current, |d| d.group_hover(row_group.clone(), |s| s.pr(px(32.0))))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(div().flex().child(div().text_color(t.fg).child(item.title.clone())).when_some(item.tag.clone(), |d, tag| {
                                    d.child(div().text_color(t.fg_muted).child(format!(" [{tag}]")))
                                })),
                        )
                        .when(item.current, |d| d.child(div().flex_none().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.accent).child(tr("open", "ouvert"))))
                        .child(div().ml_auto().max_w(gpui_kit::relative(0.6)).min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(item.location.clone()))
                        .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
                        .track_focus(&focus)
                        .focus(move |s| s.bg(t.panel_hover))
                        .on_key_down(move |ev, window, cx| {
                            // ↑↓ parcourent les récents, Suppr en retire un (le focus passe au
                            // suivant), Entrée ou Espace l'ouvre.
                            let k = &ev.keystroke;
                            if k.modifiers.modified() {
                                return;
                            }
                            match k.key.as_str() {
                                "down" | "up" => {
                                    let next = if k.key == "down" { (index + 1).min(order.len() - 1) } else { index.saturating_sub(1) };
                                    window.focus(&order[next].2, cx);
                                    cx.stop_propagation();
                                }
                                "delete" if !order[index].1 => {
                                    if let Some(next) = order.get(index + 1).or_else(|| index.checked_sub(1).and_then(|i| order.get(i))) {
                                        window.focus(&next.2, cx);
                                    }
                                    key_store.update(cx, |s, cx| s.remove_recent(id, cx));
                                    cx.stop_propagation();
                                }
                                "enter" | "space" => {
                                    key_store.update(cx, |s, cx| s.open_recent(id, false, cx));
                                    cx.stop_propagation();
                                }
                                _ => {}
                            }
                        })
                        .on_click(move |_, _, cx| open_store.update(cx, |s, cx| s.open_recent(id, false, cx))),
                )
                .when(!item.current, |d| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(4.0))
                            .top(px(2.0))
                            .opacity(0.0)
                            .group_hover(row_group.clone(), |s| s.opacity(1.0))
                            .child(super::common::small_icon_button(
                                ElementId::Name(format!("recent-remove-{id}").into()),
                                Lucide::X,
                                12.0,
                                20.0,
                                Some(tr("Remove from recent workspaces (Delete). Files stay on disk.", "Retirer des récents (Suppr) — aucun fichier n'est supprimé").into()),
                                move |_, _, cx| remove_store.update(cx, |s, cx| s.remove_recent(id, cx)),
                                cx,
                            )),
                    )
                }),
        );
    }

    let recents = div()
        .mt(px(32.0))
        .child(
            div()
                .mb(px(4.0))
                .flex()
                .h(px(24.0))
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(8.0))
                .child(
                    div()
                        .id("recents-title")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(tr("Recent workspaces", "Récents"))
                        .text_role(typography::SECTION_HEADER, cx)
                        .text_color(t.fg_muted)
                        .child(tr("Recent workspaces", "Récents")),
                )
                .when(more, |d| {
                    let label = if expanded { tr("Show less", "Voir moins").to_string() } else { tr_format!("Show all ({})", "Tout voir ({})", items.len()) };
                    d.child(
                        div()
                            .id("recents-more")
                            .role(gpui_kit::Role::Button)
                            .aria_label(label.clone())
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .text_color(t.fg_muted)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(t.fg))
                            .child(label)
                            .on_click(move |_, _, cx| {
                                entity
                                    .update(cx, |a, cx| {
                                        a.recents_expanded = !a.recents_expanded;
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    )
                }),
        )
        .child(if items.is_empty() {
            div()
                .id("recents-empty")
                .role(gpui_kit::Role::Label)
                .aria_label(tr("No recent workspaces.", "Aucun workspace récent."))
                .px(px(8.0))
                .text_size(typography::scaled(typography::size::CONTROL, cx))
                .text_color(t.fg_faint)
                .child(tr("No recent workspaces.", "Aucun workspace récent."))
                .into_any_element()
        } else {
            list.into_any_element()
        });

    let column = div()
        .w_full()
        .max_w(px(COLUMN_WIDTH))
        .my_auto()
        .child(header)
        .when_some(warning, |d, w| {
            d.child(
                div()
                    .mt(px(24.0))
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(t.hairline)
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_color(t.fg_muted)
                    .child(div().mt(px(3.0)).child(icon(Lucide::TriangleAlert, 14.0, t.diag_warning)))
                    .child(div().id("welcome-warning").role(gpui_kit::Role::Label).aria_label(w.clone()).min_w_0().child(w)),
            )
        })
        .child(actions)
        .child(recents);

    let back_store = store.clone();
    div()
        .id(if overlay { "welcome-overlay" } else { "welcome" })
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .size_full()
        .overflow_y_scroll()
        .when(overlay, |d| {
            d.child(
                div()
                    .id("welcome-back")
                    .role(gpui_kit::Role::Button)
                    .aria_label(tr("Back to workspace", "Retour au workspace"))
                    .absolute()
                    .top(px(8.0))
                    .left(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .text_color(t.fg_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                    .child(icon(Lucide::ArrowLeft, 14.0, t.fg_muted))
                    .child(tr("Back to workspace", "Retour au workspace"))
                    .on_click(move |_, _, cx| back_store.update(cx, |s, cx| s.hide_welcome(cx))),
            )
        })
        .child(div().flex().flex_1().justify_center().px(px(SIDE_PADDING)).py(px(48.0)).child(column))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};
    use inser_ui::appearance::{FONT_SIZE_DEFAULT, FONT_SIZE_MAX, FONT_SIZE_MIN};

    #[test]
    fn les_actions_se_superposent_sous_29_rem_a_toutes_les_echelles() {
        let labels = action_labels();
        let scale = |size| f32::from(size) / f32::from(FONT_SIZE_DEFAULT);
        for size in [FONT_SIZE_MIN, FONT_SIZE_DEFAULT] {
            let edge = 2.0 * (SIDE_PADDING + 1.0) + 29.0 * typography::CSS_REM * scale(size);
            assert!(stack_actions(edge - 1.0, scale(size), labels, |_| 80.0));
            assert!(!stack_actions(edge, scale(size), labels, |_| 80.0));
        }
        // Fenêtre 720 × 480 avec barre latérale de 240 px, puis plein écran.
        assert!(stack_actions(462.0, scale(FONT_SIZE_MAX), labels, |_| 80.0));
        assert!(stack_actions(1280.0, scale(FONT_SIZE_MAX), labels, |_| 80.0));
        assert!(stack_actions(0.0, 1.0, labels, |_| 80.0));
    }

    #[test]
    fn les_trois_libelles_doivent_tenir_dans_leur_carte_en_anglais_et_en_francais() {
        for (language, expected) in [
            (Language::English, ["Open folder", "Connect via SSH", "Open workspace"]),
            (Language::French, ["Ouvrir un dossier", "Se connecter en SSH", "Ouvrir un workspace"]),
        ] {
            with_language(language, || {
                let labels = action_labels();
                assert_eq!(labels, expected);
                // 480 px moins deux écarts de 12 donnent 152 px par carte, dont
                // 130 px utiles après retrait des deux bordures et des marges.
                assert!(!stack_actions(720.0, 1.0, labels, |_| 130.0));
                for long in labels {
                    assert!(stack_actions(720.0, 1.0, labels, |text| if text == long { 130.5 } else { 90.0 }));
                }
            });
        }
    }
}
