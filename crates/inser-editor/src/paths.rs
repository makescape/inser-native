//! Chemins et identité des fichiers (lib/fileKey.ts, lib/paths.ts de l'original).
//!
//! Une `FileKey` garde le chemin TEL QUE le backend l'écrit (casse et séparateurs
//! compris) : il repart vers le backend et s'affiche. Pour comparer deux chemins venus
//! d'ailleurs, `same_file` / `path_key` : insensibles à la casse et au séparateur pour un
//! chemin Windows (`C:\…`, `\\serveur\…`), exacts pour un chemin POSIX.

use inser_ui::workspace::FileKey;

/// Lettre de lecteur Windows (`C:` suivi d'un séparateur ou de rien).
fn has_drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/')
}

/// Clé de comparaison d'un chemin : Windows ignore la casse et le séparateur.
pub fn path_key(path: &str) -> String {
    if has_drive(path) || path.starts_with("\\\\") {
        path.replace('/', "\\").to_lowercase()
    } else {
        path.to_string()
    }
}

/// Même fichier, à la casse et au séparateur près sous Windows.
pub fn same_file(a: &FileKey, b: &FileKey) -> bool {
    a == b || (a.machine == b.machine && path_key(&a.path) == path_key(&b.path))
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
    target.starts_with(&base) && matches!(target.as_bytes().get(base.len()), Some(b'\\' | b'/'))
}

/// Une racine (ou tout dossier) d'une machine.
pub trait MachinePath {
    fn machine(&self) -> &str;
    fn root_path(&self) -> &str;
}

impl MachinePath for FileKey {
    fn machine(&self) -> &str {
        &self.machine
    }
    fn root_path(&self) -> &str {
        &self.path
    }
}

/// Racine la plus profonde, de même machine, qui contient le fichier.
pub fn root_of<'a, R: MachinePath + 'a>(key: &FileKey, roots: impl IntoIterator<Item = &'a R>) -> Option<&'a R> {
    let mut best: Option<&R> = None;
    let mut depth: isize = -1;
    for root in roots {
        if root.machine() != key.machine || !is_inside(root.root_path(), &key.path) {
            continue;
        }
        let len = dir_key(root.root_path()).len() as isize;
        if len > depth {
            best = Some(root);
            depth = len;
        }
    }
    best
}

/// Dernier segment d'un chemin (le chemin lui-même s'il n'en a pas).
pub fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(path)
}

/// Séparateur du workspace, déduit de la racine (Windows local : `\`).
pub fn separator_of(root: &str) -> char {
    if root.contains('\\') { '\\' } else { '/' }
}

/// Chemin absolu d'un chemin relatif `a/b`, écrit comme le backend l'écrirait.
pub fn join_path(root: &str, relative: &str) -> String {
    let sep = separator_of(root);
    let base = root.strip_suffix(sep).unwrap_or(root);
    let rel: String = relative.split('/').collect::<Vec<_>>().join(&sep.to_string());
    format!("{base}{sep}{rel}")
}

/// Dossier parent ; la racine POSIX `/` est son propre parent.
pub fn parent_path(path: &str) -> &str {
    match path.rfind(['\\', '/']) {
        None => path,
        Some(0) => &path[..1],
        Some(cut) => &path[..cut],
    }
}

/// Chemin relatif à la racine, séparé par `/`, ou le chemin tel quel hors racine.
pub fn relative_path(root: Option<&str>, path: &str) -> String {
    let Some(root) = root else { return path.to_string() };
    let base = root.trim_end_matches(['\\', '/']);
    let inside = path == root
        || (path.starts_with(base) && matches!(path.as_bytes().get(base.len()), Some(b'\\' | b'/')));
    if !inside {
        return path.to_string();
    }
    path[base.len()..].split(['\\', '/']).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}

/// `p` sous `from` reporté sous `to` (même chemin relatif) ; inchangé sinon.
pub fn rebase_path(p: &str, from: &str, to: &str) -> String {
    if !is_inside(from, p) {
        return p.to_string();
    }
    let rel = relative_path(Some(from), p);
    if rel.is_empty() { to.to_string() } else { join_path(to, &rel) }
}

/// Dossier parent d'une clé, sur la même machine.
pub fn parent_key(key: &FileKey) -> FileKey {
    FileKey { machine: key.machine.clone(), path: parent_path(&key.path).to_string() }
}

