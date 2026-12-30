//! La mise à jour d'inser lui-même vue de la fenêtre, sur le modèle de celle du harness
//! ([`crate::harness::update`]) : la version se prépare en arrière-plan dans `inser-core`
//! (`app_update` : catalogue du canal, téléchargement, vérification, bundle prêt), une pastille
//! l'annonce au pied de la barre latérale (au-dessus de celle du harness), et « Redémarrer inser »
//! lance le remplacement détaché puis ferme inser, qui revient dans sa nouvelle version.
//!
//! Le modèle global ([`AppUpdateModel`]) tient l'état poussé par `inser-core`
//! (`app_update_watch`), la recherche demandée et l'écran bref « Redémarrage d'inser… ». Le canal
//! est celui du harness (un seul réglage, gardé sous [`crate::harness::update::SETTINGS_KEY`]) :
//! [`crate::harness::update::HarnessUpdateModel::set_channel`] le pose des deux côtés. Les textes
//! sont des fonctions pures, testées sans fenêtre.
//!
//! Build de développement (`make dev`) : ses sources se mettent à jour par git. La même pastille
//! annonce les commits de l'upstream à récupérer (« Mise à jour d'inser · N commits »), son
//! panneau en liste les sujets, et « Mettre à jour (git pull) » lance `git pull --ff-only` ;
//! inser ne se ferme pas, `make dev` (watchexec) le recompile et le relance.
//!
//! Simulation : `INSER_MOCK_APP_UPDATE` = `ready` ou `downloading` fait comme si une version
//! d'inser attendait ou se téléchargeait, `rollback` comme si la dernière n'avait pas démarré,
//! `git` comme si des commits attendaient sur l'upstream, `empty` comme si le canal choisi ne
//! proposait encore aucune version d'inser pour cette machine (la recherche manuelle simulée le
//! redit), `unconfirmed` comme si le dernier catalogue venait du CDN faute de réponse de l'API
//! GitHub (DEV-INS-5, la recherche simulée le redit en avertissement) — vérification visuelle ; le
//! redémarrage et le `git pull` simulés ne ferment pas inser, et rien n'est lu ni installé.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};

use crate::harness::AuditNoteEvent;
pub use inser_core::app_update::{AppCheck, AppUpdateStatus, BUILD, Provenance, SourceUpdate, commits, pulled_sentence, rollback_sentence};
use inser_core::Core;

pub use crate::harness::update::{Channel, Phase, Pill, ReleaseInfo, Rollback, channel_name, percent};

/// La simulation : une version d'inser prête (`ready`) ou qui se télécharge (`downloading`).
pub const MOCK_ENV: &str = "INSER_MOCK_APP_UPDATE";
/// Combien de temps « Redémarrage d'inser… » reste avant la fermeture.
pub const QUIT_AFTER_MS: u64 = 700;
/// Simulation : la durée d'une recherche manuelle simulée (« Recherche d'une mise à jour… »).
pub const MOCK_CHECK_MS: u64 = 900;

/// La pastille de la barre latérale : une version d'inser prête, ou qui se prépare. Build de
/// développement : des commits à récupérer, le `git pull` qui tourne, puis son succès (jusqu'à
/// la relance d'inser).
pub fn pill(status: &AppUpdateStatus) -> Option<Pill> {
    if let Some(sources) = &status.sources {
        return match &status.phase {
            Phase::Ready => Some(Pill { label: tr_format!("Update Inser · {}", "Mise à jour d'Inser · {}", commits(sources.behind)), detail: None, ready: true }),
            Phase::Installing => Some(Pill { label: "git pull…".into(), detail: None, ready: false }),
            Phase::Idle => sources.pulled.as_ref().map(|sha| Pill {
                label: tr("Inser sources are up to date", "Sources d'Inser à jour").into(),
                detail: Some(sha.clone()),
                ready: false,
            }),
            _ => None,
        };
    }
    let version = status.release.as_ref().map(|r| r.version.clone());
    match &status.phase {
        Phase::Downloading { received, total } => Some(Pill {
            label: tr_format!("Downloading Inser… {}%", "Téléchargement d'Inser… {} %", percent(*received, *total)),
            detail: None,
            ready: false,
        }),
        Phase::Verifying => Some(Pill { label: tr("Verifying Inser…", "Vérification d'Inser…").into(), detail: None, ready: false }),
        Phase::Ready => Some(Pill { label: tr("Update Inser", "Mise à jour d'Inser").into(), detail: version, ready: true }),
        _ => None,
    }
}

/// La provenance d'inser, en clair (Réglages › Application).
pub fn provenance_text(provenance: Provenance) -> &'static str {
    match provenance {
        Provenance::Bundle => tr("macOS app with signed catalog updates", "Application macOS avec mises à jour par catalogue signé"),
        Provenance::LocalBundle => tr("Local development build", "Version de développement locale"),
        Provenance::Development => tr("Development build", "Build de développement"),
        Provenance::Unsupported => tr("Automatic updates unavailable on this platform", "Mise à jour automatique indisponible sur cette plateforme"),
    }
}

/// Le ton d'une ligne d'état.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Warning,
    Error,
}

