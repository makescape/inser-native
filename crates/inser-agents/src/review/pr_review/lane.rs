//! US16 · Raccord produit de la revue publique : un bureau par profil, le journal du profil et
//! le transport (T079, T081).
//!
//! - **Profil fiable** ([`trusted_profile`]) : harness connecté et prêt ; avec un vrai harness,
//!   son dossier de données doit être connu. Sinon aucune écriture n'est préparée.
//! - **Un bureau par profil** ([`ProfileDesk`]) : brouillons publics, aperçus et intentions d'un
//!   profil ne sont jamais vus d'un autre. Deux fenêtres du même profil partagent le bureau.
//! - **Journal durable** : [`Journal`] d'I40-A02, dans `<données locales>/public-review/<profil>`,
//!   distinct du brouillon de l'utilisateur. Il ne contient que les actions publiques confirmées.
//! - **Accord par avis** : le clic « Publier » porte l'empreinte de l'action rendue et la version
//!   de la limite montrée ([`Shown`]) ; l'accord ([`Consent::grant`]) n'est donné que si l'aperçu
//!   en attente est exactement celui-là, récent, sous le même profil et la même session. Seule
//!   [`execute_consented`] publie.
//! - **Transport** ([`PublicPort`]) : machine (accord et journal exigés par le core), recette
//!   (doubles du core, `automation` + `INSER_HARNESS=mock` + `INSER_MOCK_PUBLIC_REVIEW`), ou
//!   coupé. Avec le harness simulé, le vrai transport n'est jamais choisi.
//! - **Reprise** : au retour sur la PR, une action incertaine est relue une fois, sans mutation
//!   (sur GitLab, elle finit de publier ses propres brouillons) ; elle n'est libérée que par [`Journal::release_unverified`] (deux relectures sans trace).
//!   Jamais partie, elle rend son texte au brouillon ; en route chez un autre Inser, elle se suit dans le journal.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use futures::future::LocalBoxFuture;
use gpui_kit::{App, AppContext, Context, Entity, Global};
use inser_core::session_panel::forge::{self, tr};
use inser_core::session_panel::pr_review::journal::{
    CONSENT_TTL_MS, Consent, Journal, LIMITS_VERSION, RELEASE_AFTER_ABSENT_READS, action_digest, execute_consented, recheck_consented,
};
use inser_core::session_panel::pr_review::{Current, Intent, IntentState, Ledger, PublicAction, PublicForge, Refusal};

use super::{Desk, DeskRefusal, DraftNote};

#[cfg(test)]
mod tests;

/// Entre deux lectures du journal local, tant qu'un autre Inser envoie.
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Le dossier des journaux de revue publique, dans les données locales de l'application.
pub const JOURNALS_DIR: &str = "public-review";

// ---------- profil ----------

