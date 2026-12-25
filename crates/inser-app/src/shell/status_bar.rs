//! Barre d'état, à la mesure de celle de VS Code. À gauche : machine(s),
//! branche Git, problèmes, accord en attente (« Ctrl+K… »), avis du serveur de langage. À
//! droite, pour l'onglet actif : serveur de langage, position du curseur, encodage, fins de
//! ligne et langage ; un diff ou un aperçu est en lecture seule. Absente quand elle n'a rien à
//! dire (aucun dossier ouvert).

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, Keystroke, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::vscode;
use inser_ui::workspace::{TabKind, WorkspaceHandle};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};

use super::Shell;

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

/// La barre a-t-elle quelque chose à montrer ? Ni un accord en attente, ni une connexion SSH encore
/// sans dossier ne la font apparaître : tout le corps sauterait pour un état passager.
fn has_content(cx: &App) -> bool {
    let ws = WorkspaceHandle::get(cx).read(cx);
    let lsp_message = || {
        inser_lsp::LspStore::global(cx).is_some_and(|s| {
            let state = &s.read(cx).state;
            state.notice.is_some() || state.error.is_some()
        })
    };
    !ws.folders.is_empty() || ws.active_file.is_some() || lsp_message()
}

pub fn render(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    if !has_content(cx) {
        // Les cartes gardent sous elles la marge des autres bords.
        return div().flex_none().h(px(super::GAP)).into_any_element();
    }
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

    let text = |label: SharedString| div().flex_none().px(px(8.0)).child(label);
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(vscode::STATUS_BAR))
        .px(px(12.0))
        .gap(px(2.0))
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(t.fg_muted)
        .id("status-bar")
        .role(gpui_kit::Role::Group)
        .aria_label(tr("Status bar", "Barre d'état"))
        .child(slots.machine_status.clone())
        .children(git)
        .child(slots.problem_counts.clone())
        .when_some(chord, |d, chord| {
            let chord = SharedString::from(format!("{chord}…"));
            d.child(div().id("st-chord").role(gpui_kit::Role::Label).aria_label(chord.clone()).flex_none().px(px(8.0)).text_color(t.fg).child(chord))
        })
        .child(div().flex().flex_1().min_w_0().items_center().child(slots.lsp_notice.clone()))
        .when(has_file, |d| {
            d.child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .map(|d| match read_only {
                        Some(label) => d.child(text(label.into())),
                        None => d
                            .child(slots.lsp_status.clone())
                            .when_some(cursor, |d, c| {
                                // Chiffres tabulaires : la position ne fait pas danser la barre.
                                let at = tr_format!("Ln {}, Col {}", "L {}, col {}", c.line, c.col);
                                d.child(text(at.into()).tabular_nums())
                            })
                            .child(text("UTF-8".into()))
                            .when_some(line_ending, |d, e| d.child(text(e.into()))),
                    })
                    .when_some(language, |d, l| d.child(text(l.into()))),
            )
        })
        .test_support()
        .into_any_element()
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
