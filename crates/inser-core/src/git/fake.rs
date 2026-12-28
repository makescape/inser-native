//! Faux git pour les tests : un backend dont `exec` répond aux seules commandes
//! lancées par ce module, d'après un état en mémoire. Aucun processus, aucun réseau :
//! un `push`, un `checkout` ou un `clean` est seulement noté.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use async_trait::async_trait;

use crate::backend::{
    Backend, CancelToken, DirEntry, ExecOutput, ExecRequest, FileList, Process, ProcessRequest, ProcessSink, Pty, PtyOptions,
    PtySink, Result, SearchQuery, SearchSink, SearchSummary, WatchHandle, WatchSink,
};

/// Dépôt simulé.
#[derive(Clone, Debug, Default)]
pub(crate) struct FakeRepo {
    /// Branche courante (nom court) ; `None` : HEAD détachée.
    pub head: Option<String>,
    /// Commit de la branche ; `None` : branche sans commit.
    pub oid: Option<String>,
    /// Amont configuré : distant et branche distante (`branch.<b>.remote` / `.merge`). Une
    /// moitié vide est une clé absente : comme chez git, il n'y a alors pas d'amont.
    pub upstream: Option<(String, String)>,
    /// L'amont est hors des règles `remote.<nom>.fetch` (clone `--single-branch`) : git
    /// laisse vides `%(upstream)` et `%(upstream:*)` dans `for-each-ref`.
    pub unmapped: bool,
    /// Autres réglages (`remote.<nom>.mirror`, `push.recurseSubmodules`, valeurs en plus…),
    /// dans l'ordre de lecture de git ; `NO_VALUE` : clé sans valeur (`[submodule] recurse`).
    pub config: Vec<(String, String)>,
    /// Clés dont l'écriture échoue (fichier de configuration verrouillé).
    pub fail_config: Vec<String>,
    /// `branch.<b>.pushRemote` (ou `remote.pushDefault`).
    pub push_remote: Option<String>,
    /// `push.default` ; `None` : non réglé (`simple`).
    pub push_default: Option<String>,
    /// Distants et leurs adresses de push, séparées par `\n` s'il y en a plusieurs.
    pub remotes: Vec<(String, String)>,
    /// Sortie exacte de `get-url --push --all` pour ces distants (espaces en bordure,
    /// octets non UTF-8, lignes vides), prioritaire sur l'adresse de `remotes`.
    pub raw_urls: Vec<(String, Vec<u8>)>,
    /// Sortie de `git status --porcelain=v2 -z`.
    pub status: Vec<u8>,
    /// Contenu des fichiers de la copie de travail (empreinte rendue telle quelle par
    /// `hash-object`) ; un fichier absent d'ici vaut `v1`, un fichier de `missing` échoue.
    pub contents: Vec<(String, String)>,
    pub missing: Vec<String>,
    /// Règles `remote.<nom>.push` : distant et règle.
    pub push_refspecs: Vec<(String, String)>,
    /// Liens symboliques de la copie de travail : chemin et texte du lien. Un lien suivi
    /// porte aussi `120000` comme `mW` dans `status`.
    pub links: Vec<(String, String)>,
    /// Liens non suivis vers un dossier : `diff --no-index` échoue, comme chez git.
    pub dir_links: Vec<String>,
    /// Couples (ancêtre, descendant) pour `merge-base --is-ancestor`.
    pub ancestors: Vec<(String, String)>,
    /// Racine rendue par `rev-parse --show-toplevel` ; `None` : `/r`.
    pub root: Option<String>,
    /// Fichiers non suivis exécutables (`100755` pour `diff --no-index`).
    pub executables: Vec<String>,
    /// Sous-commandes qui modifient (`checkout`, `clean`) et échouent ; `config` : la
    /// lecture des réglages de sous-modules échoue (fichier de configuration illisible) ;
    /// `get-url` : la lecture des adresses des distants échoue.
    pub failing: Vec<String>,
}

