//! US16 · Revue publique et actions sur les fils d'une PR (T081).
//!
//! Dans la fiche étroite : une seule entrée discrète, « Préparer une revue… », et le dernier état
//! d'une action publique de la PR. Tout le reste s'ouvre dans une surface centrée sur la fenêtre
//! ([`surface`]), en deux étapes séparées :
//! - **préparer** : trois verdicts, le message, les notes cochées une à une, les fils (répondre,
//!   résoudre, rouvrir), les états et leurs motifs ; la destination publique au pied ;
//! - **confirmer** : l'aperçu figé (compte, PR, révision, base, verdict, contenu exact) et la
//!   limite de GitHub ; « Publier » donne l'accord sur cet avis-là ([`Shown`]), une fois.
//!
//! Le brouillon public appartient au bureau du profil ([`PublicReviews`]) : rien n'est lu ni
//! écrit dans le compositeur privé, les extraits collés ou la correction d'US14. Les champs de
//! saisie appartiennent à la fiche (une par fenêtre et par session) et sont oubliés quand le
//! profil, la PR ou le compte changent : aucun global d'éditeurs.
//!
//! Raccord du coordinateur dans `session_panel.rs` (voir `docs/revue-publique.md`) :
//! [`SessionPanelView::public_review_surface`] après le contenu, dans le même rendu ;
//! [`SessionPanelView::public_review_open`] pour ne pas refermer la fiche temporaire sous la
//! surface ; [`SessionPanelView::close_public_review`] quand Échap arrive à la fiche.

use std::collections::HashMap;

use gpui_kit::{AppContext as _, Subscription};
use gpui_kit::component::input::{InputEvent, TextareaState};
use inser_agents::review::pr_review::{Desk, DraftNote, PublicReviewChanged, PublicReviews, Shown, draft_key, releasable, trusted_profile};
use inser_core::session_panel::pr_review::journal::publish_limits;
use inser_core::session_panel::pr_review::{Current, Intent, IntentState, NoteAnchor, NoteSide, PublicAction, Refusal, ReviewEvent, Scope};

use super::*;

mod surface;

#[cfg(test)]
mod tests;

/// Résultats montrés au plus par PR dans la surface.
const MAX_OUTCOMES: usize = 4;

// ---------- libellés (logique pure) ----------

pub fn event_label(event: ReviewEvent) -> &'static str {
    match event {
        ReviewEvent::Comment => tr("Comment", "Commenter"),
        ReviewEvent::Approve => tr("Approve", "Approuver"),
        ReviewEvent::RequestChanges => tr("Request changes", "Demander des changements"),
    }
}

/// Ce que fait chaque verdict, lu par le lecteur d'écran et l'infobulle.
pub fn event_help(event: ReviewEvent) -> &'static str {
    match event {
        ReviewEvent::Comment => tr(
            "Publish the notes without approving or blocking",
            "Publier les notes sans approuver ni bloquer",
        ),
        ReviewEvent::Approve => tr(
            "Approve this revision publicly; not allowed on your own pull request",
            "Approuver publiquement cette révision ; impossible sur ta propre pull request",
        ),
        ReviewEvent::RequestChanges => tr(
            "Block the merge until the changes are made; not allowed on your own pull request",
            "Bloquer la fusion jusqu’aux changements ; impossible sur ta propre pull request",
        ),
    }
}

/// Où et sous quelle identité la revue sera publique.
pub fn destination_label(key: &DiscussionKey, base: &str) -> String {
    tr_format!(
        "Public on GitHub as {} · {} · revision {} · into {base}",
        "Public sur GitHub en tant que {} · {} · révision {} · vers {base}",
        key.account,
        key.pr.label(),
        key.short_sha()
    )
}

/// Le pied de la préparation : qui verra ce qui sera publié. Jamais l'agent.
pub fn foot_label(key: &DiscussionKey) -> String {
    tr_format!(
        "Visible to everyone with access to {} · @{}",
        "Visible par tous ceux qui ont accès à {} · @{}",
        format_args!("{}/{}", key.pr.owner, key.pr.repo),
        key.account
    )
}

/// L'action, sans l'identifiant technique du fil (gardé par le journal et le lien de la forge).
pub fn action_label(action: &PublicAction) -> String {
    action_label_in(action, None)
}

/// L'action ; un fil présent dans `report` est nommé par son fichier et sa ligne.
pub fn action_label_in(action: &PublicAction, report: Option<&DiscussionReport>) -> String {
    let place = action
        .thread_id()
        .and_then(|id| report?.threads.items.iter().find(|t| t.id == id))
        .map(location_label);
    match (action, place) {
        (PublicAction::Review(p), _) => match p.notes.len() {
            1 => tr_format!("{} · 1 note", "{} · 1 note", event_label(p.event)),
            n => tr_format!("{} · {n} notes", "{} · {n} notes", event_label(p.event)),
        },
        (PublicAction::Reply { .. }, Some(at)) => tr_format!("Reply on the discussion on {at}", "Réponse sur la discussion {at}"),
        (PublicAction::Reply { .. }, None) => tr("Reply on a discussion", "Réponse sur une discussion").into(),
        (PublicAction::Resolve { .. }, Some(at)) => tr_format!("Resolve the discussion on {at}", "Résoudre la discussion {at}"),
        (PublicAction::Resolve { .. }, None) => tr("Resolve a discussion", "Résoudre une discussion").into(),
        (PublicAction::Reopen { .. }, Some(at)) => tr_format!("Reopen the discussion on {at}", "Rouvrir la discussion {at}"),
        (PublicAction::Reopen { .. }, None) => tr("Reopen a discussion", "Rouvrir une discussion").into(),
    }
}