/// Ce que la page Application dit de la mise à jour d'inser : `(texte, ton)`. `check` : la
/// dernière recherche demandée, quand elle a échoué.
pub fn state_line(status: &AppUpdateStatus, check_error: Option<&str>) -> (String, Tone) {
    match (status.provenance, &status.sources) {
        (Provenance::LocalBundle, _) => return (inser_core::app_update::local_update_line().into(), Tone::Muted),
        (Provenance::Development, Some(sources)) => return sources_line(&status.phase, sources, check_error),
        (Provenance::Development, None) => return (dev_line().into(), Tone::Muted),
        (Provenance::Unsupported, _) => {
            return (
                tr(
                    "Automatic updates for Inser are unavailable on this platform.",
                    "La mise à jour automatique d'Inser est indisponible sur cette plateforme.",
                )
                .into(),
                Tone::Muted,
            );
        }
        (Provenance::Bundle, _) => {}
    }
    let version = status.release.as_ref().map_or_else(|| tr("The new version", "La nouvelle version").to_owned(), |r| format!("Inser {}", r.version));
    match &status.phase {
        Phase::Checking => (tr("Checking for updates…", "Recherche d'une mise à jour…").into(), Tone::Muted),
        Phase::Downloading { received, total } => (tr_format!("Downloading… {}%", "Téléchargement… {} %", percent(*received, *total)), Tone::Muted),
        Phase::Verifying => (tr("Verifying…", "Vérification…").into(), Tone::Muted),
        Phase::Ready => (
            tr_format!(
                "{version} is ready and will install when Inser restarts.",
                "{version} est prête : elle s'installe au redémarrage d'Inser."
            ),
            Tone::Muted,
        ),
        Phase::Installing => (tr("Restarting Inser…", "Redémarrage d'Inser…").into(), Tone::Muted),
        Phase::Failed { reason } => match check_error {
            Some(error) => (tr_format!("Could not check for updates: {error}", "Recherche impossible : {error}"), Tone::Error),
            None => (tr_format!("Last update could not be prepared: {reason}", "Dernière préparation impossible : {reason}"), Tone::Warning),
        },
        // Lu sur le CDN seulement (DEV-INS-5) : ni « À jour », ni canal vide sûr.
        Phase::Idle if unconfirmed_line(status).is_some() => (unconfirmed_line(status).unwrap_or_default(), Tone::Warning),
        // Le canal choisi n'a rien pour cette machine (404, ou aucune entrée pour la cible).
        Phase::Idle => match (empty_channel_line(status), status.ahead, &status.latest) {
            (Some(line), _, _) => (line, Tone::Muted),
            (None, true, Some(latest)) => (
                tr_format!(
                    "Up to date. This build is newer than the latest on the {} channel ({}), so it will stay installed.",
                    "À jour : cette build est plus récente que la dernière du canal {} ({}), elle reste en place.",
                    channel_name(status.channel),
                    latest.split('+').next().unwrap_or(latest)
                ),
                Tone::Muted,
            ),
            (None, _, None) => (tr("Channel not checked yet", "Canal pas encore vérifié").into(), Tone::Muted),
            _ => (tr("Up to date", "À jour").into(), Tone::Muted),
        },
    }
}

/// Le canal vide, quand c'est l'état du moment d'un bundle (au repos, canal choisi lu vide) :
/// ce que la recherche manuelle (page Application, menu) dit à la place de « À jour ».
pub fn empty_channel_line(status: &AppUpdateStatus) -> Option<String> {
    let empty = status.provenance == Provenance::Bundle
        && status.sources.is_none()
        && status.phase == Phase::Idle
        && status.empty_channel == Some(status.channel);
    empty.then(|| empty_channel_sentence(status.channel))
}

/// Le dernier catalogue du canal choisi vient du CDN, l'origine n'ayant pas répondu (DEV-INS-5) :
/// ce que la page Application et la recherche manuelle disent à la place de « À jour ».
pub fn unconfirmed_line(status: &AppUpdateStatus) -> Option<String> {
    let shown = status.provenance == Provenance::Bundle && status.sources.is_none() && status.phase == Phase::Idle;
    status
        .unconfirmed
        .as_ref()
        .filter(|u| shown && u.channel == status.channel)
        .map(inser_core::app_update::unconfirmed_sentence)
}

/// Le canal ne propose aucune version d'inser pour cette machine (DEV-INS-3) : jamais « À jour ».
pub fn empty_channel_sentence(channel: Channel) -> String {
    tr_format!(
        "The {} channel doesn't offer any Inser release for this machine yet.",
        "Le canal {} ne propose encore aucune version d'Inser pour cette machine.",
        channel_name(channel)
    )
}

/// Build de développement sans ses sources (ou avant leur première lecture).
fn dev_line() -> &'static str {
    tr("Development build. Update Inser with Git.", "Build de développement : Inser se met à jour par git.")
}

/// L'upstream des sources, ou à défaut une périphrase.
fn upstream_of(sources: &SourceUpdate) -> &str {
    sources.upstream.as_deref().unwrap_or(tr("the upstream branch", "l'upstream"))
}

/// Ce que la page Application dit des sources d'une build de développement. `error` : l'échec
/// de la dernière action demandée (recherche, `git pull`).
fn sources_line(phase: &Phase, sources: &SourceUpdate, error: Option<&str>) -> (String, Tone) {
    let upstream = upstream_of(sources);
    match phase {
        Phase::Checking => (tr_format!("Checking {upstream} for commits…", "Recherche de commits sur {upstream}…"), Tone::Muted),
        Phase::Installing => (tr_format!("Running git pull from {upstream}…", "git pull depuis {upstream}…"), Tone::Muted),
        Phase::Ready => match error {
            Some(error) => (error.to_owned(), Tone::Error),
            None if sources.dirty => (
                tr_format!("{} to pull from {upstream}. {}", "{} à récupérer sur {upstream}. {}", commits(sources.behind), dirty_note()),
                Tone::Warning,
            ),
            None => (tr_format!("{} to pull from {upstream}.", "{} à récupérer sur {upstream}.", commits(sources.behind)), Tone::Muted),
        },
        Phase::Failed { reason } => match error {
            Some(error) => (error.to_owned(), Tone::Error),
            None => (reason.clone(), Tone::Warning),
        },
        _ => match (&sources.pulled, &sources.upstream) {
            (Some(sha), _) => (pulled_sentence(sha), Tone::Muted),
            (None, Some(upstream)) if sources.ahead > 0 => {
                (tr_format!(
                    "Up to date with {upstream} ({} ahead, not yet pushed).",
                    "À jour avec {upstream} ({} en avance, pas encore poussés).",
                    commits(sources.ahead)
                ), Tone::Muted)
            }
            (None, Some(upstream)) => (tr_format!("Up to date with {upstream}.", "À jour avec {upstream}."), Tone::Muted),
            (None, None) => (dev_line().into(), Tone::Muted),
        },
    }
}

