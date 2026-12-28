//! Le répartiteur des livraisons, à horloge injectable. Le propriétaire du service lui passe chaque
//! livraison reçue ([`Dispatcher::receive`]) et n'acquitte la source qu'après son `Ok` : le résultat
//! est alors enregistré. Une livraison déjà enregistrée pour la même installation, livraison et
//! règle n'a jamais d'autre effet qu'un compteur de répétitions.
use super::adapters::{self, digest};
use super::store::Registry;
use super::{
    BODY_MAX, CLOCK_SKEW_MS, Connector, Decision, Delivery, Event, Guarantees, HEADER_MAX, HEADERS_MAX, Held, HostHold, JournalEntry,
    MARKER, Normalized, Provider, RawDelivery, RejectReason, STALE_AFTER_MS, Snapshot, Source, SourceState, StepState, Stop,
    TriggerPause, TriggerRule, TriggerSpec, TriggerState, TriggerVersion, render_prompt, valid_token, validate,
};
use crate::harness::schedule::{self, AdmissionRequest, AdmitError, Clock, Host, Lookup, RunStatus, valid_id};
use crate::i18n::tr;
use crate::tr_format;
use std::collections::BTreeMap;
use std::path::Path;

/// Ce que le service ferait d'une livraison pour une règle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleVerdict {
    OutOfScope,
    /// Déjà enregistrée : répétition sans effet.
    Duplicate { key: String },
    Draft { held: Option<Held> },
    Run,
    /// Suspendue ou archivée : ignorée.
    Inactive,
}

/// L'examen d'une livraison, sans écriture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Examination {
    pub connector: Connector,
    pub source: Option<String>,
    pub rejected: Option<RejectReason>,
    /// L'événement normalisé, en mémoire seulement ; `None` s'il n'a pas pu être lu.
    pub event: Option<Normalized>,
    pub rules: Vec<(String, RuleVerdict)>,
}

/// L'accusé rendu au point d'entrée : la source peut être acquittée, le résultat est enregistré.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ack {
    pub rejected: Option<RejectReason>,
    /// Clés nouvellement enregistrées.
    pub recorded: Vec<String>,
    pub duplicates: Vec<String>,
    pub drafted: Vec<String>,
    pub admitted: Vec<String>,
    pub refused: Vec<String>,
    pub uncertain: Vec<String>,
    pub cancelled: Vec<String>,
    /// Ce que la reprise préalable a réconcilié.
    pub recovery: Option<Recovery>,
}

/// Le bilan d'une reprise.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recovery {
    /// Enregistrés sans décision, repris.
    pub resumed: Vec<String>,
    /// Étapes réservées dont l'hôte a prouvé l'admission.
    pub attached: Vec<String>,
    /// Étapes réservées dont l'hôte a prouvé l'absence : closes, jamais renvoyées.
    pub interrupted: Vec<String>,
    pub uncertain: Vec<String>,
    pub cancelled: Vec<String>,
    pub errors: Vec<String>,
}

/// Le bilan d'une révocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revocation {
    pub cancelled: Vec<String>,
    pub blocked: Vec<String>,
}

struct Rejection {
    reason: RejectReason,
    kind: Option<String>,
    mark: Option<String>,
}

fn reject(reason: RejectReason) -> Rejection {
    Rejection { reason, kind: None, mark: None }
}

/// Une empreinte courte de livraison, pour reconnaître les répétitions d'un refus sans contenu.
fn mark_of(raw: &RawDelivery, event: Option<&Normalized>) -> Option<String> {
    let id = event.and_then(|e| e.delivery.clone())?;
    Some(digest(&[raw.connector.as_str().as_bytes(), raw.installation.as_bytes(), id.as_bytes()])[..8].to_string())
}

fn unknown_rule(id: &str) -> String {
    tr_format!("No event rule named {id}.", "Aucune règle événementielle nommée {id}.")
}

fn unknown_source(id: &str) -> String {
    tr_format!("No source named {id}.", "Aucune source nommée {id}.")
}

fn utc_day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// Le répartiteur, unique écrivain du registre des déclencheurs d'un profil.
pub struct Dispatcher<P: Provider, H: Host, C: Clock> {
    registry: Registry,
    provider: P,
    host: H,
    clock: C,
    recovered: bool,
}

