//! US41 · Déclencheurs d'événements (pur). Le registre et les décisions appartiennent au service
//! (`inser_core::harness::triggers`) ; cette logique les met en mots, EN puis FR : motifs de refus
//! sans contenu, brouillon préparé distinct d'un travail effectivement admis, étapes bloquées,
//! aperçu des seuls champs admis et historique minimal ; formulaire d'une règle définie par
//! l'utilisateur (événement, filtre, destination, champs admis, bornes), validé comme le service.
use inser_core::harness::schedule::{Destination, RunMode, Zone, valid_id};
use inser_core::harness::triggers::{
    Ack, CONDITIONS_MAX, Condition, Connector, Decision, Delivery, EVENTS_MAX, Event, Examination, FIELDS_MAX, FOLLOW_UPS_MAX, Guarantees,
    Held, Normalized, Proof, Recovery, RejectReason, Revocation, RuleVerdict, Sample, Snapshot, Source, StepState, Stop, TriggerLimits,
    TriggerPause, TriggerRule, TriggerSpec, TriggerState, validate,
};
use inser_core::i18n::tr;
use inser_core::tr_format;

pub use super::rules::Tone;
use super::rules::{DEFAULT_ZONE, civil_when};

/// Ce qu'une valeur non admise montre à la place de son contenu.
pub const MASK: &str = "•••";

// ---------- motifs ----------

/// Un motif de refus, en clair et sans contenu.
pub fn reject_text(reason: RejectReason) -> &'static str {
    match reason {
        RejectReason::TooLarge => tr("Rejected: over the size limits.", "Refusé : au-delà des bornes de taille."),
        RejectReason::UnknownOrigin => tr("Rejected: unknown origin (no linked source).", "Refusé : origine inconnue (aucune source reliée)."),
        RejectReason::Revoked => tr("Rejected: the source is revoked.", "Refusé : la source est révoquée."),
        RejectReason::Unverifiable => tr("Rejected: signature missing or not verifiable.", "Refusé : signature absente ou non vérifiable."),
        RejectReason::Invalid => tr("Rejected: invalid content (schema).", "Refusé : contenu invalide (schéma)."),
        RejectReason::UnsupportedVersion => tr("Rejected: unsupported format version.", "Refusé : version de format non prise en charge."),
        RejectReason::UnexpectedType => tr("Rejected: event type not expected.", "Refusé : type d'événement non prévu."),
        RejectReason::Stale => tr("Rejected: too old or ahead of the clock.", "Refusé : trop ancien ou en avance sur l'horloge."),
        RejectReason::Loop => tr("Rejected: produced by Inser's own chain (loop).", "Refusé : produit par la chaîne d'Inser elle-même (boucle)."),
        RejectReason::OutOfScope => tr("Ignored: outside every rule's event and filter.", "Ignoré : hors des événements et du filtre de toute règle."),
    }
}

pub fn stop_text(why: Stop) -> &'static str {
    match why {
        Stop::Revoked => tr("the source was revoked", "la source a été révoquée"),
        Stop::RuleStopped => tr("the rule was paused or set back to drafts", "la règle a été suspendue ou remise en brouillon"),
        Stop::PreviousFailed => tr("the previous step has no successful receipt", "l'étape précédente n'a pas de reçu réussi"),
    }
}

/// Pourquoi un brouillon est retenu au lieu d'une exécution.
pub fn held_text(held: Held) -> String {
    match held {
        Held::NoStableId => tr(
            "No stable delivery ID: kept as a draft for manual review.",
            "Pas d'identifiant de livraison stable : gardé en brouillon pour revue manuelle.",
        )
        .into(),
        Held::DailyCap => tr("Daily run cap reached: kept as a draft.", "Plafond quotidien atteint : gardé en brouillon.").into(),
        Held::Host { block } => tr_format!("Not started: {}", "Non lancé : {}", block.message()),
    }
}

// ---------- livraisons ----------

/// La nature d'une livraison admise, pour distinguer brouillon et travail admis (T211).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Enregistrée, décision en attente de reprise.
    Pending,
    /// Brouillon préparé : aucune session ouverte.
    Draft,
    /// Au moins une étape admise par l'hôte, avec reçu.
    Admitted,
    /// Exécution demandée sans reçu : réservée, refusée, interrompue ou à vérifier.
    NotAdmitted,
    Cancelled,
}

