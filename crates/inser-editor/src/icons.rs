//! Icônes de fichiers (features/explorer/FileIcon.tsx, materialIcons.ts) : Material Icon
//! Theme par défaut (SVG embarqués, variantes « _light » sur le thème Clair), ou les
//! icônes Lucide teintées par type (thème « Minimal »).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use gpui_kit::{AnyElement, App, Global, Image, ImageFormat, IntoElement, Rgba, Styled, div, img, px};
use inser_ui::primitives::Lucide;
use inser_ui::{InserTheme, TokensExt};
use serde::Deserialize;

include!(concat!(env!("OUT_DIR"), "/file_icons.rs"));

pub use inser_ui::settings::IconTheme;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Table {
    file: String,
    folder: String,
    file_names: HashMap<String, String>,
    file_extensions: HashMap<String, String>,
    folder_names: HashMap<String, String>,
    files: HashMap<String, String>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    serde_json::from_str(include_str!("material_icons.json")).unwrap_or_else(|_| Table {
        file: "file".into(),
        folder: "folder".into(),
        file_names: HashMap::new(),
        file_extensions: HashMap::new(),
        folder_names: HashMap::new(),
        files: HashMap::new(),
    })
});

/// Icône Material d'un fichier : nom exact, puis extension la plus longue, puis défaut.
pub fn material_file_icon(name: &str) -> &'static str {
    let t = &*TABLE;
    let lower = name.to_lowercase();
    if let Some(id) = t.file_names.get(&lower) {
        return id;
    }
    // « .eslintrc.json » essaie « eslintrc.json » puis « json ».
    for (i, c) in lower.char_indices() {
        if c == '.'
            && let Some(id) = t.file_extensions.get(&lower[i + 1..])
        {
            return id;
        }
    }
    &t.file
}

/// Icône Material d'un dossier (`name` : son nom propre, src, .github…).
pub fn material_folder_icon(name: Option<&str>, open: bool) -> String {
    let t = &*TABLE;
    let icon = name.and_then(|n| t.folder_names.get(&n.to_lowercase())).unwrap_or(&t.folder);
    if open { format!("{icon}-open") } else { icon.clone() }
}

/// Nom du fichier SVG (sans extension) d'une icône.
pub fn material_icon_file(id: &str) -> &str {
    TABLE.files.get(id).map(String::as_str).unwrap_or(id)
}

fn svg_bytes(file: &str) -> Option<&'static [u8]> {
    FILE_ICONS.binary_search_by(|(n, _)| n.cmp(&file)).ok().map(|i| FILE_ICONS[i].1)
}

/// Images décodées une fois, par fichier SVG.
#[derive(Default)]
struct ImageCache(HashMap<&'static str, Arc<Image>>);

impl Global for ImageCache {}

fn material_image(id: &str, light: bool, cx: &mut App) -> Option<Arc<Image>> {
    let file = material_icon_file(id);
    let light_name = format!("{file}_light");
    let (name, bytes) = light
        .then(|| svg_bytes(&light_name).map(|b| (light_name.clone(), b)))
        .flatten()
        .or_else(|| svg_bytes(file).map(|b| (file.to_string(), b)))?;
    let key = FILE_ICONS.iter().find(|(n, _)| *n == name).map(|(n, _)| *n)?;
    if !cx.has_global::<ImageCache>() {
        cx.set_global(ImageCache::default());
    }
    let cache = &mut cx.global_mut::<ImageCache>().0;
    Some(cache.entry(key).or_insert_with(|| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()))).clone())
}

fn icon_theme(cx: &App) -> IconTheme {
    inser_ui::settings::SettingsHandle::current(cx).icon_theme
}

fn is_light(cx: &App) -> bool {
    cx.try_global::<InserTheme>().is_some_and(|t| !t.resolved.is_dark())
}

