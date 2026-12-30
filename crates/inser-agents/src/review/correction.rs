//! US14 · T071 · Préparer et vérifier une correction depuis la PR (FR-014, AC-14.1 à .3).
//!
//! Une sélection versionnée d'éléments lus sur la tête exacte de la PR (même PR, même compte,
//! tâche, profil, appareil et révision relus) devient une proposition privée, puis un seul envoi
//! après revalidation au clic. Les deux sources restent séparées : les contrôles viennent d'un
//! [`CiHistory`] (US12), les retours d'un [`DiscussionReport`] (US13). Un contrôle d'une révision
//! remplacée, d'une fusion provisoire ou d'un essai remplacé, un fil résolu, ancien ou non relu
//! ne sont jamais proposés comme s'ils valaient pour la tête.
//!
//! Le registre ([`Ledger`]) compte les envois, garde les liens « test initial → tentative →
//! vérification locale → nouvelle CI », suspend tout départ concurrent tant qu'une admission est
//! incertaine et ne déduit jamais un résultat distant d'un code de sortie local. Rien ici ne
//! commente, ne pousse, ne résout ni ne fusionne : une publication relève d'un autre accord.
//!
//! Store : [`PrCorrections`], global, en mémoire (survit à une reconnexion du harness, pas à un
//! redémarrage de l'application ; la référence dans le fil permet alors le rapprochement). Une
//! revalidation confirmée lui appartient ([`PrCorrections::confirm`]) : elle va au bout même si
//! la fiche qui l'a lancée disparaît, et son refus reste lisible dans la fiche et dans le fil.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::rc::{Rc, Weak};

use gpui_kit::{App, AppContext, Context, Entity, Global};
use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_ci::{CheckOutcome, CiHistory, CiStatus, Tested, Verdict};
use inser_core::session_panel::pr_discussions::{DiscussionReport, ThreadStatus};
use inser_core::session_panel::pr_link::PrRef;
use inser_core::forge_format as tr_format;

use crate::compose::drafts::correction::{
    CORRECTION_MARK, CorrectionBase, MAX_ITEMS, QuoteItem, QuoteKind, compose_correction, external_label, head_replaced,
    marker_of,
};
use crate::compose::queue::{QueuedCorrection, QueuedMessage, QueueState, key_digest};
use crate::harness::{Block, Role};
use crate::store::{AgentsStore, ComposedMessage, HarnessLink, PrHeadChange, PrHeadRead, TurnChoice};

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn full_sha(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

// ---------- identité ----------

/// Ce qu'une correction vise : la PR, le compte qui l'a lue, la tâche, le profil, l'appareil et
/// la tête complète relue. Un changement de l'un d'eux rend la proposition obsolète.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorrectionKey {
    pub pr: PrRef,
    pub account: String,
    pub task_id: String,
    pub profile: String,
    pub device: String,
    /// Révision complète, en minuscules.
    pub head_sha: String,
}

/// Une contradiction reçue pendant ou après la lecture interdit d’en tirer
/// une nouvelle préparation. La proposition déjà liée a son propre témoin.
pub struct SourceWatch(Rc<std::cell::OnceCell<PrHeadChange>>);

impl SourceWatch {
    pub fn new(store: &mut AgentsStore, key: &CorrectionKey) -> Self {
        Self(store.watch_pr_head(key))
    }

    pub fn changed(&self) -> bool {
        self.0.get().is_some()
    }
}

impl CorrectionKey {
    /// `None` : compte, tâche ou appareil vide, ou révision incomplète.
    pub fn new(pr: PrRef, account: &str, task_id: &str, profile: &str, device: &str, head_sha: &str) -> Option<Self> {
        (!account.trim().is_empty() && !task_id.is_empty() && !device.is_empty() && full_sha(head_sha)).then(|| Self {
            pr,
            account: account.into(),
            task_id: task_id.into(),
            profile: profile.into(),
            device: device.into(),
            head_sha: head_sha.to_ascii_lowercase(),
        })
    }

    /// Même PR, compte, tâche, profil et appareil, quelle que soit la tête.
    pub fn same_scope(&self, other: &Self) -> bool {
        self.pr.same(&other.pr)
            && self.account.eq_ignore_ascii_case(&other.account)
            && self.task_id == other.task_id
            && self.profile == other.profile
            && self.device == other.device
    }

    /// Même portée et même tête.
    pub fn same(&self, other: &Self) -> bool {
        self.same_scope(other) && !head_replaced(&self.head_sha, &other.head_sha)
    }
}

// ---------- éléments proposés ----------

/// Un élément que la fiche peut cocher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub item: QuoteItem,
    /// Un contrôle avec un extrait de journal (retirable).
    pub has_log: bool,
    /// Caractère requis d'un contrôle, s'il est connu.
    pub required: Option<bool>,
}

/// Les éléments proposés pour une tête, et ce qui manque pour en proposer d'autres.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidates {
    pub items: Vec<Candidate>,
    pub notes: Vec<String>,
    checks_read: bool,
    threads_read: bool,
    comments_read: bool,
}

impl Candidates {
    /// Seule une lecture complète de cette source établit une disparition.
    pub fn covers(&self, id: &str) -> bool {
        (id.starts_with("check:") && self.checks_read)
            || (id.starts_with("thread:") && self.threads_read)
            || (id.starts_with("comment:") && self.comments_read)
    }

    pub fn get(&self, id: &str) -> Option<&Candidate> {
        self.items.iter().find(|c| c.item.id == id)
    }
}

/// Les contrôles en échec (dernier essai, sur la tête exacte) et les retours ouverts, relus sur
/// la même tête. Une source lue sur une autre révision, pour un autre compte ou une autre PR ne
/// propose rien et le dit.
pub fn candidates(key: &CorrectionKey, ci: Option<&CiHistory>, discussions: Option<&DiscussionReport>) -> Candidates {
    let mut out = Candidates::default();
    if let Some(why) = source_account(key, ci, discussions) {
        out.notes.push(why.text());
        return out;
    }
    match ci {
        None => out.notes.push(tr("Checks not read for this revision.", "Contrôles non lus pour cette révision.").into()),
        Some(h) if !h.target.pr.same(&key.pr) || !h.target.account.eq_ignore_ascii_case(&key.account) => {
            out.notes.push(tr("Checks were read for another pull request or account.", "Contrôles lus pour une autre pull request ou un autre compte.").into())
        }
        Some(h) if h.status != CiStatus::Fresh => out.notes.push(
            tr("The last check reading failed. Read them again.", "La dernière lecture des contrôles a échoué. Relis-les.").into(),
        ),
        Some(h) if h.head.as_deref().is_none_or(|head| head_replaced(&key.head_sha, head)) => out.notes.push(
            tr("Checks were read on another revision. Read them again.", "Contrôles lus sur une autre révision. Relis-les.").into(),
        ),
        Some(h) if h.current().is_none_or(|r| !r.complete) => out.notes.push(
            tr("Checks are incomplete. Read them again.", "Les contrôles sont incomplets. Relis-les.").into(),
        ),
        Some(h) => {
            out.checks_read = true;
            let summary = h.summary();
            for c in summary.blocking.iter().chain(&summary.failing_optional) {
                if c.tested != Tested::Head || c.outcome != CheckOutcome::Failed || !c.latest() || head_replaced(&key.head_sha, &c.sha) {
                    continue;
                }
                out.items.push(Candidate {
                    item: QuoteItem {
                        id: format!("check:{}", c.attempt_key()),
                        kind: QuoteKind::Check,
                        title: c.name.clone(),
                        url: c.url.clone(),
                        revision: c.sha.to_ascii_lowercase(),
                        text: c.excerpt.clone(),
                    },
                    has_log: c.excerpt.as_deref().is_some_and(|e| !e.trim().is_empty()),
                    required: c.required,
                });
            }
        }
    }
    match discussions {
        None => out.notes.push(tr("Discussions not read for this revision.", "Discussions non lues pour cette révision.").into()),
        Some(r) if !r.key.pr.same(&key.pr) || !r.key.account.eq_ignore_ascii_case(&key.account) => out.notes.push(
            tr("Discussions were read for another pull request or account.", "Discussions lues pour une autre pull request ou un autre compte.").into(),
        ),
        Some(r) if head_replaced(&key.head_sha, &r.key.head_sha) || r.head_moved.is_some() || r.head_moved_unverified => out.notes.push(
            tr("Discussions were read on another revision. Read them again.", "Discussions lues sur une autre révision. Relis-les.").into(),
        ),
        Some(r) => {
            if !r.threads.complete() || !r.general.complete() {
                out.notes.push(
                    tr(
                        "Some discussions could not be read. The list may be incomplete.",
                        "Certaines discussions sont illisibles. La liste peut être incomplète.",
                    )
                    .into(),
                );
            }
            out.threads_read = r.threads.complete();
            out.comments_read = r.general.complete();
            for t in r.threads.items.iter().filter(|t| r.threads.complete() && t.status() == ThreadStatus::Open && !t.carried) {
                let line = t.current.as_ref().and_then(|a| a.line).map(|l| format!(":{l}")).unwrap_or_default();
                let author = t.author.as_deref().unwrap_or("?");
                out.items.push(Candidate {
                    item: QuoteItem {
                        id: format!("thread:{}", t.id),
                        kind: QuoteKind::Thread,
                        title: format!("{}{line} · {author}", t.path),
                        url: t.url.clone(),
                        revision: r.key.head_sha.clone(),
                        text: Some(t.body.clone()),
                    },
                    has_log: false,
                    required: None,
                });
            }
            for g in r.general.items.iter().filter(|_| r.general.complete()) {
                out.items.push(Candidate {
                    item: QuoteItem {
                        id: format!("comment:{}", g.id),
                        kind: QuoteKind::Comment,
                        title: g.author.clone().unwrap_or_else(|| "?".into()),
                        url: g.url.clone(),
                        revision: r.key.head_sha.clone(),
                        text: Some(g.body.clone()),
                    },
                    has_log: false,
                    required: None,
                });
            }
        }
    }
    out
}

// ---------- sélection versionnée ----------

/// Les éléments cochés pour une clé ; chaque changement avance la version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    key: CorrectionKey,
    version: u64,
    chosen: BTreeSet<String>,
    /// Sur une nouvelle tête, seul le premier relevé complet peut changer l’essai choisi.
    awaiting_checks: bool,
    /// Contrôles dont l'extrait de journal est retiré.
    logs_removed: BTreeSet<String>,
    /// Cochée d'avance, sans geste de l'utilisateur : rien à garder si la PR change.
    suggested: bool,
}

impl Selection {
    pub fn new(key: CorrectionKey) -> Self {
        Self { key, version: 1, chosen: BTreeSet::new(), awaiting_checks: false, logs_removed: BTreeSet::new(), suggested: false }
    }

    /// La première sélection d'une PR : un problème seul est coché d'avance, plusieurs se
    /// choisissent.
    pub fn first(key: CorrectionKey, now: &Candidates) -> Self {
        let mut out = Self::new(key);
        if let [only] = now.items.as_slice() {
            out.chosen.insert(only.item.id.clone());
            out.suggested = true;
        }
        out
    }

    pub fn suggested(&self) -> bool {
        self.suggested
    }