/// L'état d'une intention, avec son motif ; le fil est nommé d'après `report` s'il y figure.
pub fn outcome_label(intent: &Intent, report: Option<&DiscussionReport>) -> (String, bool) {
    let what = action_label_in(&intent.action, report);
    match &intent.state {
        IntentState::Prepared | IntentState::Sending => (tr_format!("Sending · {what}", "Envoi · {what}"), false),
        IntentState::Confirmed { .. } => (tr_format!("Published · {what}", "Publié · {what}"), false),
        IntentState::Partial { missing, .. } => (
            tr_format!(
                "Partly published · {what} · {} note(s) still local, never resent automatically",
                "Publié en partie · {what} · {} note(s) restée(s) locale(s), jamais renvoyée(s) automatiquement",
                missing.len()
            ),
            true,
        ),
        IntentState::Refused { refusals, notes } => {
            let reason = refusals.first().or_else(|| notes.first().map(|(_, r)| r)).map(|r| r.text()).unwrap_or_default();
            (tr_format!("Blocked · {what} · {reason}", "Bloqué · {what} · {reason}"), true)
        }
        IntentState::Failed { reason } => (tr_format!("Not published · {what} · {reason}", "Non publié · {what} · {reason}"), true),
        IntentState::Unknown { reason, .. } => (tr_format!("To check · {what} · {reason}", "À vérifier · {what} · {reason}"), true),
    }
}

pub fn note_label(anchor: &NoteAnchor) -> String {
    let side = match anchor.side {
        NoteSide::Left => tr("base", "base"),
        NoteSide::Right => tr("head", "tête"),
    };
    match anchor.start_line {
        Some(start) => format!("{}:{start}-{} · {side}", anchor.path, anchor.line),
        None => format!("{}:{} · {side}", anchor.path, anchor.line),
    }
}

/// L'entrée de la fiche.
pub fn entry_label() -> &'static str {
    tr("Prepare a review…", "Préparer une revue…")
}

// ---------- modèle de la préparation (logique pure) ----------

/// Une ligne de la revue publique, avant rendu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicLine {
    Heading(String),
    Destination(String),
    Notice { text: String, alarming: bool },
    Outcome { intent_id: String, text: String, alarming: bool, url: String, recheck: bool, dismiss: bool },
    Verdicts(Vec<(ReviewEvent, &'static str, bool)>),
    Body(String),
    Note { id: String, label: String, body: String, selected: bool, reason: Option<String>, published: Option<u64> },
    PreviewButton { enabled: bool, reason: Option<String> },
    /// L'aperçu figé ; `limits` : la limite de GitHub, montrée avec lui.
    Preview { id: String, header: String, lines: Vec<String>, publishable: bool, limits: String },
    Thread { id: String, label: String, comment_id: Option<u64>, resolved: bool, anchor: Option<NoteAnchor>, reply: String },
}

/// Ce que la vue a besoin de connaître.
pub struct PublicView<'a> {
    pub desk: &'a Desk,
    pub key: &'a DiscussionKey,
    pub report: &'a DiscussionReport,
    pub writes: &'a Result<(), String>,
}

/// La base relue avec les discussions, si la PR n'a pas bougé depuis.
pub fn reviewed_base(report: &DiscussionReport) -> Option<&str> {
    match &report.merge {
        Ok(m) if report.head_moved.is_none() && m.head_sha == report.key.head_sha => Some(m.base_ref.as_str()),
        _ => None,
    }
}

pub fn public_lines(v: &PublicView) -> Vec<PublicLine> {
    let key = draft_key(&v.key.pr, &v.key.account);
    let mut out = vec![PublicLine::Heading(tr("Public review on GitHub", "Revue publique sur GitHub").into())];
    let Some(base) = reviewed_base(v.report) else {
        out.push(PublicLine::Notice {
            text: tr(
                "Read the discussions again on the current revision before any public action",
                "Relis les discussions sur la révision courante avant toute action publique",
            )
            .into(),
            alarming: true,
        });
        return out;
    };
    out.push(PublicLine::Destination(destination_label(v.key, base)));
    out.push(PublicLine::Notice {
        text: tr(
            "Your private chat draft stays out of this review.",
            "Le brouillon privé du fil reste hors de cette revue.",
        )
        .into(),
        alarming: false,
    });
    if let Err(reason) = v.writes {
        out.push(PublicLine::Notice { text: tr_format!("Publishing unavailable: {reason}", "Publication indisponible : {reason}"), alarming: true });
    }
    for intent in v.desk.intents_for(&key).into_iter().take(MAX_OUTCOMES) {
        let (text, alarming) = outcome_label(intent, Some(v.report));
        let unknown = matches!(intent.state, IntentState::Unknown { .. } | IntentState::Sending);
        out.push(PublicLine::Outcome {
            intent_id: intent.id.clone(),
            text,
            alarming,
            url: intent.forge_url(),
            recheck: unknown,
            // Libérée seulement quand le journal du profil l'accepte (relectures sans trace).
            dismiss: releasable(intent),
        });
    }
    let draft = v.desk.draft(&key).cloned().unwrap_or_default();
    out.push(PublicLine::Verdicts(ReviewEvent::ALL.iter().filter(|e| forge::spoken() == forge::ForgeKind::GitHub || **e != ReviewEvent::RequestChanges).map(|e| (*e, event_label(*e), draft.event == Some(*e))).collect()));
    out.push(PublicLine::Body(draft.body.clone()));
    for r in &draft.refusals {
        out.push(PublicLine::Notice { text: r.text(), alarming: true });
    }
    for n in &draft.notes {
        out.push(note_line(n, draft.note_refusals.get(&n.id).map(|r| r.text())));
    }
    let blocked = v.desk.blocking(&key).map(|i| outcome_label(i, Some(v.report)).0);
    let reason = blocked.or_else(|| draft.event.is_none().then(|| tr("Choose a verdict first", "Choisis d’abord un verdict").into()));
    out.push(PublicLine::PreviewButton { enabled: reason.is_none(), reason });
    for (id, action) in v.desk.pending_for(&key) {
        out.push(preview_line(id, action, v.writes.is_ok()));
    }
    for t in v.report.threads.items.iter().filter(|t| !t.carried) {
        let anchor = t.current.as_ref().filter(|a| a.side == inser_core::session_panel::pr_discussions::DiffSide::Right && !t.file_level).and_then(|a| {
            Some(NoteAnchor { path: t.path.clone(), side: NoteSide::Right, start_line: a.start_line, line: a.line? })
        });
        out.push(PublicLine::Thread {
            id: t.id.clone(),
            label: format!("{} · {}", location_label(t), status_label(t.status(), false)),
            comment_id: t.comment_id,
            resolved: t.resolved,
            anchor: anchor.filter(|_| !t.path_changed),
            reply: draft.replies.get(&t.id).cloned().unwrap_or_default(),
        });
    }
    out
}

