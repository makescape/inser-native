//! Barre d'état (shell/StatusBar.tsx), 26 px sur le châssis. À gauche : Réglages, machine(s),
//! branche Git, problèmes, accord en attente (« Ctrl+K… »), avis du serveur de langage. À
//! droite, pour l'onglet actif : serveur de langage, position du curseur, encodage, fins de
//! ligne et langage ; un diff ou un aperçu est en lecture seule. Masquée (mais en place) en
//! mode Agents, sous la vue Agents qui la recouvre.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, Keystroke, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::metrics::STATUS_BAR;
use inser_ui::primitives::{IconButton, Lucide};
use inser_ui::workspace::{TabKind, WorkspaceHandle};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};

use super::{Mode, Shell};

/// Libellé d'une étape d'accord, dans la langue active ; sous macOS,
/// avec les symboles du système (« ⌘K », « ⇧⌘P »).
fn chord_label(keys: &[Keystroke], macos: bool) -> String {
    keys.iter()
        .map(|k| {
            let mut s = String::new();
            let m = &k.modifiers;
            if macos {
                for (held, symbol) in [(m.control, '⌃'), (m.alt, '⌥'), (m.shift, '⇧'), (m.platform, '⌘')] {
                    if held {
                        s.push(symbol);
                    }
                }
            } else {
                for (held, name) in [(m.control, "Ctrl+"), (m.shift, tr("Shift+", "Maj+")), (m.alt, "Alt+")] {
                    if held {
                        s.push_str(name);
                    }
                }
            }
            let mut chars = k.key.chars();
            if let Some(first) = chars.next() {
                s.extend(first.to_uppercase());
                s.push_str(chars.as_str());
            }
            s
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn render(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement {
    let t = *cx.tokens();
    let ws = WorkspaceHandle::get(cx).read(cx);
    let has_file = ws.active_file.is_some();
    let cursor = ws.cursor;
    let language = ws.language.clone();
    let read_only = match ws.active_kind {
        Some(TabKind::Diff) => Some(tr("Diff · read only", "Diff · lecture seule")),
        Some(TabKind::Preview) => Some(tr("Preview · read only", "Aperçu · lecture seule")),
        _ => None,
    };
    let line_ending = ws.line_ending.clone();
    let chord = window.pending_input_keystrokes().filter(|k| !k.is_empty()).map(|keys| chord_label(keys, cfg!(target_os = "macos")));
    let git = inser_workbench::git_status_item(cx);
    let slots = &shell.slots;

    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(STATUS_BAR))
        .px(px(10.0))
        .gap(px(12.0))
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(t.fg_muted)
        // Masquée en mode Agents : hors de l'arbre d'accessibilité aussi (sa roue « Réglages »).
        .id("status-bar")
        .role(gpui_kit::Role::Group)
        .aria_label(tr("Status bar", "Barre d'état"))
        .when(shell.mode == Mode::Agents, |d| d.invisible().a11y_synthetic_children(|b| b.parent_node().set_hidden()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    // Roue dentée : ouvre ou ferme la page des réglages.
                    IconButton::new("st-settings", Lucide::Settings, tr("Settings", "Réglages"))
                        .shortcut("Ctrl+,")
                        .on_chrome()
                        .pressed(shell.settings_open)
                        .size(20.0)
                        .icon_size(13.0)
                        .focusable()
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx))),
                )
                .child(slots.machine_status.clone()),
        )
        .children(git)
        .child(slots.problem_counts.clone())
        .when_some(chord, |d, chord| {
            let chord = SharedString::from(format!("{chord}…"));
            d.child(div().id("st-chord").role(gpui_kit::Role::Label).aria_label(chord.clone()).flex_none().text_color(t.fg).child(chord))
        })
        .child(div().flex().flex_1().min_w_0().items_center().child(slots.lsp_notice.clone()))
        .when(has_file, |d| {
            d.child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .map(|d| match read_only {
                        Some(label) => d.child(label),
                        None => d
                            .child(slots.lsp_status.clone())
                            .when_some(cursor, |d, c| {
                                // Chiffres tabulaires : la position ne fait pas danser la barre.
                                d.child(div().tabular_nums().child(SharedString::from(format!("Ln {}, Col {}", c.line, c.col))))
                            })
                            .child("UTF-8")
                            .when_some(line_ending, |d, e| d.child(SharedString::from(e))),
                    })
                    .when_some(language, |d, l| d.child(SharedString::from(l))),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libelle_d_accord() {
        let k = Keystroke::parse("ctrl-k").unwrap();
        assert_eq!(chord_label(&[k], false), "Ctrl+K");
        let k = Keystroke::parse("ctrl-shift-p").unwrap();
        assert_eq!(chord_label(std::slice::from_ref(&k), false), "Ctrl+Shift+P");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(chord_label(&[k], false), "Ctrl+Maj+P");
        });
    }

    #[test]
    fn libelle_d_accord_sous_macos() {
        let k = Keystroke::parse("cmd-k").unwrap();
        assert_eq!(chord_label(&[k], true), "⌘K");
        let k = Keystroke::parse("cmd-shift-p").unwrap();
        assert_eq!(chord_label(&[k], true), "⇧⌘P");
        let k = Keystroke::parse("ctrl-tab").unwrap();
        assert_eq!(chord_label(&[k], true), "⌃Tab");
    }
}
