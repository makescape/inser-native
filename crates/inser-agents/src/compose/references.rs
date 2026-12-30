//! Références consultables (US08, lot 02 « Du code au brouillon de revue ») : un passage d'un
//! message d'un autre fil, ou une pull request, joint au brouillon comme une pièce typée
//! (`"type":"reference"`, `"v":1`, ou `"v":2` avec consigne) à côté des extraits de travail ([`super::excerpts`]).
//!
//! Une référence porte son type, le profil du harness, son origine, son projet, l'identifiant
//! stable de sa source (fil et numéro de message, ou hôte, dépôt et numéro de PR), la version lue
//! et l'extrait relu. Le titre n'est qu'un libellé : il ne sert jamais de clé.
//!
//! - **Validation au dernier moment** : l'accès, la version et l'accord de transfert sont vérifiés
//!   à l'ajout puis à chaque envoi par un [`SourceReader`] ; une copie gardée ne part jamais sans
//!   cette relecture. Une source révoquée, devenue privée ou illisible bloque l'envoi.
//! - **Lecture stricte** : un message lu est un seul message (jamais l'historique du fil) ; une PR
//!   lue donne seulement ses informations approuvées (titre, état, base, tête), sans corps,
//!   commentaires ni commits.
//! - **Accord de transfert** : une source d'un autre projet ou archivée exige un accord lié à son
//!   origine, son projet, sa version et au projet du brouillon ; tout changement l'invalide.
//! - **Lien seul** : une URL de PR valide donne une référence simple qui ne lit rien et ne
//!   transmet que le lien, annoncé comme non lu.
//!
//! Logique pure ; l'état (ordre durable, version vue) est dans [`super::drafts`].

use std::ops::Range;

use inser_core::i18n::tr;
use inser_core::session_panel::forge::ForgeKind;
use inser_core::session_panel::pr_link::{PrRef, gitlab::mr_from_url};
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use super::attachments::format_size;
use super::excerpts::{EXCERPT_MAX_BYTES, Instruction, digest, prepare};

pub mod sent;

/// Type d'une pièce de référence dans le format gardé.
pub const REFERENCE_TYPE: &str = "reference";
/// Version du format d'une référence.
pub const REFERENCE_V: u32 = 1;
/// Un lecteur qui ignore la consigne doit conserver la pièce sans l’envoyer.
pub(super) const REFERENCE_WITH_INSTRUCTION: u32 = 2;
/// Même plafond que le champ de commentaire d’une citation dans T3 Code, en unités UTF-16.
const INSTRUCTION_LIMIT: usize = 8_000;
/// Plafond d'un passage cité, après masquage (le même que celui d'un extrait).
pub const QUOTE_MAX_BYTES: usize = EXCERPT_MAX_BYTES;
/// Un libellé (titre de fil ou de PR) est coupé au-delà.
const LABEL_MAX_CHARS: usize = 200;

// --- Clés ------------------------------------------------------------------------------------

/// Une pull request : hôte de la forge, propriétaire, dépôt et numéro.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullKey {
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub number: u64,
    /// GitLab : une merge request, dont `owner` peut contenir des sous-groupes.
    #[serde(default, skip_serializing_if = "ForgeKind::is_github")]
    pub forge: ForgeKind,
}

impl PullKey {
    fn merge_request(&self) -> Option<PrRef> {
        PrRef::gitlab(&self.host, &format!("{}/{}", self.owner, self.repo), self.number)
    }

    pub fn url(&self) -> String {
        match self.forge {
            ForgeKind::GitHub => format!("https://{}/{}/{}/pull/{}", self.host, self.owner, self.repo, self.number),
            ForgeKind::GitLab => format!("https://{}/{}/{}/-/merge_requests/{}", self.host, self.owner, self.repo, self.number),
        }
    }

    /// `propriétaire/dépôt#12`, ou `groupe/projet!12`.
    pub fn label(&self) -> String {
        format!("{}/{}{}{}", self.owner, self.repo, self.forge.mark(), self.number)
    }

