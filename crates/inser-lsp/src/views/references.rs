//! Onglet « Références » (features/problems/ReferencesView.tsx) : résultat de
//! Rechercher toutes les références (ou de plusieurs définitions).

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::actions::OpenFile;
use inser_ui::typography::{self, Typography as _};

use crate::state::ReferenceItem;
use crate::store::LspStore;
use crate::views::{empty, file_header};

/// Décalage en octets de la colonne UTF-16 `col` (à partir de 0) dans `line`.
fn byte_of(line: &str, col: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in line.char_indices() {
        if units >= col {
            return byte;
        }
        units += ch.len_utf16();
    }
    line.len()
}

/// Extrait de la ligne, indentation retirée, en trois morceaux : avant, occurrence, après.
pub fn preview_parts(line: &str, col: u32, end_col: u32) -> (String, String, String) {
    let body = line.trim_start();
    let indent = &line[..line.len() - body.len()];
    let indent_units = indent.encode_utf16().count();
    let start_units = (col.saturating_sub(1) as usize).saturating_sub(indent_units);
    let end_units = (end_col.saturating_sub(1) as usize).saturating_sub(indent_units).max(start_units);
    let start = byte_of(body, start_units);
    let end = byte_of(body, end_units).max(start);
    (body[..start].to_string(), body[start..end].to_string(), body[end..].to_string())
}

pub struct ReferencesView {
    _subscriptions: Vec<Subscription>,
}

impl ReferencesView {
    pub fn new(_window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            let mut subscriptions = Vec::new();
            if let Some(store) = LspStore::global(cx) {
                subscriptions.push(cx.observe(&store, |_, _, cx| cx.notify()));
            }
            Self { _subscriptions: subscriptions }
        })
    }

    /// Libellé de l'onglet et son info-bulle (ViewTabs de TerminalPanel.tsx).
    pub fn tab_label() -> &'static str {
        tr("References", "Références")
    }

    pub fn tab_tooltip() -> &'static str {
        tr("References (Shift+F12)", "Références (Maj+F12)")
    }

    /// Bouton de l'en-tête quand l'onglet est affiché et a une liste (action `ClearReferences`).
    pub fn clear_label() -> &'static str {
        tr("Clear references", "Effacer les références")
    }

    /// Une recherche a-t-elle donné une liste ? L'onglet « Références » n'est montré qu'alors
    /// (ou quand il est la vue affichée).
    pub fn has_results(cx: &App) -> bool {
        LspStore::global(cx).is_some_and(|s| s.read(cx).state.references.is_some())
    }

    /// Titre de la liste (« Références de « X » », « Définitions »), affiché dans l'en-tête
    /// du panneau du bas quand l'onglet est la vue affichée.
    pub fn title(cx: &App) -> Option<String> {
        LspStore::global(cx)?.read(cx).state.references.as_ref().map(|r| r.title.clone())
    }

    /// Efface la liste (bouton « Effacer » de l'en-tête).
    pub fn clear(cx: &mut App) {
        if let Some(store) = LspStore::global(cx) {
            store.update(cx, |s, cx| {
                s.state.references = None;
                cx.notify();
            });
        }
    }

    fn preview(item: &ReferenceItem, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let Some(line) = &item.preview else {
            return div().text_color(t.fg_faint).child("…").into_any_element();
        };
        let (before, hit, after) = preview_parts(line, item.col, item.end_col);
        div()
            .min_w_0()
            .truncate()
            .flex()
            .text_role(typography::CODE_INLINE, cx)
            .text_color(t.fg_muted)
            .child(SharedString::from(before))
            .child(div().rounded(px(2.0)).bg(t.selection).text_color(t.fg).child(SharedString::from(hit)))
            .child(SharedString::from(after))
            .into_any_element()
    }
}

impl Render for ReferencesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let references = LspStore::global(cx).and_then(|s| s.read(cx).state.references.clone());
        let Some(references) = references else {
            return empty(tr("Place the cursor on a symbol and press Shift+F12.", "Placez le curseur sur un symbole puis Maj+F12."), cx);
        };
        let t = *cx.tokens();
        let mut groups: Vec<(&ReferenceItem, Vec<&ReferenceItem>)> = Vec::new();
        for item in &references.items {
            match groups.iter_mut().find(|(first, _)| first.file == item.file) {
                Some((_, list)) => list.push(item),
                None => groups.push((item, vec![item])),
            }
        }
        let mut children: Vec<AnyElement> = Vec::new();
        let mut ix = 0usize;
        for (first, items) in &groups {
            children.push(file_header(&first.file, items.len(), cx));
            for item in items {
                let action = OpenFile::at(item.file.clone(), Some(item.line), Some(item.col));
                // Nom accessible : le texte de la ligne (numéro, extrait).
                let name = match &item.preview {
                    Some(line) => format!("{} {}", item.line, line.trim()),
                    None => item.line.to_string(),
                };
                children.push(
                    div()
                        .id(ix)
                        // « Button » et non « ListBoxOption » : ce dernier est un texte statique pour macOS.
                        .role(gpui_kit::Role::Button)
                        .aria_label(name)
                        .mx(px(6.0))
                        .h(px(24.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .pl(px(28.0))
                        .pr(px(8.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.panel_hover))
                        .child(
                            div()
                                .w(px(32.0))
                                .flex_none()
                                .flex()
                                .justify_end()
                                .text_role(typography::META.tabular(), cx)
                                .text_color(t.fg_faint)
                                .child(SharedString::from(item.line.to_string())),
                        )
                        .child(Self::preview(item, cx))
                        .on_click(move |_, window, cx| window.dispatch_action(Box::new(action.clone()), cx))
                        .into_any_element(),
                );
                ix += 1;
            }
        }
        div()
            .id("lsp-references")
            .size_full()
            .overflow_y_scroll()
            .py(px(4.0))
            .text_role(typography::SIDEBAR_ROW, cx)
            .children(children)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extrait_sans_indentation_occurrence_isolee() {
        assert_eq!(
            preview_parts("    let total = a + b;", 9, 14),
            ("let ".into(), "total".into(), " = a + b;".into())
        );
        // Colonnes UTF-16 : `😀` compte pour deux.
        assert_eq!(preview_parts("\t😀 x", 5, 6), ("😀 ".into(), "x".into(), "".into()));
        // Bornes : occurrence vide en fin de ligne.
        assert_eq!(preview_parts("ab", 9, 3), ("ab".into(), "".into(), "".into()));
    }
}
