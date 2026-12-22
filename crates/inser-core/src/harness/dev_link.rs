//! Le lien de développement avec le dépôt Orcharness voisin, dans une build de debug seulement :
//! « Dev » lance le paquet que `make dev` y construit, « Dernière » celui qu'un Inser publié
//! utilise, comme si le lien n'existait pas.
//!
//! Trois fichiers à côté du binaire de debug, partagés avec `tools/dev-harness.ts` et écrits d'un
//! seul renommage :
//!
//! - `orcharness-dev` : un lien vers le dernier paquet construit avec succès ;
//! - `orcharness-source` : le choix, `dev` ou `latest`. Absent ou illisible : Dev si le lien
//!   existe, sinon Dernière, comme avant ce choix ;
//! - `orcharness-dev.json` : où en est le constructeur ([`DevBuild`]). Une compilation en cours ou
//!   en échec ne touche jamais au lien.
//!
//! Les fichiers sont lus une fois, au premier démarrage du processus : la sélection active vit
//! ensuite en mémoire, et les redémarrages ordinaires la gardent. Une seule action la change, en
//! deux temps : [`HarnessState::prepare_source`] vérifie le paquet fichier par fichier, son
//! protocole, et télécharge Dernière au besoin, sans rien prendre ; puis, sur confirmation,
//! [`HarnessState::commit_source`] la rend active, et la fenêtre redémarre aussitôt. Une version
//! publiée installée entre-temps rouvre la préparation, pour que le nom confirmé soit celui qui
//! démarre. Admis, comme pour le changement d'hôte :
//!
//! - les millisecondes entre le clic et l'arrêt, et un tour que le daemon a admis sans que son
//!   état ait encore atteint la fenêtre ;
//! - Dev choisi sans paquet : le choix se garde, et le constructeur commence la build ;
//! - Dernière préparée puis annulée : ce qui a été téléchargé reste installé comme paquet publié,
//!   comme tout téléchargement du catalogue, sans changer le harness qui tourne ;
//! - une version publiée installée pendant la vérification même de Dernière : elle démarre sous
//!   le nom de la précédente ;
//! - une lecture de maintenance échouée pendant une mise à jour de moteur garde la confirmation
//!   retenue jusqu'à la lecture suivante, ou jusqu'à « Annuler ».
//! `INSER_HARNESS_PACKAGE` prime ; un profil E2E, la préversion et une build de release ignorent
//! tout ceci ([`DevLink::current`]).
use super::{lock, package, HarnessState};
use crate::i18n::tr;
use crate::tr_format;
use serde::Deserialize;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

const LINK: &str = "orcharness-dev";
const CHOICE: &str = "orcharness-source";
const BUILD: &str = "orcharness-dev.json";
/// Le fichier du constructeur porte la fin de sa sortie : petit, borné quand même.
const FILE_LIMIT: u64 = 64 * 1024;
/// Trois petits fichiers relus, tant que l'app de développement tourne.
const POLL: Duration = Duration::from_millis(500);

/// D'où vient le harness d'une build de développement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessSource {
    /// Le paquet du dépôt voisin, modifications locales comprises.
    Dev,
    /// Celui d'un Inser publié : épinglé, du catalogue ou installé à la main.
    Latest,
}

impl HarnessSource {
    /// Son nom, tel que l'interface le dit.
    pub fn name(self) -> &'static str {
        match self {
            HarnessSource::Dev => "Dev",
            HarnessSource::Latest => tr("Latest", "Dernière"),
        }
    }

    fn word(self) -> &'static str {
        match self {
            HarnessSource::Dev => "dev",
            HarnessSource::Latest => "latest",
        }
    }
}

/// Où en est le constructeur du dépôt voisin (`orcharness-dev.json`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevBuild {
    pub state: BuildState,
    /// La build produite (`0.0.2+a161c85.dirty.…`) ; absente tant qu'elle n'est pas connue.
    #[serde(default)]
    pub build: Option<String>,
    #[serde(default)]
    pub revision: String,
    /// Le dépôt voisin avait des modifications non validées.
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub ended_at: Option<i64>,
    #[serde(default)]
    pub package: Option<PathBuf>,
    /// La fin de la sortie d'une compilation en échec.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BuildState {
    Building,
    Ready,
    Failed,
}