impl<P: Provider, H: Host, C: Clock> Dispatcher<P, H, C> {
    /// Ouvre le registre de `profile` (verrou exclusif). Ne reçoit, ne prépare ni ne lance rien.
    pub fn open(dir: &Path, profile: &Path, provider: P, host: H, clock: C) -> Result<Self, String> {
        Ok(Self { registry: Registry::open(dir, profile)?, provider, host, clock, recovered: false })
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }
    pub fn provider(&self) -> &P {
        &self.provider
    }
    pub fn host(&self) -> &H {
        &self.host
    }
    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }
    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }
    pub fn snapshot(&self) -> Snapshot {
        self.registry.snapshot()
    }
    pub fn rule(&self, id: &str) -> Option<TriggerRule> {
        self.registry.rule(id).ok().flatten()
    }
    pub fn delivery(&self, key: &str) -> Option<Delivery> {
        self.registry.delivery(key).ok().flatten()
    }

    fn journal(&self, source: Option<&str>, rule: Option<&str>, key: Option<&str>, event: Event) -> Result<(), String> {
        self.registry.append(&JournalEntry {
            at_ms: self.clock.now_ms(),
            source: source.map(str::to_owned),
            rule: rule.map(str::to_owned),
            key: key.map(str::to_owned),
            event,
        })
    }

    fn existing_rule(&self, id: &str) -> Result<TriggerRule, String> {
        self.registry.rule(id)?.ok_or_else(|| unknown_rule(id))
    }

    fn existing_source(&self, id: &str) -> Result<Source, String> {
        self.registry.source(id)?.ok_or_else(|| unknown_source(id))
    }

    // ---------- sources ----------

    /// Relie explicitement une source. Le secret reste au fournisseur.
    pub fn link_source(&mut self, id: &str, connector: Connector, installation: &str, label: &str, self_actor: Option<&str>) -> Result<Source, String> {
        if !valid_id(id) {
            return Err(tr(
                "Use a–z, 0–9 and hyphens for the source ID, starting with a letter, 40 characters at most.",
                "L'identifiant de source utilise a-z, 0-9 et -, commence par une lettre, 40 caractères au plus.",
            )
            .into());
        }
        if !valid_token(installation) || label.trim().is_empty() || label.chars().count() > 80 {
            return Err(tr("Give a valid installation and a label of 80 characters at most.", "Donne une installation valide et un libellé de 80 caractères au plus.").into());
        }
        let revision = match self.registry.source(id)? {
            Some(s) if !s.revoked() => {
                return Err(tr_format!("The source {id} is already linked.", "La source {id} est déjà reliée."));
            }
            Some(s) => s.revision + 1,
            None => 1,
        };
        if self.registry.sources().iter().any(|s| s.id != id && !s.revoked() && s.connector == connector && s.installation == installation) {
            return Err(tr("This installation is already linked to another source.", "Cette installation est déjà reliée à une autre source.").into());
        }
        let source = Source {
            id: id.into(),
            connector,
            installation: installation.into(),
            label: label.trim().into(),
            self_actor: self_actor.map(str::to_owned),
            revision,
            state: SourceState::Linked,
        };
        self.registry.save_source(&source)?;
        self.journal(Some(id), None, None, Event::SourceLinked)?;
        Ok(source)
    }

    /// Révoque une source : prioritaire sur tout événement en attente. Les enregistrés sans
    /// décision sont annulés, les étapes en attente bloquées ; une étape réservée sans reçu reste à
    /// réconcilier auprès de l'hôte, jamais renvoyée.
    pub fn revoke_source(&mut self, id: &str) -> Result<Revocation, String> {
        let mut source = self.existing_source(id)?;
        let mut report = Revocation::default();
        if !source.revoked() {
            source.state = SourceState::Revoked { at_ms: self.clock.now_ms() };
            self.registry.save_source(&source)?;
        }
        for mut d in self.registry.deliveries().into_iter().filter(|d| d.source == id) {
            let changed = match &mut d.decision {
                Decision::Recorded => {
                    d.decision = Decision::Cancelled { why: Stop::Revoked };
                    report.cancelled.push(d.key.clone());
                    true
                }
                Decision::Run { steps } => {
                    let mut any = false;
                    for step in steps.iter_mut().filter(|s| **s == StepState::Waiting) {
                        *step = StepState::Blocked { why: Stop::Revoked };
                        any = true;
                    }
                    if any {
                        report.blocked.push(d.key.clone());
                    }
                    any
                }
                _ => false,
            };
            if changed {
                self.registry.update(&d)?;
                let event = if matches!(d.decision, Decision::Cancelled { .. }) { Event::Cancelled { why: Stop::Revoked } } else { Event::Blocked { step: 0, why: Stop::Revoked } };
                self.journal(Some(id), Some(&d.rule), Some(&d.key), event)?;
            }
        }
        self.journal(Some(id), None, None, Event::SourceRevoked { cancelled: report.cancelled.len(), blocked: report.blocked.len() })?;
        Ok(report)
    }

    // ---------- règles ----------

    /// Une nouvelle règle, en mode brouillon : aucun départ avant une activation distincte.
    pub fn create(&mut self, id: &str, spec: TriggerSpec) -> Result<TriggerRule, String> {
        if !valid_id(id) {
            return Err(tr(
                "Use a–z, 0–9 and hyphens for the rule ID, starting with a letter, 40 characters at most.",
                "L'identifiant de règle utilise a-z, 0-9 et -, commence par une lettre, 40 caractères au plus.",
            )
            .into());
        }
        let source = self.existing_source(&spec.source)?;
        if source.revoked() {
            return Err(tr("This source is revoked.", "Cette source est révoquée.").into());
        }
        validate(&spec, &source)?;
        if self.registry.rule(id)?.is_some() {
            return Err(tr_format!("The ID {id} is already used. Choose another one.", "L'identifiant {id} est déjà pris. Choisis-en un autre."));
        }
        let rule = TriggerRule {
            id: id.into(),
            versions: vec![TriggerVersion { revision: 1, created_ms: self.clock.now_ms(), spec }],
            state: TriggerState::Drafts,
            consecutive_failures: 0,
            day: None,
            day_runs: 0,
        };
        self.registry.save_rule(&rule)?;
        self.journal(Some(&source.id), Some(id), None, Event::Created)?;
        Ok(rule)
    }

    /// Une nouvelle version, après avoir vu `expected_revision`. La source reste celle de la règle
    /// et ne doit pas être révoquée ; une version identique n'est pas enregistrée. Une règle qui
    /// exécutait revient au mode brouillon : la nouvelle version demande sa propre activation.
    /// Tout refus précède la moindre écriture.
    pub fn edit(&mut self, id: &str, expected_revision: u32, spec: TriggerSpec) -> Result<TriggerRule, String> {
        let mut rule = self.existing_rule(id)?;
        if matches!(rule.state, TriggerState::Archived { .. }) {
            return Err(tr("An archived rule cannot be edited.", "Une règle archivée ne se modifie pas.").into());
        }
        let Some(current) = rule.latest().cloned() else { return Err(unknown_rule(id)) };
        if current.revision != expected_revision {
            return Err(tr_format!(
                "The rule changed (version {}). Review it first.",
                "La règle a changé (version {}). Relis-la d'abord.",
                current.revision
            ));
        }
        if spec.source != current.spec.source {
            return Err(tr(
                "A rule keeps its source: create a new rule for another source.",
                "Une règle garde sa source : crée une nouvelle règle pour une autre source.",
            )
            .into());
        }
        let source = self.existing_source(&spec.source)?;
        if source.revoked() {
            return Err(tr("This source is revoked.", "Cette source est révoquée.").into());
        }
        validate(&spec, &source)?;
        if spec == current.spec {
            return Err(tr("Nothing changed: no new version saved.", "Rien n'a changé : aucune nouvelle version enregistrée.").into());
        }
        let latest = current.revision;
        rule.versions.push(TriggerVersion { revision: latest + 1, created_ms: self.clock.now_ms(), spec });
        let was_running = matches!(rule.state, TriggerState::Runs { .. });
        if was_running {
            rule.state = TriggerState::Drafts;
        }
        self.registry.save_rule(&rule)?;
        self.journal(Some(&source.id), Some(id), None, Event::Edited)?;
        if was_running {
            self.journal(Some(&source.id), Some(id), None, Event::DraftsOnly)?;
        }
        Ok(rule)
    }

    /// Activation distincte de l'exécution bornée, après avoir vu la version `seen_revision`.
    /// Refusée si la source ne prouve pas une identité et une livraison stables, ou si l'hôte ne
    /// garantit pas l'admission.
    pub fn allow_runs(&mut self, id: &str, seen_revision: u32) -> Result<TriggerRule, String> {
        let mut rule = self.existing_rule(id)?;
        if matches!(rule.state, TriggerState::Archived { .. }) {
            return Err(tr("An archived rule cannot run.", "Une règle archivée ne s'exécute pas.").into());
        }
        let latest = rule.latest().ok_or_else(|| unknown_rule(id))?;
        if latest.revision != seen_revision {
            return Err(tr_format!("Review version {} before allowing runs.", "Relis la version {} avant d'autoriser l'exécution.", latest.revision));
        }
        let source = self.existing_source(&latest.spec.source)?;
        if source.revoked() {
            return Err(tr("This source is revoked: nothing can start from it.", "Cette source est révoquée : rien ne peut en partir.").into());
        }
        let g = self.provider.guarantees(&source);
        if let super::Proof::Unproven(reason) = &g.identity {
            return Err(reason.clone());
        }
        if let super::Proof::Unproven(reason) = &g.delivery {
            return Err(tr_format!(
                "This source has no stable delivery ID ({reason}): drafts and manual review only.",
                "Cette source n'a pas d'identifiant de livraison stable ({reason}) : brouillons et revue manuelle seulement."
            ));
        }
        if let Some(block) = schedule::check(&self.host.capability(), self.registry.profile()) {
            return Err(block.message());
        }
        rule.state = TriggerState::Runs { since_ms: self.clock.now_ms(), revision: seen_revision };
        rule.consecutive_failures = 0;
        self.registry.save_rule(&rule)?;
        self.journal(Some(&source.id), Some(id), None, Event::RunsAllowed)?;
        Ok(rule)
    }

    /// Retour au mode brouillon (ou reprise d'une règle suspendue en brouillon).
    pub fn drafts_only(&mut self, id: &str) -> Result<TriggerRule, String> {
        let mut rule = self.existing_rule(id)?;
        if matches!(rule.state, TriggerState::Archived { .. } | TriggerState::Drafts) {
            return Ok(rule);
        }
        rule.state = TriggerState::Drafts;
        self.registry.save_rule(&rule)?;
        let source = rule.latest().map(|v| v.spec.source.clone());
        self.journal(source.as_deref(), Some(id), None, Event::DraftsOnly)?;
        Ok(rule)
    }

    pub fn pause(&mut self, id: &str) -> Result<TriggerRule, String> {
        let mut rule = self.existing_rule(id)?;
        if rule.listening() {
            self.set_paused(&mut rule, TriggerPause::Manual)?;
        }
        Ok(rule)
    }

    pub fn archive(&mut self, id: &str) -> Result<TriggerRule, String> {
        let mut rule = self.existing_rule(id)?;
        if !matches!(rule.state, TriggerState::Archived { .. }) {
            rule.state = TriggerState::Archived { at_ms: self.clock.now_ms() };
            self.registry.save_rule(&rule)?;
            let source = rule.latest().map(|v| v.spec.source.clone());
            self.journal(source.as_deref(), Some(id), None, Event::Archived)?;
        }
        Ok(rule)
    }

    fn set_paused(&self, rule: &mut TriggerRule, reason: TriggerPause) -> Result<(), String> {
        rule.state = TriggerState::Paused { reason, since_ms: self.clock.now_ms() };
        self.registry.save_rule(rule)?;
        let source = rule.latest().map(|v| v.spec.source.clone());
        self.journal(source.as_deref(), Some(&rule.id), None, Event::Paused { reason })
    }

    // ---------- examen ----------

    /// Taille, installation, révocation, identité, schéma, version, type, ancienneté et boucle.
    fn screen(&self, raw: &RawDelivery) -> Result<(Source, Guarantees, Normalized), Rejection> {
        if raw.body.len() > BODY_MAX || raw.headers.len() > HEADERS_MAX || raw.headers.iter().any(|(k, v)| k.len() > HEADER_MAX || v.len() > HEADER_MAX) {
            return Err(reject(RejectReason::TooLarge));
        }
        if !valid_token(&raw.installation) {
            return Err(reject(RejectReason::UnknownOrigin));
        }
        let source = self
            .registry
            .sources()
            .into_iter()
            .filter(|s| s.connector == raw.connector && s.installation == raw.installation)
            .min_by_key(|s| s.revoked())
            .ok_or(reject(RejectReason::UnknownOrigin))?;
        if source.revoked() {
            return Err(reject(RejectReason::Revoked));
        }
        let guarantees = self.provider.guarantees(&source);
        if !guarantees.identity.proven() {
            return Err(reject(RejectReason::Unverifiable));
        }
        let signed = adapters::signed(raw).map_err(reject)?;
        if !self.provider.verify(&source, &signed.message, &signed.signature) {
            return Err(reject(RejectReason::Unverifiable));
        }
        let event = adapters::normalize(raw).map_err(reject)?;
        let now = self.clock.now_ms();
        let outside = |t: i64| now - t > STALE_AFTER_MS || t - now > CLOCK_SKEW_MS;
        let refuse = |reason| Rejection { reason, kind: Some(event.kind.clone()), mark: mark_of(raw, Some(&event)) };
        if outside(event.at_ms) || event.signed_ms.is_some_and(outside) {
            return Err(refuse(RejectReason::Stale));
        }
        let own = source.self_actor.as_deref().is_some_and(|me| !me.is_empty() && event.actor == me);
        if own || event.text.contains(MARKER) || event.fields.values().any(|v| v.contains(MARKER)) {
            return Err(refuse(RejectReason::Loop));
        }
        Ok((source, guarantees, event))
    }

    /// L'identité de livraison et la clé d'une règle : installation, livraison et règle.
    fn identity(source: &Source, g: &Guarantees, event: &Normalized, rule: &str) -> (String, bool, String) {
        let stable = g.delivery.proven() && event.delivery.is_some();
        let delivery = match (&event.delivery, stable) {
            (Some(id), true) => id.clone(),
            _ => {
                let fields = serde_json::to_vec(&event.fields).unwrap_or_default();
                format!("content:{}", &digest(&[event.kind.as_bytes(), event.subject.as_bytes(), &event.at_ms.to_be_bytes(), &fields])[..32])
            }
        };
        let key = format!("{rule}/{}", &digest(&[source.connector.as_str().as_bytes(), source.installation.as_bytes(), delivery.as_bytes(), rule.as_bytes()])[..32]);
        (delivery, stable, key)
    }

    fn intended(&self, rule: &TriggerRule, stable: bool) -> RuleVerdict {
        match rule.state {
            TriggerState::Drafts => RuleVerdict::Draft { held: None },
            TriggerState::Runs { .. } if !stable => RuleVerdict::Draft { held: Some(Held::NoStableId) },
            TriggerState::Runs { .. } => {
                let limits = rule.latest().map(|v| v.spec.limits).unwrap_or_default();
                if rule.day.as_deref() == Some(utc_day(self.clock.now_ms()).as_str()) && rule.day_runs >= limits.max_runs_per_day {
                    return RuleVerdict::Draft { held: Some(Held::DailyCap) };
                }
                match schedule::check(&self.host.capability(), self.registry.profile()) {
                    Some(block) => RuleVerdict::Draft { held: Some(Held::Host { block: HostHold::of(&block) }) },
                    None => RuleVerdict::Run,
                }
            }
            _ => RuleVerdict::Inactive,
        }
    }

    /// Ce que le service déciderait de `raw`, sans rien écrire.
    pub fn examine(&self, raw: &RawDelivery) -> Examination {
        let mut exam = Examination { connector: raw.connector, source: None, rejected: None, event: None, rules: Vec::new() };
        let (source, g, event) = match self.screen(raw) {
            Ok(ok) => ok,
            Err(r) => {
                exam.rejected = Some(r.reason);
                if matches!(r.reason, RejectReason::Stale | RejectReason::Loop) {
                    exam.event = adapters::normalize(raw).ok();
                }
                return exam;
            }
        };
        exam.source = Some(source.id.clone());
        for rule in self.registry.rules().into_iter().filter(|r| r.latest().is_some_and(|v| v.spec.source == source.id)) {
            let Some(version) = rule.latest() else { continue };
            let verdict = if !rule.listening() {
                RuleVerdict::Inactive
            } else if !version.spec.events.contains(&event.kind) || !version.spec.filter.iter().all(|c| c.matches(&event.fields)) {
                RuleVerdict::OutOfScope
            } else {
                let (_, stable, key) = Self::identity(&source, &g, &event, &rule.id);
                if self.registry.delivery(&key).ok().flatten().is_some() { RuleVerdict::Duplicate { key } } else { self.intended(&rule, stable) }
            };
            exam.rules.push((rule.id.clone(), verdict));
        }
        if !exam.rules.iter().any(|(_, v)| matches!(v, RuleVerdict::Draft { .. } | RuleVerdict::Run | RuleVerdict::Duplicate { .. })) {
            exam.rejected = Some(RejectReason::OutOfScope);
        }
        exam.event = Some(event);
        exam
    }

    // ---------- réception ----------

    /// Reçoit une livraison. `Ok` : le résultat est enregistré, la source peut être acquittée.
    /// `Err` : rien n'est acquitté, la source pourra renvoyer et la déduplication s'appliquera.
    pub fn receive(&mut self, raw: RawDelivery) -> Result<Ack, String> {
        let mut ack = Ack::default();
        if !self.recovered {
            ack.recovery = Some(self.recover());
        }
        let (source, g, event) = match self.screen(&raw) {
            Ok(ok) => ok,
            Err(r) => {
                ack.rejected = Some(r.reason);
                let source = self.registry.sources().into_iter().find(|s| s.connector == raw.connector && s.installation == raw.installation).map(|s| s.id);
                self.journal(source.as_deref(), None, None, Event::Rejected { reason: r.reason, connector: raw.connector, kind: r.kind, mark: r.mark })?;
                return Ok(ack);
            }
        };
        let mut matched = false;
        for rule in self.registry.rules().into_iter().filter(|r| r.listening() && r.latest().is_some_and(|v| v.spec.source == source.id)) {
            let Some(version) = rule.latest().cloned() else { continue };
            if !version.spec.events.contains(&event.kind) || !version.spec.filter.iter().all(|c| c.matches(&event.fields)) {
                continue;
            }
            matched = true;
            let (delivery_id, stable, key) = Self::identity(&source, &g, &event, &rule.id);
            let fields: BTreeMap<String, String> =
                event.fields.iter().filter(|(k, _)| version.spec.fields.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
            let retained = serde_json::to_vec(&fields).map_err(|e| e.to_string())?;
            let mut delivery = Delivery {
                key: key.clone(),
                rule: rule.id.clone(),
                revision: version.revision,
                source: source.id.clone(),
                source_revision: source.revision,
                connector: source.connector,
                installation: source.installation.clone(),
                delivery: delivery_id,
                stable,
                kind: event.kind.clone(),
                subject: event.subject.clone(),
                event_ms: event.at_ms,
                received_ms: self.clock.now_ms(),
                digest: digest(&[event.kind.as_bytes(), event.subject.as_bytes(), &retained]),
                actor: adapters::bounded(&event.actor),
                fields,
                repeats: 0,
                generation: self.host.capability().generation.unwrap_or_default(),
                decision: Decision::Recorded,
            };
            if !self.registry.reserve(&delivery)? {
                let mut known = self
                    .registry
                    .delivery(&key)?
                    .ok_or_else(|| tr_format!("{key} is unreadable: left as is.", "{key} est illisible : laissée en l'état."))?;
                known.repeats = known.repeats.saturating_add(1);
                self.registry.update(&known)?;
                self.journal(Some(&source.id), Some(&rule.id), Some(&key), Event::Duplicate { repeats: known.repeats })?;
                ack.duplicates.push(key);
                continue;
            }
            self.journal(Some(&source.id), Some(&rule.id), Some(&key), Event::Recorded)?;
            ack.recorded.push(key.clone());
            self.decide(&mut delivery, &mut ack)?;
        }
        if !matched {
            ack.rejected = Some(RejectReason::OutOfScope);
            self.journal(
                Some(&source.id),
                None,
                None,
                Event::Rejected { reason: RejectReason::OutOfScope, connector: raw.connector, kind: Some(event.kind.clone()), mark: mark_of(&raw, Some(&event)) },
            )?;
        }
        Ok(ack)
    }

    /// Essais et double : enregistre la livraison puis s'arrête, comme une coupure juste après
    /// l'écriture et avant toute décision.
    #[cfg(any(test, feature = "automation"))]
    pub fn record_only(&mut self, raw: RawDelivery) -> Result<Vec<String>, String> {
        let (source, g, event) = self.screen(&raw).map_err(|r| format!("{:?}", r.reason))?;
        let mut keys = Vec::new();
        for rule in self.registry.rules().into_iter().filter(|r| r.listening() && r.latest().is_some_and(|v| v.spec.source == source.id)) {
            let Some(version) = rule.latest().cloned() else { continue };
            if !version.spec.events.contains(&event.kind) || !version.spec.filter.iter().all(|c| c.matches(&event.fields)) {
                continue;
            }
            let (delivery_id, stable, key) = Self::identity(&source, &g, &event, &rule.id);
            let fields: BTreeMap<String, String> =
                event.fields.iter().filter(|(k, _)| version.spec.fields.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
            let delivery = Delivery {
                key: key.clone(),
                rule: rule.id.clone(),
                revision: version.revision,
                source: source.id.clone(),
                source_revision: source.revision,
                connector: source.connector,
                installation: source.installation.clone(),
                delivery: delivery_id,
                stable,
                kind: event.kind.clone(),
                subject: event.subject.clone(),
                event_ms: event.at_ms,
                received_ms: self.clock.now_ms(),
                digest: digest(&[event.kind.as_bytes(), event.subject.as_bytes()]),
                actor: adapters::bounded(&event.actor),
                fields,
                repeats: 0,
                generation: self.host.capability().generation.unwrap_or_default(),
                decision: Decision::Recorded,
            };
            if self.registry.reserve(&delivery)? {
                self.journal(Some(&source.id), Some(&rule.id), Some(&key), Event::Recorded)?;
                keys.push(key);
            }
        }
        Ok(keys)
    }

    /// La décision d'un événement enregistré : brouillon, ou première étape réservée puis admise.
    fn decide(&mut self, delivery: &mut Delivery, ack: &mut Ack) -> Result<(), String> {
        let source = self.existing_source(&delivery.source)?;
        let mut rule = self.existing_rule(&delivery.rule)?;
        let (sid, rid, key) = (source.id.clone(), rule.id.clone(), delivery.key.clone());
        if source.revoked() || source.revision != delivery.source_revision {
            delivery.decision = Decision::Cancelled { why: Stop::Revoked };
            self.registry.update(delivery)?;
            ack.cancelled.push(key.clone());
            return self.journal(Some(&sid), Some(&rid), Some(&key), Event::Cancelled { why: Stop::Revoked });
        }
        if !rule.listening() {
            delivery.decision = Decision::Cancelled { why: Stop::RuleStopped };
            self.registry.update(delivery)?;
            ack.cancelled.push(key.clone());
            return self.journal(Some(&sid), Some(&rid), Some(&key), Event::Cancelled { why: Stop::RuleStopped });
        }
        let Some(version) = rule.versions.iter().find(|v| v.revision == delivery.revision).or(rule.latest()).cloned() else {
            return Err(unknown_rule(&rid));
        };
        match self.intended(&rule, delivery.stable) {
            RuleVerdict::Run => {}
            verdict => {
                let held = match verdict {
                    RuleVerdict::Draft { held } => held,
                    _ => None,
                };
                let prompt = render_prompt(&version.spec.destination.prompt, &delivery.fields, &key);
                delivery.decision = Decision::Drafted { prompt, held };
                self.registry.update(delivery)?;
                ack.drafted.push(key.clone());
                return self.journal(Some(&sid), Some(&rid), Some(&key), Event::Drafted { held });
            }
        }
        let mut steps = vec![StepState::Waiting; 1 + version.spec.follow_ups.len()];
        steps[0] = StepState::Reserved;
        delivery.decision = Decision::Run { steps };
        self.registry.update(delivery)?;
        self.journal(Some(&sid), Some(&rid), Some(&key), Event::Reserved { step: 0 })?;
        let day = utc_day(self.clock.now_ms());
        if rule.day.as_deref() == Some(day.as_str()) {
            rule.day_runs += 1;
        } else {
            rule.day = Some(day);
            rule.day_runs = 1;
        }
        // Compté avant l'appel : une coupure ne libère jamais une exécution de plus.
        self.registry.save_rule(&rule)?;
        self.admit_step(delivery, &mut rule, &version, 0, ack)
    }

    fn admit_step(&mut self, delivery: &mut Delivery, rule: &mut TriggerRule, version: &TriggerVersion, index: usize, ack: &mut Ack) -> Result<(), String> {
        let (sid, rid, key) = (delivery.source.clone(), rule.id.clone(), delivery.key.clone());
        let step_key = delivery.step_key(index);
        let template = if index == 0 { version.spec.destination.prompt.clone() } else { version.spec.follow_ups[index - 1].clone() };
        let mut destination = version.spec.destination.clone();
        destination.prompt = render_prompt(&template, &delivery.fields, &key);
        let request = AdmissionRequest {
            key: step_key.clone(),
            rule: rid.clone(),
            revision: delivery.revision,
            civil: format!("{} · {}", delivery.kind, delivery.subject),
            at_ms: delivery.received_ms,
            destination,
            max_minutes: version.spec.limits.max_minutes,
        };
        let result = self.host.admit(&request);
        let Decision::Run { steps } = &mut delivery.decision else { return Ok(()) };
        let event = match result {
            Ok(receipt) => {
                steps[index] = StepState::Admitted { receipt };
                ack.admitted.push(step_key);
                Event::Admitted { step: index }
            }
            Err(AdmitError::Refused(reason)) => {
                steps[index] = StepState::Refused { reason };
                block_after(steps, index);
                ack.refused.push(step_key);
                Event::Refused { step: index }
            }
            Err(AdmitError::Uncertain(reason)) => {
                steps[index] = StepState::Uncertain { reason };
                block_after(steps, index);
                ack.uncertain.push(step_key);
                Event::Uncertain { step: index }
            }
        };
        self.registry.update(delivery)?;
        self.journal(Some(&sid), Some(&rid), Some(&key), event.clone())?;
        match event {
            Event::Uncertain { .. } => self.set_paused(rule, TriggerPause::Uncertain),
            Event::Refused { .. } => self.failed(rule),
            _ => Ok(()),
        }
    }

    fn failed(&self, rule: &mut TriggerRule) -> Result<(), String> {
        rule.consecutive_failures += 1;
        let threshold = rule.latest().map(|v| v.spec.limits.failure_threshold).unwrap_or(schedule::DEFAULT_FAILURE_THRESHOLD);
        if rule.consecutive_failures >= threshold && matches!(rule.state, TriggerState::Runs { .. }) {
            return self.set_paused(rule, TriggerPause::Failures { count: rule.consecutive_failures });
        }
        self.registry.save_rule(rule)
    }

    /// La fin d'une étape, rapportée par l'hôte. Réussie, l'étape suivante part si la source n'est
    /// pas révoquée et la règle exécute encore ; sinon les étapes dépendantes restent bloquées.
    pub fn finish(&mut self, key: &str, step: usize, status: RunStatus) -> Result<Ack, String> {
        let mut ack = Ack::default();
        let mut delivery = self.registry.delivery(key)?.ok_or_else(|| tr_format!("{key} was never recorded.", "{key} n'a jamais été enregistrée."))?;
        let mut rule = self.existing_rule(&delivery.rule)?;
        let source = self.existing_source(&delivery.source)?;
        let Decision::Run { steps } = &mut delivery.decision else {
            return Err(tr_format!("{key} has no run.", "{key} n'a pas d'exécution."));
        };
        let Some(StepState::Admitted { receipt }) = steps.get(step).cloned() else {
            return Err(tr_format!("Step {} of {key} is not running.", "L'étape {} de {key} ne travaille pas.", step + 1));
        };
        steps[step] = StepState::Finished { receipt, status };
        let next = step + 1;
        let why = match status {
            RunStatus::Succeeded if source.revoked() => Some(Stop::Revoked),
            RunStatus::Succeeded if !matches!(rule.state, TriggerState::Runs { .. }) => Some(Stop::RuleStopped),
            RunStatus::Succeeded => None,
            _ => Some(Stop::PreviousFailed),
        };
        let has_next = next < steps.len();
        match why {
            Some(why) => {
                for s in steps.iter_mut().skip(next).filter(|s| **s == StepState::Waiting) {
                    *s = StepState::Blocked { why };
                }
            }
            None if has_next => steps[next] = StepState::Reserved,
            None => {}
        }
        self.registry.update(&delivery)?;
        self.journal(Some(&source.id), Some(&rule.id), Some(key), Event::Finished { step, status })?;
        if let (Some(why), true) = (why, has_next) {
            self.journal(Some(&source.id), Some(&rule.id), Some(key), Event::Blocked { step: next, why })?;
        }
        match status {
            RunStatus::Succeeded => {
                rule.consecutive_failures = 0;
                self.registry.save_rule(&rule)?;
            }
            RunStatus::Failed => self.failed(&mut rule)?,
            RunStatus::Cancelled => {}
        }
        if why.is_none() && has_next {
            self.journal(Some(&source.id), Some(&rule.id), Some(key), Event::Reserved { step: next })?;
            let version = rule.versions.iter().find(|v| v.revision == delivery.revision).cloned().ok_or_else(|| unknown_rule(&rule.id))?;
            self.admit_step(&mut delivery, &mut rule, &version, next, &mut ack)?;
        }
        Ok(ack)
    }

    // ---------- reprise ----------

    /// Après une coupure, avant toute nouvelle décision : chaque événement enregistré sans
    /// décision est repris (la révocation et l'arrêt de la règle priment) ; chaque étape réservée
    /// sans reçu est relue auprès de l'hôte. Admission prouvée : reçu rattaché. Absence prouvée :
    /// close. Sinon : à vérifier, règle suspendue. Rien n'est jamais renvoyé.
    pub fn recover(&mut self) -> Recovery {
        self.recovered = true;
        let mut report = Recovery::default();
        for mut d in self.registry.deliveries() {
            let result = match d.decision.clone() {
                Decision::Recorded => {
                    let mut ack = Ack::default();
                    let r = self.journal(Some(&d.source), Some(&d.rule), Some(&d.key), Event::Resumed).and_then(|()| self.decide(&mut d, &mut ack));
                    if ack.cancelled.is_empty() {
                        report.resumed.push(d.key.clone());
                    } else {
                        report.cancelled.push(d.key.clone());
                    }
                    report.uncertain.extend(ack.uncertain);
                    r
                }
                Decision::Run { steps } => self.reconcile_steps(&mut d, steps, &mut report),
                _ => Ok(()),
            };
            if let Err(e) = result {
                report.errors.push(e);
            }
        }
        report
    }

    fn reconcile_steps(&mut self, d: &mut Delivery, mut steps: Vec<StepState>, report: &mut Recovery) -> Result<(), String> {
        let revoked = self.registry.source(&d.source)?.is_none_or(|s| s.revoked());
        let mut changed = false;
        let open = steps.iter().position(|s| matches!(s, StepState::Reserved | StepState::Uncertain { .. }));
        if let Some(index) = open {
            let step_key = d.step_key(index);
            let lookup = self.host.lookup(&step_key, d.received_ms);
            if lookup == Lookup::Unknown && steps[index] != StepState::Reserved {
                // Déjà à vérifier : rien de nouveau, jamais renvoyée.
                return Ok(());
            }
            let admitted = match lookup {
                Lookup::Admitted(receipt) => {
                    steps[index] = StepState::Admitted { receipt };
                    report.attached.push(step_key);
                    Some(true)
                }
                Lookup::Absent => {
                    steps[index] = StepState::Interrupted;
                    block_after(&mut steps, index);
                    report.interrupted.push(step_key);
                    Some(false)
                }
                Lookup::Unknown => {
                    let reason: String = tr("Interrupted before its receipt: check the thread.", "Interrompue avant son reçu : vérifie le fil.").into();
                    steps[index] = StepState::Uncertain { reason };
                    block_after(&mut steps, index);
                    report.uncertain.push(step_key);
                    None
                }
            };
            changed = true;
            self.journal(Some(&d.source), Some(&d.rule), Some(&d.key), Event::Reconciled { step: index, admitted })?;
            if admitted.is_none() {
                if let Some(mut rule) = self.registry.rule(&d.rule)?.filter(TriggerRule::listening) {
                    self.set_paused(&mut rule, TriggerPause::Uncertain)?;
                }
            }
        }
        if revoked {
            for s in steps.iter_mut().filter(|s| **s == StepState::Waiting) {
                *s = StepState::Blocked { why: Stop::Revoked };
                changed = true;
            }
        }
        if changed {
            d.decision = Decision::Run { steps };
            self.registry.update(d)?;
        }
        Ok(())
    }
}

fn block_after(steps: &mut [StepState], index: usize) {
    for s in steps.iter_mut().skip(index + 1).filter(|s| **s == StepState::Waiting) {
        *s = StepState::Blocked { why: Stop::PreviousFailed };
    }
}

impl<P: Provider, H: Host, C: Clock> super::Console for Dispatcher<P, H, C> {
    fn snapshot(&self) -> Snapshot {
        Dispatcher::snapshot(self)
    }
    fn now_ms(&self) -> i64 {
        Dispatcher::now_ms(self)
    }
    fn capability(&self) -> schedule::HostCapability {
        self.host.capability()
    }
    fn guarantees(&self, source: &Source) -> Guarantees {
        self.provider.guarantees(source)
    }
    fn sample(&self, sample: super::Sample, serial: u32) -> Option<RawDelivery> {
        let sources = self.registry.sources();
        let source = sources.iter().find(|s| s.connector == sample.connector() && !s.revoked()).or_else(|| sources.iter().find(|s| s.connector == sample.connector()))?;
        self.provider.synthetic(source, sample, self.clock.now_ms(), serial)
    }
    fn examine(&self, raw: &RawDelivery) -> Examination {
        Dispatcher::examine(self, raw)
    }
    fn receive(&mut self, raw: RawDelivery) -> Result<Ack, String> {
        Dispatcher::receive(self, raw)
    }
    fn create(&mut self, id: &str, spec: TriggerSpec) -> Result<TriggerRule, String> {
        Dispatcher::create(self, id, spec)
    }
    fn edit(&mut self, id: &str, expected_revision: u32, spec: TriggerSpec) -> Result<TriggerRule, String> {
        Dispatcher::edit(self, id, expected_revision, spec)
    }
    fn allow_runs(&mut self, id: &str, seen_revision: u32) -> Result<TriggerRule, String> {
        Dispatcher::allow_runs(self, id, seen_revision)
    }
    fn drafts_only(&mut self, id: &str) -> Result<TriggerRule, String> {
        Dispatcher::drafts_only(self, id)
    }
    fn revoke(&mut self, source: &str) -> Result<Revocation, String> {
        self.revoke_source(source)
    }
}
