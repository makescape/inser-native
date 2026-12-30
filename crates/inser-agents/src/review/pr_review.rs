//! US16 · Brouillon public d'une revue GitHub (T079).
//!
//! Le brouillon public ([`PublicDraft`]) est séparé du compositeur privé
//! (`compose::drafts`) et des futures corrections d'US14 : il ne lit ni n'écrit aucun brouillon
//! de fil, et ses clés sont celles d'une PR et d'un compte (`github.com/…#12@compte`). Chaque
//! note destinée à GitHub reste une entrée distincte, cochée ou non.
//!
//! Un aperçu ([`Desk::preview_review`], [`Desk::preview_reply`], [`Desk::preview_resolve`],
//! [`Desk::preview_reopen`]) fige exactement ce qui partira. Il ne sert qu'une fois ; toute
//! édition le périme. La confirmation crée une intention ([`Intent`]) que le core vérifie,
//! envoie et relit. Le résultat ([`Desk::record`]) ne retire du brouillon que les notes publiées
//! dans la version envoyée : une édition faite pendant l'envoi est gardée. Une intention en
//! cours ou « À vérifier » bloque tout nouvel envoi sur la même PR jusqu'à rapprochement ou
//! abandon explicite après vérification.
//!
//! Le raccord produit (un bureau par profil, journal durable du profil, accord exact par avis,
//! transport) vit dans [`lane`] : [`PublicReviews`].

use std::collections::{HashMap, HashSet};

use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_link::PrRef;
use inser_core::session_panel::pr_review::{
    Check, Intent, IntentState, Ledger, NoteAnchor, PublicAction, PublicNote, Refusal, ReviewEvent, ReviewPreview, Scope, body_refusal,
    content_check,
};

#[cfg(test)]
mod tests;

/// La clé d'un brouillon public : PR qualifiée et compte, comme [`Scope::key`].
pub fn draft_key(pr: &PrRef, account: &str) -> String {
    format!("{}@{}", pr.key(), account.to_ascii_lowercase())
}

/// Une note destinée à GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftNote {
    pub id: String,
    pub anchor: NoteAnchor,
    pub body: String,
    pub selected: bool,
    /// Augmente à chaque édition de la note.
    pub version: u64,
    /// Une version de cette note est déjà publiée sous cet identifiant ; celle-ci reste locale.
    pub published_as: Option<u64>,
}

/// Le brouillon public d'une PR, pour un compte.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicDraft {
    pub event: Option<ReviewEvent>,
    pub body: String,
    pub notes: Vec<DraftNote>,
    /// Une réponse par fil, distincte des notes et du corps.
    pub replies: HashMap<String, String>,
    /// Motifs du dernier refus, affichés jusqu'à la prochaine édition concernée.
    pub refusals: Vec<Refusal>,
    pub note_refusals: HashMap<String, Refusal>,
    /// Verdict et corps : augmente à chaque édition.
    head_version: u64,
    reply_versions: HashMap<String, u64>,
}

/// Ce que montrait un aperçu, pour savoir ce qui a changé depuis.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Versions {
    head: u64,
    notes: Vec<(String, u64)>,
    reply: Option<(String, u64)>,
}

#[derive(Clone, Debug)]
struct Pending {
    key: String,
    action: PublicAction,
    versions: Versions,
    /// Quand l'aperçu a été figé : un aperçu trop ancien n'est plus publiable.
    created_at_ms: i64,
}

/// Pourquoi un aperçu ou une confirmation n'aboutit pas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeskRefusal {
    NoVerdict,
    Content(Check),
    /// Le brouillon a changé depuis l'aperçu.
    Stale,
    /// Cet aperçu a déjà servi.
    Used,
    NotFound,
    /// Une action de cette PR est en cours.
    Busy,
    /// Une action de cette PR est « À vérifier » : rien ne part avant rapprochement.
    Unverified(String),
    /// L'abandon exige au moins une lecture de contrôle sans trace.
    NotChecked,
    WrongPullRequest,
}

