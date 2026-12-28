//! Le moteur d'échéances, à horloge injectable. Le propriétaire du service l'appelle à chaque
//! réveil ([`Scheduler::tick`]) et lui rapporte la fin des exécutions ([`Scheduler::finish`]).
//! Chaque créneau passe par une réservation durable avant l'admission ; un créneau déjà réservé
//! n'est jamais admis une seconde fois.
use super::calendar::{self, HORIZON_DAYS, SlotKind};
use super::store::Registry;
use super::zone::Zone;
use super::{
    AdmissionRequest, AdmitError, Block, Clock, EndReason, Event, GRACE_MS, Host, JournalEntry, Lookup, Occurrence, Origin, Outcome, PauseReason,
    Rule, RuleState, RunStatus, ServiceLimits, SkipReason, Snapshot, Spec, Version, check, valid_id, validate,
};
use crate::i18n::tr;
use crate::tr_format;
use std::path::Path;

const DAY_MS: i64 = 86_400_000;

/// Ce qu'un réveil a décidé.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tick {
    /// Rien n'a été réservé ni lancé, et pourquoi.
    pub blocked: Option<Block>,
    pub admitted: Vec<String>,
    pub skipped: Vec<(String, SkipReason)>,
    pub refused: Vec<String>,
    pub uncertain: Vec<String>,
    /// Créneaux déjà réservés par ailleurs.
    pub duplicates: usize,
    pub paused: Vec<(String, PauseReason)>,
    pub errors: Vec<String>,
}

/// Le moteur, unique écrivain du registre d'un profil.
pub struct Scheduler<H: Host, C: Clock> {
    registry: Registry,
    host: H,
    clock: C,
    limits: ServiceLimits,
    recovered: bool,
    /// Admissions retrouvées alors que leur règle suit déjà une autre exécution : `(règle, clé)`.
    loose: Vec<(String, String)>,
}

fn unknown(id: &str) -> String {
    tr_format!("No rule named {id}.", "Aucune règle nommée {id}.")
}

impl<H: Host, C: Clock> Scheduler<H, C> {
    /// Ouvre le registre de `profile` (verrou exclusif). Ne réserve ni ne lance rien.
    pub fn open(dir: &Path, profile: &Path, host: H, clock: C, limits: ServiceLimits) -> Result<Self, String> {
        let registry = Registry::open(dir, profile)?;
        Ok(Self { registry, host, clock, limits, recovered: false, loose: Vec::new() })
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn limits(&self) -> ServiceLimits {
        self.limits
    }

    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.registry.snapshot()
    }

    pub fn rule(&self, id: &str) -> Option<Rule> {
        self.registry.rule(id).ok().flatten()
    }

    fn journal(&self, rule: &str, revision: Option<u32>, key: Option<&str>, event: Event) -> Result<(), String> {
        self.registry.append(&JournalEntry { at_ms: self.clock.now_ms(), rule: rule.into(), revision, key: key.map(str::to_owned), event })
    }

    fn existing(&self, id: &str) -> Result<Rule, String> {
        self.registry.rule(id)?.ok_or_else(|| unknown(id))
    }

    fn insert(&mut self, id: &str, spec: Spec, origin: Origin, state: RuleState) -> Result<Rule, String> {
        if !valid_id(id) {
            return Err(tr(
                "Use a–z, 0–9 and hyphens for the rule ID, starting with a letter, 40 characters at most.",
                "L'identifiant de règle utilise a-z, 0-9 et -, commence par une lettre, 40 caractères au plus.",
            )
            .into());
        }
        validate(&spec)?;
        if self.registry.rule(id)?.is_some() {
            return Err(tr_format!(
                "The ID {id} is already used, archived rules included. Choose another one.",
                "L'identifiant {id} est déjà pris, règles archivées comprises. Choisis-en un autre."
            ));
        }
        if self.registry.rules().len() >= self.limits.max_rules {
            return Err(tr_format!("{} rules at most.", "{} règles au plus.", self.limits.max_rules));
        }
        let event = match &origin {
            Origin::Migrated { legacy_id } => Event::Migrated { legacy_id: legacy_id.clone() },
            _ => Event::Created,
        };
        let rule = Rule {
            id: id.into(),
            versions: vec![Version { revision: 1, created_ms: self.clock.now_ms(), origin, spec }],
            state,
            consecutive_failures: 0,
            runs_total: 0,
            cost_micros: 0,
            running: None,
            day: None,
            day_runs: 0,
        };
        self.registry.save_rule(&rule)?;
        self.journal(id, Some(1), None, event)?;
        Ok(rule)
    }