/// Un nom de profil utilisable comme dossier : court, ASCII, sans séparateur.
pub fn valid_profile(profile: &str) -> bool {
    !profile.is_empty() && profile.len() <= 100 && profile.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// Le profil sous lequel préparer une action publique, d'après l'état du lien : connecté, prêt,
/// et, avec un vrai harness, un dossier de données annoncé. `None` : aucune écriture.
pub fn trusted(connected: bool, ready: bool, real_harness: bool, known_data_dir: bool, profile: String) -> Option<String> {
    (connected && ready && (!real_harness || known_data_dir) && valid_profile(&profile)).then_some(profile)
}

/// [`trusted`] pour le store courant.
pub fn trusted_profile(store: &crate::store::AgentsStore, cx: &App) -> Option<String> {
    trusted(
        store.connected,
        matches!(store.link, crate::store::HarnessLink::Ready),
        !crate::harness::wants_mock(cx),
        store.connected_profile().is_some(),
        store.draft_profile(),
    )
}

// ---------- transport ----------

/// Ce que reçoit le transport pour une action consentie.
pub struct Run {
    pub journal: Arc<Journal>,
    pub intent: Intent,
    pub consent: Consent,
    pub current: Current,
    pub now_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortKind {
    /// GitHub, par `gh` : accord exact et journal exigés par le core.
    Production,
    /// Les doubles du core, en recette autorisée.
    Recette,
    /// Aucune écriture (harness simulé sans recette, ou cœur absent).
    Off,
    /// Double de test.
    Double,
}

/// Où partent les actions publiques d'un profil.
pub trait PublicPort {
    fn kind(&self) -> PortKind;
    /// `Ok` : une action consentie peut partir ; `Err` : le motif, aucune écriture.
    fn writes(&self) -> Result<(), String>;
    /// Lance l'action consentie ; `Err` : rien n'est parti et l'intention n'a pas changé.
    fn execute(&self, cx: &App, run: Run) -> LocalBoxFuture<'static, (Intent, Result<(), Refusal>)>;
    /// Relit la forge pour une intention journalisée ; aucune mutation.
    fn recheck(&self, cx: &App, journal: Arc<Journal>, intent_id: String, now_ms: i64) -> LocalBoxFuture<'static, Result<Intent, Refusal>>;
}

/// Le transport du core : la machine ou la recette.
struct ForgePort {
    recette: bool,
}

impl ForgePort {
    fn forge(recette: bool) -> Option<PublicForge<'static>> {
        if recette { PublicForge::recette() } else { Some(PublicForge::production()) }
    }
}

fn recette_gone() -> String {
    tr("the test forge is no longer available", "la forge de recette n’est plus disponible").into()
}

fn no_core() -> String {
    tr("the Inser core is not running", "le cœur d’Inser ne tourne pas").into()
}

impl PublicPort for ForgePort {
    fn kind(&self) -> PortKind {
        if self.recette { PortKind::Recette } else { PortKind::Production }
    }

    fn writes(&self) -> Result<(), String> {
        let forge = Self::forge(self.recette).ok_or_else(recette_gone)?;
        if forge.writes_with_consent() { Ok(()) } else { Err(forge.can_write().err().unwrap_or_default()) }
    }

    fn execute(&self, cx: &App, run: Run) -> LocalBoxFuture<'static, (Intent, Result<(), Refusal>)> {
        if !cx.has_global::<inser_ui::core::CoreHandle>() {
            return Box::pin(std::future::ready((run.intent, Err(Refusal::TransportRefused(no_core())))));
        }
        let recette = self.recette;
        let kind = run.intent.action.scope().pr.kind();
        Box::pin(inser_ui::core::run(cx, move |_| forge::about(kind, async move {
            let Run { journal, mut intent, consent, current, now_ms } = run;
            let Some(forge) = Self::forge(recette) else {
                return (intent, Err(Refusal::TransportRefused(recette_gone())));
            };
            let result = execute_consented(&forge, &journal, &mut intent, &consent, &current, now_ms).await;
            (intent, result)
        })))
    }

    fn recheck(&self, cx: &App, journal: Arc<Journal>, intent_id: String, now_ms: i64) -> LocalBoxFuture<'static, Result<Intent, Refusal>> {
        if !cx.has_global::<inser_ui::core::CoreHandle>() {
            return Box::pin(std::future::ready(Err(Refusal::TransportRefused(no_core()))));
        }
        let recette = self.recette;
        let work = forge::keep(async move {
            let forge = Self::forge(recette).ok_or_else(|| Refusal::TransportRefused(recette_gone()))?;
            recheck_consented(&forge, &journal, &intent_id, now_ms).await
        });
        Box::pin(inser_ui::core::run(cx, move |_| work))
    }
}

/// Aucune écriture : le motif est montré, rien ne part, aucun journal n'est ouvert.
struct OffPort(String);

impl PublicPort for OffPort {
    fn kind(&self) -> PortKind {
        PortKind::Off
    }

    fn writes(&self) -> Result<(), String> {
        Err(self.0.clone())
    }

    fn execute(&self, _: &App, run: Run) -> LocalBoxFuture<'static, (Intent, Result<(), Refusal>)> {
        Box::pin(std::future::ready((run.intent, Err(Refusal::TransportRefused(self.0.clone())))))
    }

    fn recheck(&self, _: &App, _: Arc<Journal>, _: String, _: i64) -> LocalBoxFuture<'static, Result<Intent, Refusal>> {
        Box::pin(std::future::ready(Err(Refusal::TransportRefused(self.0.clone()))))
    }
}

pub fn simulated_refusal() -> String {
    tr(
        "simulated harness: publishing to GitHub is off",
        "harness simulé : la publication sur GitHub est coupée",
    )
    .into()
}