    fn valid(&self) -> bool {
        if self.forge == ForgeKind::GitLab {
            return self.merge_request().is_some();
        }
        valid_host(&self.host) && valid_segment(&self.owner) && valid_segment(&self.repo) && (1..=u64::from(u32::MAX)).contains(&self.number)
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.contains('.')
        && !host.starts_with(['.', '-'])
        && host.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.'))
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Une URL de pull request (`https://hôte/propriétaire/dépôt/pull/12`, suivie au plus de
/// `/files`, `/commits` ou `/checks`, d'une requête ou d'une ancre). Rien n'est lu : seule la
/// forme est vérifiée. Identifiants, ports et chemins inattendus sont refusés. Une URL de merge request
/// (`…/-/merge_requests/12`) aussi.
pub fn parse_pull_url(text: &str) -> Option<PullKey> {
    if let Some(mr) = mr_from_url(text) {
        return Some(PullKey { host: mr.host, owner: mr.owner, repo: mr.repo, number: mr.number, forge: ForgeKind::GitLab });
    }
    let rest = text.trim().strip_prefix("https://")?;
    let rest = rest.split(['#', '?']).next()?;
    let mut parts = rest.split('/');
    let host = parts.next()?.to_ascii_lowercase();
    let (owner, repo) = (parts.next()?, parts.next()?);
    if parts.next()? != "pull" {
        return None;
    }
    let number = parts.next()?;
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) || number.starts_with('0') {
        return None;
    }
    let tail: Vec<&str> = parts.collect();
    let tail_ok = match tail.as_slice() {
        [] | [""] => true,
        [page] | [page, ""] => matches!(*page, "files" | "commits" | "checks"),
        _ => false,
    };
    let key = PullKey { host, owner: owner.to_string(), repo: repo.to_string(), number: number.parse().ok()?, forge: ForgeKind::GitHub };
    (tail_ok && key.valid()).then_some(key)
}

/// La source d'une référence : son identifiant stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SourceKey {
    /// Un message d'un fil : la session et le `seq` de l'entrée du transcript.
    #[serde(rename_all = "camelCase")]
    Message { task: String, seq: i64 },
    Pull(PullKey),
}

/// Les informations d'une PR qu'on peut approuver et transmettre. Jamais son corps, ses
/// commentaires ni ses commits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullFacts {
    pub title: String,
    /// `OPEN`, `MERGED`, `CLOSED`.
    pub state: String,
    #[serde(default)]
    pub base: Option<String>,
    /// Le commit de tête : la version de la référence.
    pub head: String,
}

/// L'accord de transfert d'une source d'un autre projet ou archivée. Lié à ce qui a été vu :
/// un changement d'origine, de projet, de version ou d'archivage l'invalide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Consent {
    pub from: Option<String>,
    pub to: Option<String>,
    pub origin: String,
    pub version: String,
    #[serde(default)]
    pub archived: bool,
}

/// Une référence jointe au brouillon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    /// Version du format, selon la présence d’une consigne.
    pub v: u32,
    /// Identifiant unique dans le brouillon (posé à l'ajout).
    pub id: String,
    pub source: SourceKey,
    /// Le profil du harness qui a lu la source.
    pub profile: String,
    /// L'origine lue : dossier exact du fil cité, ou hôte de la forge.
    pub origin: String,
    /// Le projet de la source (clé de dossier) ; `None` : sans projet ou inconnu.
    #[serde(default)]
    pub project: Option<String>,
    /// Le nom court du projet, montré et transmis (jamais le chemin complet).
    #[serde(default)]
    pub place: String,
    /// Le titre du fil ou de la PR : un libellé, jamais une clé.
    pub label: String,
    /// La version lue : empreinte du message entier, ou tête de la PR ; `None` : lien seul.
    #[serde(default)]
    pub version: Option<String>,
    /// Le passage cité, en octets dans le texte du message ; `None` : le message entier.
    #[serde(default)]
    pub range: Option<(usize, usize)>,
    /// Auteur du message cité (`user`, `assistant`).
    #[serde(default)]
    pub author: Option<String>,
    /// Le texte relu, masqué : exactement ce qui part. Vide pour un lien seul.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub masked: usize,
    /// SHA-256 de `text`.
    pub digest: String,
    /// La consigne de l’utilisateur reste distincte du texte, de sa plage et de ses empreintes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instruction: Option<String>,
    /// Les informations de PR approuvées.
    #[serde(default)]
    pub pull: Option<PullFacts>,
    #[serde(default)]
    pub consent: Option<Consent>,
}

impl Reference {
    /// Un lien de PR qui n'a rien lu.
    pub fn link_only(&self) -> bool {
        matches!(self.source, SourceKey::Pull(_)) && self.version.is_none()
    }

    pub fn bytes(&self) -> usize {
        self.text.len() + self.instruction().len()
    }

    pub fn instruction(&self) -> &str {
        self.instruction.as_deref().unwrap_or_default()
    }

    pub fn set_instruction(&mut self, instruction: &Instruction) -> Result<(), ReferenceRefusal> {
        if !matches!(self.source, SourceKey::Message { .. }) {
            return Err(ReferenceRefusal::OutOfRange);
        }
        let text = instruction.text();
        if text.encode_utf16().count() > INSTRUCTION_LIMIT {
            return Err(ReferenceRefusal::InstructionTooLong);
        }
        self.instruction = (!text.is_empty()).then(|| text.to_owned());
        self.v = if self.instruction.is_some() { REFERENCE_WITH_INSTRUCTION } else { REFERENCE_V };
        Ok(())
    }