    /// Une nouvelle règle, en brouillon : rien ne part avant une activation explicite.
    pub fn create(&mut self, id: &str, spec: Spec) -> Result<Rule, String> {
        self.insert(id, spec, Origin::Created, RuleState::Draft)
    }

    /// Reprise volontaire d'une planification de l'ancien écran : suspendue, jamais active.
    pub fn migrate(&mut self, id: &str, spec: Spec, legacy_id: &str) -> Result<Rule, String> {
        let state = RuleState::Paused { reason: PauseReason::Migrated, since_ms: self.clock.now_ms() };
        self.insert(id, spec, Origin::Migrated { legacy_id: legacy_id.into() }, state)
    }

    /// Une nouvelle version, d'après la dernière vue (`expected_revision`). L'état ne change pas :
    /// une règle suspendue le reste. Active, elle applique la nouvelle version aux créneaux à venir.
    pub fn edit(&mut self, id: &str, expected_revision: u32, spec: Spec) -> Result<Rule, String> {
        validate(&spec)?;
        let mut rule = self.existing(id)?;
        if matches!(rule.state, RuleState::Archived { .. }) {
            return Err(tr("An archived rule cannot be edited.", "Une règle archivée ne se modifie pas.").into());
        }
        let latest = rule.latest().map_or(0, |v| v.revision);
        if latest != expected_revision {
            return Err(tr_format!(
                "The rule changed (version {latest}). Review it before editing again.",
                "La règle a changé (version {latest}). Relis-la avant de la modifier."
            ));
        }
        let now = self.clock.now_ms();
        let revision = latest + 1;
        rule.versions.push(Version { revision, created_ms: now, origin: super::Origin::Edited, spec });
        if let RuleState::Active { .. } = rule.state {
            rule.state = RuleState::Active { since_ms: now, revision };
        }
        self.registry.save_rule(&rule)?;
        self.journal(id, Some(revision), None, Event::Edited)?;
        Ok(rule)
    }

    /// Activation explicite, après avoir vu la version `seen_revision` et ses règles saisonnières.
    /// Aucun créneau antérieur ne part ; le compteur d'échecs repart de zéro.
    pub fn activate(&mut self, id: &str, seen_revision: u32) -> Result<Rule, String> {
        let mut rule = self.existing(id)?;
        if matches!(rule.state, RuleState::Archived { .. }) {
            return Err(tr("An archived rule cannot be enabled.", "Une règle archivée ne s'active pas.").into());
        }
        let latest = rule.latest().map(|v| v.revision).unwrap_or_default();
        if latest != seen_revision {
            return Err(tr_format!(
                "Review version {latest} of the rule before enabling it.",
                "Relis la version {latest} de la règle avant de l'activer."
            ));
        }
        let active = self.registry.rules().iter().filter(|r| r.id != id && matches!(r.state, RuleState::Active { .. })).count();
        if active >= self.limits.max_active_rules {
            return Err(tr_format!("{} active rules at most.", "{} règles actives au plus.", self.limits.max_active_rules));
        }
        // Un effet jamais prouvé retiendrait tous les créneaux suivants comme un chevauchement. La
        // réactivation est la décision de l'utilisateur : l'occurrence reste « à vérifier », sans
        // bloquer la suite, et n'est toujours pas renvoyée.
        if let Some(key) = rule.running.clone() {
            if self.registry.occurrence(&key)?.is_some_and(|o| matches!(o.outcome, Outcome::Uncertain { .. })) {
                rule.running = None;
            }
        }
        rule.state = RuleState::Active { since_ms: self.clock.now_ms(), revision: latest };
        rule.consecutive_failures = 0;
        self.registry.save_rule(&rule)?;
        self.journal(id, Some(latest), None, Event::Activated)?;
        Ok(rule)
    }

    pub fn pause(&mut self, id: &str) -> Result<Rule, String> {
        let mut rule = self.existing(id)?;
        if !matches!(rule.state, RuleState::Active { .. } | RuleState::Draft) {
            return Ok(rule);
        }
        self.set_paused(&mut rule, PauseReason::Manual)?;
        Ok(rule)
    }

