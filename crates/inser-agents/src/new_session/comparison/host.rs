//! US30 · T152 · Contrat demandé à l'hôte pour un départ comparable.
//!
//! Chaque tentative a sa copie Git sur la révision choisie, contrôlée avant son
//! admission. Le Kernel local traite le dossier comme un dossier existant.
//! Ce démarrage impose une seconde vérification de la copie juste avant l’appel.
//! Un autre hôte garde le refus explicite. Le double reste réservé au simulateur.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::path::PathBuf;
use std::sync::Arc;
use inser_core::git::trial;
use crate::store::AgentsStore;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::{App, Global};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{CopyProof, Guarantee, RepoState};
use crate::catalog::folder_key;
use crate::harness::harness_client;

pub type HostFuture<T> = LocalBoxFuture<'static, Result<T, String>>;

/// Une copie demandée pour une tentative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRequest {
    pub group_id: String,
    pub attempt_id: String,
    pub repo: String,
    pub revision: String,
}

/// Ce qu'Inser exige de l'hôte pour comparer des essais.
pub trait ComparisonHost {
    fn guarantee(&self) -> Guarantee;
    /// Révision, branche et changements non inclus du projet.
    fn read_repo(&self, repo: &str) -> HostFuture<RepoState>;
    /// Crée (ou retrouve, même `attempt_id`) la copie sur `revision`, prouvée avant admission.
    fn prepare_copy(&self, request: CopyRequest) -> HostFuture<CopyProof>;
    /// La révision de départ relue sur une copie existante ; `None` : copie inconnue.
    fn copy_base(&self, root: &str) -> HostFuture<Option<String>>;

    fn verify(&self, _: &str, copy: &CopyProof) -> HostFuture<()> {
        let read = self.copy_base(&copy.root);
        let expected = copy.head.clone();
        async move {
            if read.await?.as_deref() != Some(&expected) {
                return Err(tr("The trial folder changed before launch.", "La copie de l’essai a changé avant son lancement.").into());
            }
            Ok(())
        }.boxed_local()
    }
}

fn kernel_refusal() -> String {
    tr(
        "This harness can't prove a common starting commit before each trial starts: its start request carries no Git revision. Comparison launch is unavailable and nothing was started.",
        "Ce harness ne peut pas prouver un commit de départ commun avant le démarrage de chaque essai : sa demande de démarrage ne porte aucune révision Git. Le lancement comparé est indisponible et rien n’a démarré.",
    )
    .into()
}

/// Faute de garantie sur les dossiers, refuser sans toucher au dépôt.
pub struct KernelHost;

impl ComparisonHost for KernelHost {
    fn guarantee(&self) -> Guarantee {
        Guarantee::Absent(kernel_refusal())
    }
    fn read_repo(&self, _: &str) -> HostFuture<RepoState> {
        futures::future::ready(Err(kernel_refusal())).boxed_local()
    }
    fn prepare_copy(&self, _: CopyRequest) -> HostFuture<CopyProof> {
        futures::future::ready(Err(kernel_refusal())).boxed_local()
    }
    fn copy_base(&self, _: &str) -> HostFuture<Option<String>> {
        futures::future::ready(Err(kernel_refusal())).boxed_local()
    }
}

/// Une copie liée par Git, créée sur le poste, en dehors du dépôt et du profil du Kernel.
struct LocalCopies {
    core: Arc<inser_core::Core>,
    dir: PathBuf,
}

impl LocalCopies {
    fn run<T: Send + 'static>(&self, f: impl std::future::Future<Output = Result<T, String>> + Send + 'static) -> HostFuture<T> {
        let core = self.core.clone();
        async move { core.runtime().spawn(f).await.map_err(|e| e.to_string())? }.boxed_local()
    }
}

impl ComparisonHost for LocalCopies {
    fn guarantee(&self) -> Guarantee {
        Guarantee::BeforeAdmission
    }

    fn read_repo(&self, repo: &str) -> HostFuture<RepoState> {
        let repo = repo.to_owned();
        self.run(async move {
            let state = trial::read_repo(&repo).await?;
            Ok(RepoState { revision: Some(state.revision), branch: state.branch, dirty: state.dirty })
        })
    }

