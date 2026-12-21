//! US32 · T160 : le contrat qu'Inser exige de l'hôte pour appliquer un essai comparé.
//!
//! Appliquer le favori n'a de sens que si l'hôte garantit d'écrire **ce** diff relu (version du
//! point de sauvegarde de la copie) dans **ce** projet relu (empreinte de la cible), une seule
//! fois par clé (`apply_id`), et sait rendre le reçu de cette clé après une réponse perdue.
//!
//! Le Kernel de référence (0.6.1 et 0.6.8) ne l'offre pas : `harness_apply_changes` prend
//! `{taskId}` seulement, et refuse une session travaillée dans son dossier (`inPlace`, cas de
//! chaque essai d'US30). Il ne connaît ni le projet relu, ni la version, ni une clé
//! d'idempotence. [`KernelApply`] bloque donc avant tout appel et la vue propose le diff.
//! Aucun `git apply` local ne le remplace.
//!
//! [`DoubleApply`] est le double explicite du contrat, en mémoire, réservé au harness simulé :
//! application conditionnelle, idempotente, refus et réponses perdues avant ou après l'effet.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;

use futures::FutureExt as _;
use gpui_kit::{App, Global};
use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::catalog::folder_key;
use crate::compose::excerpts::digest;
use crate::harness::harness_client;
use crate::new_session::comparison::host::{ComparisonHost, HostFuture, comparison_host, double_installed};
use crate::review::missions::choice::{ApplyReceipt, TargetState};
use crate::store::AgentsStore;

/// Ce que l'hôte garantit pour l'application d'un essai.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyGuarantee {
    /// Écriture conditionnée par la version du diff et l'empreinte du projet, idempotente par
    /// clé, reçu relisible.
    Conditional,
    /// Aucune garantie : rien n'est envoyé, la raison est montrée avec l'accès au diff.
    Absent(String),
}

/// Une application demandée, telle qu'elle a été relue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyRequest {
    pub apply_id: String,
    pub group_id: String,
    pub attempt_id: String,
    pub task_id: String,
    pub copy_root: String,
    pub diff_version: String,
    pub files: Vec<String>,
    /// L'état du projet relu : l'hôte refuse s'il a changé.
    pub target: TargetState,
}

/// Le contrat d'application d'un essai comparé.
pub trait ApplyHost {
    fn guarantee(&self) -> ApplyGuarantee;
    /// L'état du projet cible : révision, fichiers non commités, empreinte de leur contenu.
    fn read_target(&self, repo: &str) -> HostFuture<TargetState>;
    /// Écrit le diff relu si version et cible n'ont pas changé ; la même clé rend le même reçu
    /// sans réécrire.
    fn apply(&self, request: ApplyRequest) -> HostFuture<ApplyReceipt>;
    /// Le reçu d'une clé ; `None` : l'hôte ne l'a jamais appliquée.
    fn receipt(&self, apply_id: &str) -> HostFuture<Option<ApplyReceipt>>;
}

/// Pourquoi le Kernel de référence ne peut pas appliquer un essai comparé.
pub fn kernel_apply_refusal() -> String {
    tr(
        "This harness can’t apply a trial to the project you reviewed: its apply request only names the session, it refuses a session that works in its own copy, and it doesn’t check the reviewed version or the project. Nothing was written and every trial stays as it is. Open the diff to bring the changes over yourself.",
        "Ce harness ne peut pas appliquer un essai au projet relu : sa demande d’application ne nomme que la session, refuse une session qui travaille dans sa propre copie et ne vérifie ni la version relue ni le projet. Rien n’a été écrit et chaque essai reste tel quel. Ouvre le diff pour reporter les changements toi-même.",
    )
    .into()
}

fn not_called<T: 'static>() -> HostFuture<T> {
    futures::future::ready(Err(kernel_apply_refusal())).boxed_local()
}

/// L'hôte réel : aucune garantie, aucun appel d'écriture. Le projet se relit seulement par
/// l'hôte de comparaison d'US30 (lecture Git locale, ou refus).
pub struct KernelApply {
    reader: Rc<dyn ComparisonHost>,
}