    /// Archive : plus aucun créneau, versions et historique gardés.
    pub fn archive(&mut self, id: &str) -> Result<Rule, String> {
        let mut rule = self.existing(id)?;
        if matches!(rule.state, RuleState::Archived { .. }) {
            return Ok(rule);
        }
        rule.state = RuleState::Archived { at_ms: self.clock.now_ms() };
        self.registry.save_rule(&rule)?;
        self.journal(id, rule.latest().map(|v| v.revision), None, Event::Archived)?;
        Ok(rule)
    }

    fn set_paused(&self, rule: &mut Rule, reason: PauseReason) -> Result<(), String> {
        rule.state = RuleState::Paused { reason, since_ms: self.clock.now_ms() };
        self.registry.save_rule(rule)?;
        self.journal(&rule.id, rule.latest().map(|v| v.revision), None, Event::Paused { reason })
    }

    /// Le prochain réveil utile : le premier créneau à venir d'une règle active.
    pub fn next_wake(&self) -> Option<i64> {
        let now = self.clock.now_ms();
        self.registry
            .rules()
            .iter()
            .filter_map(|rule| {
                let RuleState::Active { revision, .. } = rule.state else { return None };
                let spec = &rule.version(revision)?.spec;
                let zone = Zone::parse(&spec.zone).ok()?;
                calendar::next_slots(&spec.calendar, &zone, now, 1).first().map(|p| p.at_ms)
            })
            .min()
    }

    /// Un réveil : relit d'abord les réservations sans reçu, puis traite les créneaux échus depuis
    /// le réveil précédent. Les créneaux manqués hors service sont sautés, jamais rattrapés.
    pub fn tick(&mut self) -> Tick {
        let mut tick = Tick::default();
        let now = self.clock.now_ms();
        let capability = self.host.capability();
        if let Some(block) = check(&capability, self.registry.profile()) {
            tick.blocked = Some(block);
            return tick;
        }
        let generation = capability.generation.unwrap_or_default();
        if !self.recovered {
            self.recover(&mut tick);
            self.recovered = true;
        } else {
            self.recheck(generation, &mut tick);
        }
        let mut engine = match self.registry.engine() {
            Ok(engine) => engine,
            Err(e) => {
                tick.errors.push(e);
                return tick;
            }
        };
        let last = engine.last_tick_ms;
        for mut rule in self.registry.rules() {
            let RuleState::Active { since_ms, revision } = rule.state else { continue };
            let Some(version) = rule.version(revision).cloned() else { continue };
            let Ok(zone) = Zone::parse(&version.spec.zone) else { continue };
            let from = since_ms.max(last.unwrap_or(since_ms)).max(now - HORIZON_DAYS * DAY_MS);
            let mut slots = calendar::slots_in(&version.spec.calendar, &zone, from, now);
            // Après un long arrêt : les plus récents un par un, les autres résumés.
            let missed = slots.iter().filter(|s| s.kind != SlotKind::Omitted && s.at_ms < now - GRACE_MS).count();
            let excess = missed.saturating_sub(self.limits.missed_records);
            if excess > 0 {
                let dropped: Vec<_> = slots.iter().filter(|s| s.kind != SlotKind::Omitted && s.at_ms < now - GRACE_MS).take(excess).cloned().collect();
                let (first, last_dropped) = (dropped.first().map_or(from, |s| s.at_ms), dropped.last().map_or(from, |s| s.at_ms));
                slots.retain(|s| !dropped.iter().any(|d| d.key == s.key));
                if let Err(e) = self.journal(&rule.id, Some(revision), None, Event::MissedSummary { count: excess, from_ms: first, until_ms: last_dropped }) {
                    tick.errors.push(e);
                }
            }
            for slot in slots {
                if let Err(e) = self.decide(&mut rule, &version, &slot, now, generation, &mut tick) {
                    tick.errors.push(e);
                }
                if !matches!(rule.state, RuleState::Active { .. }) {
                    break;
                }
            }
        }
        engine.last_tick_ms = Some(last.map_or(now, |l| l.max(now)));
        if let Err(e) = self.registry.save_engine(&engine) {
            tick.errors.push(e);
        }
        tick
    }

