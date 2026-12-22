//! La source du harness d'une build de développement (Réglages › Application) : « Dev », le paquet
//! du dépôt voisin, ou « Dernière », celui d'un Inser publié. Le choix, les fichiers du
//! constructeur et les contrôles sont dans `inser_core::harness::dev_link`.
//!
//! Le modèle global ([`HarnessSourceModel`]) suit cet état. Choisir une source la prépare (paquet
//! vérifié, Dernière téléchargée) sans rien prendre ; une seule confirmation suit, avec les agents
//! qu'elle arrêterait, comptés à l'ouverture puis au clic. Une mise à jour de moteur la retient,
//! lue en direct. Le clic prend la source et redémarre aussitôt, comme le choix de l'hôte ;
//! « Annuler » ne laisse rien. Rien ne redémarre seul.
//!
//! Sans lien (build de release, préversion, profil E2E, `INSER_HARNESS_PACKAGE`, harness simulé),
//! `status` reste `None` et rien ne se montre.

use futures::StreamExt as _;
use gpui_kit::{App, AppContext as _, Context, Entity, Global};
use inser_core::i18n::tr;
use inser_core::tr_format;

pub use crate::harness::core::{BuildState, DevBuild, DevRunning, DevStatus, HarnessSource, PreparedSource, Trouble};
use crate::store::{AgentsStore, EngineOp};
/// Les lignes montrées d'une compilation en échec : le constructeur met la première erreur devant.
const ERROR_LINES: usize = 8;

/// La build, et si le dépôt voisin avait des modifications locales quand elle a été construite :
/// les valider depuis ne reconstruit rien.
fn build_label(build: &str, dirty: bool) -> String {
    if dirty { tr_format!("{build} · built with local changes", "{build} · construit avec des modifications locales") } else { build.to_owned() }
}

/// Ce que le constructeur construit : sa révision, absente quand le dépôt manque.
fn target_label(builder: &DevBuild) -> String {
    match (builder.revision.as_str(), builder.dirty) {
        ("", _) => tr("the dev package", "du paquet Dev").into(),
        (revision, false) => tr_format!("{revision}", "de {revision}"),
        (revision, true) => tr_format!("{revision} with local changes", "de {revision} avec des modifications locales"),
    }
}

/// Le harness qui tourne : sa source et sa build.
pub fn running_line(status: &DevStatus) -> String {
    match &status.running {
        Some(running) => {
            let (name, build) = (running.source.name(), build_label(&running.build, running.dirty));
            tr_format!("Running · {name} {build}", "En service · {name} {build}")
        }
        None => tr("The harness is stopped.", "Le harness est arrêté.").into(),
    }
}

/// Dev choisi sans paquet construit : Dernière tourne en attendant, et cela se dit. Avec le
/// constructeur en route (la première compilation), rien à faire ; sinon, comment en lancer un.
pub fn missing_line(status: &DevStatus) -> Option<&'static str> {
    // Dit seulement si Dernière tourne : ni une build Dev encore active (lien retiré), ni un arrêt.
    if status.choice != HarnessSource::Dev || status.linked || status.running.as_ref().is_none_or(|r| r.source != HarnessSource::Latest) {
        return None;
    }
    Some(if status.builder.as_ref().is_some_and(|b| b.state == BuildState::Building) {
        tr(
            "Latest runs until the first dev package is built. Then use the new Dev build.",
            "Dernière tourne jusqu’à la construction du premier paquet Dev. Utilise ensuite la nouvelle build Dev.",
        )
    } else {
        tr(
            "There is no dev package yet, so Latest runs meanwhile. Run make dev-harness to build one.",
            "Il n’y a pas encore de paquet Dev : Dernière tourne en attendant. Lance make dev-harness pour en construire un.",
        )
    })
}