/// Commit de `FakeRepo::tracking`.
pub(crate) const OID: &str = "c1c1c1c1";

/// Valeur d'une clé écrite sans `=` dans `FakeRepo::config` (NUL : impossible dans une
/// vraie valeur de git).
pub(crate) const NO_VALUE: &str = "\0";

/// Motif de `--get-regexp` reconnu par le faux git, et les clés (en minuscules) qu'il couvre.
const SUBMODULE_PATTERN: (&str, [&str; 2]) =
    (r"^(push\.recursesubmodules|submodule\.recurse)$", ["push.recursesubmodules", "submodule.recurse"]);

impl FakeRepo {
    /// Branche `main` au commit `OID`, distant `origin`, amont `origin/main`.
    pub fn tracking() -> Self {
        Self {
            head: Some("main".into()),
            oid: Some(OID.into()),
            upstream: Some(("origin".into(), "refs/heads/main".into())),
            remotes: vec![("origin".into(), "git@example.invalid:o/r.git".into())],
            ..Default::default()
        }
    }
}

type Hook = Box<dyn FnMut(&[String], &mut FakeRepo) + Send>;

pub(crate) struct FakeGit {
    pub repo: Mutex<FakeRepo>,
    /// Sous-commandes reçues (sans les options globales), dans l'ordre.
    pub calls: Mutex<Vec<Vec<String>>>,
    /// Appelé avant chaque réponse : simule un changement concurrent.
    hook: Mutex<Option<Hook>>,
    /// Commandes en cours, et leur plus grand nombre simultané : chaque commande rend la
    /// main une fois à l'exécuteur avant de répondre, comme une commande distante.
    in_flight: AtomicUsize,
    pub max_in_flight: AtomicUsize,
}

impl FakeGit {
    pub fn new(repo: FakeRepo) -> Arc<Self> {
        Arc::new(Self {
            repo: Mutex::new(repo),
            calls: Mutex::default(),
            hook: Mutex::default(),
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
        })
    }