    pub fn key(&self) -> &CorrectionKey {
        &self.key
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn len(&self) -> usize {
        self.chosen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chosen.is_empty()
    }

    pub fn is_chosen(&self, id: &str) -> bool {
        self.chosen.contains(id)
    }

    pub fn log_kept(&self, id: &str) -> bool {
        !self.logs_removed.contains(id)
    }

    pub fn toggle(&mut self, id: &str) {
        if !self.chosen.remove(id) {
            self.chosen.insert(id.to_string());
        }
        self.suggested = false;
        self.version += 1;
    }

    pub fn toggle_log(&mut self, id: &str) {
        if !self.logs_removed.remove(id) {
            self.logs_removed.insert(id.to_string());
        }
        self.suggested = false;
        self.version += 1;
    }

    /// Les identifiants cochés.
    pub fn chosen(&self) -> impl Iterator<Item = &str> {
        self.chosen.iter().map(String::as_str)
    }

    /// Ce que la sélection retient, nommé d'après `known` (éléments lus ou déjà préparés), dans
    /// leur ordre. Un identifiant coché sans nom connu garde son identifiant : rien n'est caché.
    pub fn kept<'a>(&self, known: impl Iterator<Item = &'a QuoteItem>) -> Vec<Kept> {
        let mut out: Vec<Kept> = Vec::new();
        for item in known {
            if self.is_chosen(&item.id) && out.iter().all(|k| k.id != item.id) {
                out.push(Kept { id: item.id.clone(), kind: item.kind, title: item.title.clone(), log_kept: self.log_kept(&item.id) });
            }
        }
        for id in &self.chosen {
            if out.iter().all(|k| &k.id != id) {
                let kind = if id.starts_with("check:") {
                    QuoteKind::Check
                } else if id.starts_with("thread:") {
                    QuoteKind::Thread
                } else {
                    QuoteKind::Comment
                };
                out.push(Kept { id: id.clone(), kind, title: id.clone(), log_kept: self.log_kept(id) });
            }
        }
        out
    }

    /// Reporte sur la nouvelle tête le même élément ou le nouvel essai du même contrôle.
    pub fn carried(key: CorrectionKey, kept: &[Kept], now: &Candidates) -> (Self, Vec<Kept>) {
        let mut out = Self::new(key);
        for k in kept {
            out.chosen.insert(k.id.clone());
            if !k.log_kept {
                out.logs_removed.insert(k.id.clone());
            }
            out.awaiting_checks |= k.kind == QuoteKind::Check;
        }
        let gone = out.refresh(kept, now);
        (out, gone)
    }

    /// Une lecture incomplète diffère le report sans lier sa durée à celle du brouillon.
    pub fn refresh(&mut self, kept: &[Kept], now: &Candidates) -> Vec<Kept> {
        let mut gone = Vec::new();
        for k in kept {
            if !self.is_chosen(&k.id) || !now.covers(&k.id) || now.get(&k.id).is_some() {
                continue;
            }
            // attempt_key termine l’identité (source, application et nom) par #<essai>.
            self.chosen.remove(&k.id);
            self.version += 1;
            if self.awaiting_checks && k.kind == QuoteKind::Check
                && let Some((identity, _)) = k.id.rsplit_once('#')
                && let Some(c) = now.items.iter().find(|c| c.item.kind == QuoteKind::Check
                    && c.item.id.rsplit_once('#').is_some_and(|(other, _)| other == identity))
            {
                self.chosen.insert(c.item.id.clone());
                if self.logs_removed.remove(&k.id) {
                    self.logs_removed.insert(c.item.id.clone());
                }
            } else {
                gone.push(k.clone());
            }
        }
        if now.checks_read {
            self.awaiting_checks = false;
        }
        gone
    }

    /// Retire les disparitions établies ; vrai si la sélection a changé.
    pub fn retain(&mut self, candidates: &Candidates) -> bool {
        let before = self.version;
        self.refresh(&self.kept(std::iter::empty()), candidates);
        self.version != before
    }
}

/// Un élément retenu avant que la tête ne bouge : de quoi le retrouver et le nommer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub id: String,
    pub kind: QuoteKind,
    /// Nom du contrôle, emplacement du fil ou auteur : texte externe.
    pub title: String,
    /// Faux : l'extrait de journal du contrôle a été retiré.
    pub log_kept: bool,
}

// ---------- proposition ----------

/// Où part la demande.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Destination {
    /// Le fil de la session liée, par sa file.
    Thread,
    /// Une nouvelle session sur le projet de la session, avec son propre aperçu de démarrage.
    NewSession { project: String },
}

/// Pourquoi une préparation, une validation ou un envoi est refusé.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    Empty,
    TooMany,
    /// La tête relue n'est plus celle de la préparation.
    HeadChanged { from: String, to: String },
    AccountChanged { from: String, to: String },
    /// Autre PR, tâche, profil ou appareil.
    ScopeChanged,
    /// La sélection a changé depuis la préparation.
    SelectionChanged,
    /// Un élément choisi n'est plus proposé (contrôle relancé ou réussi, fil résolu).
    ItemGone(String),
    /// La revalidation ne peut pas être prouvée (lecture impossible, refusée, quota).
    Unprovable(String),
    /// Cette demande est déjà partie.
    AlreadySent,
    /// Une admission incertaine attend son rapprochement : aucun autre départ.
    Suspended,
    /// Le brouillon visé est occupé, ou une autre condition locale refuse le départ.
    Local(String),
}

impl Blocked {
    pub fn text(&self) -> String {
        match self {
            Self::Empty => tr("Choose at least one item.", "Choisis au moins un élément.").into(),
            Self::TooMany => tr_format!("Choose {} items at most.", "Choisis {} éléments au plus.", MAX_ITEMS),
            Self::HeadChanged { from, to } if !full_sha(to) => tr_format!(
                "The pull request changed since {}. Read it again and review the selection before sending.",
                "La pull request a changé depuis {}. Relis-la et revois la sélection avant d’envoyer.",
                short(from)
            ),
            Self::HeadChanged { from, to } => tr_format!(
                "The pull request moved from {} to {}. Read it again and review the selection before sending.",
                "La pull request est passée de {} à {}. Relis-la et revois la sélection avant d’envoyer.",
                short(from),
                short(to)
            ),
            Self::AccountChanged { from, to } => tr_format!(
                "GitHub now reads as {to}, not {from}. Read the pull request again.",
                "GitHub lit maintenant avec {to}, pas {from}. Relis la pull request."
            ),
            Self::ScopeChanged => tr(
                "The linked pull request, session or profile changed. Prepare the correction again.",
                "La pull request liée, la session ou le profil a changé. Prépare de nouveau la correction.",
            )
            .into(),
            Self::SelectionChanged => tr(
                "The selection changed. Prepare the correction again to review it.",
                "La sélection a changé. Prépare de nouveau la correction pour la relire.",
            )
            .into(),
            Self::ItemGone(what) => tr_format!(
                "{} no longer applies to this revision (rerun, passed or resolved). Review the selection.",
                "{} ne vaut plus pour cette révision (relancé, réussi ou résolu). Revois la sélection.",
                external_label(what)
            ),
            Self::Unprovable(why) => tr_format!(
                "Can’t check the pull request again: {why}. Nothing was sent.",
                "Impossible de revérifier la pull request : {why}. Rien n’est parti."
            ),
            Self::AlreadySent => tr(
                "This correction was already sent. Nothing was sent again.",
                "Cette correction est déjà partie. Rien n’a été renvoyé.",
            )
            .into(),
            Self::Suspended => tr(
                "A previous send is not confirmed yet. Check the thread before sending anything else.",
                "Un envoi précédent n’est pas encore confirmé. Vérifie le fil avant tout autre envoi.",
            )
            .into(),
            Self::Local(why) => why.clone(),
        }
    }
}

/// Une demande privée, modifiable, pas encore envoyée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    /// Référence stable (`corr-…`) : la même sélection donne la même référence.
    pub id: String,
    pub key: CorrectionKey,
    pub selection_version: u64,
    pub destination: Destination,
    pub base: CorrectionBase,
    pub items: Vec<QuoteItem>,
    /// Génération de la résolution au geste de préparation, jamais dans le message.
    binding: Option<PreparedLink>,
    /// Clé du message et identifiant de la correction avant relecture.
    replacement: Option<(String, String)>,
    text: String,
    /// L'intention d'origine (consignes), telle que composée.
    intro: String,
    /// Les pièces d'origine : éléments choisis, citations et liens, sans la référence.
    evidence: String,
}

#[derive(Clone, Debug)]
struct PreparedLink {
    scope: PrHeadRead,
    linked_at_ms: Option<i64>,
    refusal: Rc<std::cell::OnceCell<PrHeadChange>>,
}

// Deux préparations du même texte ne sont pas interchangeables en cours de vérification.
impl PartialEq for PreparedLink {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.refusal, &other.refusal)
    }
}

impl Eq for PreparedLink {}

impl Proposal {
    fn queue_mark(&self) -> QueuedCorrection {
        QueuedCorrection {
            id: self.id.clone(),
            profile: self.key.profile.clone(),
            source: key_digest(&self.key.pr.key()),
            edited_bytes: self.intent_edited().then(|| self.intent().len()),
            revising: false,
        }
    }

    /// Seul le geste sur la ligne de la file désigne l'original à remplacer.
    /// Les citations seront celles des sources relues, jamais celles de l'ancienne tête.
    pub fn recover_queued(&mut self, s: &AgentsStore) -> Result<(), Blocked> {
        if self.destination != Destination::Thread { return Ok(()); }
        let Some(q) = s.queues.get(&self.key.task_id) else { return Ok(()) };
        let mark = self.queue_mark();
        for m in &q.items {
            let Some(old) = &m.correction else { continue };
            if old.profile != mark.profile || old.source != mark.source { continue; }
            if m.state != QueueState::Waiting || !old.revising || self.replacement.is_some() {
                return Err(Blocked::Local(queue_review().into()));
            }
            if let Some(len) = old.edited_bytes {
                let intent = m.text.get(..len).ok_or(Blocked::ScopeChanged)?;
                self.carry_lines(intent, &m.correction_intro);
            }
            self.replacement = Some((m.id.clone(), old.id.clone()));
        }
        Ok(())
    }

    pub fn bind_automatic(&mut self, store: &mut AgentsStore) -> Result<(), Blocked> {
        store.automatic_pr_revision(&self.key).ok_or(Blocked::ScopeChanged)?;
        self.bind(store, None)
    }

    pub fn bind_explicit(&mut self, store: &mut AgentsStore, cx: &App) -> Result<(), Blocked> {
        let saved = store.pr_links(&self.key.task_id, cx).map_err(Blocked::Local)?;
        let link = saved.links.iter().find(|l| l.pr.same(&self.key.pr)).ok_or(Blocked::ScopeChanged)?;
        self.bind(store, Some(link.linked_at_ms))
    }

    fn bind(&mut self, store: &mut AgentsStore, linked_at_ms: Option<i64>) -> Result<(), Blocked> {
        if store.draft_profile() != self.key.profile { return Err(Blocked::ScopeChanged); }
        self.binding = Some(PreparedLink {
            scope: store.pr_head_read(&self.key.task_id),
            linked_at_ms,
            refusal: store.watch_pr_head(&self.key),
        });
        Ok(())
    }

    pub fn binding_changed(&self, store: &AgentsStore) -> bool {
        self.binding.as_ref().is_some_and(|b| !b.scope.current(store) || b.refusal.get().is_some())
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// L'utilisateur retouche le texte ; la référence reste ajoutée à l'envoi.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }

    /// Le texte sans sa ligne de référence finale.
    fn body(&self) -> &str {
        let text = self.text.trim_end();
        match text.rfind('\n') {
            Some(at) if marker_of(&text[at + 1..]) == Some(self.id.as_str()) => text[..at].trim_end(),
            None if marker_of(text) == Some(self.id.as_str()) => "",
            _ => text,
        }
    }

    /// Les pièces jointes au texte (éléments choisis, citations bornées, liens), exactement
    /// comme elles partiront ; `None` : le texte a été entièrement réécrit.
    pub fn evidence(&self) -> Option<&str> {
        (!self.evidence.is_empty() && self.body().ends_with(self.evidence.as_str())).then_some(self.evidence.as_str())
    }

    /// L'intention privée : ce que l'utilisateur demande, sans les pièces ni la référence.
    pub fn intent(&self) -> &str {
        let body = self.body();
        match self.evidence() {
            Some(evidence) => body[..body.len() - evidence.len()].trim_end(),
            None => body,
        }
    }

    /// L'utilisateur a retouché l'intention composée.
    pub fn intent_edited(&self) -> bool {
        self.intent() != self.intro
    }

    /// Remplace l'intention seule : les pièces restent entières, la référence revient à l'envoi.
    pub fn set_intent(&mut self, intent: &str) {
        let mut text = intent.trim_end().to_string();
        if let Some(evidence) = self.evidence() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(evidence);
            text.push('\n');
        }
        self.text = text;
    }

