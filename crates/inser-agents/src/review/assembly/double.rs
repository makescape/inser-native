//! US33 : double d'hôte strict en mémoire pour l'assemblage vérifié. Il sert le contrat
//! [`AssemblyHost`] et rien d'autre : aucun fichier, aucun processus, aucun réseau, aucune
//! méthode historique. Il refuse toute demande incohérente (proposition caduque, réservation
//! absente, empreinte inattendue, preuve d'une autre copie, départ hors copie vérifiée) et
//! compte chaque appel. Choisi seulement par `INSER_HARNESS=mock` et `INSER_MOCK_ASSEMBLY=us33`
//! (voir [`super::host_requested`]) ou injecté par un test.
//!
//! Scénario : une base `src/lib.rs`, deux producteurs A (« Data schema ») et B (« Export
//! route ») et un dépendant C (« Export tests ») après A et B. [`Us33Host::conflicting`] : la
//! première tentative de B change la même ligne que A ; la nouvelle tentative demandée change
//! une autre ligne.

use std::collections::{BTreeMap, VecDeque};

use parking_lot::Mutex;

use super::merge::{digest_files, merge};
use crate::harness::assembly::{
    AssembledCopy, AssemblyHost, AttemptOutcome, AttemptRef, AttemptView, CheckProof, CheckSpec, ContributionProof, CopyReceipt, DependentStart, DependentStarted,
    Files, HostError, LimitOffer, LimitRequest, LimitUnit, MaterializeCall, MissionSnapshot, NodeSpec, ProposalKey, ProposalRequest, ReadOutcome,
    Reservation,
};

/// Défaillances simulées, consommées une fois.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// L'hôte ne sait pas assembler (toutes les opérations).
    Unsupported,
    /// La copie est créée puis la réponse se perd.
    LoseAfterCreate,
    /// La réponse se perd avant toute création.
    LoseBeforeCreate,
    /// La copie est créée, le reçu arrive sans empreinte.
    IncompleteReceipt,
    /// La prochaine lecture répond « en cours ».
    PendingRead,
    /// La prochaine lecture échoue.
    ReadError,
    /// Le dépendant démarre, la réponse se perd.
    LoseStart,
}

#[derive(Debug, Clone)]
struct StoredCopy {
    receipt: AssembledCopy,
    files: Files,
}

#[derive(Debug, Default)]
struct State {
    mission: Option<String>,
    lazy: bool,
    base_files: Files,
    nodes: Vec<NodeSpec>,
    attempts: Vec<AttemptView>,
    checks: Vec<CheckSpec>,
    required: Vec<String>,
    limits: Vec<LimitOffer>,
    pool: BTreeMap<String, u64>,
    next_attempts: BTreeMap<String, VecDeque<(AttemptOutcome, Files)>>,
    proposals: Vec<(ProposalKey, ProposalRequest)>,
    reservations: Vec<Reservation>,
    copies: Vec<StoredCopy>,
    proofs: Vec<CheckProof>,
    calls: Vec<String>,
    faults: Vec<Fault>,
    unsupported: bool,
    failing_checks: bool,
}

/// Le double. Partageable entre fenêtres (`Arc`), mutable de l'intérieur.
#[derive(Debug, Default)]
pub struct Us33Host {
    state: Mutex<State>,
}

pub const MISSION: &str = "desk-1795950000000-coord/plan-call";
const LIB: &str = "src/lib.rs";
const BASE_LIB: &str = "pub mod api;\n// schema\n// route\npub fn version() -> u32 { 1 }\n";

fn files(pairs: &[(&str, &str)]) -> Files {
    pairs.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect()
}

fn schema() -> Files {
    files(&[(LIB, "pub mod api;\npub mod schema;\n// route\npub fn version() -> u32 { 1 }\n"), ("src/schema.rs", "pub fn schema() -> u32 { 2 }\n")])
}

/// B sur une autre ligne que A (compatible).
fn route() -> Files {
    files(&[(LIB, "pub mod api;\n// schema\npub mod route;\npub fn version() -> u32 { 1 }\n"), ("src/route.rs", "pub fn route() -> &'static str { \"/export\" }\n")])
}

