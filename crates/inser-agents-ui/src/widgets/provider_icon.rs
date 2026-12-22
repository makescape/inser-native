//! Logos des fournisseurs (`ProviderIcon.tsx`) : lobe-icons, MIT ; voir THIRD_PARTY_NOTICES.md
//! de l'app d'origine. Les SVG sont embarqués (`assets/llm/`). Une icône en couleur s'affiche
//! telle quelle ; une icône monochrome est peinte dans la couleur du texte (le masque de
//! l'original) : un `svg` GPUI, qui peint sa forme dans la couleur du texte.

use std::sync::Arc;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{AnyElement, App, Image, ImageFormat, ImageSource, IntoElement, ParentElement, Rgba, Styled, div, img, px};
use inser_ui::primitives::Lucide;

use super::status::agent_color;

struct Logo {
    engine: &'static str,
    svg: &'static str,
    paint: Paint,
}

/// Une forme d'une seule couleur est tracée à la taille exacte, donc nette partout. Seuls les
/// logos à plusieurs couleurs passent par une image.
#[derive(Clone, Copy)]
enum Paint {
    /// La couleur du texte autour.
    Text,
    /// La couleur de la marque.
    Brand(u32),
    /// Les couleurs du fichier.
    File,
}

macro_rules! logo {
    ($engine:literal, $file:literal, $paint:expr) => {
        Logo { engine: $engine, svg: include_str!(concat!("../../../../assets/llm/", $file)), paint: $paint }
    };
}

const LOGOS: &[Logo] = &[
    logo!("claude", "claude-color.svg", Paint::Brand(0xD97757)),
    logo!("claude-bash", "claude-color.svg", Paint::Brand(0xD97757)),
    logo!("codex", "openai.svg", Paint::Text),
    logo!("opencode", "opencode.svg", Paint::Text),
    logo!("gemini", "geminicli-color.svg", Paint::File),
    logo!("copilot", "githubcopilot.svg", Paint::Text),
    logo!("cursor", "cursor.svg", Paint::Text),
    logo!("grok", "grok.svg", Paint::Text),
    logo!("qwen", "qwen-color.svg", Paint::File),
    logo!("kimi", "kimi-color.svg", Paint::Text),
    logo!("kiro", "kiro-color.svg", Paint::File),
    logo!("goose", "goose.svg", Paint::Text),
    logo!("cline", "cline.svg", Paint::Text),
    logo!("amp", "amp-color.svg", Paint::File),
    logo!("ollama", "ollama.svg", Paint::Text),
    logo!("openrouter", "openrouter-color.svg", Paint::File),
];

/// Le moteur a-t-il un logo propre ?
pub fn has_logo(engine: &str) -> bool {
    LOGOS.iter().any(|l| l.engine == engine)
}

/// Moteurs sans logo propre, dessinés par un glyphe générique : le moteur compatible OpenAI
/// sert n'importe quel point d'accès, il ne prend pas le logo d'un fournisseur.
fn generic(engine: &str) -> Option<Lucide> {
    match engine {
        "openai-compatible" => Some(Lucide::Plug),
        _ => None,
    }
}

/// Le SVG d'un logo en couleur, rastérisé grand : net une fois réduit.
pub fn prepared_svg(svg: &str) -> String {
    svg.replace("width=\"1em\"", "width=\"64\"").replace("height=\"1em\"", "height=\"64\"")
}

/// Icône d'un moteur, par son identifiant ; repli : glyphe générique, sinon pastille teintée.
/// `color` : la couleur du texte autour (pour les logos monochromes et le glyphe).
pub fn provider_icon(engine: &str, size: f32, color: Rgba, cx: &App) -> AnyElement {
    let Some(logo) = LOGOS.iter().find(|l| l.engine == engine) else {
        if let Some(icon) = generic(engine) {
            return div()
                .flex_none()
                .text_color(color)
                .child(Icon::new(icon).with_size(px(size)))
                .into_any_element();
        }
        return div()
            .flex_none()
            .size(px(size))
            .rounded(px(3.0))
            .bg(agent_color(engine, cx))
            .into_any_element();
    };
    let tint = match logo.paint {
        Paint::Text => Some(color),
        Paint::Brand(brand) => Some(gpui_kit::rgb(brand)),
        Paint::File => None,
    };
    if let Some(tint) = tint {
        return Icon::default().data(logo.svg.as_bytes()).with_size(px(size)).text_color(tint).into_any_element();
    }
    let image = Arc::new(Image::from_bytes(ImageFormat::Svg, prepared_svg(logo.svg).into_bytes()));
    img(ImageSource::Image(image)).flex_none().size(px(size)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logos_connus() {
        for e in ["claude", "claude-bash", "codex", "opencode", "gemini", "openrouter"] {
            assert!(has_logo(e), "{e}");
        }
        assert!(!has_logo("openai-compatible"));
        assert_eq!(generic("openai-compatible"), Some(Lucide::Plug));
    }

    #[test]
    fn logo_en_couleur_agrandi() {
        let svg = r##"<svg height="1em" width="1em"><path fill="#1783FF"/></svg>"##;
        let out = prepared_svg(svg);
        assert!(out.contains("height=\"64\" width=\"64\""));
        assert!(out.contains("#1783FF"));
    }
}
