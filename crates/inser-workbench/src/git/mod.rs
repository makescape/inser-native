//! Git : modèle global (découverte, état, opérations), vue du panneau latéral et
//! branche de la barre d'état.

pub mod model;
pub mod repos;
mod view;

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px,
};
use inser_core::tr_format;
use inser_ui::actions::ShowGit;
use inser_ui::typography::Typography as _;
use inser_ui::vscode::{self, Codicon};

pub use model::{GitHandle, GitModel};
pub use repos::{Section, Tone};
pub use view::GitPanel;

/// Branche Git de la barre d'état : icône, nom suivi de « * » si des fichiers ont changé, ↑↓ si
/// amont ; ouvre la vue Git. Rien sans dépôt lu.
/// À rendre depuis une vue qui observe `GitHandle::get(cx)`.
pub fn git_status_item(cx: &App) -> Option<AnyElement> {
    let model = GitHandle::try_get(cx)?;
    let m = model.read(cx);
    let branch = m.status.as_ref()?.branch.clone();
    let changed = m.changed_count;
    let label = repos::branch_label(&branch);
    let sync = repos::sync_label(&branch);
    let summary = tr_format!("{changed} changed file{s}", "{changed} fichier{s} modifié{s}",
        s = if changed == 1 || (changed == 0 && inser_core::i18n::is_fr()) { "" } else { "s" }
    );
    let title: SharedString = inser_ui::keys::in_text(&tr_format!("Branch {label}{} — {summary}. Show Git (Ctrl+Shift+G)", "Branche {label}{} — {summary}. Afficher Git (Ctrl+Maj+G)",
        branch.upstream.as_ref().map(|u| tr_format!(" (tracking {u})", " (suit {u})")).unwrap_or_default()
    ))
    .into();
    Some(
        vscode::status_item("status-git", cx)
            .aria_label(label.clone())
            .aria_description(title.clone())
            .min_w_0()
            .child(Icon::from(Codicon::GitBranch).with_size(px(16.0)).flex_none())
            // « main* » : la copie de travail a des modifications.
            .child(div().max_w(px(192.0)).truncate().child(if changed > 0 { format!("{label}*") } else { label }))
            .when(!sync.is_empty(), |d| d.child(div().flex_none().tabular_nums().child(sync)))
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowGit), cx))
            .into_any_element(),
    )
}