pub fn kind_of(d: &Delivery) -> Kind {
    match &d.decision {
        Decision::Recorded => Kind::Pending,
        Decision::Drafted { .. } => Kind::Draft,
        Decision::Cancelled { .. } => Kind::Cancelled,
        Decision::Run { steps } => {
            if steps.iter().any(|s| matches!(s, StepState::Admitted { .. } | StepState::Finished { .. })) {
                Kind::Admitted
            } else {
                Kind::NotAdmitted
            }
        }
    }
}

pub fn kind_tag(kind: Kind) -> &'static str {
    match kind {
        Kind::Pending => tr("recorded", "enregistré"),
        Kind::Draft => tr("draft", "brouillon"),
        Kind::Admitted => tr("run admitted", "exécution admise"),
        Kind::NotAdmitted => tr("not admitted", "non admise"),
        Kind::Cancelled => tr("cancelled", "annulé"),
    }
}

/// L'état d'une étape, en une ligne.
pub fn step_text(index: usize, step: &StepState) -> (Tone, String) {
    let n = index + 1;
    match step {
        StepState::Waiting => (Tone::Muted, tr_format!("Step {n}: waits for the previous receipt.", "Étape {n} : attend le reçu précédent.")),
        StepState::Reserved => (Tone::Warn, tr_format!("Step {n}: reserved, waiting for the host's receipt.", "Étape {n} : réservée, en attente du reçu de l'hôte.")),
        StepState::Admitted { .. } => (Tone::Ok, tr_format!("Step {n}: admitted by the host, running.", "Étape {n} : admise par l'hôte, en cours.")),
        StepState::Finished { status, .. } => {
            let (tone, word) = match status {
                inser_core::harness::schedule::RunStatus::Succeeded => (Tone::Ok, tr("succeeded", "réussie")),
                inser_core::harness::schedule::RunStatus::Failed => (Tone::Error, tr("failed", "échouée")),
                inser_core::harness::schedule::RunStatus::Cancelled => (Tone::Muted, tr("cancelled", "annulée")),
            };
            (tone, tr_format!("Step {n}: {word}.", "Étape {n} : {word}."))
        }
        StepState::Refused { .. } => (Tone::Error, tr_format!("Step {n}: refused by the host, nothing started.", "Étape {n} : refusée par l'hôte, rien n'est parti.")),
        StepState::Uncertain { .. } => {
            (Tone::Error, tr_format!("Step {n}: effect unknown, never retried. Check the thread.", "Étape {n} : effet inconnu, jamais répétée. Vérifie le fil."))
        }
        StepState::Interrupted => (
            Tone::Muted,
            tr_format!("Step {n}: interrupted before admission; the host confirmed nothing started.", "Étape {n} : interrompue avant l'admission ; l'hôte a confirmé que rien n'est parti."),
        ),
        StepState::Blocked { why } => (Tone::Warn, tr_format!("Step {n}: blocked, {}.", "Étape {n} : bloquée, {}.", stop_text(*why))),
    }
}

/// La décision d'une livraison, en une ligne, et son ton : états distincts.
pub fn decision_line(d: &Delivery) -> (Tone, String) {
    match &d.decision {
        Decision::Recorded => (Tone::Warn, tr("Recorded before acknowledgement; decision resumes after restart.", "Enregistré avant l'acquittement ; décision reprise au redémarrage.").into()),
        Decision::Drafted { held: None, .. } => (Tone::Ok, tr("Draft prepared · no session opened.", "Brouillon préparé · aucune session ouverte.").into()),
        Decision::Drafted { held: Some(held), .. } => (Tone::Warn, format!("{} {}", tr("Draft prepared · no session opened.", "Brouillon préparé · aucune session ouverte."), held_text(*held))),
        Decision::Cancelled { why } => (Tone::Muted, tr_format!("Cancelled before any start: {}.", "Annulé avant tout départ : {}.", stop_text(*why))),
        Decision::Run { steps } => {
            let lines: Vec<(Tone, String)> = steps.iter().enumerate().map(|(i, s)| step_text(i, s)).collect();
            let tone = lines.iter().map(|(t, _)| *t).find(|t| *t == Tone::Error).or_else(|| lines.first().map(|(t, _)| *t)).unwrap_or(Tone::Muted);
            (tone, lines.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join(" "))
        }
    }
}