/// Le harness qui tourne, vu d'une build de développement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevRunning {
    pub source: HarnessSource,
    pub build: String,
    /// Construit avec des modifications locales du dépôt voisin.
    pub dirty: bool,
}

/// Ce que la fenêtre montre du lien de développement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevStatus {
    pub choice: HarnessSource,
    /// La source de la sélection active, celle que les démarrages prennent.
    pub active: HarnessSource,
    /// La build du paquet lié ; `None` : rien n'a encore été construit (ou son manifeste est
    /// illisible), et `linked` dit si le lien existe.
    pub build: Option<String>,
    pub linked: bool,
    pub builder: Option<DevBuild>,
    pub running: Option<DevRunning>,
    /// Les fichiers désignent autre chose que la sélection active (une nouvelle build Dev) : sa
    /// source, que l'action « utiliser » prendrait.
    pub waiting: Option<HarnessSource>,
    /// Pourquoi la source du dernier démarrage ne sert pas les sessions.
    pub trouble: Option<(HarnessSource, Trouble)>,
}

/// Ce qui empêche un harness lancé de servir les sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// Le profil a été écrit par une version plus récente : le Kernel refuse d'ouvrir le journal,
    /// sans y toucher, et le dit ainsi.
    NewerProfile(String),
    /// Il répond en se disant indisponible, pour cette raison.
    Unavailable(String),
    /// Bash sert les sessions, mais pas le Kernel à côté, qui sert les réglages.
    Settings(String),
}

/// Le refus d'un journal plus récent, tel que le Kernel l'écrit avant de s'arrêter
/// (`journal schema 2 is newer than this version`), dans la fin de son journal ou sa raison.
const NEWER_JOURNAL: &str = "is newer than this version";

impl Trouble {
    fn of(reason: &str) -> Self {
        match Self::newer_profile(reason) {
            Some(newer) => newer,
            None => Trouble::Unavailable(reason.to_owned()),
        }
    }

    fn newer_profile(text: &str) -> Option<Self> {
        let line = text.lines().rev().find(|line| line.contains("journal schema") && line.contains(NEWER_JOURNAL))?;
        Some(Trouble::NewerProfile(line.split_once("journal schema").map_or(line.to_owned(), |(_, rest)| format!("journal schema{rest}"))))
    }
}

/// Le paquet qu'un démarrage prendrait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Selected {
    Dev(PathBuf),
    Latest,
}

impl Selected {
    fn source(&self) -> HarnessSource {
        match self {
            Selected::Dev(_) => HarnessSource::Dev,
            Selected::Latest => HarnessSource::Latest,
        }
    }
}

/// La sélection active, et ce que son dernier démarrage a dit.
#[derive(Default)]
pub(super) struct Seen {
    /// Lue des fichiers au premier démarrage, puis changée par [`HarnessState::set_source`] seule.
    active: Option<Selected>,
    /// Ce que le dernier démarrage a lancé, ou tenté.
    started: Option<Selected>,
    trouble: Option<Trouble>,
}

/// La fenêtre qui suit le lien, et ce qu'elle en a reçu en dernier.
pub(super) type Watcher = (crate::Sink<DevStatus>, Option<DevStatus>);

/// Le dossier du binaire de debug, où vivent les fichiers du lien.
#[derive(Debug, Clone)]
pub struct DevLink {
    dir: PathBuf,
}

impl DevLink {
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Le lien de ce processus ; `None` hors d'une build de debug lancée depuis `<cible>/debug`.
    pub(super) fn current() -> Option<Self> {
        #[cfg(all(debug_assertions, unix, not(test)))]
        if !crate::LOCAL_PREVIEW && package::local_dir().is_none() && std::env::var_os("INSER_E2E_ROOT").is_none() {
            let exe = std::env::current_exe().ok()?;
            return exe.parent().filter(|dir| dir.ends_with("debug")).map(Self::at);
        }
        None
    }

    /// Au plus [`FILE_LIMIT`] octets : un fichier plus gros n'est pas du constructeur.
    fn read(&self, file: &str) -> Option<String> {
        let mut text = String::new();
        std::fs::File::open(self.dir.join(file)).ok()?.take(FILE_LIMIT + 1).read_to_string(&mut text).ok()?;
        (text.len() as u64 <= FILE_LIMIT).then_some(text)
    }

