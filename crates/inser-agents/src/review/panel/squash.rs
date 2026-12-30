//! US17 · T083 · L'intention de squash d'une fiche de session : liée à la révision attendue,
//! revalidée avant l'envoi et rapprochée de la forge ensuite.
//!
//! - Un aperçu ([`SquashDesk::preview`]) garde le consentement montré (tête, base, règles,
//!   compte, session, profil, voie, message, empreinte). Une lecture plus récente qui en change
//!   une valeur l'invalide ([`SquashDesk::observe`]) : il faut un nouvel aperçu.
//! - La confirmation ([`confirm`]) exige l'empreinte montrée et ne laisse partir qu'un envoi par
//!   PR et compte à la fois ; `inser-core` relit tout avant l'unique mutation.
//! - Tant qu'une issue est en attente, en file ou à vérifier, aucun aperçu ni envoi n'est permis :
//!   seule une relecture ([`reconcile`]) peut conclure. Rien n'est jamais renvoyé à l'aveugle.
//! - Les intentions survivent à un échec et à une relance ([`SquashDesk`] est sérialisable) ;
//!   un envoi interrompu par une fermeture devient « à vérifier » ([`SquashDesk::reopen`]).
//! - Les reçus de fusion confirmée restent disponibles pour US18 ([`SquashDesk::receipts`]).
//!
//! « Appliquer au projet » (effet local, `review::actions`) et « Fusionner sur GitHub » (effet
//! distant, ici) sont deux actions distinctes ([`MergeAction`]).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use inser_core::session_panel::pr_ci::squash::{
    self as forge_squash, Block, Capabilities, ForgeView, HeadRead, HeadReadError, SquashConsent, SquashForge, SquashMessage, SquashReceipt,
    SquashResult, SquashScope,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Reçus gardés au plus.
pub const MAX_RECEIPTS: usize = 32;
/// Relecture proposée tant qu'une issue est différée (file, attente).
pub const RECONCILE_MS: u64 = 30_000;

/// Deux actions aux effets différents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeAction {
    /// Appliquer les changements de la session dans le dossier du projet : rien sur GitHub.
    ApplyToProject,
    /// Fusionner la PR en squash sur GitHub : un commit sur la branche cible, la source gardée.
    MergeOnGitHub,
}

impl MergeAction {
    /// L'action agit sur la forge.
    pub fn remote(self) -> bool {
        matches!(self, Self::MergeOnGitHub)
    }
}

/// Où en est une intention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
// API publique, sérialisée dans le journal et filtrée par motif dans inser-agents-shell : mettre `Settled` en boîte la changerait sans gain mesuré.
#[allow(clippy::large_enum_variant)]
pub enum Stage {
    /// Aperçu montré : une confirmation est possible.
    Previewed,
    /// Confirmation partie, issue attendue.
    Sending,
    /// Issue connue, différée ou à vérifier.
    Settled(SquashResult),
}

/// Une intention de squash pour une PR et un compte.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SquashIntent {
    pub consent: SquashConsent,
    pub stage: Stage,
    /// Confirmations parties (jamais plus d'une sans relecture concluante).
    pub sent: u32,
    pub updated_at_ms: i64,
}

impl SquashIntent {
    /// Un envoi est en cours, ou son issue doit encore être relue.
    pub fn locked(&self) -> bool {
        match &self.stage {
            Stage::Previewed => false,
            Stage::Sending => true,
            Stage::Settled(result) => result.unsettled(),
        }
    }

    /// L'échéance du consentement d'un aperçu, celle que [`journal::Journal::send`] contrôle ;
    /// `None` hors aperçu.
    pub fn expires_at_ms(&self) -> Option<i64> {
        (self.stage == Stage::Previewed).then(|| self.updated_at_ms.saturating_add(journal::EXPIRES_MS))
    }

    /// L'aperçu a atteint son échéance à `now_ms` : sa confirmation serait refusée.
    pub fn expired(&self, now_ms: i64) -> bool {
        self.expires_at_ms().is_some_and(|at| now_ms >= at)
    }

    /// Le dernier résultat, s'il y en a un.
    pub fn result(&self) -> Option<&SquashResult> {
        match &self.stage {
            Stage::Settled(result) => Some(result),
            _ => None,
        }
    }
}

/// Les intentions d'un profil, une par PR et compte ; sérialisable pour être gardé.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SquashDesk {
    intents: BTreeMap<String, SquashIntent>,
    receipts: Vec<SquashReceipt>,
}

fn locked_block(intent: &SquashIntent) -> Block {
    if intent.stage == Stage::Sending { Block::Busy } else { Block::MustReconcile }
}