impl DeskRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::NoVerdict => tr("Choose a verdict first", "Choisis d’abord un verdict").into(),
            Self::Content(check) => check
                .blocking
                .first()
                .or_else(|| check.notes.first().map(|(_, r)| r))
                .map_or_else(|| tr("Check the content", "Vérifie le contenu").into(), Refusal::text),
            Self::Stale => tr("The draft changed since the preview: preview again", "Le brouillon a changé depuis l’aperçu : refais l’aperçu").into(),
            Self::Used => tr("This preview was already used: preview again", "Cet aperçu a déjà servi : refais l’aperçu").into(),
            Self::NotFound => tr("This preview no longer exists", "Cet aperçu n’existe plus").into(),
            Self::Busy => Refusal::Busy.text(),
            Self::Unverified(url) => inser_core::forge_format!(
                "A previous action on this pull request must be checked first: {url}",
                "Une action précédente sur cette pull request doit d’abord être vérifiée : {url}"
            ),
            Self::NotChecked => tr(
                "Check GitHub again before marking this action as not published",
                "Revérifie GitHub avant de marquer cette action comme non publiée",
            )
            .into(),
            Self::WrongPullRequest => tr("This draft belongs to another pull request or account", "Ce brouillon appartient à une autre pull request ou à un autre compte").into(),
        }
    }
}

/// Les brouillons publics, les aperçus en attente et le journal des intentions d'un profil.
#[derive(Debug, Default)]
pub struct Desk {
    drafts: HashMap<String, PublicDraft>,
    pending: HashMap<String, Pending>,
    used: HashSet<String>,
    /// Ce que chaque intention a envoyé.
    sent: HashMap<String, Versions>,
    pub ledger: Ledger,
    serial: u64,
}

impl Desk {
    /// Après une relance : les envois en cours deviennent « À vérifier ».
    pub fn from_ledger(mut ledger: Ledger) -> Self {
        ledger.after_restart();
        Self { ledger, ..Self::default() }
    }

    pub fn draft(&self, key: &str) -> Option<&PublicDraft> {
        self.drafts.get(key)
    }

    /// Un identifiant local unique : horloge, processus et compteur (deux fenêtres ou deux
    /// processus du même profil ne produisent pas la même intention).
    fn next(&mut self, prefix: &str) -> String {
        self.serial += 1;
        format!("{prefix}-{}-{}-{}", inser_core_now(), std::process::id(), self.serial)
    }

    /// Une édition périme les aperçus de cette PR.
    fn edit(&mut self, key: &str, change: impl FnOnce(&mut PublicDraft)) {
        self.pending.retain(|_, p| p.key != key);
        change(self.drafts.entry(key.to_string()).or_default());
    }

    pub fn set_event(&mut self, key: &str, event: Option<ReviewEvent>) {
        self.edit(key, |d| {
            d.event = event;
            d.head_version += 1;
            d.refusals.clear();
        });
    }

    pub fn set_body(&mut self, key: &str, body: &str) {
        let body = body.replace("\r\n", "\n");
        self.edit(key, |d| {
            d.body = body;
            d.head_version += 1;
            d.refusals.clear();
        });
    }

    pub fn add_note(&mut self, key: &str, anchor: NoteAnchor, body: &str) -> String {
        let id = self.next("note");
        let note = DraftNote { id: id.clone(), anchor, body: body.replace("\r\n", "\n"), selected: true, version: 1, published_as: None };
        self.edit(key, |d| d.notes.push(note));
        id
    }

    pub fn edit_note(&mut self, key: &str, id: &str, body: &str) {
        let body = body.replace("\r\n", "\n");
        self.edit(key, |d| {
            if let Some(n) = d.notes.iter_mut().find(|n| n.id == id) {
                n.body = body;
                n.version += 1;
                d.note_refusals.remove(id);
            }
        });
    }

    /// Déplace une note sur une autre ligne (après relecture des ancrages).
    pub fn move_note(&mut self, key: &str, id: &str, anchor: NoteAnchor) {
        self.edit(key, |d| {
            if let Some(n) = d.notes.iter_mut().find(|n| n.id == id) {
                n.anchor = anchor;
                n.version += 1;
                d.note_refusals.remove(id);
            }
        });
    }

    pub fn select_note(&mut self, key: &str, id: &str, selected: bool) {
        self.edit(key, |d| {
            if let Some(n) = d.notes.iter_mut().find(|n| n.id == id) {
                n.selected = selected;
            }
        });
    }