    /// Reprend l'intention retouchée de `previous` (même correction, autre sélection ou tête
    /// relue) : les lignes d'origine restées intactes prennent leur nouvelle version (tête,
    /// branche, compte), les lignes de l'utilisateur restent mot pour mot. Faux : rien à
    /// reprendre.
    pub fn carry_intent(&mut self, previous: &Proposal) -> bool {
        if !previous.intent_edited() {
            return false;
        }
        self.carry_lines(previous.intent(), &previous.intro_digests());
        true
    }

    fn intro_digests(&self) -> Vec<String> {
        self.intro.lines().map(key_digest).collect()
    }

    fn carry_lines(&mut self, intent: &str, old: &[String]) {
        let new: Vec<_> = self.intro.lines().collect();
        if old.len() != new.len() {
            // Les anciennes attentes ne distinguaient pas les lignes personnelles.
            self.set_intent(intent);
            return;
        }
        let carried: Vec<_> = intent.lines().map(|line| {
            let digest = key_digest(line);
            match old.iter().position(|o| *o == digest) {
                Some(n) if !line.trim().is_empty() => new[n],
                _ => line,
            }
        }).collect();
        self.set_intent(&carried.join("\n"));
    }

    /// Le texte qui partira : celui relu, avec sa référence de rapprochement.
    pub fn outgoing(&self) -> String {
        if marker_of(&self.text) == Some(self.id.as_str()) {
            return self.text.clone();
        }
        let mut out = self.text.trim_end().to_string();
        out.push_str(&format!("\n\nReference: {CORRECTION_MARK}{}\n", self.id));
        out
    }

    /// Les contrôles en échec retenus au départ : le lien « test initial ».
    pub fn initial_failures(&self) -> Vec<String> {
        self.items.iter().filter(|i| i.kind == QuoteKind::Check).map(|i| i.id.clone()).collect()
    }
}

fn project_refusal() -> Blocked {
    Blocked::Local(tr(
        "Can’t verify that this folder is the session’s project. Choose the original project or prepare the correction again.",
        "Impossible de vérifier que ce dossier est le projet de la session. Choisis le projet d’origine ou prépare de nouveau la correction.",
    ).into())
}

/// Construit la proposition depuis les éléments cochés, sans aucun effet externe.
pub fn prepare(
    key: &CorrectionKey,
    base: CorrectionBase,
    candidates: &Candidates,
    selection: &Selection,
    destination: Destination,
) -> Result<Proposal, Blocked> {
    if matches!(&destination, Destination::NewSession { project } if project.trim().is_empty() || project.contains('\0')) {
        return Err(project_refusal());
    }
    if !selection.key.same_scope(key) {
        return Err(Blocked::ScopeChanged);
    }
    if head_replaced(&selection.key.head_sha, &key.head_sha) {
        return Err(Blocked::HeadChanged { from: selection.key.head_sha.clone(), to: key.head_sha.clone() });
    }
    if selection.is_empty() {
        return Err(Blocked::Empty);
    }
    if selection.len() > MAX_ITEMS {
        return Err(Blocked::TooMany);
    }
    if let Some(gone) = selection.chosen.iter().find(|id| candidates.get(id).is_none()) {
        return Err(Blocked::ItemGone(gone.clone()));
    }
    let items: Vec<QuoteItem> = candidates
        .items
        .iter()
        .filter(|c| selection.is_chosen(&c.item.id))
        .map(|c| {
            let mut item = c.item.clone();
            if item.kind == QuoteKind::Check && !selection.log_kept(&item.id) {
                item.text = None;
            }
            item
        })
        .collect();
    // Un extrait décoché reste retiré si on recoche le contrôle, sans identifier un autre brouillon.
    let removed: BTreeSet<_> = items.iter()
        .filter(|item| item.kind == QuoteKind::Check && !selection.log_kept(&item.id))
        .map(|item| &item.id)
        .collect();
    let scope = format!(
        "{}|{}|{}|{}|{}|{}|{:?}|{:?}|{:?}",
        key.pr.key(),
        key.account.to_ascii_lowercase(),
        key.task_id,
        key.profile,
        key.device,
        key.head_sha,
        selection.chosen,
        removed,
        destination
    );
    let id = format!("corr-{}", &key_digest(&scope)[..16]);
    let text = compose_correction(&base, &items, &id);
    let (intro, evidence) = split_request(&text, &compose_correction(&base, &[], &id), &id);
    Ok(Proposal { id, binding: None, replacement: None, key: key.clone(), selection_version: selection.version, destination, base, items, text, intro, evidence })
}

/// Sépare la demande composée en intention et pièces. `bare` : la même demande sans élément ;
/// leur préfixe commun s'arrête dans l'en-tête des éléments, quelle que soit la langue.
fn split_request(text: &str, bare: &str, id: &str) -> (String, String) {
    let common = text.bytes().zip(bare.bytes()).take_while(|(a, b)| a == b).count();
    let cut = text.as_bytes()[..common].iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1);
    let rest = &text[cut..];
    let evidence = rest.rfind(&format!("\nReference: {CORRECTION_MARK}{id}")).map_or(rest, |at| &rest[..at]);
    (text[..cut].trim_end().to_string(), evidence.trim_end().to_string())
}

// ---------- revalidation au clic ----------

/// Ce qui vient d'être relu, au moment de valider.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fresh<'a> {
    /// La clé de la PR lue maintenant par la fiche ; `None` : pas lue maintenant.
    pub key: Option<&'a CorrectionKey>,
    pub selection_version: u64,
    pub ci: Option<&'a CiHistory>,
    pub discussions: Option<&'a DiscussionReport>,
    /// La relecture n'a pas pu partir (forge illisible depuis cette fenêtre).
    pub unreadable: Option<&'a str>,
}

/// La tête qu'une source vient de lire, si ce n'est plus celle de `key` : la PR a bougé.
pub fn source_head(key: &CorrectionKey, ci: Option<&CiHistory>, report: Option<&DiscussionReport>) -> Option<String> {
    let from_ci = ci
        .filter(|h| h.status == CiStatus::Fresh && h.target.pr.same(&key.pr) && h.target.account.eq_ignore_ascii_case(&key.account))
        .and_then(|h| h.read_heads().find(|head| head_replaced(&key.head_sha, head)))
        .map(str::to_string);
    from_ci.or_else(|| {
        let r = report.filter(|r| r.key.pr.same(&key.pr) && r.key.account.eq_ignore_ascii_case(&key.account))?;
        if r.head_moved_unverified {
            // Comme pour une CI sans SHA, la fiche demande une relecture sans afficher de cible.
            return Some(String::new());
        }
        r.head_moved.clone().or_else(|| head_replaced(&key.head_sha, &r.key.head_sha).then(|| r.key.head_sha.clone()))
    })
}

/// Le compte qualifie toute la lecture, même si seule l’autre source est citée.
pub fn source_account(key: &CorrectionKey, ci: Option<&CiHistory>, report: Option<&DiscussionReport>) -> Option<Blocked> {
    if let Some(h) = ci.filter(|h| h.target.pr.same(&key.pr) && h.target.account.eq_ignore_ascii_case(&key.account))
        && let CiStatus::AccountChanged(to) = &h.status
    {
        return Some(Blocked::AccountChanged { from: key.account.clone(), to: to.clone() });
    }
    let report = report.filter(|r| r.key.pr.same(&key.pr) && r.key.account.eq_ignore_ascii_case(&key.account))?;
    report.account_change().map(|why| Blocked::Unprovable(why.into()))
}

/// Relit la tête, le compte, la portée et la sélection avant envoi. Chaque source dont un
/// élément a été retenu doit avoir été relue sur la même tête.
pub fn revalidate(proposal: &Proposal, fresh: &Fresh) -> Result<(), Blocked> {
    let was = &proposal.key;
    if let Some(why) = fresh.unreadable {
        return Err(Blocked::Unprovable(why.into()));
    }
    let Some(now) = fresh.key else {
        return Err(Blocked::Unprovable(tr("the pull request is not read now", "la pull request n’est pas lue maintenant").into()));
    };
    if !now.account.eq_ignore_ascii_case(&was.account) {
        return Err(Blocked::AccountChanged { from: was.account.clone(), to: now.account.clone() });
    }
    if !now.same_scope(was) {
        return Err(Blocked::ScopeChanged);
    }
    if head_replaced(&was.head_sha, &now.head_sha) {
        return Err(Blocked::HeadChanged { from: was.head_sha.clone(), to: now.head_sha.clone() });
    }
    // Une source lue après l’autre peut constater le déplacement, même sans élément coché.
    if let Some(to) = source_head(was, fresh.ci, fresh.discussions) {
        return Err(Blocked::HeadChanged { from: was.head_sha.clone(), to });
    }
    if let Some(why) = source_account(was, fresh.ci, fresh.discussions) {
        return Err(why);
    }
    if fresh.selection_version != proposal.selection_version {
        return Err(Blocked::SelectionChanged);
    }
    fn of<'a>(p: &'a Proposal, kinds: &'static [QuoteKind]) -> impl Iterator<Item = &'a QuoteItem> {
        p.items.iter().filter(move |i| kinds.contains(&i.kind))
    }
    let wanted = |kinds: &'static [QuoteKind]| of(proposal, kinds);
    if wanted(&[QuoteKind::Check]).next().is_some() {
        let Some(ci) = fresh.ci else {
            return Err(Blocked::Unprovable(tr("checks were not read again", "les contrôles n’ont pas été relus").into()));
        };
        match &ci.status {
            CiStatus::Fresh => {}
            CiStatus::AccountChanged(_) => return Err(Blocked::ScopeChanged),
            CiStatus::Limited(why) | CiStatus::Unavailable(why) | CiStatus::Forbidden(why) => {
                return Err(Blocked::Unprovable(why.clone()));
            }
            CiStatus::Pending => {
                return Err(Blocked::Unprovable(tr("checks were not read again", "les contrôles n’ont pas été relus").into()));
            }
        }
        if !ci.target.pr.same(&was.pr) || !ci.target.account.eq_ignore_ascii_case(&was.account) {
            return Err(Blocked::ScopeChanged);
        }
        if ci.head.is_none() {
            return Err(Blocked::HeadChanged { from: was.head_sha.clone(), to: String::new() });
        }
        if ci.current().is_none_or(|r| !r.complete) {
            return Err(Blocked::Unprovable(tr("checks are incomplete", "les contrôles sont incomplets").into()));
        }
        let now = candidates(was, Some(ci), None);
        if let Some(gone) = wanted(&[QuoteKind::Check]).find(|i| now.get(&i.id).is_none()) {
            return Err(Blocked::ItemGone(gone.title.clone()));
        }
    }
    if wanted(&[QuoteKind::Thread, QuoteKind::Comment]).next().is_some() {
        let Some(report) = fresh.discussions else {
            return Err(Blocked::Unprovable(tr("discussions were not read again", "les discussions n’ont pas été relues").into()));
        };
        if !report.key.pr.same(&was.pr) {
            return Err(Blocked::ScopeChanged);
        }
        if !report.key.account.eq_ignore_ascii_case(&was.account) {
            return Err(Blocked::AccountChanged { from: was.account.clone(), to: report.key.account.clone() });
        }
        if (wanted(&[QuoteKind::Thread]).next().is_some() && !report.threads.complete())
            || (wanted(&[QuoteKind::Comment]).next().is_some() && !report.general.complete())
        {
            return Err(Blocked::Unprovable(tr(
                "a selected discussion could not be read",
                "une discussion sélectionnée est illisible",
            ).into()));
        }
        let now = candidates(was, None, Some(report));
        if let Some(gone) = wanted(&[QuoteKind::Thread, QuoteKind::Comment]).find(|i| now.get(&i.id).is_none()) {
            return Err(Blocked::ItemGone(gone.title.clone()));
        }
    }
    Ok(())
}

