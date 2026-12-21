//! Vues du LSP : panneau du bas (Problèmes, Références) et barre d'état.

pub mod problems;
pub mod references;
pub mod status;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px,
};
use inser_ui::primitives::{Lucide, count_badge};
use inser_ui::workspace::{FileKey, WorkspaceHandle};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use gpui_kit::component::{Icon, Sizable};

use crate::paths::{base_name, parent_path, relative_path, root_of};

/// Fichier et dossier (relatif à la racine du fichier) d'un chemin, avec son compteur
/// (FileHeader de ProblemsView.tsx) : ligne de 26 px.
pub(crate) fn file_header(file: &FileKey, count: usize, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let root = cx
        .has_global::<WorkspaceHandle>()
        .then(|| {
            let ws = WorkspaceHandle::get(cx).read(cx);
            root_of(file, &ws.folders).map(|f| f.root.path.clone())
        })
        .flatten();
    let relative = relative_path(root.as_deref(), &file.path);
    let dir = if relative == file.path {
        parent_path(&file.path).to_string()
    } else {
        relative.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default()
    };
    let name = base_name(&file.path).to_string();
    div()
        // Titre du groupe : un seul en-tête par fichier dans une liste, id dérivé de sa clé.
        .id(SharedString::from(format!("file-{}-{}", file.machine, file.path)))
        .role(gpui_kit::Role::Heading)
        .aria_label(relative.clone())
        .flex()
        .items_center()
        .h(px(26.0))
        .px(px(12.0))
        .gap(px(6.0))
        .text_color(t.fg)
        .child(Icon::new(Lucide::File).with_size(px(14.0)).text_color(t.fg_muted).flex_none())
        .child(div().truncate().child(SharedString::from(name)))
        .when(!dir.is_empty(), |d| {
            d.child(div().min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(SharedString::from(dir)))
        })
        .child(div().ml(px(4.0)).flex_none().child(count_badge(count, cx)))
        .into_any_element()
}

/// Message centré d'une vue vide, en `fg-muted`.
pub(crate) fn empty(message: &'static str, cx: &App) -> AnyElement {
    div()
        .id("lsp-empty")
        .role(gpui_kit::Role::Label)
        .aria_label(message)
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .text_role(typography::BODY, cx)
        .text_color(cx.tokens().fg_muted)
        .child(message)
        .into_any_element()
}