/// Le transport de l'application : avec le harness simulé, la recette autorisée ou rien ; jamais
/// la machine. Sinon la machine, dont les mutations exigent l'accord et le journal.
pub fn default_port(cx: &App) -> Rc<dyn PublicPort> {
    let core = cx.has_global::<inser_ui::core::CoreHandle>();
    if crate::harness::wants_mock(cx) {
        if core && PublicForge::recette().is_some() {
            return Rc::new(ForgePort { recette: true });
        }
        return Rc::new(OffPort(simulated_refusal()));
    }
    if !core {
        return Rc::new(OffPort(no_core()));
    }
    Rc::new(ForgePort { recette: false })
}

// ---------- accord ----------

/// Ce que l'aperçu affichait au moment du clic « Publier ».
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub preview_id: String,
    /// [`action_digest`] de l'action rendue.
    pub digest: String,
    /// La version de la limite rendue avec l'aperçu ; 0 : aucune limite montrée.
    pub limits_version: u32,
}

impl Shown {
    /// À construire au rendu de la confirmation, à partir de l'action effectivement affichée.
    pub fn of(preview_id: &str, action: &PublicAction, limits_shown: bool) -> Self {
        Self { preview_id: preview_id.into(), digest: action_digest(action), limits_version: if limits_shown { LIMITS_VERSION } else { 0 } }
    }
}

/// Pourquoi une publication, une relecture ou une libération n'est pas lancée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaneRefusal {
    /// Aucun profil fiable : aucune écriture.
    NoProfile,
    Desk(DeskRefusal),
    Core(Refusal),
    /// Déjà lancée depuis cette fenêtre ou une autre du profil (double clic).
    Launched,
}

impl LaneRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::NoProfile => tr(
                "No reliable local profile: public actions are off",
                "Aucun profil local fiable : les actions publiques sont coupées",
            )
            .into(),
            Self::Desk(r) => r.text(),
            Self::Core(r) => r.text(),
            Self::Launched => tr("Already in progress: wait for the result", "Déjà en cours : attends le résultat").into(),
        }
    }
}

// ---------- bureau d'un profil ----------

#[derive(Clone, Debug)]
pub enum JournalState {
    Opening,
    Ready(Arc<Journal>),
    Unavailable(Refusal),
}

/// Le bureau d'un profil : brouillons, aperçus et intentions, son journal et son transport.
pub struct ProfileDesk {
    pub desk: Desk,
    pub journal: JournalState,
    port: Rc<dyn PublicPort>,
    /// Aperçus dont la publication est lancée.
    launched: HashSet<String>,
    /// Intentions en cours d'envoi ou de relecture.
    running: HashSet<String>,
    /// Intentions incertaines déjà relues d'office depuis l'ouverture.
    auto_checked: HashSet<String>,
    /// Intentions jamais parties dont le texte est déjà revenu au brouillon.
    restored: HashSet<String>,
    /// Une relecture du journal est déjà prévue.
    watching: bool,
    /// Le dernier motif par PR et compte (relecture ou libération refusée).
    notices: HashMap<String, String>,
}

impl ProfileDesk {
    fn new(port: Rc<dyn PublicPort>, journal: JournalState) -> Self {
        Self {
            desk: Desk::default(),
            journal,
            port,
            launched: HashSet::new(),
            running: HashSet::new(),
            auto_checked: HashSet::new(),
            restored: HashSet::new(),
            watching: false,
            notices: HashMap::new(),
        }
    }

    pub fn port_kind(&self) -> PortKind {
        self.port.kind()
    }

    /// Une action consentie peut-elle partir maintenant ; sinon le motif.
    pub fn writes(&self) -> Result<(), String> {
        self.port.writes()?;
        match &self.journal {
            JournalState::Ready(_) => Ok(()),
            JournalState::Opening => Err(tr("opening this profile’s journal…", "ouverture du journal de ce profil…").into()),
            JournalState::Unavailable(r) => Err(r.text()),
        }
    }

    /// La publication de cet aperçu est en cours.
    pub fn launched(&self, preview_id: &str) -> bool {
        self.launched.contains(preview_id)
    }

    /// Cette intention est en cours d'envoi ou de relecture.
    pub fn running(&self, intent_id: &str) -> bool {
        self.running.contains(intent_id)
    }

    pub fn notice(&self, key: &str) -> Option<&str> {
        self.notices.get(key).map(String::as_str)
    }