    fn valid_instruction(&self) -> bool {
        match (self.v, self.instruction.as_deref()) {
            (REFERENCE_V, None) => true,
            (REFERENCE_WITH_INSTRUCTION, Some(text)) if matches!(self.source, SourceKey::Message { .. }) => {
                !text.is_empty() && quote_instruction(text).is_ok_and(|clean| clean.text() == text)
            }
            _ => false,
        }
    }

    /// Relue : forme, empreinte, masquage et cohérence du type.
    pub fn valid(&self) -> bool {
        let base = self.valid_instruction()
            && !self.id.is_empty()
            && !self.profile.is_empty()
            && self.text.len() <= QUOTE_MAX_BYTES
            && digest(&self.text) == self.digest
            && prepare(&self.text, None).text == self.text
            && clean_label(&self.label) == self.label;
        base && match &self.source {
            SourceKey::Message { task, seq } => {
                !task.is_empty() && *seq >= 0 && self.version.is_some() && self.pull.is_none() && !self.text.trim().is_empty()
                    && self.range.is_none_or(|(a, b)| a < b)
            }
            SourceKey::Pull(key) => {
                key.valid() && self.range.is_none() && match (&self.version, &self.pull) {
                    (None, None) => self.text.is_empty() && self.consent.is_none(),
                    (Some(v), Some(facts)) => *v == facts.head && prepare(&facts_text(facts), None).text == self.text,
                    _ => false,
                }
            }
        }
    }
}

/// Le champ reste modifiable en cas de dépassement. Ni l’aperçu ni la pièce ne sont tronqués.
pub fn quote_instruction(raw: &str) -> Result<Instruction, ReferenceRefusal> {
    if raw.encode_utf16().take(INSTRUCTION_LIMIT + 1).count() > INSTRUCTION_LIMIT {
        return Err(ReferenceRefusal::InstructionTooLong);
    }
    let instruction = Instruction::new(raw);
    if instruction.text().encode_utf16().count() > INSTRUCTION_LIMIT {
        return Err(ReferenceRefusal::InstructionTooLong);
    }
    Ok(instruction)
}

// --- Lecture des sources ---------------------------------------------------------------------

/// Un message relu : une seule entrée du transcript, jamais le fil entier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageSnapshot {
    pub task: String,
    pub seq: i64,
    /// Clé du projet de la session ; `None` : sans projet.
    pub project: Option<String>,
    /// Nom court du projet.
    pub place: String,
    /// Dossier exact de la session.
    pub origin: String,
    pub title: String,
    pub author: String,
    /// Le texte adressé à l'utilisateur (sans raisonnements ni sorties d'outils).
    pub text: String,
    pub archived: bool,
}

/// Une PR relue après lecture autorisée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullSnapshot {
    pub key: PullKey,
    /// Le projet local dont le dépôt est celui de la PR, s'il est connu.
    pub project: Option<String>,
    pub facts: PullFacts,
}

/// Ce que donne la lecture d'une source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access<T> {
    Readable(T),
    /// La source n'existe plus (message retiré, session supprimée, PR introuvable).
    Missing,
    /// Le droit de lecture est retiré ou la source est devenue privée.
    Private,
    /// La source ne peut pas être lue maintenant (hors ligne, lecteur absent, délai).
    Unavailable(String),
}

/// Lit une source précise, au moment de l'appel. Une implémentation ne répond jamais depuis un
/// cache : un droit retiré doit se voir à la lecture suivante.
pub trait SourceReader {
    fn message(&self, task: &str, seq: i64) -> Access<MessageSnapshot>;
    fn pull(&self, key: &PullKey) -> Access<PullSnapshot>;
}

// --- Refus -----------------------------------------------------------------------------------

/// Pourquoi une référence est ancienne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Staleness {
    /// Le message a changé, ou la PR a changé de tête ou d'informations.
    Changed,
    /// Le message ou la PR n'existe plus.
    Gone,
    /// La source a changé d'origine.
    Moved,
}

/// Pourquoi une référence n'est pas préparée, ajoutée ou envoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceRefusal {
    Empty,
    InstructionTooLong,
    TooLarge { bytes: usize, limit: usize },
    /// Le passage ne correspond pas au texte du message.
    OutOfRange,
    /// Un accord de transfert est nécessaire (autre projet ou source archivée).
    NeedsConsent { from: Option<String>, to: Option<String>, archived: bool },
    Private,
    Unavailable(String),
    Stale(Staleness),
    OtherProfile { expected: String, found: String },
    /// Un envoi sans relecture des sources : refusé.
    Unchecked,
}

