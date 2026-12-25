//! L'accueil et le filigrane de l'éditeur, sur le modèle de VS Code (`gettingStarted.ts` sans
//! parcours guidé, `editorGroupWatermark.ts`). L'accueil a deux colonnes, « Démarrer » et
//! « Récent » ; il se montre sans dossier ouvert, ou à la demande par-dessus le workspace. Le
//! filigrane rappelle les raccourcis dans un groupe vide.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, ElementId, FocusHandle, Global, Image, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Subscription, Window, div, img, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Leading, Typography as _};
use inser_ui::actions::{CommandPalette, FindInFiles, OpenFolder, OpenSettings, QuickOpen, ShowRemote, ToggleTerminal};
use inser_ui::vscode::{self, Codicon};

use super::common::icon;
use super::editor_area::EditorArea;
use crate::recents::{RECENTS_SHOWN, recent_item, relative_date};

static LOGO: LazyLock<Arc<Image>> =
    LazyLock::new(inser_ui::fonts::logo);

/// La grille de VS Code : `1fr 6fr 1fr 6fr 1fr`, l'en-tête au quart de la hauteur.
const MARGIN_X: f32 = 24.0;
const MARGIN_Y: f32 = 12.0;
/// En dessous, une seule colonne.
const TWO_COLUMNS: f32 = 700.0;

/// Largeur d'une colonne et de l'espace qui l'entoure, pour un éditeur de `width` px ; une seule
/// colonne quand les deux seraient trop étroites.
fn columns(width: f32) -> (f32, f32, bool) {
    let room = (width - 2.0 * MARGIN_X).max(0.0);
    if width < TWO_COLUMNS {
        (room, 0.0, true)
    } else {
        (room * 6.0 / 15.0, room / 15.0, false)
    }
}

/// Le logo d'Inser, à `size` px.
pub fn logo(size: f32) -> AnyElement {
    img(LOGO.clone()).size(px(size)).flex_none().into_any_element()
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

/// Une ligne de « Démarrer » : icône de 20 px et lien, 31 px de haut.
fn start_entry(
    id: &'static str,
    glyph: Codicon,
    label: &'static str,
    title: &'static str,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let color = cx.workbench().link;
    div()
        .flex()
        .h(px(31.0))
        .items_center()
        .child(
            vscode::link(id, label, cx)
                .role(gpui_kit::Role::Button)
                .flex_row_reverse()
                .gap(px(8.0))
                .child(icon(glyph, 20.0, color))
                // Le raccourci de l'info-bulle suit la plateforme.
                .tooltip(move |window, cx| inser_ui::primitives::tooltip(inser_ui::keys::in_text(title), window, cx))
                .on_click(on_click),
        )
        .into_any_element()
}

fn heading(id: &'static str, text: &'static str, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .role(gpui_kit::Role::Heading)
        .aria_label(text)
        .mb(px(5.0))
        .text_role(typography::PAGE_TITLE.size(18.0).leading(Leading::Px(22.0)), cx)
        .text_color(cx.tokens().fg)
        .child(text)
}

/// Le filigrane d'un éditeur vide : le logo effacé et les raccourcis utiles.
pub fn watermark(has_folder: bool, window: &Window, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    type Run = fn(&mut Window, &mut App);
    let commands: (&str, Codicon, &str, &str, Run) = (
        "watermark-commands",
        Codicon::ListSelection,
        tr("Show all commands", "Afficher toutes les commandes"),
        "Ctrl+Maj+P",
        |w, cx| w.dispatch_action(Box::new(CommandPalette), cx),
    );
    let terminal: (&str, Codicon, &str, &str, Run) = (
        "watermark-terminal",
        Codicon::Terminal,
        tr("Toggle terminal", "Afficher ou masquer le terminal"),
        "Ctrl+`",
        |w, cx| w.dispatch_action(Box::new(ToggleTerminal), cx),
    );
    let entries: Vec<(&str, Codicon, &str, &str, Run)> = if has_folder {
        vec![
            commands,
            ("watermark-files", Codicon::GoToFile, tr("Go to file", "Accéder au fichier"), "Ctrl+P", |w, cx| w.dispatch_action(Box::new(QuickOpen), cx)),
            ("watermark-search", Codicon::Search, tr("Find in files", "Chercher dans les fichiers"), "Ctrl+Maj+F", |w, cx| w.dispatch_action(Box::new(FindInFiles), cx)),
            terminal,
        ]
    } else {
        vec![
            commands,
            ("watermark-open", Codicon::FolderOpened, tr("Open folder", "Ouvrir un dossier"), "Ctrl+O", |w, cx| w.dispatch_action(Box::new(OpenFolder), cx)),
            terminal,
        ]
    };
    // Un éditeur bas ne garde que les raccourcis, comme VS Code.
    let tall = f32::from(window.viewport_size().height) > 560.0;
    div()
        .id("watermark")
        .role(gpui_kit::Role::Group)
        .aria_label(tr("Empty editor", "Éditeur vide"))
        .flex()
        .size_full()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(24.0))
                .w(typography::scaled(350.0, cx))
                .max_w_full()
                .when(tall, |d| d.child(img(LOGO.clone()).size(px(200.0)).grayscale(true).opacity(0.12)))
                .child(div().w_full().children(entries.into_iter().map(|(id, glyph, label, keys, run)| {
                    div()
                        .id(id)
                        .role(gpui_kit::Role::Button)
                        .aria_label(label)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(vscode::RADIUS_SMALL))
                        .text_role(typography::BODY, cx)
                        .text_color(t.fg_muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                        .child(icon(glyph, 16.0, t.fg_muted))
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(vscode::keycaps(keys, cx))
                        .on_click(move |_, window, cx| run(window, cx))
                }))),
        )
        .into_any_element()
}

