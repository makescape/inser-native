//! « Ajouter un projet » du mode Agents (lot 2, AC-2.5), sur la machine locale : cloner un dépôt
//! Git (`project_clone`, annulable par `project_clone_cancel`) ou créer un projet (`project_create` :
//! un dossier neuf puis `git init`), sur le modèle de `git_init`.
//!
//! Garde-fous : l'URL passe après `--` et ne peut pas commencer par `-` ; `proprietaire/depot`
//! vaut `https://github.com/proprietaire/depot.git` ; la destination est absente ou vide ; git ne
//! pose aucune question (terminal, fenêtre d'identifiants, phrase de passe SSH) ; son erreur est
//! rendue telle quelle. Aucun dossier existant n'est écrasé ni supprimé : un clone échoué ou
//! annulé ne retire que ce qu'il a créé (la destination qu'il a créée, ou le contenu qu'il a mis
//! dans une destination vide), et une création échouée, le dossier qu'elle vient de faire.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::i18n::tr;
use crate::tr_format;
use crate::backend::local::LocalBackend;
use crate::backend::{Backend, BackendError, CancelToken, ExecOutput, ExecRequest, Result};

const GIT: &str = "git";
/// Un clone peut être long ; au-delà, il est arrêté (et ce qu'il a créé retiré).
const CLONE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const INIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Clones en cours, par identifiant (choisi par le frontend).
fn clones() -> &'static Mutex<HashMap<u32, CancelToken>> {
    static CLONES: OnceLock<Mutex<HashMap<u32, CancelToken>>> = OnceLock::new();
    CLONES.get_or_init(Default::default)
}

/// Clone `url` (ou `proprietaire/depot` de GitHub) dans `dest`, absente ou vide. `id` permet de
/// l'annuler (`project_clone_cancel`).
pub async fn project_clone(id: u32, url: String, dest: PathBuf) -> Result<()> {
    let cancel = CancelToken::default();
    clones().lock().unwrap().insert(id, cancel.clone());
    let outcome = clone(&LocalBackend, &url, &dest, cancel.clone()).await;
    let mut running = clones().lock().unwrap();
    if running.get(&id).is_some_and(|c| c.same(&cancel)) {
        running.remove(&id);
    }
    outcome
}

/// Arrête le clone `id` ; sans effet s'il est déjà fini.
pub fn project_clone_cancel(id: u32) {
    if let Some(cancel) = clones().lock().unwrap().get(&id) {
        cancel.cancel();
    }
}

/// Crée le dossier `path` (son parent doit exister, lui non) puis y lance `git init`.
pub async fn project_create(path: PathBuf) -> Result<()> {
    create(&LocalBackend, &path).await
}

fn other(message: String) -> BackendError {
    BackendError::Other(message)
}

/// L'adresse donnée à `git clone` : une URL (`https`, `http`, `ssh`, `git`, `file`), la forme
/// `utilisateur@hôte:chemin`, sinon `proprietaire/depot` de GitHub. Jamais une option de git.
pub fn clone_url(input: &str) -> std::result::Result<String, String> {
    let url = input.trim();
    if url.is_empty() {
        return Err(tr(
            "Paste the repository URL, for example https://github.com/owner/repo.git.",
            "colle l'adresse du dépôt, par exemple https://github.com/proprietaire/depot.git.",
        ).into());
    }
    let unknown = || tr_format!(
        "“{url}” is not a Git URL. Use https://…, ssh://…, git@host:path or owner/repo.",
        "« {url} » n'est pas une adresse Git : https://…, ssh://…, git@hôte:chemin ou proprietaire/depot."
    );
    if url.starts_with('-') || url.chars().any(char::is_whitespace) {
        return Err(unknown());
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        let known = ["https", "http", "ssh", "git", "file"].contains(&scheme.to_ascii_lowercase().as_str());
        return if known && !rest.trim_matches('/').is_empty() { Ok(url.to_owned()) } else { Err(unknown()) };
    }
    if let Some((user_host, path)) = url.split_once(':') {
        if user_host.contains('@') && !user_host.contains('/') && !path.is_empty() {
            return Ok(url.to_owned());
        }
    }
    github_url(url).ok_or_else(unknown)
}

