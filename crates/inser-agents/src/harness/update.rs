//! La mise à jour du harness vue de la fenêtre, à la manière de Daiza (`docs/daiza/ui.md`,
//! « La mise à jour ») : la version se prépare en arrière-plan dans `inser-core` (catalogue du
//! canal, téléchargement, vérification, installée à côté), une pastille l'annonce au pied de la
//! barre latérale, et un appui redémarre le harness sur un écran de progression réel, de l'appui
//! jusqu'au nouveau harness. Au premier lancement, le même écran suit l'installation.
//!
//! Le modèle global ([`HarnessUpdateModel`]) tient l'état poussé par `inser-core`
//! (`harness_update_watch`), le canal choisi (gardé sous [`SETTINGS_KEY`]) et l'écran. Les textes
//! et la progression sont des fonctions pures, testées sans fenêtre.
//!
//! Harness simulé : rien ne se prépare ; `INSER_MOCK_HARNESS_UPDATE` = `ready` ou `downloading`
//! simule une version à installer (vérification visuelle de la pastille et de l'écran).

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription};
use serde_json::Value;

pub use crate::harness::core::{Applied, Channel, HarnessKind, Phase, ReleaseInfo, Rollback, UpdateStatus};
use crate::persist::Storage;
use crate::store::{AgentsStore, HarnessLink};

/// Les réglages de l'application gardés par la fenêtre : `{ "channel": "stable" | "latest",
/// "kind": "kernel" | "bash" }`, le canal des mises à jour du harness et d'inser, et le harness
/// à lancer. Chacun s'écrit sans effacer l'autre ([`store_setting`]).
pub const SETTINGS_KEY: &str = "inser.agents.harness";
/// Les notes d'une version que le panneau de la pastille liste, avant « et N autres ».
pub const NOTES_SHOWN: usize = 6;
/// Les étapes de l'écran : téléchargement, vérification, redémarrage, reconnexion.
pub const STEPS: usize = 4;
/// Combien de temps « Harness à jour » reste, puis son fondu.
pub const DONE_MS: u64 = 1800;
pub const LEAVE_MS: u64 = 300;
/// Le harness simulé fait comme si une version attendait (`ready`) ou se téléchargeait.
pub const MOCK_ENV: &str = "INSER_MOCK_HARNESS_UPDATE";

/// Le canal gardé ; illisible ou absent : Stable.
pub fn parse_channel(value: &Value) -> Channel {
    value.get("channel").cloned().and_then(|c| serde_json::from_value(c).ok()).unwrap_or_default()
}

/// Le canal choisi, lu du stockage.
pub fn stored_channel(storage: &Storage) -> Channel {
    parse_channel(&storage.get_json(SETTINGS_KEY))
}

/// Le harness gardé ; illisible ou absent : Kernel.
pub fn parse_kind(value: &Value) -> HarnessKind {
    value.get("kind").cloned().and_then(|k| serde_json::from_value(k).ok()).unwrap_or_default()
}

/// Le harness choisi, lu du stockage.
pub fn stored_kind(storage: &Storage) -> HarnessKind {
    parse_kind(&storage.get_json(SETTINGS_KEY))
}

/// Écrit un réglage de [`SETTINGS_KEY`] sans effacer les autres (un fichier illisible repart
/// de rien).
pub fn store_setting(storage: &Storage, name: &str, value: Value) -> Result<(), String> {
    let mut settings = match storage.get_json(SETTINGS_KEY) {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    settings.insert(name.to_owned(), value);
    storage.set_json(SETTINGS_KEY, &Value::Object(settings))
}

/// Le nom d'un canal, tel que l'interface le dit.
pub fn channel_name(channel: Channel) -> &'static str {
    match channel {
        Channel::Stable => "Stable",
        Channel::Latest => tr("Latest", "Dernière"),
    }
}

/// `received` sur `total`, en pour cent entiers (0 à 100).
pub fn percent(received: u64, total: u64) -> u64 {
    received.saturating_mul(100).checked_div(total).unwrap_or(0).min(100)
}

/// Ce que dit la pastille de la barre latérale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pill {
    pub label: String,
    /// À droite : la version, ou rien.
    pub detail: Option<String>,
    /// La version est prête : la pastille propose de redémarrer.
    pub ready: bool,
}

/// La pastille : une version prête, ou qui se prépare (téléchargement, vérification) ; rien
/// sinon (ni pour une recherche, ni pour un échec de fond : la page Application les dit).
pub fn pill(status: &UpdateStatus) -> Option<Pill> {
    let version = status.release.as_ref().map(|r| r.version.clone());
    match &status.phase {
        Phase::Downloading { received, total } => Some(Pill {
            label: tr_format!("Downloading… {}%", "Téléchargement… {} %", percent(*received, *total)),
            detail: None,
            ready: false,
        }),
        Phase::Verifying => Some(Pill { label: tr("Verifying…", "Vérification…").into(), detail: None, ready: false }),
        Phase::Ready => Some(Pill { label: tr("Harness update", "Mise à jour du harness").into(), detail: version, ready: true }),
        _ => None,
    }
}

/// Les notes que le panneau liste (six au plus), puis « et N autres » s'il en reste.
pub fn listed_notes(notes: &[String]) -> (&[String], Option<String>) {
    let shown = &notes[..notes.len().min(NOTES_SHOWN)];
    let more = notes.len() - shown.len();
    let rest = match more {
        0 => None,
        1 => Some(tr("and 1 other", "et 1 autre").to_owned()),
        n => Some(tr_format!("and {n} others", "et {n} autres")),
    };
    (shown, rest)
}