    fn prepare_copy(&self, request: CopyRequest) -> HostFuture<CopyProof> {
        let dir = self.dir.clone();
        self.run(async move {
            let parent = trial::copies_dir(&dir, &request.repo).await?;
            let root = trial::prepare_copy(&parent, &request.repo, &request.attempt_id, &request.revision).await?;
            Ok(CopyProof { root, head: request.revision, verified_before_admission: true })
        })
    }

    fn copy_base(&self, root: &str) -> HostFuture<Option<String>> {
        let root = root.to_owned();
        self.run(async move { trial::copy_base(&root).await.map(Some) })
    }

    fn verify(&self, repo: &str, copy: &CopyProof) -> HostFuture<()> {
        let repo = repo.to_owned();
        let copy = copy.clone();
        self.run(async move { trial::verify_copy(&repo, &copy.root, &copy.head).await })
    }
}

/// Comment le double crée ses copies (pour exercer les refus).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMode {
    /// Sur la révision demandée, prouvée avant admission : le contrat exigé.
    Conditional,
    /// Sur la tête courante de la branche, quelle que soit la révision demandée.
    FromBranch,
    /// Sur la révision demandée, mais vérifiée seulement après le départ.
    CheckedAfterStart,
}

#[derive(Debug, Clone)]
struct Repo {
    head: String,
    branch: Option<String>,
    dirty: Vec<String>,
    commits: Vec<String>,
}

#[derive(Debug)]
struct State {
    root: String,
    mode: CopyMode,
    repos: HashMap<String, Repo>,
    /// Par tentative : racine et révision de départ.
    copies: BTreeMap<String, (String, String)>,
    copy_calls: usize,
    /// Après la n-ième copie créée, la branche de ce dépôt avance.
    move_after: Option<(usize, String, String)>,
    fail_next: Vec<String>,
    unreadable: Option<String>,
}

/// Le double du contrat : en mémoire, sans fichier ni réseau.
#[derive(Clone)]
pub struct DoubleHost(Rc<RefCell<State>>);

impl DoubleHost {
    /// Les copies sont nommées sous `root` (un chemin synthétique, jamais créé).
    pub fn new(root: &str) -> Self {
        Self(Rc::new(RefCell::new(State {
            root: root.trim_end_matches('/').to_string(),
            mode: CopyMode::Conditional,
            repos: HashMap::new(),
            copies: BTreeMap::new(),
            copy_calls: 0,
            move_after: None,
            fail_next: Vec::new(),
            unreadable: None,
        })))
    }

    pub fn add_repo(&self, repo: &str, head: &str, branch: Option<&str>, dirty: &[&str]) {
        self.0.borrow_mut().repos.insert(
            folder_key(repo),
            Repo { head: head.into(), branch: branch.map(Into::into), dirty: dirty.iter().map(|d| d.to_string()).collect(), commits: vec![head.into()] },
        );
    }

    /// La branche avance : l'ancien commit reste connu.
    pub fn move_head(&self, repo: &str, head: &str) {
        if let Some(r) = self.0.borrow_mut().repos.get_mut(&folder_key(repo)) {
            r.head = head.into();
            r.commits.push(head.into());
        }
    }

    pub fn set_dirty(&self, repo: &str, dirty: &[&str]) {
        if let Some(r) = self.0.borrow_mut().repos.get_mut(&folder_key(repo)) {
            r.dirty = dirty.iter().map(|d| d.to_string()).collect();
        }
    }

    /// Après `copies` copies créées, la branche de `repo` avance sur `head`.
    pub fn move_head_after(&self, copies: usize, repo: &str, head: &str) {
        self.0.borrow_mut().move_after = Some((copies, repo.into(), head.into()));
    }

    pub fn set_mode(&self, mode: CopyMode) {
        self.0.borrow_mut().mode = mode;
    }

    /// La prochaine demande de copie échoue avec `error`.
    pub fn fail_next_copy(&self, error: &str) {
        self.0.borrow_mut().fail_next.push(error.into());
    }

    /// Les relectures de copie échouent (`None` : rétablies).
    pub fn set_unreadable(&self, error: Option<&str>) {
        self.0.borrow_mut().unreadable = error.map(Into::into);
    }