/// « Répétée 2 fois, sans effet ».
pub fn repeats_text(n: u32) -> Option<String> {
    match n {
        0 => None,
        1 => Some(tr("Repeated once, no effect.", "Répétée une fois, sans effet.").into()),
        n => Some(tr_format!("Repeated {n} times, no effect.", "Répétée {n} fois, sans effet.")),
    }
}

// ---------- règles et sources ----------

/// L'étiquette d'état d'une règle.
pub fn state_tag(rule: &TriggerRule) -> (Tone, &'static str) {
    match rule.state {
        TriggerState::Drafts => (Tone::Muted, tr("drafts only", "brouillons seulement")),
        TriggerState::Runs { .. } => (Tone::Ok, tr("bounded runs allowed", "exécution bornée autorisée")),
        TriggerState::Paused { .. } => (Tone::Warn, tr("paused", "suspendue")),
        TriggerState::Archived { .. } => (Tone::Muted, tr("archived", "archivée")),
    }
}

pub fn pause_text(reason: TriggerPause) -> String {
    match reason {
        TriggerPause::Manual => tr("Paused.", "Suspendue.").into(),
        TriggerPause::Failures { count } => tr_format!("Paused after {count} consecutive failures.", "Suspendue après {count} échecs consécutifs."),
        TriggerPause::Uncertain => tr(
            "Paused: a step's effect is unknown. Check its thread before allowing runs again.",
            "Suspendue : l'effet d'une étape est inconnu. Vérifie son fil avant de réautoriser l'exécution.",
        )
        .into(),
    }
}