/// B sur la même ligne que A (conflit).
fn route_conflicting() -> Files {
    files(&[(LIB, "pub mod api;\npub mod route;\n// route\npub fn version() -> u32 { 1 }\n"), ("src/route.rs", "pub fn route() -> &'static str { \"/export\" }\n")])
}

/// Plafonds par défaut : jetons obligatoires et garantis, coût inconnu et facultatif.
pub fn default_limits() -> Vec<LimitOffer> {
    vec![
        LimitOffer { name: "tokens".into(), unit: LimitUnit::Tokens, ceiling: Some(200_000), mandatory: true, guaranteed: true },
        LimitOffer { name: "cost".into(), unit: LimitUnit::Money { currency: "EUR".into() }, ceiling: None, mandatory: false, guaranteed: false },
    ]
}

impl Us33Host {
    fn build(b_first: Files, b_retry: Option<Files>) -> Self {
        let base = files(&[(LIB, BASE_LIB)]);
        let digest = digest_files(&base);
        let attempt = |node: &str, files: Files| AttemptView {
            node: node.into(),
            attempt: 1,
            task_id: format!("desk-1795950000000-{node}1"),
            base: digest.clone(),
            checkpoint: Some(format!("{node}1{}", &digest_files(&files)[..10])),
            outcome: AttemptOutcome::Succeeded,
            files,
            started_on: None,
        };
        let state = State {
            mission: Some(MISSION.into()),
            base_files: base,
            nodes: vec![
                NodeSpec { id: "a".into(), title: "Data schema".into(), after: vec![] },
                NodeSpec { id: "b".into(), title: "Export route".into(), after: vec![] },
                NodeSpec { id: "c".into(), title: "Export tests".into(), after: vec!["a".into(), "b".into()] },
            ],
            attempts: vec![attempt("a", schema()), attempt("b", b_first)],
            checks: vec![CheckSpec { name: "tests".into(), command: "cargo test --offline".into() }],
            required: vec!["pub mod schema;".into(), "pub mod route;".into()],
            limits: default_limits(),
            pool: BTreeMap::from([("tokens".into(), 500_000)]),
            next_attempts: b_retry.map(|f| BTreeMap::from([("b".to_string(), VecDeque::from([(AttemptOutcome::Succeeded, f)]))])).unwrap_or_default(),
            ..Default::default()
        };
        Self { state: Mutex::new(state) }
    }

    /// A et B compatibles.
    pub fn compatible() -> Self {
        Self::build(route(), None)
    }

    /// B entre en conflit avec A ; une nouvelle tentative de B est compatible.
    pub fn conflicting() -> Self {
        Self::build(route_conflicting(), Some(route()))
    }

    /// Démonstration (`INSER_MOCK_ASSEMBLY=us33`) : le scénario de conflit, rattaché à la
    /// première mission consultée.
    pub fn demo() -> Self {
        let host = Self::conflicting();
        {
            let mut s = host.state.lock();
            s.mission = None;
            s.lazy = true;
        }
        host
    }

    /// Le scénario rattaché à `mission`.
    pub fn for_mission(self, mission: &str) -> Self {
        self.state.lock().mission = Some(mission.into());
        self
    }

    pub fn unsupported(self) -> Self {
        self.state.lock().unsupported = true;
        self
    }

    pub fn with_limits(self, limits: Vec<LimitOffer>, pool: BTreeMap<String, u64>) -> Self {
        {
            let mut s = self.state.lock();
            s.limits = limits;
            s.pool = pool;
        }
        self
    }

    pub fn with_checks(self, checks: Vec<CheckSpec>) -> Self {
        self.state.lock().checks = checks;
        self
    }

    /// Les contrôles échouent (ou repassent).
    pub fn fail_checks(&self, failing: bool) {
        self.state.lock().failing_checks = failing;
    }

    pub fn fault(&self, fault: Fault) {
        self.state.lock().faults.push(fault);
    }

    /// Un nouveau résultat arrive pour `node` (nouvelle tentative), sans demande d'Inser.
    pub fn push_result(&self, node: &str, outcome: AttemptOutcome, files: Files) -> u32 {
        let mut s = self.state.lock();
        Self::push_attempt(&mut s, node, outcome, files)
    }