    pub fn remove_note(&mut self, key: &str, id: &str) {
        self.edit(key, |d| {
            d.notes.retain(|n| n.id != id);
            d.note_refusals.remove(id);
        });
    }

    pub fn set_reply(&mut self, key: &str, thread_id: &str, text: &str) {
        let text = text.replace("\r\n", "\n");
        self.edit(key, |d| {
            d.replies.insert(thread_id.to_string(), text);
            *d.reply_versions.entry(thread_id.to_string()).or_default() += 1;
        });
    }

    /// Une intention en cours ou « À vérifier » sur cette PR et ce compte.
    pub fn blocking(&self, key: &str) -> Option<&Intent> {
        self.ledger.intents.iter().find(|i| i.action.scope().key() == key && (i.blocks_resend() || i.state == IntentState::Prepared))
    }

    fn gate(&self, key: &str) -> Result<(), DeskRefusal> {
        match self.blocking(key) {
            Some(i) if matches!(i.state, IntentState::Unknown { .. }) => Err(DeskRefusal::Unverified(i.forge_url())),
            Some(_) => Err(DeskRefusal::Busy),
            None => Ok(()),
        }
    }

    fn versions(&self, key: &str, notes: &[PublicNote], reply: Option<&str>) -> Versions {
        let d = self.drafts.get(key);
        Versions {
            head: d.map_or(0, |d| d.head_version),
            notes: notes
                .iter()
                .map(|n| (n.id.clone(), d.and_then(|d| d.notes.iter().find(|x| x.id == n.id)).map_or(0, |x| x.version)))
                .collect(),
            reply: reply.map(|t| (t.to_string(), d.and_then(|d| d.reply_versions.get(t).copied()).unwrap_or(0))),
        }
    }

    /// L'aperçu de la revue : verdict, corps et notes cochées, sous l'identité relue.
    pub fn preview_review(&mut self, key: &str, scope: Scope, now_ms: i64) -> Result<ReviewPreview, DeskRefusal> {
        if scope.key() != key {
            return Err(DeskRefusal::WrongPullRequest);
        }
        self.gate(key)?;
        let draft = self.drafts.get(key).cloned().unwrap_or_default();
        let Some(event) = draft.event else {
            return Err(DeskRefusal::NoVerdict);
        };
        let notes: Vec<PublicNote> = draft
            .notes
            .iter()
            .filter(|n| n.selected)
            .map(|n| PublicNote { id: n.id.clone(), anchor: n.anchor.clone(), body: n.body.clone() })
            .collect();
        let preview = ReviewPreview { id: self.next("preview"), scope, event, body: draft.body.clone(), notes, created_at_ms: now_ms };
        let check = content_check(&preview);
        if !check.ok() {
            return Err(DeskRefusal::Content(check));
        }
        let versions = self.versions(key, &preview.notes, None);
        let pending = Pending { key: key.to_string(), action: PublicAction::Review(preview.clone()), versions, created_at_ms: now_ms };
        self.pending.insert(preview.id.clone(), pending);
        Ok(preview)
    }

    fn preview_thread(&mut self, key: &str, action: PublicAction, reply: Option<&str>, now_ms: i64) -> Result<String, DeskRefusal> {
        if action.scope().key() != key {
            return Err(DeskRefusal::WrongPullRequest);
        }
        self.gate(key)?;
        let id = self.next("preview");
        let versions = self.versions(key, &[], reply);
        self.pending.insert(id.clone(), Pending { key: key.to_string(), action, versions, created_at_ms: now_ms });
        Ok(id)
    }

    /// L'aperçu d'une réponse au fil, avec le texte de sa réponse et rien d'autre.
    pub fn preview_reply(&mut self, key: &str, scope: Scope, thread_id: &str, comment_id: u64, now_ms: i64) -> Result<String, DeskRefusal> {
        let body = self.drafts.get(key).and_then(|d| d.replies.get(thread_id)).cloned().unwrap_or_default();
        if let Some(r) = body_refusal(&body, true) {
            return Err(DeskRefusal::Content(Check { blocking: vec![r], notes: vec![] }));
        }
        let action = PublicAction::Reply { scope, thread_id: thread_id.into(), comment_id, body };
        self.preview_thread(key, action, Some(thread_id), now_ms)
    }