/// « conclusion = failure · repository = acme/api » ; vide : tout événement prévu.
pub fn filter_text(filter: &[Condition]) -> String {
    if filter.is_empty() {
        return tr("no filter: every expected event", "sans filtre : tout événement prévu").into();
    }
    filter
        .iter()
        .map(|c| match c.value.strip_suffix('*') {
            Some(prefix) => tr_format!("{} starts with {prefix}", "{} commence par {prefix}", c.field),
            None => format!("{} = {}", c.field, c.value),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn connector_label(c: Connector) -> &'static str {
    c.label()
}

/// Une source, son état et ses garanties prouvées.
pub fn source_line(source: &Source, g: &Guarantees) -> (Tone, String) {
    if source.revoked() {
        return (Tone::Muted, tr_format!("{} · revoked: nothing is received or started from it.", "{} · révoquée : plus rien n'en est reçu ni lancé.", source.label));
    }
    let identity = match &g.identity {
        Proof::Proven => tr("signature checked", "signature vérifiée").to_string(),
        Proof::Unproven(why) => tr_format!("signature not proven ({why})", "signature non prouvée ({why})"),
    };
    let delivery = match &g.delivery {
        Proof::Proven => tr("stable delivery ID", "identifiant de livraison stable").to_string(),
        Proof::Unproven(why) => tr_format!("no stable delivery ID ({why}): drafts only", "pas d'identifiant de livraison stable ({why}) : brouillons seulement"),
    };
    let tone = if g.identity.proven() && g.delivery.proven() { Tone::Ok } else { Tone::Warn };
    (tone, format!("{} · {} · {identity} · {delivery}", connector_label(source.connector), source.label))
}

// ---------- formulaire ----------

/// Le formulaire d'une version de règle, en texte saisissable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerDraft {
    pub id: String,
    pub name: String,
    /// La source visée : choisie à la création, fixe ensuite.
    pub source: String,
    /// Types d'événements séparés par des virgules ou des espaces.
    pub events: String,
    /// Conditions `champ=valeur` séparées par `;` (préfixe : valeur finissant par `*`).
    pub filter: String,
    /// Champs admis séparés par des virgules ou des espaces.
    pub fields: String,
    pub project: String,
    pub prompt: String,
    pub engine: String,
    pub model: String,
    pub mode: RunMode,
    /// Étapes dépendantes ; une case vide est ignorée.
    pub follow_ups: [String; FOLLOW_UPS_MAX],
    pub max_runs_per_day: String,
    pub max_minutes: String,
    pub failure_threshold: String,
    /// La version vue, pour une modification.
    pub revision: Option<u32>,
}

/// Une nouvelle règle sur `source` : premier événement prévu, aucun champ admis d'office, Plan,
/// bornes par défaut.
pub fn new_trigger_draft(source: &Source, project: &str, engine: &str) -> TriggerDraft {
    let limits = TriggerLimits::default();
    TriggerDraft {
        id: String::new(),
        name: String::new(),
        source: source.id.clone(),
        events: source.connector.events().first().map(|e| (*e).to_string()).unwrap_or_default(),
        filter: String::new(),
        fields: String::new(),
        project: project.into(),
        prompt: String::new(),
        engine: engine.into(),
        model: String::new(),
        mode: RunMode::Plan,
        follow_ups: Default::default(),
        max_runs_per_day: limits.max_runs_per_day.to_string(),
        max_minutes: limits.max_minutes.to_string(),
        failure_threshold: limits.failure_threshold.to_string(),
        revision: None,
    }
}

/// Le formulaire de la dernière version d'une règle (version vue gardée).
pub fn draft_of_trigger(rule: &TriggerRule) -> TriggerDraft {
    let Some(version) = rule.latest() else {
        return TriggerDraft { id: rule.id.clone(), ..new_trigger_draft(&placeholder_source(), "", "") };
    };
    let s = &version.spec;
    let mut follow_ups: [String; FOLLOW_UPS_MAX] = Default::default();
    for (slot, prompt) in follow_ups.iter_mut().zip(&s.follow_ups) {
        *slot = prompt.clone();
    }
    TriggerDraft {
        id: rule.id.clone(),
        name: s.name.clone(),
        source: s.source.clone(),
        events: s.events.join(", "),
        filter: s.filter.iter().map(|c| format!("{}={}", c.field, c.value)).collect::<Vec<_>>().join("; "),
        fields: s.fields.join(", "),
        project: s.destination.project.clone(),
        prompt: s.destination.prompt.clone(),
        engine: s.destination.engine.clone(),
        model: s.destination.model.clone().unwrap_or_default(),
        mode: s.destination.mode,
        follow_ups,
        max_runs_per_day: s.limits.max_runs_per_day.to_string(),
        max_minutes: s.limits.max_minutes.to_string(),
        failure_threshold: s.limits.failure_threshold.to_string(),
        revision: Some(version.revision),
    }
}

fn placeholder_source() -> Source {
    Source {
        id: String::new(),
        connector: Connector::Webhook,
        installation: String::new(),
        label: String::new(),
        self_actor: None,
        revision: 0,
        state: inser_core::harness::triggers::SourceState::Linked,
    }
}

/// Une liste séparée par des virgules ou des espaces, sans doublon, dans l'ordre saisi.
fn list_of(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in text.split(|c: char| c == ',' || c.is_whitespace()).map(str::trim).filter(|s| !s.is_empty()) {
        if !out.iter().any(|x| x == item) {
            out.push(item.to_string());
        }
    }
    out
}

/// Les conditions `champ=valeur` séparées par `;` ou des retours à la ligne.
pub fn parse_filter(text: &str) -> Result<Vec<Condition>, String> {
    text.split([';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|segment| match segment.split_once('=') {
            Some((field, value)) if !field.trim().is_empty() && !value.trim().is_empty() => {
                Ok(Condition { field: field.trim().into(), value: value.trim().into() })
            }
            _ => Err(tr_format!("{segment} is not a condition field=value.", "{segment} n'est pas une condition champ=valeur.")),
        })
        .collect()
}

fn number(text: &str, label: &str) -> Result<u32, String> {
    text.trim().parse::<u32>().map_err(|_| tr_format!("{label}: enter a whole number.", "{label} : saisis un nombre entier."))
}

/// La version saisie, validée comme le service la validera (même [`validate`]). Une source
/// révoquée est refusée : rien n'en part, rien n'est envoyé.
pub fn trigger_spec_of(d: &TriggerDraft, source: &Source) -> Result<TriggerSpec, String> {
    if source.revoked() {
        return Err(tr("This source is revoked: nothing starts from it.", "Cette source est révoquée : plus rien n'en part.").into());
    }
    if d.revision.is_none() && !valid_id(d.id.trim()) {
        return Err(tr(
            "Use a–z, 0–9 and hyphens for the rule ID, starting with a letter, 40 characters at most.",
            "L'identifiant de règle utilise a-z, 0-9 et -, commence par une lettre, 40 caractères au plus.",
        )
        .into());
    }
    let spec = TriggerSpec {
        name: d.name.trim().into(),
        source: d.source.clone(),
        events: list_of(&d.events),
        filter: parse_filter(&d.filter)?,
        fields: list_of(&d.fields),
        destination: Destination {
            project: d.project.trim().into(),
            prompt: d.prompt.clone(),
            engine: d.engine.trim().into(),
            model: Some(d.model.trim().to_string()).filter(|m| !m.is_empty()),
            mode: d.mode,
        },
        follow_ups: d.follow_ups.iter().filter(|p| !p.trim().is_empty()).cloned().collect(),
        limits: TriggerLimits {
            max_runs_per_day: number(&d.max_runs_per_day, tr("Runs per day", "Exécutions par jour"))?,
            max_minutes: number(&d.max_minutes, tr("Minutes per run", "Minutes par exécution"))?,
            failure_threshold: number(&d.failure_threshold, tr("Failure threshold", "Seuil d'échecs"))?,
        },
    };
    validate(&spec, source)?;
    Ok(spec)
}

/// Les événements qu'une règle de ce connecteur peut viser.
pub fn allowed_events_text(c: Connector) -> String {
    if c.open_schema() {
        return tr_format!(
            "Free event types: A–Z, a–z, 0–9, . _ - ({EVENTS_MAX} at most)",
            "Types libres : A–Z, a–z, 0–9, . _ - ({EVENTS_MAX} au plus)"
        );
    }
    tr_format!("Expected events: {}", "Événements prévus : {}", c.events().join(", "))
}

/// Les champs qu'une règle de ce connecteur peut admettre, filtrer et insérer (`{champ}`).
pub fn allowed_fields_text(c: Connector) -> String {
    if c.open_schema() {
        return tr_format!(
            "Free fields: a–z, 0–9, _ and subject ({FIELDS_MAX} at most, {CONDITIONS_MAX} filter conditions)",
            "Champs libres : a–z, 0–9, _ et subject ({FIELDS_MAX} au plus, {CONDITIONS_MAX} conditions de filtre)"
        );
    }
    tr_format!("Fields that can be allowed: {}", "Champs admissibles : {}", c.fields().join(", "))
}

/// Ce que l'enregistrement fera de l'état : création en brouillon, modification d'une règle qui
/// exécutait remise en brouillon, sinon état gardé. Jamais d'activation.
pub fn save_note(rule: Option<&TriggerRule>) -> String {
    let Some(rule) = rule else {
        return tr(
            "Saved in drafts only: each matching event prepares a draft and opens no session. Bounded runs need a separate approval.",
            "Enregistrée en brouillons seulement : chaque événement retenu prépare un brouillon, sans session. L'exécution bornée demande une autorisation distincte.",
        )
        .into();
    };
    let next = rule.latest().map_or(1, |v| v.revision + 1);
    match rule.state {
        TriggerState::Runs { .. } => tr_format!(
            "Saving creates version {next} and sets the rule back to drafts only. Allow bounded runs again after review.",
            "Enregistrer crée la version {next} et remet la règle en brouillons seulement. Réautorise l'exécution après relecture."
        ),
        _ => tr_format!(
            "Saving creates version {next}. The rule stays “{}”; nothing starts from this edit.",
            "Enregistrer crée la version {next}. La règle reste « {} » ; rien ne part de cette modification.",
            state_tag(rule).1
        ),
    }
}

/// Le bilan d'un enregistrement.
pub fn saved_text(rule: &TriggerRule, created: bool) -> String {
    let id = &rule.id;
    if created {
        return tr_format!(
            "{id}: rule created in drafts only. Nothing starts until you allow bounded runs.",
            "{id} : règle créée en brouillons seulement. Rien ne part avant ton autorisation."
        );
    }
    let revision = rule.latest().map_or(0, |v| v.revision);
    tr_format!("{id}: version {revision} saved · {}.", "{id} : version {revision} enregistrée · {}.", state_tag(rule).1)
}

// ---------- aperçu ----------

/// Un champ d'un échantillon : valeur montrée s'il est admis, masquée sinon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLine {
    pub name: String,
    pub value: String,
    pub allowed: bool,
}

