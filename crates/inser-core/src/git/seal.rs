//! Lire un dépôt sans lancer un programme qu'il nomme.
//!
//! Le panneau, la barre latérale et l'IDE lisent Git dès que la fenêtre s'ouvre, dans des dossiers où
//! un agent travaille. Or git lance en lisant ce que les réglages du dépôt nomment : le moniteur de
//! fichiers (`core.fsmonitor`), les filtres de contenu (`filter.<nom>.clean`, `process`), les hooks
//! déclarés par réglage (`hook.<nom>.command`, git 2.54) et, pour un objet absent, le programme d'un
//! distant. Un agent confiné peut écrire ces réglages dans un dépôt qu'il crée ou dans le dossier d'un
//! sous-module : ouvrir la fenêtre les lancerait hors de son bac à sable.
//!
//! Vérifier ces réglages puis lire ne suffit pas : l'agent peut les réécrire en boucle, et montrer un
//! dépôt propre à la vérification, piégé à la lecture. La lecture ne retourne donc jamais à
//! `.git/config` : [`freeze`] le lit une fois, écrit dans un dossier à nous ce qui ne nomme aucun
//! programme, et `GIT_COMMON_DIR` y mène git. Le reste du dépôt n'y est que des liens.
//!
//! ```text
//! <dépôt>/.git/            dossier à nous, le temps de la lecture
//!   HEAD, index  <- git les lit ici, comme toujours
//!   config       -- lu une fois, trié --> config
//!   objects, refs, info… <-- liens ------ objects, refs, info…
//! ```
//!
//! Une lecture qui regarde les fichiers passe par [`sealed`], avec `--ignore-submodules=dirty` : git
//! compare le commit d'un sous-module sans y entrer. Restent les programmes que l'utilisateur a choisis
//! pour tous ses dépôts, et `git-lfs` et `git-crypt`, qui s'installent dans chacun. Un autre filtre
//! propre au dépôt ne s'applique pas : ses fichiers peuvent paraître modifiés.
//!
//! Sous Windows, un lien demande un droit que l'application n'a pas : les réglages refusés y sont
//! seulement vidés par `-c`, ce qui laisse la course ouverte. Aucun agent n'y est confiné.
//!
//! Une action demandée (indexer, commiter, publier) n'est jamais scellée ([`super::action`]) : vider un
//! filtre y changerait le contenu commité sans le dire. Rien dans git ne prouve qui a écrit un réglage ;
//! ce choix reste celui de l'utilisateur, comme dans un terminal.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use tempfile::TempDir;

use super::*;

/// La lecture des réglages. Un git d'avant 2.26 refuse `--show-scope` : sans provenance, tous sont
/// tenus pour ceux du dépôt.
pub(crate) const PROBES: [&[&str]; 2] = [&["config", "--null", "--show-scope", "--list"], &["config", "--null", "--list"]];
/// Le dossier git que se partagent les worktrees, d'où git lit les réglages.
pub(crate) const COMMON: &[&str] = &["rev-parse", "--git-common-dir"];
/// Ce qui n'y est pas lié : les réglages, et ce qui mène à d'autres ou à des programmes.
const LEFT: [&str; 4] = ["config", "config.worktree", "commondir", "hooks"];
/// Ce qui rend un worktree partiel, vrai ou faux.
const PARTIAL: [&str; 3] = ["core.sparsecheckout", "core.sparsecheckoutcone", "index.sparse"];
/// Créé par `git pack-refs`, peut-être pendant la lecture : lié même absent.
const PACKED: &str = "packed-refs";