fn note_line(n: &DraftNote, reason: Option<String>) -> PublicLine {
    PublicLine::Note { id: n.id.clone(), label: note_label(&n.anchor), body: n.body.clone(), selected: n.selected, reason, published: n.published_as }
}

/// L'aperçu : la destination et chaque contenu, tels qu'ils partiront, avec la limite de GitHub.
pub fn preview_line(id: &str, action: &PublicAction, publishable: bool) -> PublicLine {
    let scope = action.scope();
    let header = tr_format!(
        "Preview · {} · as {} on {} at {}",
        "Aperçu · {} · en tant que {} sur {} à {}",
        action_label(action),
        scope.account,
        scope.pr.label(),
        scope.short_sha()
    );
    let mut lines = Vec::new();
    match action {
        PublicAction::Review(p) => {
            lines.push(tr_format!("Verdict: {}", "Verdict : {}", event_label(p.event)));
            if !p.body.is_empty() {
                lines.push(tr_format!("Message: {}", "Message : {}", p.body));
            }
            for n in &p.notes {
                lines.push(format!("{} · {}", note_label(&n.anchor), n.body));
            }
        }
        PublicAction::Reply { body, .. } => lines.push(tr_format!("Reply: {body}", "Réponse : {body}")),
        PublicAction::Resolve { .. } => lines.push(tr("Marks only this discussion as resolved", "Marque seulement cette discussion comme résolue").into()),
        PublicAction::Reopen { .. } => lines.push(tr("Reopens only this discussion", "Rouvre seulement cette discussion").into()),
    }
    PublicLine::Preview { id: id.into(), header, lines, publishable, limits: publish_limits(scope) }
}

/// Une action sur un fil : trois opérations distinctes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadOp {
    /// Réponse au premier commentaire du fil.
    Reply(u64),
    Resolve,
    Reopen,
}

// ---------- le fil visé (logique pure, à l'affichage puis au clic) ----------

/// L'extrait du commentaire d'origine, sur une ligne.
const EXCERPT_CHARS: usize = 80;

fn excerpt_of(body: &str) -> Option<String> {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let mut out: String = flat.chars().take(EXCERPT_CHARS).collect();
    if flat.chars().count() > EXCERPT_CHARS {
        out.push('…');
    }
    Some(out)
}

/// Le fil nommé : fichier et ligne, auteur, extrait du commentaire d'origine ou, à défaut, son
/// identifiant.
pub fn thread_summary(t: &ReviewThread) -> String {
    let mut parts = vec![location_label(t), author_label(t.author.as_deref())];
    match (excerpt_of(&t.body), t.comment_id) {
        (Some(x), _) => parts.push(tr_format!("“{x}”", "« {x} »")),
        (None, Some(id)) => parts.push(tr_format!("comment {id}", "commentaire {id}")),
        (None, None) => {}
    }
    tr_format!("Discussion · {}", "Discussion · {}", parts.join(" · "))
}

/// Le fil nommé s'il est dans la lecture courante, sinon par son identifiant.
pub fn thread_name(report: &DiscussionReport, thread_id: &str) -> String {
    match report.threads.items.iter().find(|t| t.id == thread_id) {
        Some(t) => thread_summary(t),
        None => tr_format!("Discussion {thread_id} · not in the last read", "Discussion {thread_id} · absente de la dernière lecture"),
    }
}

/// Le fil visé, relu dans le rapport courant : il doit être lu sur la révision de l'action,
/// confirmé par la dernière lecture, et dans l'état que l'opération suppose. Sinon, le motif.
pub fn thread_state<'r>(report: &'r DiscussionReport, scope: &Scope, thread_id: &str, op: ThreadOp) -> Result<&'r ReviewThread, String> {
    let same = report.key.pr == scope.pr
        && report.key.account.eq_ignore_ascii_case(&scope.account)
        && report.key.head_sha == scope.head_sha
        && reviewed_base(report) == Some(scope.base_ref.as_str());
    if !same {
        let why = tr(
            "The discussions were read on another revision: read them again",
            "Les discussions ont été lues sur une autre révision : relis-les",
        );
        return Err(why.into());
    }
    let Some(t) = report.threads.items.iter().find(|t| t.id == thread_id) else {
        return Err(if report.threads.gap.is_some() {
            tr(
                "This discussion is missing from the last read, which is incomplete: read again",
                "Cette discussion manque à la dernière lecture, incomplète : relis-la",
            )
            .into()
        } else {
            Refusal::ThreadNotFound.text()
        });
    };
    if t.carried {
        let why = tr(
            "This discussion was not confirmed by the last read: read again",
            "Cette discussion n’a pas été confirmée par la dernière lecture : relis-la",
        );
        return Err(why.into());
    }
    match op {
        ThreadOp::Resolve if t.resolved => Err(Refusal::AlreadyResolved.text()),
        ThreadOp::Reopen if !t.resolved => Err(Refusal::AlreadyOpen.text()),
        ThreadOp::Reply(comment) if t.comment_id != Some(comment) => Err(tr(
            "The original comment of this discussion is no longer available",
            "Le commentaire d’origine de cette discussion n’est plus disponible",
        )
        .into()),
        _ => Ok(t),
    }
}