/// L'accueil ; `overlay` : affiché par-dessus le workspace ouvert.
pub fn render(area: &mut EditorArea, overlay: bool, _window: &Window, cx: &mut Context<EditorArea>) -> AnyElement {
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
        .flex_col()
        .child(
            div()
                .id("welcome-title")
                .role(gpui_kit::Role::Heading)
                .aria_label("Inser")
                .text_role(typography::PAGE_TITLE.size(26.0).leading(Leading::Px(32.0)), cx)
                .text_color(t.fg)
                .child("Inser"),
        )
        .child(
            div()
                .text_role(typography::PAGE_TITLE.size(18.0).leading(Leading::Px(25.0)), cx)
                .text_color(t.fg_muted)
                .child("IDE"),
        );

    let (column, gutter, single) = columns(editor_width);
    let (open_store, ssh_store, import_store) = (store.clone(), store.clone(), store.clone());
    let start = div()
        .flex()
        .flex_col()
        .child(heading("start-title", tr("Start", "Démarrer"), cx))
        .child(start_entry(
            "welcome-open-folder",
            Codicon::FolderOpened,
            tr("Open folder…", "Ouvrir un dossier…"),
            tr("Open folder (Ctrl+O)", "Ouvrir un dossier (Ctrl+O)"),
            move |_, window, cx| {
                open_store.update(cx, |s, cx| s.hide_welcome(cx));
                window.dispatch_action(Box::new(OpenFolder), cx);
            },
            cx,
        ))
        .child(start_entry(
            "welcome-import",
            Codicon::RootFolder,
            tr("Open workspace from file…", "Ouvrir un workspace depuis un fichier…"),
            tr("Open an .inser-workspace file", "Ouvrir un fichier .inser-workspace"),
            move |_, _, cx| import_store.update(cx, |s, cx| s.import_workspace(cx)),
            cx,
        ))
        .child(start_entry(
            "welcome-connect",
            Codicon::Remote,
            tr("Connect to host (SSH)…", "Se connecter à un hôte (SSH)…"),
            tr("Connect to an SSH host", "Se connecter à un hôte SSH"),
            move |_, window, cx| {
                ssh_store.update(cx, |s, cx| s.hide_welcome(cx));
                window.dispatch_action(Box::new(ShowRemote), cx);
            },
            cx,
        ))
        .child(start_entry(
            "welcome-settings",
            Codicon::SettingsGear,
            tr("Settings", "Réglages"),
            tr("Settings (Ctrl+,)", "Réglages (Ctrl+,)"),
            |_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx),
            cx,
        ));

    let entity = cx.entity().downgrade();
    let link = cx.workbench().link;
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
                        .gap(px(13.0))
                        .h(px(24.0))
                        .w_full()
                        .min_w_0()
                        .px(px(2.0))
                        .rounded(px(2.0))
                        .text_role(typography::BODY, cx)
                        .cursor_pointer()
                        .when(!item.current, |d| d.group_hover(row_group.clone(), |s| s.pr(px(28.0))))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(div().flex().child(div().text_color(link).group_hover(row_group.clone(), |s| s.underline()).child(item.title.clone())).when_some(item.tag.clone(), |d, tag| {
                                    d.child(div().text_color(t.fg_muted).child(format!(" [{tag}]")))
                                })),
                        )
                        .when(item.current, |d| d.child(div().flex_none().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.accent).child(tr("open", "ouvert"))))
                        .child(div().flex_1().min_w_0().truncate().text_color(t.fg_muted).child(item.location.clone()))
                        .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
                        .track_focus(&focus)
                        .focus(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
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
                                Codicon::Close,
                                14.0,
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
        .flex()
        .flex_col()
        .child(heading("recents-title", tr("Recent", "Récent"), cx))
        .child(if items.is_empty() {
            div()
                .id("recents-empty")
                .role(gpui_kit::Role::Label)
                .aria_label(tr("No recent workspaces.", "Aucun workspace récent."))
                .text_role(typography::BODY, cx)
                .text_color(t.fg_muted)
                .child(tr("No recent workspaces.", "Aucun workspace récent."))
                .into_any_element()
        } else {
            list.into_any_element()
        })
        .when(more, |d| {
            let label = if expanded { tr("Show less", "Voir moins").to_string() } else { tr_format!("More… ({})", "Plus… ({})", items.len()) };
            d.child(div().flex().child(vscode::link("recents-more", label, cx).role(gpui_kit::Role::Button).on_click(move |_, _, cx| {
                entity
                    .update(cx, |a, cx| {
                        a.recents_expanded = !a.recents_expanded;
                        cx.notify();
                    })
                    .ok();
            })))
        });

    // L'en-tête finit au quart de la hauteur, puis les colonnes ; le tout défile s'il déborde.
    let height = editor_height(&store, cx);
    div()
        .id(if overlay { "welcome-overlay" } else { "welcome" })
        .flex_1()
        .min_h_0()
        .size_full()
        .overflow_y_scroll()
        .px(px(MARGIN_X))
        .py(px(MARGIN_Y))
        .child(
            div()
                .flex()
                .flex_col()
                .justify_end()
                .min_h(px(((height - 2.0 * MARGIN_Y) * 0.25).max(0.0)))
                .px(px(gutter))
                .pb(px(18.0))
                .child(header),
        )
        .when_some(warning, |d, w| {
            d.child(
                div()
                    .mx(px(gutter))
                    .mb(px(18.0))
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .rounded(px(vscode::RADIUS_SMALL))
                    .border_1()
                    .border_color(t.hairline)
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_color(t.fg_muted)
                    .child(div().mt(px(1.0)).child(icon(Codicon::Warning, 16.0, t.diag_warning)))
                    .child(div().id("welcome-warning").role(gpui_kit::Role::Label).aria_label(w.clone()).min_w_0().child(w)),
            )
        })
        .child(
            div()
                .flex()
                .px(px(gutter))
                .map(|d| if single { d.flex_col().gap(px(24.0)) } else { d.gap(px(gutter)) })
                .child(start.flex_none().w(px(column)))
                .child(recents.flex_none().w(px(column))),
        )
        .into_any_element()
}

/// Hauteur mesurée de l'éditeur, sans la bande d'onglets.
fn editor_height(store: &gpui_kit::Entity<crate::store::EditorStore>, cx: &App) -> f32 {
    store.read(cx).groups_box.map_or(0.0, |b| b.height as f32 - vscode::TAB_STRIP)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les mesures relevées dans VS Code : 874 px de grille dans un éditeur de 922 px.
    #[test]
    fn deux_colonnes_de_la_grille_de_vs_code() {
        let (column, gutter, single) = columns(922.0);
        assert!(!single && (column - 349.6).abs() < 0.1 && (gutter - 58.27).abs() < 0.1, "{column} {gutter}");
        assert!((2.0 * column + 3.0 * gutter - 874.0).abs() < 0.01);
    }

    /// Fenêtre de 720 px avec le panneau latéral : une colonne, qui ne dépasse jamais l'éditeur.
    #[test]
    fn une_colonne_dans_un_editeur_etroit() {
        for width in [0.0, 300.0, TWO_COLUMNS - 1.0] {
            let (column, gutter, single) = columns(width);
            assert!(single && gutter == 0.0 && column >= 0.0 && column <= width);
        }
        assert!(!columns(TWO_COLUMNS).2);
    }
}