impl ReferenceRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::Empty => tr("Select the words to quote.", "Sélectionne les mots à citer.").into(),
            Self::InstructionTooLong => tr(
                "Shorten this instruction to 8,000 characters or fewer. Some symbols count as two.",
                "Raccourcis la consigne à 8 000 caractères au plus. Certains symboles comptent pour deux.",
            ).into(),
            Self::TooLarge { bytes, limit } => tr_format!(
                "This quote is {} after masking. The limit is {}. Select fewer words.",
                "Cette citation pèse {} après masquage. La limite est de {}. Sélectionne moins de mots.",
                format_size(*bytes as u64),
                format_size(*limit as u64)
            ),
            Self::OutOfRange => tr(
                "The selection doesn’t match this message anymore. Select the words again.",
                "La sélection ne correspond plus à ce message. Sélectionne de nouveau les mots.",
            )
            .into(),
            Self::NeedsConsent { archived: true, .. } => tr(
                "This source is archived. Allow the transfer to include it.",
                "Cette source est archivée. Autorise le transfert pour l’inclure.",
            )
            .into(),
            Self::NeedsConsent { .. } => tr(
                "This source belongs to another project. Allow the transfer to include it.",
                "Cette source appartient à un autre projet. Autorise le transfert pour l’inclure.",
            )
            .into(),
            Self::Private => tr(
                "This source is no longer accessible. Nothing from it will be sent. Remove it to send.",
                "Cette source n’est plus accessible. Rien n’en partira. Retire-la pour envoyer.",
            )
            .into(),
            Self::Unavailable(error) => tr_format!(
                "This source can’t be checked right now ({error}). Nothing was sent.",
                "Cette source ne peut pas être vérifiée pour l’instant ({error}). Rien n’est parti."
            ),
            Self::Stale(Staleness::Changed) => tr(
                "This reference is out of date: its source changed. Replace or remove it.",
                "Cette référence est ancienne : sa source a changé. Remplace-la ou retire-la.",
            )
            .into(),
            Self::Stale(Staleness::Gone) => tr(
                "This reference is out of date: its source no longer exists. Remove it to send.",
                "Cette référence est ancienne : sa source n’existe plus. Retire-la pour envoyer.",
            )
            .into(),
            Self::Stale(Staleness::Moved) => tr(
                "This reference is out of date: its source moved. Replace or remove it.",
                "Cette référence est ancienne : sa source a été déplacée. Remplace-la ou retire-la.",
            )
            .into(),
            Self::OtherProfile { expected, found } => tr_format!(
                "This reference was read with the {found} profile, not {expected}. Nothing was added or sent.",
                "Cette référence a été lue avec le profil {found}, pas {expected}. Rien n’a été ajouté ni envoyé."
            ),
            Self::Unchecked => tr(
                "References must be checked before sending. Nothing was sent.",
                "Les références doivent être vérifiées avant l’envoi. Rien n’est parti.",
            )
            .into(),
        }
    }

    /// Une référence ancienne : à remplacer ou retirer.
    pub fn is_stale(&self) -> bool {
        matches!(self, Self::Stale(_))
    }
}

// --- Préparation ----------------------------------------------------------------------------

/// Un libellé lisible : sans caractère de commande, coupé.
pub fn clean_label(label: &str) -> String {
    let clean: String = label.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LABEL_MAX_CHARS).collect()
}

/// Faut-il un accord de transfert ? Autre projet que celui du brouillon, ou source archivée.
pub fn needs_consent(source: Option<&str>, target: Option<&str>, archived: bool) -> bool {
    archived || source != target
}

/// Le passage `range` (octets) du texte du message ; `None` : le message entier.
pub fn quoted<'a>(text: &'a str, range: Option<&Range<usize>>) -> Result<&'a str, ReferenceRefusal> {
    match range {
        None => Ok(text),
        Some(r) if r.start < r.end && text.is_char_boundary(r.start) && text.is_char_boundary(r.end) && r.end <= text.len() => {
            Ok(&text[r.clone()])
        }
        Some(_) => Err(ReferenceRefusal::OutOfRange),
    }
}

fn consent_for(project: Option<&str>, target: Option<&str>, origin: &str, version: &str, archived: bool) -> Consent {
    Consent {
        from: project.map(str::to_string),
        to: target.map(str::to_string),
        origin: origin.to_string(),
        version: version.to_string(),
        archived,
    }
}