/// `proprietaire/depot` (aussi `github.com/proprietaire/depot`) comme URL HTTPS de GitHub.
fn github_url(input: &str) -> Option<String> {
    let path = input.strip_prefix("github.com/").unwrap_or(input).trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    let owner_ok = !owner.is_empty() && !owner.starts_with('-') && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let repo_ok = !repo.is_empty()
        && repo != "."
        && repo != ".."
        && !repo.starts_with('-')
        && repo.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (owner_ok && repo_ok).then(|| format!("https://github.com/{owner}/{repo}.git"))
}

/// Ce qu'il y a à la destination avant le clone.
#[derive(Debug, PartialEq)]
enum Place {
    /// Rien : le clone la crée, un échec la retire.
    Absent,
    /// Un dossier vide : il reste, un échec n'en retire que le contenu.
    Empty,
}

/// Une destination absolue, sous un dossier qui existe, absente ou vide ; jamais autre chose.
fn place(dest: &Path) -> Result<Place> {
    if !dest.is_absolute() {
        return Err(other(tr_format!("{} is not an absolute path.", "{} n'est pas un chemin absolu.", dest.display())));
    }
    match dest.parent() {
        Some(parent) if parent.is_dir() => {}
        Some(parent) => return Err(other(tr_format!("Folder {} does not exist.", "le dossier {} n'existe pas.", parent.display()))),
        None => return Err(other(tr_format!("{} has no parent folder.", "{} n'a pas de dossier parent.", dest.display()))),
    }
    match std::fs::symlink_metadata(dest) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Place::Absent),
        Err(e) => Err(e.into()),
        Ok(meta) if meta.is_dir() => {
            if std::fs::read_dir(dest)?.next().is_none() {
                Ok(Place::Empty)
            } else {
                Err(other(tr_format!(
                    "{} already exists and is not empty. Choose another name.",
                    "{} existe déjà et n'est pas vide : choisis un autre nom.", dest.display())))
            }
        }
        Ok(_) => Err(other(tr_format!("{} already exists. Choose another name.", "{} existe déjà : choisis un autre nom.", dest.display()))),
    }
}

/// `git clone --quiet -- url dest`, lancé dans le dossier parent, sans aucune invite.
fn clone_request(url: &str, dest: &Path) -> ExecRequest {
    let parent = dest.parent().unwrap_or(dest);
    let mut request = ExecRequest::new(GIT, parent).args(["-c", "credential.interactive=never", "clone", "--quiet", "--", url]);
    request.args.push(dest.to_string_lossy().into_owned());
    request.env = vec![
        // Ni invite dans un terminal qui n'existe pas, ni programme de saisie (GIT_ASKPASS vide
        // l'emporte sur core.askPass et SSH_ASKPASS), ni fenêtre du gestionnaire d'identifiants
        // de Git pour Windows : échouer plutôt qu'attendre.
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_ASKPASS".into(), String::new()),
        ("SSH_ASKPASS_REQUIRE".into(), "never".into()),
        ("GCM_INTERACTIVE".into(), "never".into()),
        ("GIT_SSH_COMMAND".into(), std::env::var("GIT_SSH_COMMAND").unwrap_or_else(|_| "ssh -o BatchMode=yes".into())),
    ];
    request.timeout = Some(CLONE_TIMEOUT);
    request
}

/// Ce que git a dit : stderr, sinon stdout, sinon le code.
fn failure_text(output: &ExecOutput) -> String {
    let stderr = output.stderr_text();
    let text = if stderr.trim().is_empty() { output.stdout_text() } else { stderr };
    let text = text.trim();
    if text.is_empty() {
        match output.code {
            Some(code) => tr_format!("Git failed (exit code {code})", "git a échoué (code {code})"),
            None => tr("Git was interrupted", "git a été interrompu").into(),
        }
    } else {
        text.to_owned()
    }
}

/// Clone, ou rend la raison de l'échec ; un échec ne laisse rien de ce que le clone a créé.
pub async fn clone(backend: &dyn Backend, input: &str, dest: &Path, cancel: CancelToken) -> Result<()> {
    let url = clone_url(input).map_err(other)?;
    let before = place(dest)?;
    let failure = match backend.exec(&clone_request(&url, dest), cancel).await {
        Ok(output) if output.success() => return Ok(()),
        Ok(output) if output.cancelled => other(tr("Clone canceled.", "clonage annulé.").into()),
        Ok(output) if output.timed_out => other(tr("git clone timed out.", "git clone : délai dépassé.").into()),
        Ok(output) => other(failure_text(&output)),
        Err(e) => e,
    };
    match undo(dest, &before).await {
        Ok(()) => Err(failure),
        Err(e) => Err(other(tr_format!("{failure}\nCould not remove {}: {e}", "{failure}\n{} n'a pas pu être retiré : {e}", dest.display()))),
    }
}

