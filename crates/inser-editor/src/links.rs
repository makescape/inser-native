//! Liens de l'aperçu Markdown (features/preview/links.ts) : liste blanche. Un lien n'est
//! jamais confié à la fenêtre : il devient une ancre, un fichier du workspace sur la même
//! machine, ou une adresse web à copier. Tout le reste est bloqué.

use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::workspace::FileKey;

use crate::paths::{MachinePath, is_inside, parent_path, root_of};

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// Titre du même aperçu (déjà décodé ; vide : haut du document).
    Anchor(String),
    /// Fichier d'une racine du workspace, même machine que le Markdown.
    File { file: FileKey, anchor: Option<String> },
    /// `http`, `https` ou `mailto` : copié, jamais chargé.
    External(String),
    Blocked(String),
}

/// Contrôles C0/C1, espaces et caractères invisibles ou bidirectionnels.
fn deceptive(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c as u32,
            0x00..=0x1f | 0x7f..=0x9f | 0xad | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x2064 | 0xfeff)
    })
}

fn scheme_of(href: &str) -> Option<String> {
    let mut chars = href.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (i, c) in chars {
        if c == ':' {
            return Some(href[..i].to_lowercase());
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
            return None;
        }
    }
    None
}

/// `decodeURIComponent` : `None` sur une séquence invalide.
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn blocked(reason: &str) -> LinkTarget {
    LinkTarget::Blocked(reason.into())
}

fn starts_with_two_seps(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && matches!(b[0], b'/' | b'\\') && matches!(b[1], b'/' | b'\\')
}

fn has_drive_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_windows_path(path: &str) -> bool {
    has_drive_prefix(path) || path.starts_with("\\\\")
}

pub fn classify_link<R: MachinePath>(href: &str, file: &FileKey, roots: &[R]) -> LinkTarget {
    if href.is_empty() {
        return blocked(tr("empty link", "lien vide"));
    }
    if deceptive(href) || href.starts_with(char::is_whitespace) || href.ends_with(char::is_whitespace) {
        return blocked(tr("misleading characters", "caractères trompeurs"));
    }
    if let Some(scheme) = scheme_of(href) {
        if scheme == "http" || scheme == "https" {
            let rest = &href[scheme.len() + 1..];
            let host_ok = rest
                .strip_prefix("//")
                .and_then(|r| r.chars().next())
                .is_some_and(|c| !c.is_whitespace() && !matches!(c, '/' | '?' | '#' | '\\'));
            if host_ok {
                return LinkTarget::External(href.into());
            }
        }
        if scheme == "mailto" && href.len() > 7 {
            return LinkTarget::External(href.into());
        }
        return blocked(&tr_format!("“{scheme}” scheme", "schéma « {scheme} »"));
    }
    if let Some(rest) = href.strip_prefix('#') {
        return match decode(rest) {
            Some(a) if !deceptive(&a) => LinkTarget::Anchor(a),
            _ => blocked(tr("invalid anchor", "ancre invalide")),
        };
    }
    if starts_with_two_seps(href) {
        return blocked(tr("network host or path", "hôte ou chemin réseau"));
    }
    // Requête ignorée, ancre gardée : `a.md?x=1#titre`.
    let cut = href.find(['?', '#']).unwrap_or(href.len());
    let raw_path = &href[..cut];
    let anchor = match href.find('#') {
        Some(i) => decode(&href[i + 1..]),
        None => Some(String::new()),
    };
    let (Some(path), Some(anchor)) = (decode(raw_path), anchor) else { return blocked(tr("invalid encoding", "encodage invalide")) };
    if deceptive(&path) || deceptive(&anchor) {
        return blocked(tr("misleading characters", "caractères trompeurs"));
    }
    let anchor = (!anchor.is_empty()).then_some(anchor);
    if path.is_empty() {
        return LinkTarget::File { file: file.clone(), anchor };
    }
    if starts_with_two_seps(&path) || has_drive_prefix(&path) {
        return blocked(tr("absolute path", "chemin absolu"));
    }
    let Some(root) = root_of(file, roots) else { return blocked(tr("file outside workspace", "fichier hors du workspace")) };
    let windows = is_windows_path(root.root_path());
    let absolute = if windows { path.starts_with(['\\', '/']) } else { path.starts_with('/') };
    let base = if absolute { root.root_path() } else { parent_path(&file.path) };
    match resolve(base, &path, windows) {
        Some(resolved) if is_inside(root.root_path(), &resolved) => {
            LinkTarget::File { file: FileKey { machine: file.machine.clone(), path: resolved }, anchor }
        }
        _ => blocked(tr("path outside root folder", "sortie de la racine")),
    }
}