    pub fn preview_resolve(&mut self, key: &str, scope: Scope, thread_id: &str, now_ms: i64) -> Result<String, DeskRefusal> {
        self.preview_thread(key, PublicAction::Resolve { scope, thread_id: thread_id.into() }, None, now_ms)
    }

    pub fn preview_reopen(&mut self, key: &str, scope: Scope, thread_id: &str, now_ms: i64) -> Result<String, DeskRefusal> {
        self.preview_thread(key, PublicAction::Reopen { scope, thread_id: thread_id.into() }, None, now_ms)
    }

    /// L'action d'un aperçu en attente.
    pub fn pending(&self, preview_id: &str) -> Option<&PublicAction> {
        self.pending.get(preview_id).map(|p| &p.action)
    }

    /// L'âge d'un aperçu en attente.
    pub fn pending_age(&self, preview_id: &str, now_ms: i64) -> Option<i64> {
        self.pending.get(preview_id).map(|p| now_ms.saturating_sub(p.created_at_ms))
    }

    /// Pourquoi un aperçu n'est plus en attente : déjà servi, ou périmé par une édition.
    pub fn missing(&self, preview_id: &str) -> DeskRefusal {
        if self.used.contains(preview_id) { DeskRefusal::Used } else { DeskRefusal::Stale }
    }

    /// Reprend les intentions du journal du profil (source de vérité après une relance ou une
    /// autre fenêtre). `keep` : intentions lancées par ce processus et pas encore revenues ; leur
    /// version locale est gardée. Une intention locale absente du journal n'est gardée que si
    /// elle ne bloque rien (refus avant tout effet).
    pub fn adopt_ledger(&mut self, ledger: Ledger, keep: &HashSet<String>) {
        let journal: HashSet<String> = ledger.intents.iter().map(|i| i.id.clone()).collect();
        let mut merged: Vec<Intent> = Vec::new();
        for intent in ledger.intents {
            match self.ledger.intents.iter().find(|i| i.id == intent.id && keep.contains(&i.id)) {
                Some(local) => merged.push(local.clone()),
                None => merged.push(intent),
            }
        }
        for local in &self.ledger.intents {
            let settled_locally = !local.blocks_resend() && local.state != IntentState::Prepared;
            if !journal.contains(&local.id) && (keep.contains(&local.id) || settled_locally) {
                merged.push(local.clone());
            }
        }
        self.ledger.version = inser_core::session_panel::pr_review::LEDGER_VERSION;
        self.ledger.intents = merged;
    }

    /// Les aperçus en attente d'une PR, du plus ancien au plus récent.
    pub fn pending_for(&self, key: &str) -> Vec<(&str, &PublicAction)> {
        let mut out: Vec<(&str, &PublicAction)> = self.pending.iter().filter(|(_, p)| p.key == key).map(|(id, p)| (id.as_str(), &p.action)).collect();
        out.sort_by(|a, b| a.0.cmp(b.0));
        out
    }

    /// Abandonne un aperçu sans rien envoyer.
    pub fn drop_preview(&mut self, preview_id: &str) {
        self.pending.remove(preview_id);
    }

    /// Les intentions d'une PR, de la plus récente à la plus ancienne.
    pub fn intents_for(&self, key: &str) -> Vec<&Intent> {
        self.ledger.intents.iter().rev().filter(|i| i.action.scope().key() == key).collect()
    }

    /// Confirme un aperçu encore exact : une intention, enregistrée au journal, prête à partir.
    pub fn confirm(&mut self, preview_id: &str, now_ms: i64) -> Result<Intent, DeskRefusal> {
        let Some(pending) = self.pending.get(preview_id).cloned() else {
            return Err(if self.used.contains(preview_id) { DeskRefusal::Used } else { DeskRefusal::Stale });
        };
        let notes: Vec<PublicNote> = match &pending.action {
            PublicAction::Review(p) => p.notes.clone(),
            _ => Vec::new(),
        };
        if self.versions(&pending.key, &notes, pending.versions.reply.as_ref().map(|(t, _)| t.as_str())) != pending.versions {
            self.pending.remove(preview_id);
            return Err(DeskRefusal::Stale);
        }
        self.gate(&pending.key)?;
        self.pending.remove(preview_id);
        self.used.insert(preview_id.to_string());
        let id = self.next("intent");
        let intent = Intent::new(&id, pending.action, now_ms);
        self.sent.insert(id, pending.versions);
        self.ledger.version = inser_core::session_panel::pr_review::LEDGER_VERSION;
        self.ledger.intents.push(intent.clone());
        Ok(intent)
    }