/// Ce que le panneau dit des agents qui tournent : ils seront arrêtés.
pub fn running_sentence(running: usize) -> Option<String> {
    match running {
        0 => None,
        1 => Some(tr("1 agent is running. It will stop.", "1 agent tourne : il sera arrêté.").into()),
        n => Some(tr_format!("{n} agents are running. They will stop.", "{n} agents tournent : ils seront arrêtés.")),
    }
}

/// Le bouton du panneau : une confirmation explicite quand des agents tournent.
pub fn restart_label(running: usize) -> String {
    match running {
        0 => tr("Restart to update", "Redémarrer pour mettre à jour").into(),
        1 => tr("Stop the agent and restart", "Arrêter l'agent et redémarrer").into(),
        n => tr_format!("Stop {n} agents and restart", "Arrêter les {n} agents et redémarrer"),
    }
}

/// La date de publication d'une version, localisée : « publiée le 5 décembre 2026 ».
pub fn published(at: &str) -> Option<String> {
    let date = at.get(..10)?;
    let mut parts = date.split('-').map(|p| p.parse::<u32>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let name = crate::zone::months_long().get(usize::try_from(month).ok()?.checked_sub(1)?)?;
    (1..=31).contains(&day).then(|| tr_format!("released on {name} {day}, {year}", "publiée le {day} {name} {year}"))
}

/// La version d'une build : `0.2.6+ccccccc` → `0.2.6`.
fn version_of(build: &str) -> &str {
    build.split('+').next().unwrap_or(build)
}

/// Le nom affiché devant une version : « Orcharness » pour l'épingle, sinon « Harness », juste
/// pour un paquet historique comme pour un autre paquet.
pub fn package_label(build: &str) -> &'static str {
    if build == inser_core::harness::KERNEL_BUILD { "Orcharness" } else { "Harness" }
}

/// Ce que la page Application dit du canal : une version installée plus récente que la dernière
/// du canal (elle reste, jamais rétrogradée), ou un paquet que le catalogue ne remplace pas.
pub fn channel_note(status: &UpdateStatus) -> Option<String> {
    if status.out_of_catalog {
        return Some(
            tr(
                "The active package is from outside the catalog. This channel will apply once you install a catalog release.",
                "Le paquet en service ne vient pas du catalogue : le canal servira quand une version du catalogue le remplacera.",
            )
            .into(),
        );
    }
    if let Some(stale) = &status.unconfirmed
        && stale.channel == status.channel
        && status.phase == Phase::Idle
    {
        return Some(inser_core::app_update::unconfirmed_sentence(stale));
    }
    let name = channel_name(status.channel);
    match (status.ahead, &status.installed, &status.latest) {
        (true, Some(installed), Some(latest)) => Some(tr_format!(
            "Your installed version ({}) is newer than the latest on the {name} channel ({}). It will stay installed until a newer {name} release is available.",
            "La version installée ({}) est plus récente que la dernière du canal {name} ({}) : elle reste en place, jamais rétrogradée, jusqu'à ce que {name} en propose une plus récente.",
            version_of(installed),
            version_of(latest)
        )),
        _ => None,
    }
}

/// Comment l'écran finit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Done,
    Failed { reason: String, tail: Option<String> },
}

/// L'écran de mise à jour, de l'appui jusqu'au nouveau harness.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    /// Son numéro : une tâche d'un écran fermé n'agit pas sur le suivant.
    pub id: u64,
    /// Première installation (aucun paquet) plutôt que mise à jour.
    pub first: bool,
    /// L'étape atteinte (1 à [`STEPS`]) ; jamais en arrière.
    pub step: usize,
    /// La barre, de 0 à 1 ; jamais en arrière.
    pub progress: f32,
    pub outcome: Outcome,
    /// Redémarrer dès que la version est prête (appui pendant le téléchargement).
    pub restart_wanted: bool,
    /// Le redémarrage est lancé.
    pub applying: bool,
    /// L'écran s'efface (fondu de fin).
    pub leaving: bool,
}

/// L'étape et sa part faite d'une phase de la préparation ; `None` : elle ne fait pas avancer
/// l'écran (rien en cours, échec).
pub fn step_of(phase: &Phase) -> Option<(usize, f32)> {
    match phase {
        Phase::Checking => Some((1, 0.0)),
        Phase::Downloading { received, total } => Some((1, percent(*received, *total) as f32 / 100.0)),
        Phase::Verifying => Some((2, 0.0)),
        Phase::Ready | Phase::Installing => Some((3, 0.0)),
        Phase::Idle | Phase::Failed { .. } => None,
    }
}

impl Screen {
    pub fn new(id: u64, first: bool, restart_wanted: bool) -> Self {
        Self { id, first, step: 1, progress: 0.0, outcome: Outcome::Running, restart_wanted, applying: false, leaving: false }
    }

    /// L'écran avance à `step` (part `fraction` faite) ; une étape passée ne revient pas.
    pub fn reach(&mut self, step: usize, fraction: f32) {
        let step = step.clamp(1, STEPS);
        self.step = self.step.max(step);
        let value = ((step - 1) as f32 + fraction.clamp(0.0, 1.0)) / STEPS as f32;
        self.progress = self.progress.max(value);
    }