/// La même chose là où l'on n'a qu'un shell : réglages par l'entrée standard, dossier commun dans
/// `INSER_GIT`, puis git avec ses arguments. Hors de `/tmp`, que des bacs à sable laissent en écriture.
/// `config` est écrit avant les liens, et `ln` ne remplace rien.
const SCRIPT: &str = r#"d=${XDG_CACHE_HOME:-$HOME/.cache}/inser
mkdir -p "$d" && d=$(mktemp -d "$d/git.XXXXXX") || exit 1
trap 'rm -rf "$d"' EXIT
trap 'exit 1' HUP INT TERM
cat > "$d/config" && c=$(cd "$INSER_GIT" && pwd -P) || exit 1
links() {
  for e do
    shift
    case ${e##*/} in config|config.worktree|commondir|hooks|packed-refs) ;; *) set -- "$@" "$e" ;; esac
  done
  ln -s "$@" "$c/packed-refs" "$d/"
}
links "$c"/*
GIT_COMMON_DIR=$d git "$@""#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// Les filtres de l'utilisateur, `git-lfs` et `git-crypt`.
    Users,
    /// Aucun filtre ni hook, pas même les siens : le contenu est celui du commit.
    Nothing,
}

/// Les réglages d'un dépôt, triés.
#[derive(Debug, Default)]
pub(crate) struct Settings {
    /// Le fichier que git lira à la place de celui du dépôt.
    config: Vec<u8>,
    /// Ceux de [`PARTIAL`] réglés pour le seul worktree lu.
    worktree: Vec<u8>,
    /// `clé=valeur`, par `-c` : le moniteur à garder, et ce que l'utilisateur a réglé pour lui-même et
    /// qu'il ne faut pas non plus lancer.
    imposed: Vec<String>,
}

/// De quoi sceller les lectures d'un dépôt, d'après une seule lecture de ses réglages.
#[derive(Debug, Clone)]
pub(crate) struct Sealing {
    imposed: Vec<String>,
    worktree: Vec<u8>,
    place: Place,
}

#[derive(Debug, Clone)]
enum Place {
    /// Pas de lien possible ici : `imposed` seul.
    #[cfg_attr(unix, allow(dead_code))]
    Nowhere,
    Here(Arc<TempDir>),
    /// Fait et supprimé par [`SCRIPT`], à chaque lecture.
    There { config: Vec<u8>, common: String },
}

struct Entry<'a> {
    /// Réglé par l'utilisateur pour tous ses dépôts.
    user: bool,
    worktree: bool,
    key: Cow<'a, str>,
    /// `None` : une clé sans `=`, qui vaut vrai.
    value: Option<&'a [u8]>,
}

impl Entry<'_> {
    /// Le nom et la clé d'un filtre.
    fn filter(&self) -> Option<(&str, &str)> {
        self.key.strip_prefix("filter.")?.rsplit_once('.')
    }

    fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self.value.unwrap_or(b"true"))
    }

    /// Un moniteur de fichiers permis : celui de l'utilisateur, ou celui de git, qu'un booléen désigne.
    fn monitor(&self) -> Option<Cow<'_, str>> {
        let words = ["", "true", "yes", "on", "1", "false", "no", "off", "0"];
        let value = (self.key == "core.fsmonitor").then(|| self.text())?;
        (self.user || words.contains(&&*value.to_ascii_lowercase())).then_some(value)
    }

    /// Une lecture s'en sert, et il ne nomme aucun programme. Une liste de ce qui reste, pas de ce qui
    /// part : un futur réglage qui nomme un programme n'y sera pas, ni un secret (`http.extraheader`, le
    /// jeton d'une adresse).
    fn harmless(&self) -> bool {
        let (section, rest) = self.key.split_once('.').unwrap_or((&self.key, ""));
        let name = rest.rsplit('.').next().unwrap_or_default();
        match section {
            "core" => !["alternaterefscommand", "askpass", "editor", "fsmonitor", "gitproxy", "hookspath", "pager", "sshcommand"].contains(&name),
            "diff" => !["command", "external", "textconv"].contains(&name),
            // Les réglages du worktree sont déjà dans le nôtre.
            "extensions" => name != "worktreeconfig",
            // git-lfs lancerait ce que le dépôt lui ajoute.
            "lfs" => !rest.starts_with("extension.") && !rest.starts_with("customtransfer.") && name != "standalonetransferagent",
            "remote" => name == "fetch",
            "attr" | "branch" | "feature" | "index" | "sparse" | "status" | "user" => true,
            _ => false,
        }
    }
}

/// Ce que dit la sonde `probe` de [`PROBES`], ou `None` pour essayer la suivante.
pub(crate) fn answer(probe: usize, output: &ExecOutput, keep: Keep) -> std::result::Result<Option<Settings>, String> {
    match output.code {
        Some(0) => sorted(&output.stdout, probe == 0, keep).map(Some),
        Some(129) if probe == 0 => Ok(None),
        _ => Err(failure_text(output)),
    }
}

/// `[portée NUL] clé [LF valeur] NUL`, la dernière valeur d'une clé l'emportant.
fn entries(listed: &[u8], scoped: bool) -> Vec<Entry<'_>> {
    let mut fields = listed.split(|b| *b == 0).filter(|f| !f.is_empty());
    let mut entries = Vec::new();
    loop {
        let scope = if scoped { fields.next() } else { None };
        let Some(record) = fields.next() else { return entries };
        // Nos propres `-c`.
        if scope == Some(b"command") {
            continue;
        }
        let end = record.iter().position(|b| *b == b'\n');
        entries.push(Entry {
            user: scope.is_some_and(|s| !matches!(s, b"local" | b"worktree")),
            worktree: scope == Some(b"worktree"),
            key: String::from_utf8_lossy(&record[..end.unwrap_or(record.len())]),
            value: end.map(|end| &record[end + 1..]),
        });
    }
}

fn sorted(listed: &[u8], scoped: bool, keep: Keep) -> std::result::Result<Settings, String> {
    let entries = entries(listed, scoped);
    // Un filtre part en entier : celui de l'utilisateur, s'il a le même nom, reprend sa place.
    let refused: BTreeSet<&str> = (entries.iter().filter(|e| !e.user))
        .filter_map(|e| e.filter().filter(|(_, kind)| keep == Keep::Nothing || (*kind != "required" && !known_filter(&e.text()))))
        .map(|(name, _)| name)
        .collect();
    let mut settings = Settings::default();
    for entry in entries.iter().filter(|e| !e.user) {
        if entry.filter().map_or_else(|| entry.harmless(), |(name, _)| !refused.contains(name)) {
            write(&mut settings.config, &entry.key, entry.value);
        }
        if entry.worktree && PARTIAL.contains(&&*entry.key) {
            let on = matches!(&*entry.text().to_ascii_lowercase(), "true" | "yes" | "on" | "1");
            let value: &[u8] = if on { b"true" } else { b"false" };
            write(&mut settings.worktree, &entry.key, Some(value));
        }
    }
    let mut filters = BTreeSet::new();
    if keep == Keep::Users {
        // Toujours imposé : le dernier permis, sinon aucun.
        let monitor = entries.iter().filter_map(Entry::monitor).next_back();
        settings.imposed.push(format!("core.fsmonitor={}", monitor.as_deref().unwrap_or("false")));
    } else {
        filters.extend(entries.iter().filter_map(|e| Some(e.filter()?.0)));
        let hooks: BTreeSet<&str> = (entries.iter().filter(|e| e.user || !scoped))
            .filter_map(|e| e.key.strip_prefix("hook.")?.strip_suffix(".command"))
            .collect();
        settings.imposed.extend(hooks.iter().map(|name| format!("hook.{name}.enabled=false")));
    }
    if cfg!(not(unix)) {
        filters.extend(refused);
    }
    for name in filters {
        settings.imposed.extend(["clean=", "smudge=", "process=", "required=false"].map(|end| format!("filter.{name}.{end}")));
    }
    // `-c` coupe au premier `=` : un tel nom désignerait un autre réglage.
    let unsafe_name = |setting: &&String| {
        let name = setting.rsplit_once('=').map_or("", |(name, _)| name);
        !setting.starts_with("core.") && (name.contains(['=', char::REPLACEMENT_CHARACTER]) || name.chars().any(char::is_control))
    };
    if let Some(name) = settings.imposed.iter().find(unsafe_name) {
        return Err(tr_format!(
            "Git setting {name:?} cannot be disabled safely",
            "le réglage Git {name:?} ne peut pas être désactivé sûrement"
        ));
    }
    Ok(settings)
}

/// Un réglage, comme git l'écrit dans leur fichier.
fn write(config: &mut Vec<u8>, key: &str, value: Option<&[u8]>) {
    let Some((section, rest)) = key.split_once('.') else { return };
    let (sub, name) = rest.rsplit_once('.').map_or((None, rest), |(sub, name)| (Some(sub), name));
    let sub = sub.map(|sub| format!(" \"{}\"", sub.replace('\\', "\\\\").replace('"', "\\\"")));
    config.extend_from_slice(format!("[{section}{}]\n\t{name}", sub.unwrap_or_default()).as_bytes());
    if let Some(value) = value {
        config.extend_from_slice(b" = \"");
        for byte in value {
            match byte {
                b'\n' => config.extend_from_slice(b"\\n"),
                b'\t' => config.extend_from_slice(b"\\t"),
                8 => config.extend_from_slice(b"\\b"),
                b'"' | b'\\' => config.extend_from_slice(&[b'\\', *byte]),
                _ => config.push(*byte),
            }
        }
        config.push(b'"');
    }
    config.push(b'\n');
}

/// `setting` est de ceux qu'une lecture scellée impose par `-c`.
pub(crate) fn imposes(setting: &str) -> bool {
    setting.starts_with("core.fsmonitor=") || setting.starts_with("filter.")
}

/// Écrit comme le font leurs installeurs, et trouvé dans le `PATH` : un chemin pourrait mener dans le
/// dossier, et tout autre mot à une construction du shell.
fn known_filter(command: &str) -> bool {
    let mut words = command.split(' ').filter(|w| !w.is_empty());
    let program = words.next().unwrap_or_default();
    let program = program.strip_prefix('"').and_then(|p| p.strip_suffix('"')).unwrap_or(program);
    ["git-lfs", "git-crypt"].contains(&program)
        && words.all(|w| ["clean", "smudge", "filter-process", "--", "%f", "--skip"].contains(&w))
}

impl Settings {
    /// Prêts pour des lectures sur cette machine. `common` : la réponse à [`COMMON`] depuis `folder`.
    pub(crate) fn here(self, folder: &Path, common: &str) -> std::io::Result<Sealing> {
        let Self { config, worktree, imposed } = self;
        #[cfg(unix)]
        let place = Place::Here(Arc::new(links(&config, &std::path::absolute(folder.join(common))?)?));
        #[cfg(not(unix))]
        let place = {
            let _ = (config, folder, common);
            Place::Nowhere
        };
        Ok(Sealing { imposed, worktree, place })
    }
}

/// Le dossier que git prend pour le dossier commun : `config`, et des liens vers le reste de `common`.
#[cfg(unix)]
fn links(config: &[u8], common: &Path) -> std::io::Result<TempDir> {
    use std::os::unix::fs::PermissionsExt;
    let owner = std::fs::Permissions::from_mode(0o700);
    let dir = tempfile::Builder::new().prefix("git.").permissions(owner).tempdir_in(private()?)?;
    std::fs::write(dir.path().join("config"), config)?;
    // Un dossier illisible n'a pas de lien : git dira que ce n'est pas un dépôt. Une liste coupée au
    // milieu en ferait un autre dépôt.
    let mut names = match std::fs::read_dir(common) {
        Ok(entries) => entries.map(|entry| Ok(entry?.file_name())).collect::<std::io::Result<Vec<_>>>()?,
        Err(_) => Vec::new(),
    };
    names.retain(|name| !LEFT.iter().chain([&PACKED]).any(|left| name.eq_ignore_ascii_case(left)));
    names.push(PACKED.into());
    for name in names {
        std::os::unix::fs::symlink(common.join(&name), dir.path().join(&name))?;
    }
    Ok(dir)
}

/// Où vivent ces dossiers : les données de l'application. Des bacs à sable d'agents laissent `/tmp` et
/// `$TMPDIR` en écriture. Ceux qu'un arrêt brutal a laissés partent au premier appel, un jour après.
#[cfg(unix)]
fn private() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    static SWEEP: std::sync::Once = std::sync::Once::new();
    let root = if cfg!(test) {
        std::env::temp_dir().join("inser-core-tests")
    } else {
        let data = dirs::data_local_dir().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
        data.join(crate::APP_IDENTIFIER).join("git")
    };
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&root)?;
    SWEEP.call_once(|| {
        let old = |entry: &std::fs::DirEntry| {
            let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok());
            entry.file_name().to_string_lossy().starts_with("git.") && age.is_some_and(|age| age > Duration::from_secs(24 * 3600))
        };
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten().filter(old) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    });
    Ok(root)
}

/// Les réglages du dépôt que vise `request`, lus une fois.
pub(super) async fn freeze(backend: &dyn Backend, request: &ExecRequest, keep: Keep) -> Result<Sealing> {
    // Mêmes options, mêmes interdits et même dossier git (`--git-dir`) que la lecture elle-même.
    let ask = |args: &[&str]| {
        let mut ask = request.clone();
        ask.args.truncate(subcommand_at(request));
        ask.args.extend(args.iter().map(|a| a.to_string()));
        run(backend, ask)
    };
    let (first, common) = tokio::join!(ask(PROBES[0]), ask(COMMON));
    let mut settings = answer(0, &first?, keep).map_err(BackendError::Other)?;
    if settings.is_none() {
        settings = answer(1, &ask(PROBES[1]).await?, keep).map_err(BackendError::Other)?;
    }
    let (settings, common) = (settings.unwrap_or_default(), common?);
    if !common.success() {
        return Err(BackendError::Other(failure_text(&common)));
    }
    let common = common.stdout_text().trim_end_matches(['\r', '\n']).to_string();
    if backend.is_remote() {
        let Settings { config, worktree, imposed } = settings;
        return Ok(Sealing { imposed, worktree, place: Place::There { config, common } });
    }
    settings.here(&request.cwd, &common).map_err(BackendError::Io)
}

impl Sealing {
    /// `request`, une commande git, sur ces réglages.
    pub(crate) fn seal(&self, mut request: ExecRequest) -> ExecRequest {
        let at = subcommand_at(&request);
        let words = self.imposed.iter().flat_map(|s| ["-c".to_string(), s.clone()]);
        request.args.splice(at..at, words);
        match &self.place {
            Place::Nowhere => {}
            Place::Here(dir) => {
                request.env.push(("GIT_COMMON_DIR".into(), dir.path().to_string_lossy().into_owned()));
                request.held = Some(dir.clone());
            }
            Place::There { config, common } => {
                debug_assert!(request.stdin.is_none(), "l'entrée standard porte les réglages");
                request.env.push(("INSER_GIT".into(), common.clone()));
                request.stdin = Some(config.clone());
                // `-` tient lieu de nom au script : la sous-commande reste le premier mot sans tiret.
                request.program = "sh".into();
                request.args.splice(0..0, ["-c", SCRIPT, "-"].map(String::from));
            }
        }
        request
    }

    /// Le worktree `root`, que git vient de créer sur ces réglages, rendu au vrai dossier git, `common`.
    /// Avant 2.48, git écrit dans son `.git` le chemin du nôtre. Il est aussi partiel que son worktree
    /// d'origine : git lui en donnerait tous les réglages propres, que le nôtre n'annonce pas.
    ///
    /// Un agent peut écrire dans le dépôt et poser des liens là où ceci écrit. Il n'y gagne rien
    /// d'écrit ailleurs : ni un mot de lui, ni par-dessus un fichier qui existe.
    pub(crate) fn adopt(&self, root: &Path, common: &Path) -> std::io::Result<()> {
        use std::io::Write;
        let link = root.join(".git");
        let before = std::fs::symlink_metadata(&link)?;
        if !before.is_file() {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let text = std::fs::read_to_string(&link)?;
        let name = text.trim_end().strip_prefix("gitdir: ").and_then(|to| Path::new(to).file_name());
        let own = common.join("worktrees").join(name.ok_or(std::io::ErrorKind::InvalidData)?);
        if !self.worktree.is_empty() {
            let mut file = tempfile::NamedTempFile::new_in(&own)?;
            file.write_all(&self.worktree)?;
            file.persist_noclobber(own.join("config.worktree"))?;
        }
        let right = format!("gitdir: {}\n", own.to_str().ok_or(std::io::ErrorKind::InvalidData)?);
        if text != right {
            // Le nom est pris, jamais suivi.
            let mut file = tempfile::NamedTempFile::new_in(root)?;
            file.write_all(right.as_bytes())?;
            file.as_file().set_permissions(before.permissions())?;
            file.persist(link)?;
        }
        Ok(())
    }
}

/// `request`, une lecture, sans aucun programme nommé par le dépôt.
pub(super) async fn sealed(backend: &dyn Backend, request: ExecRequest) -> Result<ExecRequest> {
    Ok(freeze(backend, &request, Keep::Users).await?.seal(request))
}

/// Les sous-modules de `root`, sur cette machine, où il y a du travail non commité. Chacun est lu
/// comme un dépôt à part, scellé lui aussi : git n'y entre jamais avec leurs réglages. `ask` prépare
/// une lecture dans un dossier.
pub(super) fn busy_submodules<'a>(
    backend: &'a dyn Backend,
    root: &'a Path,
    ask: &'a (dyn Fn(&Path, &[&str]) -> ExecRequest + Sync),
) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<String>>> + Send + 'a>> {
    Box::pin(async move {
        // Lire l'index suffit à lancer le moniteur.
        let listed = run_ok(backend, sealed(backend, ask(root, &["ls-files", "--stage", "-z"])).await?).await?;
        let mut busy = Vec::new();
        for record in listed.stdout.split(|b| *b == 0).filter(|r| r.starts_with(b"160000 ")) {
            let Some(tab) = record.iter().position(|b| *b == b'\t') else { continue };
            let path = String::from_utf8_lossy(&record[tab + 1..]).into_owned();
            let dir = root.join(&path);
            if !std::fs::read_dir(&dir).is_ok_and(|mut inside| inside.next().is_some()) {
                continue;
            }
            // Des fichiers sans dépôt autour : `status` ne les montre pas.
            if dir.join(".git").symlink_metadata().is_ok() {
                let status = ask(&dir, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignore-submodules=dirty"]);
                let status = run_ok(backend, sealed(backend, status).await?).await?;
                if status.stdout.is_empty() && busy_submodules(backend, &dir, ask).await?.is_empty() {
                    continue;
                }
            }
            busy.push(path);
        }
        Ok(busy)
    })
}

#[cfg(test)]
mod tests;