// ---------- registre des envois ----------

/// Où en est une demande.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Proposition relue, rien n'est parti.
    Prepared,
    /// Posée dans le brouillon d'une nouvelle session (`slot`) : rien ne démarre sans son envoi.
    Prefilled { slot: String },
    /// Départ en cours : aucun autre départ.
    Admitting,
    /// Admise une fois (file du fil, ou démarrage de la nouvelle session `task`).
    Admitted { at_ms: i64, task: String },
    /// Effet inconnu : tout départ concurrent attend le rapprochement.
    Uncertain { why: String, task: Option<String> },
    /// Refusée : rien n'est parti, une nouvelle validation est possible.
    Refused { why: String },
}

/// Le point local vérifié après la tentative.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCheck {
    /// Point de sauvegarde ou révision locale vérifiée.
    pub point: String,
    /// Code de sortie connu des tests locaux ; `None` : résultat à lire dans le fil.
    pub exit_code: Option<i32>,
    pub at_ms: i64,
}

/// La CI d'une révision postérieure à la tentative, lue à distance ; jamais déduite du local.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteState {
    /// Aucune nouvelle révision distante : rien n'a été publié.
    NotStarted,
    Pending { sha: String },
    Passing { sha: String },
    Failing { sha: String },
    Unknown { sha: String },
}

/// L'état d'une lecture des contrôles face à la tête de départ ; `None` : aucune tête lue.
fn remote_state(key: &CorrectionKey, ci: &CiHistory) -> Option<RemoteState> {
    let head = ci.head.clone()?;
    if !head_replaced(&key.head_sha, &head) {
        return Some(RemoteState::NotStarted);
    }
    Some(match ci.summary().verdict {
        Verdict::Pending => RemoteState::Pending { sha: head },
        Verdict::Passing => RemoteState::Passing { sha: head },
        Verdict::Failing => RemoteState::Failing { sha: head },
        Verdict::Unknown => RemoteState::Unknown { sha: head },
    })
}

/// Une demande et ses liens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorrectionRecord {
    pub proposal: Proposal,
    pub stage: Stage,
    /// Envois admis : 0 ou 1, jamais plus.
    pub sends: u32,
    /// Seule une admission dans cette file peut céder sa place à une autre sélection.
    queued_key: Option<String>,
    pub initial_failures: Vec<String>,
    pub local: Option<LocalCheck>,
    pub remote: RemoteState,
    /// Retouches et pièces qui n’ont pas pu revenir dans le champ occupé.
    pub recovery: Option<Rc<crate::compose::drafts::Draft>>,
}

impl CorrectionRecord {
    /// La nouvelle CI d'après ce que la fiche a déjà lu : le suivi des contrôles (`ci`), sinon la
    /// tête de la PR liée (`shown`). Sans cela la demande dirait « pas commencée » à côté d'une CI
    /// terminée, jusqu'à une relecture demandée à la main.
    pub fn with_remote(mut self, ci: Option<&CiHistory>, shown: Option<&str>) -> Self {
        if !matches!(self.stage, Stage::Admitted { .. }) {
            return self;
        }
        let key = &self.proposal.key;
        let read = ci
            .filter(|h| h.target.pr.same(&key.pr) && h.target.account.eq_ignore_ascii_case(&key.account))
            .and_then(|h| remote_state(key, h))
            .filter(|state| *state != RemoteState::NotStarted);
        if let Some(state) = read {
            self.remote = state;
        } else if self.remote == RemoteState::NotStarted && let Some(sha) = shown.filter(|sha| full_sha(sha) && head_replaced(&key.head_sha, sha)) {
            self.remote = RemoteState::Unknown { sha: sha.into() };
        }
        self
    }

    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Admitting | Stage::Uncertain { .. })
    }
}

/// Les demandes connues, par tâche.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    records: Vec<CorrectionRecord>,
}

impl Ledger {
    pub fn record(&self, id: &str) -> Option<&CorrectionRecord> {
        self.records.iter().find(|r| r.proposal.id == id)
    }

    fn record_mut(&mut self, id: &str) -> Option<&mut CorrectionRecord> {
        self.records.iter_mut().find(|r| r.proposal.id == id)
    }

    /// La fiche retrouve la demande confirmée, même si sa référence existait avant
    /// un autre brouillon. Seul le clic la remet en dernier, jamais la réponse.
    fn confirmed(&mut self, id: &str) {
        let i = self.records.iter().position(|r| r.proposal.id == id).expect("demande confirmée");
        self.records[i].stage = Stage::Prepared;
        self.records[i..].rotate_left(1);
    }

    /// Le dernier résultat de la tâche pour cette PR. Un simple brouillon ne le masque pas.
    pub fn latest_for(&self, task_id: &str, pr: &PrRef, profile: &str) -> Option<&CorrectionRecord> {
        self.records
            .iter()
            .rev()
            .find(|r| r.stage != Stage::Prepared && r.proposal.key.task_id == task_id && r.proposal.key.pr.same(pr) && r.proposal.key.profile == profile)
    }

    pub fn uncertain_for<'a>(&'a self, key: &'a CorrectionKey) -> impl Iterator<Item = &'a CorrectionRecord> {
        self.records.iter().filter(move |r| matches!(r.stage, Stage::Uncertain { .. }) && r.proposal.key.same_scope(key))
    }

    /// La demande posée dans le brouillon `slot` d'une nouvelle session.
    pub fn by_slot(&self, slot: &str) -> Option<&CorrectionRecord> {
        self.records.iter().rev().find(|r| matches!(&r.stage, Stage::Prefilled { slot: s } if s == slot))
    }

    pub fn recoverable(&self, profile: &str) -> Option<&CorrectionRecord> {
        self.records.iter().rev().find(|r| r.proposal.key.profile == profile && r.recovery.is_some())
    }

    pub fn save_draft(&mut self, id: &str, draft: Rc<crate::compose::drafts::Draft>) {
        if let Some(record) = self.record_mut(id) {
            record.recovery = Some(draft);
        }
    }

    /// Une ancienne notification ne peut reprendre une restitution plus récente.
    pub fn restore_draft(&mut self, id: &str, draft: &Rc<crate::compose::drafts::Draft>, slot: &str) -> bool {
        let Some(record) = self.record_mut(id) else { return false };
        if !record.recovery.as_ref().is_some_and(|kept| Rc::ptr_eq(kept, draft)) {
            return false;
        }
        record.recovery = None;
        self.prefilled(id, slot);
        true
    }

    /// Une admission en cours ou incertaine pour la tâche : tout autre départ attend.
    pub fn suspended(&self, task_id: &str) -> Option<&CorrectionRecord> {
        self.records.iter().find(|r| r.proposal.key.task_id == task_id && r.busy())
    }

    /// Garde la proposition relue. Une proposition déjà partie (même référence) est refusée.
    pub fn keep(&mut self, proposal: Proposal) -> Result<(), Blocked> {
        // Une nouvelle préparation peut avoir la même référence après A → B → A.
        // La clé de la ligne retirée sera exigée à nouveau à l'admission.
        if proposal.replacement.as_ref().is_some_and(|(_, old)| *old == proposal.id)
            && self.record(&proposal.id).is_some_and(|r|
                matches!(r.stage, Stage::Admitted { .. }) && r.proposal.destination == Destination::Thread)
        {
            self.records.retain(|r| r.proposal.id != proposal.id);
        }
        match self.record_mut(&proposal.id) {
            Some(r) if r.sends > 0 || matches!(r.stage, Stage::Admitted { .. }) => Err(Blocked::AlreadySent),
            Some(r) if r.busy() || r.recovery.is_some() || matches!(r.stage, Stage::Prefilled { .. }) => Err(Blocked::Suspended),
            Some(r) => {
                r.initial_failures = proposal.initial_failures();
                // Seule la confirmation suivante retire le motif du dernier refus.
                r.proposal = proposal;
                Ok(())
            }
            None => {
                self.records.push(CorrectionRecord {
                    initial_failures: proposal.initial_failures(),
                    proposal,
                    stage: Stage::Prepared,
                    sends: 0,
                    queued_key: None,
                    local: None,
                    remote: RemoteState::NotStarted,
                    recovery: None,
                });
                Ok(())
            }
        }
    }

    /// Seul le brouillon local, encore sans effet, peut être abandonné.
    pub fn discard_draft(&mut self, id: &str) -> bool {
        let Some(i) = self.records.iter().position(|r| r.proposal.id == id && r.sends == 0
            && matches!(r.stage, Stage::Prepared | Stage::Refused { .. })) else { return false };
        self.records.remove(i);
        true
    }

    /// L'utilisateur a relu le fil et retiré de la file une demande dont l'arrivée reste inconnue :
    /// elle peut être préparée de nouveau. Sa référence trouvée dans le fil l'en empêche toujours.
    fn withdraw(&mut self, id: &str) {
        self.records.retain(|r| r.proposal.id != id || !matches!(r.stage, Stage::Admitted { .. }));
    }

    /// Remplace le texte relu d'une proposition pas encore partie.
    pub fn edit(&mut self, id: &str, text: &str) -> bool {
        match self.record_mut(id) {
            Some(r) if matches!(r.stage, Stage::Prepared | Stage::Refused { .. }) => {
                r.proposal.set_text(text);
                true
            }
            _ => false,
        }
    }

    /// Remplace l'intention d'une proposition pas encore partie ; ses pièces restent entières.
    pub fn edit_intent(&mut self, id: &str, intent: &str) -> bool {
        match self.record_mut(id) {
            Some(r) if matches!(r.stage, Stage::Prepared | Stage::Refused { .. }) => {
                r.proposal.set_intent(intent);
                true
            }
            _ => false,
        }
    }

    /// Ouvre le départ unique de `id`.
    pub fn begin_admission(&mut self, id: &str) -> Result<(), Blocked> {
        let Some(record) = self.record(id) else {
            return Err(Blocked::Unprovable(tr("prepare the correction again", "prépare de nouveau la correction").into()));
        };
        if record.sends > 0 || matches!(record.stage, Stage::Admitted { .. }) {
            return Err(Blocked::AlreadySent);
        }
        let task = record.proposal.key.task_id.clone();
        if record.busy() || self.suspended(&task).is_some() {
            return Err(Blocked::Suspended);
        }
        let record = self.record_mut(id).expect("trouvée");
        record.stage = Stage::Admitting;
        Ok(())
    }

    /// Le départ a été admis : un envoi, jamais deux.
    pub fn admitted(&mut self, id: &str, task: &str, at_ms: i64) -> bool {
        match self.record_mut(id) {
            Some(r) if r.stage == Stage::Admitting => {
                r.stage = Stage::Admitted { at_ms, task: task.into() };
                r.sends = 1;
                true
            }
            _ => false,
        }
    }

    /// La revalidation d'une demande confirmée l'a refusée : rien n'est parti, elle reste
    /// reprenable (texte, sélection et pièces gardés).
    pub fn refuse(&mut self, id: &str, why: &str) -> bool {
        match self.record_mut(id) {
            Some(r) if matches!(r.stage, Stage::Prepared | Stage::Refused { .. }) => {
                r.stage = Stage::Refused { why: why.into() };
                true
            }
            _ => false,
        }
    }

    /// Le départ a été refusé : rien n'est parti.
    pub fn refused(&mut self, id: &str, why: &str) -> bool {
        match self.record_mut(id) {
            Some(r) if r.stage == Stage::Admitting => {
                r.stage = Stage::Refused { why: why.into() };
                true
            }
            _ => false,
        }
    }