/// Le contrôle du fil d'une réponse, d'une résolution ou d'une réouverture, le même à
/// l'affichage de la confirmation et au clic. `None` : une revue, qui ne vise aucun fil.
pub fn thread_check<'r>(action: &PublicAction, report: &'r DiscussionReport) -> Option<Result<&'r ReviewThread, String>> {
    let (thread_id, op) = match action {
        PublicAction::Review(_) => return None,
        PublicAction::Reply { thread_id, comment_id, .. } => (thread_id, ThreadOp::Reply(*comment_id)),
        PublicAction::Resolve { thread_id, .. } => (thread_id, ThreadOp::Resolve),
        PublicAction::Reopen { thread_id, .. } => (thread_id, ThreadOp::Reopen),
    };
    Some(thread_state(report, action.scope(), thread_id, op))
}

// ---------- fiche étroite (logique pure) ----------

/// Ce que la fiche montre de la revue publique d'une PR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryLine {
    /// « Préparer une revue… » ; `detail` : les notes en attente ; inerte pendant la surface.
    Entry { enabled: bool, detail: Option<String> },
    /// Le dernier état d'une action publique de la PR.
    Status { intent_id: String, text: String, alarming: bool },
}

pub fn entry_lines(desk: Option<&Desk>, key: &DiscussionKey, report: &DiscussionReport, open: bool) -> Vec<EntryLine> {
    if reviewed_base(report).is_none() {
        return Vec::new();
    }
    let dk = draft_key(&key.pr, &key.account);
    let notes = desk.and_then(|d| d.draft(&dk)).map_or(0, |d| d.notes.len());
    let detail = match notes {
        0 => None,
        1 => Some(tr("1 note", "1 note").to_string()),
        n => Some(tr_format!("{n} notes", "{n} notes")),
    };
    let mut out = vec![EntryLine::Entry { enabled: !open, detail }];
    if let Some(intent) = desk.and_then(|d| d.intents_for(&dk).into_iter().next()) {
        let (text, alarming) = outcome_label(intent, Some(report));
        out.push(EntryLine::Status { intent_id: intent.id.clone(), text, alarming });
    }
    out
}

// ---------- confirmation (logique pure) ----------

/// La confirmation d'un avis : ce qui partira, où, sous quel compte, et la limite de GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmModel {
    pub title: String,
    pub destination: String,
    pub rows: Vec<String>,
    pub limits: String,
    pub foot: String,
    pub primary: String,
    pub publishable: bool,
    pub reason: Option<String>,
}

/// `report` : les discussions lues maintenant ; une réponse, une résolution ou une réouverture
/// nomme son fil et n'est publiable que si ce fil est toujours dans l'état attendu.
pub fn confirm_model(id: &str, action: &PublicAction, report: &DiscussionReport, writes: &Result<(), String>, launched: bool) -> ConfirmModel {
    let scope = action.scope();
    let PublicLine::Preview { lines: content, limits, .. } = preview_line(id, action, writes.is_ok()) else { unreachable!("aperçu") };
    let target = thread_check(action, report);
    let mut lines: Vec<String> = action.thread_id().map(|t| thread_name(report, t)).into_iter().collect();
    lines.extend(content);
    // En vol, la lecture peut déjà montrer l'effet de cette action même : aucun refus affiché.
    let refused = target.and_then(Result::err).filter(|_| !launched);
    let (title, primary) = match action {
        PublicAction::Review(_) => (tr("Confirm the public review", "Confirmer la revue publique"), tr("Publish on GitHub", "Publier sur GitHub")),
        PublicAction::Reply { .. } => (tr("Confirm the public reply", "Confirmer la réponse publique"), tr("Publish the reply", "Publier la réponse")),
        PublicAction::Resolve { .. } => (tr("Confirm the resolution", "Confirmer la résolution"), tr("Resolve on GitHub", "Résoudre sur GitHub")),
        PublicAction::Reopen { .. } => (tr("Confirm the reopening", "Confirmer la réouverture"), tr("Reopen on GitHub", "Rouvrir sur GitHub")),
    };
    let destination = tr_format!(
        "@{} · {} · {} into {}",
        "@{} · {} · {} vers {}",
        scope.account,
        scope.pr.label(),
        scope.short_sha(),
        scope.base_ref
    );
    let foot = tr_format!(
        "GitHub · @{} · Nothing sent to the agent",
        "GitHub · @{} · Rien n’est envoyé à l’agent",
        scope.account
    );
    let publishable = writes.is_ok() && !launched && refused.is_none();
    let reason = refused.or_else(|| writes.as_ref().err().map(|r| tr_format!("Publishing unavailable: {r}", "Publication indisponible : {r}")));
    ConfirmModel {
        title: title.into(),
        destination,
        rows: lines,
        limits,
        foot,
        primary: if launched { tr("Publishing…", "Publication…").into() } else { primary.into() },
        publishable,
        reason,
    }
}

// ---------- état de la surface (une par fiche) ----------

/// L'étape montrée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::session_panel) enum Step {
    Prepare,
    /// L'aperçu en attente confirmé à cette étape.
    Confirm(String),
}

#[derive(Clone, Debug)]
struct Opened {
    key: DiscussionKey,
    profile: String,
    step: Step,
    /// Le fil dont la réponse est en cours de rédaction.
    replying: Option<String>,
}

/// Un champ de saisie de la surface, lié à un champ du brouillon public.
struct Field {
    input: Entity<TextareaState>,
    /// La dernière valeur échangée avec le brouillon.
    synced: String,
    _changes: Subscription,
}