    fn journal(&self) -> Result<Arc<Journal>, LaneRefusal> {
        match &self.journal {
            JournalState::Ready(j) => Ok(j.clone()),
            JournalState::Opening => Err(LaneRefusal::Core(Refusal::StorageUnavailable(
                tr("this profile’s journal is still opening", "le journal de ce profil est encore en cours d’ouverture").into(),
            ))),
            JournalState::Unavailable(r) => Err(LaneRefusal::Core(r.clone())),
        }
    }

    /// Reprend le journal relu. Une action jamais partie rend son texte au brouillon, une fois, si elle n'a pas été
    /// refaite depuis.
    fn adopt(&mut self, ledger: Ledger) {
        for (i, intent) in ledger.intents.iter().enumerate() {
            if !ledger.unsent.contains(&intent.id) || self.running.contains(&intent.id) || self.restored.contains(&intent.id) {
                continue;
            }
            if !ledger.intents[i + 1..].iter().any(|later| replaces(&later.action, &intent.action)) {
                self.restored.insert(intent.id.clone());
                self.desk.restore(&intent.action);
            }
        }
        self.desk.adopt_ledger(ledger, &self.running);
    }

    /// Une action de ce profil est en route dans un autre Inser.
    fn elsewhere(&self) -> bool {
        self.desk.ledger.intents.iter().any(|i| matches!(i.state, IntentState::Prepared | IntentState::Sending) && !self.running.contains(&i.id))
    }

    fn scope_key_of(&self, intent_id: &str) -> Option<String> {
        self.desk.ledger.intents.iter().find(|i| i.id == intent_id).map(|i| i.action.scope().key())
    }
}

/// `later` refait `earlier` : la même PR et le même compte, une autre revue ou une autre réponse au même fil.
fn replaces(later: &PublicAction, earlier: &PublicAction) -> bool {
    #[cfg(test)]
    tests::COMPARISONS.with(|count| count.set(count.get() + 1));
    later.scope().key() == earlier.scope().key()
        && match (later, earlier) {
            (PublicAction::Review(_), PublicAction::Review(_)) => true,
            (PublicAction::Reply { thread_id: a, .. }, PublicAction::Reply { thread_id: b, .. }) => a == b,
            _ => false,
        }
}

impl Desk {
    /// Rend au brouillon le texte d'une action jamais partie, sans écraser ce qui est déjà saisi.
    fn restore(&mut self, action: &PublicAction) {
        let key = action.scope().key();
        match action {
            PublicAction::Review(sent) => self.edit(&key, |d| {
                d.event = d.event.or(Some(sent.event));
                if d.body.trim().is_empty() {
                    d.body = sent.body.clone();
                }
                d.head_version += 1;
                for n in &sent.notes {
                    if d.notes.iter().all(|mine| mine.id != n.id) {
                        d.notes.push(DraftNote { id: n.id.clone(), anchor: n.anchor.clone(), body: n.body.clone(), selected: true, version: 1, published_as: None });
                    }
                }
            }),
            PublicAction::Reply { thread_id, body, .. } => {
                if self.draft(&key).and_then(|d| d.replies.get(thread_id)).is_none_or(|mine| mine.trim().is_empty()) {
                    self.set_reply(&key, thread_id, body);
                }
            }
            PublicAction::Resolve { .. } | PublicAction::Reopen { .. } => {}
        }
    }
}

/// Crée le dossier du profil (0700) puis ouvre son journal et relit ses intentions.
fn open_journal(dir: &Path, profile: &str) -> Result<(Arc<Journal>, Ledger), Refusal> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|_| {
        Refusal::StorageUnavailable(tr("the profile folder cannot be created", "le dossier du profil ne peut pas être créé").into())
    })?;
    let journal = Journal::open(dir, profile)?;
    let ledger = journal.ledger()?;
    Ok((Arc::new(journal), ledger))
}

// ---------- store ----------

/// Une écriture vient d’être confirmée par la forge. Seules les vues qui lisaient déjà
/// cette révision actualisent leurs discussions, sans consulter une autre PR du profil.
pub struct PublicReviewChanged(pub inser_core::session_panel::pr_review::Scope);

impl gpui_kit::EventEmitter<PublicReviewChanged> for PublicReviews {}