impl SquashDesk {
    pub fn intent(&self, scope: &SquashScope) -> Option<&SquashIntent> {
        self.intents.get(&scope.key())
    }

    /// Les fusions confirmées, des plus anciennes aux plus récentes (consommées par US18).
    pub fn receipts(&self) -> &[SquashReceipt] {
        &self.receipts
    }

    /// Un nouvel aperçu, sauf si une issue attend encore une relecture.
    pub fn preview(
        &mut self,
        scope: &SquashScope,
        view: &ForgeView,
        caps: &Capabilities,
        message: Option<&SquashMessage>,
        now_ms: i64,
    ) -> Result<SquashConsent, Vec<Block>> {
        if let Some(intent) = self.intents.get(&scope.key()).filter(|i| i.locked()) {
            return Err(vec![locked_block(intent)]);
        }
        let consent = forge_squash::preview(scope, view, caps, message)?;
        self.intents.insert(scope.key(), SquashIntent { consent: consent.clone(), stage: Stage::Previewed, sent: 0, updated_at_ms: now_ms });
        Ok(consent)
    }

    /// Une lecture plus récente : un aperçu qu'elle contredit est retiré. Rend les motifs.
    pub fn observe(&mut self, scope: &SquashScope, view: &ForgeView, caps: &Capabilities) -> Vec<Block> {
        let key = scope.key();
        let Some(intent) = self.intents.get(&key).filter(|i| i.stage == Stage::Previewed) else {
            return Vec::new();
        };
        let Ok(view) = view.clone().checked() else {
            return Vec::new();
        };
        let drift = forge_squash::drift(&intent.consent, scope, &view, caps);
        if !drift.is_empty() {
            self.intents.remove(&key);
        }
        drift
    }

    /// Prend le consentement montré pour l'envoyer : même empreinte, même portée, aucun autre
    /// envoi ni issue à relire.
    pub fn begin(&mut self, scope: &SquashScope, fingerprint: &str, now_ms: i64) -> Result<SquashConsent, Vec<Block>> {
        let Some(intent) = self.intents.get_mut(&scope.key()) else {
            return Err(vec![Block::FingerprintMismatch]);
        };
        if intent.locked() {
            return Err(vec![locked_block(intent)]);
        }
        if intent.stage != Stage::Previewed || intent.consent.fingerprint != fingerprint || !intent.consent.intact() {
            return Err(vec![Block::FingerprintMismatch]);
        }
        if intent.consent.scope != *scope {
            return Err(vec![Block::ScopeChanged]);
        }
        intent.stage = Stage::Sending;
        intent.sent += 1;
        intent.updated_at_ms = now_ms;
        Ok(intent.consent.clone())
    }

    /// Range l'issue de `consent` ; ignorée si l'intention a été remplacée entre-temps.
    pub fn settle(&mut self, consent: &SquashConsent, result: SquashResult, now_ms: i64) {
        let Some(intent) = self.intents.get_mut(&consent.scope.key()) else { return };
        if intent.consent.fingerprint != consent.fingerprint {
            return;
        }
        if let SquashResult::Merged(receipt) = &result
            && !self.receipts.iter().any(|r| r.merged_commit == receipt.merged_commit && r.pr == receipt.pr)
        {
            self.receipts.push(receipt.clone());
            if self.receipts.len() > MAX_RECEIPTS {
                self.receipts.remove(0);
            }
        }
        intent.stage = Stage::Settled(result);
        intent.updated_at_ms = now_ms;
    }

    /// Le consentement dont l'issue doit être relue, s'il y en a un.
    pub fn pending(&self, scope: &SquashScope) -> Option<&SquashConsent> {
        self.intents.get(&scope.key()).filter(|i| matches!(&i.stage, Stage::Settled(r) if r.unsettled())).map(|i| &i.consent)
    }

    /// Après une relance d'Inser : un envoi interrompu a une issue inconnue.
    pub fn reopen(&mut self, now_ms: i64) {
        for intent in self.intents.values_mut() {
            if intent.stage == Stage::Sending {
                intent.stage = Stage::Settled(SquashResult::ToVerify {
                    reason: inser_core::session_panel::forge::tr(
                        "Inser closed while the merge was being sent. Read the pull request again.",
                        "Inser s’est fermé pendant l’envoi de la fusion. Relis la pull request.",
                    )
                    .into(),
                });
                intent.updated_at_ms = now_ms;
            }
        }
    }

    /// Retire une intention réglée (refusée, fusionnée, non appliquée) ou un aperçu ; jamais une
    /// issue à relire.
    pub fn dismiss(&mut self, scope: &SquashScope) -> bool {
        let key = scope.key();
        if self.intents.get(&key).is_some_and(|i| !i.locked()) {
            self.intents.remove(&key);
            return true;
        }
        false
    }
}