impl KernelApply {
    pub fn new(reader: Rc<dyn ComparisonHost>) -> Self {
        Self { reader }
    }
}

fn target_of(repo: &str, read: HostFuture<crate::new_session::comparison::RepoState>) -> HostFuture<TargetState> {
    let repo = repo.to_string();
    async move {
        let state = read.await?;
        let dirty: Vec<&str> = state.dirty.iter().map(String::as_str).collect();
        Ok(TargetState::new(&repo, state.revision.as_deref(), &dirty, None))
    }
    .boxed_local()
}

impl ApplyHost for KernelApply {
    fn guarantee(&self) -> ApplyGuarantee {
        ApplyGuarantee::Absent(kernel_apply_refusal())
    }
    fn read_target(&self, repo: &str) -> HostFuture<TargetState> {
        target_of(repo, self.reader.read_repo(repo))
    }
    fn apply(&self, _: ApplyRequest) -> HostFuture<ApplyReceipt> {
        not_called()
    }
    fn receipt(&self, _: &str) -> HostFuture<Option<ApplyReceipt>> {
        not_called()
    }
}

/// Ce que le double fera au prochain appel d'application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Refus net, sans effet.
    Refuse(String),
    /// Réponse perdue avant l'effet : rien n'est écrit.
    LoseBeforeEffect,
    /// Réponse perdue après l'effet : écrit, reçu gardé, l'appelant ne le sait pas.
    LoseAfterEffect,
}

#[derive(Debug, Clone)]
struct Target {
    repo: String,
    revision: String,
    /// Fichiers non commités : chemin → contenu (identifiant synthétique).
    files: BTreeMap<String, String>,
}

impl Target {
    fn state(&self) -> TargetState {
        let dirty: Vec<&str> = self.files.keys().map(String::as_str).collect();
        let content: Vec<String> = self.files.iter().map(|(p, c)| format!("{p}={c}")).collect();
        TargetState::new(&self.repo, Some(&self.revision), &dirty, Some(&digest(&content.join("\n"))))
    }
}

#[derive(Default)]
struct State {
    targets: HashMap<String, Target>,
    /// Version actuelle de chaque copie, si le double doit la vérifier.
    copies: HashMap<String, String>,
    receipts: BTreeMap<String, ApplyReceipt>,
    /// Écritures réelles : clé, tentative, fichiers.
    effects: Vec<(String, String, Vec<String>)>,
    calls: usize,
    receipt_calls: usize,
    faults: VecDeque<Fault>,
    receipts_unreadable: Option<String>,
    /// Une lecture du projet suspendue : la prochaine lecture applique ce changement après coup.
    touch_on_read: Option<(String, String, String)>,
}

/// Le double du contrat d'application, en mémoire, sans fichier ni réseau.
#[derive(Clone)]
pub struct DoubleApply {
    state: Rc<RefCell<State>>,
    /// Pour un projet inconnu, l'état de départ est lu chez l'hôte de comparaison (fixture).
    seed: Option<Rc<dyn ComparisonHost>>,
}

/// La réponse perdue, au format du client (`did not respond to`).
pub const LOST: &str = "harness did not respond to the trial application in 30 s";

impl Default for DoubleApply {
    fn default() -> Self {
        Self::new()
    }
}

impl DoubleApply {
    pub fn new() -> Self {
        Self { state: Rc::default(), seed: None }
    }

    /// Les projets inconnus partent de l'état lu par `seed` (la fixture d'US30).
    pub fn seeded(seed: Rc<dyn ComparisonHost>) -> Self {
        Self { state: Rc::default(), seed: Some(seed) }
    }

    pub fn add_target(&self, repo: &str, revision: &str, dirty: &[(&str, &str)]) {
        let files = dirty.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect();
        self.state.borrow_mut().targets.insert(folder_key(repo), Target { repo: repo.into(), revision: revision.into(), files });
    }