fn notify_confirmed(intent: &Intent, cx: &mut Context<PublicReviews>) {
    if matches!(intent.state, IntentState::Confirmed { .. } | IntentState::Partial { .. }) {
        cx.emit(PublicReviewChanged(intent.action.scope().clone()));
    }
}

/// Les bureaux publics de chaque profil, partagés par les fenêtres du processus.
#[derive(Default)]
pub struct PublicReviews {
    profiles: HashMap<String, ProfileDesk>,
    /// Transport et dossier imposés (tests, recette) ; sinon [`default_port`] et les données
    /// locales de l'application.
    port: Option<Rc<dyn PublicPort>>,
    root: Option<PathBuf>,
}

struct PublicReviewsGlobal(Entity<PublicReviews>);
impl Global for PublicReviewsGlobal {}

impl PublicReviews {
    pub fn init(cx: &mut App) {
        if cx.try_global::<PublicReviewsGlobal>().is_none() {
            let store = cx.new(|_| PublicReviews::default());
            cx.set_global(PublicReviewsGlobal(store));
        }
    }

    pub fn global(cx: &mut App) -> Entity<PublicReviews> {
        Self::init(cx);
        cx.global::<PublicReviewsGlobal>().0.clone()
    }

    /// Le store, s'il existe déjà (lecture seule, sans le créer).
    pub fn try_global(cx: &App) -> Option<Entity<PublicReviews>> {
        cx.try_global::<PublicReviewsGlobal>().map(|g| g.0.clone())
    }

    /// Remplace le store par un neuf, avec ce transport et ce dossier de journaux (tests).
    pub fn install(cx: &mut App, port: Rc<dyn PublicPort>, root: Option<PathBuf>) -> Entity<PublicReviews> {
        let store = cx.new(|_| PublicReviews { profiles: HashMap::new(), port: Some(port), root });
        cx.set_global(PublicReviewsGlobal(store.clone()));
        store
    }

    fn root(&self) -> Option<PathBuf> {
        match &self.root {
            Some(root) => Some(root.clone()),
            None => inser_ui::core::paths().local_data_dir.filter(|d| d.is_absolute()).map(|d| d.join(JOURNALS_DIR)),
        }
    }

    pub fn profile(&self, profile: &str) -> Option<&ProfileDesk> {
        self.profiles.get(profile)
    }

    /// Ouvre le bureau du profil s'il ne l'est pas : transport choisi maintenant, journal ouvert
    /// en arrière-plan (aucun journal sans transport qui écrit).
    pub fn ensure_profile(&mut self, profile: &str, cx: &mut Context<Self>) {
        if self.profiles.contains_key(profile) {
            return;
        }
        let port = self.port.clone().unwrap_or_else(|| default_port(cx));
        let root = self.root().filter(|r| r.is_absolute());
        let journal = match (port.writes(), &root) {
            (Err(reason), _) => JournalState::Unavailable(Refusal::TransportRefused(reason)),
            (Ok(()), _) if !valid_profile(profile) => JournalState::Unavailable(Refusal::StorageUnavailable(tr("no local profile", "aucun profil local").into())),
            (Ok(()), None) => JournalState::Unavailable(Refusal::StorageUnavailable(
                tr("no local data folder", "aucun dossier de données locales").into(),
            )),
            (Ok(()), Some(_)) => JournalState::Opening,
        };
        let opening = matches!(journal, JournalState::Opening);
        self.profiles.insert(profile.to_string(), ProfileDesk::new(port, journal));
        cx.notify();
        if let (true, Some(root)) = (opening, root) {
            let dir = root.join(profile);
            let name = profile.to_string();
            let task = cx.background_executor().spawn(async move { open_journal(&dir, &name) });
            let profile = profile.to_string();
            cx.spawn(async move |this, cx| {
                let opened = task.await;
                let _ = this.update(cx, |s, cx| s.opened(&profile, opened, cx));
            })
            .detach();
        }
    }

    fn opened(&mut self, profile: &str, opened: Result<(Arc<Journal>, Ledger), Refusal>, cx: &mut Context<Self>) {
        let Some(pd) = self.profiles.get_mut(profile) else { return };
        match opened {
            Ok((journal, ledger)) => {
                pd.adopt(ledger);
                pd.journal = JournalState::Ready(journal);
            }
            Err(r) => pd.journal = JournalState::Unavailable(r),
        }
        self.watch(profile, cx);
        cx.notify();
    }