/// `base` + `relative` (`.` et `..` résolus), avec le séparateur du workspace ; `None` si
/// l'on remonte au-dessus de la base du chemin.
fn resolve(base: &str, relative: &str, windows: bool) -> Option<String> {
    let sep = if windows { "\\" } else { "/" };
    let (prefix, rest) = if windows && base.starts_with("\\\\") {
        let parts: Vec<&str> = base[2..].split(['\\', '/']).collect();
        let prefix = format!("\\\\{}", parts.iter().take(2).copied().collect::<Vec<_>>().join("\\"));
        (prefix, parts.iter().skip(2).copied().collect::<Vec<_>>().join("/"))
    } else if windows {
        (base[..2].to_string(), base[2..].to_string())
    } else {
        (String::new(), base.to_string())
    };
    let mut segments: Vec<String> = rest.split(['\\', '/']).filter(|s| !s.is_empty()).map(str::to_string).collect();
    let parts: Vec<&str> = if windows { relative.split(['\\', '/']).collect() } else { relative.split('/').collect() };
    for segment in parts {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            segments.pop()?;
            continue;
        }
        // Flux NTFS, segments réduits à des points ou des espaces.
        if windows && (segment.contains([':', '*', '?', '"', '<', '>', '|']) || segment.chars().all(|c| c == '.' || c == ' ')) {
            return None;
        }
        segments.push(segment.to_string());
    }
    Some(format!("{prefix}{sep}{}", segments.join(sep)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VPS: &str = "ssh:deploy@vps:22";

    fn roots() -> Vec<FileKey> {
        vec![FileKey::local("C:\\Users\\kev\\proj"), FileKey { machine: VPS.into(), path: "/home/u/app".into() }]
    }
    fn win() -> FileKey {
        FileKey::local("C:\\Users\\kev\\proj\\docs\\guide.md")
    }
    fn posix() -> FileKey {
        FileKey { machine: VPS.into(), path: "/home/u/app/docs/guide.md".into() }
    }
    fn c(href: &str, file: &FileKey) -> LinkTarget {
        classify_link(href, file, &roots())
    }
    fn blocked_(href: &str, file: &FileKey) -> bool {
        matches!(c(href, file), LinkTarget::Blocked(_))
    }
    fn at(path: &str) -> LinkTarget {
        LinkTarget::File { file: FileKey::local(path), anchor: None }
    }

    #[test]
    fn ancres() {
        assert_eq!(c("#titre", &win()), LinkTarget::Anchor("titre".into()));
        assert_eq!(c("#%C3%A9t%C3%A9-2", &win()), LinkTarget::Anchor("été-2".into()));
        assert_eq!(c("#", &win()), LinkTarget::Anchor(String::new()));
        assert!(blocked_("#%E0%A4%A", &win()));
    }

    #[test]
    fn fichiers_relatifs_windows() {
        assert_eq!(c("a.md", &win()), at("C:\\Users\\kev\\proj\\docs\\a.md"));
        assert_eq!(c("./sous/b.md", &win()), at("C:\\Users\\kev\\proj\\docs\\sous\\b.md"));
        assert_eq!(
            c("../README.md#install", &win()),
            LinkTarget::File { file: FileKey::local("C:\\Users\\kev\\proj\\README.md"), anchor: Some("install".into()) }
        );
        assert_eq!(c("mon%20fichier.md?raw=1", &win()), at("C:\\Users\\kev\\proj\\docs\\mon fichier.md"));
        assert_eq!(
            c("a b.md?x#y", &win()),
            LinkTarget::File { file: FileKey::local("C:\\Users\\kev\\proj\\docs\\a b.md"), anchor: Some("y".into()) }
        );
        assert_eq!(c("/src/main.rs", &win()), at("C:\\Users\\kev\\proj\\src\\main.rs"));
        assert_eq!(c("..\\src\\x.ts", &win()), at("C:\\Users\\kev\\proj\\src\\x.ts"));
        assert_eq!(c("?v=2", &win()), LinkTarget::File { file: win(), anchor: None });
    }

    #[test]
    fn fichiers_relatifs_posix() {
        let at = |p: &str| LinkTarget::File { file: FileKey { machine: VPS.into(), path: p.into() }, anchor: None };
        assert_eq!(c("./a.md", &posix()), at("/home/u/app/docs/a.md"));
        assert_eq!(
            c("../src/a%3Ab.ts#L3", &posix()),
            LinkTarget::File { file: FileKey { machine: VPS.into(), path: "/home/u/app/src/a:b.ts".into() }, anchor: Some("L3".into()) }
        );
        assert_eq!(c("/Makefile", &posix()), at("/home/u/app/Makefile"));
        assert_eq!(c("a\\b.md", &posix()), at("/home/u/app/docs/a\\b.md"));
    }

    #[test]
    fn sortie_de_la_racine() {
        for href in ["../../x.md", "../../../../../../etc/passwd", "/../x", "%2E%2E/%2E%2E/x", "..%2F..%2Fx", "/..\\..\\x"] {
            assert!(blocked_(href, &win()), "{href}");
        }
        for href in ["../../x.md", "/../../etc/passwd", "%2e%2e/%2e%2e/x"] {
            assert!(blocked_(href, &posix()), "{href}");
        }
        assert!(blocked_("../../proj2/a.md", &win()));
        assert!(matches!(c("../../proj/a.md", &win()), LinkTarget::File { .. }));
    }

    #[test]
    fn hors_racine() {
        let outside = FileKey::local("D:\\notes\\a.md");
        assert!(blocked_("b.md", &outside));
        assert!(matches!(c("#t", &outside), LinkTarget::Anchor(_)));
        assert!(blocked_("b.md", &FileKey { machine: "ssh:autre:22".into(), path: "/home/u/app/a.md".into() }));
    }

    #[test]
    fn adresses_externes() {
        assert_eq!(c("https://ex.com/a?b#c", &win()), LinkTarget::External("https://ex.com/a?b#c".into()));
        assert_eq!(c("HTTP://EX.COM", &win()), LinkTarget::External("HTTP://EX.COM".into()));
        assert_eq!(c("mailto:moi@ex.fr", &win()), LinkTarget::External("mailto:moi@ex.fr".into()));
        for href in ["http:ex.com", "https://", "mailto:"] {
            assert!(blocked_(href, &win()), "{href}");
        }
    }

    #[test]
    fn schemas_dangereux_et_deguisements() {
        for href in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "java\nscript:alert(1)",
            " javascript:alert(1)",
            "javascript:alert(1) ",
            "\u{0}javascript:alert(1)",
            "\u{200b}javascript:alert(1)",
            "\u{202e}javascript:alert(1)",
            "\u{feff}javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "file:///C:/Windows/win.ini",
            "tauri://localhost",
            "ipc://localhost",
            "//evil.com/x",
            "\\\\evil\\share\\x",
            "/\\evil.com",
            "\\/evil.com",
            "%2F%2Fevil.com",
            "%5C%5Cevil%5Cshare",
            "C:\\Windows\\win.ini",
            "C:/Windows/win.ini",
            "c:x",
            "%43:/Windows/win.ini",
            "a.md%00.txt",
            "a%0Ab.md",
            "a.md:flux",
            "...",
            "%E0%A4%A",
            "",
        ] {
            assert!(blocked_(href, &win()), "{href:?}");
        }
    }
}