    /// Le paquet désigné, même s'il a disparu : le contrôle le dira.
    fn package(&self) -> Option<PathBuf> {
        std::fs::read_link(self.dir.join(LINK)).ok().map(|target| self.dir.join(target))
    }

    fn choice(&self) -> HarnessSource {
        match self.read(CHOICE).as_deref().map(str::trim) {
            Some("dev") => HarnessSource::Dev,
            Some("latest") => HarnessSource::Latest,
            _ if self.package().is_some() => HarnessSource::Dev,
            _ => HarnessSource::Latest,
        }
    }

    /// Dev sans paquet construit : Dernière tourne en attendant, plutôt que rien.
    fn selected_for(&self, choice: HarnessSource) -> Selected {
        match (choice, self.package()) {
            (HarnessSource::Dev, Some(dir)) => Selected::Dev(dir),
            _ => Selected::Latest,
        }
    }

    pub(super) fn selected(&self) -> Selected {
        self.selected_for(self.choice())
    }

    fn write(&self, choice: HarnessSource) -> Result<(), String> {
        crate::catalog::write_pointer(&self.dir, CHOICE, &format!("{}\n", choice.word()))
            .map_err(|e| format!("{} : {e}", self.dir.join(CHOICE).display()))
    }

    fn builder(&self) -> Option<DevBuild> {
        serde_json::from_str(&self.read(BUILD)?).ok()
    }
}

fn dirty(build: &str) -> bool {
    build.contains(".dirty")
}

/// Le refus du paquet lié, avec la sortie : l'app n'est jamais laissée sans marche à suivre.
fn unusable(dir: &Path, reason: &str) -> String {
    tr_format!(
        "The dev package cannot be used: {reason} ({}). Rebuild it with make dev-harness, or choose Latest under Harness source in Settings › Application.",
        "Le paquet Dev est inutilisable : {reason} ({}). Reconstruis-le avec make dev-harness, ou choisis Dernière dans Source du harness, Réglages › Application.",
        dir.display()
    )
}

/// Le paquet lié, contrôlé comme celui de `INSER_HARNESS_PACKAGE` avant chaque lancement.
pub(super) fn verified(dir: &Path) -> Result<package::Installed, String> {
    package::checked_local(dir).map_err(|e| unusable(dir, &e))
}

/// Un paquet vérifié (et téléchargé), pas encore pris : la confirmation le prendra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSource {
    pub source: HarnessSource,
    pub build: String,
    selected: Selected,
    /// Dernière : le paquet publié désigné (`current.txt`) quand la préparation l'a lu.
    published: Option<String>,
}

impl PreparedSource {
    /// Dernière, pour les tests des vues ; le démarrage la vérifie de toute façon.
    #[doc(hidden)]
    pub fn latest(build: &str) -> Self {
        Self { source: HarnessSource::Latest, build: build.to_owned(), selected: Selected::Latest, published: None }
    }
}

impl HarnessState {
    /// Remplace le lien de ce processus (essais).
    pub fn declare_dev_link(&self, link: DevLink) {
        *lock(&self.dev) = Some(link);
    }

    pub(super) fn dev_link(&self) -> Option<DevLink> {
        lock(&self.dev).clone()
    }

    /// Une build de développement qui offre le choix de la source du harness.
    pub fn offers_source(&self) -> bool {
        lock(&self.dev).is_some()
    }

    /// Ce qu'un démarrage prend : la sélection active, lue des fichiers la première fois.
    pub(super) fn select_source(&self) -> Option<Selected> {
        let link = self.dev_link()?;
        let mut seen = lock(&self.dev_seen);
        seen.trouble = None;
        let selected = seen.active.get_or_insert_with(|| link.selected()).clone();
        seen.started = Some(selected.clone());
        Some(selected)
    }

    /// Le service en arrière-plan est un nouveau processus : il lit les fichiers, et la fenêtre, qui
    /// le rejoindra, adopte la même sélection.
    pub(super) fn adopt_files(&self) {
        if let Some(link) = self.dev_link() {
            lock(&self.dev_seen).active = Some(link.selected());
        }
    }

