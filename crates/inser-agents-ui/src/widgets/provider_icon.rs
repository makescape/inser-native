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
    mono: bool,
}

macro_rules! logo {
    ($engine:literal, $file:literal, $mono:literal) => {
        Logo { engine: $engine, svg: include_str!(concat!("../../../../assets/llm/", $file)), mono: $mono }
    };
}

const LOGOS: &[Logo] = &[
    logo!("claude", "claudecode-color.svg", false),
    logo!("claude-bash", "claudecode-color.svg", false),
    // La marque Claude des compteurs d'usage (le moteur garde la mascotte de Claude Code).
    logo!("claude-mark", "claude-color.svg", false),
    logo!("codex", "codex-color.svg", false),
    logo!("opencode", "opencode.svg", true),
    logo!("gemini", "geminicli-color.svg", false),
    logo!("copilot", "githubcopilot.svg", true),
    logo!("cursor", "cursor.svg", true),
    logo!("grok", "grok.svg", true),
    logo!("qwen", "qwen-color.svg", false),
    logo!("kimi", "kimi-color.svg", true),
    logo!("kiro", "kiro-color.svg", false),
    logo!("goose", "goose.svg", true),
    logo!("cline", "cline.svg", true),
    logo!("amp", "amp-color.svg", false),
    logo!("ollama", "ollama.svg", true),
    logo!("openrouter", "openrouter-color.svg", false),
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
    if logo.mono {
        // Monochrome : la forme sert de masque sur la couleur du texte.
        return Icon::default().data(logo.svg.as_bytes()).with_size(px(size)).text_color(color).into_any_element();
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
