//! La machine où travaillent les sessions, telle que la liste la nomme (comme T3 Code).

use std::sync::OnceLock;

use inser_ui::primitives::Lucide;

static NAME: OnceLock<Option<String>> = OnceLock::new();

/// Le nom donné à cette machine ; `None` tant qu'il se lit ([`read`]), ou s'il n'y en a pas.
pub fn name() -> Option<&'static str> {
    NAME.get().and_then(|name| name.as_deref())
}

/// Lit le nom, hors du fil de l'interface.
pub fn read() {
    NAME.get_or_init(|| {
        #[cfg(target_os = "macos")]
        let told = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output().ok();
        #[cfg(not(target_os = "macos"))]
        let told = std::process::Command::new("hostname").output().ok();
        let name = String::from_utf8(told.filter(|out| out.status.success())?.stdout).ok()?;
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    });
}

/// La branche sur laquelle est le dossier `path`, lue dans son dépôt sans lancer Git.
pub fn branch(path: &std::path::Path) -> Option<String> {
    let dot = path.join(".git");
    let git = if dot.is_dir() {
        dot
    } else {
        // Un worktree nomme le dossier de Git qui le suit.
        path.join(std::fs::read_to_string(&dot).ok()?.strip_prefix("gitdir:")?.trim())
    };
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    head.trim().strip_prefix("ref: refs/heads/").map(str::to_owned)
}

/// Un portable ou un poste fixe, d'après son nom.
pub fn icon() -> Lucide {
    let fixed = ["imac", "mac mini", "mac studio", "mac pro", "desktop"];
    let name = name().unwrap_or_default().to_lowercase();
    if fixed.iter().any(|kind| name.contains(kind)) { Lucide::Monitor } else { Lucide::Laptop }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_branche_se_lit_dans_un_depot_et_dans_un_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("projet/.git/HEAD", "ref: refs/heads/feat/barre\n");
        assert_eq!(branch(&dir.path().join("projet")).as_deref(), Some("feat/barre"));
        write("projet/.git/worktrees/w/HEAD", "ref: refs/heads/w\n");
        write("w/.git", "gitdir: ../projet/.git/worktrees/w\n");
        assert_eq!(branch(&dir.path().join("w")).as_deref(), Some("w"));
        write("detache/.git/HEAD", "0b9c6f0e6a3c4a529d0e3c1f8f6f2a1100000000\n");
        assert_eq!(branch(&dir.path().join("detache")), None);
        assert_eq!(branch(&dir.path().join("absent")), None);
    }
}
