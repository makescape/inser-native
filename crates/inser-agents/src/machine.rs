//! La machine où travaillent les sessions, telle que la liste la nomme (comme T3 Code).

use std::sync::{LazyLock, OnceLock};

use inser_core::i18n::tr;
use inser_ui::primitives::Lucide;

// Les cartes et leurs infobulles doivent respecter le même masquage que les sorties d’outils.
static MASK_HOST: LazyLock<bool> = LazyLock::new(|| std::env::var("ORCHARNESS_MASK_HOST").as_deref() != Ok("0"));
static NAME: OnceLock<Option<String>> = OnceLock::new();

/// Le nom affiché, traduit à chaque rendu si le poste est masqué.
pub fn name() -> Option<&'static str> {
    if *MASK_HOST {
        return Some(tr("This computer", "Cet ordinateur"));
    }
    NAME.get().and_then(|name| name.as_deref())
}

/// Lit le nom, hors du fil de l'interface.
pub fn read() {
    if *MASK_HOST {
        return;
    }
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
    fn protection_hote_par_defaut_ou_refus_explicite() {
        let marker = "INSER_TEST_IDENTITY_CHOICE";
        if let Ok(expected) = std::env::var(marker) {
            assert_eq!(*MASK_HOST, expected == "1");
            if *MASK_HOST {
                read();
                assert!(NAME.get().is_none());
            }
            return;
        }
        for (value, expected) in [(None, "1"), (Some("1"), "1"), (Some("0"), "0"), (Some("autre"), "1")] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", std::thread::current().name().unwrap()])
                .env(marker, expected).env_remove("ORCHARNESS_MASK_HOST");
            if let Some(v) = value {
                child.env("ORCHARNESS_MASK_HOST", v);
            }
            assert!(child.status().unwrap().success());
        }
    }

    #[test]
    fn le_masquage_ne_lit_pas_le_nom_du_poste_et_suit_la_langue() {
        use inser_core::i18n::{Language, with_language};

        // Isoler le cache et le réglage de processus sans modifier l'environnement des autres tests.
        if std::env::var("ORCHARNESS_MASK_HOST").as_deref() != Ok("1") {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env("ORCHARNESS_MASK_HOST", "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        read();
        assert!(NAME.get().is_none(), "le nom système ne doit pas être collecté");
        assert_eq!(with_language(Language::French, name), Some("Cet ordinateur"));
        assert_eq!(with_language(Language::English, name), Some("This computer"));
    }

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
