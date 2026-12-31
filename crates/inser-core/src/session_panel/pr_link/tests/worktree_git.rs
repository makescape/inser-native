//! US75 · les valeurs passées à `gh api` sont littérales, sur un vrai dépôt Git local. Le
//! dossier principal suit `suivi-principal` (PR 4), un worktree créé par `git worktree add` suit
//! `suivi-worktree` (PR 3, upstream `origin/suivi-worktree`). Git est réel (dépôt éphémère,
//! environnement vidé, sans configuration de l'utilisateur ni du système) ; `gh` est un relais
//! factice qui journalise chaque appel et répond comme GitHub au filtre `head=propriétaire:branche`
//! (propriétaire et branche seulement, jamais le dépôt source). Aucun réseau.
//!
//! Trois parties :
//! 1. le banc (dépôt d'essai et relais) ;
//! 2. les branches nommées : la suite exacte des commandes et le résultat de la base `3fd794d`,
//!    enregistrés sur la base avec ce même banc ([`NAMED_BASE`]) ; seule différence permise,
//!    l'encodage de la valeur `head=` ;
//! 3. les noms que `gh api` prendrait pour ses substitutions (`branch`, `owner`, `repo`, `{…}`).

use super::*;
use std::path::Path;

// ---------- 1. le banc ----------

/// Le dépôt d'essai : dossier principal et worktree Git du projet.
struct Layout {
    _root: tempfile::TempDir,
    home: PathBuf,
    main: String,
    worktree: String,
}

/// Git isolé de tout environnement hérité : `GIT_CONFIG`, `GIT_DIR`, `GIT_WORK_TREE` ou
/// `GIT_CONFIG_GLOBAL` du lanceur ne passent pas. Seuls `PATH` et `TMPDIR` sont repris ; `HOME`
/// est jetable, sans configuration globale ni système. Les réglages des tests vont dans le dépôt
/// temporaire (`git config` sans `--global`), jamais ailleurs.
///
/// Le programme est le `git` du `PATH` du lanceur, en chemin absolu : avec un environnement vidé
/// et un nom nu, `Command` quitte `posix_spawn` pour `fork`/`exec`, et l'enfant garde un instant
/// les verrous de fichiers ouverts par les autres tests du processus (constaté sur
/// `pr_review::journal` : `Busy`).
fn git_command(home: &Path) -> std::process::Command {
    static GIT: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let paths = std::env::var_os("PATH").expect("PATH");
        std::env::split_paths(&paths)
            .map(|dir| dir.join("git"))
            .find(|git| git.is_file())
            .expect("git dans le PATH")
    });
    let mut command = std::process::Command::new(&*GIT);
    command.env_clear();
    for key in ["PATH", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("no-config"))
        .env("LC_ALL", "C");
    command
}