    /// Les identités distantes revendiquées par les autres intentions.
    pub fn claimed(&self, except: &str) -> HashSet<String> {
        self.ledger.claimed(except)
    }

    /// Enregistre l'état d'une intention et applique son résultat au brouillon.
    pub fn record(&mut self, intent: &Intent) {
        match self.ledger.intents.iter_mut().find(|i| i.id == intent.id) {
            Some(slot) => *slot = intent.clone(),
            None => self.ledger.intents.push(intent.clone()),
        }
        self.apply(intent);
    }

    /// Ne retire que ce qui est publié dans la version envoyée ; rien n'est réécrit depuis
    /// l'intention, et un même reçu appliqué deux fois ne retire rien de plus.
    fn apply(&mut self, intent: &Intent) {
        let key = intent.action.scope().key();
        let sent = self.sent.get(&intent.id).cloned();
        let Some(draft) = self.drafts.get_mut(&key) else { return };
        let unchanged_head = sent.as_ref().is_some_and(|s| s.head == draft.head_version);
        match (&intent.action, &intent.state) {
            (PublicAction::Review(_), IntentState::Confirmed { receipt } | IntentState::Partial { receipt, .. }) => {
                for (note_id, comment_id) in &receipt.notes {
                    let sent_version = sent.as_ref().and_then(|s| s.notes.iter().find(|(id, _)| id == note_id)).map(|(_, v)| *v);
                    let Some(index) = draft.notes.iter().position(|n| &n.id == note_id) else { continue };
                    if sent_version == Some(draft.notes[index].version) {
                        draft.notes.remove(index);
                    } else {
                        // Éditée pendant l'envoi : la version publiée existe, l'édition reste locale.
                        let note = &mut draft.notes[index];
                        note.published_as = Some(*comment_id);
                        note.selected = false;
                    }
                    draft.note_refusals.remove(note_id);
                }
                if unchanged_head {
                    draft.body.clear();
                    draft.event = None;
                    draft.head_version += 1;
                }
                draft.refusals.clear();
            }
            (PublicAction::Review(_), IntentState::Refused { refusals, notes }) => {
                draft.refusals = refusals.clone();
                draft.note_refusals = notes.iter().cloned().collect();
            }
            (PublicAction::Reply { thread_id, .. }, IntentState::Confirmed { .. }) => {
                let sent_reply = sent.as_ref().and_then(|s| s.reply.clone());
                if sent_reply.is_some_and(|(t, v)| &t == thread_id && draft.reply_versions.get(thread_id).copied().unwrap_or(0) == v) {
                    draft.replies.remove(thread_id);
                }
            }
            (_, IntentState::Refused { refusals, .. }) => draft.refusals = refusals.clone(),
            _ => {}
        }
    }

    /// Après vérification sur GitHub, l'utilisateur déclare l'action non publiée ; le brouillon
    /// reste intact et un nouvel aperçu redevient possible.
    pub fn dismiss_unknown(&mut self, intent_id: &str) -> Result<(), DeskRefusal> {
        let Some(intent) = self.ledger.intents.iter_mut().find(|i| i.id == intent_id) else {
            return Err(DeskRefusal::NotFound);
        };
        match intent.state {
            IntentState::Unknown { absent_reads, .. } if absent_reads >= 1 => {
                intent.state = IntentState::Failed {
                    reason: tr("Marked as not published after checking GitHub", "Marquée non publiée après vérification sur GitHub").into(),
                };
                Ok(())
            }
            IntentState::Unknown { .. } => Err(DeskRefusal::NotChecked),
            _ => Err(DeskRefusal::NotFound),
        }
    }
}

fn inser_core_now() -> i64 {
    crate::now_ms()
}

// ---------- store ----------

/// Le bureau de chaque profil, son journal et son transport (fiche de session, fenêtres
/// détachées comprises) : voir [`lane`].
mod lane;
pub use lane::*;
