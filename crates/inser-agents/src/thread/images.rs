//! Les images qu'une réponse de l'agent nomme (`![vue](out.png)`, `[plan](a/plan.svg)`,
//! `` `image.png` ``), pour les montrer sous elle. Le chemin vient du texte d'un modèle : seul un
//! fichier ordinaire du dossier de la session est lu, liens résolus, borné en poids et en taille.
//! La capture d'une fenêtre consentie, jointe au brouillon d'un fil (US25), est dans [`capture`].

pub mod capture;

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::harness::ImageRef;
use crate::review::links::file_link;

/// Au plus autant d'images sous une réponse.
pub const MAX_IMAGES: usize = 4;
const MAX_BYTES: u64 = 20 << 20;
/// Une image décodée pèse quatre octets par pixel : au-delà, elle n'est pas montrée.
const MAX_PIXELS: usize = 40_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Svg,
}

/// Une image prête à montrer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundImage {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
    pub width: usize,
    pub height: usize,
    pub bytes: Vec<u8>,
}

fn kind_of(path: &str) -> Option<Kind> {
    Some(match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => Kind::Png,
        "jpg" | "jpeg" => Kind::Jpeg,
        "gif" => Kind::Gif,
        "webp" => Kind::Webp,
        "svg" => Kind::Svg,
        _ => return None,
    })
}

/// Le chemin d'image d'un lien Markdown (`%20`, `file://` ; http refusé).
fn linked_image(raw: &str) -> Option<String> {
    file_link(raw.trim()).map(|t| t.path).filter(|p| !p.contains("://") && kind_of(p).is_some())
}

/// Un morceau de réponse : du Markdown, ou une image seule sur sa ligne (son chemin).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    Image(String),
}