/// Confirme l'aperçu d'empreinte `fingerprint` : un seul envoi à la fois, relu par `inser-core`
/// avant et après la mutation. Le verrou n'est jamais tenu pendant l'appel à la forge.
pub async fn confirm(desk: &Mutex<SquashDesk>, forge: &dyn SquashForge, scope: &SquashScope, fingerprint: &str, now_ms: i64) -> SquashResult {
    let consent = match desk.lock().begin(scope, fingerprint, now_ms) {
        Ok(consent) => consent,
        Err(blocks) => return SquashResult::Refused(blocks),
    };
    let result = forge_squash::execute(forge, scope, &consent, now_ms).await;
    desk.lock().settle(&consent, result.clone(), now_ms);
    result
}

/// Relit l'issue en attente de `scope` (réouverture, file, attente, réponse perdue). Lecture
/// seule ; `None` : rien à relire.
pub async fn reconcile(desk: &Mutex<SquashDesk>, forge: &dyn SquashForge, scope: &SquashScope, now_ms: i64) -> Option<SquashResult> {
    let consent = desk.lock().pending(scope)?.clone();
    let result = forge_squash::reconcile(forge, &consent, now_ms).await;
    desk.lock().settle(&consent, result.clone(), now_ms);
    Some(result)
}

// ---------- US66 · la tête relue pendant que le récapitulatif est ouvert ----------

/// Écart minimal entre deux relectures légères d'un même récapitulatif, retour du focus de la
/// fenêtre et « Relire la tête » confondus : deux lectures par minute au plus.
pub const HEAD_CHECK_GAP: Duration = Duration::from_secs(30);
/// Plafond d'une attente demandée par GitHub : une échéance aberrante ne fige pas la relecture
/// plus d'une heure.
pub const HEAD_HOLD_MAX: Duration = Duration::from_secs(3_600);

/// Une divergence entre le récapitulatif et la PR relue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Divergence {
    /// La tête a changé : commits ajoutés ou retour forcé, le sens n'est pas présumé.
    Head { summarized: String, current: String },
    /// La PR n'est plus celle du récapitulatif : fermée, fusionnée, brouillon ou branches changées.
    Pull,
}

/// Ce que la dernière relecture légère a établi.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadState {
    /// Aucune relecture encore : la tête est celle lue pour le récapitulatif.
    AsSummarized,
    /// Relue identique, à `at_ms` (heure murale).
    Verified { at_ms: i64 },
    /// La dernière relecture n'a pas abouti. La confirmation reste permise : la garde à l'envoi
    /// relit tout et GitHub refuse une autre tête.
    Unverified { reason: String },
    /// Divergence constatée : définitive pour ce récapitulatif, jamais effacée par une panne.
    Stale(Divergence),
}

/// Pourquoi une relecture ne part pas maintenant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadWait {
    /// Une relecture est déjà en vol : une seule à la fois.
    InFlight,
    /// La précédente est partie il y a moins de [`HEAD_CHECK_GAP`] ; possible à cet instant.
    Pace(Instant),
    /// GitHub a demandé d'attendre jusqu'à cet instant (compté à la réception).
    Quota(Instant),
    /// La divergence est constatée : relire la tête n'y changerait rien.
    Stale,
}

/// Ce que montre le récapitulatif, par priorité décroissante.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeadShown {
    Expired,
    Stale,
    Unverified,
    Verified,
}

/// US66 · La relecture de la tête d'un récapitulatif ouvert, sur événement seulement (retour du
/// focus, « Relire la tête ») : jamais de minuteur. Une lecture en vol au plus, une toutes les
/// [`HEAD_CHECK_GAP`] au plus, l'attente demandée par GitHub respectée. Rien n'est partagé : ni
/// avec le suivi de la CI, ni avec un autre récapitulatif, ni avec une autre fenêtre. Les
/// instants sont fournis par l'appelant (horloge monotone) ; rien n'est lu ici.
#[derive(Clone, Debug)]
pub struct HeadCheck {
    head_sha: String,
    head_ref: String,
    base_ref: String,
    state: HeadState,
    /// Le départ de la dernière relecture.
    last: Option<Instant>,
    /// L'échéance de quota de GitHub.
    hold: Option<Instant>,
    flight: Option<u64>,
    tickets: u64,
    reads: u32,
}

