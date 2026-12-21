//! US33 · T165 : le déroulé d'un assemblage pour une mission. Accord sur une version et une
//! empreinte précises, réservation atomique des plafonds, matérialisation isolée idempotente,
//! réconciliation par lecture après une réponse perdue ou un reçu incomplet, contrôles liés à
//! l'empreinte de la copie, admission du dépendant sur la copie vérifiée seulement. Un nouveau
//! résultat rend la proposition caduque : accord, réservation, copie et preuves ne valent plus
//! pour la nouvelle version, l'ancienne reste lisible.
//!
//! Sans hôte capable (`None` ou [`HostError::Unsupported`]) : mode manuel, aucun appel.

use std::collections::{BTreeMap, BTreeSet};

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::proposal::{Blocker, Proposal, attempts_of, request_for};
use crate::harness::assembly::{
    AssembledCopy, AssemblyHost, AttemptOutcome, AttemptView, CheckProof, CheckSpec, CopyReceipt, DependentStart, HostError, MissionSnapshot, ProposalKey, ReadOutcome,
    Reservation,
};

/// Pourquoi l'état de la copie est incertain : seule une lecture est permise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Uncertainty {
    /// La réponse de la matérialisation s'est perdue.
    Lost,
    /// Le reçu est arrivé sans copie, chemin, empreinte ou preuves.
    IncompleteReceipt,
    /// Le reçu contredit la proposition (version, empreinte ou contributions).
    Mismatch(String),
    /// La matérialisation est encore en cours côté hôte.
    Pending,
}

/// L'état d'un contrôle pour la copie courante.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckState {
    NotRun,
    Passed(CheckProof),
    Failed(CheckProof),
    /// Une preuve existe, mais pour une autre copie (proposition caduque ou copie changée).
    Obsolete(CheckProof),
}

/// Ce que montre la mission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowStatus {
    Manual,
    Loading,
    Blocked,
    AwaitingAgreement,
    Agreed,
    Uncertain(Uncertainty),
    Copied,
    CheckFailed,
    Verified,
    Admitted,
}

/// Refus d'une action, sans effet chez l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Manual,
    NotLoaded,
    Blocked,
    /// La version ou l'empreinte vue n'est plus celle de la proposition courante.
    ProposalChanged,
    NotAgreed,
    Uncertain,
    NoCopy,
    ChecksMissing(Vec<String>),
    ChecksFailed(Vec<String>),
    NotDependent,
    NotRetryable,
    Host(String),
}

impl Refusal {
    pub fn message(&self) -> String {
        match self {
            Self::Manual => tr(
                "This host can’t assemble contributions. Nothing was sent.",
                "Cet hôte ne sait pas assembler les contributions : rien n’a été envoyé.",
            )
            .into(),
            Self::NotLoaded => tr("The mission hasn’t been read yet.", "La mission n’a pas encore été lue.").into(),
            Self::Blocked => tr("The proposal is blocked. Resolve the listed blockers first.", "La proposition est bloquée : lève d’abord les blocages listés.").into(),
            Self::ProposalChanged => tr(
                "The proposal changed since you reviewed it. Review the new version.",
                "La proposition a changé depuis ta relecture : relis la nouvelle version.",
            )
            .into(),
            Self::NotAgreed => tr("Validate this proposal version first.", "Valide d’abord cette version de la proposition.").into(),
            Self::Uncertain => tr(
                "The copy’s state is uncertain. Recheck it before anything else.",
                "L’état de la copie est incertain : relis-le avant toute autre action.",
            )
            .into(),
            Self::NoCopy => tr("No verified copy exists for this proposal.", "Aucune copie n’existe pour cette proposition.").into(),
            Self::ChecksMissing(names) => {
                let names = names.join(", ");
                tr_format!("Checks not run on the copy: {names}.", "Contrôles non exécutés sur la copie : {names}.")
            }
            Self::ChecksFailed(names) => {
                let names = names.join(", ");
                tr_format!("Checks failed on the copy: {names}.", "Contrôles en échec sur la copie : {names}.")
            }
            Self::NotDependent => tr("This step doesn’t depend on the proposal.", "Cette étape ne dépend pas de la proposition.").into(),
            Self::NotRetryable => tr("This step has nothing to retry.", "Cette étape n’a rien à refaire.").into(),
            Self::Host(reason) => tr_format!("The host refused: {reason}", "L’hôte a refusé : {reason}"),
        }
    }
}