/// Où en est le constructeur du dépôt voisin : la phrase, et si c'est un échec.
pub fn builder_line(status: &DevStatus) -> Option<(String, bool)> {
    let builder = status.builder.as_ref()?;
    let target = target_label(builder);
    let at = |ms: Option<i64>| ms.map(|ms| crate::zone::to_local(&crate::zone::LocalZone, ms).format("%H:%M").to_string());
    Some(match builder.state {
        BuildState::Building => (match at(builder.started_at) {
            Some(time) => tr_format!("Building {target} since {time}…", "Construction {target} depuis {time}…"),
            None => tr_format!("Building {target}…", "Construction {target}…"),
        }, false),
        BuildState::Ready => {
            let build = build_label(builder.build.as_deref().unwrap_or(&builder.revision), builder.dirty);
            (match at(builder.ended_at) {
                Some(time) => tr_format!("Last build at {time} · {build}", "Dernière construction à {time} · {build}"),
                None => tr_format!("Last build · {build}", "Dernière construction · {build}"),
            }, false)
        }
        BuildState::Failed if status.linked && status.choice == HarnessSource::Dev => (tr_format!(
            "Could not build {target}. The last working package stays in use.",
            "Construction {target} impossible. Le dernier paquet valide reste utilisé."
        ), true),
        BuildState::Failed => (tr_format!("Could not build {target}.", "Construction {target} impossible."), true),
    })
}

/// Le début de la raison d'une compilation en échec ; la suite est dans `orcharness-dev.log`.
pub fn builder_error(status: &DevStatus) -> Option<String> {
    let builder = status.builder.as_ref().filter(|b| b.state == BuildState::Failed)?;
    let mut lines = builder.error.as_deref()?.lines().map(str::trim_end).filter(|l| !l.is_empty());
    let mut kept: Vec<&str> = lines.by_ref().take(ERROR_LINES).collect();
    if lines.next().is_some() {
        kept.push("…");
    }
    (!kept.is_empty()).then(|| kept.join("\n"))
}

/// Ce que les fichiers désignent d'autre que ce qui tourne : une nouvelle build Dev, le plus souvent.
pub fn waiting_line(status: &DevStatus) -> Option<String> {
    Some(match (status.waiting?, &status.build) {
        (HarnessSource::Dev, Some(build)) => tr_format!("A new Dev build is ready: {build}.", "Une nouvelle build Dev est prête : {build}."),
        (source, _) => tr_format!("{} is chosen for the next start.", "{} est choisie pour le prochain démarrage.", source.name()),
    })
}

/// La question de la confirmation, une fois le paquet préparé.
pub fn ready_line(ready: &Ready) -> String {
    let (name, build) = (ready.prepared.source.name(), &ready.prepared.build);
    match ready.prepared.source {
        HarnessSource::Dev => tr_format!("{name} {build} is ready. Switch now?", "{name} {build} est prêt. Changer maintenant ?"),
        HarnessSource::Latest => tr_format!("{name} {build} is ready. Switch now?", "{name} {build} est prête. Changer maintenant ?"),
    }
}

/// Le bouton qui prend ce que les fichiers désignent.
pub fn use_label(source: HarnessSource) -> &'static str {
    match source {
        HarnessSource::Dev => tr("Use the new Dev build", "Utiliser la nouvelle build Dev"),
        HarnessSource::Latest => tr("Use Latest", "Utiliser Dernière"),
    }
}

/// L'autre source, si elle peut servir : la sortie quand celle choisie ne sert pas les sessions.
pub fn other_source(status: &DevStatus) -> Option<HarnessSource> {
    match status.active {
        HarnessSource::Dev => Some(HarnessSource::Latest),
        HarnessSource::Latest => status.linked.then_some(HarnessSource::Dev),
    }
}

