//! Amener en vue un élément d'une page des réglages. La page le pose autour de ce qu'elle veut
//! montrer ([`here`]) ; le panneau, qui tient le défilement, prend la demande ([`into_view`]). À part
//! du défilement automatique de GPUI, que les champs de saisie demandent aussi à chaque rendu.

use gpui_kit::{App, Bounds, Global, IntoElement, Pixels, ScrollHandle, Styled as _, Window, canvas, px};

#[derive(Default)]
struct Asked(Option<Bounds<Pixels>>);

impl Global for Asked {}

/// Demande que la place de son parent (`relative()`), et `margin` au-dessus et au-dessous, soit
/// visible. À ne rendre que le temps de la demande : la molette reste libre ensuite.
pub fn here(margin: Pixels) -> impl IntoElement {
    canvas(|bounds, _, cx: &mut App| cx.default_global::<Asked>().0 = Some(bounds), |_, _, _, _| {})
        .absolute()
        .left_0()
        .right_0()
        .top(-margin)
        .bottom(-margin)
}

/// Le décalage qui rend `item` visible dans `area` : le plus court ; le haut d'abord s'il n'y tient pas.
pub fn delta(item: Bounds<Pixels>, area: Bounds<Pixels>) -> Pixels {
    if item.top() < area.top() || item.size.height > area.size.height {
        area.top() - item.top()
    } else {
        (area.bottom() - item.bottom()).min(px(0.0))
    }
}

/// Après le calcul des enfants de la zone défilante : la demande de cette trame, s'il y en a une.
pub fn into_view(scroll: &ScrollHandle, window: &mut Window, cx: &mut App) {
    let Some(item) = cx.default_global::<Asked>().0.take() else { return };
    let delta = delta(item, scroll.bounds());
    if delta != px(0.0) {
        let mut offset = scroll.offset();
        offset.y = (offset.y + delta).min(px(0.0));
        scroll.set_offset(offset);
        window.on_next_frame(|w, _| w.refresh());
    }
}

/// La demande que personne n'a prise : une page rendue seule n'a pas de panneau qui défile.
#[cfg(test)]
pub fn asked(cx: &mut App) -> Option<Bounds<Pixels>> { cx.default_global::<Asked>().0.take() }

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, size};

    #[test]
    fn le_plus_court_chemin_vers_la_vue() {
        let at = |top: f32, height: f32| Bounds { origin: point(px(0.0), px(top)), size: size(px(100.0), px(height)) };
        let area = at(100.0, 400.0);
        assert_eq!(delta(at(200.0, 50.0), area), px(0.0), "déjà visible");
        assert_eq!(delta(at(600.0, 50.0), area), px(-150.0), "dessous : son bas au bas");
        assert_eq!(delta(at(40.0, 50.0), area), px(60.0), "dessus : son haut au haut");
        assert_eq!(delta(at(300.0, 900.0), area), px(-200.0), "trop haut pour tenir : son début");
    }
}