    /// L'effet du départ est inconnu : les départs concurrents attendent.
    pub fn uncertain(&mut self, id: &str, why: &str) -> bool {
        self.uncertain_start(id, None, why)
    }

    pub fn uncertain_start(&mut self, id: &str, task: Option<String>, why: &str) -> bool {
        match self.record_mut(id) {
            Some(r) if r.stage == Stage::Admitting => {
                r.stage = Stage::Uncertain { why: why.into(), task };
                true
            }
            _ => false,
        }
    }

    /// Seul le reçu de la tâche attendue lève le doute. Un fil vide,
    /// même chargé, ne prouve pas que le harness a refusé la commande.
    pub fn reconcile(&mut self, id: &str, delivered: Option<Option<&str>>, at_ms: i64) -> bool {
        let Some(Some(task)) = delivered else { return false };
        let Some(r) = self.record_mut(id) else { return false };
        let Stage::Uncertain { task: started, .. } = &r.stage else { return false };
        let expected = match &r.proposal.destination {
            Destination::Thread => Some(r.proposal.key.task_id.as_str()),
            Destination::NewSession { .. } => started.as_deref(),
        };
        if expected != Some(task) { return false; }
        r.stage = Stage::Admitted { at_ms, task: task.into() };
        r.sends = 1;
        true
    }

    /// La proposition est posée dans le brouillon `slot` d'une nouvelle session.
    pub fn prefilled(&mut self, id: &str, slot: &str) -> bool {
        match self.record_mut(id) {
            Some(r) if matches!(r.stage, Stage::Prepared | Stage::Refused { .. }) => {
                r.stage = Stage::Prefilled { slot: slot.into() };
                true
            }
            _ => false,
        }
    }

    /// Le brouillon d'une nouvelle session ne porte plus la demande (vidé ou réécrit).
    pub fn release_slot(&mut self, slot: &str) {
        for r in &mut self.records {
            if r.recovery.is_none() && matches!(&r.stage, Stage::Prefilled { slot: s } if s == slot) {
                r.stage = Stage::Prepared;
            }
        }
    }

    /// Le point local vérifié, seulement après une admission.
    pub fn record_local(&mut self, id: &str, local: LocalCheck) -> bool {
        match self.record_mut(id) {
            Some(r) if matches!(r.stage, Stage::Admitted { .. }) => {
                r.local = Some(local);
                true
            }
            _ => false,
        }
    }

    /// Une CI lue à distance : seule une révision différente de la tête de départ compte comme
    /// nouvelle CI. Le résultat local n'y entre jamais. Aucun fil n'est marqué résolu.
    pub fn observe_remote(&mut self, id: &str, ci: &CiHistory) -> bool {
        let Some(r) = self.record_mut(id).filter(|r| matches!(r.stage, Stage::Admitted { .. })) else {
            return false;
        };
        let key = &r.proposal.key;
        if !ci.target.pr.same(&key.pr) || !ci.target.account.eq_ignore_ascii_case(&key.account) || ci.status != CiStatus::Fresh {
            return false;
        }
        let Some(state) = remote_state(key, ci) else { return false };
        r.remote = state;
        true
    }

    /// Changement de profil : les demandes d'un autre profil disparaissent, sauf une admission
    /// incertaine qui attend encore son rapprochement.
    pub fn retain_profile(&mut self, profile: &str) {
        self.records.retain(|r| r.proposal.key.profile == profile || r.busy() || r.recovery.is_some());
    }

    pub fn gate(&self, slot: &str, text: &str, project: Option<&str>, profile: &str) -> Gate {
        self.gate_draft(slot, self.by_slot(slot).map(|r| r.proposal.id.as_str()), text, |wanted| project == Some(wanted), profile)
    }

    /// La marque du brouillon fait foi. La référence du message sert uniquement
    /// au rapprochement et au refus des copies sans provenance. `in_project` : le brouillon est
    /// dans ce projet, ou dans un de ses worktrees.
    pub fn gate_draft(&self, slot: &str, marked: Option<&str>, text: &str, in_project: impl Fn(&str) -> bool, profile: &str) -> Gate {
        let reference = marker_of(text);
        let Some(id) = marked.or(reference) else { return Gate::Plain };
        let again = || Blocked::Unprovable(tr(
            "this correction can’t be checked from here, prepare it again from the session card (it needs a wide enough window)",
            "cette correction ne peut pas être revérifiée d’ici, prépare-la de nouveau depuis la fiche de la session (elle demande une fenêtre assez large)",
        ).into());
        let Some(record) = self.record(id) else { return Gate::Blocked(again()) };
        if record.sends > 0 || matches!(record.stage, Stage::Admitted { .. }) {
            return Gate::Blocked(Blocked::AlreadySent);
        }
        if record.busy() || self.suspended(&record.proposal.key.task_id).is_some() {
            return Gate::Blocked(Blocked::Suspended);
        }
        if marked.is_none() || reference != marked || record.recovery.is_some()
            || !matches!(&record.stage, Stage::Prefilled { slot: s } if s == slot)
        {
            return Gate::Blocked(again());
        }
        if record.proposal.key.profile != profile {
            return Gate::Blocked(Blocked::ScopeChanged);
        }
        let Destination::NewSession { project: wanted } = &record.proposal.destination else {
            return Gate::Blocked(again());
        };
        if !in_project(wanted) {
            return Gate::Blocked(project_refusal());
        }
        Gate::Recheck(id.to_string())
    }

    /// La session n'existe plus : ses propositions non parties disparaissent.
    pub fn task_gone(&mut self, task_id: &str) {
        self.records
            .retain(|r| r.proposal.key.task_id != task_id || r.recovery.is_some() || !matches!(r.stage, Stage::Prepared | Stage::Prefilled { .. } | Stage::Refused { .. }));
    }
}

/// Ce que vaut l'envoi d'un brouillon de nouvelle session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Pas une demande de correction : le démarrage habituel.
    Plain,
    /// Une demande posée ici : revalider au clic, puis démarrer.
    Recheck(String),
    /// Refusé, avec le motif.
    Blocked(Blocked),
}

/// Relit la PR pour une proposition (E/S de la forge, fournies par la fiche) ; `None` : la forge
/// n'est pas lisible depuis cette fenêtre, la revalidation est improuvable.
pub type Rechecker = std::rc::Rc<dyn Fn(&Proposal, &mut App) -> Option<gpui_kit::Task<Result<(), Blocked>>>>;

/// Revalidation d'une proposition déjà posée (nouvelle session) avec des lectures neuves : la
/// portée est celle de la proposition, la tête est celle relue par chaque source.
pub fn revalidate_reads(proposal: &Proposal, ci: Option<&CiHistory>, discussions: Option<&DiscussionReport>) -> Result<(), Blocked> {
    revalidate(
        proposal,
        &Fresh { key: Some(&proposal.key), selection_version: proposal.selection_version, ci, discussions, unreadable: None },
    )
}

// ---------- libellés (anglais puis français) ----------

/// L'état de la demande.
pub fn stage_label(r: &CorrectionRecord) -> String {
    match &r.stage {
        Stage::Prepared => tr("Draft ready · nothing sent", "Brouillon prêt · rien n’est parti").into(),
        Stage::Prefilled { .. } => tr(
            "In the new session draft · starts only when you send it there",
            "Dans le brouillon de la nouvelle session · ne démarre qu’à ton envoi",
        )
        .into(),
        Stage::Admitting => tr("Sending…", "Envoi…").into(),
        Stage::Admitted { .. } if r.remote == RemoteState::NotStarted => {
            tr("Sent once · nothing published", "Envoyée une fois · rien n’est publié").into()
        }
        Stage::Admitted { .. } => tr("Sent once", "Envoyée une fois").into(),
        Stage::Uncertain { why, .. } => tr_format!(
            "Send not confirmed ({why}) · check the thread",
            "Envoi non confirmé ({why}) · vérifie le fil"
        ),
        Stage::Refused { why } => tr_format!("Not sent: {why}", "Non envoyée : {why}"),
    }
}

/// Le point local vérifié, séparé du résultat distant.
pub fn local_label(r: &CorrectionRecord) -> String {
    match &r.local {
        None => tr("Local check: not recorded yet", "Vérification locale : pas encore relevée").into(),
        Some(LocalCheck { point, exit_code: Some(0), .. }) => tr_format!(
            "Local check passed at {} (exit 0)",
            "Vérification locale réussie à {} (code 0)",
            short(point)
        ),
        Some(LocalCheck { point, exit_code: Some(code), .. }) => tr_format!(
            "Local check failed at {} (exit {code})",
            "Vérification locale en échec à {} (code {code})",
            short(point)
        ),
        Some(LocalCheck { point, exit_code: None, .. }) => tr_format!(
            "Local point {} · result in the thread",
            "Point local {} · résultat dans le fil",
            short(point)
        ),
    }
}

/// La nouvelle CI distante ; jamais « réussie » sans lecture distante d'une nouvelle révision.
pub fn remote_label(r: &CorrectionRecord) -> String {
    match &r.remote {
        RemoteState::NotStarted => tr(
            "New CI: not started · nothing was published",
            "Nouvelle CI : pas commencée · rien n’a été publié",
        )
        .into(),
        RemoteState::Pending { sha } => tr_format!(
            "New CI on {}: running · not green",
            "Nouvelle CI sur {} : en cours · pas au vert",
            short(sha)
        ),
        RemoteState::Passing { sha } => tr_format!(
            "New CI on {}: required checks passed",
            "Nouvelle CI sur {} : contrôles requis réussis",
            short(sha)
        ),
        RemoteState::Failing { sha } => tr_format!(
            "New CI on {}: failing",
            "Nouvelle CI sur {} : en échec",
            short(sha)
        ),
        RemoteState::Unknown { sha } => tr_format!(
            "New CI on {}: not confirmed · not green",
            "Nouvelle CI sur {} : non confirmée · pas au vert",
            short(sha)
        ),
    }
}

/// Les fils choisis restent ouverts sur GitHub : aucune résolution implicite.
pub fn threads_note(r: &CorrectionRecord) -> Option<String> {
    r.proposal.items.iter().any(|i| i.kind == QuoteKind::Thread).then(|| {
        tr(
            "Selected threads stay open on GitHub until you resolve them there.",
            "Les fils choisis restent ouverts sur GitHub tant que tu ne les résous pas.",
        )
        .into()
    })
}

// ---------- rapprochement ----------

/// La référence `id` se trouve dans les messages de l'utilisateur du fil `task_id` ou dans sa
/// file identifiée. Le texte libre de la file et les échos ne sont pas des reçus.
pub fn delivered_in(store: &AgentsStore, task_id: &str, id: &str) -> bool {
    in_transcript(store, task_id, id) || store.queues.get(task_id)
        .is_some_and(|q| q.items.iter().any(|m| m.correction.as_ref().is_some_and(|c| c.id == id)))
}

fn in_transcript(store: &AgentsStore, task_id: &str, id: &str) -> bool {
    store.logs.get(task_id).is_some_and(|log| {
        log.entries.iter().filter(|e| e.role == Role::User).any(|e| {
            e.content.iter().any(|b| matches!(b, Block::Text { text } if marker_of(text) == Some(id)))
        })
    })
}

/// Le point local après la tentative : la session admise est libre, sa demande est dans le fil
/// (plus d'écho en attente) et ses changements ont un point de sauvegarde. Le code de sortie des
/// tests reste inconnu ici (`None`) : il se lit dans le fil, jamais déduit.
pub fn local_point(store: &AgentsStore, record: &CorrectionRecord, at_ms: i64) -> Option<LocalCheck> {
    let Stage::Admitted { task, .. } = &record.stage else { return None };
    let idle = store.tasks.get(task).is_some_and(|t| t.state == crate::harness::TaskState::Idle);
    let in_log = store.logs.get(task).is_some_and(|log| {
        log.entries.iter().filter(|e| e.role == Role::User).any(|e| {
            e.content.iter().any(|b| matches!(b, Block::Text { text } if marker_of(text) == Some(record.proposal.id.as_str())))
        })
    });
    let point = store.changes.get(task).and_then(crate::store::ChangesSlot::data).and_then(|d| d.checkpoint.clone())?;
    (idle && in_log && !store.echoes.contains_key(task)).then_some(LocalCheck { point, exit_code: None, at_ms })
}