/// Des fichiers suivis des sources sont modifiés : `git pull` est refusé.
pub fn dirty_note() -> &'static str {
    tr(
        "Tracked files have changed. Commit or stash them with git stash before updating.",
        "Des fichiers suivis sont modifiés : commite-les ou mets-les de côté (git stash), puis mets à jour.",
    )
}

/// La ligne d'origine des commits, dans le panneau de la pastille : `main ← origin/main`.
pub fn sources_caption(sources: &SourceUpdate) -> String {
    let branch = sources.branch.as_deref().unwrap_or("HEAD");
    match (&sources.head, &sources.target) {
        (Some(head), Some(target)) if head != target => format!("{branch} ← {} · {head} → {target}", upstream_of(sources)),
        _ => format!("{branch} ← {}", upstream_of(sources)),
    }
}

/// L'écran bref du redémarrage, sur le panneau central.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    /// Le remplacement n'a pas pu se lancer : la raison (inser ne se ferme pas).
    pub error: Option<String>,
}

impl Screen {
    pub fn title(&self) -> &'static str {
        if self.error.is_some() { tr("Inser can’t restart", "Inser ne peut pas redémarrer") } else { tr("Restarting Inser…", "Redémarrage d'Inser…") }
    }

    pub fn sentence(&self, release: Option<&ReleaseInfo>) -> String {
        match (&self.error, release) {
            (Some(error), _) => error.clone(),
            (None, Some(release)) => tr_format!(
                "Inser {} will replace this version and reopen automatically.",
                "Inser {} prend la place de cette version ; Inser se rouvre tout seul.",
                release.version
            ),
            (None, None) => tr("Inser will reopen automatically with the new version.", "Inser se rouvre tout seul dans sa nouvelle version.").into(),
        }
    }
}

/// Le modèle global de la mise à jour d'inser.
pub struct AppUpdateModel {
    /// L'état poussé par `inser-core` (ou simulé).
    pub status: AppUpdateStatus,
    /// « Rechercher une mise à jour » tourne.
    pub checking: bool,
    /// L'échec de la dernière recherche demandée (ou du dernier `git pull`, build de développement).
    pub check_error: Option<String>,
    /// Build de développement : « Mettre à jour (git pull) » tourne.
    pub pulling: bool,
    pub screen: Option<Screen>,
    mock: bool,
    core: Option<Arc<Core>>,
}

struct AppUpdateGlobal(Entity<AppUpdateModel>);

impl Global for AppUpdateGlobal {}

fn restart_allowed(cx: &App) -> Result<(), String> {
    use inser_ui::workspace::WorkspaceHandle;
    if cx.try_global::<WorkspaceHandle>().is_some_and(|ws| !ws.0.read(cx).dirty.is_empty()) {
        return Err(tr(
            "Save your changes before restarting Inser.",
            "Enregistre les fichiers modifiés avant de redémarrer Inser.",
        ).to_owned());
    }
    Ok(())
}

