//! Chemins ⇄ URI `file://` (même règle qu'inser-core, `lsp::uri`), comparaison des
//! chemins et racine d'un fichier (lib/fileKey.ts, lib/paths.ts de l'app React).

use inser_ui::workspace::{FileKey, Folder};

pub use inser_core::lsp::uri::{path_to_uri, uri_to_path};

fn drive_of(path: &str) -> Option<char> {
    let mut chars = path.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    if chars.next() != Some(':') {
        return None;
    }
    match chars.next() {
        None | Some('\\') | Some('/') => Some(letter),
        _ => None,
    }
}

/// Clé de comparaison d'un chemin : Windows ignore la casse et le séparateur.
pub fn path_key(path: &str) -> String {
    if drive_of(path).is_some() || path.starts_with("\\\\") {
        path.replace('/', "\\").to_lowercase()
    } else {
        path.to_string()
    }
}

/// Identité d'un fichier : machine et clé de chemin.
pub fn identity_of(file: &FileKey) -> FileKey {
    FileKey { machine: file.machine.clone(), path: path_key(&file.path) }
}

/// Même fichier, à la casse et au séparateur près sous Windows.
pub fn same_file(a: &FileKey, b: &FileKey) -> bool {
    a == b || identity_of(a) == identity_of(b)
}

/// Forme comparable d'un dossier, sans séparateur final.
fn dir_key(path: &str) -> String {
    path_key(path).trim_end_matches(['\\', '/']).to_string()
}

/// `path` est-il `dir` ou à l'intérieur ? Préfixe strict : `C:\a` ne contient pas `C:\ab`.
pub fn is_inside(dir: &str, path: &str) -> bool {
    let base = dir_key(dir);
    let target = path_key(path);
    if target == base || dir_key(path) == base {
        return true;
    }
    target.starts_with(&base) && matches!(target[base.len()..].chars().next(), Some('\\' | '/'))
}

/// Racine la plus profonde, de même machine, qui contient le fichier.
pub fn root_of<'a>(file: &FileKey, folders: &'a [Folder]) -> Option<&'a Folder> {
    folders
        .iter()
        .filter(|f| f.root.machine == file.machine && is_inside(&f.root.path, &file.path))
        .max_by_key(|f| dir_key(&f.root.path).len())
}

/// Dernier segment d'un chemin.
pub fn base_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Dossier parent d'un chemin.
pub fn parent_path(path: &str) -> &str {
    match path.rfind(['\\', '/']) {
        None => path,
        Some(0) => &path[..1],
        Some(cut) => &path[..cut],
    }
}