/// Cite `range` (ou tout) du message `m`, pour un brouillon du projet `target`. `consent` : le
/// transfert a été explicitement autorisé dans ce choix.
pub fn quote(
    m: &MessageSnapshot,
    range: Option<Range<usize>>,
    profile: &str,
    target: Option<&str>,
    consent: bool,
) -> Result<Reference, ReferenceRefusal> {
    let passage = quoted(&m.text, range.as_ref())?;
    let prepared = prepare(passage, None);
    if prepared.is_empty() {
        return Err(ReferenceRefusal::Empty);
    }
    if prepared.bytes > QUOTE_MAX_BYTES {
        return Err(ReferenceRefusal::TooLarge { bytes: prepared.bytes, limit: QUOTE_MAX_BYTES });
    }
    let version = digest(&m.text);
    let need = needs_consent(m.project.as_deref(), target, m.archived);
    if need && !consent {
        return Err(ReferenceRefusal::NeedsConsent { from: m.project.clone(), to: target.map(str::to_string), archived: m.archived });
    }
    Ok(Reference {
        v: REFERENCE_V,
        id: String::new(),
        source: SourceKey::Message { task: m.task.clone(), seq: m.seq },
        profile: profile.to_string(),
        origin: m.origin.clone(),
        project: m.project.clone(),
        place: clean_label(&m.place),
        label: clean_label(&m.title),
        consent: need.then(|| consent_for(m.project.as_deref(), target, &m.origin, &version, m.archived)),
        version: Some(version),
        range: range.map(|r| (r.start, r.end)),
        author: Some(m.author.clone()),
        digest: digest(&prepared.text),
        instruction: None,
        masked: prepared.masked,
        text: prepared.text,
        pull: None,
    })
}

/// Une PR par son URL, sans rien lire : seul le lien partira, annoncé comme non lu.
pub fn pull_link(key: PullKey, profile: &str) -> Reference {
    Reference {
        v: REFERENCE_V,
        id: String::new(),
        label: key.label(),
        origin: key.host.clone(),
        source: SourceKey::Pull(key),
        profile: profile.to_string(),
        project: None,
        place: String::new(),
        version: None,
        range: None,
        author: None,
        text: String::new(),
        masked: 0,
        digest: digest(""),
        instruction: None,
        pull: None,
        consent: None,
    }
}

/// Les informations approuvées d'une PR, telles qu'elles partent (en anglais, stables).
pub fn facts_text(f: &PullFacts) -> String {
    let mut lines = vec![format!("title: {}", clean_label(&f.title)), format!("state: {}", clean_label(&f.state))];
    if let Some(base) = &f.base {
        lines.push(format!("base: {}", clean_label(base)));
    }
    lines.join("\n")
}

/// Une PR lue avec autorisation, ses informations approuvées.
pub fn pull_reference(p: &PullSnapshot, profile: &str, target: Option<&str>, consent: bool) -> Result<Reference, ReferenceRefusal> {
    let head = clean_label(&p.facts.head);
    if head.is_empty() || head != p.facts.head {
        return Err(ReferenceRefusal::Unavailable(tr("no head commit", "pas de commit de tête").into()));
    }
    let need = needs_consent(p.project.as_deref(), target, false);
    if need && !consent {
        return Err(ReferenceRefusal::NeedsConsent { from: p.project.clone(), to: target.map(str::to_string), archived: false });
    }
    let prepared = prepare(&facts_text(&p.facts), None);
    let mut r = pull_link(p.key.clone(), profile);
    r.project = p.project.clone();
    r.label = clean_label(&p.facts.title);
    r.consent = need.then(|| consent_for(p.project.as_deref(), target, &p.key.host, &head, false));
    r.version = Some(head);
    r.digest = digest(&prepared.text);
    r.masked = prepared.masked;
    r.text = prepared.text;
    r.pull = Some(p.facts.clone());
    Ok(r)
}

// --- Vérification ----------------------------------------------------------------------------

/// Vérifie `r` maintenant, pour un brouillon du projet `target` sous `profile` : accès, version,
/// origine et accord. Lit uniquement la source de `r` ; un lien seul ne lit rien.
pub fn check(r: &Reference, profile: &str, target: Option<&str>, reader: &dyn SourceReader) -> Result<(), ReferenceRefusal> {
    if r.profile != profile {
        return Err(ReferenceRefusal::OtherProfile { expected: profile.to_string(), found: r.profile.clone() });
    }
    if !r.valid_instruction() {
        return Err(ReferenceRefusal::Unchecked);
    }
    if r.link_only() {
        return Ok(());
    }
    let (project, origin, archived) = match &r.source {
        SourceKey::Message { task, seq } => {
            let m = readable(reader.message(task, *seq))?;
            if m.task != *task || m.seq != *seq || r.author.as_ref().is_some_and(|author| author != &m.author) {
                return Err(ReferenceRefusal::Stale(Staleness::Moved));
            }
            if Some(digest(&m.text)) != r.version {
                return Err(ReferenceRefusal::Stale(Staleness::Changed));
            }
            let range = r.range.map(|(a, b)| a..b);
            let passage = quoted(&m.text, range.as_ref()).map_err(|_| ReferenceRefusal::Stale(Staleness::Changed))?;
            if prepare(passage, None).text != r.text {
                return Err(ReferenceRefusal::Stale(Staleness::Changed));
            }
            (m.project, m.origin, m.archived)
        }
        SourceKey::Pull(key) => {
            let p = readable(reader.pull(key))?;
            if p.key != *key {
                return Err(ReferenceRefusal::Stale(Staleness::Moved));
            }
            if Some(&p.facts) != r.pull.as_ref() {
                return Err(ReferenceRefusal::Stale(Staleness::Changed));
            }
            (p.project, key.host.clone(), false)
        }
    };
    let version = r.version.clone().unwrap_or_default();
    if needs_consent(project.as_deref(), target, archived) {
        let expected = consent_for(project.as_deref(), target, &origin, &version, archived);
        if r.consent.as_ref() != Some(&expected) {
            return Err(ReferenceRefusal::NeedsConsent { from: project, to: target.map(str::to_string), archived });
        }
    } else if origin != r.origin || project != r.project {
        return Err(ReferenceRefusal::Stale(Staleness::Moved));
    }
    Ok(())
}