// ---------- store global ----------

/// Ce qui a été confirmé au clic : la demande exacte, l'abonnement au harness et les PR liées à
/// sa session à ce moment. Tout écart à l'arrivée de la relecture annule le départ, en le disant.
pub struct Confirmed {
    proposal: Proposal,
    scope: PrHeadRead,
    epoch: u64,
    links: Result<LinkScope, Blocked>,
    start: Option<StartOptions>,
    thread: Option<ThreadOptions>,
    refusal: std::rc::Rc<std::cell::OnceCell<PrHeadChange>>,
}

pub fn queue_review() -> &'static str {
    tr("Correction paused. Select “Prepare again” in the queue, then review the pull request.",
        "Correction retenue. Choisis « Préparer de nouveau » dans la file, puis relis la pull request.")
}

/// La file fait foi tant que son admission n'a pas donné de reçu du harness.
pub fn queued_notice(m: &QueuedMessage) -> Option<&'static str> {
    let c = m.correction.as_ref()?;
    match m.state {
        QueueState::Waiting if c.revising => Some(tr(
            "Review the pull request. Confirming replaces the queued correction.",
            "Relis la pull request. La confirmation remplacera la correction en attente.",
        )),
        QueueState::Waiting if m.reason.is_some() => Some(queue_review()),
        QueueState::Uncertain => Some(tr(
            "Correction unconfirmed. Check the harness log in the queue.",
            "Correction non confirmée. Vérifie le journal du harness dans la file.",
        )),
        _ => None,
    }
}

impl Confirmed {
    pub(crate) fn queued(&self) -> QueuedCorrection {
        self.proposal.queue_mark()
    }

    pub(crate) fn queued_intro(&self) -> Vec<String> {
        if self.proposal.intent_edited() { self.proposal.intro_digests() } else { Vec::new() }
    }

    pub(crate) fn replacement(&self) -> Option<(&str, &str)> {
        self.proposal.replacement.as_ref().map(|(key, old)| (key.as_str(), old.as_str()))
    }

    pub(crate) fn before_send(&self, s: &AgentsStore, task: &str, m: &QueuedMessage,
        target: &crate::store::SendTarget, cx: &mut App) -> Result<(), Blocked>
    {
        if self.proposal.key.task_id != task || m.task_id != task || m.correction.as_ref() != Some(&self.queued())
            || m.text != self.proposal.outgoing() || !m.files.is_empty() || m.confirmed_to.is_some() || m.mode.is_some() || m.origin.is_some()
        {
            return Err(Blocked::ScopeChanged);
        }
        PrCorrections::verify_source(self, Ok(()), s, cx)?;
        self.verify_target(s, Some(target), cx)
    }

    fn verify_target(&self, s: &AgentsStore, target: Option<&crate::store::SendTarget>, cx: &mut App) -> Result<(), Blocked> {
        let current = ThreadOptions::capture(s, &self.proposal.key.task_id, cx);
        if self.thread.as_ref() != Some(&current) || current.target == crate::store::SendTarget::Wait
            || target.is_some_and(|t| *t != current.target)
        {
            return Err(Blocked::Local(tr(
                "The engine, account or session settings changed. Review the request before sending.",
                "Le moteur, le compte ou les options de session ont changé. Relis la demande avant l’envoi.",
            ).into()));
        }
        Ok(())
    }

    pub fn id(&self) -> &str {
        &self.proposal.id
    }

    /// Fige également ce qui est implicite dans la commande du harness.
    pub fn approve_start(&mut self, options: StartOptions) {
        self.start = Some(options);
    }

    /// Dernière décision sur la commande figée, après la vérification du dossier.
    pub(crate) fn before_start(self, call: &crate::harness::StartCall, s: &AgentsStore, cx: &mut App) -> Result<(), String> {
        use crate::defaults::{Readiness, needs_instance, offered_engines, ready_instances_of};

        let options = StartOptions::capture(s, &call.engine, call.account.as_deref(), call.instance.as_deref(),
            call.model.as_deref(), Some(call.permission_mode), cx);
        if self.start.as_ref() != Some(&options) || call.workers != options.workers
            || (s.text_only() && !call.attachments.is_empty())
        {
            return Err(tr(
                "The start settings changed. Review the session before sending again.",
                "Les options de démarrage ont changé. Vérifie la session avant de renvoyer.",
            ).into());
        }
        let corrections = PrCorrections::global(cx);
        let c = corrections.read(cx);
        c.verify(&self, Ok(()), s, cx).map_err(|why| why.text())?;
        let source = s.tasks.get(&self.proposal.key.task_id);
        if !matches!(&self.proposal.destination, Destination::NewSession { project }
            if source.is_some_and(|t| t.repo == *project)
                && inser_core::git::worktrees::same_folder(&call.repo, project))
        {
            return Err(project_refusal().text());
        }
        if marker_of(&call.consigne) != Some(self.id())
            || call.placement != crate::harness::Placement::Worktree
            || !c.ledger.record(self.id()).is_some_and(|r| r.stage == Stage::Admitting)
        {
            return Err(Blocked::ScopeChanged.text());
        }
        let engine = offered_engines(&s.engines).into_iter().find(|e| e.id == call.engine);
        let instances = s.providers.instances.as_deref();
        let available = match needs_instance(engine, instances) {
            Some(true) => ready_instances_of(&call.engine, instances).first().is_some_and(|i| Some(&i.id) == call.instance.as_ref()),
            Some(false) => call.instance.is_none(),
            None => false,
        };
        if !available || call.account.as_ref().is_some_and(|id| !s.session_accounts(&call.engine).iter().any(|a| a.account.id == *id))
            // Bash n'annonce pas l'état des moteurs : son démarrage dit lui-même ce qui manque.
            || engine.is_none_or(|e| !s.is_bash() && matches!(s.start_readiness(e, call.account.as_deref()),
                Readiness::Program | Readiness::Disabled | Readiness::SignIn))
        {
            return Err(tr(
                "The engine or account is no longer available. Review the session before sending again.",
                "Le moteur ou le compte n’est plus disponible. Vérifie la session avant de renvoyer.",
            ).into());
        }
        Ok(())
    }

    fn watch(proposal: Proposal, store: &Entity<AgentsStore>, cx: &mut App) -> Self {
        let (scope, epoch, links, refusal) = store.update(cx, |s, cx| {
            let key = &proposal.key;
            // Une divergence déjà présente au clic peut venir d’une sauvegarde ratée.
            // Elle interdit le départ, sans prouver le sens d’un déplacement.
            let links = match link_scope(s, &proposal, cx) {
                Err(Blocked::HeadChanged { .. }) => Err(Blocked::Local(tr(
                    "The saved revision differs from the one shown. Refresh the pull request before sending.",
                    "La révision enregistrée diffère de celle affichée. Actualise la pull request avant d’envoyer.",
                ).into())),
                other => other,
            };
            let refusal = proposal.binding.as_ref().map_or_else(|| s.watch_pr_head(key), |b| b.refusal.clone());
            (s.pr_head_read(&key.task_id), s.epoch, links, refusal)
        });
        let thread = (proposal.destination == Destination::Thread)
            .then(|| store.update(cx, |s, cx| ThreadOptions::capture(s, &proposal.key.task_id, cx)));
        Self { proposal, scope, epoch, links, refusal, thread, start: None }
    }
}

/// La session enregistrée peut rester inchangée quand un autre compositeur
/// choisit le moteur du prochain tour. Résoudre comme la file à l’admission.
#[derive(PartialEq)]
struct ThreadOptions {
    target: crate::store::SendTarget,
    account: Option<String>,
    isolation: Option<crate::harness::Isolation>,
    meta: crate::store::TaskMeta,
    resume: bool,
    workers: Option<bool>,
    mode: Option<crate::harness::PermissionMode>,
}

impl ThreadOptions {
    fn capture(s: &AgentsStore, task_id: &str, cx: &mut App) -> Self {
        use crate::harness::TaskState;
        let task = s.tasks.get(task_id);
        let resume = task.is_some_and(|t| matches!(t.state, TaskState::Closed | TaskState::Failed));
        let engine = s.shown_engine(task_id);
        let target = crate::store::send_target(
            task.map_or("", |t| &t.engine), task.and_then(|t| t.account.as_deref()),
            s.engine_switch_protocol, s.engine_choice.get(task_id), engine.as_deref(),
            TurnChoice { fast: Some(None), ..Default::default() },
        );
        Self {
            target,
            account: s.shown_account(task_id).map(|a| a.account.id.clone()),
            isolation: task.and_then(|t| t.isolation),
            meta: s.meta.get(task_id).cloned().unwrap_or_default(),
            resume,
            workers: engine.filter(|_| resume).and_then(|e| s.resume_workers(task_id, &e, cx)),
            mode: s.mode_choice.get(task_id).copied(),
        }
    }
}

/// Données résolues par le compteur, le catalogue et les réglages. Le choix
/// implicite peut rester identique alors que le compte réellement servi change.
#[derive(Clone, PartialEq)]
pub struct StartOptions {
    engine: String,
    account: Option<String>,
    selected: Option<String>,
    preference: Option<String>,
    instance: Option<String>,
    model: Option<crate::harness::ModelInfo>,
    mode: Option<crate::harness::PermissionMode>,
    placement: crate::harness::Placement,
    workers_on: bool,
    workers: Option<bool>,
}

impl StartOptions {
    pub fn capture(s: &AgentsStore, engine: &str, account: Option<&str>, instance: Option<&str>,
        model: Option<&str>, mode: Option<crate::harness::PermissionMode>, cx: &mut App) -> Self
    {
        let prefs = crate::defaults::TaskDefaultsStore::global(cx);
        let defaults = &prefs.read(cx).defaults;
        let models = s.models.get(&crate::store::catalog_key(engine, instance));
        Self {
            engine: engine.into(),
            account: s.account_on(engine, account).map(|a| a.account.id.clone()),
            selected: account.map(str::to_owned),
            preference: defaults.accounts.get(crate::model_visibility::same_engine(engine)).cloned(),
            instance: instance.map(str::to_owned),
            model: models.and_then(|list| list.iter().find(|m| model.is_none_or(|id| id == m.id))).cloned(),
            mode,
            placement: crate::harness::Placement::Worktree,
            workers_on: defaults.workers,
            workers: (defaults.workers && s.worker_start_issue(engine, crate::harness::Placement::Worktree, mode).is_none()).then_some(true),
        }
    }
}

/// La génération locale distingue deux choix à la même milliseconde. Pour une écriture
/// extérieure à ce store, seules les identités et dates effectivement enregistrées font foi.
#[derive(Clone, PartialEq)]
struct LinkScope {
    revision: u64,
    epoch: u64,
    session: Option<SourceSession>,
    prs: Vec<(String, i64)>,
    unlinked_at_ms: Option<i64>,
}

#[derive(Clone, PartialEq)]
struct SourceSession {
    id: String,
    project: String,
    engine: String,
    instance: String,
    account: Option<String>,
}