    /// Copies créées : tentative, racine, révision de départ.
    pub fn copies(&self) -> Vec<(String, String, String)> {
        self.0.borrow().copies.iter().map(|(a, (root, base))| (a.clone(), root.clone(), base.clone())).collect()
    }

    /// Demandes de copie reçues, y compris répétées.
    pub fn copy_calls(&self) -> usize {
        self.0.borrow().copy_calls
    }

    fn copy(&self, request: &CopyRequest) -> Result<CopyProof, String> {
        let mut s = self.0.borrow_mut();
        s.copy_calls += 1;
        if !s.fail_next.is_empty() {
            return Err(s.fail_next.remove(0));
        }
        let verified = s.mode != CopyMode::CheckedAfterStart;
        if let Some((root, base)) = s.copies.get(&request.attempt_id) {
            return Ok(CopyProof { root: root.clone(), head: base.clone(), verified_before_admission: verified });
        }
        let repo = s.repos.get(&folder_key(&request.repo)).cloned().ok_or_else(|| {
            tr_format!("Unknown project: {}", "Projet inconnu : {}", request.repo)
        })?;
        let base = match s.mode {
            CopyMode::FromBranch => repo.head.clone(),
            CopyMode::Conditional | CopyMode::CheckedAfterStart if repo.commits.contains(&request.revision) => request.revision.clone(),
            _ => {
                return Err(tr_format!("Revision {} isn't in this project.", "La révision {} n’existe pas dans ce projet.", request.revision));
            }
        };
        let root = format!("{}/{}/{}", s.root, request.group_id, request.attempt_id);
        s.copies.insert(request.attempt_id.clone(), (root.clone(), base.clone()));
        let made = s.copies.len();
        if let Some((n, repo, head)) = s.move_after.clone()
            && made == n
            && let Some(r) = s.repos.get_mut(&folder_key(&repo))
        {
            r.head = head.clone();
            r.commits.push(head);
        }
        Ok(CopyProof { root, head: base, verified_before_admission: verified })
    }
}

impl ComparisonHost for DoubleHost {
    fn guarantee(&self) -> Guarantee {
        Guarantee::BeforeAdmission
    }

    fn read_repo(&self, repo: &str) -> HostFuture<RepoState> {
        let s = self.0.borrow();
        let state = s
            .repos
            .get(&folder_key(repo))
            .map(|r| RepoState { revision: Some(r.head.clone()), branch: r.branch.clone(), dirty: r.dirty.clone() })
            .ok_or_else(|| tr_format!("Unknown project: {repo}", "Projet inconnu : {repo}"));
        futures::future::ready(state).boxed_local()
    }

    fn prepare_copy(&self, request: CopyRequest) -> HostFuture<CopyProof> {
        futures::future::ready(self.copy(&request)).boxed_local()
    }

    fn copy_base(&self, root: &str) -> HostFuture<Option<String>> {
        let s = self.0.borrow();
        let out = match &s.unreadable {
            Some(e) => Err(e.clone()),
            None => Ok(s.copies.values().find(|(r, _)| folder_key(r) == folder_key(root)).map(|(_, base)| base.clone())),
        };
        futures::future::ready(out).boxed_local()
    }
}

/// Le déclencheur de la fixture : `INSER_COMPARISON_DOUBLE=fixture`, sur harness simulé, dans
/// une application compilée avec `--features automation` (raccord du coordinateur).
pub const DOUBLE_TRIGGER: &str = "INSER_COMPARISON_DOUBLE";
pub const DOUBLE_TRIGGER_VALUE: &str = "fixture";

struct Installed(Rc<DoubleHost>);
impl Global for Installed {}

/// Installe le double ; refusé hors du harness simulé ou sans le déclencheur `trigger`
/// (la valeur lue dans [`DOUBLE_TRIGGER`] par la fixture, ou donnée par un test).
pub fn install_double(cx: &mut App, double: DoubleHost, trigger: Option<&str>) -> Result<(), String> {
    if harness_client(cx).mock().is_none() {
        return Err(tr(
            "The comparison double only runs on the simulated harness.",
            "Le double de comparaison ne fonctionne qu’avec le harness simulé.",
        )
        .into());
    }
    if trigger != Some(DOUBLE_TRIGGER_VALUE) {
        return Err(tr_format!(
            "Set {DOUBLE_TRIGGER}={DOUBLE_TRIGGER_VALUE} to use the comparison double.",
            "Définis {DOUBLE_TRIGGER}={DOUBLE_TRIGGER_VALUE} pour utiliser le double de comparaison."
        ));
    }
    cx.set_global(Installed(Rc::new(double)));
    Ok(())
}