    /// Nombre de commandes reçues dont la sous-commande et les premiers arguments sont `prefix`.
    pub fn count(&self, prefix: &[&str]) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| c.len() >= prefix.len() && c.iter().zip(prefix).all(|(a, b)| a == b)).count()
    }

    pub fn on_call(&self, hook: impl FnMut(&[String], &mut FakeRepo) + Send + 'static) {
        *self.hook.lock().unwrap() = Some(Box::new(hook));
    }

    /// Commandes qui modifient le dépôt ou un distant.
    pub fn effects(&self) -> Vec<Vec<String>> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|c| {
                matches!(c[0].as_str(), "push" | "checkout" | "clean" | "commit")
                    || (c[0] == "config" && c.len() == 3 && !c[1].starts_with('-'))
            })
            .cloned()
            .collect()
    }

    fn answer(&self, args: &[String]) -> ExecOutput {
        let mut repo = self.repo.lock().unwrap();
        if let Some(hook) = self.hook.lock().unwrap().as_mut() {
            hook(args, &mut repo);
        }
        let ok = |stdout: String| ExecOutput { stdout: stdout.into_bytes(), code: Some(0), ..Default::default() };
        let fail =
            |code: i32, stderr: &str| ExecOutput { stderr: stderr.as_bytes().to_vec(), code: Some(code), ..Default::default() };
        let coded = |code: i32, stdout: String| ExecOutput { stdout: stdout.into_bytes(), code: Some(code), ..Default::default() };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["symbolic-ref", "-q", "HEAD"] => match &repo.head {
                Some(b) => ok(format!("refs/heads/{b}\n")),
                None => fail(1, ""),
            },
            ["for-each-ref", format, pattern] if format.starts_with("--format=") => {
                let (Some(b), Some(oid)) = (&repo.head, &repo.oid) else { return ok(String::new()) };
                let full = format!("refs/heads/{b}");
                if *pattern != full {
                    return ok(String::new());
                }
                let (upstream, remote, merge) = match &repo.upstream {
                    Some((r, m)) if !r.is_empty() && !m.is_empty() && !repo.unmapped => {
                        (format!("refs/remotes/{r}/{b}"), r.clone(), m.clone())
                    }
                    _ => Default::default(),
                };
                let push_remote = repo.push_remote.clone().unwrap_or_default();
                // `push:remoteref` : seule une règle dont la source est la référence complète
                // (ou un motif qui la couvre) le remplit, comme chez git, même pour un amont
                // hors des règles de fetch.
                let configured_remote = repo.upstream.as_ref().map(|(r, _)| r.clone()).unwrap_or_default();
                let pushed_to = if push_remote.is_empty() { configured_remote } else { push_remote.clone() };
                let remote_ref = repo
                    .push_refspecs
                    .iter()
                    .filter(|(r, _)| *r == pushed_to)
                    .find_map(|(_, spec)| {
                        let (src, dst) = spec.trim_start_matches('+').split_once(':')?;
                        if src == full {
                            return Some(dst.to_string());
                        }
                        let rest = full.strip_prefix(src.strip_suffix('*')?)?;
                        Some(format!("{}{rest}", dst.strip_suffix('*')?))
                    })
                    .unwrap_or_default();
                ok(format!("{full}\0{oid}\0{upstream}\0{remote}\0{merge}\0{push_remote}\0{remote_ref}\n"))
            }
            ["config", "--get-all", key] => match config_values(&repo, key).as_slice() {
                [] => fail(1, ""),
                values => ok(values.iter().map(|v| format!("{v}\n")).collect()),
            },
            ["config", "--get", key] => match config_values(&repo, key).pop() {
                Some(v) => ok(format!("{v}\n")),
                None => fail(1, ""),
            },
            // Clés en minuscules, `clé\nvaleur\0` ou `clé\0` sans valeur, dans l'ordre de lecture.
            ["config", "--null", "--get-regexp", pattern] => {
                let (expected, keys) = SUBMODULE_PATTERN;
                if *pattern != expected {
                    return fail(1, "fake git: unexpected pattern");
                }
                if repo.failing.iter().any(|f| f == "config") {
                    return fail(128, "fatal: bad config line 3 in file .git/config");
                }
                let out: String = repo
                    .config
                    .iter()
                    .map(|(k, v)| (k.to_ascii_lowercase(), v))
                    .filter(|(k, _)| keys.contains(&k.as_str()))
                    .map(|(k, v)| if v == NO_VALUE { format!("{k}\0") } else { format!("{k}\n{v}\0") })
                    .collect();
                if out.is_empty() { fail(1, "") } else { ok(out) }
            }
            ["config", "--bool", "--get", key] => match config_values(&repo, key).pop().map(|v| v.to_ascii_lowercase()) {
                None => fail(1, ""),
                Some(v) if v == NO_VALUE || ["true", "yes", "on", "1"].contains(&v.as_str()) => ok("true\n".into()),
                Some(v) if ["false", "no", "off", "0", ""].contains(&v.as_str()) => ok("false\n".into()),
                Some(v) => fail(128, &format!("fatal: bad boolean config value '{v}' for '{key}'")),
            },
            ["merge-base", "--is-ancestor", a, b] => {
                if a == b || repo.ancestors.iter().any(|(x, y)| x == a && y == b) {
                    ok(String::new())
                } else {
                    fail(1, "")
                }
            }
            ["diff", "--no-index", "--raw", "--no-abbrev", "--", "/dev/null", path] => {
                if repo.missing.iter().chain(&repo.dir_links).any(|m| m == path) {
                    return fail(1, &format!("error: Could not access '{path}'"));
                }
                let mode = if repo.links.iter().any(|(p, _)| p == path) {
                    "120000"
                } else if repo.executables.iter().any(|p| p == path) {
                    "100755"
                } else {
                    "100644"
                };
                coded(1, format!(":000000 {mode} 0000 0000 A\t{path}\n"))
            }
            ["diff", "--no-index", "--no-color", "--no-ext-diff", "--no-textconv", "--binary", "--", "/dev/null", path]
            | ["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--binary", "--", path] => {
                let code = if args.contains(&"--no-index") { 1 } else { 0 };
                match repo.links.iter().find(|(p, _)| p == path) {
                    Some((_, text)) => coded(code, format!("+{text}\n")),
                    None => fail(128, "fake git: not a link"),
                }
            }
            ["remote"] => ok(repo.remotes.iter().map(|(n, _)| format!("{n}\n")).collect()),
            ["remote", "get-url", ..] if repo.failing.iter().any(|f| f == "get-url") => {
                fail(128, "fatal: bad config line 3 in file .git/config")
            }
            ["remote", "get-url", "--push", "--all", name] => match repo.remotes.iter().find(|(n, _)| n == name) {
                Some((_, url)) => match repo.raw_urls.iter().find(|(n, _)| n == name) {
                    Some((_, raw)) => ExecOutput { stdout: raw.clone(), code: Some(0), ..Default::default() },
                    None => ok(format!("{url}\n")),
                },
                None => fail(2, &format!("error: No such remote '{name}'")),
            },
            ["config", key, value] => {
                // Seul l'amont d'une branche est écrit par ce module.
                if repo.fail_config.iter().any(|k| k == key) {
                    return fail(255, "error: could not lock config file .git/config: File exists");
                }
                let head = repo.head.clone().unwrap_or_default();
                let (remote, merge) = repo.upstream.clone().unwrap_or_default();
                if *key == format!("branch.{head}.remote") {
                    repo.upstream = Some((value.to_string(), merge));
                } else if *key == format!("branch.{head}.merge") {
                    repo.upstream = Some((remote, value.to_string()));
                } else {
                    return fail(1, "fake git: unexpected config");
                }
                ok(String::new())
            }
            ["hash-object", "--no-filters", "--", paths @ ..] => {
                let mut out = String::new();
                for path in paths {
                    if repo.missing.iter().any(|m| m == path) {
                        return fail(128, &format!("fatal: could not open '{path}' for reading"));
                    }
                    let content = repo.contents.iter().find(|(p, _)| p == path).map(|(_, c)| c.as_str());
                    out.push_str(content.unwrap_or("v1"));
                    out.push('\n');
                }
                ok(out)
            }
            ["rev-parse", "--show-toplevel", "--absolute-git-dir"] => {
                let root = repo.root.clone().unwrap_or_else(|| "/r".into());
                ok(format!("{root}\n{root}/.git\n"))
            }
            ["status", ..] => ExecOutput { stdout: repo.status.clone(), code: Some(0), ..Default::default() },
            ["commit", "-F", "-"] if repo.failing.iter().any(|f| f == "commit") => fail(1, "pre-commit refused"),
            ["commit", "-F", "-"] => ok("created".into()),
            ["push", ..] => ExecOutput { stderr: b"pushed".to_vec(), code: Some(0), ..Default::default() },
            [effect @ ("checkout" | "clean"), ..] if repo.failing.iter().any(|f| f == effect) => {
                fail(128, &format!("fatal: simulated {effect} failure"))
            }
            ["checkout", ..] | ["clean", ..] => ok(String::new()),
            _ => fail(1, "fake git: unexpected command"),
        }
    }
}