fn readable<T>(access: Access<T>) -> Result<T, ReferenceRefusal> {
    match access {
        Access::Readable(t) => Ok(t),
        Access::Missing => Err(ReferenceRefusal::Stale(Staleness::Gone)),
        Access::Private => Err(ReferenceRefusal::Private),
        Access::Unavailable(e) => Err(ReferenceRefusal::Unavailable(e)),
    }
}

// --- Envoi et réouverture --------------------------------------------------------------------

fn fenced(text: &str) -> String {
    let fence = fence_for(text);
    format!("{fence}\n{text}\n{fence}")
}

fn fence_for(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

/// Le bloc envoyé pour une référence : un en-tête de provenance (en anglais, stable), puis le
/// texte relu. Ni chemin local complet, ni historique.
pub fn reference_block(r: &Reference) -> String {
    match &r.source {
        SourceKey::Message { task, seq } => sent::block(r, task, *seq).0,
        SourceKey::Pull(key) if r.link_only() => format!("{}: {}", key.forge.words("Pull request link, not read by Inser"), key.url()),
        SourceKey::Pull(key) => {
            let head = r.version.as_deref().unwrap_or_default();
            format!("{} {} ({}), head {head}:\n{}", key.forge.words("Pull request"), key.label(), key.url(), fenced(&r.text))
        }
    }
}

/// Où rouvrir une référence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceTarget {
    /// Le fil et le message exacts.
    Thread { task: String, seq: i64 },
    Url(String),
}

