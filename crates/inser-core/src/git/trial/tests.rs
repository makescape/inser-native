//! Essais de `git::trial` : une fixture git entièrement synthétique dans un dossier jetable,
//! jamais un dépôt réel. Un enregistreur enrobe le backend local pour contrôler chaque commande
//! et simuler un délai ou une réponse perdue sans toucher au reste.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tempfile::TempDir;

use super::*;
use crate::backend::local::LocalBackend;
use crate::backend::{
    Backend, CancelToken, DirEntry, ExecOutput, ExecRequest, FileList, Process, ProcessRequest, ProcessSink, Pty, PtyOptions,
    PtySink, Result as BackendResult, SearchQuery, SearchSink, SearchSummary, WatchHandle, WatchSink,
};
use crate::i18n::{with_language, Language};

// ---------------------------------------------------------------- doubles

/// Ce que l'enregistreur fait d'une commande visée.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    /// Rien n'est lancé, la réponse est un délai dépassé (interruption avant effet).
    TimeoutBefore,
    /// La commande s'exécute réellement, puis la réponse est perdue (délai dépassé).
    LostAfter,
}

struct Recorder {
    calls: Mutex<Vec<ExecRequest>>,
    fault: Option<(&'static [&'static str], Fault)>,
}

impl Recorder {
    fn new() -> Self {
        Self { calls: Mutex::new(Vec::new()), fault: None }
    }

    fn failing(sub: &'static [&'static str], fault: Fault) -> Self {
        Self { calls: Mutex::new(Vec::new()), fault: Some((sub, fault)) }
    }

    fn subcommands(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().iter().map(subcommand).collect()
    }

    fn count(&self, prefix: &[&str]) -> usize {
        self.subcommands().iter().filter(|s| s.len() >= prefix.len() && s.iter().zip(prefix).all(|(a, b)| a == b)).count()
    }
}

/// La sous-commande et ses arguments, après les options globales (`-c clé=valeur`, `--…`).
fn subcommand(request: &ExecRequest) -> Vec<String> {
    let mut args = request.args.iter();
    while let Some(arg) = args.next() {
        if arg == "-c" {
            args.next();
        } else if !arg.starts_with('-') {
            let mut out = vec![arg.clone()];
            out.extend(args.cloned());
            return out;
        }
    }
    Vec::new()
}

#[async_trait]
impl Backend for Recorder {
    async fn read_dir(&self, _: &Path) -> BackendResult<Vec<DirEntry>> {
        unimplemented!()
    }
    async fn read_file(&self, _: &Path) -> BackendResult<String> {
        unimplemented!()
    }
    async fn write_file(&self, _: &Path, _: &str) -> BackendResult<()> {
        unimplemented!()
    }
    async fn list_files(&self, _: &Path, _: usize) -> BackendResult<FileList> {
        unimplemented!()
    }
    async fn search(&self, _: &Path, _: &SearchQuery, _: Arc<dyn SearchSink>, _: CancelToken) -> BackendResult<SearchSummary> {
        unimplemented!()
    }
    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> BackendResult<ExecOutput> {
        self.calls.lock().unwrap().push(request.clone());
        let sub = subcommand(request);
        if let Some((target, fault)) = self.fault {
            if sub.len() >= target.len() && sub.iter().zip(target).all(|(a, b)| a == b) {
                if fault == Fault::LostAfter {
                    let _ = LocalBackend.exec(request, cancel).await?;
                }
                return Ok(ExecOutput { timed_out: true, ..ExecOutput::default() });
            }
        }
        LocalBackend.exec(request, cancel).await
    }
    async fn spawn_pty(&self, _: &PtyOptions, _: Arc<dyn PtySink>) -> BackendResult<Box<dyn Pty>> {
        unimplemented!()
    }
    async fn spawn_process(&self, _: &ProcessRequest, _: Arc<dyn ProcessSink>) -> BackendResult<Box<dyn Process>> {
        unimplemented!()
    }
    async fn which(&self, _: &str) -> BackendResult<Option<String>> {
        unimplemented!()
    }
    async fn watch(&self, _: &Path, _: Arc<dyn WatchSink>) -> BackendResult<Box<dyn WatchHandle>> {
        unimplemented!()
    }
}

