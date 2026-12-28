//! OpenSSH tel qu'Inser le lance : le programme du système, un environnement réduit, des options qui ne
//! posent aucune question, n'acceptent aucune clé inconnue et ne prêtent pas l'agent. Partagé par le
//! fil Agents sur un serveur Linux et par le tuyau entre deux copies d'Inser.

use std::path::PathBuf;
use std::process::Command;

use crate::i18n::tr;

/// OpenSSH retient la première valeur d'une option : celles de l'appelant passent avant.
const OPTIONS: &[&str] = &[
    "BatchMode=yes", "PreferredAuthentications=publickey", "StrictHostKeyChecking=yes",
    "UpdateHostKeys=no", "NoHostAuthenticationForLocalhost=no",
    "ForwardAgent=no", "ForwardX11=no", "Tunnel=no",
    "PermitLocalCommand=no", "ControlMaster=no", "ControlPath=none", "ConnectTimeout=10",
    "ServerAliveInterval=15", "ServerAliveCountMax=3", "LogLevel=ERROR",
];

#[cfg(all(unix, debug_assertions))]
fn trusted_config(path: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(owner) = dirs::home_dir().and_then(|d| d.metadata().ok()).map(|m| m.uid()) else { return false };
    if !path.is_absolute() || path.canonicalize().as_deref().ok() != Some(path) {
        return false;
    }
    let Ok(file) = path.symlink_metadata() else { return false };
    if !file.is_file() || file.nlink() != 1 || file.uid() != owner || file.mode() & 0o077 != 0 {
        return false;
    }
    // Un profil issu du dépôt pourrait exécuter des directives OpenSSH sur le Mac.
    path.ancestors().skip(1).all(|parent| {
        matches!(parent.join(".git").symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            && parent.metadata().is_ok_and(|m| {
                (m.uid() == owner || m.uid() == 0)
                    && (m.mode() & 0o022 == 0 || (m.uid() == 0 && m.mode() & 0o1000 != 0))
            })
    })
}

/// Le programme à lancer et, en développement seulement, sa configuration de recette.
#[derive(Debug, Clone)]
pub(crate) struct Program {
    pub(crate) path: PathBuf,
    pub(crate) config: Option<PathBuf>,
}

impl Program {
    pub(crate) fn system() -> Result<Self, String> {
        if !cfg!(unix) {
            return Err(tr("SSH sessions are unavailable on this system.", "Les sessions SSH sont indisponibles sur ce système.").into());
        }
        #[cfg(all(unix, debug_assertions))]
        if let Some(path) = std::env::var_os("INSER_AGENTS_SSH_CONFIG").map(PathBuf::from) {
            if !trusted_config(&path) {
                return Err(tr(
                    "Use a private, absolute SSH configuration outside any repository.",
                    "Choisis une configuration SSH privée, en chemin absolu hors de tout dépôt.",
                ).into());
            }
            return Ok(Self { path: "/usr/bin/ssh".into(), config: Some(path) });
        }
        Ok(Self { path: "/usr/bin/ssh".into(), config: None })
    }

    /// Sans terminal. `first` : les options propres à l'appelant. Reste à ajouter `--` et la destination.
    pub(crate) fn command(&self, first: &[&str]) -> Command {
        let mut command = Command::new(&self.path);
        // Un « SendEnv * » local ne doit exporter ni variables de fournisseur,
        // ni préférences du poste. L'agent sert à l'authentification locale seule.
        command.env_clear().env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin").env("LC_ALL", "C");
        for name in ["HOME", "USER", "LOGNAME", "SSH_AUTH_SOCK"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.arg("-T");
        for option in first.iter().chain(OPTIONS) {
            command.args(["-o", option]);
        }
        if let Some(config) = &self.config {
            command.arg("-F").arg(config);
        }
        command
    }
}

/// Ce qu'OpenSSH refuse avant d'atteindre le compte. Son texte cite des machines et des chemins : il
/// n'est ni montré, ni journalisé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    HostKey,
    Login,
}

impl Refusal {
    pub(crate) fn explain(self) -> &'static str {
        match self {
            Self::HostKey => tr(
                "Unknown or changed SSH host key. Verify it independently before reconnecting.",
                "Clé d’hôte SSH inconnue ou modifiée. Vérifie-la par un autre canal avant de te reconnecter.",
            ),
            Self::Login => tr(
                "SSH authentication failed. Check the remote user and your local SSH agent.",
                "Échec de l’authentification SSH. Vérifie le compte distant et l’agent SSH du Mac.",
            ),
        }
    }
}

pub(crate) fn refusal(text: &str) -> Option<Refusal> {
    let text = text.to_ascii_lowercase();
    if text.contains("host key verification failed") || text.contains("identification has changed") {
        Some(Refusal::HostKey)
    } else if text.contains("permission denied") || text.contains("too many authentication failures") {
        Some(Refusal::Login)
    } else {
        None
    }
}

#[cfg(all(test, unix, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn ssh_development_config_must_be_private_and_outside_source_control() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().canonicalize().unwrap();
        let path = dir.join("config");
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(trusted_config(&path));
        let link = dir.join("link");
        symlink(&path, &link).unwrap();
        assert!(!trusted_config(&link));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!trusted_config(&path));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: wherever").unwrap();
        assert!(!trusted_config(&path));
        assert!(!trusted_config(std::path::Path::new("config")));
    }
}