/// Pourquoi le harness lancé ne sert pas les sessions, et comment les retrouver.
pub fn trouble_line(status: &DevStatus) -> Option<String> {
    let (source, trouble) = status.trouble.as_ref()?;
    let name = source.name();
    let line = match trouble {
        Trouble::NewerProfile(reason) => tr_format!(
            "{name} cannot open these sessions: {reason}. They are unchanged.",
            "{name} ne peut pas ouvrir ces sessions : {reason}. Elles sont intactes."
        ),
        // Les sessions vont : changer de source ne les concerne pas.
        Trouble::Settings(reason) => return Some(tr_format!(
            "Bash sessions work, but the Kernel beside them cannot serve accounts, providers and MCP servers: {reason}.",
            "Les sessions Bash fonctionnent, mais le Kernel à côté ne peut pas servir les comptes, les fournisseurs et les serveurs MCP : {reason}."
        )),
        Trouble::Unavailable(reason) => tr_format!("{name} is running but unavailable: {reason}.", "{name} tourne mais reste indisponible : {reason}."),
    };
    Some(match other_source(status).filter(|other| other != source) {
        Some(other) => {
            let other = other.name();
            tr_format!("{line} Choose {other} to use them.", "{line} Choisis {other} pour les utiliser.")
        }
        None => line,
    })
}

/// Le repère de la barre de titre : un harness de développement tourne, ou Dev est choisi et
/// Dernière tourne encore à sa place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    /// La source qui tourne.
    pub label: &'static str,
    /// Le nom accessible : source, build, modifications locales.
    pub name: String,
    /// L'infobulle : ce qui attend, et où en est le constructeur.
    pub tip: String,
    /// Une compilation en échec, un paquet refusé ou un profil illisible.
    pub warned: bool,
}

/// Rien quand Dernière est choisie et tourne : la fenêtre est celle d'un Inser publié.
pub fn badge(status: &DevStatus) -> Option<Badge> {
    let running = status.running.as_ref()?;
    if running.source == HarnessSource::Latest && status.choice == HarnessSource::Latest {
        return None;
    }
    let label = running.source.name();
    let build = build_label(&running.build, running.dirty);
    let (builder, failed) = builder_line(status).unzip();
    let lines = [
        Some(running_line(status)), missing_line(status).map(str::to_owned), trouble_line(status), waiting_line(status), builder,
    ];
    Some(Badge {
        label,
        name: match running.source {
            HarnessSource::Dev => tr_format!("Harness source: Dev {build}", "Source du harness : Dev {build}"),
            HarnessSource::Latest => tr_format!("Harness source: Dev is chosen, Latest {build} still runs", "Source du harness : Dev est choisi, Dernière {build} tourne encore"),
        },
        tip: lines.into_iter().flatten().collect::<Vec<_>>().join("\n"),
        warned: failed == Some(true) || status.trouble.is_some(),
    })
}

/// Un paquet préparé, et les agents que la confirmation arrêterait, comptés à son ouverture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub prepared: PreparedSource,
    pub turns: usize,
}

/// Le modèle global de la source du harness.
pub struct HarnessSourceModel {
    /// L'état poussé par `inser-core` ; `None` hors d'une build qui offre le choix.
    pub status: Option<DevStatus>,
    /// Le paquet choisi se prépare.
    pub switching: bool,
    /// Le paquet préparé, qui attend la confirmation.
    pub ready: Option<Ready>,
    /// Pourquoi le dernier choix demandé n'a pas été gardé.
    pub error: Option<String>,
}

struct SourceGlobal(Entity<HarnessSourceModel>);

impl Global for SourceGlobal {}