    fn decide(
        &mut self,
        rule: &mut Rule,
        version: &Version,
        slot: &calendar::Planned,
        now: i64,
        generation: u64,
        tick: &mut Tick,
    ) -> Result<(), String> {
        let limits = self.limits.apply(&version.spec.limits);
        let mut occurrence = Occurrence::reserved(&rule.id, &slot.key, &slot.civil, slot.at_ms, version.revision, generation);
        occurrence.reserved_ms = Some(now);
        if let SlotKind::FirstOfTwo { second_ms } = slot.kind {
            occurrence.fold_second_ms = Some(second_ms);
        }
        let key = occurrence.key.clone();
        let day = slot.civil.get(..10).unwrap_or_default().to_owned();
        let skip = if slot.kind == SlotKind::Omitted {
            Some(SkipReason::SpringGap)
        } else if slot.at_ms < now - GRACE_MS {
            Some(SkipReason::HostDown)
        } else if rule.running.is_some() {
            Some(SkipReason::Overlap)
        } else if rule.day.as_deref() == Some(day.as_str()) && rule.day_runs >= limits.max_runs_per_day {
            Some(SkipReason::DailyCap)
        } else {
            None
        };
        if let Some(reason) = skip {
            occurrence.outcome = Outcome::Skipped { reason };
            if !self.registry.reserve(&occurrence)? {
                tick.duplicates += 1;
                return self.journal(&rule.id, Some(version.revision), Some(&key), Event::Duplicate);
            }
            tick.skipped.push((key.clone(), reason));
            return self.journal(&rule.id, Some(version.revision), Some(&key), Event::Skipped { reason });
        }
        if limits.max_runs_total.is_some_and(|max| rule.runs_total >= max) {
            self.set_paused(rule, PauseReason::RunCap)?;
            tick.paused.push((rule.id.clone(), PauseReason::RunCap));
            return Ok(());
        }
        if !self.registry.reserve(&occurrence)? {
            tick.duplicates += 1;
            return self.journal(&rule.id, Some(version.revision), Some(&key), Event::Duplicate);
        }
        self.journal(&rule.id, Some(version.revision), Some(&key), Event::Reserved)?;
        // L'exécution est comptée active avant l'appel : une coupure ne libère jamais le créneau suivant.
        rule.running = Some(key.clone());
        self.registry.save_rule(rule)?;
        let request = AdmissionRequest {
            key: key.clone(),
            rule: rule.id.clone(),
            revision: version.revision,
            civil: slot.civil.clone(),
            at_ms: slot.at_ms,
            destination: version.spec.destination.clone(),
            max_minutes: limits.max_minutes,
        };
        match self.host.admit(&request) {
            Ok(receipt) => {
                occurrence.outcome = Outcome::Admitted { receipt, pending: Vec::new() };
                self.registry.update(&occurrence)?;
                rule.runs_total += 1;
                if rule.day.as_deref() == Some(day.as_str()) {
                    rule.day_runs += 1;
                } else {
                    rule.day = Some(day);
                    rule.day_runs = 1;
                }
                self.registry.save_rule(rule)?;
                tick.admitted.push(key.clone());
                self.journal(&rule.id, Some(version.revision), Some(&key), Event::Admitted)
            }
            Err(AdmitError::Refused(reason)) => {
                occurrence.outcome = Outcome::Refused { reason: reason.clone() };
                self.registry.update(&occurrence)?;
                rule.running = None;
                tick.refused.push(key.clone());
                self.journal(&rule.id, Some(version.revision), Some(&key), Event::Refused { reason })?;
                self.failed(rule, &limits, tick)
            }
            Err(AdmitError::Uncertain(reason)) => {
                occurrence.outcome = Outcome::Uncertain { reason: reason.clone() };
                self.registry.update(&occurrence)?;
                tick.uncertain.push(key.clone());
                self.journal(&rule.id, Some(version.revision), Some(&key), Event::Uncertain { reason })?;
                self.set_paused(rule, PauseReason::Uncertain)?;
                tick.paused.push((rule.id.clone(), PauseReason::Uncertain));
                Ok(())
            }
        }
    }

    /// Un échec de plus ; au seuil effectif, la règle est suspendue jusqu'à une intervention.
    fn failed(&self, rule: &mut Rule, limits: &super::Limits, tick: &mut Tick) -> Result<(), String> {
        rule.consecutive_failures += 1;
        if rule.consecutive_failures >= limits.failure_threshold && matches!(rule.state, RuleState::Active { .. }) {
            let reason = PauseReason::Failures { count: rule.consecutive_failures };
            tick.paused.push((rule.id.clone(), reason));
            return self.set_paused(rule, reason);
        }
        self.registry.save_rule(rule)
    }