fn git_in(home: &Path, dir: &Path, args: &[&str]) -> String {
    let out = git_command(home).current_dir(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?} : {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

impl Layout {
    fn git(&self, dir: &str, args: &[&str]) -> String {
        git_in(&self.home, Path::new(dir), args)
    }

    /// Une branche locale qui suit `remote/branche`, comme après `git push -u` ou `git switch`.
    fn track(&self, branch: &str, remote: &str) {
        self.git(&self.main, &["config", &format!("branch.{branch}.remote"), remote]);
        self.git(&self.main, &["config", &format!("branch.{branch}.merge"), &format!("refs/heads/{branch}")]);
    }

    /// La branche ne suit plus rien, comme après `git push <remote> <branche>` sans `-u`.
    fn untrack(&self, branch: &str) {
        self.git(&self.main, &["config", "--unset", &format!("branch.{branch}.remote")]);
        self.git(&self.main, &["config", "--unset", &format!("branch.{branch}.merge")]);
    }

    fn remote(&self, name: &str, url: &str) {
        self.git(&self.main, &["remote", "add", name, url]);
    }

    /// Une nouvelle branche dans le worktree Git du projet, publiée sur `remote` (référence
    /// distante seulement : aucun suivi n'est configuré).
    fn pushed_branch(&self, name: &str, remote: &str) {
        self.git(&self.worktree, &["switch", "--quiet", "-c", name]);
        self.git(&self.main, &["update-ref", &format!("refs/remotes/{remote}/{name}"), name]);
    }


    fn rev(&self, dir: &str, rev: &str) -> String {
        self.git(dir, &["rev-parse", rev])
    }


}

/// Un seul test Git réel à la fois : leurs centaines de lancements de `git` ne s'ajoutent pas
/// les uns aux autres pendant les tests de verrou des autres modules.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn layout(remote: &str) -> Layout {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_path_buf();
    let main = home.join("recette");
    std::fs::create_dir_all(&main).unwrap();
    let git = |args: &[&str]| git_in(&home, &main, args);
    git(&["init", "--quiet", "-b", "main"]);
    git(&["config", "user.name", "Recette"]);
    git(&["config", "user.email", "recette@example.invalid"]);
    git(&["config", "commit.gpgsign", "false"]);
    std::fs::write(main.join("README.md"), "essai\n").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "--quiet", "-m", "Départ"]);
    for (branch, file) in [("suivi-principal", "principal.txt"), ("suivi-worktree", "worktree.txt")] {
        git(&["switch", "--quiet", "-c", branch, "main"]);
        std::fs::write(main.join(file), format!("{branch}\n")).unwrap();
        git(&["add", file]);
        git(&["commit", "--quiet", "-m", branch]);
    }
    git(&["remote", "add", "origin", remote]);
    // Les branches suivies, comme après `git clone` puis `git switch` : config et référence distante.
    for branch in ["suivi-principal", "suivi-worktree"] {
        git(&["update-ref", &format!("refs/remotes/origin/{branch}"), branch]);
        git(&["config", &format!("branch.{branch}.remote"), "origin"]);
        git(&["config", &format!("branch.{branch}.merge"), &format!("refs/heads/{branch}")]);
    }
    git(&["switch", "--quiet", "suivi-principal"]);
    let worktree = home.join("recette-wt");
    git(&["worktree", "add", "--quiet", worktree.to_str().unwrap(), "suivi-worktree"]);
    let text = |p: PathBuf| p.to_string_lossy().into_owned();
    Layout {
        main: text(main),
        worktree: text(worktree),
        home,
        _root: root,
    }
}