/// Ce que la fiche garde de la revue publique : la surface ouverte, ses champs, le clavier.
#[derive(Default)]
pub(in crate::session_panel) struct PublicSurface {
    opened: Option<Opened>,
    /// Le profil et le brouillon des champs ; un autre : les champs sont oubliés.
    owner: Option<(String, String)>,
    fields: HashMap<String, Field>,
    focus: Option<FocusHandle>,
    previous: Option<FocusHandle>,
    shown: bool,
    refocus: bool,
    /// Le dernier motif ; vrai : il bloque.
    message: Option<(String, bool)>,
    observing: Option<Subscription>,
    _refresh: Option<Subscription>,
}

/// Une action de la surface, vérifiée au clic contre la PR, le profil et l'étape du rendu.
#[derive(Clone, Debug)]
enum PubAction {
    Verdict(Option<ReviewEvent>),
    ToggleNote(String, bool),
    RemoveNote(String),
    AddNote(NoteAnchor),
    Reply(String),
    Thread(String, ThreadOp),
    Continue,
    Back,
    Close,
    Publish(Shown),
    Recheck(String),
    Release(String),
}

fn no_profile() -> String {
    tr(
        "No reliable local profile: public actions are off",
        "Aucun profil local fiable : les actions publiques sont coupées",
    )
    .into()
}

impl SessionPanelView {
    fn public_state(&self) -> Option<&PublicSurface> {
        self.card.as_ref().map(|c| &c.link.discussions.public)
    }

    fn public_state_mut(&mut self) -> Option<&mut PublicSurface> {
        self.card.as_mut().map(|c| &mut c.link.discussions.public)
    }

    /// Le profil fiable courant ; `None` : aucune écriture.
    fn public_profile(&self, cx: &App) -> Option<String> {
        trusted_profile(self.store.read(cx), cx)
    }

    fn public_report(&self, key: &DiscussionKey) -> Option<&DiscussionReport> {
        self.card.as_ref()?.link.discussions.entries.iter().find(|e| &e.key == key)?.report.as_ref()
    }

    /// La PR lue maintenant, sa session et son profil : ce que vise une action publique.
    fn public_scope(&self, key: &DiscussionKey, profile: &str) -> Option<Scope> {
        let card = self.card.as_ref()?;
        let base = reviewed_base(self.public_report(key)?)?;
        Scope::new(key, base, &card.task_id, profile)
    }

    /// La surface est montrée pour cette PR, ce profil et cette étape (au rendu, puis au clic).
    fn public_token(&self) -> Option<(String, DiscussionKey, Step)> {
        self.public_state()?.opened.as_ref().map(|o| (o.profile.clone(), o.key.clone(), o.step.clone()))
    }

    /// La fiche se redessine quand un bureau public change (autre fenêtre, réponse du transport).
    fn observe_public(&mut self, cx: &mut Context<Self>) {
        if self.public_state().is_some_and(|s| s.observing.is_none()) {
            let store = PublicReviews::global(cx);
            let sub = cx.observe(&store, |_, _, cx| cx.notify());
            let refresh = cx.subscribe(&store, |this, _, PublicReviewChanged(scope): &PublicReviewChanged, cx| {
                if !cx.has_global::<inser_ui::core::CoreHandle>() || this.public_profile(cx).as_deref() != Some(&scope.profile) {
                    return;
                }
                let Some(key) = DiscussionKey::new(scope.pr.clone(), &scope.account, &scope.head_sha) else { return };
                if this.public_report(&key).is_some() && this.discussion_current(this.link_serial, &key, cx) {
                    this.read_discussions(&key, cx);
                }
            });
            if let Some(state) = self.public_state_mut() {
                state._refresh = Some(refresh);
                state.observing = Some(sub);
            }
        }
    }