// ---------------------------------------------------------------- fixture synthétique

struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    repo: PathBuf,
    parent: PathBuf,
}

impl Fixture {
    fn repo(&self) -> &str {
        self.repo.to_str().unwrap()
    }
}

/// Préparation de la fixture uniquement : identité et hooks neutres, aucune config globale lue
/// pour les hooks. Jamais utilisé par le code testé.
async fn git(dir: &Path, args: &[&str]) -> String {
    let mut full = vec![
        "-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com",
        "-c", "init.defaultBranch=main", "-c", "core.hooksPath=/dev/null",
    ];
    full.extend_from_slice(args);
    crate::git::run_ok(&LocalBackend, crate::git::request(dir, &full))
        .await
        .unwrap_or_else(|e| panic!("git {args:?} : {e}"))
        .stdout_text()
        .trim()
        .to_string()
}

async fn git_available() -> bool {
    let dir = tempfile::tempdir().unwrap();
    LocalBackend.exec(&ExecRequest::new("git", dir.path()).args(["--version"]), CancelToken::default()).await.is_ok()
}

/// Dépôt `dépôt source` avec un commit de base et un dossier géré `copies`, tous deux sous un
/// répertoire temporaire neuf, canonique.
async fn fixture() -> Option<Fixture> {
    if !git_available().await {
        eprintln!("git absent : essai réel ignoré");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let repo = root.join("dépôt source");
    let parent = root.join("copies");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir(&parent).unwrap();
    git(&repo, &["init", "-q"]).await;
    fs::write(repo.join("a.txt"), "alpha\n").unwrap();
    fs::write(repo.join("src/b.txt"), "bêta\n").unwrap();
    fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    git(&repo, &["add", "-A"]).await;
    git(&repo, &["commit", "-qm", "base"]).await;
    Some(Fixture { _dir: dir, root, repo, parent })
}

async fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"]).await
}