/// Git réel, isolé de la configuration de l'utilisateur ; `gh` factice et journalisé.
struct Relay {
    home: PathBuf,
    prs: Vec<Value>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl Relay {
    /// Les PR 3 (`acme/recette:suivi-worktree`) et 4 (`acme/recette:suivi-principal`), à la
    /// révision réelle de leur branche dans le dépôt d'essai.
    fn new(layout: &Layout) -> Self {
        let tip = |branch: &str| layout.rev(&layout.main, branch);
        Self::with(
            layout,
            vec![
                pr("acme/recette", 3, "acme/recette", "suivi-worktree", &tip("suivi-worktree")),
                pr("acme/recette", 4, "acme/recette", "suivi-principal", &tip("suivi-principal")),
            ],
        )
    }

    fn with(layout: &Layout, prs: Vec<Value>) -> Self {
        Self {
            home: layout.home.clone(),
            prs,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }

    /// Les chemins `gh api` reçus, dans l'ordre.
    fn gh(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|(p, _)| p == "gh")
            .map(|(_, a)| a.last().cloned().unwrap_or_default())
            .collect()
    }

    fn assert_reads_only(&self) {
        let tools = ForgeTools::default();
        for (program, args) in self.calls() {
            let request = ExecRequest::new(program, std::env::temp_dir()).args(args.clone());
            assert_eq!(read_only(&tools, &request), Ok(()), "{args:?}");
        }
    }

    /// `gh api` substitue `:owner`, `:repo`, `:branch` et `{…}` dans son chemin (aide de `gh api`,
    /// constaté sur gh 2.106.1) : aucun chemin reçu ne doit en contenir.
    fn assert_literal(&self) {
        for endpoint in self.gh() {
            assert!(!endpoint.contains([':', '{', '}']), "gh interpréterait {endpoint:?}");
        }
    }

}

/// Une PR ouverte de `base` (`propriétaire/dépôt`) dont la source est `head:head_ref`.
fn pr(base: &str, number: u64, head: &str, head_ref: &str, sha: &str) -> Value {
    let (bo, br) = base.split_once('/').unwrap();
    let (ho, hr) = head.split_once('/').unwrap();
    json!({
        "number": number,
        "title": format!("PR {number}"),
        "html_url": format!("https://github.com/{base}/pull/{number}"),
        "state": "open",
        "draft": false,
        "merged_at": null,
        "base": {"ref": "main", "sha": "e7ae741", "repo": {"name": br, "owner": {"login": bo}}},
        "head": {"ref": head_ref, "sha": sha, "repo": {"name": hr, "owner": {"login": ho}}}
    })
}

/// La même PR, fermée (fusionnée si `merged`).
fn closed(mut pr: Value, merged: bool) -> Value {
    pr["state"] = json!("closed");
    if merged {
        pr["merged_at"] = json!("2026-12-01T10:00:00Z");
    }
    pr
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[async_trait]
impl ForgeRunner for Relay {
    async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
        self.calls
            .lock()
            .unwrap()
            .push((r.program.clone(), r.args.clone()));
        match r.program.as_str() {
            "git" => {
                let out = git_command(&self.home)
                    .current_dir(&r.cwd)
                    .args(&r.args)
                    .envs(r.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                    .output()
                    .unwrap();
                Ok(ExecOutput {
                    stdout: out.stdout,
                    stderr: out.stderr,
                    code: out.status.code(),
                    timed_out: false,
                    cancelled: false,
                })
            }
            "gh" => {
                let endpoint = r.args.last().cloned().unwrap_or_default();
                if endpoint == "user" {
                    return Ok(ok(&json!({"login": "synth-user"}).to_string()));
                }
                let base_of = |p: &Value| {
                    format!("{}/{}", p["base"]["repo"]["owner"]["login"].as_str().unwrap(), p["base"]["repo"]["name"].as_str().unwrap())
                };
                let path = endpoint.strip_prefix("repos/").unwrap_or_default();
                if let Some((path, query)) = path.split_once('?') {
                    // Comme GitHub : `head=propriétaire:branche` filtre sur le propriétaire et la
                    // branche de la source, jamais sur le nom de son dépôt.
                    let base = path.strip_suffix("/pulls").unwrap();
                    let head = percent_decode(query.split('&').find_map(|kv| kv.strip_prefix("head=")).unwrap());
                    let (owner, reference) = head.split_once(':').unwrap();
                    let list: Vec<Value> = self
                        .prs
                        .iter()
                        .filter(|p| {
                            base_of(p).eq_ignore_ascii_case(base)
                                && p["head"]["repo"]["owner"]["login"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(owner))
                                && p["head"]["ref"] == reference
                        })
                        .cloned()
                        .collect();
                    return Ok(ok(&Value::Array(list).to_string()));
                }
                let Some((base, number)) = path.split_once("/pulls/") else {
                    return Ok(fail("gh: Not Found (HTTP 404)"));
                };
                Ok(
                    match self.prs.iter().find(|p| base_of(p).eq_ignore_ascii_case(base) && number.parse::<u64>().ok() == p["number"].as_u64()) {
                        Some(p) => ok(&p.to_string()),
                        None => fail("gh: Not Found (HTTP 404)"),
                    },
                )
            }
            other => Err(BackendError::ProgramNotFound(other.into())),
        }
    }
}

// ---------- 2. branches nommées : la base 3fd794d, à l'identique ----------

/// Les cas de branche nommée rejoués à l'identique. Chacun nomme la disposition qu'il prépare ;
/// le dossier lu est le worktree Git du projet (`recette-wt`) sauf mention.
const NAMED_CASES: [&str; 21] = [
    // upstream sur `origin` : seule sa source est cherchée
    "amont-origin",
    // le dossier principal garde sa PR 4
    "dossier-principal",
    // `git push origin suivi-worktree` sans `-u` : aucun suivi, recherche sur chaque remote GitHub
    "pousse-sans-u",
    // `gh pr create` depuis un fork sans suivi : `kev:correctif` vers `acme/recette`
    "fork-sans-suivi",
    // la branche suit le fork, la PR vise `origin`
    "fork-suivi",
    // quatre dépôts `alice`, `bob`, `origin`, `perso` ; la branche suit `perso`, PR vers `origin`
    "quatre-remotes",
    // cinq dépôts : la limite de trois de la base écarte `origin` (défaut de `main`, gardé)
    "cinq-remotes",
    // un nom accentué, suivi puis sans suivi
    "accent-suivi",
    "accent-sans-suivi",
    // des noms que `gh api` prendrait pour ses substitutions
    "nom-branch",
    "nom-owner",
    "nom-repo",
    // branche locale `travail` qui suit `origin/suivi-worktree`
    "local-distant",
    // upstream hors GitHub, un autre remote sur GitHub (défaut de `main`, gardé)
    "amont-hors-github",
    // même propriétaire, autre dépôt source (défaut de `main`, gardé)
    "meme-proprietaire-autre-depot",
    "plusieurs-ouvertes",
    "fermee-et-ouverte",
    "seulement-fusionnee",
    "aucun-remote-github",
    "retrait-local",
    "liaison-explicite",
];

/// Ce que la base `3fd794d` (pr_link.rs non modifié) a émis et rendu pour [`NAMED_CASES`],
/// relevé avec ce banc puis recopié tel quel. Différences permises à l'arrivée : le `:` de
/// `head=propriétaire:branche` encodé en `%3A` ([`encoded_head`]) et, pour `retrait-local`, les remotes lus avant le
/// compte : une fiche déliée doit savoir quelle forge lire. GitHub n'y reçoit rien de plus.
const NAMED_BASE: &str = r##"== amont-origin
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Found acme/recette#3 OPEN acme/recette:suivi-worktree
-> fiche : actives ["acme/recette#3"], candidates [], état Fresh
== dossier-principal
gh api --method GET --hostname github.com user
git -C <racine>/recette remote -v
git -C <racine>/recette rev-parse --abbrev-ref HEAD
git -C <racine>/recette rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-principal&state=all&per_page=20
-> suggestion : Found acme/recette#4 OPEN acme/recette:suivi-principal
-> fiche : actives ["acme/recette#4"], candidates [], état Fresh
== pousse-sans-u
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Found acme/recette#3 OPEN acme/recette:suivi-worktree
-> fiche : actives ["acme/recette#3"], candidates [], état Fresh
== fork-sans-suivi
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/kev/recette/pulls?head=kev:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/kev/recette/pulls?head=acme:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=kev:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:correctif&state=all&per_page=20
-> suggestion : Found acme/recette#7 OPEN kev/recette:correctif
-> fiche : actives ["acme/recette#7"], candidates [], état Fresh
== fork-suivi
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/kev/recette/pulls?head=kev:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=kev:correctif&state=all&per_page=20
-> suggestion : Found acme/recette#7 OPEN kev/recette:correctif
-> fiche : actives ["acme/recette#7"], candidates [], état Fresh
== quatre-remotes
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/alice/recette/pulls?head=kev:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/bob/recette/pulls?head=kev:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=kev:correctif&state=all&per_page=20
-> suggestion : Found acme/recette#7 OPEN kev/recette:correctif
-> fiche : actives ["acme/recette#7"], candidates [], état Fresh
== cinq-remotes
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/alice/recette/pulls?head=kev:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/bob/recette/pulls?head=kev:correctif&state=all&per_page=20
gh api --method GET --hostname github.com repos/carol/recette/pulls?head=kev:correctif&state=all&per_page=20
-> suggestion : Empty
-> fiche : actives [], candidates [], état Empty
== accent-suivi
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:correctif%2F%C3%A9cran&state=all&per_page=20
-> suggestion : Found acme/recette#11 OPEN acme/recette:correctif/écran
-> fiche : actives ["acme/recette#11"], candidates [], état Fresh
== accent-sans-suivi
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:correctif%2F%C3%A9cran&state=all&per_page=20
-> suggestion : Found acme/recette#11 OPEN acme/recette:correctif/écran
-> fiche : actives ["acme/recette#11"], candidates [], état Fresh
== nom-branch
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:branch&state=all&per_page=20
-> suggestion : Found acme/recette#11 OPEN acme/recette:branch
-> fiche : actives ["acme/recette#11"], candidates [], état Fresh
== nom-owner
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:owner&state=all&per_page=20
-> suggestion : Found acme/recette#11 OPEN acme/recette:owner
-> fiche : actives ["acme/recette#11"], candidates [], état Fresh
== nom-repo
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:repo&state=all&per_page=20
-> suggestion : Found acme/recette#11 OPEN acme/recette:repo
-> fiche : actives ["acme/recette#11"], candidates [], état Fresh
== local-distant
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Found acme/recette#3 OPEN acme/recette:suivi-worktree
-> fiche : actives ["acme/recette#3"], candidates [], état Fresh
== amont-hors-github
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Found acme/recette#3 OPEN acme/recette:suivi-worktree
-> fiche : actives ["acme/recette#3"], candidates [], état Fresh
== meme-proprietaire-autre-depot
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette-b/pulls?head=acme:suivi-worktree&state=all&per_page=20
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Found acme/recette-b#5 OPEN acme/recette-b:suivi-worktree
-> fiche : actives ["acme/recette-b#5"], candidates [], état Fresh
== plusieurs-ouvertes
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Candidates [acme/recette#3 OPEN acme/recette:suivi-worktree, acme/recette#8 OPEN acme/recette:suivi-worktree]
-> fiche : actives [], candidates ["acme/recette#3", "acme/recette#8"], état Fresh
== fermee-et-ouverte
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Found acme/recette#3 OPEN acme/recette:suivi-worktree
-> fiche : actives ["acme/recette#3"], candidates [], état Fresh
== seulement-fusionnee
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
gh api --method GET --hostname github.com repos/acme/recette/pulls?head=acme:suivi-worktree&state=all&per_page=20
-> suggestion : Found acme/recette#2 MERGED acme/recette:suivi-worktree
-> fiche : actives ["acme/recette#2"], candidates [], état Fresh
== aucun-remote-github
gh api --method GET --hostname github.com user
git -C <racine>/recette-wt remote -v
git -C <racine>/recette-wt rev-parse --abbrev-ref HEAD
git -C <racine>/recette-wt rev-parse --abbrev-ref --symbolic-full-name @{upstream}
-> suggestion : Empty
-> fiche : actives [], candidates [], état Empty
== retrait-local
git -C <racine>/recette-wt remote -v
gh api --method GET --hostname github.com user
-> suggestion : aucune
-> fiche : actives [], candidates [], état Empty
== liaison-explicite
gh api --method GET --hostname github.com user
gh api --method GET --hostname github.com repos/acme/recette/pulls/4
-> suggestion : aucune
-> fiche : actives ["acme/recette#4"], candidates [], état Fresh
"##;

/// Prépare le cas `name`, lit la fiche, et rend la suite des commandes et le résultat.
fn named_case(name: &str) -> String {
    let remote = match name {
        "amont-hors-github" | "aucun-remote-github" => "https://gitlab.example.invalid/acme/recette.git",
        _ => "https://github.com/acme/recette.git",
    };
    let layout = layout(remote);
    let (main, wt) = (layout.main.clone(), layout.worktree.clone());
    let tip = |branch: &str| layout.rev(&layout.main, branch);
    let mut saved = TaskPrLinks::default();
    let mut folder = wt.clone();
    let prs = match name {
        "amont-origin" | "pousse-sans-u" | "amont-hors-github" => {
            match name {
                "pousse-sans-u" => layout.untrack("suivi-worktree"),
                "amont-hors-github" => layout.remote("miroir", "https://github.com/acme/recette.git"),
                _ => {}
            }
            Relay::new(&layout).prs
        }
        "dossier-principal" => {
            folder = main.clone();
            Relay::new(&layout).prs
        }
        "fork-sans-suivi" | "fork-suivi" | "quatre-remotes" | "cinq-remotes" => {
            let forks: &[&str] = match name {
                "quatre-remotes" => &["alice", "bob"],
                "cinq-remotes" => &["alice", "bob", "carol"],
                _ => &[],
            };
            for fork in forks {
                layout.remote(fork, &format!("https://github.com/{fork}/recette.git"));
            }
            let mine = if forks.is_empty() { "fork" } else { "perso" };
            layout.remote(mine, "git@github.com:kev/recette.git");
            layout.pushed_branch("correctif", mine);
            if name != "fork-sans-suivi" {
                layout.track("correctif", mine);
            }
            vec![pr("acme/recette", 7, "kev/recette", "correctif", &tip("correctif"))]
        }
        "accent-suivi" | "accent-sans-suivi" | "nom-branch" | "nom-owner" | "nom-repo" => {
            let branch = match name {
                "nom-branch" => "branch",
                "nom-owner" => "owner",
                "nom-repo" => "repo",
                _ => "correctif/écran",
            };
            layout.pushed_branch(branch, "origin");
            if name != "accent-sans-suivi" {
                layout.track(branch, "origin");
            }
            vec![pr("acme/recette", 11, "acme/recette", branch, &tip(branch))]
        }
        "local-distant" => {
            layout.git(&wt, &["switch", "--quiet", "-c", "travail"]);
            layout.git(&main, &["config", "branch.travail.remote", "origin"]);
            layout.git(&main, &["config", "branch.travail.merge", "refs/heads/suivi-worktree"]);
            Relay::new(&layout).prs
        }
        "meme-proprietaire-autre-depot" => {
            layout.remote("autre", "https://github.com/acme/recette-b.git");
            vec![pr("acme/recette-b", 5, "acme/recette-b", "suivi-worktree", &tip("suivi-worktree"))]
        }
        "plusieurs-ouvertes" | "fermee-et-ouverte" | "seulement-fusionnee" => {
            let sha = tip("suivi-worktree");
            let old = pr("acme/recette", 2, "acme/recette", "suivi-worktree", &sha);
            let ours = pr("acme/recette", 3, "acme/recette", "suivi-worktree", &sha);
            match name {
                "plusieurs-ouvertes" => vec![ours, pr("acme/recette", 8, "acme/recette", "suivi-worktree", &sha)],
                "fermee-et-ouverte" => vec![closed(old, false), ours],
                _ => vec![closed(old, true)],
            }
        }
        "aucun-remote-github" => Relay::new(&layout).prs,
        "retrait-local" | "liaison-explicite" => {
            let prs = Relay::new(&layout).prs;
            if name == "retrait-local" {
                saved.unlink(&PrRef::github("acme", "recette", 3).unwrap(), NOW);
            } else {
                let four = PrSnapshot::from_rest(&prs[1], "synth-user", NOW).unwrap();
                saved.choose(&four, LinkOrigin::Manual, NOW);
            }
            prs
        }
        other => panic!("cas inconnu : {other}"),
    };
    let relay = Relay::with(&layout, prs);
    let request = saved.request(Some(folder.clone()), None);
    let report = run(gather(&relay, &ForgeTools::default(), &request, NOW));
    let resolution = resolve(&saved, None, Some(&report));
    let root = layout.home.to_string_lossy().into_owned();
    let mut out = format!("== {name}\n");
    for (program, args) in relay.calls() {
        out += &format!("{program} {}\n", args.join(" ").replace(&root, "<racine>"));
    }
    let pr = |s: &PrSnapshot| {
        let (owner, repo) = (s.head_owner.as_deref().unwrap_or("?"), s.head_repo.as_deref().unwrap_or("?"));
        format!("{} {} {owner}/{repo}:{}", s.pr.label(), s.state, s.head_ref)
    };
    let suggestion = match &report.suggestion {
        None => "aucune".to_string(),
        Some(Lookup::Found(s)) => format!("Found {}", pr(s)),
        Some(Lookup::Candidates(list)) => format!("Candidates [{}]", list.iter().map(pr).collect::<Vec<_>>().join(", ")),
        Some(Lookup::Empty) => "Empty".into(),
        Some(Lookup::Unavailable(e)) => format!("Unavailable({e})"),
        Some(Lookup::Forbidden(e)) => format!("Forbidden({e})"),
    };
    out += &format!("-> suggestion : {suggestion}\n");
    out += &format!(
        "-> fiche : actives {:?}, candidates {:?}, état {:?}\n",
        labels(&resolution.active),
        snapshot_labels(&resolution.candidates),
        resolution.status
    );
    out
}

/// L'enregistrement de la base, avec la seule différence permise : le `:` de la valeur `head=`
/// passée à `gh api` encodé en `%3A`. Rien d'autre n'est réécrit.
fn encoded_head(base: &str) -> String {
    base.lines()
        .map(|line| match line.split_once("?head=") {
            Some((before, after)) if line.starts_with("gh ") => {
                let (value, rest) = after.split_once('&').unwrap_or((after, ""));
                format!("{before}?head={}&{rest}\n", value.replace(':', "%3A"))
            }
            _ => format!("{line}\n"),
        })
        .collect()
}

/// La seconde différence permise (US106) : un hôte où `glab` n'est pas connecté est nommé, au lieu d'une
/// absence de PR. Les commandes s'arrêtent là ; GitHub n'est pas plus lu qu'avant.
fn named_host(base: &str) -> String {
    let start = base.find("== aucun-remote-github\n").expect("cas enregistré");
    let end = base[start + 3..].find("== ").map_or(base.len(), |at| start + 3 + at);
    format!(
        "{}== aucun-remote-github\ngh api --method GET --hostname github.com user\ngit -C <racine>/recette-wt remote -v\n-> suggestion : aucune\n\
         -> fiche : actives [], candidates [], état Unavailable(\"`glab` not found. Install GitLab CLI, then run `glab auth login`.\")\n{}",
        &base[..start], &base[end..]
    )
}

/// Règle 1 · une branche nommée garde la suite exacte des commandes `git` et `gh` et le résultat
/// de la base `3fd794d` : mêmes replis sans upstream, même ordre des remotes, mêmes noms acceptés.
#[test]
fn branches_nommees_meme_suite_de_commandes_et_meme_resultat_que_la_base() {
    let _serial = serial();
    // US106 : `glab` dit s'il est connecté à un remote qui n'est pas GitHub. Question locale, hors de la base.
    let actual: String = NAMED_CASES.iter().map(|name| named_case(name)).collect::<String>().lines()
        .filter(|line| !line.starts_with("glab auth status --hostname ")).map(|line| format!("{line}\n")).collect();
    let expected = named_host(&encoded_head(NAMED_BASE));
    let cases = |text: &str| text.split("== ").map(str::to_string).collect::<Vec<_>>();
    for (want, got) in cases(&expected).iter().zip(cases(&actual).iter()) {
        assert_eq!(got, want);
    }
    assert_eq!(actual, expected);
}



// ---------- 3. noms que `gh api` prendrait pour ses substitutions ----------

/// `gh api` remplace `:branch`, `:owner`, `:repo` et `{branch}`, `{owner}`, `{repo}` dans son
/// chemin par des valeurs lues dans le dépôt Git de son dossier courant (gh 2.106.1). Une branche
/// qui porte un de ces noms, suivie ou non, est cherchée par un chemin littéral, et c'est sa PR
/// qui est trouvée : le relais décode `head=` comme GitHub.
#[test]
fn noms_de_substitution_cherches_par_un_chemin_litteral() {
    let _serial = serial();
    for name in ["branch", "owner", "repo", "x{repo}"] {
        for tracked in [true, false] {
            let layout = layout("https://github.com/acme/recette.git");
            layout.pushed_branch(name, "origin");
            if tracked {
                layout.track(name, "origin");
            }
            let sha = layout.rev(&layout.main, name);
            let relay = Relay::with(&layout, vec![pr("acme/recette", 30, "acme/recette", name, &sha)]);
            let request = TaskPrLinks::default().request(Some(layout.worktree.clone()), None);
            let report = run(gather(&relay, &ForgeTools::default(), &request, NOW));
            let resolution = resolve(&TaskPrLinks::default(), None, Some(&report));
            relay.assert_reads_only();
            relay.assert_literal();
            assert_eq!(
                relay.gh(),
                [
                    "user".to_string(),
                    format!("repos/acme/recette/pulls?head={}&state=all&per_page=20", encode(&format!("acme:{name}"))),
                ],
                "{name} (suivie : {tracked})"
            );
            assert_eq!(labels(&resolution.active), ["acme/recette#30"], "{name} (suivie : {tracked})");
            assert_eq!(resolution.active[0].snapshot.as_ref().unwrap().head_ref, name);
        }
    }
}

/// Un chemin qui contiendrait encore une substitution n'est jamais passé à `gh` : refusé avant
/// tout lancement, quel que soit l'appelant.
#[test]
fn un_chemin_avec_substitution_est_refuse_avant_l_appel() {
    let layout = layout("https://github.com/acme/recette.git");
    let relay = Relay::with(&layout, Vec::new());
    let tools = ForgeTools::default();
    let forge = Forge {
        runner: &relay,
        tools: &tools,
        folder: Some(PathBuf::from(&layout.worktree)),
        now_ms: NOW,
    };
    for endpoint in [
        "repos/acme/recette/pulls?head=acme:branch&state=all&per_page=20",
        "repos/:owner/:repo/pulls/3",
        "repos/{owner}/{repo}/pulls/3",
        "repos/acme/recette/pulls?head=acme%3Ax{repo}",
        "repos/acme/recette/pulls?head=acme%3Ax}",
    ] {
        assert!(
            matches!(run(forge.gh_get(endpoint)), Err(Failure::Forbidden(_))),
            "{endpoint}"
        );
    }
    assert_eq!(relay.calls(), Vec::<(String, Vec<String>)>::new());
    // Un chemin littéral part.
    assert!(run(forge.gh_get("user")).is_ok());
    assert_eq!(relay.gh(), ["user"]);
}

/// L'encodage de `head=` : `%3A` et `:` désignent la même valeur pour GitHub ; `/`, `#`, `&`, `%`,
/// `{`, `}` et l'UTF-8 sont encodés une fois, jamais deux.
#[test]
fn l_encodage_de_head_est_simple_et_reversible() {
    for (value, encoded) in [
        ("acme:suivi-worktree", "acme%3Asuivi-worktree"),
        ("acme:correctif/écran", "acme%3Acorrectif%2F%C3%A9cran"),
        ("acme:a#b&c%d", "acme%3Aa%23b%26c%25d"),
        ("acme:x{repo}", "acme%3Ax%7Brepo%7D"),
        ("acme:feat/x.y_z~1-2", "acme%3Afeat%2Fx.y_z~1-2"),
    ] {
        assert_eq!(encode(value), encoded);
        assert_eq!(percent_decode(&encode(value)), value);
        assert!(!encode(value).contains([':', '{', '}']));
    }
}

/// RU75-R01 · constat 6 : un `GIT_CONFIG` hérité (ici un fichier témoin, jamais celui de
/// l'utilisateur) ne reçoit aucune écriture des tests. Le dépôt d'essai est construit dans un
/// processus enfant qui hérite de ce `GIT_CONFIG`, puis le témoin est relu.
#[test]
fn les_tests_n_ecrivent_dans_aucune_configuration_git_heritee() {
    let _serial = serial();
    let dir = tempfile::tempdir().unwrap();
    let witness = dir.path().join("gitconfig-temoin");
    let before = "[user]\n\tname = Proprietaire\n";
    std::fs::write(&witness, before).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "session_panel::pr_link::tests::worktree_git::depot_d_essai_child",
            "--ignored",
            "--test-threads=1",
        ])
        .env("GIT_CONFIG", &witness)
        .env("GIT_CONFIG_GLOBAL", &witness)
        .env("GIT_DIR", dir.path().join("pas-un-depot"))
        .env("GIT_WORK_TREE", dir.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&witness).unwrap(), before);
}

/// Lancé seulement par `les_tests_n_ecrivent_…` : construit le dépôt d'essai, y prépare une
/// branche suivie (écriture de configuration) et lit sa suggestion.
#[test]
#[ignore = "processus enfant de les_tests_n_ecrivent_dans_aucune_configuration_git_heritee"]
fn depot_d_essai_child() {
    let _serial = serial();
    let layout = layout("https://github.com/acme/recette.git");
    layout.pushed_branch("branch", "origin");
    layout.track("branch", "origin");
    let sha = layout.rev(&layout.main, "branch");
    let relay = Relay::with(&layout, vec![pr("acme/recette", 30, "acme/recette", "branch", &sha)]);
    let request = TaskPrLinks::default().request(Some(layout.worktree.clone()), None);
    let report = run(gather(&relay, &ForgeTools::default(), &request, NOW));
    assert!(matches!(&report.suggestion, Some(Lookup::Found(s)) if s.pr.label() == "acme/recette#30"), "{:?}", report.suggestion);
}
