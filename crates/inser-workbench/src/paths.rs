//! Chemins (lib/paths.ts, lib/fileKey.ts). Les chemins absolus viennent du backend :
//! séparateur natif en local (Windows : `\`), toujours `/` sur une machine distante.
//! Les chemins relatifs de la liste de fichiers et de la recherche utilisent toujours `/`.

/// Dernier segment d'un chemin.
pub fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(path)
}

/// Séparateur d'un workspace, déduit de sa racine (Windows local : `\`).
pub fn separator_of(root: &str) -> char {
    if root.contains('\\') { '\\' } else { '/' }
}

/// Chemin absolu d'un chemin relatif `a/b`, écrit comme le backend l'écrirait.
pub fn join_path(root: &str, relative: &str) -> String {
    let sep = separator_of(root);
    let base = root.strip_suffix(sep).unwrap_or(root);
    let rel: String = relative.chars().map(|c| if c == '/' { sep } else { c }).collect();
    format!("{base}{sep}{rel}")
}

/// Dossier parent ; la racine POSIX `/` est son propre parent.
pub fn parent_path(path: &str) -> &str {
    match path.rfind(['/', '\\']) {
        None => path,
        Some(0) => &path[..1],
        Some(cut) => &path[..cut],
    }
}

/// Chemin relatif à la racine, séparé par `/`, ou le chemin tel quel s'il est hors racine.
pub fn relative_path(root: &str, path: &str) -> String {
    let base = root.trim_end_matches(['/', '\\']);
    let inside = path == root
        || (path.starts_with(base) && matches!(path[base.len()..].chars().next(), Some('/' | '\\')));
    if !inside {
        return path.to_string();
    }
    path[base.len()..].split(['/', '\\']).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}

/// Sépare `a/b/c.ts` en `("a/b", "c.ts")`.
pub fn split_relative(relative: &str) -> (&str, &str) {
    match relative.rfind('/') {
        None => ("", relative),
        Some(i) => (&relative[..i], &relative[i + 1..]),
    }
}

/// Chemin Windows (`C:\…`, `\\serveur\…`) : comparé sans casse ni distinction de séparateur.
fn is_windows_path(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()) || path.starts_with("\\\\")
}

/// Forme comparable d'un chemin (lsp/uri.ts : `pathKey`).
pub fn path_key(path: &str) -> String {
    if is_windows_path(path) { path.replace('/', "\\").to_lowercase() } else { path.to_string() }
}

fn dir_key(path: &str) -> String {
    path_key(path).trim_end_matches(['/', '\\']).to_string()
}

/// `path` est-il `dir` ou à l'intérieur ? Préfixe strict : `C:\a` ne contient pas `C:\ab`.
pub fn is_inside(dir: &str, path: &str) -> bool {
    let base = dir_key(dir);
    let target = path_key(path);
    if target == base || dir_key(path) == base {
        return true;
    }
    target.starts_with(&base) && matches!(target[base.len()..].chars().next(), Some('/' | '\\'))
}

/// Profondeur d'une racine (pour choisir la plus profonde qui contient un fichier).
pub fn root_depth(root: &str) -> usize {
    dir_key(root).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jointure_et_parent() {
        assert_eq!(join_path("C:\\a", "b/c.rs"), "C:\\a\\b\\c.rs");
        assert_eq!(join_path("/home/u/", "b/c.rs"), "/home/u/b/c.rs");
        assert_eq!(parent_path("/a/b"), "/a");
        assert_eq!(parent_path("/a"), "/");
        assert_eq!(parent_path("x"), "x");
    }

    #[test]
    fn relatif_et_separation() {
        assert_eq!(relative_path("C:\\a", "C:\\a\\b\\c.rs"), "b/c.rs");
        assert_eq!(relative_path("/a", "/ab/c"), "/ab/c");
        assert_eq!(split_relative("a/b/c.ts"), ("a/b", "c.ts"));
        assert_eq!(split_relative("c.ts"), ("", "c.ts"));
        assert_eq!(base_name("C:\\a\\b\\"), "b");
    }

    #[test]
    fn inclusion_stricte() {
        assert!(is_inside("C:\\A", "c:/a/x.rs"));
        assert!(!is_inside("C:\\a", "C:\\ab"));
        assert!(!is_inside("/home/U", "/home/u/x"));
    }
}