    /// L'utilisateur modifie un fichier du projet.
    pub fn touch(&self, repo: &str, path: &str, content: &str) {
        if let Some(t) = self.state.borrow_mut().targets.get_mut(&folder_key(repo)) {
            t.files.insert(path.into(), content.into());
        }
    }

    /// Le projet change pendant la prochaine lecture (la réponse arrive après la modification).
    pub fn touch_during_next_read(&self, repo: &str, path: &str, content: &str) {
        self.state.borrow_mut().touch_on_read = Some((repo.into(), path.into(), content.into()));
    }

    pub fn move_target(&self, repo: &str, revision: &str) {
        if let Some(t) = self.state.borrow_mut().targets.get_mut(&folder_key(repo)) {
            t.revision = revision.into();
        }
    }

    /// La version de la copie vue par l'hôte au moment de l'écriture.
    pub fn set_copy_version(&self, root: &str, version: &str) {
        self.state.borrow_mut().copies.insert(folder_key(root), version.into());
    }

    pub fn fail_next(&self, fault: Fault) {
        self.state.borrow_mut().faults.push_back(fault);
    }

    pub fn set_receipts_unreadable(&self, error: Option<&str>) {
        self.state.borrow_mut().receipts_unreadable = error.map(Into::into);
    }

    /// Les fichiers non commités du projet : chemin → contenu.
    pub fn target_files(&self, repo: &str) -> BTreeMap<String, String> {
        self.state.borrow().targets.get(&folder_key(repo)).map(|t| t.files.clone()).unwrap_or_default()
    }

    /// Écritures réellement faites (une par clé au plus).
    pub fn effects(&self) -> Vec<(String, String, Vec<String>)> {
        self.state.borrow().effects.clone()
    }

    /// Demandes d'application reçues, répétitions comprises.
    pub fn calls(&self) -> usize {
        self.state.borrow().calls
    }

    pub fn receipt_calls(&self) -> usize {
        self.state.borrow().receipt_calls
    }

    /// Le contenu écrit par une application : tentative, version, chemin.
    pub fn content(attempt_id: &str, version: &str, path: &str) -> String {
        format!("{attempt_id}@{version}:{path}")
    }

    fn write(&self, request: &ApplyRequest) -> Result<ApplyReceipt, String> {
        let mut s = self.state.borrow_mut();
        s.calls += 1;
        let fault = s.faults.pop_front();
        if let Some(Fault::Refuse(why)) = &fault {
            return Err(why.clone());
        }
        if fault == Some(Fault::LoseBeforeEffect) {
            return Err(LOST.into());
        }
        if let Some(done) = s.receipts.get(&request.apply_id).cloned() {
            return if fault == Some(Fault::LoseAfterEffect) { Err(LOST.into()) } else { Ok(done) };
        }
        if s.copies.get(&folder_key(&request.copy_root)).is_some_and(|v| v != &request.diff_version) {
            return Err(tr("The trial changed since it was reviewed.", "L’essai a changé depuis sa revue.").into());
        }
        let key = folder_key(&request.target.repo);
        let target = s.targets.get(&key).cloned().ok_or_else(|| tr_format!("Unknown project: {}", "Projet inconnu : {}", request.target.repo))?;
        if target.state().fingerprint() != request.target.fingerprint() {
            return Err(tr("The project changed since it was reviewed.", "Le projet a changé depuis sa revue.").into());
        }
        let t = s.targets.get_mut(&key).expect("projet connu");
        for path in &request.files {
            t.files.insert(path.clone(), Self::content(&request.attempt_id, &request.diff_version, path));
        }
        let receipt =
            ApplyReceipt { apply_id: request.apply_id.clone(), files: request.files.clone(), target_after: t.state(), at_ms: crate::now_ms() };
        s.receipts.insert(request.apply_id.clone(), receipt.clone());
        s.effects.push((request.apply_id.clone(), request.attempt_id.clone(), request.files.clone()));
        if fault == Some(Fault::LoseAfterEffect) {
            return Err(LOST.into());
        }
        Ok(receipt)
    }
}