/// L'hôte de comparaison en service : le double seulement s'il est installé et que le harness
/// est toujours simulé ; sinon l'hôte réel, qui refuse.
pub fn comparison_host(store: &AgentsStore, cx: &mut App) -> Rc<dyn ComparisonHost> {
    if double_installed(cx) {
        return cx.global::<Installed>().0.clone();
    }
    if local_offered(store, cx)
        && let Some(local) = inser_ui::core::paths().local_data_dir
    {
        let dir = local.join("comparison").join(store.draft_profile());
        return Rc::new(LocalCopies { core: inser_ui::core::CoreHandle::get(cx), dir });
    }
    Rc::new(KernelHost)
}

pub fn local_offered(store: &AgentsStore, cx: &App) -> bool {
    AgentsStore::is_real_harness(cx)
        && store.local_trial_contract()
        && cx.try_global::<inser_ui::core::CoreHandle>().is_some()
        && inser_ui::core::paths().local_data_dir.is_some_and(|p| p.is_absolute())
}

/// Tests US32 : retire le double pour retrouver l'hôte réel sur un groupe déjà lancé.
#[cfg(test)]
pub fn uninstall_double(cx: &mut App) {
    if cx.try_global::<Installed>().is_some() {
        cx.remove_global::<Installed>();
    }
}

/// Le double est en service (l'entrée de l'écran est alors proposée).
pub fn double_installed(cx: &mut App) -> bool {
    cx.try_global::<Installed>().is_some() && harness_client(cx).mock().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run<T>(f: HostFuture<T>) -> Result<T, String> {
        futures::executor::block_on(f)
    }

    fn request(attempt: &str, revision: &str) -> CopyRequest {
        CopyRequest { group_id: "cmp-d".into(), attempt_id: attempt.into(), repo: "/synth/p".into(), revision: revision.into() }
    }

    #[test]
    fn us30_hote_reel_refuse_sans_rien_appeler() {
        let host = KernelHost;
        let Guarantee::Absent(why) = host.guarantee() else { panic!("aucune garantie connue") };
        assert!(why.contains("no Git revision") || why.contains("aucune révision Git"));
        assert!(run(host.read_repo("/synth/p")).is_err());
        assert!(run(host.prepare_copy(request("a", "c0ffee1"))).is_err());
    }

    #[test]
    fn us30_double_copie_sur_la_revision_meme_si_la_branche_avance() {
        let d = DoubleHost::new("/synth/copies/");
        d.add_repo("/synth/p", "c0ffee1", Some("main"), &["notes.txt"]);
        assert_eq!(run(d.read_repo("/synth/p")).unwrap().dirty, ["notes.txt"]);
        d.move_head_after(1, "/synth/p", "beef002");
        let a = run(d.prepare_copy(request("a", "c0ffee1"))).unwrap();
        assert_eq!(run(d.read_repo("/synth/p")).unwrap().revision.as_deref(), Some("beef002"));
        let b = run(d.prepare_copy(request("b", "c0ffee1"))).unwrap();
        assert_eq!((a.head.as_str(), b.head.as_str()), ("c0ffee1", "c0ffee1"));
        assert_ne!(a.root, b.root);
        // Même tentative : la même copie, pas une seconde.
        assert_eq!(run(d.prepare_copy(request("a", "c0ffee1"))).unwrap(), a);
        assert_eq!((d.copies().len(), d.copy_calls()), (2, 3));
        assert_eq!(run(d.copy_base(&b.root)).unwrap().as_deref(), Some("c0ffee1"));
        assert!(run(d.prepare_copy(request("c", "inconnue"))).is_err());

        d.set_mode(CopyMode::FromBranch);
        assert_eq!(run(d.prepare_copy(request("c", "c0ffee1"))).unwrap().head, "beef002");
        d.set_mode(CopyMode::CheckedAfterStart);
        assert!(!run(d.prepare_copy(request("e", "c0ffee1"))).unwrap().verified_before_admission);
    }
}
