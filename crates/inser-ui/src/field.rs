//! Champs de saisie posés dans un cadre fait main (fond, filet, icône, boutons).
//!
//! Le `Input` et le `Textarea` de gpui-component ajoutent toujours leur propre marge
//! horizontale (`Size::input_px`, 10 px en taille Medium), même avec `appearance(false)` :
//! dans un cadre qui a déjà sa marge, le texte et le curseur partaient deux fois plus loin
//! du bord. Ici, la marge (ou l'écart après l'icône) du cadre est la seule.
//!
//! Leur cadre pose aussi sa propre taille de texte (`input_text_size` : 0,875 rem, soit 11,375 px
//! à l’échelle de base) et son interligne (1,25 rem), qui l'emportent sur ce qu'hérite le texte saisi :
//! un rôle posé sur un `div` parent n'atteint donc pas le champ. Le rôle se pose sur le
//! composant lui-même (son style passe après les siens), d'où le `role` de [`bare_input`] et de
//! [`flush_textarea`].

use gpui_kit::component::Size;
use gpui_kit::component::input::{Input, InputState, Textarea};
use gpui_kit::{App, Div, Entity, ParentElement, Pixels, Styled, div};

use crate::typography::{TextRole, Typography as _};

/// Marge horizontale que le `Textarea` pose de chaque côté de son texte
/// (`editor_paddings` de gpui-component, taille Medium) ; elle ne se règle pas par le style.
pub fn textarea_inset() -> Pixels {
    Size::Medium.input_px()
}

/// Un champ sur une ligne sans fond ni filet ni marge horizontale : le cadre qui l'entoure
/// porte la marge du texte. Le texte saisi et le placeholder prennent `role` (famille, taille à
/// l'échelle du réglage, interligne, graisse).
pub fn bare_input(state: &Entity<InputState>, role: TextRole, cx: &App) -> Input {
    Input::new(state).appearance(false).px_0().text_role(role, cx)
}

/// Un champ sur une ligne avec le cadre de gpui-component (fond, filet `input`) : le filet ne
/// change ni de couleur ni d'anneau au focus, le curseur seul le montre.
pub fn framed_input(state: &Entity<InputState>, role: TextRole, cx: &App) -> Input {
    Input::new(state).focus_bordered(false).text_role(role, cx)
}

/// Un `Textarea` sans fond ni filet (`appearance(false)` posé par l'appelant) dont le texte
/// s'aligne sur la marge du cadre : la zone de saisie déborde dans cette marge d'autant que sa
/// marge interne, comme le `margin: -0.25rem; padding: 0.25rem` du compositeur React.
/// Le cadre doit donc avoir au moins [`textarea_inset`] de marge de chaque côté. Le texte prend
/// `role` (le compositeur : `typography::COMPOSER`, 15 px / 1,42).
pub fn flush_textarea(textarea: Textarea, role: TextRole, cx: &App) -> Div {
    let inset = textarea_inset();
    div().mx(-inset).child(textarea.text_role(role, cx))
}

/// Les bordures peintes d'une image (position, épaisseurs, couleur), triées. Un champ montre son
/// focus par le seul curseur : avec ou sans focus, la liste reste la même. Sert aux tests
/// (`Window::painted_quads`) par [`assert_focus_keeps_borders!`](crate::assert_focus_keeps_borders).
#[cfg(feature = "test-support")]
pub fn painted_borders(quads: &[gpui_kit::Quad]) -> Vec<String> {
    let mut out: Vec<String> = quads
        .iter()
        .filter(|q| [q.border_widths.top, q.border_widths.right, q.border_widths.bottom, q.border_widths.left].iter().any(|w| w.as_f32() > 0.0))
        .map(|q| format!("{:?} {:?} {:?}", q.bounds, q.border_widths, q.border_color))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Échoue si le champ qui a le focus (`w.focused`) change une bordure de la fenêtre quand il le
/// perd puis le reprend : ni couleur, ni épaisseur, ni position. `$w` : `&mut Window`, `$cx` :
/// `&mut App`, dans un crate de test qui active `gpui-kit/test-support`.
#[cfg(feature = "test-support")]
#[macro_export]
macro_rules! assert_focus_keeps_borders {
    ($what:expr, $w:expr, $cx:expr) => {{
        use gpui_kit::test::TestWindowExt as _;
        let (what, w, cx): (&str, &mut gpui_kit::Window, &mut gpui_kit::App) = ($what, $w, $cx);
        w.render_frame(cx);
        let handle = w.focused(cx).unwrap_or_else(|| panic!("{what} : aucun champ n'a le focus"));
        let focused = $crate::field::painted_borders(&w.painted_quads());
        w.blur(cx);
        w.render_frame(cx);
        assert!(!handle.is_focused(w), "{what} : le champ garde le focus");
        let rest = $crate::field::painted_borders(&w.painted_quads());
        w.focus(&handle, cx);
        w.render_frame(cx);
        assert!(handle.is_focused(w), "{what} : le champ ne reprend pas le focus");
        let again = $crate::field::painted_borders(&w.painted_quads());
        assert_eq!(focused, rest, "{what} : la bordure change quand le champ perd le focus");
        assert_eq!(again, rest, "{what} : la bordure change quand le champ reprend le focus");
    }};
}

#[cfg(test)]
mod tests {
    use super::textarea_inset;
    use gpui_kit::px;

    #[test]
    fn la_marge_du_textarea_est_celle_de_gpui_component_en_taille_medium() {
        // Si gpui-component change cette valeur, les champs multi-lignes se décalent : à revoir.
        assert_eq!(textarea_inset(), px(10.0));
    }
}