    /// Une admission prouvée après coup : son reçu est rattaché et l'exécution compte.
    fn attach(&mut self, rule: &mut Rule, occurrence: &mut Occurrence, receipt: String) -> Result<(), String> {
        occurrence.outcome = Outcome::Admitted { receipt, pending: Vec::new() };
        if rule.running.as_deref().is_none_or(|key| key == occurrence.key) {
            rule.running = Some(occurrence.key.clone());
        } else {
            self.loose.push((rule.id.clone(), occurrence.key.clone()));
        }
        rule.runs_total += 1;
        self.registry.update(occurrence)?;
        self.registry.save_rule(rule)?;
        self.journal(&rule.id, Some(occurrence.revision), Some(&occurrence.key), Event::Reconciled { admitted: Some(true) })
    }

    /// Un départ resté sans réponse pendant cette génération peut avoir été admis depuis : son reçu
    /// est alors rattaché. Une clé absente ne prouve rien tant que l'hôte appelé vit encore (la
    /// demande peut être en route) ; la prochaine ouverture tranchera.
    fn recheck(&mut self, generation: u64, tick: &mut Tick) {
        for mut rule in self.registry.rules() {
            if rule.state_reason() != Some(PauseReason::Uncertain) {
                continue;
            }
            let Some(key) = rule.running.clone() else { continue };
            let Ok(Some(mut occurrence)) = self.registry.occurrence(&key) else { continue };
            if occurrence.generation != generation || !matches!(occurrence.outcome, Outcome::Uncertain { .. }) {
                continue;
            }
            if let Lookup::Admitted(receipt) = self.host.lookup(&key, occurrence.reserved_ms.unwrap_or(occurrence.at_ms)) {
                if let Err(e) = self.attach(&mut rule, &mut occurrence, receipt) {
                    tick.errors.push(e);
                }
            }
        }
    }

    /// Relecture après coupure : chaque réservation sans reçu est vérifiée auprès de l'hôte. Une
    /// admission prouvée est rattachée ; une absence prouvée clôt le créneau ; sinon il reste à
    /// vérifier et la règle est suspendue. Rien n'est jamais renvoyé.
    fn recover(&mut self, tick: &mut Tick) {
        let open = |o: &Occurrence| matches!(o.outcome, Outcome::Reserved | Outcome::Uncertain { .. } | Outcome::Admitted { .. });
        let pending: Vec<Occurrence> = self.snapshot().occurrences.into_iter().filter(open).collect();
        for mut occurrence in pending {
            let Ok(Some(mut rule)) = self.registry.rule(&occurrence.rule) else { continue };
            if matches!(occurrence.outcome, Outcome::Admitted { .. }) {
                if rule.running.as_deref() != Some(occurrence.key.as_str()) {
                    self.loose.push((rule.id, occurrence.key));
                }
                continue;
            }
            let since = occurrence.reserved_ms.unwrap_or(occurrence.at_ms);
            let result = match self.host.lookup(&occurrence.key, since) {
                Lookup::Admitted(receipt) => self.attach(&mut rule, &mut occurrence, receipt),
                Lookup::Absent => {
                    occurrence.outcome = Outcome::Skipped { reason: SkipReason::Interrupted };
                    if rule.running.as_deref() == Some(occurrence.key.as_str()) {
                        rule.running = None;
                    }
                    self.registry
                        .update(&occurrence)
                        .and_then(|()| self.registry.save_rule(&rule))
                        .and_then(|()| self.journal(&rule.id, Some(occurrence.revision), Some(&occurrence.key), Event::Reconciled { admitted: Some(false) }))
                }
                Lookup::Unknown if occurrence.outcome == Outcome::Reserved => {
                    let reason: String =
                        tr("Interrupted before its receipt: check the thread.", "Interrompue avant son reçu : vérifie le fil.").into();
                    occurrence.outcome = Outcome::Uncertain { reason };
                    let mut result = self
                        .registry
                        .update(&occurrence)
                        .and_then(|()| self.journal(&rule.id, Some(occurrence.revision), Some(&occurrence.key), Event::Reconciled { admitted: None }));
                    if result.is_ok() && matches!(rule.state, RuleState::Active { .. }) {
                        result = self.set_paused(&mut rule, PauseReason::Uncertain);
                        tick.paused.push((rule.id.clone(), PauseReason::Uncertain));
                    }
                    result
                }
                Lookup::Unknown => Ok(()),
            };
            if let Err(e) = result {
                tick.errors.push(e);
            }
        }
    }

