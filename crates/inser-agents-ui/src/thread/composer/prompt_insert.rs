//! US38 · Au-dessus du champ, l'avis d'un texte de prompt MCP inséré dans le brouillon : il dit
//! d'où vient le texte, qu'il s'agit d'un contenu externe et non d'une commande, et que rien n'est
//! parti. « Annuler l'insertion » rend le brouillon exact d'avant ; « Garder » retire l'avis.
//! L'avis disparaît de lui-même dès que le brouillon est retouché (l'annulation n'écrase rien).

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px};
use inser_agents::compose::prompts::{PromptInsert, PromptInserts};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::size;

use super::super::queue_tray::th_text_button;
use crate::theme::ThreadTheme;

/// Le texte de l'avis, aussi son nom accessible.
pub fn notice_text(record: &PromptInsert) -> String {
    tr_format!(
        "Text from the MCP prompt {} · {} was added to your draft. It is external content, not a command. Nothing was sent.",
        "Le texte du prompt MCP {} · {} a été ajouté au brouillon. C’est un contenu externe, pas une commande. Rien n’a été envoyé.",
        record.server,
        record.prompt
    )
}

pub fn prompt_insert_notice(task_id: &str, record: &PromptInsert, th: &ThreadTheme) -> impl IntoElement {
    let (undo, keep) = (task_id.to_string(), task_id.to_string());
    let text = notice_text(record);
    div()
        .id("prompt-insert-notice")
        .role(gpui_kit::Role::Status)
        .aria_label(text.clone())
        .mb(px(6.0))
        .flex()
        .flex_wrap()
        .min_w_0()
        .items_center()
        .gap(px(6.0))
        .px(px(4.0))
        .text_size(th.text(size::XS))
        .text_color(th.muted_fg)
        .child(div().flex_none().child(Icon::new(Lucide::Info).with_size(th.rem(0.875))))
        .child(div().min_w_0().flex_1().child(text))
        .child(
            th_text_button("prompt-insert-undo", tr("Undo insertion", "Annuler l’insertion"), false, th)
                .on_click(move |_, _, cx| {
                    PromptInserts::global(cx).update(cx, |i, cx| i.undo(&undo, cx));
                })
                .test_support(),
        )
        .child(
            th_text_button("prompt-insert-keep", tr("Keep", "Garder"), true, th)
                .on_click(move |_, _, cx| PromptInserts::global(cx).update(cx, |i, cx| i.keep(&keep, cx)))
                .test_support(),
        )
        .test_support()
}