/// Retire ce que le clone a créé : la destination qu'il a faite, ou ce qu'il a mis dans la
/// destination vide. Un processus tout juste arrêté peut tenir un fichier un instant (Windows) :
/// quelques essais.
async fn undo(dest: &Path, before: &Place) -> io::Result<()> {
    let mut last = Ok(());
    for _ in 0..20 {
        last = match before {
            Place::Absent if !dest.exists() => return Ok(()),
            Place::Absent => std::fs::remove_dir_all(dest),
            Place::Empty => empty(dest),
        };
        if last.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    last
}

/// Vide un dossier sans le retirer.
fn empty(dir: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if std::fs::symlink_metadata(&path)?.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Un dossier neuf (son parent existe, lui non) avec un dépôt Git vide ; rien ne reste d'un échec.
pub async fn create(backend: &dyn Backend, path: &Path) -> Result<()> {
    if place(path)? != Place::Absent {
        return Err(other(tr_format!("{} already exists. Choose another name.", "{} existe déjà : choisis un autre nom.", path.display())));
    }
    std::fs::create_dir(path)?;
    let mut request = ExecRequest::new(GIT, path).args(["init", "--quiet"]);
    request.env = vec![("GIT_TERMINAL_PROMPT".into(), "0".into())];
    request.timeout = Some(INIT_TIMEOUT);
    let failure = match backend.exec(&request, CancelToken::default()).await {
        Ok(output) if output.success() => return Ok(()),
        Ok(output) => other(failure_text(&output)),
        Err(e) => e,
    };
    // Le dossier vient d'être fait : le retirer ne prend rien à l'utilisateur.
    let _ = std::fs::remove_dir_all(path);
    Err(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un dépôt local avec un commit : la source des clones (aucun réseau).
    async fn source(dir: &Path) -> PathBuf {
        let repo = dir.join("source");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("lisez-moi.txt"), "bonjour").unwrap();
        for args in [
            &["init", "--quiet"][..],
            &["add", "."],
            &["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "--quiet", "-m", "un"],
        ] {
            let out = LocalBackend.exec(&ExecRequest::new(GIT, &repo).args(args.iter().copied()), CancelToken::default()).await.unwrap();
            assert!(out.success(), "git {args:?} : {}", out.stderr_text());
        }
        repo
    }

    /// L'URL `file://` d'un dossier local.
    fn file_url(path: &Path) -> String {
        let text = path.to_string_lossy().replace('\\', "/");
        if text.starts_with('/') { format!("file://{text}") } else { format!("file:///{text}") }
    }

    #[test]
    fn accepte_les_adresses_git_et_le_raccourci_github() {
        for ok in ["https://github.com/a/b.git", "ssh://git@hote/a/b", "git@github.com:a/b.git", "file:///tmp/depot"] {
            assert_eq!(clone_url(ok).as_deref(), Ok(ok), "{ok}");
        }
        assert_eq!(clone_url(" makescape/codescape ").as_deref(), Ok("https://github.com/makescape/codescape.git"));
        assert_eq!(clone_url("github.com/a-b/c_d.e/").as_deref(), Ok("https://github.com/a-b/c_d.e.git"));
        for bad in ["", "-uhttps://x", "--upload-pack=x", "ftp://x/y", "https://", "pas une url", "a", "a/b/c", "-a/b", "a/..", "a/-b", "C:/x/y"] {
            assert!(clone_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn la_commande_met_l_url_apres_le_separateur_et_coupe_les_invites() {
        let dest = std::env::temp_dir().join("clone");
        let request = clone_request("https://h/a.git", &dest);
        let sep = request.args.iter().position(|a| a == "--").unwrap();
        assert_eq!(request.args[sep - 2..sep], ["clone", "--quiet"]);
        assert_eq!(request.args[sep + 1..], ["https://h/a.git".to_string(), dest.to_string_lossy().into_owned()]);
        let env: HashMap<_, _> = request.env.iter().cloned().collect();
        assert_eq!(env["GIT_TERMINAL_PROMPT"], "0");
        assert_eq!(env["GIT_ASKPASS"], "");
        assert_eq!(env["GCM_INTERACTIVE"], "never");
        assert_eq!(env["SSH_ASKPASS_REQUIRE"], "never");
        assert!(request.args.iter().any(|a| a == "credential.interactive=never"));
        assert_eq!(request.cwd, std::env::temp_dir());
    }

    #[tokio::test]
    async fn clone_un_depot_local_dans_une_destination_absente_ou_vide() {
        let dir = tempfile::tempdir().unwrap();
        let url = file_url(&source(dir.path()).await);
        let dest = dir.path().join("copie");
        clone(&LocalBackend, &url, &dest, CancelToken::default()).await.unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("lisez-moi.txt")).unwrap(), "bonjour");
        let empty = dir.path().join("vide");
        std::fs::create_dir(&empty).unwrap();
        clone(&LocalBackend, &url, &empty, CancelToken::default()).await.unwrap();
        assert!(empty.join(".git").is_dir());
    }

    #[tokio::test]
    async fn refuse_une_destination_occupee_sans_rien_toucher() {
        let dir = tempfile::tempdir().unwrap();
        let url = file_url(&source(dir.path()).await);
        let busy = dir.path().join("occupe");
        std::fs::create_dir(&busy).unwrap();
        std::fs::write(busy.join("garde.txt"), "à moi").unwrap();
        let error = clone(&LocalBackend, &url, &busy, CancelToken::default()).await.unwrap_err().to_string();
        assert!(error.contains("is not empty"), "{error}");
        assert_eq!(std::fs::read_to_string(busy.join("garde.txt")).unwrap(), "à moi");
        let file = dir.path().join("fichier");
        std::fs::write(&file, "x").unwrap();
        assert!(clone(&LocalBackend, &url, &file, CancelToken::default()).await.unwrap_err().to_string().contains("already exists"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
        assert!(clone(&LocalBackend, &url, &dir.path().join("absent/copie"), CancelToken::default()).await.is_err());
        assert!(!dir.path().join("absent").exists());
        assert!(clone(&LocalBackend, &url, Path::new("relatif"), CancelToken::default()).await.is_err());
        assert!(clone(&LocalBackend, "-uhttps://x", &dir.path().join("x"), CancelToken::default()).await.is_err());
    }

    #[tokio::test]
    async fn un_echec_rend_l_erreur_de_git_et_ne_retire_que_ce_que_le_clone_a_cree() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("voisin.txt"), "reste").unwrap();
        let missing = file_url(&dir.path().join("introuvable"));
        let dest = dir.path().join("copie");
        let error = clone(&LocalBackend, &missing, &dest, CancelToken::default()).await.unwrap_err().to_string();
        assert!(error.contains("fatal"), "l'erreur de git telle quelle : {error}");
        assert!(!dest.exists());
        let empty = dir.path().join("vide");
        std::fs::create_dir(&empty).unwrap();
        clone(&LocalBackend, &missing, &empty, CancelToken::default()).await.unwrap_err();
        // La destination vide d'avant reste, vide.
        assert!(empty.is_dir());
        assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
        assert_eq!(std::fs::read_to_string(dir.path().join("voisin.txt")).unwrap(), "reste");
    }

    #[tokio::test]
    async fn un_clone_annule_s_arrete_et_ne_laisse_rien() {
        let dir = tempfile::tempdir().unwrap();
        let url = file_url(&source(dir.path()).await);
        let dest = dir.path().join("copie");
        let cancel = CancelToken::default();
        cancel.cancel();
        let error = clone(&LocalBackend, &url, &dest, cancel).await.unwrap_err().to_string();
        assert_eq!(error, "Clone canceled.");
        assert!(!dest.exists());
        // Par l'identifiant, comme le frontend : sans clone en cours, rien ne se passe.
        project_clone_cancel(42);
    }

    #[tokio::test]
    async fn cree_un_projet_git_et_refuse_une_place_prise() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("neuf");
        create(&LocalBackend, &project).await.unwrap();
        assert!(project.join(".git").is_dir());
        std::fs::write(project.join("garde.txt"), "x").unwrap();
        assert!(create(&LocalBackend, &project).await.unwrap_err().to_string().contains("already exists"));
        assert!(project.join("garde.txt").is_file());
        assert!(create(&LocalBackend, &dir.path().join("absent/neuf")).await.is_err());
        assert!(!dir.path().join("absent").exists());
    }
}