/// Compteurs d'appels, pour prouver l'absence de double effet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub snapshots: u32,
    pub proposals: u32,
    pub reserves: u32,
    pub materializes: u32,
    pub reads: u32,
    pub checks: u32,
    pub starts: u32,
    pub retries: u32,
}

/// Une proposition caduque et ce qui lui était lié (lecture seule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Superseded {
    pub proposal: Proposal,
    pub by: u32,
    pub copy: Option<AssembledCopy>,
    pub proofs: Vec<CheckProof>,
}

#[derive(Debug, Clone, Default)]
pub struct AssemblyFlow {
    mission: String,
    manual: bool,
    snapshot: Option<MissionSnapshot>,
    current: Option<Proposal>,
    history: Vec<Superseded>,
    agreed: Option<(ProposalKey, String)>,
    reservation: Option<Reservation>,
    copy: Option<AssembledCopy>,
    recovered: bool,
    read_for: Option<ProposalKey>,
    uncertain: Option<Uncertainty>,
    /// Une matérialisation précédente n'avait rien créé (relu) : un nouvel essai est sûr.
    nothing_created: bool,
    proofs: Vec<CheckProof>,
    admitted: BTreeMap<String, String>,
    start_uncertain: BTreeSet<String>,
    notice: Option<String>,
    counters: Counters,
}

fn host_message(e: &HostError) -> String {
    match e {
        HostError::Unsupported => Refusal::Manual.message(),
        HostError::Refused { reason } => reason.clone(),
        HostError::Lost => tr("The host response was lost.", "La réponse de l’hôte s’est perdue.").into(),
    }
}

impl AssemblyFlow {
    pub fn new(mission: impl Into<String>) -> Self {
        Self { mission: mission.into(), ..Default::default() }
    }

    // ---------- lecture ----------

