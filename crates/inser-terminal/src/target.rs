//! Dossier d'un nouveau terminal (features/terminal/target.ts). Module pur : testable seul.

use inser_ui::workspace::FileKey;

/// Racine montée, telle qu'un terminal la voit.
pub trait TerminalRoot {
    fn machine(&self) -> &str;
    fn path(&self) -> &str;
}

/// Lettre de lecteur d'un chemin Windows (`C:\…`).
fn drive_of(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/')
}

/// Clé de comparaison d'un chemin : Windows ignore la casse et le séparateur.
pub fn path_key(path: &str) -> String {
    if drive_of(path) || path.starts_with("\\\\") {
        path.replace('/', "\\").to_lowercase()
    } else {
        path.to_string()
    }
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
pub fn root_of<'a, R: TerminalRoot>(file: &FileKey, roots: &'a [R]) -> Option<&'a R> {
    roots
        .iter()
        .filter(|r| r.machine() == file.machine && is_inside(r.path(), &file.path))
        .max_by_key(|r| dir_key(r.path()).len())
}

/// Dossier d'un nouveau terminal (AC-4.5) : la racine montée du fichier actif (la plus
/// profonde, sur sa machine), sinon la première racine montée ; `None` sans racine montée
/// (le shell part alors du dossier personnel local).
pub fn terminal_folder<'a, R: TerminalRoot>(mounted: &'a [R], active: Option<&FileKey>) -> Option<&'a R> {
    active.and_then(|f| root_of(f, mounted)).or(mounted.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Root {
        id: u32,
        machine: &'static str,
        path: &'static str,
    }

    impl TerminalRoot for Root {
        fn machine(&self) -> &str {
            self.machine
        }
        fn path(&self) -> &str {
            self.path
        }
    }

    const VPS: &str = "ssh:deploy@vps:22";

    fn roots() -> Vec<Root> {
        vec![
            Root { id: 1, machine: "local", path: "C:\\work\\app" },
            Root { id: 2, machine: "local", path: "C:\\work\\app\\lib" },
            Root { id: 3, machine: VPS, path: "/srv/app" },
        ]
    }

    fn key(machine: &str, path: &str) -> FileKey {
        FileKey { machine: machine.into(), path: path.into() }
    }

    #[test]
    fn dossier_du_fichier_actif_le_plus_profond_sur_sa_machine() {
        let r = roots();
        assert_eq!(terminal_folder(&r, Some(&key("local", "C:\\work\\app\\lib\\x.rs"))).map(|r| r.id), Some(2));
        assert_eq!(terminal_folder(&r, Some(&key("local", "c:/work/APP/main.rs"))).map(|r| r.id), Some(1));
        assert_eq!(terminal_folder(&r, Some(&key(VPS, "/srv/app/src/main.rs"))).map(|r| r.id), Some(3));
    }

    #[test]
    fn sinon_le_premier_dossier_monte() {
        let r = roots();
        assert_eq!(terminal_folder(&r, None).map(|r| r.id), Some(1));
        assert_eq!(terminal_folder(&r, Some(&key(VPS, "/ailleurs/x"))).map(|r| r.id), Some(1));
        // Même chemin sur une autre machine : pas ce dossier.
        let only = vec![Root { id: 3, machine: VPS, path: "/srv/app" }];
        assert_eq!(terminal_folder(&only, Some(&key("local", "/srv/app/x"))).map(|r| r.id), Some(3));
    }

    #[test]
    fn aucun_dossier_monte() {
        let none: Vec<Root> = Vec::new();
        assert!(terminal_folder(&none, Some(&key("local", "C:\\x"))).is_none());
    }

    #[test]
    fn prefixe_strict() {
        assert!(is_inside("C:\\a", "C:\\a\\b"));
        assert!(is_inside("C:\\a\\", "c:/A"));
        assert!(!is_inside("C:\\a", "C:\\ab"));
        assert!(is_inside("/", "/etc"));
        assert!(!is_inside("/srv/App", "/srv/app/x"));
    }
}