    fn with_public_desk<T>(&mut self, profile: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Desk) -> T) -> Option<T> {
        let store = PublicReviews::global(cx);
        let out = store.update(cx, |s, cx| s.update_desk(profile, cx, change));
        cx.notify();
        out
    }

    fn set_public_message(&mut self, text: String, alarming: bool, cx: &mut Context<Self>) {
        if let Some(state) = self.public_state_mut() {
            state.message = Some((text, alarming));
        }
        cx.notify();
    }

    fn set_public_step(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some(state) = self.public_state_mut()
            && let Some(opened) = &mut state.opened
        {
            opened.step = step;
            state.refocus = true;
        }
        cx.notify();
    }

    /// Ouvre la surface de la revue publique d'une PR : profil fiable et discussions relues sur
    /// la révision courante exigés.
    pub(in crate::session_panel) fn open_public_review(&mut self, key: &DiscussionKey, cx: &mut Context<Self>) {
        let Some(profile) = self.public_profile(cx) else {
            return self.set_public_message(no_profile(), true, cx);
        };
        if self.public_scope(key, &profile).is_none() {
            let why = tr("Read the discussions again first", "Relis d’abord les discussions");
            return self.set_public_message(why.into(), true, cx);
        }
        PublicReviews::global(cx).update(cx, |s, cx| s.ensure_profile(&profile, cx));
        if let Some(state) = self.public_state_mut() {
            state.opened = Some(Opened { key: key.clone(), profile, step: Step::Prepare, replying: None });
            state.refocus = true;
            state.message = None;
        }
        cx.notify();
    }

    /// La surface a été dessinée au dernier rendu : la fiche temporaire ne se ferme pas sous elle.
    pub(in crate::session_panel) fn public_review_open(&self) -> bool {
        self.public_state().is_some_and(|s| s.shown)
    }

    /// Le clavier est dans la surface.
    pub(in crate::session_panel) fn public_review_holds_focus(&self, window: &Window, cx: &App) -> bool {
        self.public_state().and_then(|s| s.focus.as_ref()).is_some_and(|f| f.contains_focused(window, cx))
    }

    /// Échap ou clic dehors : la confirmation revient à la préparation, la préparation se
    /// referme. Rien n'est perdu (le brouillon public reste au bureau du profil). Vrai : absorbé.
    pub(in crate::session_panel) fn close_public_review(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((profile, _, step)) = self.public_token() else { return false };
        match step {
            Step::Confirm(id) => {
                self.with_public_desk(&profile, cx, |d| d.drop_preview(&id));
                self.set_public_step(Step::Prepare, cx);
            }
            Step::Prepare => self.forget_public_surface(None, cx),
        }
        true
    }

    /// Referme la surface et oublie ses champs ; `why` : le motif, montré dans la fiche.
    fn forget_public_surface(&mut self, why: Option<String>, cx: &mut Context<Self>) {
        if let Some(state) = self.public_state_mut() {
            state.opened = None;
            state.fields.clear();
            state.owner = None;
            state.message = why.map(|w| (w, true));
        }
        cx.notify();
    }

    /// Le champ de saisie nommé (`body`, `note:<id>`, `reply:<fil>`), s'il est créé.
    fn public_field(&self, name: &str) -> Option<Entity<TextareaState>> {
        self.public_state()?.fields.get(name).map(|f| f.input.clone())
    }

    /// Ce que montre la confirmation, pour l'accord au clic : l'avis rendu et sa limite.
    fn public_shown(&self, cx: &App) -> Option<Shown> {
        let (profile, _, Step::Confirm(id)) = self.public_token()? else { return None };
        let reviews = PublicReviews::try_global(cx)?;
        let reviews = reviews.read(cx);
        let action = reviews.profile(&profile)?.desk.pending(&id)?;
        Some(Shown::of(&id, action, true))
    }

    /// « Continuer » : fige l'aperçu de la revue et passe à la confirmation.
    pub(in crate::session_panel) fn public_continue(&mut self, cx: &mut Context<Self>) {
        let Some((profile, key, _)) = self.public_token() else { return };
        let Some(scope) = self.public_scope(&key, &profile) else {
            return self.set_public_message(tr("Read the discussions again first", "Relis d’abord les discussions").into(), true, cx);
        };
        let dk = scope.key();
        let now = inser_agents::now_ms();
        match self.with_public_desk(&profile, cx, |d| d.preview_review(&dk, scope, now)) {
            Some(Ok(preview)) => {
                if let Some(state) = self.public_state_mut() {
                    state.message = None;
                }
                self.set_public_step(Step::Confirm(preview.id), cx);
            }
            Some(Err(why)) => self.set_public_message(why.text(), true, cx),
            None => self.set_public_message(no_profile(), true, cx),
        }
    }

    /// Répondre, résoudre ou rouvrir un fil : son propre aperçu, puis sa confirmation.
    fn public_thread(&mut self, thread_id: String, op: ThreadOp, cx: &mut Context<Self>) {
        let Some((profile, key, _)) = self.public_token() else { return };
        let Some(scope) = self.public_scope(&key, &profile) else {
            return self.set_public_message(tr("Read the discussions again first", "Relis d’abord les discussions").into(), true, cx);
        };
        // Au clic : l'état du fil est relu dans la lecture courante, pas dans celle du rendu.
        let refused = self.public_report(&key).map_or_else(
            || Some(tr("Read the discussions again first", "Relis d’abord les discussions").to_string()),
            |r| thread_state(r, &scope, &thread_id, op).err().map(|why| format!("{} · {why}", thread_name(r, &thread_id))),
        );
        if let Some(why) = refused {
            return self.set_public_message(why, true, cx);
        }
        let dk = scope.key();
        let now = inser_agents::now_ms();
        let result = self.with_public_desk(&profile, cx, |d| match op {
            ThreadOp::Reply(comment) => d.preview_reply(&dk, scope, &thread_id, comment, now),
            ThreadOp::Resolve => d.preview_resolve(&dk, scope, &thread_id, now),
            ThreadOp::Reopen => d.preview_reopen(&dk, scope, &thread_id, now),
        });
        match result {
            Some(Ok(id)) => {
                if let Some(state) = self.public_state_mut() {
                    state.message = None;
                }
                self.set_public_step(Step::Confirm(id), cx);
            }
            Some(Err(why)) => self.set_public_message(why.text(), true, cx),
            None => self.set_public_message(no_profile(), true, cx),
        }
    }

    /// « Publier » : l'accord porte sur l'avis affiché ; la PR, le compte, la tête, la session
    /// et le profil doivent être ceux de l'aperçu. Un seul envoi, même au double clic.
    pub(in crate::session_panel) fn publish_public(&mut self, shown: Shown, cx: &mut Context<Self>) {
        let Some((profile, key, step)) = self.public_token() else { return };
        if step != Step::Confirm(shown.preview_id.clone()) {
            let why = tr("This preview is no longer shown: preview again", "Cet aperçu n’est plus affiché : refais l’aperçu");
            return self.set_public_message(why.into(), true, cx);
        }
        if self.public_profile(cx).as_deref() != Some(profile.as_str()) {
            return self.forget_public_surface(Some(no_profile()), cx);
        }
        let Some(card) = &self.card else { return };
        let current = Current { session: card.task_id.clone(), profile: profile.clone() };
        let now_scope = self.public_scope(&key, &profile);
        let reviews = PublicReviews::global(cx);
        let pending_action = reviews.read(cx).profile(&profile).and_then(|p| p.desk.pending(&shown.preview_id)).cloned();
        // Au clic : le fil visé est relu dans la lecture courante ; s'il a disparu ou changé
        // d'état depuis l'affichage, rien ne part et la confirmation reste avec son motif.
        let thread_refused = pending_action
            .as_ref()
            .zip(self.public_report(&key))
            .and_then(|(action, report)| thread_check(action, report))
            .and_then(Result::err);
        let pending_scope = pending_action.as_ref().map(|a| a.scope().clone());
        if let Some(why) = thread_refused
            && now_scope.as_ref() == pending_scope.as_ref()
        {
            return self.set_public_message(tr_format!("Nothing sent · {why}", "Rien n’est parti · {why}"), true, cx);
        }
        if let Some(pending) = pending_scope
            && now_scope.as_ref() != Some(&pending)
        {
            let why = tr(
                "The pull request, account or revision changed since the preview: prepare it again",
                "La pull request, le compte ou la révision ont changé depuis l’aperçu : prépare-le de nouveau",
            );
            self.with_public_desk(&profile, cx, |d| d.drop_preview(&shown.preview_id));
            self.set_public_step(Step::Prepare, cx);
            return self.set_public_message(why.into(), true, cx);
        }
        match reviews.update(cx, |s, cx| s.publish(&profile, &shown, current, cx)) {
            Ok(()) => {
                if let Some(state) = self.public_state_mut() {
                    state.message = None;
                }
                self.set_public_step(Step::Prepare, cx);
            }
            Err(why) => self.set_public_message(why.text(), true, cx),
        }
    }

    fn public_action(&mut self, action: PubAction, cx: &mut Context<Self>) {
        let Some((profile, key, _)) = self.public_token() else { return };
        let dk = draft_key(&key.pr, &key.account);
        match action {
            PubAction::Verdict(event) => {
                self.with_public_desk(&profile, cx, |d| d.set_event(&dk, event));
            }
            PubAction::ToggleNote(id, selected) => {
                self.with_public_desk(&profile, cx, |d| d.select_note(&dk, &id, selected));
            }
            PubAction::RemoveNote(id) => {
                self.with_public_desk(&profile, cx, |d| d.remove_note(&dk, &id));
            }
            PubAction::AddNote(anchor) => {
                self.with_public_desk(&profile, cx, |d| d.add_note(&dk, anchor, ""));
            }
            PubAction::Reply(thread) => {
                if let Some(state) = self.public_state_mut()
                    && let Some(opened) = &mut state.opened
                {
                    opened.replying = if opened.replying.as_deref() == Some(thread.as_str()) { None } else { Some(thread) };
                }
                cx.notify();
            }
            PubAction::Thread(thread, op) => self.public_thread(thread, op, cx),
            PubAction::Continue => self.public_continue(cx),
            PubAction::Back | PubAction::Close => {
                self.close_public_review(cx);
            }
            PubAction::Publish(shown) => self.publish_public(shown, cx),
            PubAction::Recheck(id) => {
                let r = PublicReviews::global(cx).update(cx, |s, cx| s.recheck(&profile, &id, cx));
                if let Err(why) = r {
                    self.set_public_message(why.text(), true, cx);
                }
            }
            PubAction::Release(id) => {
                let r = PublicReviews::global(cx).update(cx, |s, cx| s.release(&profile, &id, cx));
                if let Err(why) = r {
                    self.set_public_message(why.text(), true, cx);
                }
            }
        }
    }

    /// Un clic n'agit que si la surface montre encore la même PR, le même profil et la même étape.
    fn pub_click(&self, action: Option<PubAction>, cx: &mut Context<Self>) -> std::rc::Rc<dyn Fn(&mut App)> {
        let me = cx.entity().downgrade();
        let expected = self.public_token();
        std::rc::Rc::new(move |cx: &mut App| {
            if let Some(action) = action.clone() {
                me.update(cx, |this, cx| {
                    if this.public_token() == expected {
                        this.public_action(action, cx);
                    }
                })
                .ok();
            }
        })
    }

    /// Recopie une saisie dans le brouillon public du profil.
    fn public_field_changed(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((profile, key, _)) = self.public_token() else { return };
        let Some(state) = self.public_state_mut() else { return };
        let Some(field) = state.fields.get_mut(name) else { return };
        let value = field.input.read(cx).value().to_string();
        if value == field.synced {
            return;
        }
        field.synced = value.clone();
        let dk = draft_key(&key.pr, &key.account);
        let name = name.to_string();
        self.with_public_desk(&profile, cx, |d| {
            if name == "body" {
                d.set_body(&dk, &value);
            } else if let Some(id) = name.strip_prefix("note:") {
                d.edit_note(&dk, id, &value);
            } else if let Some(thread) = name.strip_prefix("reply:") {
                d.set_reply(&dk, thread, &value);
            }
        });
    }

    /// Crée, met à jour ou oublie les champs de la surface d'après le brouillon public ; une
    /// saisie en cours n'est jamais écrasée.
    fn sync_public_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((profile, key, _)) = self.public_token() else {
            if let Some(state) = self.public_state_mut() {
                state.fields.clear();
                state.owner = None;
            }
            return;
        };
        let dk = draft_key(&key.pr, &key.account);
        let replying = self.public_state().and_then(|s| s.opened.as_ref()).and_then(|o| o.replying.clone());
        let store = PublicReviews::global(cx);
        let draft = store.read(cx).profile(&profile).and_then(|p| p.desk.draft(&dk).cloned()).unwrap_or_default();
        let mut wanted: Vec<(String, String, &'static str, (usize, usize))> =
            vec![("body".into(), draft.body.clone(), tr("Review message", "Message de la revue"), (2, 8))];
        for n in &draft.notes {
            wanted.push((format!("note:{}", n.id), n.body.clone(), tr("Note for GitHub", "Note pour GitHub"), (1, 6)));
        }
        if let Some(thread) = replying {
            let text = draft.replies.get(&thread).cloned().unwrap_or_default();
            wanted.push((format!("reply:{thread}"), text, tr("Public reply", "Réponse publique"), (2, 6)));
        }
        let Some(state) = self.public_state_mut() else { return };
        let owner = Some((profile, dk));
        if state.owner != owner {
            state.fields.clear();
            state.owner = owner;
        }
        state.fields.retain(|name, _| wanted.iter().any(|(w, ..)| w == name));
        let mut created = Vec::new();
        for (name, value, placeholder, rows) in wanted {
            match state.fields.get_mut(&name) {
                Some(field) => {
                    let typed = field.input.read(cx).value().to_string();
                    if field.synced != value && typed == field.synced {
                        field.synced = value.clone();
                        field.input.update(cx, |s, cx| s.set_value(value, window, cx));
                    }
                }
                None => created.push((name, value, placeholder, rows)),
            }
        }
        for (name, value, placeholder, (min, max)) in created {
            let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(min, max).placeholder(placeholder));
            if !value.is_empty() {
                input.update(cx, |s, cx| s.set_value(value.clone(), window, cx));
            }
            let watched = name.clone();
            let changes = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.public_field_changed(&watched, cx);
                }
            });
            if let Some(state) = self.public_state_mut() {
                state.fields.insert(name, Field { input, synced: value, _changes: changes });
            }
        }
    }

    /// Referme la surface si le profil, la liaison, le compte ou la tête ont changé ; revient à
    /// la préparation si l'aperçu confirmé n'existe plus.
    fn check_public_surface(&mut self, cx: &mut Context<Self>) {
        let Some((profile, key, step)) = self.public_token() else { return };
        if self.public_profile(cx).as_deref() != Some(profile.as_str()) {
            let why = tr("The local profile changed: open the review again", "Le profil local a changé : rouvre la revue");
            return self.forget_public_surface(Some(why.into()), cx);
        }
        let targeted = self.card.as_ref().is_some_and(|c| targets(&c.link.resolution()).contains(&key)) && self.public_report(&key).is_some();
        if !targeted {
            let why = tr(
                "The linked pull request, account or revision changed: open the review again",
                "La pull request liée, le compte ou la révision ont changé : rouvre la revue",
            );
            return self.forget_public_surface(Some(why.into()), cx);
        }
        if let Step::Confirm(id) = step {
            let store = PublicReviews::global(cx);
            let pending = store.read(cx).profile(&profile).is_some_and(|p| p.desk.pending(&id).is_some() || p.launched(&id));
            if !pending {
                self.set_public_step(Step::Prepare, cx);
            }
        }
    }

    /// Les lignes « Revue publique » sous les discussions d'une PR : l'entrée et le dernier état.
    pub(super) fn public_rows(&mut self, group: &str, key: &DiscussionKey, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let Some(report) = self.public_report(key).cloned() else { return Vec::new() };
        self.observe_public(cx);
        let profile = self.public_profile(cx);
        let dk = draft_key(&key.pr, &key.account);
        let store = PublicReviews::global(cx);
        if let Some(p) = &profile {
            // Au retour sur la PR : le journal du profil est lu, une action incertaine relue.
            store.update(cx, |s, cx| {
                s.ensure_profile(p, cx);
                s.recheck_uncertain(p, &dk, cx);
            });
        }
        let open = self.public_state().and_then(|s| s.opened.as_ref()).is_some_and(|o| &o.key == key);
        let lines = {
            let s = store.read(cx);
            entry_lines(profile.as_deref().and_then(|p| s.profile(p)).map(|p| &p.desk), key, &report, open)
        };
        let group = format!("{group}-pub");
        let mut rows = Vec::new();
        for line in lines {
            match line {
                EntryLine::Entry { enabled, detail } => rows.push(self.public_entry(&group, key, enabled && profile.is_some(), open, detail, cx)),
                EntryLine::Status { intent_id, text, alarming } => {
                    let color = if alarming { t.diag_warning } else { t.fg_muted };
                    rows.push(
                        div()
                            .id(SharedString::from(format!("agents-sp-{group}-status-{intent_id}")))
                            .role(gpui_kit::Role::Status)
                            .aria_label(SharedString::from(text.clone()))
                            .min_w_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .text_role(typography::CAPTION, cx)
                            .text_color(color)
                            .child(text)
                            .into_any_element(),
                    );
                }
            }
        }
        let message = if profile.is_none() && !rows.is_empty() {
            Some(no_profile())
        } else {
            self.public_state().filter(|s| s.opened.is_none()).and_then(|s| s.message.clone()).map(|(m, _)| m)
        };
        if let Some(message) = message {
            rows.push(pr_note(&group, 40_000, message, t.fg_muted, cx));
        }
        rows
    }

    /// L'entrée « Préparer une revue… » : discrète, une ligne ; marquée et inerte pendant que la
    /// surface est ouverte pour cette PR.
    fn public_entry(&mut self, group: &str, key: &DiscussionKey, enabled: bool, open: bool, detail: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = entry_label().into();
        let me = cx.entity().downgrade();
        let key = key.clone();
        gpui_kit::base::Button::new(SharedString::from(format!("agents-sp-{group}-open")))
            .disabled(!enabled)
            .tab_stop(enabled)
            .focusable(enabled)
            .accessibility_label(label.clone())
            .aria_description(SharedString::from(tr(
                "Opens the public review of this pull request: verdict, notes for GitHub, replies",
                "Ouvre la revue publique de cette pull request : verdict, notes pour GitHub, réponses",
            )))
            .focus_visible(move |d| d.bg(t.panel).shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(28.0))
            .px(px(6.0))
            .rounded(px(5.0))
            .text_role(typography::META, cx)
            .when(enabled, |d| d.text_color(t.fg_soft).cursor_pointer().hover(move |d| d.bg(t.chrome_hover).text_color(t.fg)))
            .when(!enabled && open, |d| d.bg(t.chrome_hover).text_color(t.fg))
            .when(!enabled && !open, |d| d.text_color(t.fg_faint))
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| this.open_public_review(&key, cx)).ok();
            })
            .child(Icon::new(Lucide::Globe).with_size(px(13.0)))
            .child(div().min_w_0().flex_1().child(label))
            .children(detail.map(|d| div().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(d)))
            .into_any_element()
    }
}
