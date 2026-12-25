//! Icônes de fichiers (DESIGN.md, « Icônes de fichiers ») : Lucide « File* »,
//! teintées par type (`ft_*`). En mode Editor, la recherche, Git et la palette prennent le thème
//! d'icônes de l'explorateur ; celles-ci restent celles du mode Agents.

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{AnyElement, App, IntoElement, Rgba, Styled, px};
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;

/// Famille d'un nom de fichier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Rust,
    Ts,
    Js,
    Json,
    Config,
    Markdown,
    Css,
    Html,
    Python,
    Lock,
    Image,
    Other,
}

pub fn kind_of(name: &str) -> FileKind {
    let lower = name.to_lowercase();
    if lower.ends_with(".lock") || lower.contains("-lock.") {
        return FileKind::Lock;
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "rs" => FileKind::Rust,
        "ts" | "tsx" | "mts" | "cts" => FileKind::Ts,
        "js" | "jsx" | "mjs" | "cjs" => FileKind::Js,
        "json" | "jsonc" => FileKind::Json,
        "toml" | "yaml" | "yml" | "ini" => FileKind::Config,
        "md" | "markdown" => FileKind::Markdown,
        "css" | "scss" => FileKind::Css,
        "html" | "htm" => FileKind::Html,
        "py" => FileKind::Python,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" => FileKind::Image,
        _ => FileKind::Other,
    }
}

/// Icône 14 px (par défaut) d'un fichier, teintée par son type.
pub fn file_icon(name: &str, size: f32, cx: &App) -> AnyElement {
    if inser_ui::appearance::surface(cx) == inser_ui::appearance::Surface::Editor
        && let Some(icon) = inser_ui::hooks::Hooks::file_icon(name, size, cx)
    {
        return icon;
    }
    let t = cx.tokens();
    let (icon, color): (Lucide, Rgba) = match kind_of(name) {
        FileKind::Rust => (Lucide::FileCode, t.ft_rust),
        FileKind::Ts => (Lucide::FileCode, t.ft_ts),
        FileKind::Js => (Lucide::FileCode, t.ft_js),
        FileKind::Json => (Lucide::FileBraces, t.ft_json),
        FileKind::Config => (Lucide::FileCog, t.ft_config),
        FileKind::Markdown => (Lucide::FileText, t.ft_md),
        FileKind::Css => (Lucide::FileCode, t.ft_css),
        FileKind::Html => (Lucide::FileCode, t.ft_html),
        FileKind::Python => (Lucide::FileCode, t.ft_py),
        FileKind::Lock => (Lucide::FileLock, t.fg_faint),
        FileKind::Image => (Lucide::FileImage, t.ft_image),
        FileKind::Other => (Lucide::File, t.fg_muted),
    };
    Icon::new(icon).with_size(px(size)).text_color(color).flex_none().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn familles() {
        assert_eq!(kind_of("main.rs"), FileKind::Rust);
        assert_eq!(kind_of("Cargo.lock"), FileKind::Lock);
        assert_eq!(kind_of("bun-lock.json"), FileKind::Lock);
        assert_eq!(kind_of("README.MD"), FileKind::Markdown);
        assert_eq!(kind_of("Makefile"), FileKind::Other);
    }
}