    /// Les exécutions admises dont la fin n'est pas connue : `(règle, clé)`.
    pub fn running(&mut self) -> Vec<(String, String)> {
        let registry = &self.registry;
        self.loose.retain(|(_, key)| registry.occurrence(key).ok().flatten().is_some_and(|o| matches!(o.outcome, Outcome::Admitted { .. })));
        let mut running: Vec<(String, String)> = registry.rules().into_iter().filter_map(|r| Some((r.id.clone(), r.running?))).collect();
        running.extend(self.loose.iter().cloned());
        running
    }

    fn admitted(&self, rule: &str, key: &str) -> Result<(Rule, Occurrence, String), String> {
        let rule = self.existing(rule)?;
        let occurrence = self.registry.occurrence(key)?.filter(|o| o.rule == rule.id).ok_or_else(|| {
            tr_format!("{key} is not an occurrence of {}.", "{key} n'est pas une occurrence de {}.", rule.id)
        })?;
        let Outcome::Admitted { receipt, .. } = &occurrence.outcome else {
            return Err(tr_format!("{key} is not running.", "{key} ne travaille pas."));
        };
        let receipt = receipt.clone();
        Ok((rule, occurrence, receipt))
    }

    /// Les décisions qui attendent pendant l'exécution, telles que l'hôte les montre. Le moteur
    /// n'y répond jamais.
    pub fn observe(&mut self, rule: &str, key: &str, pending: Vec<String>) -> Result<(), String> {
        let (rule, mut occurrence, receipt) = self.admitted(rule, key)?;
        let count = pending.len();
        occurrence.outcome = Outcome::Admitted { receipt, pending };
        self.registry.update(&occurrence)?;
        self.journal(&rule.id, Some(occurrence.revision), Some(key), Event::Observed { pending: count })
    }

    /// La fin d'une exécution : résultat, coût connu, décisions encore en attente.
    pub fn finish(&mut self, rule: &str, key: &str, status: RunStatus, cost_micros: Option<u64>, pending: Vec<String>) -> Result<(), String> {
        self.finish_because(rule, key, status, cost_micros, pending, None)
    }

    /// [`Self::finish`], avec ce qui a mis fin à l'exécution.
    pub fn finish_because(
        &mut self,
        rule: &str,
        key: &str,
        status: RunStatus,
        cost_micros: Option<u64>,
        pending: Vec<String>,
        reason: Option<EndReason>,
    ) -> Result<(), String> {
        let (mut rule, mut occurrence, receipt) = self.admitted(rule, key)?;
        occurrence.outcome = Outcome::Finished { receipt, status, cost_micros, pending, reason };
        self.registry.update(&occurrence)?;
        if rule.running.as_deref() == Some(key) {
            rule.running = None;
        }
        rule.cost_micros = rule.cost_micros.saturating_add(cost_micros.unwrap_or(0));
        self.journal(&rule.id, Some(occurrence.revision), Some(key), Event::Finished { status })?;
        let limits = self.limits.apply(&rule.version(occurrence.revision).or(rule.latest()).map(|v| v.spec.limits).unwrap_or_default());
        let mut tick = Tick::default();
        match status {
            RunStatus::Succeeded => rule.consecutive_failures = 0,
            RunStatus::Failed => {
                self.failed(&mut rule, &limits, &mut tick)?;
                if !matches!(rule.state, RuleState::Active { .. }) {
                    return Ok(());
                }
            }
            RunStatus::Cancelled => {}
        }
        if matches!(rule.state, RuleState::Active { .. }) {
            if limits.max_cost_micros.is_some_and(|max| rule.cost_micros >= max) {
                return self.set_paused(&mut rule, PauseReason::CostCap);
            }
            if limits.max_runs_total.is_some_and(|max| rule.runs_total >= max) {
                return self.set_paused(&mut rule, PauseReason::RunCap);
            }
        }
        self.registry.save_rule(&rule)
    }
}