    /// La dernière tentative de `node` change d'issue (échec, borne…), sans nouvelle tentative.
    pub fn set_outcome(&self, node: &str, outcome: AttemptOutcome) {
        let mut s = self.state.lock();
        if let Some(a) = s.attempts.iter_mut().filter(|a| a.node == node).max_by_key(|a| a.attempt) {
            a.outcome = outcome;
        }
    }

    /// La dernière tentative de `node` aboutit (même numéro) : nouvelle issue, nouveaux
    /// fichiers, nouveau point final. C'est un nouveau résultat, sans nouvelle tentative.
    pub fn complete(&self, node: &str, outcome: AttemptOutcome, files: Files) {
        let mut s = self.state.lock();
        if let Some(a) = s.attempts.iter_mut().filter(|a| a.node == node).max_by_key(|a| a.attempt) {
            a.checkpoint = Some(format!("{node}{}{}", a.attempt, &digest_files(&files)[..10]));
            a.outcome = outcome;
            a.files = files;
        }
    }

    /// Prépare la prochaine tentative que `retry_attempt(node)` créera.
    pub fn plan_retry(&self, node: &str, outcome: AttemptOutcome, files: Files) {
        self.state.lock().next_attempts.entry(node.into()).or_default().push_back((outcome, files));
    }

    fn push_attempt(s: &mut State, node: &str, outcome: AttemptOutcome, files: Files) -> u32 {
        let n = s.attempts.iter().filter(|a| a.node == node).map(|a| a.attempt).max().unwrap_or(0) + 1;
        let base = digest_files(&s.base_files);
        s.attempts.push(AttemptView {
            node: node.into(),
            attempt: n,
            task_id: format!("desk-1795950000000-{node}{n}"),
            base,
            checkpoint: Some(format!("{node}{n}{}", &digest_files(&files)[..10])),
            outcome,
            files,
            started_on: None,
        });
        n
    }

    // ---------- inspection ----------

    pub fn calls(&self) -> Vec<String> {
        self.state.lock().calls.clone()
    }
    pub fn count(&self, op: &str) -> usize {
        self.state.lock().calls.iter().filter(|c| c.as_str() == op).count()
    }
    pub fn copies(&self) -> usize {
        self.state.lock().copies.len()
    }
    pub fn reservations(&self) -> usize {
        self.state.lock().reservations.len()
    }
    pub fn copy_files(&self, copy_id: &str) -> Option<Files> {
        self.state.lock().copies.iter().find(|c| c.receipt.copy_id == copy_id).map(|c| c.files.clone())
    }
    /// Le projet (base) : jamais modifié par le double.
    pub fn project(&self) -> Files {
        self.state.lock().base_files.clone()
    }
    pub fn attempt_files(&self, node: &str, attempt: u32) -> Option<Files> {
        self.state.lock().attempts.iter().find(|a| a.node == node && a.attempt == attempt).map(|a| a.files.clone())
    }
    /// Départs de dépendants : (étape, empreinte de la copie, fichiers reçus).
    pub fn starts(&self) -> Vec<(String, String, Files)> {
        self.state.lock().attempts.iter().filter_map(|a| a.started_on.clone().map(|d| (a.node.clone(), d, a.files.clone()))).collect()
    }
    pub fn pool(&self) -> BTreeMap<String, u64> {
        self.state.lock().pool.clone()
    }

    // ---------- règles ----------