/// Chemin relatif à la racine, séparé par `/`, ou le chemin tel quel s'il est hors racine.
pub fn relative_path(root: Option<&str>, path: &str) -> String {
    let Some(root) = root else { return path.to_string() };
    let base = root.trim_end_matches(['\\', '/']);
    let inside = path == root
        || (path.starts_with(base) && matches!(path[base.len()..].chars().next(), Some('\\' | '/')));
    if !inside {
        return path.to_string();
    }
    path[base.len()..].split(['\\', '/']).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Mêmes cas qu'inser/src/lsp/uri.test.ts : les deux côtés suivent une règle commune.

    #[test]
    fn chemins_windows() {
        assert_eq!(path_to_uri("C:\\Users\\kev\\src\\main.rs"), "file:///C:/Users/kev/src/main.rs");
        assert_eq!(path_to_uri("c:\\a b\\é#1%.rs"), "file:///C:/a%20b/%C3%A9%231%25.rs");
        assert_eq!(path_to_uri("D:\\"), "file:///D:/");
        assert_eq!(uri_to_path("file:///C:/Users/kev/src/main.rs").as_deref(), Some("C:\\Users\\kev\\src\\main.rs"));
        assert_eq!(uri_to_path("file:///c%3A/a%20b/%C3%A9%231%25.rs").as_deref(), Some("C:\\a b\\é#1%.rs"));
        assert_eq!(uri_to_path("file:///d:/").as_deref(), Some("D:\\"));
        assert_eq!(uri_to_path("FILE://localhost/C:/x").as_deref(), Some("C:\\x"));
    }

    #[test]
    fn chemins_unc() {
        assert_eq!(path_to_uri("\\\\srv\\partage\\mon dossier\\a.ts"), "file://srv/partage/mon%20dossier/a.ts");
        assert_eq!(
            uri_to_path("file://srv/partage/mon%20dossier/a.ts").as_deref(),
            Some("\\\\srv\\partage\\mon dossier\\a.ts")
        );
    }

    #[test]
    fn chemins_posix_distants() {
        assert_eq!(
            path_to_uri("/home/u/my app/ünï 😀.py"),
            "file:///home/u/my%20app/%C3%BCn%C3%AF%20%F0%9F%98%80.py"
        );
        assert_eq!(
            uri_to_path("file:///home/u/my%20app/%C3%BCn%C3%AF%20%F0%9F%98%80.py").as_deref(),
            Some("/home/u/my app/ünï 😀.py")
        );
        assert_eq!(path_to_uri("/"), "file:///");
        assert_eq!(uri_to_path("file:///c/x").as_deref(), Some("/c/x"));
        assert_eq!(uri_to_path("file:///tmp/a?query#frag").as_deref(), Some("/tmp/a"));
    }

    #[test]
    fn allers_retours_et_refus() {
        for path in [
            "C:\\Program Files\\x (86)\\[a]{b}.ts",
            "E:\\données\\naïve\\日本.rs",
            "/srv/a+b/c,d;e=f@g$h&i'j.go",
            "/home/u/50%.txt",
            "\\\\nas\\share\\x y",
        ] {
            assert_eq!(uri_to_path(&path_to_uri(path)).as_deref(), Some(path));
        }
        assert_eq!(uri_to_path("untitled:Untitled-1"), None);
        assert_eq!(uri_to_path("https://example.com/a"), None);
        assert_eq!(uri_to_path("file:///bad%zz"), None);
        assert_eq!(uri_to_path("file:///bad%C3"), None);
    }

    #[test]
    fn comparaison_des_chemins() {
        assert_eq!(path_key("C:\\Users\\Kev\\a.rs"), path_key("c:/users/kev/A.rs"));
        assert_ne!(path_key("/home/U/a"), path_key("/home/u/a"));
        assert!(same_file(&FileKey::local("C:\\A\\b.rs"), &FileKey::local("c:/a/B.rs")));
        assert!(!same_file(&FileKey::local("C:\\A\\b.rs"), &FileKey { machine: "ssh:x".into(), path: "C:\\A\\b.rs".into() }));
    }

    #[test]
    fn contenance_et_chemins_relatifs() {
        assert!(is_inside("C:\\a", "C:\\a\\b.rs"));
        assert!(is_inside("C:\\a\\", "c:/A/b.rs"));
        assert!(is_inside("C:\\a", "C:\\a"));
        assert!(!is_inside("C:\\a", "C:\\ab\\c.rs"));
        assert!(is_inside("/", "/srv/x"));
        assert_eq!(relative_path(Some("C:\\work\\app"), "C:\\work\\app\\src\\main.rs"), "src/main.rs");
        assert_eq!(relative_path(Some("/srv/app/"), "/srv/app/a/b.go"), "a/b.go");
        assert_eq!(relative_path(Some("/srv/app"), "/srv/apple/b.go"), "/srv/apple/b.go");
        assert_eq!(relative_path(None, "/x"), "/x");
        assert_eq!(parent_path("C:\\a\\b.rs"), "C:\\a");
        assert_eq!(parent_path("/x"), "/");
        assert_eq!(base_name("/srv/app/main.go"), "main.go");
    }
}