impl AppUpdateModel {
    /// Le modèle global, créé à la première demande (`inser_agents::init` le crée au démarrage) :
    /// il pose le canal et suit l'état d'`inser-core`, ce qui lance la préparation de fond.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<AppUpdateGlobal>() {
            return g.0.clone();
        }
        let channel = crate::harness::update::stored_channel(&crate::persist::storage(cx));
        let seed = std::env::var(MOCK_ENV).ok().filter(|s| !s.is_empty());
        let core = seed.is_none().then(|| cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())).flatten();
        let status = AppUpdateStatus {
            build: BUILD.to_owned(),
            channel,
            provenance: core.as_ref().map_or(Provenance::Development, |c| c.app_update.install().provenance),
            ..AppUpdateStatus::default()
        };
        let entity = cx.new(|_| Self {
            status,
            checking: false,
            check_error: None,
            pulling: false,
            screen: None,
            mock: seed.is_some(),
            core: core.clone(),
        });
        cx.set_global(AppUpdateGlobal(entity.clone()));
        if let Some(core) = core {
            inser_core::app_update::app_update_set_channel(&core.app_update, channel);
            let (sink, mut rx) = inser_ui::core::sink_channel::<AppUpdateStatus>();
            inser_core::app_update::app_update_watch(&core.app_update, sink);
            let weak = entity.downgrade();
            cx.spawn(async move |cx| {
                while let Some(status) = rx.next().await {
                    if weak.update(cx, |m, cx| m.on_status(status, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        } else if let Some(seed) = seed {
            entity.update(cx, |m, cx| m.simulate(&seed, cx));
        }
        entity
    }

    fn on_status(&mut self, status: AppUpdateStatus, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    /// Le canal (le même que celui du harness), posé dans `inser-core` : le catalogue d'inser
    /// du nouveau canal est relu en arrière-plan.
    pub fn set_channel(channel: Channel, cx: &mut App) {
        Self::global(cx).update(cx, |m, cx| {
            if m.mock {
                m.status.channel = channel;
                if m.status.empty_channel.is_some() {
                    m.status.empty_channel = Some(channel);
                }
                if let Some(unconfirmed) = &mut m.status.unconfirmed {
                    unconfirmed.channel = channel;
                }
            } else {
                m.status.select_channel(channel);
            }
            if let Some(core) = &m.core {
                inser_core::app_update::app_update_set_channel(&core.app_update, channel);
            }
            cx.notify();
        });
    }

    fn note(event: AuditNoteEvent, version: Option<String>, cx: &mut App) -> Task<Result<(), String>> {
        crate::store::AgentsStore::global(cx).update(cx, |s, cx| s.note_update(event, version, cx))
    }

    /// « Rechercher une mise à jour » : relit le catalogue du canal maintenant.
    pub fn check(cx: &mut App) {
        Self::check_then(cx, |_, _| {});
    }

    /// Le menu macOS affiche le résultat même si la page Application n'est pas ouverte.
    /// Un second clic pendant une recherche ne lance ni requête ni boîte de dialogue en double.
    pub fn check_then(cx: &mut App, report: impl FnOnce(Result<AppCheck, String>, &mut App) + 'static) {
        let model = Self::global(cx);
        if model.read(cx).checking {
            return;
        }
        let core = model.update(cx, |m, cx| {
            // Sans backend (simulation, tests), rien n'est lu.
            m.checking = m.core.is_some();
            m.check_error = None;
            cx.notify();
            m.core.clone()
        });
        let Some(core) = core else {
            let status = &model.read(cx).status;
            let recheck = model.read(cx).mock && (status.empty_channel.is_some() || status.unconfirmed.is_some());
            if recheck {
                // Simulation du canal vide ou de la lecture non confirmée : la recherche passe, puis
                // l'état est redit.
                return Self::simulate_recheck(model, cx, report);
            }
            return report(Ok(AppCheck::Unavailable), cx);
        };
        let noted = Self::note(AuditNoteEvent::UpdateChecked, None, cx);
        cx.spawn(async move |cx| {
            let checked = match noted.await {
                Ok(()) => {
                    let core = Arc::clone(&core);
                    let task = core.runtime().spawn({
                        let core = Arc::clone(&core);
                        async move { inser_core::app_update::app_update_check(&core.app_update).await }
                    });
                    task.await.map_err(|e| e.to_string()).and_then(|r| r)
                }
                Err(reason) => Err(reason),
            };
            cx.update(|cx| {
                model.update(cx, |m, cx| {
                    m.checking = false;
                    m.check_error = checked.as_ref().err().cloned();
                    cx.notify();
                });
                report(checked, cx);
            });
        })
        .detach();
    }

    /// Build de développement : « Mettre à jour (git pull) ». `git pull --ff-only` tourne dans
    /// `inser-core` (hors du thread de la fenêtre) ; inser reste ouvert, `make dev` le recompile
    /// et le relance. Un refus (fichiers modifiés, git en échec) est dit à la place de l'état.
    pub fn pull(cx: &mut App) {
        let model = Self::global(cx);
        let started = model.update(cx, |m, cx| {
            if m.pulling || m.status.sources.is_none() || m.status.phase != Phase::Ready {
                return None;
            }
            m.pulling = true;
            m.check_error = None;
            cx.notify();
            Some((m.mock, m.core.clone()))
        });
        let Some((mock, core)) = started else { return };
        if mock {
            // Simulé : le `git pull` passe en un instant, les sources sont à jour.
            cx.spawn(async move |cx| {
                cx.update(|cx| model.update(cx, |m, cx| {
                    m.status.phase = Phase::Installing;
                    cx.notify();
                }));
                cx.background_executor().timer(Duration::from_millis(1200)).await;
                cx.update(|cx| {
                    model.update(cx, |m, cx| {
                        m.pulling = false;
                        m.status.phase = Phase::Idle;
                        if let Some(sources) = &mut m.status.sources {
                            sources.behind = 0;
                            sources.notes.clear();
                            sources.pulled = sources.target.clone();
                        }
                        cx.notify();
                    })
                });
            })
            .detach();
            return;
        }
        let Some(core) = core else { return };
        let task = core.runtime().spawn({
            let core = Arc::clone(&core);
            async move { inser_core::app_update::app_update_pull(&core.app_update).await }
        });
        cx.spawn(async move |cx| {
            let pulled = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            cx.update(|cx| {
                model.update(cx, |m, cx| {
                    m.pulling = false;
                    m.check_error = pulled.err();
                    cx.notify();
                })
            });
        })
        .detach();
    }

    /// « Redémarrer inser » : l'écran de redémarrage s'ouvre, le remplacement se lance, puis inser
    /// se ferme (le script attend sa fermeture). Refusé (modifications non enregistrées, dossier
    /// en lecture seule…), l'écran dit pourquoi et inser reste ouvert.
    pub fn start(cx: &mut App) {
        let model = Self::global(cx);
        if model.read(cx).screen.as_ref().is_some_and(|s| s.error.is_none()) {
            return;
        }
        let refusal = restart_allowed(cx).err();
        let dirty = refusal.is_some();
        let (mock, core) = model.update(cx, |m, cx| {
            m.screen = Some(Screen { error: refusal });
            cx.notify();
            (m.mock, m.core.clone())
        });
        if dirty {
            return;
        }
        if mock {
            // Simulé : l'écran passe, inser reste ouvert.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                cx.update(|cx| {
                    model.update(cx, |m, cx| {
                        m.screen = None;
                        cx.notify();
                    })
                });
            })
            .detach();
            return;
        }
        let Some(core) = core else {
            model.update(cx, |m, cx| {
                m.screen = Some(Screen { error: Some(tr("Inser has no backend to update.", "Inser n'a pas de backend : rien à mettre à jour.").into()) });
                cx.notify();
            });
            return;
        };
        let version = model.read(cx).status.release.as_ref().map(|release| release.version.clone());
        let noted = Self::note(AuditNoteEvent::UpdateInstalled, version, cx);
        let task = core.runtime().spawn({
            let core = Arc::clone(&core);
            async move { inser_core::app_update::app_update_prepare_restart(&core.app_update).await }
        });
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(QUIT_AFTER_MS)).await;
            let prepared = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            // Préparer ne remplace rien : sans note, le remplacement ne part pas.
            let prepared = noted.await.and(prepared);
            cx.update(|cx| {
                // Aucune attente entre le dernier contrôle, le lancement du script et la
                // fermeture : une frappe pendant la vérification macOS laisse inser ouvert.
                let result = prepared.and_then(|pending| restart_allowed(cx).and_then(|()| pending.launch()));
                match result {
                    Ok(()) => cx.quit(),
                    Err(reason) => model.update(cx, |m, cx| {
                        m.screen = Some(Screen { error: Some(reason) });
                        cx.notify();
                    }),
                }
            });
        })
        .detach();
    }

    /// « Masquer » le retour arrière : la page ne le redit plus (la build ratée reste écartée,
    /// `inser-core` le garde). Une écriture impossible le dit dans la ligne de recherche.
    pub fn dismiss_rollback(cx: &mut App) {
        Self::global(cx).update(cx, |m, cx| {
            match &m.core {
                Some(core) => {
                    if let Err(e) = inser_core::app_update::app_update_dismiss_rollback(&core.app_update) {
                        m.check_error = Some(tr_format!("Rollback hidden for this session only: {e}", "retour arrière masqué pour cette fois seulement : {e}"));
                    }
                }
                None => m.status.rollback = None,
            }
            cx.notify();
        });
    }

    /// « Fermer », après un refus.
    pub fn close(cx: &mut App) {
        Self::global(cx).update(cx, |m, cx| {
            m.screen = None;
            cx.notify();
        });
    }

    // ---------- simulation ----------

    /// Une recherche manuelle simulée : « Recherche d'une mise à jour… », puis l'état d'avant.
    fn simulate_recheck(model: Entity<Self>, cx: &mut App, report: impl FnOnce(Result<AppCheck, String>, &mut App) + 'static) {
        model.update(cx, |m, cx| {
            m.checking = true;
            m.status.phase = Phase::Checking;
            cx.notify();
        });
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(MOCK_CHECK_MS)).await;
            cx.update(|cx| {
                let checked = model.update(cx, |m, cx| {
                    m.checking = false;
                    m.status.phase = Phase::Idle;
                    let checked = match unconfirmed_line(&m.status) {
                        Some(line) => Err(line),
                        None => Ok(AppCheck::EmptyChannel { channel: m.status.channel }),
                    };
                    m.check_error = checked.as_ref().err().cloned();
                    cx.notify();
                    checked
                });
                report(checked, cx);
            });
        })
        .detach();
    }

    fn simulate(&mut self, seed: &str, cx: &mut Context<Self>) {
        if seed == "empty" {
            // Un bundle dont le canal choisi n'a encore rien publié pour cette machine.
            self.status.provenance = Provenance::Bundle;
            self.status.phase = Phase::Idle;
            self.status.empty_channel = Some(self.status.channel);
            return;
        }
        if seed == "unconfirmed" {
            // Un bundle dont la dernière lecture vient du CDN, l'API GitHub limitant les requêtes.
            self.status.provenance = Provenance::Bundle;
            self.status.phase = Phase::Idle;
            self.status.latest = Some(BUILD.to_owned());
            self.status.unconfirmed = Some(inser_core::app_update::Unconfirmed {
                channel: self.status.channel,
                reason: tr(
                    "The server is limiting requests (HTTP 429). Try again later.",
                    "Le serveur limite les requêtes (HTTP 429). Réessaie plus tard.",
                )
                .into(),
            });
            return;
        }
        if seed == "git" {
            // Une build de développement dont l'upstream a trois commits de plus.
            self.status.provenance = Provenance::Development;
            self.status.phase = Phase::Ready;
            self.status.sources = Some(SourceUpdate {
                root: "~/inser-native".into(),
                branch: Some("main".into()),
                upstream: Some("origin/main".into()),
                head: Some("147e431".into()),
                target: Some("9c1e4b7".into()),
                behind: 3,
                notes: [
                    tr("Native Inser: update development builds with Git", "Inser natif : mise à jour par git en build de développement"),
                    tr("Native Inser: interrupt the turn when the harness disconnects", "Inser natif : tour interrompu à la perte du harness"),
                    "Inser 0.1.2",
                ]
                .map(String::from)
                .to_vec(),
                ..SourceUpdate::default()
            });
            return;
        }
        let version = "0.2.0";
        self.status.provenance = Provenance::Bundle;
        self.status.latest = Some(format!("{version}+9c1e4b7"));
        self.status.release = Some(ReleaseInfo {
            version: version.into(),
            build: format!("{version}+9c1e4b7"),
            notes: [
                tr("Update Inser from the signed catalog", "Mise à jour d'Inser depuis le catalogue signé"),
                tr("Restore the previous version if the new one fails to start", "Retour à la version précédente si la nouvelle ne démarre pas"),
                tr("One channel for Inser and the harness", "Un seul canal pour Inser et le harness"),
            ]
            .map(String::from)
            .to_vec(),
            published_at: Some("2026-12-06T10:00:00Z".into()),
        });
        if seed == "rollback" {
            // Un retour arrière laissé par un remplacement raté (vérification visuelle).
            self.status.release = None;
            self.status.rollback =
                Some(Rollback { failed: format!("{version}+9c1e4b7"), restored: BUILD.to_owned(), reason: tr("Inser stopped during startup", "Inser s'est arrêté au démarrage").into(), tail: None });
            return;
        }
        if seed != "downloading" {
            self.status.phase = Phase::Ready;
            return;
        }
        const TOTAL: u64 = 42_000_000;
        self.status.phase = Phase::Downloading { received: 0, total: TOTAL };
        cx.spawn(async move |this, cx| {
            let mut received = 0;
            while received < TOTAL {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                received = (received + 2_100_000).min(TOTAL);
                let more = this.update(cx, |m, cx| {
                    m.status.phase = Phase::Downloading { received, total: TOTAL };
                    cx.notify();
                });
                if more.is_err() {
                    return;
                }
            }
            for phase in [Phase::Verifying, Phase::Ready] {
                cx.background_executor().timer(Duration::from_millis(900)).await;
                let _ = this.update(cx, |m, cx| {
                    m.status.phase = phase.clone();
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn un_document_modifie_pendant_la_preparation_empeche_le_redemarrage(cx: &mut gpui_kit::TestAppContext) {
        use inser_ui::workspace::{FileKey, WorkspaceHandle};
        cx.update(|cx| {
            WorkspaceHandle::init(cx);
            let ws = WorkspaceHandle::get(cx);
            assert!(restart_allowed(cx).is_ok());
            ws.update(cx, |w, cx| w.set_dirty(vec![FileKey::local("modifie.txt")], cx));
            let mut launched = false;
            let result = restart_allowed(cx).map(|()| launched = true);
            assert!(!launched);
            assert!(result.unwrap_err().contains("Save your changes"));
            ws.update(cx, |w, cx| w.set_dirty(Vec::new(), cx));
            assert!(restart_allowed(cx).is_ok());
        });
    }

    fn bundle(phase: Phase) -> AppUpdateStatus {
        AppUpdateStatus {
            build: "0.2.0+aaaaaaa".into(),
            provenance: Provenance::Bundle,
            latest: Some("0.2.0+aaaaaaa".into()),
            phase,
            release: Some(ReleaseInfo {
                version: "0.2.1".into(),
                build: "0.2.1+bbbbbbb".into(),
                notes: Vec::new(),
                published_at: None,
            }),
            ..AppUpdateStatus::default()
        }
    }

    #[test]
    fn la_pastille_annonce_inser_pret_ou_qui_se_telecharge() {
        assert_eq!(
            pill(&bundle(Phase::Ready)),
            Some(Pill { label: "Update Inser".into(), detail: Some("0.2.1".into()), ready: true })
        );
        let downloading = bundle(Phase::Downloading { received: 3, total: 4 });
        assert_eq!(pill(&downloading).map(|p| p.label), Some("Downloading Inser… 75%".into()));
        assert_eq!(pill(&bundle(Phase::Verifying)).map(|p| p.label), Some("Verifying Inser…".into()));
        for phase in [Phase::Idle, Phase::Checking, Phase::Installing, Phase::Failed { reason: "hors ligne".into() }] {
            assert_eq!(pill(&bundle(phase)), None);
        }
    }

    #[test]
    fn la_page_dit_la_provenance_et_l_etat() {
        assert_eq!(provenance_text(Provenance::Development), "Development build");
        assert_eq!(provenance_text(Provenance::Bundle), "macOS app with signed catalog updates");
        assert_eq!(provenance_text(Provenance::LocalBundle), "Local development build");
        let local = AppUpdateStatus { provenance: Provenance::LocalBundle, ..bundle(Phase::Idle) };
        assert_eq!(state_line(&local, None).0, inser_core::app_update::local_update_line());
        let dev = AppUpdateStatus { provenance: Provenance::Development, ..bundle(Phase::Ready) };
        assert_eq!(state_line(&dev, None).0, "Development build. Update Inser with Git.");
        let other = AppUpdateStatus { provenance: Provenance::Unsupported, ..bundle(Phase::Idle) };
        assert!(state_line(&other, None).0.contains("unavailable on this platform"));
        assert_eq!(state_line(&bundle(Phase::Idle), None), ("Up to date".into(), Tone::Muted));
        assert_eq!(state_line(&bundle(Phase::Downloading { received: 42, total: 100 }), None).0, "Downloading… 42%");
        assert_eq!(state_line(&bundle(Phase::Ready), None).0, "Inser 0.2.1 is ready and will install when Inser restarts.");
        let failed = bundle(Phase::Failed { reason: "hors ligne".into() });
        assert_eq!(state_line(&failed, None), ("Last update could not be prepared: hors ligne".into(), Tone::Warning));
        assert_eq!(state_line(&failed, Some("hors ligne")), ("Could not check for updates: hors ligne".into(), Tone::Error));
        let ahead = AppUpdateStatus { ahead: true, latest: Some("0.1.9+fffffff".into()), ..bundle(Phase::Idle) };
        assert!(state_line(&ahead, None).0.contains("newer than the latest on the Stable channel (0.1.9)"));
    }

    /// DEV-INS-3 : un canal vide n'est jamais « À jour », sans pastille, en anglais et en français.
    #[test]
    fn un_canal_vide_le_dit_au_lieu_de_a_jour() {
        use inser_core::i18n::{Language, with_language};
        let empty = |channel| AppUpdateStatus { latest: None, release: None, channel, empty_channel: Some(channel), ..bundle(Phase::Idle) };
        let stable = empty(Channel::Stable);
        assert_eq!(
            state_line(&stable, None),
            ("The Stable channel doesn't offer any Inser release for this machine yet.".into(), Tone::Muted)
        );
        assert_eq!(state_line(&empty(Channel::Latest), None).0, "The Latest channel doesn't offer any Inser release for this machine yet.");
        with_language(Language::French, || {
            assert_eq!(state_line(&stable, None).0, "Le canal Stable ne propose encore aucune version d'Inser pour cette machine.");
            assert_eq!(state_line(&empty(Channel::Latest), None).0, "Le canal Dernière ne propose encore aucune version d'Inser pour cette machine.");
        });
        // La recherche manuelle repasse par Checking puis le redit (aucune pastille, aucune erreur).
        assert_eq!(pill(&stable), None);
        assert_eq!(empty_channel_line(&stable).as_deref(), Some("The Stable channel doesn't offer any Inser release for this machine yet."));
        assert_eq!(empty_channel_line(&bundle(Phase::Idle)), None);
        assert_eq!(empty_channel_line(&AppUpdateStatus { phase: Phase::Checking, ..stable.clone() }), None);
        assert_eq!(state_line(&stable, Some("ancienne erreur")).1, Tone::Muted);
        // Priorités : recherche en cours, échec et préparation l'emportent sur un canal vide lu avant.
        let checking = AppUpdateStatus { phase: Phase::Checking, ..stable.clone() };
        assert_eq!(state_line(&checking, None).0, "Checking for updates…");
        let failed = AppUpdateStatus { phase: Phase::Failed { reason: "hors ligne".into() }, ..stable.clone() };
        assert_eq!(state_line(&failed, Some("hors ligne")).1, Tone::Error);
        assert_eq!(state_line(&failed, None).1, Tone::Warning);
        // Le canal vide lu pour Stable ne se reporte pas sur Dernière, choisie depuis.
        let switched = AppUpdateStatus { channel: Channel::Latest, ..stable.clone() };
        assert_eq!(state_line(&switched, None).0, "Channel not checked yet");
        // À jour (version installée = dernière) et en avance restent distincts.
        assert_eq!(state_line(&bundle(Phase::Idle), None).0, "Up to date");
        // Une build de développement garde sa ligne git ; une plateforme sans mise à jour aussi.
        let dev = AppUpdateStatus { provenance: Provenance::Development, ..stable.clone() };
        assert_eq!(state_line(&dev, None).0, "Development build. Update Inser with Git.");
        let other = AppUpdateStatus { provenance: Provenance::Unsupported, ..stable };
        assert!(state_line(&other, None).0.contains("unavailable on this platform"));
    }

    #[gpui_kit::test]
    fn la_simulation_du_canal_vide_le_montre_et_la_recherche_le_redit(cx: &mut gpui_kit::TestAppContext) {
        let model = cx.update(|cx| {
            let model = cx.new(|_| AppUpdateModel {
                status: AppUpdateStatus { build: BUILD.to_owned(), ..AppUpdateStatus::default() },
                checking: false,
                check_error: None,
                pulling: false,
                screen: None,
                mock: true,
                core: None,
            });
            model.update(cx, |m, cx| m.simulate("empty", cx));
            cx.set_global(AppUpdateGlobal(model.clone()));
            model
        });
        let line = |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| state_line(&model.read(cx).status, None).0);
        let expected = "The Stable channel doesn't offer any Inser release for this machine yet.";
        assert_eq!(line(cx), expected);
        cx.update(|cx| assert_eq!(pill(&model.read(cx).status), None));
        let reported = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = reported.clone();
        cx.update(|cx| AppUpdateModel::check_then(cx, move |r, _| seen.set(r == Ok(AppCheck::EmptyChannel { channel: Channel::Stable }))));
        assert!(!reported.get(), "attendre le résultat de la vérification");
        assert_eq!(line(cx), "Checking for updates…");
        cx.executor().advance_clock(Duration::from_millis(MOCK_CHECK_MS));
        cx.run_until_parked();
        assert!(reported.get(), "le menu reçoit le même canal vide");
        assert_eq!(line(cx), expected);
        // Passer à Dernière, simulé vide aussi : la ligne suit le canal choisi.
        cx.update(|cx| AppUpdateModel::set_channel(Channel::Latest, cx));
        assert_eq!(line(cx), "The Latest channel doesn't offer any Inser release for this machine yet.");
    }

    /// DEV-INS-5 : un catalogue lu sur le CDN seulement n'est jamais « À jour » ni un canal vide
    /// sûr ; la ligne le dit en avertissement, en anglais et en français, pour le canal lu.
    #[test]
    fn une_lecture_non_confirmee_n_est_jamais_a_jour() {
        use inser_core::app_update::Unconfirmed;
        use inser_core::i18n::{Language, with_language};
        let unconfirmed = |channel| Unconfirmed { channel, reason: "HTTP 429".into() };
        let stale = AppUpdateStatus { unconfirmed: Some(unconfirmed(Channel::Stable)), ..bundle(Phase::Idle) };
        let (text, tone) = state_line(&stale, None);
        assert_eq!(tone, Tone::Warning);
        assert!(text.starts_with("GitHub did not confirm the catalog.") && text.contains("HTTP 429") && text.contains("5 minutes"), "{text}");
        assert_ne!(text, "Up to date");
        with_language(Language::French, || {
            let text = state_line(&stale, None).0;
            assert!(text.starts_with("GitHub n'a pas confirmé le catalogue.") && text.contains("HTTP 429") && text.contains("Relancez la recherche"), "{text}");
        });
        // Prioritaire sur le canal vide lu sur le CDN ; jamais de pastille.
        let empty = AppUpdateStatus { latest: None, release: None, empty_channel: Some(Channel::Stable), ..stale.clone() };
        assert_eq!(state_line(&empty, None).1, Tone::Warning);
        assert_eq!(pill(&stale), None);
        // Seulement au repos, pour le canal lu, et pour un bundle.
        assert_eq!(unconfirmed_line(&AppUpdateStatus { phase: Phase::Checking, ..stale.clone() }), None);
        assert_eq!(state_line(&AppUpdateStatus { phase: Phase::Ready, ..stale.clone() }, None).0, "Inser 0.2.1 is ready and will install when Inser restarts.");
        assert_eq!(unconfirmed_line(&AppUpdateStatus { channel: Channel::Latest, ..stale.clone() }), None);
        assert_eq!(state_line(&AppUpdateStatus { provenance: Provenance::Development, ..stale.clone() }, None).0, "Development build. Update Inser with Git.");
        // Confirmé par l'origine : « À jour » revient.
        assert_eq!(state_line(&AppUpdateStatus { unconfirmed: None, ..stale }, None), ("Up to date".into(), Tone::Muted));
        let latest = AppUpdateStatus { channel: Channel::Latest, unconfirmed: Some(unconfirmed(Channel::Latest)), ..bundle(Phase::Idle) };
        assert_eq!(state_line(&latest, None).1, Tone::Warning);
    }

    #[gpui_kit::test]
    fn la_simulation_non_confirmee_le_montre_et_la_recherche_le_redit(cx: &mut gpui_kit::TestAppContext) {
        let model = cx.update(|cx| {
            let model = cx.new(|_| AppUpdateModel {
                status: AppUpdateStatus { build: BUILD.to_owned(), ..AppUpdateStatus::default() },
                checking: false,
                check_error: None,
                pulling: false,
                screen: None,
                mock: true,
                core: None,
            });
            model.update(cx, |m, cx| m.simulate("unconfirmed", cx));
            cx.set_global(AppUpdateGlobal(model.clone()));
            model
        });
        let line = |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| state_line(&model.read(cx).status, None));
        let (text, tone) = line(cx);
        assert!(text.starts_with("GitHub did not confirm") && tone == Tone::Warning, "{text}");
        let reported = std::rc::Rc::new(std::cell::RefCell::new(None));
        let seen = reported.clone();
        cx.update(|cx| AppUpdateModel::check_then(cx, move |r, _| *seen.borrow_mut() = Some(r)));
        assert!(reported.borrow().is_none(), "attendre le résultat de la vérification");
        assert_eq!(line(cx).0, "Checking for updates…");
        cx.executor().advance_clock(Duration::from_millis(MOCK_CHECK_MS));
        cx.run_until_parked();
        let result = reported.borrow_mut().take().expect("le menu reçoit le résultat");
        assert!(result.as_ref().is_err_and(|e| e.starts_with("GitHub did not confirm")), "{result:?}");
        assert_eq!(line(cx), (text, Tone::Warning));
        // Le canal choisi ensuite reprend l'état simulé, jamais « À jour ».
        cx.update(|cx| AppUpdateModel::set_channel(Channel::Latest, cx));
        assert_eq!(line(cx).1, Tone::Warning);
    }

    fn dev(phase: Phase, sources: SourceUpdate) -> AppUpdateStatus {
        AppUpdateStatus { provenance: Provenance::Development, phase, sources: Some(sources), ..AppUpdateStatus::default() }
    }

    fn behind(count: u32) -> SourceUpdate {
        SourceUpdate {
            root: "/src/inser".into(),
            branch: Some("main".into()),
            upstream: Some("origin/main".into()),
            head: Some("aaaaaaa".into()),
            target: Some("bbbbbbb".into()),
            behind: count,
            ..SourceUpdate::default()
        }
    }

    #[test]
    fn la_pastille_d_une_build_de_developpement_annonce_les_commits_puis_le_git_pull() {
        assert_eq!(
            pill(&dev(Phase::Ready, behind(3))),
            Some(Pill { label: "Update Inser · 3 commits".into(), detail: None, ready: true })
        );
        assert_eq!(pill(&dev(Phase::Ready, behind(1))).map(|p| p.label), Some("Update Inser · 1 commit".into()));
        assert_eq!(pill(&dev(Phase::Installing, behind(1))).map(|p| p.label), Some("git pull…".into()));
        let pulled = SourceUpdate { pulled: Some("bbbbbbb".into()), ..behind(0) };
        assert_eq!(
            pill(&dev(Phase::Idle, pulled)),
            Some(Pill { label: "Inser sources are up to date".into(), detail: Some("bbbbbbb".into()), ready: false })
        );
        for phase in [Phase::Idle, Phase::Checking, Phase::Failed { reason: "x".into() }] {
            assert_eq!(pill(&dev(phase, behind(0))), None);
        }
    }

    #[test]
    fn la_page_dit_l_etat_des_sources_et_quoi_faire() {
        let line = |status: &AppUpdateStatus, error| state_line(status, error);
        // Sans sources, ou avant la première recherche : la ligne d'avant.
        let bare = AppUpdateStatus { provenance: Provenance::Development, ..AppUpdateStatus::default() };
        assert_eq!(line(&bare, None).0, "Development build. Update Inser with Git.");
        let unread = dev(Phase::Idle, SourceUpdate { root: "/src/inser".into(), ..SourceUpdate::default() });
        assert_eq!(line(&unread, None).0, "Development build. Update Inser with Git.");
        assert_eq!(line(&dev(Phase::Idle, behind(0)), None), ("Up to date with origin/main.".into(), Tone::Muted));
        let ahead = SourceUpdate { ahead: 2, ..behind(0) };
        assert_eq!(line(&dev(Phase::Idle, ahead), None).0, "Up to date with origin/main (2 commits ahead, not yet pushed).");
        assert_eq!(line(&dev(Phase::Checking, behind(0)), None).0, "Checking origin/main for commits…");
        assert_eq!(line(&dev(Phase::Ready, behind(2)), None), ("2 commits to pull from origin/main.".into(), Tone::Muted));
        let dirty = SourceUpdate { dirty: true, ..behind(2) };
        let (text, tone) = line(&dev(Phase::Ready, dirty), None);
        assert!(text.contains("git stash") && tone == Tone::Warning, "{text}");
        assert_eq!(line(&dev(Phase::Ready, behind(2)), Some("git pull --ff-only a échoué : x")).1, Tone::Error);
        let failed = dev(Phase::Failed { reason: "La branche essai n'a pas d'upstream : …".into() }, behind(0));
        assert_eq!(line(&failed, None), ("La branche essai n'a pas d'upstream : …".into(), Tone::Warning));
        assert_eq!(line(&failed, Some("hors ligne")), ("hors ligne".into(), Tone::Error));
        let pulled = SourceUpdate { pulled: Some("bbbbbbb".into()), ..behind(0) };
        assert_eq!(
            line(&dev(Phase::Idle, pulled), None).0,
            "Sources up to date (bbbbbbb). With make dev, Inser rebuilds and restarts automatically. Otherwise, restart Inser."
        );
        assert_eq!(sources_caption(&behind(2)), "main ← origin/main · aaaaaaa → bbbbbbb");
        assert_eq!(sources_caption(&SourceUpdate { target: Some("aaaaaaa".into()), ..behind(0) }), "main ← origin/main");
    }

    #[test]
    fn l_ecran_dit_le_redemarrage_ou_pourquoi_il_n_a_pas_lieu() {
        let restarting = Screen { error: None };
        assert_eq!(restarting.title(), "Restarting Inser…");
        let release = bundle(Phase::Ready).release;
        assert!(restarting.sentence(release.as_ref()).starts_with("Inser 0.2.1 will replace"));
        let refused = Screen { error: Some("Le dossier d'Inser n'est pas inscriptible".into()) };
        assert_eq!(refused.title(), "Inser can’t restart");
        assert_eq!(refused.sentence(None), "Le dossier d'Inser n'est pas inscriptible");
        assert_eq!(
            rollback_sentence(&Rollback { failed: "0.2.1+b".into(), restored: "0.2.0+a".into(), reason: String::new(), tail: None }),
            "Inser 0.2.1+b could not start. Reverted to 0.2.0+a."
        );
    }
}