impl HarnessSourceModel {
    /// Le modèle global, créé à la première demande.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<SourceGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| Self { status: None, switching: false, ready: None, error: None });
        cx.set_global(SourceGlobal(entity.clone()));
        // Le client déjà posé fait foi ; avant lui, celui que l'app créera.
        let real = crate::harness::current_harness_client(cx).map_or_else(|| !crate::harness::wants_mock(cx), |client| client.is_real());
        let core = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone());
        if let Some(core) = core.filter(|core| real && core.harness.offers_source()) {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<DevStatus>();
            crate::harness::core::watch_harness_source(&core, move |status| {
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
        }
        entity
    }

    /// Le paquet préparé qui attend sa confirmation, sans créer le modèle.
    pub fn ready_of(cx: &App) -> Option<Ready> {
        cx.try_global::<SourceGlobal>()?.0.read(cx).ready.clone()
    }

    /// L'état connu, sans créer le modèle.
    pub fn status_of(cx: &App) -> Option<&DevStatus> {
        cx.try_global::<SourceGlobal>()?.0.read(cx).status.as_ref()
    }

    /// L'état d'`inser-core` (ou un exemple, dans un essai).
    pub fn on_status(&mut self, status: DevStatus, cx: &mut Context<Self>) {
        self.status = Some(status);
        cx.notify();
    }

    /// Le choix de `source` (réglages, diagnostic) : le paquet se prépare, sans rien prendre ; la
    /// confirmation s'ouvre ensuite, sauf si ce qui tourne est déjà ce choix (il est seulement gardé).
    pub fn choose(source: HarnessSource, cx: &mut App) {
        let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone()) else { return };
        let store = AgentsStore::global(cx);
        Self::global(cx).update(cx, |m, cx| {
            if m.switching || m.status.is_none() {
                return;
            }
            (m.switching, m.error, m.ready) = (true, None, None);
            let prepare = crate::harness::core::prepare_harness_source(&core, source);
            cx.spawn(async move |this, cx| {
                let result = prepare.await;
                let _ = this.update(cx, |m, cx| {
                    let turns = store.read(cx).running_turns();
                    m.switching = false;
                    match result {
                        Ok(prepared) => m.ready = prepared.map(|prepared| Ready { prepared, turns }),
                        Err(reason) => m.error = Some(reason),
                    }
                    m.status = core.harness.dev_status();
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        });
    }

    /// La réponse à la confirmation. Les agents sont recomptés : s'ils ont changé, la confirmation
    /// se met à jour au lieu d'agir, comme pendant une mise à jour de moteur. Une autre version
    /// publiée désignée depuis la préparation la rouvre. Sinon la source est prise et le harness
    /// redémarre, comme pour l'hôte.
    pub fn answer(confirmed: bool, cx: &mut App) {
        let core = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone());
        let store = AgentsStore::global(cx);
        let again = Self::global(cx).update(cx, |m, cx| {
            cx.notify();
            let ready = m.ready.take().filter(|_| confirmed)?;
            let turns = store.read(cx).running_turns();
            if turns != ready.turns || engine_updating(store.read(cx)) {
                m.ready = Some(Ready { turns, ..ready });
                return None;
            }
            let core = core?;
            match core.harness.commit_source(&ready.prepared) {
                Ok(true) => {
                    store.update(cx, |s, cx| s.restart_after_package_change(cx)).detach();
                    m.status = core.harness.dev_status();
                    None
                }
                Ok(false) => Some(ready.prepared.source),
                Err(reason) => {
                    m.error = Some(reason);
                    None
                }
            }
        });
        if let Some(source) = again {
            Self::choose(source, cx);
        }
    }
}

/// Une mise à jour de moteur en cours : le Kernel ne s'arrête pas au milieu.
/// Comptée dès la demande (`EngineOp::Update`), avant que la réponse ne le dise.
pub fn engine_updating(store: &AgentsStore) -> bool {
    store.setup.values().any(|st| {
        st.op == Some(EngineOp::Update)
            || st.program.as_ref().is_some_and(|p| p.updating == Some(true) || p.update.as_ref().is_some_and(|u| u.updating))
    })
}

pub fn updating_reason() -> &'static str {
    tr("An engine is updating: change the harness source once it is done.", "Un moteur se met à jour : change la source du harness une fois fini.")
}

#[cfg(test)]
mod tests;
