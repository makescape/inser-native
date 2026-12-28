//! Briques communes du mode Agents (`ProviderIcon.tsx`, `status.tsx`, `Toaster.tsx`,
//! `ResizeHandle.tsx`, `thread/Menu.tsx`, `thread/useCopy.ts`, `thread/ChatMarkdown.tsx`,
//! `settings/ui.tsx`).

pub mod chat_markdown;
pub mod copy;
pub mod menu;
pub mod modal_focus;
pub mod no_harness;
pub(crate) mod painted;
pub mod provider_icon;
pub mod resize_handle;
pub mod settings_ui;
pub mod source_ready;
pub mod status;
pub mod toaster;

pub use chat_markdown::{ChatMarkdown, Variant};
pub use copy::{CopyState, use_copy};
pub use menu::{MenuAlign, MenuItem, MenuPopup, MenuSide, MenuState};
pub use provider_icon::provider_icon;
pub use resize_handle::ResizeHandle;
pub use status::{status, status_icon};
pub use toaster::Toaster;

/// Enfant d'une ligne `.truncate()`. Seul le texte réellement coupé mérite
/// une infobulle, même après un redimensionnement ou un changement de police.
pub fn overflow_text(id: impl Into<gpui_kit::ElementId>, label: impl Into<gpui_kit::SharedString>) -> gpui_kit::InteractiveText {
    let label = label.into();
    let text = gpui_kit::StyledText::new(label.clone());
    let layout = text.layout().clone();
    gpui_kit::InteractiveText::new(id, text).tooltip(move |_, w, cx| {
        (layout.text() != label.as_str()).then(|| inser_ui::primitives::tooltip(label.clone(), w, cx))
    })
}

#[cfg(test)]
mod tests {
    use super::overflow_text;
    use gpui_kit::base::TestSupportExt as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};
    use inser_ui::TokensExt as _;
    use std::time::Duration;

    struct Labels;

    impl Render for Labels {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().flex_col().p(px(20.)).children([("wide", 240.), ("narrow", 56.)].map(|(id, width)| {
                div().id(id).w(px(width)).truncate().child(overflow_text("name", "Example model · high effort")).test_support()
            }))
        }
    }

    #[gpui_kit::test]
    fn overflow_text_affiche_une_infobulle_seulement_si_le_texte_est_coupe(cx: &mut gpui_kit::TestAppContext) {
        let window = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Labels)).unwrap().0
        });
        for (id, expected) in [("wide", false), ("narrow", true), ("wide", false)] {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.hover(id, cx);
            }).unwrap();
            cx.run_until_parked();
            cx.dispatcher.advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                let popover: gpui_kit::Background = cx.tokens().raised.into();
                assert_eq!(w.painted_quads().iter().any(|q| q.background == popover), expected, "{id}");
            }).unwrap();
        }
    }
}