fn link_scope(store: &AgentsStore, proposal: &Proposal, cx: &App) -> Result<LinkScope, Blocked> {
    let key = &proposal.key;
    let task_id = &key.task_id;
    if let Destination::NewSession { project } = &proposal.destination
        && store.tasks.get(task_id).is_none_or(|t| t.repo != *project)
    {
        return Err(project_refusal());
    }
    let saved = store.pr_links(task_id, cx).map_err(Blocked::Local)?;
    if let Some(binding) = &proposal.binding {
        let current = match binding.linked_at_ms {
            Some(at) => saved.links.iter().any(|l| l.pr.same(&key.pr) && l.linked_at_ms == at),
            None => saved.links.is_empty() && store.automatic_pr_revision(key).is_some(),
        };
        if !current || !binding.scope.current(store) {
            return Err(Blocked::ScopeChanged);
        }
    }
    if let Some(snapshot) = saved.cached(&key.pr) {
        if !key.account.eq_ignore_ascii_case(&snapshot.account) || !full_sha(&snapshot.head_sha) {
            return Err(Blocked::ScopeChanged);
        }
        if head_replaced(&key.head_sha, &snapshot.head_sha) {
            return Err(Blocked::HeadChanged { from: key.head_sha.clone(), to: snapshot.head_sha.clone() });
        }
    }
    let mut prs: Vec<_> = saved.links.iter().map(|l| (l.pr.key(), l.linked_at_ms)).collect();
    prs.sort();
    Ok(LinkScope {
        revision: store.pr_link_revision(task_id),
        epoch: store.epoch,
        session: store.tasks.get(task_id).map(|t| SourceSession {
            id: t.task_id.clone(), project: t.repo.clone(), engine: t.engine.clone(),
            instance: t.instance.clone(), account: t.account.clone(),
        }),
        prs,
        unlinked_at_ms: saved.unlinked_at_ms,
    })
}

/// Les demandes de correction de l'application (toutes fiches confondues).
#[derive(Default)]
pub struct PrCorrections {
    pub ledger: Ledger,
    prefills: HashMap<String, LinkScope>,
    reconciling: BTreeSet<String>,
    /// Posé par la fiche : relit la forge pour une proposition.
    rechecker: Option<Rechecker>,
    /// Les revalidations confirmées en cours, par demande : une seule à la fois.
    checks: HashMap<String, u64>,
    next_attempt: u64,
    /// La fiche peut encore attendre sa propre lecture après le refus de la confirmation.
    reads: Vec<(String, Weak<Cell<bool>>)>,
    /// Seul le clic désigne la demande dont le refus peut apparaître dans le fil.
    /// Une réponse tardive change son propre état, jamais ce choix ni un masquage.
    notice_for: HashMap<String, String>,
}

struct PrCorrectionsGlobal(Entity<PrCorrections>);
impl Global for PrCorrectionsGlobal {}