    /// La sélection active ; avant le premier démarrage, celle des fichiers.
    fn active(&self) -> Option<Selected> {
        let link = self.dev_link()?;
        lock(&self.dev_seen).active.clone().or_else(|| Some(link.selected()))
    }

    /// Le harness répond : en se disant indisponible (`reason`), ou non.
    pub(super) fn note_unavailable(&self, reason: Option<&str>) {
        lock(&self.dev_seen).trouble = reason.map(Trouble::of);
    }

    /// Un Kernel arrêté au démarrage : la fin de son journal dit s'il a refusé le profil.
    pub(super) fn note_stopped(&self, tail: Option<&str>) {
        lock(&self.dev_seen).trouble = tail.and_then(Trouble::newer_profile);
    }

    /// Le Kernel à côté de Bash ne sert pas les réglages : sa raison, ou celle de son journal.
    pub(super) fn note_settings(&self, reason: &str, tail: Option<&str>) {
        let newer = tail.and_then(Trouble::newer_profile).or_else(|| Trouble::newer_profile(reason));
        let reason = match newer {
            Some(Trouble::NewerProfile(newer)) => newer,
            _ => reason.to_owned(),
        };
        lock(&self.dev_seen).trouble = Some(Trouble::Settings(reason));
    }

    /// Le paquet imposé à ce processus : `INSER_HARNESS_PACKAGE`, sinon celui du lien choisi.
    pub(super) fn local_dir(&self) -> Option<PathBuf> {
        package::local_dir().or_else(|| match self.active()? {
            Selected::Dev(dir) => Some(dir),
            Selected::Latest => None,
        })
    }

    /// Le paquet est imposé : par la variable, la préversion ou le lien choisi.
    pub(super) fn local(&self) -> bool {
        package::local() || self.local_dir().is_some()
    }

    /// Le catalogue n'a rien à remplacer : paquet imposé, ou harness de développement encore en
    /// marche alors que Dernière vient d'être choisie.
    pub(super) fn outside_catalog(&self) -> bool {
        self.local() || lock(&self.package).as_ref().is_some_and(|p| p.source == "local")
    }

    /// [`package::probe`], lien de développement compris.
    pub(super) fn probe(&self, root: &Path) -> Result<package::Installed, String> {
        match self.local_dir() {
            Some(dir) => package::inspect_local(&dir),
            None => package::probe(root),
        }
    }

    pub fn dev_status(&self) -> Option<DevStatus> {
        let link = self.dev_link()?;
        let (builder, dir) = (link.builder(), link.package());
        let active = self.active()?;
        let running = lock(&self.package).clone().filter(|_| self.running().is_ok()).map(|p| DevRunning {
            source: if p.source == "local" { HarnessSource::Dev } else { HarnessSource::Latest },
            dirty: p.source == "local" && dirty(&p.build),
            build: p.build,
        });
        let selected = link.selected();
        Some(DevStatus {
            choice: link.choice(),
            active: active.source(),
            build: dir.as_deref().and_then(package::declared_build),
            linked: dir.is_some(),
            builder,
            running,
            // Dev choisi sans paquet n'attend pas Dernière : la build active reste jusqu'au suivant.
            waiting: (selected != active && selected.source() == link.choice()).then(|| selected.source()),
            trouble: lock(&self.dev_seen).trouble.clone().map(|trouble| (active.source(), trouble)),
        })
    }

    /// Envoie l'état du lien à la fenêtre s'il a changé.
    fn publish_source(&self) {
        let Some(status) = self.dev_status() else { return };
        let mut watcher = lock(&self.dev_watcher);
        let Some((sink, last)) = watcher.as_mut().filter(|(_, last)| last.as_ref() != Some(&status)) else { return };
        *last = Some(status.clone());
        let sink = Arc::clone(sink);
        drop(watcher);
        sink(status);
    }