impl ApplyHost for DoubleApply {
    fn guarantee(&self) -> ApplyGuarantee {
        ApplyGuarantee::Conditional
    }

    fn read_target(&self, repo: &str) -> HostFuture<TargetState> {
        let key = folder_key(repo);
        let known = self.state.borrow().targets.contains_key(&key);
        let seed = (!known).then(|| self.seed.as_ref().map(|s| s.read_repo(repo))).flatten();
        let this = self.clone();
        let repo = repo.to_string();
        async move {
            if let Some(seed) = seed {
                let state = seed.await?;
                let revision = state.revision.ok_or_else(|| tr("The project has no commit.", "Le projet n’a aucun commit.").to_string())?;
                let dirty: Vec<(String, String)> = state.dirty.iter().map(|d| (d.clone(), "utilisateur".to_string())).collect();
                let mut s = this.state.borrow_mut();
                s.targets.entry(key.clone()).or_insert(Target { repo: repo.clone(), revision, files: dirty.into_iter().collect() });
            }
            let mut s = this.state.borrow_mut();
            let read = s.targets.get(&key).map(Target::state).ok_or_else(|| tr_format!("Unknown project: {repo}", "Projet inconnu : {repo}"));
            if let Some((r, path, content)) = s.touch_on_read.take()
                && let Some(t) = s.targets.get_mut(&folder_key(&r))
            {
                t.files.insert(path, content);
            }
            read
        }
        .boxed_local()
    }

    fn apply(&self, request: ApplyRequest) -> HostFuture<ApplyReceipt> {
        futures::future::ready(self.write(&request)).boxed_local()
    }

    fn receipt(&self, apply_id: &str) -> HostFuture<Option<ApplyReceipt>> {
        let mut s = self.state.borrow_mut();
        s.receipt_calls += 1;
        let out = match &s.receipts_unreadable {
            Some(e) => Err(e.clone()),
            None => Ok(s.receipts.get(apply_id).cloned()),
        };
        futures::future::ready(out).boxed_local()
    }
}

struct Installed(Rc<DoubleApply>);
impl Global for Installed {}

/// Installe le double d'application : harness simulé et déclencheur de la fixture exigés.
pub fn install_apply_double(cx: &mut App, double: DoubleApply, trigger: Option<&str>) -> Result<(), String> {
    use crate::new_session::comparison::host::{DOUBLE_TRIGGER, DOUBLE_TRIGGER_VALUE};
    if harness_client(cx).mock().is_none() {
        return Err(tr(
            "The application double only runs on the simulated harness.",
            "Le double d’application ne fonctionne qu’avec le harness simulé.",
        )
        .into());
    }
    if trigger != Some(DOUBLE_TRIGGER_VALUE) {
        return Err(tr_format!(
            "Set {DOUBLE_TRIGGER}={DOUBLE_TRIGGER_VALUE} to use the application double.",
            "Définis {DOUBLE_TRIGGER}={DOUBLE_TRIGGER_VALUE} pour utiliser le double d’application."
        ));
    }
    cx.set_global(Installed(Rc::new(double)));
    Ok(())
}

/// Le double d'application en service, s'il y en a un et que le harness est toujours simulé.
pub fn apply_double(cx: &mut App) -> Option<Rc<DoubleApply>> {
    (harness_client(cx).mock().is_some()).then(|| cx.try_global::<Installed>().map(|i| i.0.clone())).flatten()
}