    /// Le nom de l'étape en cours.
    pub fn step_label(&self) -> &'static str {
        match (self.step, self.first) {
            (1, _) => tr("Downloading", "Téléchargement"),
            (2, _) => tr("Verifying", "Vérification"),
            (3, true) => tr("Starting harness", "Démarrage du harness"),
            (3, false) => tr("Restarting harness", "Redémarrage du harness"),
            (_, true) => tr("Connecting", "Connexion"),
            (_, false) => tr("Reconnecting", "Reconnexion"),
        }
    }

    /// La ligne sous la barre : « Téléchargement · 1 sur 4 », ou « Terminé ».
    pub fn step_line(&self) -> String {
        match self.outcome {
            Outcome::Done => tr("Done", "Terminé").into(),
            _ => tr_format!("{} · {} of {STEPS}", "{} · {} sur {STEPS}", self.step_label(), self.step),
        }
    }

    /// La barre affichée : pleine une fois fini.
    pub fn bar(&self) -> f32 {
        if self.outcome == Outcome::Done { 1.0 } else { self.progress }
    }

    pub fn title(&self) -> &'static str {
        match (&self.outcome, self.first) {
            (Outcome::Running, true) => tr("Installing harness", "Installation du harness"),
            (Outcome::Running, false) => tr("Harness update", "Mise à jour du harness"),
            (Outcome::Done, true) => tr("Harness installed", "Harness installé"),
            (Outcome::Done, false) => tr("Harness up to date", "Harness à jour"),
            (Outcome::Failed { .. }, true) => tr("Installation failed", "L'installation a échoué"),
            (Outcome::Failed { .. }, false) => tr("Update failed", "La mise à jour a échoué"),
        }
    }

    /// La phrase sous le titre ; `release` : la version visée.
    pub fn sentence(&self, release: Option<&ReleaseInfo>) -> String {
        let version = release.map(|r| format!("{} {}", package_label(&r.build), r.version));
        match &self.outcome {
            Outcome::Running if self.first && release.is_some_and(|r| r.build == inser_core::harness::KERNEL_BUILD) => {
                let version = version.unwrap_or_default();
                tr_format!(
                    "Installing {version}. Inser checks the archive against the checksum included in this app.",
                    "Installation d’{version}. Inser vérifie l’empreinte de l’archive avec celle incluse dans l’application."
                )
            }
            Outcome::Running if self.first => match version {
                Some(v) => tr_format!("Downloading {v} from the signed catalog.", "{v} se télécharge depuis le catalogue signé."),
                None => tr("Downloading the harness package.", "Téléchargement du paquet du harness.").into(),
            },
            Outcome::Running => tr(
                "Restarting will stop active turns. Your sessions will stay on disk.",
                "Les tours en cours s'arrêtent au redémarrage ; tes sessions restent sur le disque.",
            )
            .into(),
            Outcome::Done if self.first => tr(
                "Choose an engine to start your first session.",
                "Choisis un moteur pour démarrer ta première session.",
            ).into(),
            Outcome::Done => match version {
                Some(v) => tr_format!("{v} is running. Your sessions are where you left them.", "{v} tourne. Tes sessions sont là où tu les as laissées."),
                None => tr("Your sessions are where you left them.", "Tes sessions sont là où tu les as laissées.").into(),
            },
            Outcome::Failed { reason, .. } => inser_core::harness::message(reason).to_owned(),
        }
    }

    /// « Continuer en arrière-plan » tant que le téléchargement tourne.
    pub fn can_background(&self) -> bool {
        self.outcome == Outcome::Running && self.step == 1 && !self.applying
    }
}

/// La phrase d'un retour au paquet précédent.
pub fn rollback_sentence(rollback: &Rollback) -> String {
    tr_format!(
        "{} {} failed to start. Inser switched back to {}. Your sessions are still on disk.",
        "{} {} n'a pas démarré. Inser est revenu à {}. Tes sessions restent sur le disque.",
        package_label(&rollback.failed), rollback.failed, rollback.restored
    )
}

/// L'état « aucun harness » : titre, phrase, action principale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// Le catalogue est injoignable : « Réessayer ».
    Unreachable,
    /// Le canal Stable n'a aucune version pour cette machine : « Passer au canal Dernière ».
    NoStable,
    /// Le canal Dernière non plus : « Réessayer ».
    NoRelease,
}

impl Missing {
    pub fn of(link: &HarnessLink, channel: Channel) -> Option<Self> {
        if !link.missing_package() {
            return None;
        }
        Some(match (link.no_release(), channel) {
            (false, _) => Missing::Unreachable,
            (true, Channel::Stable) => Missing::NoStable,
            (true, Channel::Latest) => Missing::NoRelease,
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Missing::Unreachable => tr("No harness installed", "Aucun harness installé"),
            Missing::NoStable => tr("No stable release for this machine", "Aucune version stable pour cette machine"),
            Missing::NoRelease => tr("No release for this machine", "Aucune version pour cette machine"),
        }
    }

    pub fn sentence(self) -> String {
        let target = crate::harness::core::TARGET;
        match self {
            Missing::Unreachable => {
                tr(
                    "Check your connection and try again, or install a verified archive manually.",
                    "Vérifie ta connexion et réessaie, ou installe une archive vérifiée à la main.",
                ).into()
            }
            Missing::NoStable => tr_format!("No package for {target} on Stable. Try Latest or choose an official archive for your computer.", "Aucun paquet pour {target} sur Stable. Essaie Dernière ou choisis une archive officielle pour ta machine."
            ),
            Missing::NoRelease => tr_format!(
                "The catalog has no package for {target}. Choose a compatible .tar.gz archive.",
                "Le catalogue ne propose aucun paquet pour {target}. Choisis une archive .tar.gz compatible."
            ),
        }
    }

    pub fn action(self) -> &'static str {
        match self {
            Missing::NoStable => tr("Switch to Latest", "Passer au canal Dernière"),
            Missing::Unreachable | Missing::NoRelease => tr("Retry", "Réessayer"),
        }
    }
}

