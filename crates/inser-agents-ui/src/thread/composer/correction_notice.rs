//! US14 · Au-dessus du champ, l'avis d'une correction de PR confirmée puis refusée : la fiche de
//! la session a pu être fermée entre-temps, le refus se lit donc aussi dans le fil. La demande,
//! son texte et sa sélection restent dans la fiche ; « Masquer » ne retire que l'avis.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px};
use inser_agents::review::actions::correction::PrCorrections;
use inser_core::i18n::tr;
use inser_ui::primitives::Lucide;
use inser_ui::typography::size;

use super::super::queue_tray::th_text_button;
use crate::theme::ThreadTheme;

pub fn correction_notice(task_id: &str, text: String, th: &ThreadTheme) -> impl IntoElement {
    let task = task_id.to_string();
    div()
        .id("correction-notice")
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
        .text_color(th.warning_fg)
        .child(div().flex_none().child(Icon::new(Lucide::TriangleAlert).with_size(th.rem(0.875))))
        .child(div().min_w_0().flex_1().child(text))
        .child(
            th_text_button("correction-notice-dismiss", tr("Dismiss", "Masquer"), false, th)
                .on_click(move |_, _, cx| {
                    PrCorrections::global(cx).update(cx, |c, cx| c.dismiss_notice(&task, cx));
                })
                .test_support(),
        )
        .test_support()
}