/// L'échantillon expurgé : chaque champ extrait, sa valeur seulement s'il est admis (T211, T213).
pub fn field_preview(event: &Normalized, allowed: &[String]) -> Vec<FieldLine> {
    event
        .fields
        .iter()
        .map(|(name, value)| {
            let ok = allowed.contains(name);
            FieldLine { name: name.clone(), value: if ok { value.clone() } else { MASK.into() }, allowed: ok }
        })
        .collect()
}

/// Le verdict simulé pour une règle.
pub fn verdict_text(verdict: &RuleVerdict) -> (Tone, String) {
    match verdict {
        RuleVerdict::OutOfScope => (Tone::Muted, reject_text(RejectReason::OutOfScope).into()),
        RuleVerdict::Duplicate { .. } => (Tone::Muted, tr("Already received: a repeat, no effect.", "Déjà reçu : une répétition, sans effet.").into()),
        RuleVerdict::Draft { held: None } => (Tone::Ok, tr("Would prepare a draft (no session).", "Préparerait un brouillon (aucune session).").into()),
        RuleVerdict::Draft { held: Some(h) } => (Tone::Warn, format!("{} {}", tr("Would prepare a draft (no session).", "Préparerait un brouillon (aucune session)."), held_text(*h))),
        RuleVerdict::Run => (Tone::Ok, tr("Would start one bounded run, step 1 only.", "Lancerait une exécution bornée, étape 1 seulement.").into()),
        RuleVerdict::Inactive => (Tone::Muted, tr("Rule paused or archived: ignored.", "Règle suspendue ou archivée : ignoré.").into()),
    }
}