pub fn key(machine: &str, path: &str) -> FileKey {
    FileKey { machine: machine.to_string(), path: path.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VPS: &str = "ssh:deploy@vps:22";
    const NAS: &str = "ssh:kev@nas:2222";

    struct Root(FileKey);
    impl MachinePath for Root {
        fn machine(&self) -> &str {
            &self.0.machine
        }
        fn root_path(&self) -> &str {
            &self.0.path
        }
    }

    #[test]
    fn deux_machines_meme_chemin_deux_fichiers() {
        assert!(!same_file(&key(VPS, "/home/u/app/main.rs"), &key(NAS, "/home/u/app/main.rs")));
    }

    #[test]
    fn casse_et_separateur_ignores_sous_windows() {
        assert!(same_file(&key("local", "C:\\Users\\Kev\\App.tsx"), &key("local", "c:/users/kev/app.tsx")));
        assert!(same_file(&key("local", "\\\\Srv\\A.ts"), &key("local", "\\\\srv\\a.ts")));
    }

    #[test]
    fn casse_respectee_en_posix() {
        assert!(!same_file(&key(VPS, "/srv/App.ts"), &key(VPS, "/srv/app.ts")));
        assert!(same_file(&key(VPS, "/srv/app.ts"), &key(VPS, "/srv/app.ts")));
    }

    #[test]
    fn is_inside_prefixe_strict() {
        assert!(is_inside("C:\\a", "C:\\a"));
        assert!(is_inside("C:\\a", "C:\\a\\b.ts"));
        assert!(is_inside("C:\\a\\", "C:\\a\\b.ts"));
        assert!(is_inside("C:\\a", "c:/A/b.ts"));
        assert!(!is_inside("C:\\a", "C:\\ab"));
        assert!(!is_inside("C:\\a", "C:\\ab\\c.ts"));
        assert!(is_inside("C:\\", "C:\\x.ts"));
        assert!(is_inside("/srv/app", "/srv/app/src/a.ts"));
        assert!(!is_inside("/srv/app", "/srv/app2/a.ts"));
        assert!(!is_inside("/srv/app", "/srv/App/a.ts"));
        assert!(is_inside("/", "/etc/hosts"));
        assert!(is_inside("/", "/"));
    }

    #[test]
    fn root_of_racine_la_plus_profonde() {
        let roots: Vec<Root> = [
            ("local", "C:\\Lab"),
            ("local", "C:\\Lab\\inser"),
            ("local", "C:\\Lab\\inser\\src-tauri"),
            (VPS, "/srv"),
            (VPS, "/srv/app"),
            (NAS, "/srv/app/src"),
        ]
        .iter()
        .map(|(m, p)| Root(key(m, p)))
        .collect();
        let at = |m: &str, p: &str| root_of(&key(m, p), &roots).map(|r| r.0.path.clone());
        assert_eq!(at("local", "C:\\Lab\\inser\\src\\App.tsx").as_deref(), Some("C:\\Lab\\inser"));
        assert_eq!(at("local", "C:\\Lab\\inser\\src-tauri\\src\\lib.rs").as_deref(), Some("C:\\Lab\\inser\\src-tauri"));
        assert_eq!(at("local", "C:\\Lab\\notes.md").as_deref(), Some("C:\\Lab"));
        assert_eq!(at("local", "C:\\Lab\\inser").as_deref(), Some("C:\\Lab\\inser"));
        assert_eq!(at("local", "c:\\lab\\INSER\\a.ts").as_deref(), Some("C:\\Lab\\inser"));
        assert_eq!(root_of(&key(VPS, "/srv/app/src/main.rs"), &roots).map(|r| r.0.machine.as_str()), Some(VPS));
        assert_eq!(root_of(&key(NAS, "/srv/app/src/main.rs"), &roots).map(|r| r.0.machine.as_str()), Some(NAS));
        assert!(at(NAS, "/srv/app/main.rs").is_none());
        let rev: Vec<Root> = roots.into_iter().rev().collect();
        assert_eq!(
            root_of(&key("local", "C:\\Lab\\inser\\a.ts"), &rev).map(|r| r.0.path.as_str()),
            Some("C:\\Lab\\inser")
        );
    }

    #[test]
    fn root_of_prefixe_trompeur_et_racine_posix() {
        let roots = vec![Root(key("local", "C:\\a")), Root(key(VPS, "/srv/app"))];
        assert!(root_of(&key("local", "C:\\ab\\x.ts"), &roots).is_none());
        assert!(root_of(&key(VPS, "/srv/application/x.ts"), &roots).is_none());
        assert!(root_of(&key("local", "D:\\x.ts"), &roots).is_none());
        let posix = vec![Root(key(VPS, "/")), Root(key(VPS, "/home/u"))];
        assert_eq!(root_of(&key(VPS, "/etc/hosts"), &posix).map(|r| r.0.path.as_str()), Some("/"));
        assert_eq!(root_of(&key(VPS, "/home/u/.bashrc"), &posix).map(|r| r.0.path.as_str()), Some("/home/u"));
        assert_eq!(root_of(&key(VPS, "/home/user/x"), &posix).map(|r| r.0.path.as_str()), Some("/"));
    }

    #[test]
    fn chemins_relatifs_et_parents() {
        assert_eq!(base_name("C:\\a\\b.rs"), "b.rs");
        assert_eq!(base_name("/srv/app/"), "app");
        assert_eq!(join_path("C:\\a", "src/x.rs"), "C:\\a\\src\\x.rs");
        assert_eq!(join_path("/srv/", "x"), "/srv/x");
        assert_eq!(parent_path("/srv"), "/");
        assert_eq!(parent_path("C:\\a\\b"), "C:\\a");
        assert_eq!(relative_path(Some("C:\\a"), "C:\\a\\src\\x.rs"), "src/x.rs");
        assert_eq!(relative_path(Some("C:\\a"), "C:\\ab\\x.rs"), "C:\\ab\\x.rs");
        assert_eq!(rebase_path("C:\\old\\src\\a.rs", "C:\\old", "D:\\new"), "D:\\new\\src\\a.rs");
        assert_eq!(rebase_path("C:\\autre\\a.rs", "C:\\old", "D:\\new"), "C:\\autre\\a.rs");
    }
}