    pub fn mission(&self) -> &str {
        &self.mission
    }
    pub fn is_manual(&self) -> bool {
        self.manual
    }
    pub fn snapshot(&self) -> Option<&MissionSnapshot> {
        self.snapshot.as_ref()
    }
    pub fn proposal(&self) -> Option<&Proposal> {
        self.current.as_ref()
    }
    /// Les propositions caduques, la plus ancienne d'abord.
    pub fn history(&self) -> &[Superseded] {
        &self.history
    }
    pub fn agreed(&self) -> bool {
        self.current.as_ref().is_some_and(|p| self.agreed.as_ref() == Some(&(p.key().clone(), p.digest().to_string())))
    }
    pub fn reservation(&self) -> Option<&Reservation> {
        self.reservation.as_ref()
    }
    /// La copie de la proposition courante.
    pub fn copy(&self) -> Option<&AssembledCopy> {
        self.copy.as_ref().filter(|c| self.current.as_ref().is_some_and(|p| &c.proposal == p.key()))
    }
    /// La copie a été retrouvée par lecture (après coupure ou au retour sur la mission).
    pub fn recovered(&self) -> bool {
        self.recovered
    }
    pub fn uncertain(&self) -> Option<&Uncertainty> {
        self.uncertain.as_ref()
    }
    pub fn nothing_created(&self) -> bool {
        self.nothing_created
    }
    pub fn admitted(&self) -> &BTreeMap<String, String> {
        &self.admitted
    }
    pub fn start_uncertain(&self, dependent: &str) -> bool {
        self.start_uncertain.contains(dependent)
    }
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }
    /// Montre le refus d'une action (le mode manuel a son propre texte).
    pub fn note_refusal(&mut self, refusal: &Refusal) {
        if *refusal != Refusal::Manual {
            self.notice = Some(refusal.message());
        }
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }
    pub fn attempts(&self, node: &str) -> Vec<&AttemptView> {
        self.snapshot.as_ref().map(|s| attempts_of(s, node)).unwrap_or_default()
    }

    /// Ce que l'hôte rapporte désormais des tentatives retenues par la proposition courante :
    /// une tentative disparue, ou dont l'issue n'est plus une réussite (échec, borne atteinte),
    /// ne vaut plus. La proposition reste lisible telle quelle, mais n'est plus réalisable.
    pub fn drift(&self) -> Vec<Blocker> {
        let (Some(p), Some(snapshot)) = (&self.current, &self.snapshot) else { return vec![] };
        p.retained()
            .iter()
            .filter_map(|r| match snapshot.attempts.iter().find(|a| a.node == r.node && a.attempt == r.attempt) {
                None => Some(Blocker::MissingAttempt { node: r.node.clone() }),
                Some(a) if a.outcome != AttemptOutcome::Succeeded => {
                    Some(Blocker::NotSucceeded { node: r.node.clone(), attempt: r.attempt, outcome: a.outcome.clone() })
                }
                Some(_) => None,
            })
            .filter(|b| !p.blockers().contains(b))
            .collect()
    }

    /// Les blocages de la proposition courante, puis ceux apparus depuis sa rédaction.
    pub fn blockers(&self) -> Vec<Blocker> {
        let mut out = self.current.as_ref().map(|p| p.blockers().to_vec()).unwrap_or_default();
        out.extend(self.drift());
        out
    }

    /// Sans aucun blocage, ni à la rédaction ni depuis.
    fn usable(&self) -> bool {
        self.current.as_ref().is_some_and(Proposal::ready) && self.drift().is_empty()
    }

    /// Les étapes dont une nouvelle tentative peut lever un blocage (jamais une tentative en
    /// cours).
    pub fn retryable(&self) -> Vec<String> {
        let mut out = self.current.as_ref().map(Proposal::retryable).unwrap_or_default();
        for b in self.drift() {
            if let Blocker::NotSucceeded { node, outcome, .. } = b
                && outcome != AttemptOutcome::Running
                && !out.contains(&node)
            {
                out.push(node);
            }
        }
        out
    }

    /// L'état de chaque contrôle de la proposition courante.
    pub fn checks(&self) -> Vec<(CheckSpec, CheckState)> {
        let Some(p) = &self.current else { return vec![] };
        let copy = self.copy();
        p.checks()
            .iter()
            .map(|spec| {
                let current = copy.and_then(|c| self.proofs.iter().rev().find(|x| x.check == spec.name && x.copy_digest == c.digest && x.copy_id == c.copy_id));
                let older = self.proofs.iter().chain(self.history.iter().flat_map(|h| h.proofs.iter())).rev().find(|x| x.check == spec.name);
                let state = match (current, older) {
                    (Some(proof), _) if proof.passed => CheckState::Passed(proof.clone()),
                    (Some(proof), _) => CheckState::Failed(proof.clone()),
                    (None, Some(old)) => CheckState::Obsolete(old.clone()),
                    (None, None) => CheckState::NotRun,
                };
                (spec.clone(), state)
            })
            .collect()
    }

    pub fn status(&self) -> FlowStatus {
        if self.manual {
            return FlowStatus::Manual;
        }
        let Some(p) = &self.current else { return FlowStatus::Loading };
        if p.dependents().next().is_some() && p.dependents().all(|d| self.admitted.contains_key(d)) {
            return FlowStatus::Admitted;
        }
        if let Some(u) = &self.uncertain {
            return FlowStatus::Uncertain(u.clone());
        }
        if !self.usable() {
            return FlowStatus::Blocked;
        }
        if self.copy().is_some() {
            let checks = self.checks();
            if checks.iter().any(|(_, s)| matches!(s, CheckState::Failed(_))) {
                return FlowStatus::CheckFailed;
            }
            if checks.iter().all(|(_, s)| matches!(s, CheckState::Passed(_))) {
                return FlowStatus::Verified;
            }
            return FlowStatus::Copied;
        }
        if self.agreed() { FlowStatus::Agreed } else { FlowStatus::AwaitingAgreement }
    }

    // ---------- actions ----------

    fn host<'a>(&mut self, host: Option<&'a dyn AssemblyHost>) -> Result<&'a dyn AssemblyHost, Refusal> {
        match host {
            Some(h) if !self.manual => Ok(h),
            _ => {
                self.manual = true;
                Err(Refusal::Manual)
            }
        }
    }

    /// Traduit une erreur de l'hôte ; `Unsupported` bascule en mode manuel.
    fn fail(&mut self, e: HostError) -> Refusal {
        if e == HostError::Unsupported {
            self.manual = true;
            self.notice = None;
            return Refusal::Manual;
        }
        let r = Refusal::Host(host_message(&e));
        self.notice = Some(r.message());
        r
    }

    /// Relit la mission. Une autre tentative retenue crée une nouvelle version et rend la
    /// précédente caduque. La copie de la version courante est cherchée par lecture, jamais
    /// créée.
    pub fn refresh(&mut self, host: Option<&dyn AssemblyHost>) -> Result<(), Refusal> {
        let host = self.host(host)?;
        self.counters.snapshots += 1;
        let snapshot = host.snapshot(&self.mission).map_err(|e| self.fail(e))?;
        let request = request_for(&snapshot);
        let changed = self.current.as_ref().is_none_or(|p| p.retained_refs() != request.retained || p.base() != snapshot.base);
        if changed {
            self.counters.proposals += 1;
            let key = host.propose(&request).map_err(|e| self.fail(e))?;
            let supersedes = self.current.as_ref().map(Proposal::version);
            let next = Proposal::draft(&snapshot, key, supersedes);
            if let Some(old) = self.current.take() {
                self.history.push(Superseded {
                    by: next.version(),
                    copy: self.copy.take().filter(|c| &c.proposal == old.key()),
                    proofs: std::mem::take(&mut self.proofs),
                    proposal: old,
                });
                self.agreed = None;
                self.reservation = None;
                self.uncertain = None;
                self.nothing_created = false;
                self.recovered = false;
                self.read_for = None;
                self.notice = Some(tr(
                    "A new result made the previous proposal obsolete. Review the new version.",
                    "Un nouveau résultat a rendu la proposition précédente caduque : relis la nouvelle version.",
                ).into());
            }
            self.current = Some(next);
        }
        self.snapshot = Some(snapshot);
        let key = self.current.as_ref().filter(|p| p.ready()).map(|p| p.key().clone());
        if let Some(key) = key
            && self.copy().is_none()
            && self.uncertain.is_none()
            && self.read_for.as_ref() != Some(&key)
        {
            self.read_for = Some(key.clone());
            self.counters.reads += 1;
            if let Ok(ReadOutcome::Found { receipt }) = host.read(&key) {
                match self.accept(&receipt) {
                    Ok(copy) => {
                        self.copy = Some(copy);
                        self.recovered = true;
                    }
                    Err(u) => self.uncertain = Some(u),
                }
            }
        }
        self.refresh_admissions();
        Ok(())
    }

    /// Dépendants démarrés sur la copie courante, selon la mission relue : la lecture tranche
    /// une admission incertaine.
    fn refresh_admissions(&mut self) {
        let Some(digest) = self.copy().map(|c| c.digest.clone()) else { return };
        let Some(snapshot) = &self.snapshot else { return };
        for a in snapshot.attempts.iter().filter(|a| a.started_on.as_deref() == Some(digest.as_str())) {
            self.admitted.insert(a.node.clone(), a.task_id.clone());
            self.start_uncertain.remove(&a.node);
        }
    }

    /// Valide la version et l'empreinte vues. Une seconde activation ne fait rien.
    pub fn agree(&mut self, version: u32, digest: &str) -> Result<bool, Refusal> {
        if self.manual {
            return Err(Refusal::Manual);
        }
        let p = self.current.as_ref().ok_or(Refusal::NotLoaded)?;
        if p.version() != version || p.digest() != digest {
            return Err(Refusal::ProposalChanged);
        }
        if !p.intact() || !self.usable() {
            return Err(Refusal::Blocked);
        }
        if self.agreed() {
            return Ok(false);
        }
        self.agreed = Some((p.key().clone(), p.digest().to_string()));
        self.notice = None;
        Ok(true)
    }

    /// Vérifie un reçu contre la proposition courante.
    fn accept(&self, receipt: &CopyReceipt) -> Result<AssembledCopy, Uncertainty> {
        let p = self.current.as_ref().ok_or(Uncertainty::IncompleteReceipt)?;
        let copy = receipt.complete().ok_or(Uncertainty::IncompleteReceipt)?;
        if &copy.proposal != p.key() {
            return Err(Uncertainty::Mismatch(tr("another proposal version", "une autre version de la proposition").into()));
        }
        if Some(copy.digest.as_str()) != p.expected() {
            return Err(Uncertainty::Mismatch(tr("unexpected assembled content", "contenu assemblé inattendu").into()));
        }
        let proved: Vec<(&str, u32, Option<&str>, &str)> =
            copy.contributions.iter().map(|c| (c.node.as_str(), c.attempt, Some(c.checkpoint.as_str()), c.digest.as_str())).collect();
        let wanted: Vec<(&str, u32, Option<&str>, &str)> =
            p.retained().iter().map(|r| (r.node.as_str(), r.attempt, r.checkpoint.as_deref(), r.digest.as_str())).collect();
        if proved != wanted {
            return Err(Uncertainty::Mismatch(tr("contributions differ from the proposal", "contributions différentes de la proposition").into()));
        }
        Ok(copy)
    }

    /// Réserve les plafonds (idempotent chez l'hôte) et vérifie la preuve.
    fn ensure_reservation(&mut self, host: &dyn AssemblyHost) -> Result<Reservation, Refusal> {
        let p = self.current.clone().ok_or(Refusal::NotLoaded)?;
        if let Some(r) = self.reservation.clone().filter(|r| &r.proposal == p.key()) {
            return Ok(r);
        }
        let wanted = p.limit_requests();
        self.counters.reserves += 1;
        let r = host.reserve(p.key(), &wanted).map_err(|e| self.fail(e))?;
        let covered = wanted.iter().all(|w| r.limits.iter().any(|l| l.name == w.name && l.unit == w.unit && l.amount >= w.amount));
        if &r.proposal != p.key() || !covered {
            let refusal = Refusal::Host(tr("incomplete reservation proof", "preuve de réservation incomplète").into());
            self.notice = Some(refusal.message());
            return Err(refusal);
        }
        self.reservation = Some(r.clone());
        Ok(r)
    }

    /// Matérialise la proposition validée dans une copie isolée. Jamais deux fois : une copie
    /// connue rend l'action sans effet, un état incertain exige `reconcile`.
    pub fn assemble(&mut self, host: Option<&dyn AssemblyHost>) -> Result<bool, Refusal> {
        let host = self.host(host)?;
        let p = self.current.clone().ok_or(Refusal::NotLoaded)?;
        if !self.usable() {
            return Err(Refusal::Blocked);
        }
        if !self.agreed() {
            return Err(Refusal::NotAgreed);
        }
        if self.uncertain.is_some() {
            return Err(Refusal::Uncertain);
        }
        if self.copy().is_some() {
            return Ok(false);
        }
        let reservation = self.ensure_reservation(host)?;
        let call = crate::harness::assembly::MaterializeCall {
            proposal: p.key().clone(),
            expected: p.expected().unwrap_or_default().to_string(),
            reservation: reservation.id,
            idempotency: format!("{}@{}", p.key().id, p.digest()),
        };
        self.counters.materializes += 1;
        self.nothing_created = false;
        match host.materialize(&call) {
            Ok(receipt) => match self.accept(&receipt) {
                Ok(copy) => {
                    self.copy = Some(copy);
                    self.notice = None;
                    Ok(true)
                }
                Err(u) => {
                    self.uncertain = Some(u);
                    Err(Refusal::Uncertain)
                }
            },
            Err(HostError::Lost) => {
                self.uncertain = Some(Uncertainty::Lost);
                Err(Refusal::Uncertain)
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    /// Après une réponse perdue ou un reçu incomplet : lit le résultat par identifiant.
    /// `Ok(true)` : la copie est retrouvée. Jamais de seconde matérialisation.
    pub fn reconcile(&mut self, host: Option<&dyn AssemblyHost>) -> Result<bool, Refusal> {
        let host = self.host(host)?;
        if self.uncertain.is_none() {
            return Ok(false);
        }
        let key = self.current.as_ref().ok_or(Refusal::NotLoaded)?.key().clone();
        self.counters.reads += 1;
        match host.read(&key) {
            Ok(ReadOutcome::Found { receipt }) => match self.accept(&receipt) {
                Ok(copy) => {
                    self.copy = Some(copy);
                    self.uncertain = None;
                    self.recovered = true;
                    self.notice = None;
                    self.refresh_admissions();
                    Ok(true)
                }
                Err(u) => {
                    self.uncertain = Some(u);
                    Ok(false)
                }
            },
            Ok(ReadOutcome::NotCreated) => {
                self.uncertain = None;
                self.nothing_created = true;
                self.notice = Some(tr(
                    "The response was lost, but no copy was created. You can assemble again.",
                    "La réponse s’était perdue, mais aucune copie n’a été créée : tu peux assembler de nouveau.",
                ).into());
                Ok(false)
            }
            Ok(ReadOutcome::Pending) => {
                self.uncertain = Some(Uncertainty::Pending);
                Ok(false)
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    /// Lance les contrôles absents pour la copie courante (jamais deux fois pour une même copie).
    pub fn run_checks(&mut self, host: Option<&dyn AssemblyHost>) -> Result<bool, Refusal> {
        let host = self.host(host)?;
        let copy = self.copy().cloned().ok_or(Refusal::NoCopy)?;
        let mut ran = false;
        for (spec, state) in self.checks() {
            if matches!(state, CheckState::Passed(_) | CheckState::Failed(_)) {
                continue;
            }
            self.counters.checks += 1;
            let proof = host.check(&copy.copy_id, &spec).map_err(|e| self.fail(e))?;
            ran = true;
            if proof.copy_digest != copy.digest || proof.copy_id != copy.copy_id || proof.check != spec.name {
                let refusal = Refusal::Host(tr("check proof for another copy", "preuve de contrôle d’une autre copie").into());
                self.notice = Some(refusal.message());
                return Err(refusal);
            }
            self.proofs.push(proof);
        }
        Ok(ran)
    }

    /// Ce qui empêche le départ de `dependent` sur la copie (vide : admissible).
    pub fn admission(&self, dependent: &str) -> Vec<Refusal> {
        if self.manual {
            return vec![Refusal::Manual];
        }
        let Some(p) = &self.current else { return vec![Refusal::NotLoaded] };
        let mut out = Vec::new();
        if !p.dependents().any(|d| d == dependent) {
            out.push(Refusal::NotDependent);
        }
        if !self.usable() {
            out.push(Refusal::Blocked);
        }
        if self.uncertain.is_some() || self.start_uncertain.contains(dependent) {
            out.push(Refusal::Uncertain);
        }
        if self.copy().is_none() {
            out.push(Refusal::NoCopy);
            return out;
        }
        let checks = self.checks();
        let missing: Vec<String> = checks.iter().filter(|(_, s)| matches!(s, CheckState::NotRun | CheckState::Obsolete(_))).map(|(c, _)| c.name.clone()).collect();
        let failed: Vec<String> = checks.iter().filter(|(_, s)| matches!(s, CheckState::Failed(_))).map(|(c, _)| c.name.clone()).collect();
        if !missing.is_empty() {
            out.push(Refusal::ChecksMissing(missing));
        }
        if !failed.is_empty() {
            out.push(Refusal::ChecksFailed(failed));
        }
        out
    }

    /// Démarre `dependent` sur la copie vérifiée. Une seconde activation ne fait rien ; une
    /// réponse perdue attend la relecture de la mission.
    pub fn admit(&mut self, host: Option<&dyn AssemblyHost>, dependent: &str) -> Result<bool, Refusal> {
        let host = self.host(host)?;
        if self.admitted.contains_key(dependent) {
            return Ok(false);
        }
        if let Some(first) = self.admission(dependent).into_iter().next() {
            return Err(first);
        }
        let reservation = self.ensure_reservation(host)?;
        let (p, copy) = (self.current.clone().ok_or(Refusal::NotLoaded)?, self.copy().cloned().ok_or(Refusal::NoCopy)?);
        let proofs = self.checks().into_iter().filter_map(|(_, s)| if let CheckState::Passed(p) = s { Some(p) } else { None }).collect();
        let start = DependentStart {
            mission: self.mission.clone(),
            dependent: dependent.to_string(),
            proposal: p.key().clone(),
            copy_id: copy.copy_id.clone(),
            copy_digest: copy.digest.clone(),
            reservation: reservation.id,
            proofs,
        };
        self.counters.starts += 1;
        match host.start_dependent(&start) {
            Ok(started) if started.copy_digest == copy.digest && started.dependent == dependent => {
                self.admitted.insert(dependent.to_string(), started.task_id);
                Ok(true)
            }
            Ok(_) => {
                self.start_uncertain.insert(dependent.to_string());
                Err(Refusal::Uncertain)
            }
            Err(HostError::Lost) => {
                self.start_uncertain.insert(dependent.to_string());
                self.notice = Some(tr(
                    "The start response was lost. The mission will be reread before anything else.",
                    "La réponse du départ s’est perdue : la mission est relue avant toute autre action.",
                ).into());
                Err(Refusal::Uncertain)
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    /// Demande une nouvelle tentative de `node` puis relit la mission : la proposition
    /// précédente devient caduque, les dépendants restent bloqués.
    pub fn retry(&mut self, host: Option<&dyn AssemblyHost>, node: &str) -> Result<u32, Refusal> {
        let host = self.host(host)?;
        if self.current.is_none() {
            return Err(Refusal::NotLoaded);
        }
        if !self.retryable().iter().any(|n| n == node) {
            return Err(Refusal::NotRetryable);
        }
        self.counters.retries += 1;
        let attempt = host.retry_attempt(&self.mission, node).map_err(|e| self.fail(e))?;
        self.refresh(Some(host))?;
        Ok(attempt)
    }
}