/// Le modèle global de la mise à jour du harness.
pub struct HarnessUpdateModel {
    /// L'état poussé par `inser-core` ; `None` sous le harness simulé (sans simulation).
    pub status: Option<UpdateStatus>,
    /// Le canal choisi (Réglages › Application).
    pub channel: Channel,
    pub screen: Option<Screen>,
    next_screen: u64,
    /// La première installation continue en arrière-plan : son écran ne revient pas tout seul.
    first_in_background: bool,
    /// Harness simulé avec `INSER_MOCK_HARNESS_UPDATE` : redémarrage simulé.
    mock: bool,
    _observe: Subscription,
}

struct UpdateGlobal(Entity<HarnessUpdateModel>);

impl Global for UpdateGlobal {}

impl HarnessUpdateModel {
    /// Le modèle global, créé à la première demande : il pose le canal et suit l'état d'`inser-core`.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<UpdateGlobal>() {
            return g.0.clone();
        }
        let channel = stored_channel(&crate::persist::storage(cx));
        let core = (!crate::harness::wants_mock(cx)).then(|| inser_ui::core::CoreHandle::get(cx));
        let mock = core.is_none().then(|| std::env::var(MOCK_ENV).ok()).flatten();
        let store = AgentsStore::global(cx);
        let entity = cx.new(|cx| {
            let observe = cx.observe(&store, |this: &mut Self, store, cx| this.on_link(&store.read(cx).link.clone(), cx));
            Self {
                status: None,
                channel,
                screen: None,
                next_screen: 0,
                first_in_background: false,
                mock: mock.is_some(),
                _observe: observe,
            }
        });
        cx.set_global(UpdateGlobal(entity.clone()));
        if let Some(core) = core {
            crate::harness::core::set_harness_channel(&core, channel);
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<UpdateStatus>();
            crate::harness::core::watch_harness_update(&core, move |status| {
                let _ = tx.unbounded_send(status);
            });
            let weak = entity.downgrade();
            cx.spawn(async move |cx| {
                while let Some(status) = rx.next().await {
                    if weak.update(cx, |m, cx| m.on_status(status, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        } else if let Some(seed) = mock {
            entity.update(cx, |m, cx| m.simulate(&seed, cx));
        }
        entity
    }

    /// L'état de la préparation (sans écran) : la pastille et la page Application.
    pub fn status_of(cx: &mut App) -> Option<UpdateStatus> {
        Self::global(cx).read(cx).status.clone()
    }

    fn new_screen(&mut self, first: bool, restart_wanted: bool) -> Screen {
        self.next_screen += 1;
        let mut screen = Screen::new(self.next_screen, first, restart_wanted);
        if let Some((step, fraction)) = self.status.as_ref().and_then(|s| step_of(&s.phase)) {
            screen.reach(step, fraction);
        }
        screen
    }

    fn screen_mut(&mut self, id: u64) -> Option<&mut Screen> {
        self.screen.as_mut().filter(|s| s.id == id)
    }

    fn on_status(&mut self, status: UpdateStatus, cx: &mut Context<Self>) {
        let preparing = matches!(status.phase, Phase::Downloading { .. } | Phase::Verifying | Phase::Installing);
        if !status.first_install || !preparing {
            self.first_in_background = false;
        }
        // Dev a pris la place : un redémarrage du catalogue demandé et pas encore appliqué ne vaut plus.
        if status.out_of_catalog && self.screen.as_ref().is_some_and(|s| !s.first && !s.applying && s.outcome == Outcome::Running) {
            self.screen = None;
        }
        self.status = Some(status.clone());
        // Première installation : l'écran remplace « Aucun harness installé » dès le téléchargement.
        if status.first_install && preparing && self.screen.is_none() && !self.first_in_background {
            self.screen = Some(self.new_screen(true, false));
        }
        let mut apply = false;
        if let Some(screen) = self.screen.as_mut().filter(|s| s.outcome == Outcome::Running) {
            if let Some((step, fraction)) = step_of(&status.phase) {
                screen.reach(step, fraction);
            }
            match &status.phase {
                Phase::Ready => apply = screen.restart_wanted && !screen.applying,
                // Le daemon de la première installation répond : reste l'abonnement.
                Phase::Idle if screen.first && screen.step >= 3 => screen.reach(4, 0.0),
                Phase::Failed { reason } if !screen.applying && !screen.first => {
                    screen.outcome = Outcome::Failed { reason: reason.clone(), tail: None };
                }
                _ => {}
            }
        }
        if apply {
            self.apply(cx);
        }
        cx.notify();
    }

    /// Le lien du store : il finit l'écran d'une première installation.
    fn on_link(&mut self, link: &HarnessLink, cx: &mut Context<Self>) {
        let Some(screen) = self.screen.as_ref().filter(|s| s.first && s.outcome == Outcome::Running && !s.applying) else {
            return;
        };
        let id = screen.id;
        match link {
            HarnessLink::Ready => self.finish(id, cx),
            // Aucun paquet (catalogue injoignable…) : l'état « aucun harness » prend la place.
            _ if link.missing_package() => {
                self.screen = None;
                cx.notify();
            }
            HarnessLink::Lost { reason, .. } => self.fail(id, reason.clone(), None, cx),
            HarnessLink::Connecting { .. } => {}
        }
    }

    /// Fini : « Harness à jour », puis l'écran s'efface.
    fn finish(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(screen) = self.screen_mut(id) else { return };
        screen.outcome = Outcome::Done;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(DONE_MS)).await;
            let _ = this.update(cx, |m, cx| {
                if let Some(s) = m.screen_mut(id) {
                    s.leaving = true;
                    cx.notify();
                }
            });
            cx.background_executor().timer(Duration::from_millis(LEAVE_MS)).await;
            let _ = this.update(cx, |m, cx| {
                if m.screen.as_ref().is_some_and(|s| s.id == id) {
                    m.screen = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// L'échec : la raison, et la fin du journal du daemon (lue du diagnostic si elle manque).
    fn fail(&mut self, id: u64, reason: String, tail: Option<String>, cx: &mut Context<Self>) {
        let Some(screen) = self.screen_mut(id) else { return };
        let missing = tail.is_none();
        screen.outcome = Outcome::Failed { reason: reason.clone(), tail };
        cx.notify();
        if !missing || self.mock {
            return;
        }
        let diagnose = crate::harness::harness_client(cx).diagnose();
        cx.spawn(async move |this, cx| {
            let Ok(diagnosis) = diagnose.await else { return };
            let excerpt = crate::diagnostic::failed_excerpt(&diagnosis.steps).and_then(|s| s.excerpt.clone());
            let _ = this.update(cx, |m, cx| {
                if let Some(Screen { outcome: Outcome::Failed { reason: shown, tail }, .. }) = m.screen_mut(id) {
                    *tail = excerpt.filter(|e| e.trim() != shown.trim());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Redémarre le harness sur la version prête, puis réabonne la fenêtre (« Reconnexion »).
    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(screen) = self.screen.as_mut().filter(|s| !s.applying) else { return };
        screen.applying = true;
        screen.reach(3, 0.0);
        let id = screen.id;
        if self.mock {
            self.apply_simulated(id, cx);
            return;
        }
        let store = AgentsStore::global(cx);
        let apply = store.update(cx, |s, cx| s.apply_harness_update(cx));
        cx.spawn(async move |this, cx| {
            let applied = apply.await;
            // Le nouveau, le précédent revenu, ou plus rien : la fenêtre se réabonne.
            let _ = this.update(cx, |m, cx| {
                if let Some(s) = m.screen_mut(id) {
                    s.reach(4, 0.0);
                    cx.notify();
                }
            });
            let connect = cx.update(|cx| store.update(cx, |s, cx| s.connect(cx)));
            connect.await;
            let _ = this.update(cx, |m, cx| {
                let link = AgentsStore::global(cx).read(cx).link.clone();
                let lost = match &link {
                    HarnessLink::Lost { reason, .. } => Some(reason.clone()),
                    _ => None,
                };
                match applied {
                    Ok(Applied::Updated { .. }) if link == HarnessLink::Ready => m.finish(id, cx),
                    Ok(Applied::Updated { build }) => {
                        let reason = lost.unwrap_or_else(|| tr_format!(
                            "The harness {build} started, but this window could not connect to it.",
                            "Le harness {build} a démarré, mais la fenêtre ne l'a pas rejoint."
                        ));
                        m.fail(id, reason, None, cx);
                    }
                    Ok(Applied::RolledBack(rollback)) => {
                        let tail = match &rollback.tail {
                            Some(tail) => format!("{}\n\n{tail}", rollback.reason),
                            None => rollback.reason.clone(),
                        };
                        m.fail(id, rollback_sentence(&rollback), Some(tail), cx);
                    }
                    Ok(Applied::Failed { reason, tail }) => m.fail(id, reason, tail, cx),
                    Err(reason) => m.fail(id, reason, None, cx),
                }
            });
        })
        .detach();
    }

    /// « Redémarrer pour mettre à jour » (panneau de la pastille, page Application) : l'écran
    /// s'ouvre ; une version prête redémarre tout de suite, une version qui se télécharge à la
    /// fin de son téléchargement.
    pub fn start(cx: &mut App) {
        let model = Self::global(cx);
        model.update(cx, |m, cx| {
            if m.screen.as_ref().is_some_and(|s| s.outcome == Outcome::Running) {
                return;
            }
            let ready = m.status.as_ref().is_some_and(|s| s.phase == Phase::Ready);
            m.screen = Some(m.new_screen(false, true));
            if ready {
                m.apply(cx);
            }
            cx.notify();
        });
    }

    /// « Continuer en arrière-plan » : l'écran part, le téléchargement continue (et la pastille
    /// le suit). Pas de redémarrage à sa fin : la pastille le proposera.
    pub fn background(cx: &mut App) {
        Self::global(cx).update(cx, |m, cx| {
            if m.screen.as_ref().is_some_and(|s| s.first) {
                m.first_in_background = true;
            }
            m.screen = None;
            cx.notify();
        });
    }

    /// « Fermer », après un échec.
    pub fn close(cx: &mut App) {
        Self::global(cx).update(cx, |m, cx| {
            m.screen = None;
            cx.notify();
        });
    }

    /// « Réessayer », après un échec : la première installation se relance (nouvel abonnement) ;
    /// une mise à jour relit le catalogue (même une version qui n'a pas démarré), puis redémarre.
    pub fn retry(cx: &mut App) {
        let model = Self::global(cx);
        let first = model.read(cx).screen.as_ref().is_some_and(|s| s.first);
        let id = model.update(cx, |m, cx| {
            let screen = m.new_screen(first, !first);
            let id = screen.id;
            m.screen = Some(screen);
            cx.notify();
            id
        });
        if first {
            AgentsStore::global(cx).update(cx, |s, cx| s.connect(cx)).detach();
            return;
        }
        if model.read(cx).mock {
            model.update(cx, |m, cx| m.apply(cx));
            return;
        }
        let check = crate::harness::core::check_harness_update(&inser_ui::core::CoreHandle::get(cx));
        cx.spawn(async move |cx| {
            let checked = check.await;
            cx.update(|cx| {
                model.update(cx, |m, cx| match checked {
                    Ok(crate::harness::core::HarnessUpdate::Pending { .. }) => m.apply(cx),
                    Ok(_) => m.fail(
                        id,
                        tr("The catalog no longer offers a newer version.", "Le catalogue ne propose plus de version plus récente.").into(),
                        Some(String::new()),
                        cx,
                    ),
                    Err(reason) => m.fail(id, reason, Some(String::new()), cx),
                })
            });
        })
        .detach();
    }

    /// Change de canal, pour le harness et pour inser (un seul réglage) : gardé, posé dans
    /// `inser-core`. Un harness qui tourne relit le catalogue du nouveau canal en arrière-plan
    /// (`inser-core`), inser aussi ([`crate::app_update::AppUpdateModel::set_channel`]) ; sans
    /// paquet installé (« Aucun harness installé »), la connexion repart comme avec « Réessayer »,
    /// donc l'installation depuis le nouveau canal.
    pub fn set_channel(channel: Channel, cx: &mut App) {
        let storage = crate::persist::storage(cx);
        let _ = store_setting(&storage, "channel", serde_json::json!(channel));
        crate::app_update::AppUpdateModel::set_channel(channel, cx);
        let model = Self::global(cx);
        let changed = model.update(cx, |m, cx| {
            let changed = m.channel != channel;
            m.channel = channel;
            cx.notify();
            changed
        });
        if let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())
            && !crate::harness::wants_mock(cx)
        {
            crate::harness::core::set_harness_channel(&core, channel);
        }
        if changed && AgentsStore::global(cx).read(cx).link.missing_package() {
            crate::harness::diagnostic::HarnessDiagnosticModel::retry(cx);
        }
    }

    // ---------- harness simulé ----------

    fn simulated_release() -> ReleaseInfo {
        ReleaseInfo {
            version: "0.3.0".into(),
            build: "0.3.0+4f2c9a1".into(),
            notes: [
                tr("Stable and Latest channels in Settings › Application", "Canaux Stable et Dernière dans Réglages › Application"),
                tr("Updates are prepared in the background", "La mise à jour se prépare en arrière-plan"),
                tr("Revert to the previous package if the new one fails to start", "Retour au paquet précédent si le nouveau ne démarre pas"),
                tr("Live download progress", "Progression réelle du téléchargement"),
                tr("The first launch installs the harness automatically", "Le premier lancement installe le harness tout seul"),
                tr("Release notes in the signed catalog", "Notes de version dans le catalogue signé"),
                tr("Fixes session resume after a shutdown", "Corrige la reprise d'une session après un arrêt"),
                tr("Clearer daemon log", "Journal du daemon plus lisible"),
            ]
            .map(String::from)
            .to_vec(),
            published_at: Some("2026-12-05T10:00:00Z".into()),
        }
    }

    fn simulate(&mut self, seed: &str, cx: &mut Context<Self>) {
        let release = Self::simulated_release();
        let mut status = UpdateStatus {
            channel: self.channel,
            installed: Some("0.2.9+a1b2c3d".into()),
            latest: Some(release.build.clone()),
            release: Some(release),
            ..UpdateStatus::default()
        };
        if seed != "downloading" {
            status.phase = Phase::Ready;
            self.status = Some(status);
            return;
        }
        const TOTAL: u64 = 18_400_000;
        status.phase = Phase::Downloading { received: 0, total: TOTAL };
        self.status = Some(status);
        cx.spawn(async move |this, cx| {
            let mut received = 0;
            while received < TOTAL {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                received = (received + 900_000).min(TOTAL);
                let more = this.update(cx, |m, cx| {
                    let mut next = m.status.clone().unwrap_or_default();
                    next.phase = Phase::Downloading { received, total: TOTAL };
                    m.on_status(next, cx);
                });
                if more.is_err() {
                    return;
                }
            }
            for phase in [Phase::Verifying, Phase::Ready] {
                cx.background_executor().timer(Duration::from_millis(900)).await;
                let _ = this.update(cx, |m, cx| {
                    let mut next = m.status.clone().unwrap_or_default();
                    next.phase = phase.clone();
                    m.on_status(next, cx);
                });
            }
        })
        .detach();
    }

    fn apply_simulated(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(status) = self.status.as_mut() {
            status.phase = Phase::Installing;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            let _ = this.update(cx, |m, cx| {
                if let Some(s) = m.screen_mut(id) {
                    s.reach(4, 0.0);
                }
                cx.notify();
            });
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let _ = this.update(cx, |m, cx| {
                if let Some(status) = m.status.as_mut() {
                    status.installed = status.release.as_ref().map(|r| r.build.clone());
                    status.phase = Phase::Idle;
                }
                m.finish(id, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    /// Dev prend la place pendant qu'un redémarrage du catalogue attend son téléchargement :
    /// l'écran s'en va, rien ne reste bloqué.
    #[gpui_kit::test]
    fn dev_ferme_l_ecran_d_une_mise_a_jour_pas_encore_appliquee(cx: &mut gpui_kit::TestAppContext) {
        use super::*;
        cx.update(|cx| {
            crate::persist::set_storage(cx, crate::persist::Storage::memory());
            HarnessUpdateModel::global(cx).update(cx, |m, cx| {
                m.on_status(UpdateStatus { phase: Phase::Downloading { received: 1, total: 4 }, ..UpdateStatus::default() }, cx);
                m.screen = Some(m.new_screen(false, true));
                m.on_status(UpdateStatus { out_of_catalog: true, installed: Some("0.0.2+a161c85".into()), ..UpdateStatus::default() }, cx);
                assert!(m.screen.is_none());
            });
        });
    }

    use super::*;

    fn ready(notes: usize) -> UpdateStatus {
        UpdateStatus {
            phase: Phase::Ready,
            release: Some(ReleaseInfo {
                version: "0.2.5".into(),
                build: "0.2.5+abcdef0".into(),
                notes: (1..=notes).map(|i| format!("note {i}")).collect(),
                published_at: None,
            }),
            ..UpdateStatus::default()
        }
    }

    #[test]
    fn le_canal_non_confirme_attend_la_propagation() {
        let stale = inser_core::app_update::Unconfirmed { channel: Channel::Stable, reason: "HTTP 429".into() };
        let row = UpdateStatus { unconfirmed: Some(stale), channel: Channel::Stable, ..UpdateStatus::default() };
        assert!(channel_note(&row).unwrap().contains("HTTP 429"));
        assert!(pill(&row).is_none());
        assert_eq!(channel_note(&UpdateStatus { channel: Channel::Latest, ..row }), None);
    }

    #[test]
    fn le_canal_garde_se_relit_stable_par_defaut() {
        assert_eq!(parse_channel(&serde_json::json!({ "channel": "latest" })), Channel::Latest);
        assert_eq!(parse_channel(&serde_json::json!({ "channel": "stable" })), Channel::Stable);
        assert_eq!(parse_channel(&serde_json::json!({ "channel": "nocturne" })), Channel::Stable);
        assert_eq!(parse_channel(&Value::Null), Channel::Stable);
        let storage = Storage::memory();
        assert_eq!(stored_channel(&storage), Channel::Stable);
        storage.set_json(SETTINGS_KEY, &serde_json::json!({ "channel": Channel::Latest })).unwrap();
        assert_eq!(stored_channel(&storage), Channel::Latest);
        assert_eq!((channel_name(Channel::Stable), channel_name(Channel::Latest)), ("Stable", "Latest"));
    }

    #[test]
    fn le_harness_choisi_se_garde_a_cote_du_canal_et_se_relit_kernel_par_defaut() {
        assert_eq!(parse_kind(&serde_json::json!({ "kind": "bash" })), HarnessKind::Bash);
        assert_eq!(parse_kind(&serde_json::json!({ "kind": "kernel" })), HarnessKind::Kernel);
        assert_eq!(parse_kind(&serde_json::json!({ "kind": "python" })), HarnessKind::Kernel);
        assert_eq!(parse_kind(&serde_json::json!({ "channel": "latest" })), HarnessKind::Kernel);
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::dir(dir.path().join("agents"));
        assert_eq!(stored_kind(&storage), HarnessKind::Kernel);
        store_setting(&storage, "channel", serde_json::json!(Channel::Latest)).unwrap();
        store_setting(&storage, "kind", serde_json::json!(HarnessKind::Bash)).unwrap();
        // Relu du fichier : chacun a gardé l'autre.
        let file = dir.path().join("agents/inser.agents.harness.json");
        let written: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(written, serde_json::json!({ "channel": "latest", "kind": "bash" }));
        let again = Storage::dir(dir.path().join("agents"));
        assert_eq!((stored_channel(&again), stored_kind(&again)), (Channel::Latest, HarnessKind::Bash));
        store_setting(&again, "channel", serde_json::json!(Channel::Stable)).unwrap();
        assert_eq!((stored_channel(&again), stored_kind(&again)), (Channel::Stable, HarnessKind::Bash));
        // Un fichier illisible n'empêche pas d'écrire le choix.
        std::fs::write(&file, "{").unwrap();
        assert_eq!(stored_kind(&again), HarnessKind::Kernel);
        store_setting(&again, "kind", serde_json::json!(HarnessKind::Bash)).unwrap();
        assert_eq!(stored_kind(&again), HarnessKind::Bash);
    }

    #[test]
    fn la_page_dit_qu_une_version_plus_recente_que_le_canal_reste() {
        let ahead = UpdateStatus {
            channel: Channel::Stable,
            installed: Some("0.2.6+ccccccc".into()),
            latest: Some("0.2.5+bbbbbbb".into()),
            ahead: true,
            ..UpdateStatus::default()
        };
        assert_eq!(
            channel_note(&ahead).as_deref(),
            Some("Your installed version (0.2.6) is newer than the latest on the Stable channel (0.2.5). It will stay installed until a newer Stable release is available.")
        );
        assert_eq!(channel_note(&UpdateStatus { ahead: false, ..ahead.clone() }), None);
        assert!(channel_note(&UpdateStatus { out_of_catalog: true, ..ahead }).is_some_and(|n| n.contains("from outside the catalog")));
    }

    #[test]
    fn la_pastille_annonce_la_version_ou_le_telechargement() {
        assert_eq!(
            pill(&ready(0)),
            Some(Pill { label: "Harness update".into(), detail: Some("0.2.5".into()), ready: true })
        );
        let downloading = UpdateStatus { phase: Phase::Downloading { received: 42, total: 100 }, ..ready(0) };
        assert_eq!(pill(&downloading).map(|p| p.label), Some("Downloading… 42%".into()));
        assert_eq!(pill(&UpdateStatus { phase: Phase::Verifying, ..ready(0) }).map(|p| p.label), Some("Verifying…".into()));
        // Ni une recherche, ni un échec de fond, ni rien à faire.
        for phase in [Phase::Idle, Phase::Checking, Phase::Installing, Phase::Failed { reason: "hors ligne".into() }] {
            assert_eq!(pill(&UpdateStatus { phase, ..ready(0) }), None);
        }
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(5, 0), 0);
        assert_eq!(percent(200, 100), 100);
    }

    #[test]
    fn le_panneau_liste_six_notes_puis_le_reste() {
        let notes: Vec<String> = (1..=9).map(|i| format!("note {i}")).collect();
        let (shown, rest) = listed_notes(&notes);
        assert_eq!(shown.len(), 6);
        assert_eq!(rest.as_deref(), Some("and 3 others"));
        assert_eq!(listed_notes(&notes[..7]).1.as_deref(), Some("and 1 other"));
        assert_eq!(listed_notes(&notes[..6]).1, None);
        assert!(listed_notes(&[]).0.is_empty());
        assert_eq!(published("2026-12-05T10:00:00Z").as_deref(), Some("released on December 5, 2026"));
        assert_eq!(published("hier"), None);
    }

    #[test]
    fn des_agents_qui_tournent_rendent_le_bouton_explicite() {
        assert_eq!(running_sentence(0), None);
        assert_eq!(running_sentence(1).as_deref(), Some("1 agent is running. It will stop."));
        assert_eq!(running_sentence(3).as_deref(), Some("3 agents are running. They will stop."));
        assert_eq!(restart_label(0), "Restart to update");
        assert_eq!(restart_label(1), "Stop the agent and restart");
        assert_eq!(restart_label(2), "Stop 2 agents and restart");
    }

    #[test]
    fn l_ecran_avance_par_etapes_reelles_sans_reculer() {
        let mut screen = Screen::new(1, false, true);
        assert_eq!((screen.title(), screen.step_line()), ("Harness update", "Downloading · 1 of 4".into()));
        assert!(screen.can_background());
        let (step, part) = step_of(&Phase::Downloading { received: 50, total: 100 }).unwrap();
        screen.reach(step, part);
        assert!((screen.bar() - 0.125).abs() < 1e-6);
        screen.reach(2, 0.0);
        assert_eq!(screen.step_line(), "Verifying · 2 of 4");
        assert!(!screen.can_background());
        // Une phase plus ancienne (lecture du catalogue) ne fait pas reculer l'écran.
        screen.reach(1, 0.9);
        assert_eq!((screen.step, screen.bar()), (2, 0.25));
        screen.reach(3, 0.0);
        assert_eq!(screen.step_line(), "Restarting harness · 3 of 4");
        screen.reach(4, 0.0);
        assert_eq!(screen.step_line(), "Reconnecting · 4 of 4");
        screen.outcome = Outcome::Done;
        assert_eq!((screen.title(), screen.step_line(), screen.bar()), ("Harness up to date", "Done".into(), 1.0));
        assert!(screen.sentence(ready(0).release.as_ref()).starts_with("Harness 0.2.5 is running."));
        assert_eq!(step_of(&Phase::Idle), None);
        assert_eq!(step_of(&Phase::Failed { reason: "x".into() }), None);
    }

    #[test]
    fn la_premiere_installation_et_l_echec_ont_leurs_mots() {
        let mut first = Screen::new(2, true, false);
        assert_eq!(first.title(), "Installing harness");
        assert_eq!(first.sentence(ready(0).release.as_ref()), "Downloading Harness 0.2.5 from the signed catalog.");
        first.reach(3, 0.0);
        assert_eq!(first.step_line(), "Starting harness · 3 of 4");
        first.reach(4, 0.0);
        assert_eq!(first.step_line(), "Connecting · 4 of 4");
        first.outcome = Outcome::Done;
        assert_eq!(first.title(), "Harness installed");
        assert_eq!(first.sentence(None), "Choose an engine to start your first session.");
        let mut failed = Screen::new(3, false, true);
        let rollback = Rollback {
            failed: "0.2.5+bbbbbbb".into(),
            restored: "0.2.4+aaaaaaa".into(),
            reason: "termorcharnessd s'est arrêté au démarrage".into(),
            tail: None,
        };
        failed.outcome = Outcome::Failed { reason: rollback_sentence(&rollback), tail: None };
        assert_eq!(failed.title(), "Update failed");
        assert_eq!(
            failed.sentence(None),
            "Harness 0.2.5+bbbbbbb failed to start. Inser switched back to 0.2.4+aaaaaaa. Your sessions are still on disk."
        );
    }

    #[test]
    fn la_premiere_installation_de_kernel_explique_le_controle_de_l_archive() {
        let mut release = ready(0).release.unwrap();
        release.build = inser_core::harness::KERNEL_BUILD.into();
        release.version = release.build.split('+').next().unwrap().into();
        let mut screen = Screen::new(1, true, false);
        assert_eq!(package_label(&release.build), "Orcharness");
        assert_eq!(package_label("0.2.23+aaaaaaa"), "Harness");
        let text = screen.sentence(Some(&release));
        assert!(text.contains("Orcharness") && text.contains("checksum"));
        assert!(!text.contains("signed catalog"));
        screen.outcome = Outcome::Done;
        assert_eq!(screen.sentence(Some(&release)), screen.sentence(None));
    }

    #[test]
    fn sans_harness_le_catalogue_injoignable_ou_le_canal_vide_se_distinguent() {
        let lost = |reason: &str| HarnessLink::Lost { reason: reason.into(), attempts: Some(1) };
        let unreachable = lost(crate::harness::core::NO_PACKAGE);
        let empty = lost(crate::harness::core::NO_RELEASE);
        assert_eq!(Missing::of(&unreachable, Channel::Stable), Some(Missing::Unreachable));
        assert_eq!(Missing::of(&empty, Channel::Stable), Some(Missing::NoStable));
        assert_eq!(Missing::of(&empty, Channel::Latest), Some(Missing::NoRelease));
        assert_eq!(Missing::of(&lost("termorcharness s'est arrêté"), Channel::Stable), None);
        assert_eq!(Missing::of(&HarnessLink::Ready, Channel::Stable), None);
        assert_eq!(Missing::Unreachable.action(), "Retry");
        assert_eq!(Missing::NoStable.title(), "No stable release for this machine");
        assert_eq!(Missing::NoStable.action(), "Switch to Latest");
        assert!(Missing::NoStable.sentence().contains(crate::harness::core::TARGET));
    }
}