/// Valeurs de `key` dans la configuration simulée, dans l'ordre du fichier.
fn config_values(repo: &FakeRepo, key: &str) -> Vec<String> {
    let head = repo.head.clone().unwrap_or_default();
    let mut values = Vec::new();
    if let Some((remote, merge)) = &repo.upstream {
        if key == format!("branch.{head}.remote") && !remote.is_empty() {
            values.push(remote.clone());
        }
        if key == format!("branch.{head}.merge") && !merge.is_empty() {
            values.push(merge.clone());
        }
    }
    if key == format!("branch.{head}.pushRemote") {
        values.extend(repo.push_remote.clone());
    }
    if key == "push.default" {
        values.extend(repo.push_default.clone());
    }
    values.extend(repo.push_refspecs.iter().filter(|(r, _)| key == format!("remote.{r}.push")).map(|(_, s)| s.clone()));
    values.extend(repo.config.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()));
    values
}

/// Sortie `status --porcelain=v2 -z` : `(XY, chemin)` suivis, puis non suivis. Objet
/// d'index `h2` ; copie de travail `000000` pour une suppression (`.D`), comme chez git.
pub(crate) fn porcelain(tracked: &[(&str, &str)], untracked: &[&str]) -> Vec<u8> {
    let mut out = String::from("# branch.oid c1\0# branch.head main\0");
    for (xy, path) in tracked {
        let worktree = if xy.ends_with('D') { "000000" } else { "100644" };
        out.push_str(&tracked_record(xy, "100644", worktree, "h2", path));
    }
    for path in untracked {
        out.push_str(&format!("? {path}\0"));
    }
    out.into_bytes()
}