/// Le résumé d'une simulation : le motif de refus, ou le verdict de chaque règle de la source.
pub fn examination_lines(exam: &Examination) -> Vec<(Option<String>, Tone, String)> {
    let admitted = exam.rules.iter().any(|(_, v)| matches!(v, RuleVerdict::Draft { .. } | RuleVerdict::Run | RuleVerdict::Duplicate { .. }));
    match exam.rejected {
        Some(reason) if !admitted => vec![(None, if reason == RejectReason::OutOfScope { Tone::Muted } else { Tone::Error }, reject_text(reason).into())],
        _ => exam.rules.iter().map(|(id, v)| {
            let (tone, text) = verdict_text(v);
            (Some(id.clone()), tone, text)
        }).collect(),
    }
}

/// Le bilan d'une réception.
pub fn ack_text(ack: &Ack) -> String {
    let mut parts = Vec::new();
    if let Some(r) = &ack.recovery
        && r.resumed.len() + r.attached.len() + r.interrupted.len() + r.uncertain.len() + r.cancelled.len() > 0
    {
        parts.push(recovery_text(r));
    }
    if let Some(reason) = ack.rejected.filter(|_| ack.recorded.is_empty() && ack.duplicates.is_empty()) {
        parts.push(reject_text(reason).into());
    } else {
        parts.push(tr_format!(
            "Recorded before acknowledgement: {} new · {} repeat(s) · {} draft(s) · {} run(s) admitted",
            "Enregistré avant l'acquittement : {} nouveau(x) · {} répétition(s) · {} brouillon(s) · {} exécution(s) admise(s)",
            ack.recorded.len(),
            ack.duplicates.len(),
            ack.drafted.len(),
            ack.admitted.len()
        ));
        if !ack.uncertain.is_empty() {
            parts.push(tr_format!("{} to check", "{} à vérifier", ack.uncertain.len()));
        }
        if !ack.refused.is_empty() {
            parts.push(tr_format!("{} refused by the host", "{} refusée(s) par l'hôte", ack.refused.len()));
        }
    }
    parts.join(" · ")
}

pub fn recovery_text(r: &Recovery) -> String {
    let mut text = tr_format!(
        "Restart reconciled before any start: {} resumed · {} receipt(s) attached · {} interrupted · {} to check · {} cancelled",
        "Redémarrage réconcilié avant tout départ : {} repris · {} reçu(s) rattaché(s) · {} interrompu(s) · {} à vérifier · {} annulé(s)",
        r.resumed.len(),
        r.attached.len(),
        r.interrupted.len(),
        r.uncertain.len(),
        r.cancelled.len()
    );
    if !r.errors.is_empty() {
        text.push_str(&tr_format!(" · {} error(s)", " · {} erreur(s)", r.errors.len()));
    }
    text
}

pub fn revocation_text(source: &str, r: &Revocation) -> String {
    tr_format!(
        "{source} revoked: {} pending event(s) cancelled, {} dependent step(s) blocked. Nothing new starts from it.",
        "{source} révoquée : {} événement(s) en attente annulé(s), {} étape(s) dépendante(s) bloquée(s). Plus rien n'en part.",
        r.cancelled.len(),
        r.blocked.len()
    )
}