/// L'hôte d'application en service. Le double seulement sur harness simulé, installé
/// explicitement ou avec la fixture de comparaison d'US30 ; sinon l'hôte réel, qui bloque.
pub fn apply_host(store: &AgentsStore, cx: &mut App) -> Rc<dyn ApplyHost> {
    if let Some(double) = apply_double(cx) {
        return double;
    }
    let reader = comparison_host(store, cx);
    if double_installed(cx) {
        let double = Rc::new(DoubleApply::seeded(reader));
        cx.set_global(Installed(double.clone()));
        return double;
    }
    Rc::new(KernelApply::new(reader))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_session::comparison::host::KernelHost;

    fn run<T>(f: HostFuture<T>) -> Result<T, String> {
        futures::executor::block_on(f)
    }

    const P: &str = "/synth/us32/projet";

    fn request(d: &DoubleApply, key: &str, attempt: &str) -> ApplyRequest {
        ApplyRequest {
            apply_id: key.into(),
            group_id: "cmp-d32".into(),
            attempt_id: attempt.into(),
            task_id: "desk-b".into(),
            copy_root: "/synth/us32/copies/b".into(),
            diff_version: "cp-b1".into(),
            files: vec!["src/filtre.rs".into()],
            target: run(d.read_target(P)).unwrap(),
        }
    }

    #[test]
    fn us32_comparison_hote_reel_bloque_sans_ecrire() {
        let host = KernelApply::new(Rc::new(KernelHost));
        let ApplyGuarantee::Absent(why) = host.guarantee() else { panic!("aucune garantie") };
        assert!(why.contains("Nothing was written") || why.contains("Rien n’a été écrit"), "{why}");
        assert!(run(host.read_target(P)).is_err(), "le projet n'est pas lu sans hôte de comparaison local");
        let target = TargetState::new(P, Some("c0ffee1"), &[], None);
        let req = ApplyRequest {
            apply_id: "k".into(),
            group_id: "g".into(),
            attempt_id: "a".into(),
            task_id: "t".into(),
            copy_root: "/c".into(),
            diff_version: "v".into(),
            files: vec![],
            target,
        };
        assert_eq!(run(host.apply(req)), Err(kernel_apply_refusal()));
        assert_eq!(run(host.receipt("k")), Err(kernel_apply_refusal()));
    }

    #[test]
    fn us32_comparison_double_conditionnel_idempotent_refus_et_pertes() {
        let d = DoubleApply::new();
        d.add_target(P, "c0ffee1", &[("notes.txt", "à moi")]);
        // Appliqué une fois ; la même clé rend le même reçu sans réécrire.
        let first = run(d.apply(request(&d, "k1", "a-b"))).unwrap();
        assert_eq!(d.target_files(P)["src/filtre.rs"], DoubleApply::content("a-b", "cp-b1", "src/filtre.rs"));
        assert_eq!(d.target_files(P)["notes.txt"], "à moi", "les autres fichiers du projet restent");
        let again = ApplyRequest { target: first.target_after.clone(), ..request(&d, "k1", "a-b") };
        assert_eq!(run(d.apply(again)).unwrap(), first);
        assert_eq!((d.effects().len(), d.calls()), (1, 2));
        // Projet changé depuis la relecture : refus, rien d'écrit.
        let stale = request(&d, "k2", "a-c");
        d.touch(P, "README.md", "modifié");
        assert!(run(d.apply(stale)).unwrap_err().contains("project changed"));
        // Copie changée : refus.
        d.set_copy_version("/synth/us32/copies/b", "cp-b2");
        assert!(run(d.apply(request(&d, "k3", "a-b"))).unwrap_err().contains("trial changed"));
        d.set_copy_version("/synth/us32/copies/b", "cp-b1");
        // Refus imposé, pertes avant et après l'effet.
        d.fail_next(Fault::Refuse("disque plein".into()));
        assert_eq!(run(d.apply(request(&d, "k4", "a-b"))), Err("disque plein".into()));
        d.fail_next(Fault::LoseBeforeEffect);
        assert_eq!(run(d.apply(request(&d, "k5", "a-b"))), Err(LOST.into()));
        assert_eq!(run(d.receipt("k5")), Ok(None));
        d.fail_next(Fault::LoseAfterEffect);
        assert_eq!(run(d.apply(request(&d, "k6", "a-b"))), Err(LOST.into()));
        assert_eq!(run(d.receipt("k6")).unwrap().unwrap().apply_id, "k6");
        assert_eq!(d.effects().len(), 2);
        assert!(crate::thread::mission::lost_answer(LOST));
        d.set_receipts_unreadable(Some("hors ligne"));
        assert_eq!(run(d.receipt("k6")), Err("hors ligne".into()));
    }
}