    fn enter(&self, op: &str, mission: Option<&str>) -> Result<parking_lot::MutexGuard<'_, State>, HostError> {
        let mut s = self.state.lock();
        s.calls.push(op.to_string());
        if s.unsupported {
            return Err(HostError::Unsupported);
        }
        if let Some(m) = mission {
            match &s.mission {
                Some(bound) if bound == m => {}
                None if s.lazy => s.mission = Some(m.to_string()),
                _ => return Err(HostError::refused("unknown mission")),
            }
        }
        Ok(s)
    }

    fn take_fault(s: &mut State, fault: Fault) -> bool {
        match s.faults.iter().position(|f| *f == fault) {
            Some(i) => {
                s.faults.remove(i);
                true
            }
            None => false,
        }
    }

    fn latest_key(s: &State) -> Option<&ProposalKey> {
        s.proposals.last().map(|(k, _)| k)
    }

    fn producers(s: &State) -> Vec<String> {
        let mut out: Vec<String> = s.nodes.iter().flat_map(|n| n.after.clone()).collect();
        out.sort();
        out.dedup();
        out
    }

    fn snapshot_of(s: &State) -> MissionSnapshot {
        MissionSnapshot {
            mission: s.mission.clone().unwrap_or_default(),
            base: digest_files(&s.base_files),
            base_files: s.base_files.clone(),
            nodes: s.nodes.clone(),
            attempts: s.attempts.clone(),
            checks: s.checks.clone(),
            limits: s.limits.clone(),
        }
    }

    /// La tentative retenue telle que l'hôte la connaît maintenant, si elle est toujours la même
    /// contribution (même point final, mêmes fichiers).
    fn same_attempt<'a>(s: &'a State, r: &AttemptRef) -> Option<&'a AttemptView> {
        s.attempts.iter().find(|a| a.node == r.node && a.attempt == r.attempt && a.checkpoint == r.checkpoint && digest_files(&a.files) == r.digest)
    }

    /// Les contributions de `proposal` sont toujours les mêmes et toujours réussies.
    fn contributions_hold(s: &State, proposal: &ProposalKey) -> bool {
        s.proposals.iter().find(|(k, _)| k == proposal).is_some_and(|(_, request)| {
            request.retained.iter().all(|r| Self::same_attempt(s, r).is_some_and(|a| a.outcome == AttemptOutcome::Succeeded))
        })
    }

    fn receipt(c: &StoredCopy) -> CopyReceipt {
        CopyReceipt {
            proposal: Some(c.receipt.proposal.clone()),
            copy_id: Some(c.receipt.copy_id.clone()),
            path: Some(c.receipt.path.clone()),
            digest: Some(c.receipt.digest.clone()),
            contributions: Some(c.receipt.contributions.clone()),
        }
    }
}

impl AssemblyHost for Us33Host {
    fn snapshot(&self, mission: &str) -> Result<MissionSnapshot, HostError> {
        let s = self.enter("snapshot", Some(mission))?;
        Ok(Self::snapshot_of(&s))
    }

    fn propose(&self, request: &ProposalRequest) -> Result<ProposalKey, HostError> {
        let mut s = self.enter("propose", Some(&request.mission))?;
        // Strict : exactement la dernière tentative de chaque producteur.
        let mut wanted: Vec<(String, u32)> = Self::producers(&s)
            .iter()
            .filter_map(|p| s.attempts.iter().filter(|a| &a.node == p).map(|a| a.attempt).max().map(|n| (p.clone(), n)))
            .collect();
        let mut asked: Vec<(String, u32)> = request.retained.iter().map(|r| (r.node.clone(), r.attempt)).collect();
        wanted.sort();
        asked.sort();
        if wanted != asked {
            return Err(HostError::refused("the retained attempts are not the latest ones"));
        }
        if request.retained.iter().any(|r| Self::same_attempt(&s, r).is_none()) {
            return Err(HostError::refused("a retained attempt has another result now"));
        }
        if let Some((key, _)) = s.proposals.iter().find(|(_, r)| r == request) {
            return Ok(key.clone());
        }
        let version = s.proposals.len() as u32 + 1;
        let key = ProposalKey { id: format!("{}#v{version}", request.mission), version };
        s.proposals.push((key.clone(), request.clone()));
        Ok(key)
    }

    fn reserve(&self, proposal: &ProposalKey, limits: &[LimitRequest]) -> Result<Reservation, HostError> {
        let mut s = self.enter("reserve", None)?;
        if Self::latest_key(&s) != Some(proposal) {
            return Err(HostError::refused("obsolete proposal"));
        }
        if let Some(r) = s.reservations.iter().find(|r| &r.proposal == proposal) {
            return Ok(r.clone());
        }
        // Tout ou rien : chaque plafond doit être ferme et disponible avant toute retenue.
        for l in limits {
            let firm = s.limits.iter().find(|o| o.name == l.name && o.unit == l.unit).and_then(LimitOffer::firm);
            if firm.is_none_or(|c| l.amount > c) || s.pool.get(&l.name).is_none_or(|left| l.amount > *left) {
                return Err(HostError::refused(format!("limit {} unavailable", l.name)));
            }
        }
        if s.limits.iter().any(|o| o.mandatory && !limits.iter().any(|l| l.name == o.name)) {
            return Err(HostError::refused("a mandatory limit is missing from the request"));
        }
        for l in limits {
            if let Some(left) = s.pool.get_mut(&l.name) {
                *left -= l.amount;
            }
        }
        let r = Reservation { id: format!("res-{}", s.reservations.len() + 1), proposal: proposal.clone(), limits: limits.to_vec() };
        s.reservations.push(r.clone());
        Ok(r)
    }