    /// Tant qu'un autre Inser envoie, relit le journal local : son résultat, ou son arrêt, doit se voir ici.
    fn watch(&mut self, profile: &str, cx: &mut Context<Self>) {
        let Some(pd) = self.profiles.get_mut(profile).filter(|pd| !pd.watching && pd.elsewhere()) else { return };
        pd.watching = true;
        let wait = cx.background_executor().timer(WATCH_EVERY);
        let profile = profile.to_string();
        cx.spawn(async move |this, cx| {
            wait.await;
            let _ = this.update(cx, |s, cx| {
                if let Some(pd) = s.profiles.get_mut(&profile) {
                    pd.watching = false;
                }
                s.reload(&profile, cx);
            });
        })
        .detach();
    }

    /// Relit le journal du profil (autre fenêtre ou processus, déjà envoyé, incertain).
    fn reload(&mut self, profile: &str, cx: &mut Context<Self>) {
        let Some(Ok(journal)) = self.profiles.get(profile).map(ProfileDesk::journal) else { return };
        let task = cx.background_executor().spawn(async move { journal.ledger() });
        let profile = profile.to_string();
        cx.spawn(async move |this, cx| {
            let ledger = task.await;
            let _ = this.update(cx, |s, cx| {
                let Some(pd) = s.profiles.get_mut(&profile) else { return };
                if let Ok(ledger) = ledger {
                    pd.adopt(ledger);
                }
                s.watch(&profile, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Modifie le bureau d'un profil ouvert et prévient les vues.
    pub fn update_desk<T>(&mut self, profile: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Desk) -> T) -> Option<T> {
        let pd = self.profiles.get_mut(profile)?;
        let out = change(&mut pd.desk);
        cx.notify();
        Some(out)
    }

    /// Publie un aperçu avec l'accord donné sur ce qui était affiché. `Err` : rien n'est lancé.
    pub fn publish(&mut self, profile: &str, shown: &Shown, current: Current, cx: &mut Context<Self>) -> Result<(), LaneRefusal> {
        let now = crate::now_ms();
        let pd = self.profiles.get_mut(profile).ok_or(LaneRefusal::NoProfile)?;
        let preview_id = shown.preview_id.as_str();
        if pd.launched.contains(preview_id) {
            return Err(LaneRefusal::Launched);
        }
        let journal = pd.journal()?;
        pd.port.writes().map_err(|r| LaneRefusal::Core(Refusal::TransportRefused(r)))?;
        let action = pd.desk.pending(preview_id).cloned().ok_or_else(|| LaneRefusal::Desk(pd.desk.missing(preview_id)))?;
        if action_digest(&action) != shown.digest {
            return Err(LaneRefusal::Core(Refusal::ConsentMismatch));
        }
        if shown.limits_version != LIMITS_VERSION {
            return Err(LaneRefusal::Core(Refusal::LimitsNotShown));
        }
        let scope = action.scope();
        if scope.profile != profile || current.profile != profile || scope.session != current.session {
            return Err(LaneRefusal::Core(Refusal::ScopeMismatch));
        }
        if pd.desk.pending_age(preview_id, now).is_none_or(|age| !(0..=CONSENT_TTL_MS).contains(&age)) {
            pd.desk.drop_preview(preview_id);
            cx.notify();
            return Err(LaneRefusal::Core(Refusal::ConsentExpired));
        }
        let consent = Consent::grant(preview_id, &action, shown.limits_version, now);
        let intent = pd.desk.confirm(preview_id, now).map_err(LaneRefusal::Desk)?;
        pd.launched.insert(preview_id.to_string());
        pd.running.insert(intent.id.clone());
        pd.notices.remove(&scope.key());
        let port = pd.port.clone();
        let running = port.execute(cx, Run { journal, intent, consent, current, now_ms: now });
        let (profile, preview) = (profile.to_string(), preview_id.to_string());
        cx.spawn(async move |this, cx| {
            let (intent, result) = running.await;
            let _ = this.update(cx, |s, cx| s.settled(&profile, &preview, intent, result, cx));
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn settled(&mut self, profile: &str, preview: &str, intent: Intent, result: Result<(), Refusal>, cx: &mut Context<Self>) {
        let Some(pd) = self.profiles.get_mut(profile) else { return };
        pd.launched.remove(preview);
        pd.running.remove(&intent.id);
        let reload = match result {
            Ok(()) => {
                pd.desk.record(&intent);
                notify_confirmed(&intent, cx);
                false
            }
            Err(why) => {
                // Rien n'est parti pour cette intention : elle ne bloque pas la PR.
                let reload = matches!(why, Refusal::AlreadySent | Refusal::Unresolved(_));
                let mut local = intent;
                local.state = IntentState::Refused { refusals: vec![why], notes: vec![] };
                pd.desk.record(&local);
                reload
            }
        };
        if reload {
            self.reload(profile, cx);
        }
        cx.notify();
    }

    /// Relit GitHub pour une intention incertaine ; aucune mutation.
    pub fn recheck(&mut self, profile: &str, intent_id: &str, cx: &mut Context<Self>) -> Result<(), LaneRefusal> {
        let now = crate::now_ms();
        let pd = self.profiles.get_mut(profile).ok_or(LaneRefusal::NoProfile)?;
        if pd.running.contains(intent_id) {
            return Err(LaneRefusal::Launched);
        }
        let journal = pd.journal()?;
        pd.running.insert(intent_id.to_string());
        let port = pd.port.clone();
        let reading = port.recheck(cx, journal, intent_id.to_string(), now);
        let (profile, id) = (profile.to_string(), intent_id.to_string());
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |s, cx| {
                let Some(pd) = s.profiles.get_mut(&profile) else { return };
                pd.running.remove(&id);
                match read {
                    Ok(intent) => {
                        pd.notices.remove(&intent.action.scope().key());
                        pd.desk.record(&intent);
                        notify_confirmed(&intent, cx);
                        // Jamais partie, finalement : le journal relu rend aussi son texte.
                        if matches!(intent.state, IntentState::Failed { .. }) {
                            s.reload(&profile, cx);
                        }
                    }
                    Err(why) => {
                        if let Some(key) = pd.scope_key_of(&id) {
                            pd.notices.insert(key, why.text());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    /// Au retour sur une PR : relit une fois chaque action incertaine de cette PR.
    pub fn recheck_uncertain(&mut self, profile: &str, scope_key: &str, cx: &mut Context<Self>) {
        let Some(pd) = self.profiles.get_mut(profile) else { return };
        if !matches!(pd.journal, JournalState::Ready(_)) {
            return;
        }
        let due: Vec<String> = pd
            .desk
            .intents_for(scope_key)
            .into_iter()
            .filter(|i| matches!(i.state, IntentState::Unknown { .. }) && !pd.running.contains(&i.id) && !pd.auto_checked.contains(&i.id))
            .map(|i| i.id.clone())
            .collect();
        for id in due {
            if let Some(pd) = self.profiles.get_mut(profile) {
                pd.auto_checked.insert(id.clone());
            }
            let _ = self.recheck(profile, &id, cx);
        }
    }

    /// Libère une action incertaine après vérification sur GitHub : seulement si le journal a
    /// compté assez de relectures sans trace. Aucune commande.
    pub fn release(&mut self, profile: &str, intent_id: &str, cx: &mut Context<Self>) -> Result<(), LaneRefusal> {
        let now = crate::now_ms();
        let pd = self.profiles.get_mut(profile).ok_or(LaneRefusal::NoProfile)?;
        if pd.running.contains(intent_id) {
            return Err(LaneRefusal::Launched);
        }
        let journal = pd.journal()?;
        pd.running.insert(intent_id.to_string());
        let id = intent_id.to_string();
        let task = cx.background_executor().spawn(forge::keep(async move { journal.release_unverified(&id, now) }));
        let (profile, id) = (profile.to_string(), intent_id.to_string());
        cx.spawn(async move |this, cx| {
            let released = task.await;
            let _ = this.update(cx, |s, cx| {
                let Some(pd) = s.profiles.get_mut(&profile) else { return };
                pd.running.remove(&id);
                match released {
                    Ok(intent) => pd.desk.record(&intent),
                    Err(why) => {
                        if let Some(key) = pd.scope_key_of(&id) {
                            pd.notices.insert(key, why.text());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }
}

/// Une action incertaine peut être libérée : le journal a compté assez de relectures sans trace.
pub fn releasable(intent: &Intent) -> bool {
    matches!(intent.state, IntentState::Unknown { absent_reads, .. } if absent_reads >= RELEASE_AFTER_ABSENT_READS)
}