impl PrCorrections {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<PrCorrectionsGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| Self::default());
        cx.set_global(PrCorrectionsGlobal(entity.clone()));
        entity
    }

    pub fn prefill(&mut self, id: &str, slot: &str, store: &AgentsStore, cx: &mut Context<Self>) -> Result<(), Blocked> {
        let record = self.ledger.record(id).ok_or(Blocked::ScopeChanged)?;
        let key = &record.proposal.key;
        if let Some(reason) = Self::thread_refusal(store, key) {
            return Err(Blocked::Local(reason));
        }
        let links = link_scope(store, &record.proposal, cx)?;
        if self.ledger.suspended(&key.task_id).is_some() || !self.ledger.prefilled(id, slot) {
            return Err(Blocked::Suspended);
        }
        self.prefills.insert(id.into(), links);
        cx.notify();
        Ok(())
    }

    pub fn set_rechecker(&mut self, rechecker: Rechecker) {
        self.rechecker = Some(rechecker);
    }

    /// Relit la forge pour la proposition `id` ; `None` : improuvable d'ici (aucun relecteur,
    /// proposition inconnue ou forge illisible).
    pub fn recheck(this: &Entity<Self>, id: &str, store: &Entity<AgentsStore>, cx: &mut App)
        -> Option<(Confirmed, gpui_kit::Task<Result<(), Blocked>>)>
    {
        let (rechecker, proposal) = {
            let me = this.read(cx);
            (me.rechecker.clone()?, me.ledger.record(id)?.proposal.clone())
        };
        let mut confirmed = Confirmed::watch(proposal, store, cx);
        if confirmed.links.as_ref().is_ok_and(|links| this.read(cx).prefills.get(id) != Some(links)) {
            confirmed.links = Err(Blocked::ScopeChanged);
        }
        let task = rechecker(&confirmed.proposal, cx)?;
        Some((confirmed, task))
    }

    /// Reprendre sur place ne confère aucun accord de départ. Le nouveau témoin
    /// veille dès le clic, mais ne remplace l’ancien qu’après la lecture complète.
    pub fn renew(this: &Entity<Self>, id: &str, slot: crate::store::DraftSlot, store: &Entity<AgentsStore>, cx: &mut App)
        -> Result<gpui_kit::Task<Result<(), Blocked>>, Blocked>
    {
        let drafts = crate::compose::drafts::DraftsStore::global(cx);
        let expected = id.to_owned();
        let same_draft = move |c: &Self, s: &AgentsStore, cx: &App| {
            let d = drafts.read(cx);
            let key = slot.key();
            let draft = d.draft(key);
            if d.reading_attachments(key) || d.picking_folder(key) || s.starting_draft_slots().contains(&slot)
                || c.ledger.gate_draft(key, d.correction_id(key), &draft.text, |wanted| s.draft_in(slot, wanted),
                    &s.draft_profile()) != Gate::Recheck(expected.clone())
            {
                return Err(Blocked::ScopeChanged);
            }
            Ok((d.draft_generation(key), d.edit_revision(key), draft))
        };
        let c = this.read(cx);
        let before = same_draft(c, store.read(cx), cx)?;
        let original = c.ledger.record(id).ok_or(Blocked::ScopeChanged)?.proposal.clone();
        let recheck = c.rechecker.clone().ok_or(Blocked::ScopeChanged)?;
        let mut proposal = original.clone();
        store.update(cx, |s, cx| {
            if let Some(reason) = Self::thread_refusal(s, &proposal.key) { return Err(Blocked::Local(reason)); }
            if s.pr_links(&proposal.key.task_id, cx).map_err(Blocked::Local)?.links.is_empty() {
                proposal.bind_automatic(s)
            } else {
                proposal.bind_explicit(s, cx)
            }
        })?;
        let watch = Confirmed::watch(proposal, store, cx);
        let links = watch.links.clone()?;
        let read = recheck(&watch.proposal, cx).ok_or(Blocked::ScopeChanged)?;
        let (this, store) = (this.clone(), store.clone());
        Ok(cx.spawn(async move |cx| {
            let verdict = read.await;
            this.update(cx, |c, cx| {
                let s = store.read(cx);
                c.verify_against(&watch, &original, verdict, s, cx)?;
                if same_draft(c, s, cx)? != before { return Err(Blocked::ScopeChanged); }
                let record = c.ledger.record_mut(&original.id).ok_or(Blocked::ScopeChanged)?;
                record.proposal = watch.proposal;
                c.prefills.insert(original.id, links);
                cx.notify();
                Ok(())
            })
        }))
    }

    /// Même contrôle au départ dans le fil, au préremplissage et au démarrage effectif.
    /// L'appelant a vérifié que la tentative n'a pas été abandonnée.
    pub fn verify(&self, confirmed: &Confirmed, verdict: Result<(), Blocked>, s: &AgentsStore, cx: &App) -> Result<(), Blocked> {
        self.verify_against(confirmed, &confirmed.proposal, verdict, s, cx)
    }

    fn verify_against(&self, confirmed: &Confirmed, original: &Proposal, verdict: Result<(), Blocked>, s: &AgentsStore, cx: &App)
        -> Result<(), Blocked>
    {
        let id = &confirmed.proposal.id;
        let key = &confirmed.proposal.key;
        // La liaison peut être illisible à cet instant. Sa portée en mémoire suffit
        // pour prévenir les autres tentatives, jamais pour autoriser le départ.
        if confirmed.refusal.get().is_none() && key.profile == s.draft_profile() && let Err(Blocked::HeadChanged { to, .. }) = &verdict {
            confirmed.scope.observe(s, &key.pr, &key.account, to);
        }
        if self.ledger.record(id).is_none_or(|r| &r.proposal != original) {
            return Err(Blocked::Local(tr(
                "The request changed during the check. Review it again before sending.",
                "La demande a changé pendant la vérification. Relis-la avant de l’envoyer.",
            ).into()));
        }
        Self::verify_source(confirmed, verdict, s, cx)
    }

    fn verify_source(confirmed: &Confirmed, verdict: Result<(), Blocked>, s: &AgentsStore, cx: &App) -> Result<(), Blocked> {
        let key = &confirmed.proposal.key;
        if s.epoch != confirmed.epoch {
            return Err(Blocked::Local(tr(
                "The harness restarted during the check. Nothing was sent. Check again.",
                "Le harness a redémarré pendant la vérification. Rien n’est parti. Vérifie de nouveau.",
            ).into()));
        }
        if let Some(why) = Self::thread_refusal(s, key) {
            return Err(Blocked::Local(why));
        }
        if !confirmed.scope.current(s) || *confirmed.links.as_ref().map_err(Clone::clone)? != link_scope(s, &confirmed.proposal, cx)? {
            return Err(Blocked::ScopeChanged);
        }
        match confirmed.refusal.get() {
            Some(PrHeadChange::Unreadable(why)) => Err(Blocked::Local(why.clone())),
            // Préserver le détail de la révision relue par cette tentative.
            Some(PrHeadChange::Moved) if matches!(verdict, Err(Blocked::HeadChanged { .. })) => verdict,
            Some(PrHeadChange::Moved) => Err(Blocked::Local(tr(
                "The pull request changed during the check. Nothing was sent. Check again.",
                "La pull request a changé pendant la vérification. Rien n’est parti. Vérifie de nouveau.",
            ).into())),
            None => match s.read_only_service() {
                Some(reason) => Err(Blocked::Local(reason.into())),
                None => verdict,
            },
        }
    }

    pub fn attempt(&self, id: &str) -> Option<u64> {
        self.checks.get(id).copied()
    }

    /// Une revalidation confirmée de `id` est en cours.
    pub fn checking(&self, id: &str) -> bool {
        self.checks.contains_key(id)
    }

    /// Chaque lecture a son propre témoin. Seul l’abandon explicite de la demande
    /// annule ses lectures, même si une demande identique est ensuite recréée.
    pub fn reading(&mut self, id: &str) -> Rc<Cell<bool>> {
        self.reads.retain(|(_, read)| read.strong_count() > 0);
        let active = Rc::new(Cell::new(true));
        self.reads.push((id.into(), Rc::downgrade(&active)));
        active
    }

    /// Ce que le fil de `task_id` dit d'une demande confirmée puis refusée, tant qu'elle n'a été
    /// ni reprise, ni envoyée, ni abandonnée.
    pub fn notice(&self, task_id: &str) -> Option<String> {
        let id = self.notice_for.get(task_id)?;
        let Stage::Refused { why } = &self.ledger.record(id)?.stage else { return None };
        Some(tr_format!("Correction not sent: {why}", "Correction non envoyée : {why}"))
    }

    /// « Abandonner » : seul un brouillon sans effet s'abandonne. Une vérification confirmée de
    /// cette demande, encore en cours, ne fera rien partir, même si une demande identique est
    /// préparée de nouveau entre-temps : il faudra un nouveau clic.
    pub fn discard(&mut self, id: &str) -> bool {
        let gone = self.ledger.discard_draft(id);
        if gone {
            self.prefills.remove(id);
            for (request, read) in &self.reads {
                if request == id && let Some(active) = read.upgrade() {
                    active.set(false);
                }
            }
            self.checks.remove(id);
            self.notice_for.retain(|_, shown| shown != id);
        }
        gone
    }

    /// « Masquer » dans le fil : la demande reste dans la fiche.
    pub fn dismiss_notice(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.notice_for.remove(task_id).is_some() {
            cx.notify();
        }
    }

    /// « Vérifier et envoyer » (ou « Vérifier et ouvrir »), confirmé : `read` relit la forge pour
    /// la demande telle qu'elle est maintenant, puis elle est mise en file une seule fois, ou
    /// posée par `open` dans le brouillon d'une nouvelle session. La revalidation appartient au
    /// registre : fermer la fiche ou son onglet ne l'abandonne pas. Une demande modifiée, une
    /// session indisponible, une PR déliée ou un harness relancé entre-temps annulent le départ.
    /// Chaque refus reste sur la demande. Seul celui du dernier clic paraît dans le fil. `Err` : rien n'a démarré.
    /// Seule la tentative active appelle `done` avec son numéro, dans la même mise à jour.
    pub fn confirm(
        this: &Entity<Self>,
        id: &str,
        store: &Entity<AgentsStore>,
        read: impl FnOnce(&Proposal, &mut App) -> gpui_kit::Task<Result<(), Blocked>>,
        open: impl FnOnce(&str, &mut App) -> Result<(), String> + 'static,
        done: impl FnOnce(u64, Result<(), Blocked>, &mut App) + 'static,
        cx: &mut App,
    ) -> Result<u64, Blocked> {
        let proposal = {
            let me = this.read(cx);
            let Some(record) = me.ledger.record(id) else {
                return Err(Blocked::Unprovable(tr("prepare the correction again", "prépare de nouveau la correction").into()));
            };
            if record.sends > 0 || matches!(record.stage, Stage::Admitted { .. }) {
                return Err(Blocked::AlreadySent);
            }
            if record.busy() || me.ledger.suspended(&record.proposal.key.task_id).is_some() {
                return Err(Blocked::Suspended);
            }
            if me.checks.contains_key(id) {
                return Err(Blocked::Local(tr(
                    "This correction is already being checked. Nothing else was sent.",
                    "Cette correction est déjà en cours de vérification. Rien d’autre n’est parti.",
                ).into()));
            }
            if !matches!(record.stage, Stage::Prepared | Stage::Refused { .. }) {
                return Err(Blocked::Unprovable(tr("prepare the correction again", "prépare de nouveau la correction").into()));
            }
            record.proposal.clone()
        };
        let confirmed = Confirmed::watch(proposal, store, cx);
        let attempt = this.update(cx, |c, cx| {
            c.next_attempt += 1;
            c.checks.insert(id.to_string(), c.next_attempt);
            c.notice_for.insert(confirmed.proposal.key.task_id.clone(), id.to_string());
            c.ledger.confirmed(id);
            cx.notify();
            c.next_attempt
        });
        let task = read(&confirmed.proposal, cx);
        let (this, store) = (this.clone(), store.clone());
        cx.spawn(async move |cx| {
            let verdict = task.await;
            cx.update(|cx| {
                // Une référence identique peut avoir été abandonnée puis confirmée de nouveau.
                let id = &confirmed.proposal.id;
                if this.read(cx).checks.get(id) != Some(&attempt) {
                    return;
                }
                this.update(cx, |c, cx| {
                    c.checks.remove(id);
                    cx.notify();
                });
                let outcome = Self::checked(&this, Rc::new(confirmed), verdict, &store, open, cx);
                done(attempt, outcome, cx);
            });
        })
        .detach();
        Ok(attempt)
    }

    /// La relecture est arrivée : revérifie ce qui a été confirmé, puis un seul départ.
    fn checked(
        this: &Entity<Self>,
        confirmed: Rc<Confirmed>,
        verdict: Result<(), Blocked>,
        store: &Entity<AgentsStore>,
        open: impl FnOnce(&str, &mut App) -> Result<(), String>,
        cx: &mut App,
    ) -> Result<(), Blocked> {
        let id = &confirmed.proposal.id;
        let refuse = |why: Blocked, cx: &mut App| {
            this.update(cx, |c, cx| {
                // La file inscrit elle-même son refus. Tout autre motif vient de cette tentative.
                if !matches!(c.ledger.record(id).map(|r| &r.stage), Some(Stage::Refused { .. })) {
                    c.ledger.refuse(id, &why.text());
                }
                cx.notify();
            });
            Err(why)
        };
        if let Err(why) = this.read(cx).verify(&confirmed, verdict, store.read(cx), cx) {
            return refuse(why, cx);
        }
        let sent = match &confirmed.proposal.destination {
            Destination::Thread => this.update(cx, |c, cx| c.admit_to_thread(confirmed.clone(), store, cx)),
            Destination::NewSession { .. } => open(id, cx).map_err(Blocked::Local),
        };
        if let Err(why) = sent {
            return refuse(why, cx);
        }
        Ok(())
    }

    /// Ce que vaut le départ dans le fil de la session, maintenant : profil, lien, session présente.
    /// Le harness ne fait que recevoir un message : Kernel et Bash conviennent. `None` : rien ne
    /// s'y oppose.
    pub fn thread_refusal(store: &AgentsStore, key: &CorrectionKey) -> Option<String> {
        if store.link != HarnessLink::Ready {
            return Some(tr(
                "Lost connection to the harness. Reconnect before sending.",
                "Lien avec le harness interrompu. Reconnecte-le avant d’envoyer.",
            )
            .into());
        }
        if store.draft_profile() != key.profile {
            return Some(Blocked::ScopeChanged.text());
        }
        if !store.tasks.contains_key(&key.task_id) {
            return Some(tr("This session is no longer available.", "Cette session n’est plus disponible.").into());
        }
        if store.deleting.contains(&key.task_id) {
            return Some(tr("This session is being deleted.", "Cette session est en cours de suppression.").into());
        }
        if crate::catalog::is_archived(&store.catalog, &key.task_id) {
            return Some(tr("This session is archived.", "Cette session est archivée.").into());
        }
        None
    }

    /// Envoie la proposition revalidée `id` dans le fil de sa session, par la file existante,
    /// une seule fois. Une référence déjà présente dans le fil ou la file vaut envoi : rien ne
    /// repart. Un refus local laisse la proposition intacte.
    fn admit_to_thread(&mut self, confirmed: Rc<Confirmed>, store: &Entity<AgentsStore>, cx: &mut Context<Self>) -> Result<(), Blocked> {
        let id = confirmed.id();
        let Some(record) = self.ledger.record(id) else {
            return Err(Blocked::Unprovable(tr("prepare the correction again", "prépare de nouveau la correction").into()));
        };
        if record.proposal.destination != Destination::Thread {
            return Err(Blocked::ScopeChanged);
        }
        let key = record.proposal.key.clone();
        let text = record.proposal.outgoing();
        if let Some(why) = Self::thread_refusal(store.read(cx), &key) {
            return Err(Blocked::Local(why));
        }
        store.update(cx, |s, cx| {
            confirmed.verify_target(s, None, cx)?;
            s.read_corrections(&key.task_id, &confirmed, cx).map_err(Blocked::Local)
        })?;
        self.ledger.begin_admission(id)?;
        let now = crate::now_ms();
        let already = if confirmed.replacement().is_some() {
            in_transcript(store.read(cx), &key.task_id, id)
        } else {
            delivered_in(store.read(cx), &key.task_id, id)
        };
        if already {
            self.ledger.admitted(id, &key.task_id, now);
            cx.notify();
            return Err(Blocked::AlreadySent);
        }
        let message = ComposedMessage { text, files: Vec::new(), mode: None, choice: TurnChoice::default() };
        // La relecture vient de vérifier sur disque la clé, la référence et l'attente.
        // Un renvoi peut lui aussi être en attente, mais garde son heure d'envoi.
        let replaced = confirmed.replacement().and_then(|(entry, previous)| {
            let s = store.read(cx);
            let old = s.queues.get(&key.task_id)?.items.iter().find(|m| m.id == entry)?;
            let record = self.ledger.record(previous)?;
            (previous != id && old.sent_at.is_none() && record.queued_key.as_deref() == Some(entry)
                && !in_transcript(s, &key.task_id, previous)).then_some(previous)
        });
        let queued = store.update(cx, |s, cx| s.queue_correction(&key.task_id, message, confirmed.clone(), cx));
        if queued {
            if let Some(previous) = replaced {
                self.ledger.records.retain(|r| r.proposal.id != previous);
            }
            self.ledger.admitted(id, &key.task_id, now);
            self.ledger.record_mut(id).expect("admise").queued_key = store.read(cx).queues.get(&key.task_id)
                .and_then(|q| q.items.iter().find(|m| m.correction.as_ref().is_some_and(|c| c.id == id)))
                .map(|m| m.id.clone());
        } else if confirmed.replacement().is_none() && delivered_in(store.read(cx), &key.task_id, id) {
            // Le store a pu l'écrire avant de refuser la suite : la file fait foi.
            self.ledger.admitted(id, &key.task_id, now);
        } else {
            self.ledger.refused(id, tr("the queue refused it, see the notice", "la file l’a refusée, vois l’avis"));
        }
        cx.notify();
        if queued { Ok(()) } else { Err(Blocked::Local(stage_label(self.ledger.record(id).expect("gardée")))) }
    }

    /// Une demande incertaine retirée de la file ([`Ledger::withdraw`]).
    pub(crate) fn withdrawn(id: &str, cx: &mut App) {
        Self::global(cx).update(cx, |c, cx| {
            c.ledger.withdraw(id);
            cx.notify();
        });
    }

    /// Le fil existant se rapproche localement. Un démarrage demande une
    /// relecture asynchrone explicite, sans aucun renvoi même si elle échoue.
    pub fn reconcile(&mut self, id: &str, store: &Entity<AgentsStore>, cx: &mut Context<Self>) -> bool {
        let Some(r) = self.ledger.record(id) else { return false };
        if !matches!(r.stage, Stage::Uncertain { .. }) {
            return false;
        }
        let s = store.read(cx);
        if matches!(r.proposal.destination, Destination::NewSession { .. }) {
            let Stage::Uncertain { task: Some(task), .. } = &r.stage else { return false };
            if s.link != HarnessLink::Ready || s.draft_profile() != r.proposal.key.profile || !self.reconciling.insert(id.into()) {
                return false;
            }
            // Seule la relecture positive du premier message de cette tâche fait foi.
            // Le journal local, les échos et les autres tâches ne prouvent jamais l’absence.
            let (id, task, store, generation) = (id.to_owned(), task.clone(), store.clone(), s.connection_generation());
            let read = AgentsStore::client(cx).transcript(crate::harness::TaskCall::new(&task));
            cx.spawn(async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |c, cx| {
                    c.reconciling.remove(&id);
                    let Some(r) = c.ledger.record_mut(&id) else { return };
                    let Stage::Uncertain { task: Some(expected), why } = &mut r.stage else { return };
                    let s = store.read(cx);
                    if *expected != task || s.connection_generation() != generation
                        || s.link != HarnessLink::Ready || s.draft_profile() != r.proposal.key.profile
                    {
                        return;
                    }
                    match result {
                        Ok(entries) if entries.iter().filter(|e| e.role == Role::User).min_by_key(|e| e.seq)
                            .is_some_and(|e| e.content.iter().any(|b| matches!(b, Block::Text { text } if marker_of(text) == Some(&id)))) => {
                            c.ledger.reconcile(&id, Some(Some(&task)), crate::now_ms());
                        }
                        Ok(_) => *why = tr("no matching receipt yet", "aucun reçu concordant pour le moment").into(),
                        Err(error) => *why = error,
                    }
                    cx.notify();
                });
            }).detach();
            return false;
        }
        let task = &r.proposal.key.task_id;
        if s.draft_profile() != r.proposal.key.profile || !delivered_in(s, task, id) { return false; }
        let task = task.clone();
        let changed = self.ledger.reconcile(id, Some(Some(&task)), crate::now_ms());
        cx.notify();
        changed
    }
}

#[cfg(test)]
#[path = "correction/tests.rs"]
pub(crate) mod tests;