/// Icône Lucide et teinte d'un fichier (thème Minimal).
fn minimal_kind(name: &str, cx: &App) -> (Lucide, Rgba) {
    let t = cx.tokens();
    let lower = name.to_lowercase();
    let lock = |s: &str| {
        ["lock.json", "lock.yaml", "lock.yml"].iter().any(|suffix| {
            s.strip_suffix(suffix).is_some_and(|rest| rest.is_empty() || rest.ends_with('-') || rest.ends_with('.'))
        })
    };
    if lock(&lower) {
        return (Lucide::FileLock, t.fg_faint);
    }
    let ext = match lower.rfind('.') {
        Some(dot) if dot > 0 => &lower[dot + 1..],
        _ => "",
    };
    match ext {
        "rs" => (Lucide::FileCode, t.ft_rust),
        "ts" | "tsx" | "mts" | "cts" => (Lucide::FileCode, t.ft_ts),
        "js" | "jsx" | "mjs" | "cjs" => (Lucide::FileCode, t.ft_js),
        "json" | "jsonc" => (Lucide::FileBraces, t.ft_json),
        "toml" | "yaml" | "yml" | "ini" => (Lucide::FileCog, t.ft_config),
        "md" | "mdx" => (Lucide::FileText, t.ft_md),
        "css" | "scss" => (Lucide::FileCode, t.ft_css),
        "html" | "htm" => (Lucide::FileCode, t.ft_html),
        "py" => (Lucide::FileCode, t.ft_py),
        "lock" => (Lucide::FileLock, t.fg_faint),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "avif" => (Lucide::FileImage, t.ft_image),
        _ => (Lucide::File, t.fg_muted),
    }
}

fn lucide(icon: Lucide, color: Rgba, size: f32) -> AnyElement {
    gpui_kit::component::Icon::new(icon).size(px(size)).text_color(color).flex_none().into_any_element()
}

fn sized_image(image: Option<Arc<Image>>, size: f32) -> AnyElement {
    match image {
        Some(image) => img(image).size(px(size)).flex_none().into_any_element(),
        None => div().size(px(size)).flex_none().into_any_element(),
    }
}

/// Icône d'un fichier, par son nom.
pub fn file_icon(name: &str, size: f32, cx: &mut App) -> AnyElement {
    match icon_theme(cx) {
        IconTheme::Material => {
            let light = is_light(cx);
            sized_image(material_image(material_file_icon(name), light, cx), size)
        }
        IconTheme::Minimal => {
            let (icon, color) = minimal_kind(name, cx);
            lucide(icon, color, size)
        }
    }
}

/// Icône d'un dossier ; `name` donne l'icône propre au dossier (src, .github, docs…).
pub fn folder_icon(name: Option<&str>, open: bool, size: f32, cx: &mut App) -> AnyElement {
    match icon_theme(cx) {
        IconTheme::Material => {
            let light = is_light(cx);
            sized_image(material_image(&material_folder_icon(name, open), light, cx), size)
        }
        IconTheme::Minimal => {
            let color = cx.tokens().ft_folder;
            lucide(if open { Lucide::FolderOpen } else { Lucide::Folder }, color, size)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fichiers_nom_exact_extension_defaut() {
        for (name, icon) in [
            ("Cargo.toml", "toml"),
            ("Cargo.lock", "lock"),
            ("package.json", "nodejs"),
            ("README.md", "readme"),
            (".gitignore", "git"),
            ("foo.d.ts", "typescript-def"),
            ("App.tsx", "react_ts"),
            ("App.test.tsx", "test-jsx"),
            ("main.rs", "rust"),
            ("index.ts", "typescript"),
            ("Makefile", "makefile"),
            ("LICENSE", "license"),
            ("install.ps1", "powershell"),
            ("build.sh", "console"),
            ("update.json", "json"),
            ("config.yml", "yaml"),
            ("notes.unknownext", "file"),
            ("sans-extension", "file"),
        ] {
            assert_eq!(material_file_icon(name), icon, "{name}");
        }
    }

    #[test]
    fn dossiers() {
        assert_eq!(material_folder_icon(Some(".github"), false), "folder-github");
        assert_eq!(material_folder_icon(Some("src"), false), "folder-src");
        assert_eq!(material_folder_icon(Some("src"), true), "folder-src-open");
        assert_eq!(material_folder_icon(Some("Docs"), false), "folder-docs");
        assert_eq!(material_folder_icon(Some("node_modules"), false), "folder-node");
        assert_eq!(material_folder_icon(Some("target"), false), "folder-target");
        assert_eq!(material_folder_icon(Some("pas-un-dossier-connu"), false), "folder");
        assert_eq!(material_folder_icon(Some("pas-un-dossier-connu"), true), "folder-open");
        assert_eq!(material_folder_icon(None, true), "folder-open");
    }

    #[test]
    fn chaque_icone_resolue_a_son_svg() {
        for id in [
            material_file_icon("foo.d.ts").to_string(),
            material_file_icon("x").to_string(),
            material_folder_icon(Some("src"), true),
            material_folder_icon(Some(".github"), true),
            material_folder_icon(None, false),
        ] {
            assert!(svg_bytes(material_icon_file(&id)).is_some(), "{id}");
        }
        assert!(FILE_ICONS.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