    fn materialize(&self, call: &MaterializeCall) -> Result<CopyReceipt, HostError> {
        let mut s = self.enter("materialize", None)?;
        if Self::latest_key(&s) != Some(&call.proposal) {
            return Err(HostError::refused("obsolete proposal"));
        }
        if !s.reservations.iter().any(|r| r.id == call.reservation && r.proposal == call.proposal) {
            return Err(HostError::refused("no reservation for this proposal"));
        }
        if let Some(c) = s.copies.iter().find(|c| c.receipt.proposal == call.proposal) {
            // Idempotent : même proposition, même copie.
            return Ok(Self::receipt(c));
        }
        if Self::take_fault(&mut s, Fault::LoseBeforeCreate) {
            return Err(HostError::Lost);
        }
        let request = s.proposals.iter().find(|(k, _)| k == &call.proposal).map(|(_, r)| r.clone()).unwrap_or_else(|| ProposalRequest {
            mission: String::new(),
            retained: vec![],
        });
        let mut parts = Vec::new();
        let mut contributions = Vec::new();
        for r in &request.retained {
            let Some(a) = Self::same_attempt(&s, r) else {
                return Err(HostError::refused("unknown attempt or another result now"));
            };
            if a.outcome != AttemptOutcome::Succeeded {
                return Err(HostError::refused(format!("attempt {}#{} did not succeed", a.node, a.attempt)));
            }
            parts.push((a.node.clone(), a.files.clone()));
            contributions.push(ContributionProof {
                node: a.node.clone(),
                attempt: a.attempt,
                checkpoint: a.checkpoint.clone().unwrap_or_default(),
                digest: digest_files(&a.files),
            });
        }
        let refs: Vec<(String, &Files)> = parts.iter().map(|(n, f)| (n.clone(), f)).collect();
        let merged = merge(&s.base_files, &refs);
        if !merged.issues.is_empty() {
            return Err(HostError::refused("conflicting contributions"));
        }
        let digest = digest_files(&merged.files);
        if digest != call.expected {
            return Err(HostError::refused("assembled content differs from the proposal"));
        }
        let copy = StoredCopy {
            receipt: AssembledCopy {
                proposal: call.proposal.clone(),
                copy_id: format!("copy-{}", s.copies.len() + 1),
                path: format!("assemblies/v{}", call.proposal.version),
                digest,
                contributions,
            },
            files: merged.files,
        };
        let receipt = Self::receipt(&copy);
        s.copies.push(copy);
        if Self::take_fault(&mut s, Fault::LoseAfterCreate) {
            return Err(HostError::Lost);
        }
        if Self::take_fault(&mut s, Fault::IncompleteReceipt) {
            return Ok(CopyReceipt { digest: None, ..receipt });
        }
        Ok(receipt)
    }

    fn read(&self, proposal: &ProposalKey) -> Result<ReadOutcome, HostError> {
        let mut s = self.enter("read", None)?;
        if Self::take_fault(&mut s, Fault::ReadError) {
            return Err(HostError::refused("read unavailable"));
        }
        if Self::take_fault(&mut s, Fault::PendingRead) {
            return Ok(ReadOutcome::Pending);
        }
        Ok(match s.copies.iter().find(|c| &c.receipt.proposal == proposal) {
            Some(c) => ReadOutcome::Found { receipt: Self::receipt(c) },
            None => ReadOutcome::NotCreated,
        })
    }

