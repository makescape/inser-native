//! Une texture appartient aux dessins qui l'utilisent. GPUI conserve l'état d'un élément
//! tant qu'il figure dans la fenêtre. Quand il disparaît (remplacement, onglet masqué,
//! fermeture), on rend aussi sa texture, distincte du cache de décodage.

use std::sync::Arc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Image, ImageFormat, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Render, RenderImage, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task, Window, div, img,
};
use inser_core::backend::preview::proof::ImageRefusal;

/// Une trame du flux a son propre décodage, jamais partagé entre vues.
pub(crate) fn frame(image: Arc<RenderImage>, window: &mut Window, cx: &mut App) -> ImageSource {
    window.use_keyed_state(("preview-texture", image.id.0), cx, |_, cx| {
        cx.on_release(|image: &mut Arc<RenderImage>, cx| cx.drop_image(image.clone(), None)).detach();
        image.clone()
    });
    ImageSource::Render(image)
}

/// Une seule image décodée par capture, privée à la vue. L'entité survit au
/// changement d'onglet, mais seul son dessin possède la texture. Un PNG identique
/// dans une galerie ou une autre fenêtre garde son propre RenderImage.
pub(crate) struct Still {
    decoded: Option<Result<Arc<RenderImage>, ImageRefusal>>,
    fill: bool,
    _decode: Task<()>,
}

impl Still {
    fn new(prepare: impl FnOnce() -> Result<Image, ImageRefusal> + Send + 'static, fill: bool, cx: &mut Context<Self>) -> Self {
        let renderer = cx.svg_renderer();
        let decode = cx.background_executor().spawn(async move {
            prepare()?.to_image_data(renderer).map_err(|_| ImageRefusal::Corrupt)
        });
        let task = cx.spawn(async move |this, cx| {
            let result = decode.await;
            let _ = this.update(cx, |this, cx| {
                this.decoded = Some(result);
                cx.notify();
            });
        });
        Self { decoded: None, fill, _decode: task }
    }

    pub(crate) fn capture(prepare: impl FnOnce() -> Result<Vec<u8>, ImageRefusal> + Send + 'static, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self::new(move || Ok(Image::from_bytes(ImageFormat::Png, prepare()?)), true, cx))
    }

    /// La puce dépliée est le seul propriétaire de son aperçu.
    pub(crate) fn draft(source: Image, window: &mut Window, cx: &mut App) -> Entity<Self> {
        window.use_keyed_state(("draft-image", source.id()), cx, |_, cx| Self::new(move || Ok(source), false, cx))
    }

    #[cfg(test)]
    pub(crate) fn texture(&self) -> Arc<RenderImage> {
        self.decoded.as_ref().unwrap().as_ref().unwrap().clone()
    }
}

impl Render for Still {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.decoded {
            Some(Ok(image)) => img(frame(image.clone(), window, cx)).size_full().object_fit(if self.fill { ObjectFit::Fill } else { ObjectFit::Contain }).into_any_element(),
            Some(Err(error)) => div().id("capture-unreadable").role(gpui_kit::Role::Alert).aria_label(error.text()).test_support().child(error.text()).into_any_element(),
            None => div().size_full().into_any_element(),
        }
    }
}

/// Retirer la vue du dessin, conserver son propriétaire et la remonter. Contrôler le
/// premier dessin dans la même mise à jour, avant toute tâche de décodage.
#[cfg(test)]
pub(crate) fn check_return<V: gpui_kit::Render>(
    cx: &mut gpui_kit::TestAppContext, window: gpui_kit::AnyWindowHandle, view: &gpui_kit::Entity<V>, image: &RenderImage,
) {
    use gpui_kit::{AppContext as _, test::TestWindowExt as _};
    cx.update_window(window, |_, w, cx| {
        w.replace_root(cx, |_, _| gpui_kit::EmptyView);
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        assert!(!w.has_image_atlas_entry(image), "texture conservée sous un autre onglet");
        w.replace_root(cx, |w, cx| gpui_kit::base::Root::new(view.clone(), w, cx));
        w.render_frame(cx);
        assert!(w.has_image_atlas_entry(image), "premier dessin vide au retour");
    }).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::TestAppContext;
    use inser_agents::review::preview::double::PNG_1X1;

    #[gpui_kit::test]
    fn ani_capture_illisible_signalee_sans_relance(cx: &mut TestAppContext) {
        use inser_core::i18n::{Language, with_language};
        let window = cx.add_window(|_, cx| Still::new(|| Ok(Image::empty()), true, cx));
        cx.run_until_parked();
        for language in [Language::English, Language::French] {
            with_language(language, || cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("capture-unreadable").label(), Some(ImageRefusal::Corrupt.text()));
            }).unwrap());
        }
    }

    #[gpui_kit::test]
    fn ani_meme_capture_dans_deux_fenetres(cx: &mut TestAppContext) {
        let open = |cx: &mut TestAppContext| cx.add_window(|_, cx| Still::new(
            || Ok(Image::from_bytes(ImageFormat::Png, PNG_1X1.to_vec())), true, cx,
        ));
        let (a, b) = (open(cx), open(cx));
        cx.run_until_parked();
        let [first, second] = [a, b].map(|window| cx.update_window(window.into(), |view, w, cx| {
            w.render_frame(cx);
            let image = view.downcast::<Still>().unwrap().read(cx).texture();
            assert!(w.has_image_atlas_entry(&image));
            Arc::downgrade(&image)
        }).unwrap());
        assert!(!first.ptr_eq(&second));
        cx.update_window(a.into(), |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
        assert!(first.upgrade().is_none());
        cx.update_window(b.into(), |_, w, _| {
            assert!(w.has_image_atlas_entry(&second.upgrade().unwrap()));
            w.remove_window();
        }).unwrap();
        cx.run_until_parked();
        assert!(second.upgrade().is_none());
    }
}