/// Enregistrement `1` d'un fichier suivi : `XY`, modes d'index et de copie, objet d'index.
pub(crate) fn tracked_record(xy: &str, index_mode: &str, worktree_mode: &str, index_oid: &str, path: &str) -> String {
    format!("1 {xy} N... 100644 {index_mode} {worktree_mode} h1 {index_oid} {path}\0")
}

/// Commande en cours, comptée jusqu'à sa fin ou son abandon.
struct InFlight<'a>(&'a FakeGit);

impl<'a> InFlight<'a> {
    fn enter(git: &'a FakeGit) -> Self {
        let now = git.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        git.max_in_flight.fetch_max(now, Ordering::SeqCst);
        Self(git)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Rend la main une fois à l'exécuteur (réveil immédiat) : des commandes lancées ensemble
/// sont alors en cours en même temps.
struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

#[async_trait]
impl Backend for FakeGit {
    async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> {
        unimplemented!()
    }
    async fn read_file(&self, _: &Path) -> Result<String> {
        unimplemented!()
    }
    async fn write_file(&self, _: &Path, _: &str) -> Result<()> {
        unimplemented!()
    }
    async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> {
        unimplemented!()
    }
    async fn search(&self, _: &Path, _: &SearchQuery, _: Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> {
        unimplemented!()
    }
    async fn exec(&self, request: &ExecRequest, _: CancelToken) -> Result<ExecOutput> {
        assert_eq!(request.program, "git");
        // La dernière des options globales de `action`.
        let options = request.args.iter().position(|a| a == "--literal-pathspecs").expect("--literal-pathspecs");
        let mut args = request.args[options + 1..].to_vec();
        // Les lectures de `seal` : ce dépôt n'a aucun réglage.
        if super::seal::PROBES[0] == args {
            return Ok(ExecOutput { code: Some(0), ..Default::default() });
        }
        if super::seal::COMMON == args {
            return Ok(ExecOutput { code: Some(0), stdout: b".git\n".to_vec(), ..Default::default() });
        }
        while args.first().is_some_and(|a| a == "-c") {
            args.drain(..2);
        }
        if args.first().is_some_and(|s| s == "commit") {
            assert_eq!(request.timeout, Some(super::LONG));
            assert!(request.stdin.is_some());
        }
        self.calls.lock().unwrap().push(args.clone());
        let _running = InFlight::enter(self);
        YieldOnce(false).await;
        Ok(self.answer(&args))
    }
    async fn spawn_pty(&self, _: &PtyOptions, _: Arc<dyn PtySink>) -> Result<Box<dyn Pty>> {
        unimplemented!()
    }
    async fn spawn_process(&self, _: &ProcessRequest, _: Arc<dyn ProcessSink>) -> Result<Box<dyn Process>> {
        unimplemented!()
    }
    async fn which(&self, _: &str) -> Result<Option<String>> {
        unimplemented!()
    }
    async fn watch(&self, _: &Path, _: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> {
        unimplemented!()
    }
}