async fn advance(repo: &Path, name: &str) -> String {
    fs::write(repo.join(name), name).unwrap();
    git(repo, &["add", "--", name]).await;
    git(repo, &["commit", "-qm", name]).await;
    head(repo).await
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

// ---------------------------------------------------------------- contrôles purs

#[test]
fn identifiants_de_tentative_bornes_et_surs() {
    for ok in ["A", "essai-1", "b_2", "0123456789abcdef0123456789ABCDEF-_"] {
        assert!(check_attempt(ok).is_ok(), "{ok}");
    }
    let long = "a".repeat(MAX_ATTEMPT_LEN + 1);
    for bad in ["", ".", "..", "../x", "a/b", "a\\b", "a b", "é", "a\n", "a:b", long.as_str()] {
        assert!(check_attempt(bad).is_err(), "{bad:?}");
    }
    assert!(check_attempt(&"a".repeat(MAX_ATTEMPT_LEN)).is_ok());
}

#[test]
fn revisions_completes_uniquement() {
    assert!(check_revision(&"a".repeat(40)).is_ok());
    assert!(check_revision(&"0".repeat(64)).is_ok());
    for bad in ["", "HEAD", "main", "abc1234", &"A".repeat(40), &"a".repeat(39), &"a".repeat(41), &"g".repeat(40)] {
        assert!(check_revision(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn erreurs_en_anglais_puis_en_francais() {
    let en = with_language(Language::English, || check_attempt("../x").unwrap_err());
    let fr = with_language(Language::French, || check_attempt("../x").unwrap_err());
    assert_ne!(en, fr);
    assert!(en.contains("attempt"), "{en}");
    assert!(fr.contains("tentative"), "{fr}");
    let en = with_language(Language::English, || check_revision("HEAD").unwrap_err());
    let fr = with_language(Language::French, || check_revision("HEAD").unwrap_err());
    assert_ne!(en, fr);
}

#[test]
fn etat_porcelain_lu_sans_perte_ni_troncature() {
    let mut out = Vec::new();
    out.extend_from_slice(b"1 .M N... 100644 100644 100644 aaaa bbbb a.txt\0");
    out.extend_from_slice(b"2 R. N... 100644 100644 100644 aaaa bbbb R100 nouveau nom.txt\0ancien nom.txt\0");
    out.extend_from_slice(b"u UU N... 100644 100644 100644 100644 h1 h2 h3 conflit.txt\0");
    out.extend_from_slice("? dossier/ligne\nété.txt\0".as_bytes());
    out.extend_from_slice(b"! build.log\0");
    let paths = parse_status(&out).unwrap();
    assert_eq!(
        paths,
        ["a.txt", "nouveau nom.txt", "ancien nom.txt", "conflit.txt", "dossier/ligne\nété.txt", "build.log"]
    );
    // Beaucoup de chemins : tous rendus.
    let many: Vec<u8> = (0..5000).flat_map(|i| format!("? f{i}\0").into_bytes()).collect();
    assert_eq!(parse_status(&many).unwrap().len(), 5000);
    // Nom non UTF-8 : refus explicite plutôt qu'un chemin altéré.
    assert!(parse_status(b"? caf\xe9.txt\0").is_err());
    // Enregistrement tronqué ou inconnu : refus.
    assert!(parse_status(b"1 .M N... 100644\0").is_err());
    assert!(parse_status(b"2 R. N... 100644 100644 100644 a b R100 seul\0").is_err());
    assert!(parse_status(b"# branch.oid x\0").is_err());
    assert!(parse_status(b"").unwrap().is_empty());
}

#[test]
fn liste_explicite_des_chemins_en_erreur() {
    let paths: Vec<String> = (0..30).map(|i| format!("f{i}")).collect();
    let text = with_language(Language::English, || listed(&paths));
    assert!(text.contains("\"f0\"") && text.contains("\"f19\""), "{text}");
    assert!(!text.contains("\"f20\""), "{text}");
    assert!(text.contains("10 more"), "{text}");
    let text = with_language(Language::French, || listed(&paths));
    assert!(text.contains("10 autres"), "{text}");
}

// ---------------------------------------------------------------- essais sur la fixture

/// AC-30.1, AC-30.2, SC-030 : trois copies distinctes sur la même révision figée, même quand
/// la branche avance avant la troisième ; chaque copie n'écrit que chez elle.
#[tokio::test]
async fn trois_copies_sur_une_base_figee() {
    let Some(f) = fixture().await else { return };
    let snapshot = read_repo(f.repo()).await.unwrap();
    assert_eq!(snapshot.revision, head(&f.repo).await);
    assert_eq!(snapshot.branch.as_deref(), Some("main"));
    assert!(snapshot.dirty.is_empty(), "{:?}", snapshot.dirty);
    let base = snapshot.revision.clone();

    let a = prepare_copy(&f.parent, f.repo(), "essai-A", &base).await.unwrap();
    let b = prepare_copy(&f.parent, f.repo(), "essai-B", &base).await.unwrap();
    // La branche avance avant le départ de C : la nouvelle lecture le montre…
    let moved = advance(&f.repo, "suite.txt").await;
    let again = read_repo(f.repo()).await.unwrap();
    assert_eq!(again.revision, moved);
    assert_ne!(again.revision, base);
    // …et C part tout de même de la base figée.
    let c = prepare_copy(&f.parent, f.repo(), "essai-C", &base).await.unwrap();

    let copies = [&a, &b, &c];
    assert_eq!(a, s(&f.parent.join("essai-A")));
    assert_eq!(b, s(&f.parent.join("essai-B")));
    assert_eq!(c, s(&f.parent.join("essai-C")));
    for copy in copies {
        assert!(Path::new(copy).is_absolute());
        assert_eq!(fs::canonicalize(copy).unwrap(), PathBuf::from(copy));
        assert_eq!(copy_base(copy).await.unwrap(), base);
        verify_copy(f.repo(), copy, &base).await.unwrap();
        assert!(!Path::new(copy).join("suite.txt").exists());
        assert_eq!(fs::read_to_string(Path::new(copy).join("a.txt")).unwrap(), "alpha\n");
    }
    // Aucune branche créée, la source reste sur sa branche.
    assert_eq!(git(&f.repo, &["for-each-ref", "--format=%(refname)", "refs/heads"]).await, "refs/heads/main");
    assert_eq!(read_repo(f.repo()).await.unwrap().branch.as_deref(), Some("main"));

    // Une écriture dans A ne touche ni B, ni C, ni la source.
    fs::write(Path::new(&a).join("a.txt"), "modifié par A\n").unwrap();
    fs::write(Path::new(&a).join("nouveau.txt"), "A").unwrap();
    for other in [&b, &c] {
        verify_copy(f.repo(), other, &base).await.unwrap();
        assert_eq!(fs::read_to_string(Path::new(other).join("a.txt")).unwrap(), "alpha\n");
    }
    assert!(read_repo(f.repo()).await.unwrap().dirty.is_empty());
    // A n'est plus « propre avant démarrage » : refus, chemins nommés sans contenu.
    let err = verify_copy(f.repo(), &a, &base).await.unwrap_err();
    assert!(err.contains("a.txt") && err.contains("nouveau.txt"), "{err}");
    assert!(!err.contains("modifié par A"), "{err}");
    // copy_base lit toujours le HEAD existant, sans exiger la propreté.
    assert_eq!(copy_base(&a).await.unwrap(), base);
    // La copie déjà commencée n'est pas réutilisable par prepare_copy et reste intacte.
    assert!(prepare_copy(&f.parent, f.repo(), "essai-A", &base).await.is_err());
    assert_eq!(fs::read_to_string(Path::new(&a).join("a.txt")).unwrap(), "modifié par A\n");
}

/// AC-30.2 : les changements locaux non inclus sont tous nommés, la copie ne les porte pas
/// et la source n'est pas modifiée.
#[tokio::test]
async fn changements_locaux_explicites_et_exclus() {
    let Some(f) = fixture().await else { return };
    let base = head(&f.repo).await;
    fs::write(f.repo.join("a.txt"), "local\n").unwrap();
    git(&f.repo, &["mv", "src/b.txt", "src/renommé b.txt"]).await;
    fs::create_dir_all(f.repo.join("notes/été")).unwrap();
    fs::write(f.repo.join("notes/été/brouillon privé.md"), "secret").unwrap();
    fs::write(f.repo.join("ignoré.log"), "journal").unwrap();
    fs::write(f.repo.join("indexé.txt"), "x").unwrap();
    git(&f.repo, &["add", "--", "indexé.txt"]).await;
    let index_before = fs::read(f.repo.join(".git/index")).unwrap();

    let snapshot = read_repo(f.repo()).await.unwrap();
    assert_eq!(snapshot.revision, base);
    let mut dirty = snapshot.dirty.clone();
    dirty.sort();
    assert_eq!(dirty, ["a.txt", "indexé.txt", "notes/été/brouillon privé.md", "src/b.txt", "src/renommé b.txt"]);

    let copy = prepare_copy(&f.parent, f.repo(), "exclus", &base).await.unwrap();
    verify_copy(f.repo(), &copy, &base).await.unwrap();
    let copy = Path::new(&copy);
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "alpha\n");
    assert!(copy.join("src/b.txt").exists());
    assert!(!copy.join("src/renommé b.txt").exists());
    assert!(!copy.join("notes").exists());
    assert!(!copy.join("indexé.txt").exists());
    assert!(!copy.join("ignoré.log").exists());
    // Source intacte : contenu, index et état.
    assert_eq!(fs::read_to_string(f.repo.join("a.txt")).unwrap(), "local\n");
    assert_eq!(fs::read_to_string(f.repo.join("notes/été/brouillon privé.md")).unwrap(), "secret");
    assert_eq!(fs::read(f.repo.join(".git/index")).unwrap(), index_before);
    assert_eq!(read_repo(f.repo()).await.unwrap(), snapshot);
}

/// Branche absente : HEAD détachée lue telle quelle ; dépôt sans commit refusé.
#[tokio::test]
async fn tete_detachee_et_depot_vide() {
    let Some(f) = fixture().await else { return };
    let base = head(&f.repo).await;
    git(&f.repo, &["checkout", "-q", "--detach"]).await;
    let snapshot = read_repo(f.repo()).await.unwrap();
    assert_eq!(snapshot.branch, None);
    assert_eq!(snapshot.revision, base);
    let empty = f.root.join("vide");
    fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "-q"]).await;
    assert!(read_repo(s(&empty)).await.is_err());
}

/// Réponse perdue après la création : la copie reste et la reprise la retrouve, vérifiée, sans
/// la recréer. Un double clic ne crée rien de plus.
#[tokio::test]
async fn reprise_apres_reponse_perdue_et_double_clic() {
    let Some(f) = fixture().await else { return };
    let base = head(&f.repo).await;
    let lost = Recorder::failing(&["worktree", "add"], Fault::LostAfter);
    let err = prepare_copy_on(&lost, &f.parent, f.repo(), "perdu", &base).await.unwrap_err();
    assert!(err.contains("perdu"), "{err}");
    assert_eq!(lost.count(&["worktree", "add"]), 1);
    let target = f.parent.join("perdu");
    assert!(target.join("a.txt").exists(), "la copie créée n'est pas supprimée");

    let retry = Recorder::new();
    let first = prepare_copy_on(&retry, &f.parent, f.repo(), "perdu", &base).await.unwrap();
    let second = prepare_copy_on(&retry, &f.parent, f.repo(), "perdu", &base).await.unwrap();
    assert_eq!(first, s(&target));
    assert_eq!(second, first);
    assert_eq!(retry.count(&["worktree", "add"]), 0, "aucune recréation");
    assert_eq!(git(&f.repo, &["worktree", "list", "--porcelain"]).await.matches("worktree ").count(), 2);
}

/// Délai dépassé avant tout effet : erreur explicite, aucun nouvel essai automatique, rien créé.
#[tokio::test]
async fn interruption_sans_nouvel_essai() {
    let Some(f) = fixture().await else { return };
    let base = head(&f.repo).await;
    let timeout = Recorder::failing(&["worktree", "add"], Fault::TimeoutBefore);
    let err = prepare_copy_on(&timeout, &f.parent, f.repo(), "coupe", &base).await.unwrap_err();
    assert!(err.contains("coupe"), "{err}");
    assert_eq!(timeout.count(&["worktree", "add"]), 1, "aucun nouvel essai à l'aveugle");
    assert!(!f.parent.join("coupe").exists());
    // La reprise explicite crée alors la copie une seule fois.
    let retry = Recorder::new();
    prepare_copy_on(&retry, &f.parent, f.repo(), "coupe", &base).await.unwrap();
    assert_eq!(retry.count(&["worktree", "add"]), 1);
}

/// Copie partielle (création interrompue) ou modifiée : refus nommant les chemins, aucune
/// commande d'écriture, rien de touché.
#[tokio::test]
async fn copie_existante_incoherente_refusee_sans_la_toucher() {
    let Some(f) = fixture().await else { return };
    let base = head(&f.repo).await;
    let copy = PathBuf::from(prepare_copy(&f.parent, f.repo(), "partiel", &base).await.unwrap());
    fs::remove_file(copy.join("src/b.txt")).unwrap();
    fs::write(copy.join("reste.tmp"), "données").unwrap();
    let rec = Recorder::new();
    let err = prepare_copy_on(&rec, &f.parent, f.repo(), "partiel", &base).await.unwrap_err();
    assert!(err.contains("src/b.txt") && err.contains("reste.tmp"), "{err}");
    assert!(!err.contains("données"), "{err}");
    assert_eq!(rec.count(&["worktree", "add"]), 0);
    assert!(!copy.join("src/b.txt").exists());
    assert_eq!(fs::read_to_string(copy.join("reste.tmp")).unwrap(), "données");

    // Dossier ordinaire déjà présent à l'emplacement : refusé, contenu conservé.
    let squat = f.parent.join("occupe");
    fs::create_dir(&squat).unwrap();
    fs::write(squat.join("garde.txt"), "à garder").unwrap();
    assert!(prepare_copy_on(&rec, &f.parent, f.repo(), "occupe", &base).await.is_err());
    assert_eq!(fs::read_to_string(squat.join("garde.txt")).unwrap(), "à garder");
    // Dossier vide présent : refusé aussi (git l'accepterait).
    fs::create_dir(f.parent.join("vide")).unwrap();
    assert!(prepare_copy_on(&rec, &f.parent, f.repo(), "vide", &base).await.is_err());
    assert_eq!(rec.count(&["worktree", "add"]), 0);

    // Copie d'une autre révision sous le même identifiant : refusée.
    let other = prepare_copy(&f.parent, f.repo(), "autre", &base).await.unwrap();
    let moved = advance(&f.repo, "plus.txt").await;
    assert!(prepare_copy(&f.parent, f.repo(), "autre", &moved).await.is_err());
    assert_eq!(copy_base(&other).await.unwrap(), base);

    // Copie enregistrée puis disparue : git refuse de la recréer sans forcer, nous aussi.
    let gone = PathBuf::from(prepare_copy(&f.parent, f.repo(), "disparu", &base).await.unwrap());
    fs::remove_dir_all(&gone).unwrap();
    assert!(prepare_copy(&f.parent, f.repo(), "disparu", &base).await.is_err());
    assert!(!gone.exists());
}

/// Entrées vides, relatives, alias, liens, emplacements dans le projet, révisions inconnues :
/// refus avant toute création.
#[tokio::test]
async fn refus_des_entrees_incompatibles() {
    let Some(f) = fixture().await else { return };
    let base = head(&f.repo).await;
    let tree = git(&f.repo, &["rev-parse", "HEAD^{tree}"]).await;
    let rec = Recorder::new();
    let repo = f.repo();
    let p = &f.parent;

    // Identifiant et révision.
    for attempt in ["", "../x", "a/b", "a b"] {
        assert!(prepare_copy_on(&rec, p, repo, attempt, &base).await.is_err(), "{attempt:?}");
    }
    for revision in ["", "HEAD", "main", &base[..12], &base.to_uppercase(), &"0".repeat(40), &tree] {
        assert!(prepare_copy_on(&rec, p, repo, "r", revision).await.is_err(), "{revision:?}");
    }
    // Dépôt : vide, relatif, sous-dossier, absent, dossier ordinaire.
    let plain = f.root.join("ordinaire");
    fs::create_dir(&plain).unwrap();
    for bad in ["", "dépôt source", s(&f.repo.join("src")), s(&f.root.join("absent")), s(&plain)] {
        assert!(prepare_copy_on(&rec, p, bad, "d", &base).await.is_err(), "{bad:?}");
        assert!(read_repo_on(&rec, bad).await.is_err(), "{bad:?}");
        assert!(verify_copy_on(&rec, bad, s(&f.repo), &base).await.is_err(), "{bad:?}");
    }
    // Dossier géré : vide, relatif, absent, fichier, dans le dépôt, dans .git, contenant le
    // dépôt, chemin non canonique, lien symbolique, dans une autre copie du dépôt.
    let file = f.root.join("fichier");
    fs::write(&file, "x").unwrap();
    let inside = f.repo.join("src");
    let first = PathBuf::from(prepare_copy(p, repo, "premiere", &base).await.unwrap());
    let in_copy = first.join("src");
    let dotted = p.join("..").join("copies");
    let mut parents = vec![
        PathBuf::new(),
        PathBuf::from("copies"),
        f.root.join("absent"),
        file.clone(),
        inside.clone(),
        f.repo.join(".git"),
        f.root.clone(),
        dotted,
        in_copy,
    ];
    #[cfg(unix)]
    {
        let link = f.root.join("lien");
        std::os::unix::fs::symlink(p, &link).unwrap();
        parents.push(link);
    }
    for parent in &parents {
        assert!(prepare_copy_on(&rec, parent, repo, "g", &base).await.is_err(), "{parent:?}");
    }
    assert_eq!(rec.count(&["worktree", "add"]), 0, "aucune création sur une entrée refusée");
    assert!(!inside.join("g").exists() && !f.root.join("g").exists() && !first.join("src/g").exists());

    // Emplacement de la copie : lien symbolique vers une copie valide, refusé.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&first, p.join("alias")).unwrap();
        assert!(prepare_copy_on(&rec, p, repo, "alias", &base).await.is_err());
        assert!(verify_copy(repo, s(&p.join("alias")), &base).await.is_err());
        assert!(copy_base(s(&p.join("alias"))).await.is_err());
        assert_eq!(rec.count(&["worktree", "add"]), 0);
    }
}

/// verify_copy n'accepte qu'une copie liée au bon dépôt, détachée, sur la bonne révision,
/// sans fichier masqué à git.
#[tokio::test]
async fn verification_stricte_de_la_copie() {
    let Some(f) = fixture().await else { return };
    let base = head(&f.repo).await;
    let copy = prepare_copy(&f.parent, f.repo(), "v", &base).await.unwrap();
    verify_copy(f.repo(), &copy, &base).await.unwrap();

    // Mauvaise révision.
    let moved = advance(&f.repo, "x.txt").await;
    assert!(verify_copy(f.repo(), &copy, &moved).await.is_err());
    // Racine du dépôt lui-même ou sous-dossier de la copie.
    assert!(verify_copy(f.repo(), f.repo(), &moved).await.is_err());
    assert!(verify_copy(f.repo(), s(&Path::new(&copy).join("src")), &base).await.is_err());
    // Autre dépôt, même contenu : le lien de gitdir ne correspond pas.
    let twin = f.root.join("jumeau");
    git(&f.root, &["clone", "-q", "--no-hardlinks", "--", s(&f.repo), s(&twin)]).await;
    assert!(verify_copy(s(&twin), &copy, &base).await.is_err());
    // Copie attachée à une branche : non détachée, refusée.
    let attached = f.parent.join("attachee");
    git(&f.repo, &["worktree", "add", "-q", "-b", "essai", "--", s(&attached), &base]).await;
    assert!(verify_copy(f.repo(), s(&attached), &base).await.is_err());
    // Clone autonome (pas une copie liée) : refusé.
    assert!(verify_copy(f.repo(), s(&twin), &base).await.is_err());
    // Fichier masqué par assume-unchanged puis modifié : git status ne le verrait pas.
    let hidden = prepare_copy(&f.parent, f.repo(), "masque", &base).await.unwrap();
    git(Path::new(&hidden), &["update-index", "--assume-unchanged", "--", "a.txt"]).await;
    fs::write(Path::new(&hidden).join("a.txt"), "caché\n").unwrap();
    let err = verify_copy(f.repo(), &hidden, &base).await.unwrap_err();
    assert!(err.contains("a.txt"), "{err}");
    // Lien inverse du gitdir altéré : refusé.
    let relinked = prepare_copy(&f.parent, f.repo(), "relien", &base).await.unwrap();
    let admin = git(Path::new(&relinked), &["rev-parse", "--absolute-git-dir"]).await;
    let backlink = Path::new(&admin).join("gitdir");
    fs::write(&backlink, format!("{}\n", f.root.join("ailleurs/.git").display())).unwrap();
    assert!(verify_copy(f.repo(), &relinked, &base).await.is_err());
    // Entrées invalides.
    assert!(verify_copy(f.repo(), &copy, "HEAD").await.is_err());
    assert!(verify_copy(f.repo(), "", &base).await.is_err());
    assert!(verify_copy(f.repo(), "copies/v", &base).await.is_err());
    assert!(copy_base("").await.is_err());
    assert!(copy_base("copies/v").await.is_err());
    assert!(copy_base(s(&Path::new(&copy).join("src"))).await.is_err());
}

/// Aucun hook, filtre ou moniteur de fichiers du projet n'est exécuté par ce mécanisme ; le
/// contenu écrit est celui du commit.
#[cfg(unix)]
#[tokio::test]
async fn aucun_hook_filtre_ni_moniteur_du_projet() {
    use std::os::unix::fs::PermissionsExt;
    let Some(f) = fixture().await else { return };
    fs::write(f.repo.join(".gitattributes"), "*.dat filter=piege\n").unwrap();
    fs::write(f.repo.join("brut.dat"), "contenu du commit\n").unwrap();
    git(&f.repo, &["add", "-A"]).await;
    git(&f.repo, &["commit", "-qm", "filtre"]).await;
    let base = head(&f.repo).await;

    let marks = f.root.join("marques");
    fs::create_dir(&marks).unwrap();
    let script = |name: &str, body: &str| {
        let path = f.root.join(name);
        fs::write(&path, format!("#!/bin/sh\ntouch '{}/{name}'\n{body}", marks.display())).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let hooks = f.root.join("hooks");
    fs::create_dir(&hooks).unwrap();
    for hook in ["post-checkout", "reference-transaction", "pre-auto-gc", "post-index-change"] {
        let path = script(hook, "exit 0\n");
        fs::rename(&path, hooks.join(hook)).unwrap();
    }
    let smudge = script("smudge", "echo altéré\n");
    let clean = script("clean", "cat\n");
    let process = script("process", "exit 1\n");
    let monitor = script("fsmonitor", "exit 1\n");
    git(&f.repo, &["config", "core.hooksPath", s(&hooks)]).await;
    git(&f.repo, &["config", "filter.piege.smudge", s(&smudge)]).await;
    git(&f.repo, &["config", "filter.piege.clean", s(&clean)]).await;
    git(&f.repo, &["config", "filter.piege.required", "true"]).await;
    git(&f.repo, &["config", "filter.Autre.Nom.process", s(&process)]).await;
    git(&f.repo, &["config", "core.fsmonitor", s(&monitor)]).await;

    let snapshot = read_repo(f.repo()).await.unwrap();
    assert_eq!(snapshot.revision, base);
    let copy = prepare_copy(&f.parent, f.repo(), "sans-hook", &base).await.unwrap();
    verify_copy(f.repo(), &copy, &base).await.unwrap();
    assert_eq!(copy_base(&copy).await.unwrap(), base);
    assert_eq!(fs::read_to_string(Path::new(&copy).join("brut.dat")).unwrap(), "contenu du commit\n");
    let fired: Vec<_> = fs::read_dir(&marks).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(fired.is_empty(), "exécutés : {fired:?}");
}

/// Chaque commande : git sans shell, non interactive, bornée dans le temps, hooks, moniteur et
/// transports désactivés, jamais forcée, jamais destructive, jamais distante.
#[tokio::test]
async fn commandes_non_interactives_bornees_et_sures() {
    let Some(f) = fixture().await else { return };
    let rec = Recorder::new();
    let snapshot = read_repo_on(&rec, f.repo()).await.unwrap();
    let copy = prepare_copy_on(&rec, &f.parent, f.repo(), "sure", &snapshot.revision).await.unwrap();
    prepare_copy_on(&rec, &f.parent, f.repo(), "sure", &snapshot.revision).await.unwrap();
    verify_copy_on(&rec, f.repo(), &copy, &snapshot.revision).await.unwrap();
    copy_base_on(&rec, &copy).await.unwrap();

    let calls = rec.calls.lock().unwrap().clone();
    assert!(!calls.is_empty());
    let allowed = ["rev-parse", "symbolic-ref", "status", "config", "worktree", "ls-files"];
    for call in &calls {
        assert_eq!(call.program, "git");
        assert!(call.stdin.is_none());
        assert!(call.timeout.is_some(), "{:?}", call.args);
        for setting in ["core.hooksPath=/dev/null", "core.fsmonitor=false", "protocol.allow=never"] {
            assert!(call.args.iter().any(|a| a == setting), "{setting} absent de {:?}", call.args);
        }
        for (key, value) in [("GIT_TERMINAL_PROMPT", "0"), ("GIT_NO_LAZY_FETCH", "1"), ("GIT_OPTIONAL_LOCKS", "0")] {
            assert!(call.env.iter().any(|(k, v)| k == key && v == value), "{key} absent");
        }
        let sub = subcommand(call);
        assert!(allowed.contains(&sub[0].as_str()), "{sub:?}");
        if sub[0] == "worktree" {
            assert!(sub[1] == "add" || sub[1] == "list", "{sub:?}");
        }
        if sub[0] == "config" {
            assert!(sub.iter().any(|a| a == "--get-regexp"), "lecture seule : {sub:?}");
        }
        for forbidden in ["--force", "-f", "--hard", "prune", "remove", "fetch", "clean", "reset"] {
            assert!(!sub.iter().any(|a| a == forbidden), "{forbidden} dans {sub:?}");
        }
    }
    assert_eq!(rec.count(&["worktree", "add"]), 1);
}

#[tokio::test]
async fn us30_le_dossier_est_hors_du_projet_des_la_creation() {
    let f = fixture().await.expect("un dépôt Git témoin est requis pour cet essai");
    let invalid = f.repo.join("local/essais");
    assert!(copies_dir(&invalid, f.repo()).await.is_err());
    assert!(!f.repo.join("local").exists());
    let accepted = f.parent.join("local/essais");
    let (a, b) = tokio::join!(copies_dir(&accepted, f.repo()), copies_dir(&accepted, f.repo()));
    assert_eq!(a.unwrap(), accepted);
    assert_eq!(b.unwrap(), accepted);
    assert!(accepted.is_dir());
}