/// Coupe `text` aux images seules sur leur ligne dont `known` dit qu'elles ont été lues : elles se
/// montrent là où l'agent les a mises. Les blocs de code, listes et citations restent entiers.
pub fn split_images(text: &str, known: impl Fn(&str) -> bool) -> Vec<Piece> {
    static ALONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^ {0,3}!\[[^\]]*\]\(\s*<?([^)>\n]+?)>?(?:\s+"[^"\n]*")?\s*\)\s*$"#).expect("motif"));
    let mut out = vec![];
    let mut pending = String::new();
    let mut fence: Option<&str> = None;
    let flush = |pending: &mut String, out: &mut Vec<Piece>| {
        let piece = std::mem::take(pending);
        if !piece.trim().is_empty() {
            out.push(Piece::Text(piece.trim_matches('\n').to_string()));
        }
    };
    for line in text.lines() {
        let mark = ["```", "~~~"].into_iter().find(|f| line.trim_start().starts_with(f));
        let image = match (fence, mark) {
            (None, None) => ALONE.captures(line).and_then(|c| linked_image(&c[1])).filter(|p| known(p)),
            _ => None,
        };
        match (fence, mark) {
            (None, Some(f)) => fence = Some(f),
            (Some(f), Some(g)) if f == g => fence = None,
            _ => {}
        }
        if let Some(path) = image {
            flush(&mut pending, &mut out);
            out.push(Piece::Image(path));
        } else {
            pending.push_str(line);
            pending.push('\n');
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// Le SVG à dessiner en `width` × `height` : net à cette taille, et dans la police de l'interface
/// (`font`, sous macOS : le moteur de rendu ne connaît pas `system-ui` et prenait Helvetica, ou
/// Times sans police demandée). Le fichier, lui, n'est pas touché.
pub fn svg_for_display(bytes: &[u8], width: f32, height: f32, font: Option<&str>) -> Vec<u8> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<svg\b[^>]*>").expect("motif"));
    static SIDES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\s(?:width|height)\s*=\s*(?:"[^"]*"|'[^']*')"#).expect("motif"));
    static FAMILY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(font-family\s*=\s*")([^"]*)|(font-family\s*=\s*')([^']*)|(font-family\s*:\s*)([^;}"<]*)"#).expect("motif"));
    let (Ok(text), Some((w, h))) = (std::str::from_utf8(bytes), svg_size(bytes)) else { return bytes.to_vec() };
    let Some(tag) = TAG.find(text) else { return bytes.to_vec() };
    let inner = tag.as_str().trim_start_matches("<svg").trim_end_matches('>');
    let mut root = format!(r#"<svg width="{width}" height="{height}""#);
    if !inner.contains("viewBox") {
        root.push_str(&format!(r#" viewBox="0 0 {w} {h}""#));
    }
    if let Some(font) = font.filter(|_| !inner.contains("font-family")) {
        root.push_str(&format!(r#" font-family="{font}""#));
    }
    root.push_str(&SIDES.replace_all(inner, ""));
    root.push('>');
    let text = format!("{}{root}{}", &text[..tag.start()], &text[tag.end()..]);
    let Some(font) = font else { return text.into_bytes() };
    let replaced = FAMILY.replace_all(&text, |c: &regex::Captures<'_>| {
        let (key, list) = [(1, 2), (3, 4), (5, 6)].into_iter().find_map(|(k, v)| Some((c.get(k)?.as_str(), c.get(v)?.as_str()))).unwrap_or_default();
        let first = list.split(',').next().unwrap_or_default().trim().trim_matches(['\'', '"']).to_ascii_lowercase();
        let interface = matches!(
            first.as_str(),
            "system-ui" | "-apple-system" | "blinkmacsystemfont" | "ui-sans-serif" | "sans-serif" | "inter" | "segoe ui" | "roboto"
        ) || first.starts_with("sf pro");
        format!("{key}{}", if interface { font } else { list })
    });
    replaced.into_owned().into_bytes()
}

/// Les chemins d'image que `text` nomme, dans l'ordre, sans doublon. Les blocs de code n'en
/// nomment pas : ce sont des exemples ou des commandes.
pub fn image_names(text: &str) -> Vec<String> {
    static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?ms)^[ \t]*(```|~~~).*?(^[ \t]*(```|~~~)|\z)").expect("motif"));
    static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\]\(\s*<?([^)>\n]+?)>?(?:\s+"[^"\n]*")?\s*\)|`([^`\n]+)`"#).expect("motif"));
    let text = FENCE.replace_all(text, "\n");
    let mut out: Vec<String> = Vec::new();
    for found in NAMED.captures_iter(&text) {
        let link = found.get(1).is_some();
        let raw = found.get(1).or(found.get(2)).map_or("", |m| m.as_str()).trim();
        // Un lien est une adresse (`%20`, `file://`, http refusé) ; du code en ligne, un nom.
        let path = if link { linked_image(raw) } else { Some(raw.to_string()).filter(|p| !p.contains("://") && kind_of(p).is_some()) };
        let Some(path) = path else { continue };
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out.truncate(MAX_IMAGES);
    out
}

/// Lit `name` dans `folder` ; `None` : absente, hors du dossier, trop lourde, ou pas une image.
pub fn read_image(folder: &Path, name: &str) -> Option<FoundImage> {
    let kind = kind_of(name)?;
    let root = folder.canonicalize().ok()?;
    // `join` garde un chemin absolu : il doit lui aussi mener dans le dossier.
    let path = root.join(name).canonicalize().ok()?;
    let info = path.metadata().ok()?;
    if !path.starts_with(&root) || !info.is_file() || info.len() > MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let (width, height) = if kind == Kind::Svg { svg_size(&bytes)? } else { raster_size(&bytes, kind)? };
    let fits = width > 0 && height > 0 && width.checked_mul(height).is_some_and(|n| n <= MAX_PIXELS);
    let name = path.file_name()?.to_string_lossy().into_owned();
    fits.then_some(FoundImage { name, path, kind, width, height, bytes })
}

/// Lit une image que l'agent s'est montrée, là où le harness la garde, sous le nom qu'il lui a
/// donné (`figure 1`, un chemin).
pub fn read_shown(image: &ImageRef) -> Option<FoundImage> {
    let path = Path::new(image.path.as_deref()?);
    let mut found = read_image(path.parent()?, path.file_name()?.to_str()?)?;
    let label = image.label.as_deref().unwrap_or_default().rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let label = if label.is_empty() { "image" } else { label };
    let same = kind_of(label) == Some(found.kind);
    found.name = if same { label.to_string() } else { format!("{label}.{}", path.extension()?.to_str()?) };
    Some(found)
}

/// La taille annoncée, si le contenu est bien du type que dit l'extension.
fn raster_size(bytes: &[u8], kind: Kind) -> Option<(usize, usize)> {
    use imagesize::ImageType;
    let same = matches!(
        (imagesize::image_type(bytes).ok()?, kind),
        (ImageType::Png, Kind::Png) | (ImageType::Jpeg, Kind::Jpeg) | (ImageType::Gif, Kind::Gif) | (ImageType::Webp, Kind::Webp)
    );
    let size = imagesize::blob_size(bytes).ok().filter(|_| same)?;
    Some((size.width, size.height))
}

/// `width` et `height` de la balise `svg`, sinon sa `viewBox` ; 512 px de côté sans l'un ni l'autre.
fn svg_size(bytes: &[u8]) -> Option<(usize, usize)> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<svg\b[^>]*>").expect("motif"));
    static SIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\s(width|height)\s*=\s*["']\s*([0-9.]+)(?:px)?\s*["']"#).expect("motif"));
    static BOX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\sviewBox\s*=\s*["']\s*[-0-9.]+[\s,]+[-0-9.]+[\s,]+([0-9.]+)[\s,]+([0-9.]+)"#).expect("motif"));
    let text = std::str::from_utf8(bytes).ok()?;
    let tag = TAG.find(text)?.as_str();
    let number = |s: &str| s.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 1.0).map(|n| n.round() as usize);
    let side = |name: &str| SIDE.captures_iter(tag).find(|c| &c[1] == name).and_then(|c| number(&c[2]));
    if let (Some(w), Some(h)) = (side("width"), side("height")) {
        return Some((w, h));
    }
    Some(BOX.captures(tag).and_then(|c| Some((number(&c[1])?, number(&c[2])?))).unwrap_or((512, 512)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un PNG d'en-tête valide, de `w` × `h`.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        out.extend(w.to_be_bytes());
        out.extend(h.to_be_bytes());
        out.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        out
    }

    #[test]
    fn les_noms_d_image_d_une_reponse() {
        let text = "Le fichier est `image.png`, `make_image.py` à côté. ![vue](<out/ma vue.webp>) et [plan](a%20b/plan.SVG \"Plan\").\n\
                    Encore `image.png`, https://x.fr/a.png, [web](https://x.fr/b.png).\n```sh\nopen `faux.png`\n```\n";
        assert_eq!(image_names(text), ["image.png", "out/ma vue.webp", "a b/plan.SVG"]);
        assert!(image_names("Rien, ni image.png sans marque.").is_empty());
        let many: String = (0..9).map(|i| format!("`{i}.png` ")).collect();
        assert_eq!(image_names(&many).len(), MAX_IMAGES);
    }

    #[test]
    fn une_image_seule_sur_sa_ligne_se_montre_a_sa_place() {
        let text = "Avant.\n\n![Plan : a (b)](plan.svg)\n\n### Suite\n- ![puce](plan.svg)\n```\n![code](plan.svg)\n```\n![perdue](absente.png)\n";
        let text = text.replace(" (b)", "");
        let pieces = split_images(&text, |p| p == "plan.svg");
        let (text, image) = (|t: &str| Piece::Text(t.into()), Piece::Image("plan.svg".into()));
        let after = "### Suite\n- ![puce](plan.svg)\n```\n![code](plan.svg)\n```\n![perdue](absente.png)";
        assert_eq!(pieces, [text("Avant."), image.clone(), text(after)]);
        assert_eq!(split_images("![x](plan.svg)", |_| true), [image]);
        assert_eq!(split_images("rien", |_| true), [text("rien")]);
    }

    #[test]
    fn un_svg_prend_la_taille_montree_et_la_police_de_l_interface() {
        let show = |svg: &str, font| String::from_utf8(svg_for_display(svg.as_bytes(), 728.0, 520.0, font)).unwrap();
        let svg = r#"<svg xmlns="x" width="680" height='486'><text font-family="system-ui, sans-serif" stroke-width="2" style="font-family: 'Courier New'">a</text></svg>"#;
        assert_eq!(
            show(svg, Some("System Font")),
            r#"<svg width="728" height="520" viewBox="0 0 680 486" font-family="System Font" xmlns="x"><text font-family="System Font" stroke-width="2" style="font-family: 'Courier New'">a</text></svg>"#
        );
        assert_eq!(show(r#"<svg viewBox="0 0 8 4" font-family="Georgia"/>"#, Some("F")), r#"<svg width="728" height="520" viewBox="0 0 8 4" font-family="Georgia"/>"#);
        assert_eq!(show(r#"<svg viewBox="0 0 8 4"><g font-family="Inter"/></svg>"#, None), r#"<svg width="728" height="520" viewBox="0 0 8 4"><g font-family="Inter"/></svg>"#);
    }

    #[test]
    fn une_image_montree_a_l_agent_prend_son_nom() {
        let work = tempfile::tempdir().unwrap();
        let kept = work.path().join("abc.png");
        std::fs::write(&kept, png(30, 20)).unwrap();
        let name = |label: Option<&str>, path: &Path| {
            let path = Some(path.to_str().unwrap().to_string());
            read_shown(&ImageRef { sha256: "abc".into(), mime_type: "image/png".into(), width: 30, height: 20, label: label.map(Into::into), path }).map(|i| i.name)
        };
        assert_eq!(name(Some("figure 1"), &kept).as_deref(), Some("figure 1.png"));
        assert_eq!(name(Some("out/ventes.png"), &kept).as_deref(), Some("ventes.png"));
        assert_eq!(name(Some("photo.jpg"), &kept).as_deref(), Some("photo.jpg.png"));
        assert_eq!(name(None, &kept).as_deref(), Some("image.png"));
        assert_eq!(name(None, &work.path().join("partie.png")), None);
    }

    #[test]
    fn seules_les_images_du_dossier_sont_lues() {
        let work = tempfile::tempdir().unwrap();
        let folder = work.path().join("session");
        std::fs::create_dir_all(folder.join("out")).unwrap();
        let write = |name: &str, bytes: &[u8]| std::fs::write(folder.join(name), bytes).unwrap();
        write("a.png", &png(1200, 800));
        write("out/b.svg", b"<?xml version='1.0'?><svg viewBox='0 0 40 20' xmlns='x'/>");
        write("texte.png", b"pas une image");
        write("bombe.png", &png(60_000, 60_000));
        std::fs::write(work.path().join("secret.png"), png(10, 10)).unwrap();
        let found = read_image(&folder, "a.png").unwrap();
        assert_eq!((found.name.as_str(), found.width, found.height, found.kind), ("a.png", 1200, 800, Kind::Png));
        assert_eq!(read_image(&folder, "./out/b.svg").map(|i| (i.width, i.height)), Some((40, 20)));
        let full = folder.join("a.png");
        assert!(read_image(&folder, full.to_str().unwrap()).is_some(), "un chemin complet dans le dossier");
        let outside = work.path().join("secret.png");
        for refused in ["absente.png", "texte.png", "bombe.png", "out", "../secret.png", outside.to_str().unwrap()] {
            assert_eq!(read_image(&folder, refused), None, "{refused}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, folder.join("lien.png")).unwrap();
            assert_eq!(read_image(&folder, "lien.png"), None, "un lien ne mène pas dehors");
        }
    }
}