/// Le libellé d'une livraison de recette.
pub fn sample_label(sample: Sample) -> &'static str {
    match sample {
        Sample::GithubCiFailure => tr("GitHub · CI failure (fixed delivery ID)", "GitHub · échec de CI (livraison fixe)"),
        Sample::GithubCiSuccess => tr("GitHub · CI success (outside filter)", "GitHub · CI réussie (hors filtre)"),
        Sample::LinearBug => tr("Linear · bug ticket", "Linear · ticket bug"),
        Sample::SlackMention => tr("Slack · mention in #ops", "Slack · mention dans #ops"),
        Sample::WebhookDeploy => tr("Webhook · failed deployment", "Webhook · déploiement échoué"),
        Sample::WebhookNoId => tr("Webhook · without delivery ID", "Webhook · sans identifiant de livraison"),
        Sample::WebhookStale => tr("Webhook · two hours old", "Webhook · vieux de deux heures"),
        Sample::WebhookLoop => tr("Webhook · produced by Inser (loop)", "Webhook · produit par Inser (boucle)"),
        Sample::WebhookForged => tr("Webhook · wrong signature", "Webhook · signature fausse"),
        Sample::WebhookMalformed => tr("Webhook · invalid schema", "Webhook · schéma invalide"),
        Sample::UnknownOrigin => tr("GitHub · unlinked installation", "GitHub · installation non reliée"),
    }
}

// ---------- historique ----------

/// « mer. 16 déc., 09:40 » à Paris.
pub fn when_text(ms: i64) -> String {
    match Zone::parse(DEFAULT_ZONE) {
        Ok(zone) => civil_when(&zone.civil_of(ms).format("%Y%m%dT%H%M").to_string()),
        Err(_) => ms.to_string(),
    }
}

/// Une ligne d'historique : livraison admise ou refus, jamais de contenu libre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryLine {
    pub at_ms: i64,
    pub when: String,
    pub tone: Tone,
    /// « ci-echecs · workflow_run.completed · acme/api · CI #128 », ou le connecteur d'un refus.
    pub title: String,
    pub tag: &'static str,
    pub text: String,
    pub key: Option<String>,
}

/// L'historique minimal, le plus récent d'abord : livraisons et refus (`limit` lignes au plus).
pub fn history(snapshot: &Snapshot, limit: usize) -> Vec<HistoryLine> {
    // L'ordre de réception : la position de l'enregistrement dans le journal (sinon : avant tout).
    let recorded = |key: &str| snapshot.journal.iter().position(|e| e.event == Event::Recorded && e.key.as_deref() == Some(key));
    let mut lines: Vec<(Option<usize>, HistoryLine)> = snapshot
        .deliveries
        .iter()
        .map(|d| {
            let (tone, mut text) = decision_line(d);
            if let Some(r) = repeats_text(d.repeats) {
                text = format!("{text} {r}");
            }
            let line = HistoryLine {
                at_ms: d.received_ms,
                when: when_text(d.received_ms),
                tone,
                title: format!("{} · {} · {}", d.rule, d.kind, d.subject),
                tag: kind_tag(kind_of(d)),
                text,
                key: Some(d.key.clone()),
            };
            (recorded(&d.key), line)
        })
        .collect();
    lines.extend(snapshot.journal.iter().enumerate().filter_map(|(i, e)| {
        let Event::Rejected { reason, connector, kind, .. } = &e.event else { return None };
        let title = match kind {
            Some(kind) => format!("{} · {kind}", connector_label(*connector)),
            None => connector_label(*connector).to_string(),
        };
        let tone = if *reason == RejectReason::OutOfScope { Tone::Muted } else { Tone::Error };
        let line = HistoryLine { at_ms: e.at_ms, when: when_text(e.at_ms), tone, title, tag: tr("rejected", "refusé"), text: reject_text(*reason).into(), key: None };
        Some((Some(i), line))
    }));
    lines.sort_by(|(ia, a), (ib, b)| b.at_ms.cmp(&a.at_ms).then(ib.cmp(ia)));
    lines.into_iter().take(limit).map(|(_, line)| line).collect()
}

#[cfg(test)]
mod tests;