impl HeadCheck {
    /// La relecture du récapitulatif `consent`, qui n'a encore rien lu.
    pub fn new(consent: &SquashConsent) -> Self {
        Self {
            head_sha: consent.head_sha.clone(),
            head_ref: consent.head_ref.clone(),
            base_ref: consent.base_ref.clone(),
            state: HeadState::AsSummarized,
            last: None,
            hold: None,
            flight: None,
            tickets: 0,
            reads: 0,
        }
    }

    pub fn state(&self) -> &HeadState {
        &self.state
    }

    /// La tête du récapitulatif, à laquelle chaque relecture est comparée.
    pub fn summarized_head(&self) -> &str {
        &self.head_sha
    }

    /// Relectures parties pour ce récapitulatif.
    pub fn reads(&self) -> u32 {
        self.reads
    }

    pub fn in_flight(&self) -> bool {
        self.flight.is_some()
    }

    /// La divergence est constatée.
    pub fn stale(&self) -> bool {
        matches!(self.state, HeadState::Stale(_))
    }

    /// La confirmation reste permise par la relecture : tout sauf une divergence constatée.
    /// L'échéance du récapitulatif est contrôlée à part.
    pub fn allows_confirm(&self) -> bool {
        !self.stale()
    }

    /// L'état montré : expiré, puis périmé, puis non vérifié, puis vérifié.
    pub fn shown(&self, expired: bool) -> HeadShown {
        match (&self.state, expired) {
            (_, true) => HeadShown::Expired,
            (HeadState::Stale(_), _) => HeadShown::Stale,
            (HeadState::Unverified { .. }, _) => HeadShown::Unverified,
            _ => HeadShown::Verified,
        }
    }

    /// Ce qui retient une relecture à `now` ; `None` : elle peut partir.
    pub fn wait(&self, now: Instant) -> Option<HeadWait> {
        if self.stale() {
            return Some(HeadWait::Stale);
        }
        if self.flight.is_some() {
            return Some(HeadWait::InFlight);
        }
        let pace = self.last.map(|at| at + HEAD_CHECK_GAP).filter(|at| *at > now);
        let hold = self.hold.filter(|at| *at > now);
        match (pace, hold) {
            (Some(p), Some(h)) if p > h => Some(HeadWait::Pace(p)),
            (_, Some(h)) => Some(HeadWait::Quota(h)),
            (Some(p), None) => Some(HeadWait::Pace(p)),
            (None, None) => None,
        }
    }

    /// Une relecture part à `now` : rend son ticket, ou ce qui la retient.
    pub fn begin(&mut self, now: Instant) -> Result<u64, HeadWait> {
        if let Some(wait) = self.wait(now) {
            return Err(wait);
        }
        self.tickets += 1;
        self.flight = Some(self.tickets);
        self.last = Some(now);
        self.reads += 1;
        Ok(self.tickets)
    }

    /// La réponse de la relecture `ticket`, reçue à `received` (horloge monotone) et à `now_ms`
    /// (heure murale). Ignorée si ce n'est pas la relecture en vol. L'attente de GitHub est
    /// comptée depuis la réception, plafonnée à [`HEAD_HOLD_MAX`]. Une divergence constatée
    /// reste : ni une panne ni une tête revenue ne l'effacent.
    pub fn finish(&mut self, ticket: u64, reply: Result<HeadRead, HeadReadError>, received: Instant, now_ms: i64) -> bool {
        if self.flight != Some(ticket) {
            return false;
        }
        self.flight = None;
        let wait = match &reply {
            Ok(read) => read.wait_ms,
            Err(e) => e.wait_ms,
        };
        if let Some(ms) = wait {
            self.hold = Some(received + Duration::from_millis(ms).min(HEAD_HOLD_MAX));
        }
        if self.stale() {
            return true;
        }
        self.state = match reply {
            Ok(read) if !read.head_sha.eq_ignore_ascii_case(&self.head_sha) => {
                HeadState::Stale(Divergence::Head { summarized: self.head_sha.clone(), current: read.head_sha })
            }
            Ok(read) if !read.open || read.draft || read.base_ref != self.base_ref || read.head_ref != self.head_ref => {
                HeadState::Stale(Divergence::Pull)
            }
            Ok(_) => HeadState::Verified { at_ms: now_ms },
            Err(e) => HeadState::Unverified { reason: e.error.reason().to_string() },
        };
        true
    }
}

#[cfg(test)]
impl HeadCheck {
    /// Une relecture `ticket` en vol, sans passer par l'écart : pour éprouver les réponses
    /// arrivées dans un état donné.
    pub(crate) fn flight_for_test(&mut self, ticket: u64) {
        self.flight = Some(ticket);
    }
}

pub mod journal;

#[cfg(test)]
mod tests;