    /// Le paquet de `choice` (pour Dev, sa dernière build), vérifié et téléchargé au besoin, sans
    /// rien prendre ni redémarrer. `None` : ce qui tourne est déjà ce choix (ou Dev, sans build
    /// plus récente), et seul le choix se garde.
    pub(super) fn prepare_source(&self, choice: HarnessSource) -> Result<Option<PreparedSource>, String> {
        let link = self.dev_link().ok_or_else(|| {
            tr("This build of Inser has no dev harness.", "Cette version d'Inser n'a pas de harness de développement.").to_owned()
        })?;
        let selected = link.selected_for(choice);
        let started = lock(&self.dev_seen).started.clone();
        let dev_kept = choice == HarnessSource::Dev && link.package().is_none() && started.as_ref().is_some_and(|s| s.source() == choice);
        if started.as_ref() == Some(&selected) || dev_kept {
            link.write(choice)?;
            self.publish_source();
            return Ok(None);
        }
        self.bound_mode()?;
        let build = self.check_source(&selected)?;
        let published = (selected == Selected::Latest).then(|| self.packages_dir().ok().and_then(|root| package::current_name(&root))).flatten();
        Ok(Some(PreparedSource { source: choice, build, selected, published }))
    }

    /// La sélection préparée devient active et le choix est gardé : le redémarrage qui suit la
    /// prend. `false` : une autre version publiée est désignée depuis, rien n'est pris.
    pub fn commit_source(&self, prepared: &PreparedSource) -> Result<bool, String> {
        let link = self.dev_link().ok_or_else(|| tr("This build of Inser has no dev harness.", "Cette version d'Inser n'a pas de harness de développement.").to_owned())?;
        self.bound_mode()?;
        if prepared.selected == Selected::Latest && package::current_name(&self.packages_dir()?) != prepared.published {
            return Ok(false);
        }
        link.write(prepared.source)?;
        lock(&self.dev_seen).active = Some(prepared.selected.clone());
        self.publish_source();
        Ok(true)
    }

    /// « Continuer » choisi, ou un service en arrière-plan qui tient le profil : la source ne change
    /// pas, comme l'hôte.
    pub fn bound_mode(&self) -> Result<(), String> {
        self.service_released()?;
        let (dir, profile) = self.service_paths()?;
        match super::service::read_mode(&dir, &profile)? {
            super::service::Mode::Bound => Ok(()),
            super::service::Mode::Persistent => Err(tr(
                "Keep running is chosen: choose Stop with Inser to change the harness source.",
                "« Continuer » est choisi : choisis « S'arrêter avec Inser » pour changer la source du harness.",
            ).into()),
        }
    }

    fn check_source(&self, selected: &Selected) -> Result<String, String> {
        match selected {
            Selected::Dev(dir) => verified(dir).map(|p| p.build),
            Selected::Latest => {
                let channel = *lock(&self.channel);
                package::ensure_with(&self.packages_dir()?, channel, &self.source, &mut |_| !self.closing.load(Ordering::SeqCst))
                    .map(|p| p.build)
                    .map_err(|e| tr_format!(
                        "The published harness cannot be used: {}",
                        "Le harness publié est inutilisable : {}",
                        super::message(&e)
                    ))
            }
        }
    }
}

/// Suit le lien de développement : `on_status` reçoit l'état tout de suite, puis à chaque
/// changement (choix, paquet, constructeur, harness lancé). Sans lien, rien n'est jamais envoyé.
pub fn harness_source_watch(state: &Arc<HarnessState>, on_status: crate::Sink<DevStatus>) {
    if !state.offers_source() {
        return;
    }
    let first = lock(&state.dev_watcher).replace((on_status, None)).is_none();
    state.publish_source();
    if !first {
        return;
    }
    let weak = Arc::downgrade(state);
    let wake = Arc::clone(&state.wake);
    std::thread::spawn(move || loop {
        let (closing, signal) = &*wake;
        let waited = signal.wait_timeout_while(lock(closing), POLL, |closing| !*closing).unwrap_or_else(|p| p.into_inner());
        if *waited.0 {
            return;
        }
        drop(waited);
        match weak.upgrade() {
            Some(state) => state.publish_source(),
            None => return,
        }
    });
}

/// [`HarnessState::prepare_source`] hors du fil de la fenêtre.
pub async fn harness_source_prepare(state: &Arc<HarnessState>, choice: HarnessSource) -> Result<Option<PreparedSource>, String> {
    let state = Arc::clone(state);
    super::blocking(move || state.prepare_source(choice)).await
}

#[cfg(all(test, unix))]
mod tests;