/// La source exacte d'une référence. Rouvrir ne lit ni n'injecte rien.
pub fn source_target(r: &Reference) -> SourceTarget {
    match &r.source {
        SourceKey::Message { task, seq } => SourceTarget::Thread { task: task.clone(), seq: *seq },
        SourceKey::Pull(key) => SourceTarget::Url(key.url()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    struct Reader(Access<MessageSnapshot>, Access<PullSnapshot>);

    impl SourceReader for Reader {
        fn message(&self, _: &str, _: i64) -> Access<MessageSnapshot> {
            self.0.clone()
        }
        fn pull(&self, _: &PullKey) -> Access<PullSnapshot> {
            self.1.clone()
        }
    }

    fn m(text: &str) -> MessageSnapshot {
        MessageSnapshot {
            task: "t2".into(),
            seq: 3,
            project: Some("/p/a".into()),
            place: "a".into(),
            origin: "/p/a".into(),
            title: "Titre\u{7} identique".into(),
            author: "user".into(),
            text: text.into(),
            archived: false,
        }
    }

    // « URL de PR : forme stricte, rien n'est lu »
    #[test]
    fn url_de_pr_stricte() {
        let key = parse_pull_url(" https://GitHub.com/acme/app/pull/12/files?x=1#y ").unwrap();
        assert_eq!(key, PullKey { host: "github.com".into(), owner: "acme".into(), repo: "app".into(), number: 12, forge: ForgeKind::GitHub });
        assert_eq!(key.url(), "https://github.com/acme/app/pull/12");
        assert_eq!(key.label(), "acme/app#12");
        for bad in [
            "http://github.com/acme/app/pull/12",
            "https://user@github.com/acme/app/pull/12",
            "https://github.com:8443/acme/app/pull/12",
            "https://github.com/acme/app/issues/12",
            "https://github.com/acme/app/pull/0",
            "https://github.com/acme/app/pull/+12",
            "https://github.com/acme/../pull/12",
            "https://github.com/acme/app/pull/12/autre/chose",
            "https://localhost/acme/app/pull/12",
            "github.com/acme/app/pull/12",
        ] {
            assert_eq!(parse_pull_url(bad), None, "{bad}");
        }
    }

    /// Une merge request garde ses sous-groupes, sa marque et sa forge après une relecture du brouillon.
    #[test]
    fn une_url_de_merge_request_est_une_reference() {
        let key = parse_pull_url("https://gitlab.exemple.org/equipe/outils/app/-/merge_requests/2/diffs?x=1").unwrap();
        assert_eq!((key.owner.as_str(), key.repo.as_str(), key.label().as_str()), ("equipe/outils", "app", "equipe/outils/app!2"));
        assert_eq!(key.url(), "https://gitlab.exemple.org/equipe/outils/app/-/merge_requests/2");
        let link = Reference { id: "r1".into(), ..pull_link(key.clone(), "kernel") };
        assert!(link.valid());
        let kept = serde_json::to_string(&link).unwrap();
        assert_eq!(serde_json::from_str::<Reference>(&kept).unwrap(), link);
        assert_eq!(reference_block(&link), format!("Merge request link, not read by Inser: {}", key.url()));
        // Une référence GitHub s'écrit comme avant.
        let old = pull_link(parse_pull_url("https://github.com/acme/app/pull/12").unwrap(), "kernel");
        assert!(!serde_json::to_string(&old).unwrap().contains("forge"));
        for bad in [
            "https://gitlab.exemple.org:8443/equipe/app/-/merge_requests/2",
            "https://dev@gitlab.exemple.org/equipe/app/-/merge_requests/2",
            "https://gitlab.exemple.org/equipe/../app/-/merge_requests/2",
            "https://gitlab.exemple.org/equipe%2Fapp/-/merge_requests/2",
            "http://gitlab.exemple.org/equipe/app/-/merge_requests/2",
        ] {
            assert_eq!(parse_pull_url(bad), None, "{bad}");
        }
    }

    // « citation partielle : octets valides, masquage, plafond ; le titre est un libellé »
    #[test]
    fn citation_partielle_masquee_et_bornee() {
        let text = "Café : TOKEN=abcdef123456 puis fin";
        let mut r = quote(&m(text), Some(0..5), "kernel", Some("/p/a"), false).unwrap();
        r.id = "r1".into();
        assert_eq!((r.text.as_str(), r.range, r.label.as_str()), ("Café", Some((0, 5)), "Titre identique"));
        assert!(r.consent.is_none() && r.valid());
        assert_eq!(quote(&m(text), Some(0..6), "kernel", Some("/p/a"), false).map(|r| r.text), Ok("Café ".into()));
        assert_eq!(quote(&m(text), Some(0..4), "kernel", None, true), Err(ReferenceRefusal::OutOfRange), "coupe « é »");
        assert_eq!(quote(&m(text), Some(0..99), "kernel", None, true), Err(ReferenceRefusal::OutOfRange));
        assert_eq!(quote(&m(text), Some(5..6), "kernel", Some("/p/a"), false), Err(ReferenceRefusal::Empty));
        let secret = quote(&m(text), None, "kernel", Some("/p/a"), false).unwrap();
        assert_eq!((secret.text.as_str(), secret.masked), ("Café : TOKEN=*** puis fin", 1));
        let big = "é".repeat(QUOTE_MAX_BYTES / 2 + 1);
        assert_eq!(
            quote(&m(&big), None, "kernel", Some("/p/a"), false),
            Err(ReferenceRefusal::TooLarge { bytes: QUOTE_MAX_BYTES + 2, limit: QUOTE_MAX_BYTES })
        );
    }

    // « PR inaccessible : bloquée sans lecture étendue ; lien seul : rien n'est lu »
    #[test]
    fn pr_inaccessible_et_lien_seul() {
        let key = parse_pull_url("https://github.com/acme/app/pull/12").unwrap();
        let mut link = pull_link(key.clone(), "kernel");
        assert!(!link.valid(), "sans identifiant de pièce");
        link.id = "r1".into();
        assert!(link.link_only() && link.valid());
        let private = Reader(Access::Missing, Access::Private);
        assert_eq!(check(&link, "kernel", Some("/p/a"), &private), Ok(()));
        assert_eq!(reference_block(&link), "Pull request link, not read by Inser: https://github.com/acme/app/pull/12");
        let facts = PullFacts { title: "T".into(), state: "OPEN".into(), base: None, head: "abc".into() };
        let snap = PullSnapshot { key: key.clone(), project: Some("/p/a".into()), facts };
        let mut read = pull_reference(&snap, "kernel", Some("/p/a"), false).unwrap();
        read.id = "r1".into();
        assert!(read.valid());
        assert_eq!(check(&read, "kernel", Some("/p/a"), &private), Err(ReferenceRefusal::Private));
        let offline = Reader(Access::Missing, Access::Unavailable("hors ligne".into()));
        assert_eq!(check(&read, "kernel", Some("/p/a"), &offline), Err(ReferenceRefusal::Unavailable("hors ligne".into())));
        assert_eq!(
            pull_reference(&snap, "kernel", Some("/p/b"), false),
            Err(ReferenceRefusal::NeedsConsent { from: Some("/p/a".into()), to: Some("/p/b".into()), archived: false })
        );
        let mut no_head = snap.clone();
        no_head.facts.head = "a\u{1b}b".into();
        assert!(matches!(pull_reference(&no_head, "kernel", Some("/p/a"), false), Err(ReferenceRefusal::Unavailable(_))));
    }

    // « relue, une référence altérée est refusée »
    #[test]
    fn reference_alteree_invalide() {
        let mut r = quote(&m("un deux trois"), Some(3..7), "kernel", Some("/p/a"), false).unwrap();
        r.id = "r1".into();
        assert!(r.valid());
        let mut t = r.clone();
        t.text = "autre".into();
        assert!(!t.valid());
        let mut v = r.clone();
        v.version = None;
        assert!(!v.valid());
        let mut n = r.clone();
        n.v = 2;
        assert!(!n.valid());
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["source"], serde_json::json!({"kind": "message", "task": "t2", "seq": 3}));
        assert_eq!(serde_json::from_value::<Reference>(json).unwrap(), r);
    }

    #[test]
    fn consigne_de_citation_filtree_sans_modifier_la_source() {
        let snap = m("CERISE et légumes");
        let mut r = quote(&snap, Some(0..6), "kernel", Some("/p/a"), false).unwrap();
        r.id = "r1".into();
        let old = r.clone();
        let plain = reference_block(&r);
        assert!(serde_json::to_value(&r).unwrap().get("instruction").is_none());
        let raw = "  Décris le choix.\r\n\r\n```\nTOKEN=abcdef123456\nhttps://perso:secret@exemple.test/a?x=CONFIDENTIEL#CODE\u{202e}";
        let instruction = quote_instruction(raw).unwrap();
        assert_eq!(instruction.masked(), 4);
        r.set_instruction(&instruction).unwrap();
        assert!(r.valid());
        assert_eq!(r.instruction(), "Décris le choix.\n\n```\nTOKEN=***\nhttps://exemple.test/a?x=***");
        assert_eq!(source_target(&r), source_target(&old));
        assert_eq!((&r.digest, &r.version, r.range), (&old.digest, &old.version, old.range));
        let block = reference_block(&r);
        assert_eq!(block, format!("{plain}\n\nUser instruction for this quote:\n````\n{}\n````", r.instruction()));
        let raw = serde_json::to_value(&r).unwrap();
        assert_eq!(raw["v"], REFERENCE_WITH_INSTRUCTION);
        for secret in ["abcdef123456", "perso:secret", "CONFIDENTIEL", "CODE"] {
            assert!(!raw.to_string().contains(secret));
            assert!(!block.contains(secret));
        }
        assert_eq!(serde_json::from_value::<Reference>(raw.clone()).unwrap(), r);
        let mut forged = raw;
        forged["instruction"] = serde_json::json!("TOKEN=abcdef123456");
        let bad = serde_json::from_value::<Reference>(forged).unwrap();
        assert!(!bad.valid());
        let reader = Reader(Access::Readable(snap.clone()), Access::Missing);
        assert_eq!(check(&bad, "kernel", Some("/p/a"), &reader), Err(ReferenceRefusal::Unchecked));
        assert_eq!(check(&r, "kernel", Some("/p/a"), &reader), Ok(()));
        for wrong in [
            MessageSnapshot { task: "autre".into(), ..snap.clone() },
            MessageSnapshot { seq: 4, ..snap.clone() },
            MessageSnapshot { author: "assistant".into(), ..snap.clone() },
        ] {
            let reader = Reader(Access::Readable(wrong), Access::Missing);
            assert_eq!(check(&r, "kernel", Some("/p/a"), &reader), Err(ReferenceRefusal::Stale(Staleness::Moved)));
        }
        r.set_instruction(&quote_instruction(" \n\t").unwrap()).unwrap();
        assert_eq!(r, old, "une citation sans consigne retrouve le format initial");
    }

    #[test]
    fn plafond_de_consigne_et_pr_inchangee() {
        let exact = "🍒".repeat(4_000);
        let instruction = quote_instruction(&exact).unwrap();
        assert_eq!(instruction.text(), exact);
        assert_eq!(quote_instruction(&format!("{exact}!")), Err(ReferenceRefusal::InstructionTooLong));
        let mut pr = pull_link(parse_pull_url("https://github.com/acme/app/pull/12").unwrap(), "kernel");
        let old = pr.clone();
        assert_eq!(pr.set_instruction(&instruction), Err(ReferenceRefusal::OutOfRange));
        assert_eq!(pr, old);
    }

    #[test]
    fn refus_en_deux_langues() {
        let r = ReferenceRefusal::Stale(Staleness::Changed);
        assert_eq!(r.message(), "This reference is out of date: its source changed. Replace or remove it.");
        with_language(Language::French, || {
            assert_eq!(r.message(), "Cette référence est ancienne : sa source a changé. Remplace-la ou retire-la.");
            assert_eq!(
                ReferenceRefusal::NeedsConsent { from: None, to: None, archived: true }.message(),
                "Cette source est archivée. Autorise le transfert pour l’inclure."
            );
        });
    }
}
