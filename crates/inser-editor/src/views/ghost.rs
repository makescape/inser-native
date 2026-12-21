//! Fantôme sous le pointeur pendant un glisser (editor/DragGhost.tsx) : icône et nom de
//! l'onglet ou du fichier, ou poignée et onglet actif d'un groupe ; « + » quand Ctrl copie.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Styled, Window,
    div, px,
};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{Lucide, floating};

use super::common::icon;
use crate::icons::file_icon;
use crate::layout::drop::DragItem;
use crate::model::TabKey;
use crate::paths::base_name;
use crate::store::EditorHandle;

/// Décalage du fantôme par rapport au pointeur : il ne masque pas la cible.
const OFFSET: (f32, f32) = (14.0, 16.0);

#[derive(Clone, Copy, PartialEq)]
enum GhostKind {
    File,
    Diff,
    Preview,
    Group,
}

pub struct DragGhost {
    name: SharedString,
    kind: GhostKind,
    /// Où le pointeur a saisi l'élément : le fantôme se cale sur le pointeur.
    grab: Point<Pixels>,
    pub copy: bool,
}

/// Nom affiché de l'objet glissé.
pub fn item_name(item: &DragItem, cx: &App) -> String {
    let store = EditorHandle::try_get(cx);
    let s = store.as_ref().map(|s| s.read(cx));
    match item {
        DragItem::Tab { tab, .. } => s
            .and_then(|s| s.g.files.get(tab).map(|t| t.name.clone()))
            .unwrap_or_else(|| base_name(&tab.file().path).to_string()),
        DragItem::File { file } => base_name(&file.path).to_string(),
        DragItem::Group { group } => s
            .and_then(|s| s.g.groups.get(group).and_then(|g| g.active.clone()).and_then(|k| s.g.files.get(&k)).map(|t| t.name.clone()))
            .unwrap_or_else(|| tr("Empty group", "Groupe vide").into()),
    }
}

pub fn new_ghost(item: &DragItem, grab: Point<Pixels>, cx: &mut App) -> Entity<DragGhost> {
    let kind = match item {
        DragItem::Group { .. } => GhostKind::Group,
        DragItem::Tab { tab: TabKey::Diff(..), .. } => GhostKind::Diff,
        DragItem::Tab { tab: TabKey::Preview(..), .. } => GhostKind::Preview,
        _ => GhostKind::File,
    };
    let name = item_name(item, cx).into();
    cx.new(|_| DragGhost { name, kind, grab, copy: false })
}

impl Render for DragGhost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let glyph = match self.kind {
            GhostKind::Group => icon(Lucide::GripVertical, 14.0, t.fg_faint).into_any_element(),
            GhostKind::Diff => icon(Lucide::GitCompare, 14.0, t.fg_muted).into_any_element(),
            GhostKind::Preview => icon(Lucide::Eye, 14.0, t.fg_muted).into_any_element(),
            GhostKind::File => file_icon(&self.name, 14.0, cx),
        };
        // Près du bord droit de la fenêtre, le fantôme passe à gauche du pointeur.
        let pointer = window.mouse_position();
        let flip = pointer.x > window.viewport_size().width - px(280.0);
        let left = if flip { self.grab.x - px(OFFSET.0 + 256.0) } else { self.grab.x + px(OFFSET.0) };
        div().pl(left.max(px(0.0))).pt(self.grab.y + px(OFFSET.1)).child(
            floating(cx)
                .flex()
                .items_center()
                .gap(px(6.0))
                .h(px(28.0))
                .max_w(px(256.0))
                .pl(px(8.0))
                .pr(px(10.0))
                .rounded(px(8.0))
                .text_role(typography::TAB, cx)
                .text_color(t.fg)
                .child(glyph)
                .child(div().truncate().child(self.name.clone()))
                .when(self.copy, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(16.0))
                            .rounded_full()
                            .border_1()
                            .border_color(t.hairline)
                            .child(icon(Lucide::Plus, 11.0, t.fg_muted)),
                    )
                }),
        )
    }
}