    fn check(&self, copy_id: &str, check: &CheckSpec) -> Result<CheckProof, HostError> {
        let mut s = self.enter("check", None)?;
        if !s.checks.contains(check) {
            return Err(HostError::refused("unknown check"));
        }
        let Some(copy) = s.copies.iter().find(|c| c.receipt.copy_id == copy_id).cloned() else {
            return Err(HostError::refused("unknown copy"));
        };
        // Le contrôle lit réellement le contenu assemblé.
        let text: String = copy.files.values().cloned().collect();
        let missing: Vec<&String> = s.required.iter().filter(|r| !text.contains(r.as_str())).collect();
        let passed = !s.failing_checks && missing.is_empty() && !text.contains("<<<<<<<");
        let summary = if passed { "ok".to_string() } else if s.failing_checks { "1 test failed".into() } else { format!("missing {missing:?}") };
        let proof = CheckProof {
            check: check.name.clone(),
            command: check.command.clone(),
            copy_id: copy_id.into(),
            copy_digest: copy.receipt.digest.clone(),
            passed,
            summary,
        };
        s.proofs.push(proof.clone());
        Ok(proof)
    }

    fn start_dependent(&self, start: &DependentStart) -> Result<DependentStarted, HostError> {
        let mut s = self.enter("start_dependent", Some(&start.mission))?;
        if !s.nodes.iter().any(|n| n.id == start.dependent && !n.after.is_empty()) {
            return Err(HostError::refused("not a dependent step"));
        }
        if Self::latest_key(&s) != Some(&start.proposal) {
            return Err(HostError::refused("obsolete proposal"));
        }
        if !Self::contributions_hold(&s, &start.proposal) {
            return Err(HostError::refused("a contribution changed or no longer succeeds"));
        }
        let Some(copy) = s.copies.iter().find(|c| c.receipt.copy_id == start.copy_id && c.receipt.proposal == start.proposal).cloned() else {
            return Err(HostError::refused("unknown copy"));
        };
        if copy.receipt.digest != start.copy_digest {
            return Err(HostError::refused("copy digest mismatch"));
        }
        if !s.reservations.iter().any(|r| r.id == start.reservation && r.proposal == start.proposal) {
            return Err(HostError::refused("no reservation for this proposal"));
        }
        for check in &s.checks {
            let issued = s.proofs.iter().any(|p| p.check == check.name && p.copy_id == copy.receipt.copy_id && p.copy_digest == copy.receipt.digest && p.passed);
            let shown = start.proofs.iter().any(|p| p.check == check.name && p.copy_digest == copy.receipt.digest && p.passed);
            if !issued || !shown {
                return Err(HostError::refused(format!("no passing proof of {} on this copy", check.name)));
            }
        }
        if let Some(a) = s.attempts.iter().find(|a| a.node == start.dependent && a.started_on.as_deref() == Some(copy.receipt.digest.as_str())) {
            return Ok(DependentStarted { dependent: a.node.clone(), task_id: a.task_id.clone(), copy_digest: copy.receipt.digest.clone() });
        }
        let n = Self::push_attempt(&mut s, &start.dependent, AttemptOutcome::Running, copy.files.clone());
        let a = s.attempts.iter_mut().find(|a| a.node == start.dependent && a.attempt == n).expect("tentative créée");
        a.started_on = Some(copy.receipt.digest.clone());
        a.base = copy.receipt.digest.clone();
        let started = DependentStarted { dependent: a.node.clone(), task_id: a.task_id.clone(), copy_digest: copy.receipt.digest.clone() };
        if Self::take_fault(&mut s, Fault::LoseStart) {
            return Err(HostError::Lost);
        }
        Ok(started)
    }

    fn retry_attempt(&self, mission: &str, node: &str) -> Result<u32, HostError> {
        let mut s = self.enter("retry_attempt", Some(mission))?;
        if !Self::producers(&s).iter().any(|p| p == node) {
            return Err(HostError::refused("not a producer"));
        }
        let Some((outcome, files)) = s.next_attempts.get_mut(node).and_then(VecDeque::pop_front) else {
            return Err(HostError::refused("no new attempt available in this test host"));
        };
        Ok(Self::push_attempt(&mut s, node, outcome, files))
    }
}

/// Fichiers de B, compatibles avec A (pour les tests et la démonstration).
pub fn compatible_route() -> Files {
    route()
}

/// Fichiers de B en conflit avec A.
pub fn conflicting_route() -> Files {
    route_conflicting()
}
