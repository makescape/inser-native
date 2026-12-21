//! Appareils virtuels (US26, lot 04 « Préparer et vérifier les environnements »).
//!
//! Deux adaptateurs déclarés séparément ([`ios::SimctlAdapter`], [`android::AdbAdapter`])
//! derrière [`DeviceAdapter`] ; un service, [`DeviceBench`], qui seul les commande, et
//! seulement à la demande explicite de l'utilisateur. Rien n'est détecté ni lancé au démarrage
//! d'Inser ; aucune installation, réinitialisation ou prise de contrôle n'est jamais proposée.
//!
//! - **Réservation exclusive** — le journal [`Ledger`] (un dossier par appareil, une entrée par
//!   génération, créée atomiquement) garantit qu'une seule session (profil + session) détient
//!   une cible, même entre deux instances d'Inser de la même machine. Une réservation expirée
//!   n'est jamais reprise implicitement : son détenteur la relit et la renouvelle après avoir
//!   relu l'état réel ; une autre session ne la prend qu'après une décision explicite
//!   ([`DeviceBench::take_over_expired`]) liée à la génération relue.
//! - **Droits bornés à la cible** — chaque effet (démarrer, ouvrir, capturer) exige le bail
//!   courant ([`Lease`]) relu dans le journal, l'état relevé à l'instant, et pour ouvrir un
//!   accord ([`OpenConsent`]) lié à cette cible et cette application déjà présente.
//! - **Libérer ne touche pas l'appareil** — [`DeviceBench::release`] vérifie le bail dans le
//!   journal et publie `Released`, sans commande ni relevé : elle vaut même si l'outil est absent
//!   ou en panne, et l'appareil reste dans l'état où il est. [`DeviceBench::refresh`] relit
//!   l'état de la cible réservée, sans rien démarrer ni arrêter.
//! - **Éteindre, geste distinct et confirmé, simulateur iOS seulement** — [`DeviceBench::shutdown`]
//!   éteint la cible réservée après une confirmation liée au bail, à sa génération, à l'UDID et au
//!   nom montrés ([`StopConsent`]), même si elle a été démarrée ailleurs. Un émulateur Android est
//!   refusé avant tout outil ([`DeviceError::ShutdownNotOffered`]) : l'utilisateur l'éteint depuis
//!   sa propre fenêtre. Le verrou exclusif de l'appareil est pris sans attendre avant la
//!   revalidation et tenu par une tâche du service jusqu'à la fin constatée de l'unique commande
//!   et du constat (échéance absolue [`STOP_BUDGET`], en temps monotone) ; l'outil d'arrêt en
//!   reçoit un duplicata comme entrée standard ([`StopLock`]) et le garde s'il survit à Inser.
//!   Chaque geste qui relit puis écrit la réservation tient ce verrou partagé et est refusé
//!   pendant un arrêt ([`DeviceError::Stopping`]). `Off` constaté : la réservation est rendue ;
//!   sinon elle est gardée, renouvelée.
//! - **Origine** — la réservation garde l'état initial et l'origine du démarrage
//!   ([`StartOrigin`]), pour l'affichage et pour ne jamais relancer un démarrage d'effet inconnu.
//!   Elle n'autorise ni n'interdit l'arrêt.
//! - **Échéances bornées** — une échéance murale (bail, ancien marqueur `releasing_until`) ne vaut
//!   jamais plus que le temps réel compté par cette instance depuis sa première lecture de la
//!   génération, la même pour les deux bornes ([`RESERVATION_TTL`], [`LEGACY_MARKER_BOUND`]) :
//!   reculer l'horloge ne garde pas sans fin la réservation d'une session disparue.
//! - **Capture qualifiée** — [`DeviceShot`] réutilise le cadre RGBA borné d'US25
//!   ([`CapturedFrame`]) et porte sa propre copie de la provenance (machine, plateforme,
//!   appareil, version du système, application et version, orientation observée).
//!
//! Les doublures [`synthetic`] ne servent qu'aux tests et au mode `automation`.

pub mod android;
pub mod ios;
mod ledger;
pub mod raster;
pub mod tools;
#[cfg(any(test, feature = "automation"))]
pub mod synthetic;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::backend::window_capture::{CaptureError, CapturedFrame, UserGesture};
use crate::i18n::tr;
pub use ledger::{Hold, Ledger, LedgerEvent, LedgerWriteError, Top};
use ledger::{LockMode, LockRefusal};

/// Durée d'une réservation sans nouvelle de son détenteur, en secondes. Chaque action la
/// renouvelle ; au-delà, elle doit être relue avant tout réemploi.
pub const RESERVATION_TTL: u64 = 15 * 60;

/// Un ancien marqueur `releasing_until` (version antérieure) ne vaut pas plus que ce temps réel,
/// en secondes, compté par cette instance depuis la première lecture de sa génération : un marqueur lointain
/// peut venir d'un recul d'horloge pendant un vrai arrêt, il n'est donc ni levé aussitôt ni gardé
/// sans fin.
pub const LEGACY_MARKER_BOUND: u64 = 5 * 60;

/// Toute l'opération « Éteindre » (revalidation, commande, constat), en temps monotone.
pub const STOP_BUDGET: Duration = Duration::from_secs(60);

/// La pause entre deux relevés du constat d'arrêt.
pub const STOP_POLL: Duration = Duration::from_secs(1);

/// Plateforme d'un appareil virtuel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ios => "iOS",
            Self::Android => "Android",
        }
    }

    /// Forme courte pour les noms de fichiers et de dossiers.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }

    /// « Éteindre cet appareil » est-il proposé pour cette plateforme ? Seulement le simulateur
    /// iOS : `simctl` nomme la cible par son UDID et l'état relu après coup le confirme.
    pub fn can_shut_down(self) -> bool {
        // Android : `adb` désigne un émulateur par un port réattribuable et son code de fin ne
        // prouve pas l'extinction ; l'utilisateur l'éteint depuis sa propre fenêtre.
        matches!(self, Self::Ios)
    }

    /// Le genre d'appareil virtuel de la plateforme.
    pub fn kind_label(self) -> &'static str {
        match self {
            Self::Ios => tr("iOS Simulator", "Simulateur iOS"),
            Self::Android => tr("Android Emulator", "Émulateur Android"),
        }
    }
}

/// Simulateur, émulateur, ou appareil physique (jamais accepté).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceKind {
    Simulator,
    Emulator,
    Physical,
}

/// Identifiant stable d'un appareil virtuel : UDID du simulateur, nom de l'AVD.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// État d'alimentation relevé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Power {
    Off,
    Booting,
    Running,
    /// Illisible ou transitoire : aucune attribution ni aucun effet.
    Unknown,
}

impl Power {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => tr("Off", "Éteint"),
            Self::Booting => tr("Starting", "Démarrage"),
            Self::Running => tr("Running", "Allumé"),
            Self::Unknown => tr("State unknown", "État inconnu"),
        }
    }
}

/// Un appareil tel que l'adaptateur le relève à l'instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDevice {
    pub platform: Platform,
    pub id: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    /// Version du système (« 17.5 », « 14 ») ; vide si l'adaptateur ne peut la lire éteint.
    pub os_version: String,
    pub power: Power,
    /// Identité du démarrage en cours (date de démarrage relevée) : une capture n'est attribuée
    /// que si l'appareil n'a pas redémarré pendant la prise.
    pub boot_marker: Option<String>,
}

/// Identifiant d'application (bundle iOS, paquet Android).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AppId(String);

impl AppId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Lettres, chiffres, `.`, `_` et `-` seulement : l'identifiant n'est jamais interprété par
    /// un shell (Android le transmet à `adb shell`).
    pub fn is_valid(&self) -> bool {
        !self.0.is_empty() && self.0.len() <= 255 && self.0.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    }
}

/// Une application déjà présente sur l'appareil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub id: AppId,
    pub name: String,
    pub version: Option<String>,
}

/// Disponibilité d'un outil, relevée sans l'exécuter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolState {
    Available,
    Missing,
    /// Plateforme hôte incompatible (simulateur iOS hors macOS).
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStatus {
    pub platform: Platform,
    pub tool: String,
    pub state: ToolState,
    /// Ce que l'outil permet : `tr` anglais/français.
    pub purpose: &'static str,
}

/// Orientation observée sur l'image capturée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orientation {
    Portrait,
    Landscape,
}

impl Orientation {
    pub fn from_frame(width: u32, height: u32) -> Self {
        if width > height { Self::Landscape } else { Self::Portrait }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Portrait => tr("portrait", "portrait"),
            Self::Landscape => tr("landscape", "paysage"),
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
        }
    }
}

/// Le détenteur d'une réservation : un profil de harness et une session.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Holder {
    pub profile: String,
    pub session: String,
}

impl Holder {
    pub fn new(profile: &str, session: &str) -> Self {
        Self { profile: profile.into(), session: session.into() }
    }
}

/// Qui a démarré l'appareil, du point de vue de la réservation : un fait noté à la réservation
/// ou au démarrage, jamais une autorisation d'arrêt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartOrigin {
    /// Éteint à la réservation, pas encore démarré.
    NotStarted,
    /// Déjà allumé à la réservation (utilisateur, autre session, autre outil), ou réservation
    /// reprise.
    StartedElsewhere,
    /// Démarrage demandé par cette session, et constaté. Un fait passé : rien ne dit que
    /// l'appareil n'a pas été relancé depuis.
    ThisSession,
    /// Démarrage demandé dont l'effet est inconnu : jamais relancé.
    Uncertain,
}

/// Le bail d'une réservation : ce que l'interface garde pour agir sur la cible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub platform: Platform,
    pub device: DeviceId,
    pub holder: Holder,
    /// Génération de la réservation initiale : identité du bail, stable aux renouvellements.
    pub lease_id: u64,
}

/// Une réservation relue dans le journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub machine: String,
    pub platform: Platform,
    pub device: DeviceId,
    pub generation: u64,
    pub hold: Hold,
    /// L'état relevé lors de cette lecture.
    pub power: Power,
}

impl Reservation {
    pub fn lease(&self) -> Lease {
        Lease { platform: self.platform, device: self.device.clone(), holder: self.hold.holder.clone(), lease_id: self.hold.lease_id }
    }
}

/// Ce qui est établi de l'application nommée par la provenance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppObservation {
    /// Relevée au premier plan avant et après la prise.
    InFront,
    /// L'adaptateur ne sait pas lire le premier plan : c'est la dernière application ouverte
    /// par la réservation, pas une application observée à l'écran.
    #[default]
    Unverified,
}

/// La provenance copiée dans chaque preuve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub machine: String,
    pub platform: Platform,
    pub device_id: String,
    pub device_name: String,
    pub os_version: String,
    pub app_id: String,
    pub app_name: String,
    pub app_version: Option<String>,
    /// Une preuve sans ce champ (antérieure) est lue « non vérifiée ».
    #[serde(default)]
    pub app_observed: AppObservation,
    pub orientation: Orientation,
    pub width: u32,
    pub height: u32,
    /// Secondes depuis l'époque Unix.
    pub captured_at: u64,
    pub session: String,
}

impl Provenance {
    /// Une ligne lisible : « iOS 17.5 · iPhone 15 · Shop 2.3 · portrait ». Une application qui
    /// n'a pas été relevée au premier plan est suivie de la mention qui le dit : ce résumé est
    /// affiché dans le panneau et sert de description à la pièce jointe.
    pub fn summary(&self) -> String {
        let version = self.app_version.as_deref().map(|v| format!(" {v}")).unwrap_or_default();
        let os = if self.os_version.is_empty() { String::new() } else { format!(" {}", self.os_version) };
        let unverified = match self.app_observed {
            AppObservation::InFront => String::new(),
            AppObservation::Unverified => format!(" · {}", tr("foreground app not verified", "application au premier plan non vérifiée")),
        };
        format!("{}{os} · {} · {}{version} · {}{unverified}", self.platform.label(), self.device_name, self.app_name, self.orientation.label())
    }
}

/// Une capture de la seule cible réservée, avec sa provenance.
#[derive(Debug)]
pub struct DeviceShot {
    pub frame: CapturedFrame,
    pub provenance: Provenance,
}

/// Disponibilité d'un appareil pour une session, relue dans le journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Free,
    Mine,
    HeldByOther,
    /// Expirée chez une autre session : réservable seulement après relecture et décision.
    ExpiredOther,
    Uncertain,
}

/// Un appareil listé, avec l'état de sa réservation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub device: VirtualDevice,
    pub top: Top,
    pub now: u64,
    /// La réservation relue est échue : à son heure murale, ou au temps réel que le service a
    /// compté depuis la première lecture de sa génération ([`RESERVATION_TTL`]).
    pub expired: bool,
}

impl Listed {
    pub fn availability_for(&self, holder: &Holder) -> Availability {
        match &self.top {
            Top::Free { .. } | Top::Released { .. } => Availability::Free,
            Top::Held { hold, .. } if hold.holder == *holder => Availability::Mine,
            Top::Held { hold, .. } if self.expired || hold.expires_at <= self.now => Availability::ExpiredOther,
            Top::Held { .. } => Availability::HeldByOther,
            Top::Unreadable => Availability::Uncertain,
        }
    }
}

/// Le résultat d'une liste : appareils virtuels et refus par plateforme.
#[derive(Debug, Clone, Default)]
pub struct Listing {
    pub devices: Vec<Listed>,
    pub refusals: Vec<(Platform, DeviceError)>,
}

/// Ce qui peut être proposé après un refus. Jamais d'installation, de réinitialisation ni de
/// prise de contrôle implicite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    ChooseAnother,
    CheckAgain,
    /// Reprendre une réservation expirée d'une autre session, après relecture.
    TakeOverExpired { generation: u64 },
    /// Capturer une fenêtre (US25) à la place.
    CaptureWindow,
    AddManually,
}

impl Choice {
    pub fn label(self) -> &'static str {
        match self {
            Self::ChooseAnother => tr("Choose another device", "Choisir un autre appareil"),
            Self::CheckAgain => tr("Check again", "Vérifier de nouveau"),
            Self::TakeOverExpired { .. } => tr("Use this expired reservation", "Reprendre cette réservation expirée"),
            Self::CaptureWindow => tr("Capture a window instead", "Capturer une fenêtre à la place"),
            Self::AddManually => tr("Add an image manually", "Ajouter une image manuellement"),
        }
    }
}

/// Pourquoi une action sur un appareil n'a pas lieu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceError {
    /// Outil requis absent : rien n'est installé.
    ToolMissing { platform: Platform, tool: String },
    /// Plateforme non prise en charge sur cette machine.
    Unsupported(Platform),
    /// Une autre session détient la cible jusqu'à `until` (secondes Unix).
    HeldByOther { until: u64 },
    /// Réservation expirée d'une autre session, à relire avant toute reprise.
    ExpiredHeldByOther { generation: u64 },
    /// Une autre session a réservé à l'instant.
    Contended,
    /// État, journal ou origine illisibles : rien n'est attribué ni commandé.
    Uncertain,
    Physical,
    NotFound,
    /// La réservation n'appartient plus à ce bail (libérée ou reprise ailleurs).
    Lost,
    /// Une libération avec arrêt, lancée par une version antérieure d'Inser, est en cours pour
    /// cette réservation (marqueur `releasing_until` non échu) : rien n'est repris ni écrit.
    Releasing,
    /// Le verrou d'arrêt de cet appareil est tenu (« Éteindre » en cours, ou son outil encore
    /// vivant, ou un descendant qui en a gardé une copie) : rien n'est relu, repris ni écrit.
    Stopping,
    /// Un autre geste tient le verrou de cet appareil : l'arrêt n'est pas lancé.
    InUse,
    /// La réservation a changé (renouvelée, démarrée, ouverte) depuis la confirmation d'arrêt, ou
    /// l'appareil relu ne porte plus le nom montré : aucune commande.
    StaleConsent,
    /// « Éteindre » sur un appareil déjà éteint : aucune commande, réservation gardée.
    AlreadyOff,
    /// « Éteindre » n'est pas proposé pour cette plateforme (émulateur Android) : refusé avant
    /// tout outil, rien n'est envoyé.
    ShutdownNotOffered(Platform),
    NotRunning,
    AlreadyRunning,
    NoApp,
    AppMissing,
    InvalidApp,
    ConsentMismatch,
    /// L'outil n'a pas répondu à temps : l'effet est inconnu, rien n'est relancé.
    Timeout,
    /// L'outil d'arrêt, arrêté de force à son délai, n'a pas fini dans l'attente bornée : il peut
    /// vivre encore et garder le verrou de l'appareil (détail : erreur d'arrêt ou d'attente).
    ToolNotEnded(String),
    Capture(CaptureError),
    /// Échec rapporté par l'outil (extrait court, expurgé).
    Failed(String),
}

impl DeviceError {
    pub fn message(&self) -> String {
        match self {
            Self::ToolMissing { platform, tool } => crate::tr_format!(
                "{tool} isn’t available for the {}. Nothing was installed or changed.",
                "{tool} n’est pas disponible pour le {}. Rien n’a été installé ni modifié.",
                platform.kind_label()
            ),
            Self::Unsupported(platform) => crate::tr_format!("The {} isn’t supported on this computer.", "Le {} n’est pas pris en charge sur cet ordinateur.", platform.kind_label()),
            Self::HeldByOther { .. } => tr(
                "Another session is using this device. It wasn’t taken over.",
                "Une autre session utilise cet appareil. Il n’a pas été repris.",
            )
            .into(),
            Self::ExpiredHeldByOther { .. } => tr(
                "Another session’s reservation expired. Its owner and state were read again; nothing is reused until you decide.",
                "La réservation d’une autre session a expiré. Son détenteur et son état ont été relus ; rien n’est repris sans ta décision.",
            )
            .into(),
            Self::Contended => tr("Another session reserved this device just now.", "Une autre session vient de réserver cet appareil.").into(),
            Self::Uncertain => tr(
                "The device’s owner or state can’t be confirmed. It’s left as it is.",
                "Le détenteur ou l’état de l’appareil ne peut être confirmé. Il est laissé tel quel.",
            )
            .into(),
            Self::Physical => tr("Personal and physical devices aren’t accepted. Choose a simulator or an emulator.", "Les appareils personnels et physiques ne sont pas acceptés. Choisis un simulateur ou un émulateur.")
                .into(),
            Self::NotFound => tr("This device is no longer listed.", "Cet appareil n’est plus listé.").into(),
            Self::Lost => tr(
                "This reservation is no longer yours. Nothing was done to the device.",
                "Cette réservation n’est plus la tienne. Rien n’a été fait sur l’appareil.",
            )
            .into(),
            Self::NotRunning => tr("Start the device first.", "Démarre d’abord l’appareil.").into(),
            Self::AlreadyRunning => tr("The device is already running.", "L’appareil est déjà allumé.").into(),
            Self::NoApp => tr("Open an app first. Only the reserved device is captured.", "Ouvre d’abord une application. Seul l’appareil réservé est capturé.").into(),
            Self::AppMissing => tr(
                "This app isn’t on the device. Nothing was installed.",
                "Cette application n’est pas sur l’appareil. Rien n’a été installé.",
            )
            .into(),
            Self::InvalidApp => tr("This app identifier isn’t valid.", "Cet identifiant d’application n’est pas valide.").into(),
            Self::ConsentMismatch => tr("This approval was for another device or app.", "Cet accord visait un autre appareil ou une autre application.").into(),
            Self::Timeout => tr(
                "The tool didn’t answer in time. Its effect is unknown, so nothing is retried and the device is left as it is.",
                "L’outil n’a pas répondu à temps. Son effet est inconnu : rien n’est relancé et l’appareil reste tel quel.",
            )
            .into(),
            Self::Capture(error) => error.message().into(),
            Self::ToolNotEnded(detail) => {
                let base = tr(
                    "Inser asked the shutdown tool to stop at its time limit, but didn’t see it end after waiting. It may still be running, and keeps the device locked until it ends. To find it, look for a simctl process in Activity Monitor; quit it, then refresh the state.",
                    "Inser a demandé à l’outil d’arrêt de s’arrêter à son délai, mais n’a pas vu sa fin après l’attente. Il tourne peut-être encore, et garde l’appareil verrouillé jusqu’à sa fin. Pour le trouver, cherche un processus simctl dans le Moniteur d’activité ; quitte-le, puis relis l’état.",
                );
                if detail.is_empty() { base.into() } else { crate::tr_format!("{base} Detail: {detail}", "{base} Détail : {detail}") }
            }
            Self::Failed(detail) => crate::tr_format!("The tool reported an error: {detail}", "L’outil a signalé une erreur : {detail}"),
            Self::Releasing => tr(
                "This device is being released and stopped. It wasn’t resumed; check again in a moment.",
                "Cet appareil est en cours de libération et d’arrêt. Il n’a pas été repris ; vérifie de nouveau dans un instant.",
            )
            .into(),
            // Le verrou d'arrêt est tenu : par « Éteindre » en cours (Inser), ou par son outil (ou
            // un descendant qui a gardé son entrée standard) après la mort d'Inser ou une fin non
            // constatée. Le motif dit quoi faire dans tous ces cas.
            Self::Stopping => tr(
                "A shutdown tool is still running for this device. Nothing was done; check again in a moment. If this lasts, a leftover simctl process is holding the device: quit it in Activity Monitor, then check again.",
                "Un outil d’arrêt est encore en cours pour cet appareil. Rien n’a été fait ; vérifie de nouveau dans un instant. Si cela dure, un processus simctl resté actif garde l’appareil : quitte-le dans le Moniteur d’activité, puis vérifie de nouveau.",
            )
            .into(),
            Self::InUse => tr(
                "Another action on this device is in progress. It wasn’t shut down; try again in a moment.",
                "Une autre action sur cet appareil est en cours. Il n’a pas été éteint ; réessaie dans un instant.",
            )
            .into(),
            Self::StaleConsent => tr(
                "The device or its reservation changed since you confirmed. Nothing was sent to the device; refresh the state, then decide again.",
                "L’appareil ou sa réservation a changé depuis ta confirmation. Rien n’a été envoyé à l’appareil ; relis l’état, puis décide de nouveau.",
            )
            .into(),
            Self::AlreadyOff => tr("The device is already off. Nothing was sent; the reservation is kept.", "L’appareil est déjà éteint. Rien n’a été envoyé ; la réservation est gardée.").into(),
            Self::ShutdownNotOffered(_) => tr(
                "Inser doesn’t shut down Android emulators. Nothing was sent; shut it down from its own window, then refresh the state or release the reservation.",
                "Inser n’éteint pas les émulateurs Android. Rien n’a été envoyé ; éteins-le depuis sa propre fenêtre, puis relis l’état ou libère la réservation.",
            )
            .into(),
        }
    }

    /// Ce qui reste possible après ce refus.
    pub fn choices(&self) -> Vec<Choice> {
        let fallback = [Choice::CaptureWindow, Choice::AddManually];
        let mut out = match self {
            Self::ToolMissing { .. } | Self::HeldByOther { .. } | Self::Contended | Self::Uncertain | Self::NotFound | Self::Timeout | Self::Failed(_) | Self::Releasing | Self::Stopping => {
                vec![Choice::ChooseAnother, Choice::CheckAgain]
            }
            Self::ExpiredHeldByOther { generation } => vec![Choice::ChooseAnother, Choice::CheckAgain, Choice::TakeOverExpired { generation: *generation }],
            Self::Unsupported(_) | Self::Physical | Self::Lost => vec![Choice::ChooseAnother],
            _ => Vec::new(),
        };
        if !out.is_empty() {
            out.extend(fallback);
        }
        out
    }
}

/// Opérations qui requièrent un outil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    List,
    Boot,
    Open,
    Capture,
    Stop,
}

pub type DeviceFuture<T> = BoxFuture<'static, Result<T, DeviceError>>;

/// Un adaptateur de plateforme. Ses méthodes ne sont appelées que par [`DeviceBench`], qui
/// vérifie bail, accord et état avant chaque effet.
pub trait DeviceAdapter: Send + Sync {
    fn platform(&self) -> Platform;
    /// Présence des outils requis, sans les exécuter.
    fn tools(&self) -> Vec<ToolStatus>;
    /// L'outil manquant pour `operation`, s'il y en a un.
    fn missing_for(&self, operation: Operation) -> Option<DeviceError>;
    /// Les appareils de cette plateforme, relevés maintenant.
    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>>;
    fn boot(&self, device: &DeviceId) -> DeviceFuture<()>;
    /// Les applications de l'utilisateur déjà présentes.
    fn apps(&self, device: &DeviceId) -> DeviceFuture<Vec<AppInfo>>;
    /// L'application `app` si elle est présente (version relevée maintenant).
    fn app_info(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>>;
    fn launch(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<()>;
    /// L'application au premier plan, relevée maintenant ; `None` si l'adaptateur ne sait pas
    /// la lire.
    fn foreground(&self, _device: &DeviceId) -> DeviceFuture<Option<AppId>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    /// L'écran de cette seule cible.
    fn screenshot(&self, device: &DeviceId) -> DeviceFuture<CapturedFrame>;
    /// Arrêter la cible, dans les bornes propres à l'adaptateur. Libérer ne l'appelle jamais ;
    /// seul « Éteindre », confirmé, passe par [`shutdown_within`](Self::shutdown_within), et
    /// seulement pour une plateforme qui le propose ([`Platform::can_shut_down`]).
    fn shutdown(&self, device: &DeviceId) -> DeviceFuture<()>;
    /// Les appareils, relevés en `budget` au plus pour l'ensemble des appels lancés. Un
    /// adaptateur qui ne la redéfinit pas s'en tient à ses propres bornes ([`list`](Self::list)).
    fn list_within(&self, _budget: Duration) -> DeviceFuture<Vec<VirtualDevice>> {
        self.list()
    }
    /// L'unique commande d'arrêt d'« Éteindre », en `budget` au plus : le futur ne se termine
    /// qu'une fois le processus fini, ou tué puis attendu jusqu'à sa fin. `lock` est un duplicata
    /// du verrou exclusif de l'appareil, à donner comme entrée standard à cette seule commande :
    /// l'outil garde ainsi le verrou tant qu'il vit, même si Inser meurt. Un code de fin nul ne
    /// prouve rien : le service relit l'état jusqu'à `Off`. Un adaptateur qui ne la redéfinit pas
    /// ferme ce duplicata (le verrou reste tenu par le service) et s'en tient à ses bornes.
    fn shutdown_within(&self, device: &DeviceId, _budget: Duration, _lock: StopLock) -> DeviceFuture<()> {
        self.shutdown(device)
    }
}

/// Un duplicata du fichier dont « Éteindre » tient le verrou exclusif (`flock`, attaché à la
/// description de fichier ouverte, donc partagé par ce duplicata). Donné comme entrée standard à
/// l'outil d'arrêt, il garde le verrou tenu tant que l'outil vit, au-delà de la mort d'Inser.
/// Le service ne rend le verrou explicitement qu'après la fin constatée de l'outil.
#[derive(Debug)]
pub struct StopLock(std::fs::File);

impl StopLock {
    /// Le fichier, à passer comme entrée standard de la seule commande d'arrêt.
    pub fn into_file(self) -> std::fs::File {
        self.0
    }
}

/// Accord explicite pour ouvrir `app` sur la cible d'un bail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenConsent {
    lease_id: u64,
    device: DeviceId,
    app: AppId,
}

impl OpenConsent {
    /// À construire dans le gestionnaire du clic de confirmation seulement.
    pub fn confirmed(lease: &Lease, app: &AppId) -> Self {
        Self { lease_id: lease.lease_id, device: lease.device.clone(), app: app.clone() }
    }

    pub fn app(&self) -> &AppId {
        &self.app
    }
}

/// La confirmation d'« Éteindre » : pour cette cible (UDID et nom montrés), ce bail et cette
/// génération relue. Un renouvellement, un démarrage ou une ouverture écrits depuis, ou un nom
/// relu différent, la rendent périmée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopConsent {
    lease_id: u64,
    generation: u64,
    device: DeviceId,
    /// Le nom montré dans la question.
    name: String,
}

impl StopConsent {
    /// À construire dans le gestionnaire du clic de confirmation seulement, depuis la réservation
    /// montrée dans le dialogue.
    pub fn confirmed(reservation: &Reservation) -> Self {
        Self { lease_id: reservation.hold.lease_id, generation: reservation.generation, device: reservation.device.clone(), name: reservation.hold.device_name.clone() }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// L'UDID (ou nom d'AVD) de la cible confirmée.
    pub fn device(&self) -> &DeviceId {
        &self.device
    }

    /// Le nom de la cible montré dans la question.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Ce qu'« Éteindre » a établi, une fois sa commande envoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopOutcome {
    /// `Off` constaté, réservation rendue.
    Released,
    /// `Off` constaté, mais la réservation n'a pas pu être rendue : elle reste à ce bail,
    /// libérable.
    OffKept(Reservation),
    /// `Off` non constaté dans le délai (`Unknown`, cible disparue, toujours allumée, relevé ou
    /// commande en échec) : la réservation est gardée, renouvelée quand l'écriture réussit, pour
    /// relire l'état ou libérer. Aucune seconde commande sans nouveau geste confirmé.
    Unconfirmed { reservation: Reservation, error: Option<DeviceError> },
}

impl StopOutcome {
    pub fn message(&self) -> String {
        match self {
            Self::Released => tr("Device shut down. Reservation released.", "Appareil éteint. Réservation rendue.").into(),
            Self::OffKept(_) => tr(
                "Device shut down, reservation not released. Release it so another session can use it.",
                "Appareil éteint, réservation non libérée. Libère-la pour qu’une autre session puisse l’utiliser.",
            )
            .into(),
            Self::Unconfirmed { error, .. } => {
                let base = tr(
                    "Shutdown not confirmed. The reservation is kept: refresh the state, or release it.",
                    "Arrêt non confirmé. La réservation est gardée : relis l’état ou libère-la.",
                );
                match error {
                    Some(error) => format!("{base} {}", error.message()),
                    None => base.into(),
                }
            }
        }
    }

    /// La réservation gardée, s'il en reste une.
    pub fn reservation(&self) -> Option<&Reservation> {
        match self {
            Self::Released => None,
            Self::OffKept(reservation) | Self::Unconfirmed { reservation, .. } => Some(reservation),
        }
    }
}

/// La réservation est rendue. L'appareil n'a reçu aucune commande : il reste dans l'état où il
/// est, allumé ou éteint, et ce résultat n'en affirme aucun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Released;

impl Released {
    pub fn message(self) -> &'static str {
        tr("Reservation released. Inser did not shut the device down.", "Réservation libérée. Inser n’a pas éteint l’appareil.")
    }
}

/// Horloge en secondes Unix (injectée pour les tests).
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// L'horloge du système.
pub fn system_clock() -> Clock {
    Arc::new(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

/// Le temps monotone du service et la pause entre deux relevés d'un arrêt (injectés pour les
/// tests).
pub trait Pace: Send + Sync {
    /// Le temps écoulé depuis une origine fixe : ne recule jamais, insensible à l'heure murale.
    fn now(&self) -> Duration;
    /// Attendre `duration`. Appelée seulement depuis la tâche propre à un arrêt.
    fn sleep(&self, duration: Duration);
}

struct SystemPace(std::time::Instant);

impl Pace for SystemPace {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Le temps monotone du processus (`Instant`).
pub fn system_pace() -> Arc<dyn Pace> {
    Arc::new(SystemPace(std::time::Instant::now()))
}

/// Première lecture de chaque génération par cette instance, par appareil : la génération et le
/// temps monotone de cette lecture. Le bail et l'ancien marqueur en partent tous deux.
type Sightings = Arc<Mutex<HashMap<(Platform, DeviceId), (u64, Duration)>>>;

/// Le service qui seul commande les adaptateurs.
#[derive(Clone)]
pub struct DeviceBench {
    machine: String,
    adapters: Vec<Arc<dyn DeviceAdapter>>,
    ledger: Ledger,
    clock: Clock,
    pace: Arc<dyn Pace>,
    /// Première lecture de chaque génération, par appareil.
    sightings: Sightings,
}

impl DeviceBench {
    pub fn new(machine: &str, adapters: Vec<Arc<dyn DeviceAdapter>>, ledger: Ledger, clock: Clock) -> Self {
        Self { machine: machine.into(), adapters, ledger, clock, pace: system_pace(), sightings: Sightings::default() }
    }

    /// Remplace le temps monotone et la pause (tests).
    pub fn with_pace(mut self, pace: Arc<dyn Pace>) -> Self {
        self.pace = pace;
        self
    }

    pub fn machine(&self) -> &str {
        &self.machine
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Le temps réel, en secondes, que cette instance a compté depuis sa première lecture de
    /// `generation` (liste, reprise, relecture, quelle que soit l'échéance consultée). Une autre
    /// génération remplace la précédente.
    fn watched(&self, platform: Platform, device: &DeviceId, generation: u64) -> u64 {
        let now = self.pace.now();
        let mut sightings = self.sightings.lock().unwrap_or_else(|e| e.into_inner());
        let seen = sightings.entry((platform, device.clone())).or_insert((generation, now));
        if seen.0 != generation {
            *seen = (generation, now);
        }
        now.saturating_sub(seen.1).as_secs()
    }

    /// Un ancien marqueur de libération avec arrêt court-il pour `hold`, relu à `generation` ? À
    /// son heure murale, mais jamais plus de [`LEGACY_MARKER_BOUND`] secondes de temps réel depuis
    /// la première lecture de la génération.
    fn releasing(&self, platform: Platform, device: &DeviceId, generation: u64, hold: &Hold) -> bool {
        // Lu d'abord : la première lecture compte même si le marqueur est déjà échu à l'heure murale.
        let watched = self.watched(platform, device, generation);
        hold.releasing_at(self.now()) && watched < LEGACY_MARKER_BOUND
    }

    /// La réservation `hold`, relue à `generation`, est-elle échue ? À son heure murale, ou après
    /// [`RESERVATION_TTL`] secondes de temps réel depuis la première lecture de la génération : un recul
    /// d'horloge ne la garde pas sans fin. Échue ne donne aucun droit : une autre session ne la
    /// reprend qu'après une décision explicite liée à la génération relue.
    fn expired(&self, platform: Platform, device: &DeviceId, generation: u64, hold: &Hold) -> bool {
        let watched = self.watched(platform, device, generation);
        hold.expires_at <= self.now() || watched >= RESERVATION_TTL
    }

    /// À renouveler : passée la moitié de sa durée, à l'heure murale ou au temps réel compté.
    fn half_spent(&self, platform: Platform, device: &DeviceId, generation: u64, hold: &Hold) -> bool {
        let watched = self.watched(platform, device, generation);
        hold.expires_at <= self.now() + RESERVATION_TTL / 2 || watched >= RESERVATION_TTL / 2
    }

    /// Le motif d'un verrou refusé.
    fn lock_refused(refusal: LockRefusal) -> DeviceError {
        match refusal {
            LockRefusal::Stopping => DeviceError::Stopping,
            LockRefusal::InUse => DeviceError::InUse,
            LockRefusal::Io(_) => DeviceError::Uncertain,
        }
    }

    /// Le verrou de l'appareil, pris sans attendre.
    fn hold_lock(&self, platform: Platform, device: &DeviceId, mode: LockMode) -> Result<crate::file_lock::Locked, DeviceError> {
        self.ledger.lock(platform, device, mode).map_err(Self::lock_refused)
    }

    /// Le verrou partagé d'un geste qui relit puis écrit la réservation : refusé pendant un arrêt.
    fn shared(&self, platform: Platform, device: &DeviceId) -> Result<crate::file_lock::Locked, DeviceError> {
        self.hold_lock(platform, device, LockMode::Shared)
    }

    fn adapter(&self, platform: Platform) -> Result<&Arc<dyn DeviceAdapter>, DeviceError> {
        self.adapters.iter().find(|a| a.platform() == platform).ok_or(DeviceError::Unsupported(platform))
    }

    fn require(&self, platform: Platform, operation: Operation) -> Result<&Arc<dyn DeviceAdapter>, DeviceError> {
        let adapter = self.adapter(platform)?;
        match adapter.missing_for(operation) {
            Some(error) => Err(error),
            None => Ok(adapter),
        }
    }

    /// Les outils de chaque adaptateur, sans les exécuter.
    pub fn tools(&self) -> Vec<ToolStatus> {
        self.adapters.iter().flat_map(|a| a.tools()).collect()
    }

    /// L'appareil `id` relevé maintenant ; un appareil physique est refusé.
    async fn observe(&self, platform: Platform, id: &DeviceId, operation: Operation) -> Result<VirtualDevice, DeviceError> {
        let adapter = self.require(platform, operation)?;
        let devices = adapter.list().await?;
        let device = devices.into_iter().find(|d| d.id == *id).ok_or(DeviceError::NotFound)?;
        if device.kind == DeviceKind::Physical || device.platform != platform {
            return Err(DeviceError::Physical);
        }
        Ok(device)
    }

    /// [`observe`](Self::observe), en `budget` au plus.
    async fn observe_within(&self, platform: Platform, id: &DeviceId, budget: Duration) -> Result<VirtualDevice, DeviceError> {
        let adapter = self.require(platform, Operation::List)?;
        let devices = adapter.list_within(budget).await?;
        let device = devices.into_iter().find(|d| d.id == *id).ok_or(DeviceError::NotFound)?;
        if device.kind == DeviceKind::Physical || device.platform != platform {
            return Err(DeviceError::Physical);
        }
        Ok(device)
    }

    /// Les appareils virtuels de chaque plateforme, sur geste explicite.
    pub async fn list(&self, _gesture: &UserGesture) -> Listing {
        let now = self.now();
        let mut listing = Listing::default();
        for adapter in &self.adapters {
            let platform = adapter.platform();
            if let Some(error) = adapter.missing_for(Operation::List) {
                listing.refusals.push((platform, error));
                continue;
            }
            match adapter.list().await {
                Ok(devices) => {
                    for device in devices.into_iter().filter(|d| d.kind != DeviceKind::Physical && d.platform == platform) {
                        let top = self.ledger.read(platform, &device.id);
                        let expired = match &top {
                            Top::Held { generation, hold } => self.expired(platform, &device.id, *generation, hold),
                            _ => false,
                        };
                        listing.devices.push(Listed { device, top, now, expired });
                    }
                }
                Err(error) => listing.refusals.push((platform, error)),
            }
        }
        listing
    }

    fn reservation(&self, platform: Platform, device: &DeviceId, generation: u64, hold: Hold, power: Power) -> Reservation {
        Reservation { machine: self.machine.clone(), platform, device: device.clone(), generation, hold, power }
    }

    fn write_hold(&self, platform: Platform, device: &DeviceId, generation: u64, hold: Hold, power: Power) -> Result<Reservation, DeviceError> {
        match self.ledger.write(&self.machine, platform, device, generation, LedgerEvent::Held(hold.clone())) {
            Ok(()) => Ok(self.reservation(platform, device, generation, hold, power)),
            Err(LedgerWriteError::Taken) => Err(DeviceError::Contended),
            Err(LedgerWriteError::Io(_)) => Err(DeviceError::Uncertain),
        }
    }

    fn fresh_origin(device: &VirtualDevice) -> Result<StartOrigin, DeviceError> {
        match device.power {
            Power::Off => Ok(StartOrigin::NotStarted),
            Power::Running | Power::Booting => Ok(StartOrigin::StartedElsewhere),
            Power::Unknown => Err(DeviceError::Uncertain),
        }
    }

    /// Réserve exclusivement `id` pour `holder`, après avoir relu l'état réel et le journal.
    /// Sous le verrou partagé de l'appareil : refusée pendant un arrêt.
    pub async fn reserve(&self, holder: &Holder, platform: Platform, id: &DeviceId) -> Result<Reservation, DeviceError> {
        let _held = self.shared(platform, id)?;
        let device = self.observe(platform, id, Operation::List).await?;
        let now = self.now();
        match self.ledger.read(platform, id) {
            Top::Unreadable => Err(DeviceError::Uncertain),
            Top::Held { hold, generation } if hold.holder == *holder && self.releasing(platform, id, generation, &hold) => Err(DeviceError::Releasing),
            Top::Held { hold, generation } if hold.holder == *holder => {
                if device.power == Power::Unknown {
                    return Err(DeviceError::Uncertain);
                }
                let mut renewed = hold.renewed(now + RESERVATION_TTL);
                renewed.device_name = device.name.clone();
                self.write_hold(platform, id, generation + 1, renewed, device.power)
            }
            Top::Held { hold, generation } if self.expired(platform, id, generation, &hold) => Err(DeviceError::ExpiredHeldByOther { generation }),
            Top::Held { hold, .. } => Err(DeviceError::HeldByOther { until: hold.expires_at }),
            top @ (Top::Free { .. } | Top::Released { .. }) => {
                let origin = Self::fresh_origin(&device)?;
                let next = top.next_generation();
                let hold = Hold::new(holder.clone(), next, &device.name, &device.os_version, device.power, origin, now, now + RESERVATION_TTL);
                self.write_hold(platform, id, next, hold, device.power)
            }
        }
    }

    /// Reprend la réservation expirée d'une autre session, relue à la génération `expected`.
    /// L'origine ne se transmet pas : allumé, l'appareil est noté démarré ailleurs.
    /// Sous le verrou partagé de l'appareil : refusée pendant un arrêt.
    pub async fn take_over_expired(&self, holder: &Holder, platform: Platform, id: &DeviceId, expected: u64) -> Result<Reservation, DeviceError> {
        let _held = self.shared(platform, id)?;
        let device = self.observe(platform, id, Operation::List).await?;
        let now = self.now();
        match self.ledger.read(platform, id) {
            Top::Held { hold, generation } if self.releasing(platform, id, generation, &hold) => Err(DeviceError::Releasing),
            Top::Held { generation, hold } if generation == expected && hold.holder != *holder && self.expired(platform, id, generation, &hold) => {
                let origin = match Self::fresh_origin(&device)? {
                    StartOrigin::NotStarted => StartOrigin::NotStarted,
                    _ => StartOrigin::StartedElsewhere,
                };
                let hold = Hold::new(holder.clone(), generation + 1, &device.name, &device.os_version, device.power, origin, now, now + RESERVATION_TTL);
                self.write_hold(platform, id, generation + 1, hold, device.power)
            }
            Top::Held { hold, .. } if hold.holder == *holder => Err(DeviceError::Contended),
            Top::Held { hold, generation } if !self.expired(platform, id, generation, &hold) => Err(DeviceError::HeldByOther { until: hold.expires_at }),
            Top::Unreadable => Err(DeviceError::Uncertain),
            _ => Err(DeviceError::Contended),
        }
    }

    /// Au retour de la session : relit ses réservations et l'état de chaque appareil, et les
    /// renouvelle. Une réservation reprise ailleurs n'apparaît plus ; une réservation portant
    /// encore le marqueur d'une libération avec arrêt (écrit par une version antérieure) est
    /// refusée (`Releasing`), jamais reprise, jusqu'à `Released` ou l'échéance du marqueur ; un
    /// appareil en cours d'arrêt aussi (`Stopping`).
    pub async fn resume(&self, holder: &Holder) -> Vec<Result<Reservation, (DeviceId, DeviceError)>> {
        let mut out = Vec::new();
        for (platform, device) in self.ledger.held_by(holder) {
            let Top::Held { hold, .. } = self.ledger.read(platform, &device) else { continue };
            let lease = Lease { platform, device: device.clone(), holder: holder.clone(), lease_id: hold.lease_id };
            let held = self.shared(platform, &device);
            let read = match &held {
                Ok(_) => self.current(&lease, Operation::List).await,
                Err(error) => Err(error.clone()),
            };
            drop(held);
            match read {
                Ok((reservation, _)) => out.push(Ok(reservation)),
                Err(DeviceError::Lost) => {}
                Err(error) => out.push(Err((device, error))),
            }
        }
        out
    }

    /// La réservation de `lease` relue, et l'appareil relevé ; une réservation expirée encore
    /// à ce bail est renouvelée après cette relecture. Sous un ancien marqueur de libération non
    /// échu : refusée. Un marqueur échu et la marque de démarrage d'un ancien journal sont effacés
    /// dès cette relecture ([`Hold::renewed`]). Un nom relu différent de celui du journal est écrit
    /// aussitôt : la question d'« Éteindre » montre le nom de la dernière lecture, et une
    /// confirmation donnée sous l'ancien nom est périmée. L'origine est gardée. L'appelant tient le verrou
    /// partagé de l'appareil ([`shared`](Self::shared)) : aucun renouvellement pendant un arrêt.
    async fn current(&self, lease: &Lease, operation: Operation) -> Result<(Reservation, VirtualDevice), DeviceError> {
        let (generation, hold) = match self.ledger.read(lease.platform, &lease.device) {
            Top::Held { generation, hold } if hold.holder == lease.holder && hold.lease_id == lease.lease_id => (generation, hold),
            Top::Unreadable => return Err(DeviceError::Uncertain),
            _ => return Err(DeviceError::Lost),
        };
        if self.releasing(lease.platform, &lease.device, generation, &hold) {
            return Err(DeviceError::Releasing);
        }
        let device = self.observe(lease.platform, &lease.device, operation).await?;
        if device.power == Power::Unknown && self.expired(lease.platform, &lease.device, generation, &hold) {
            return Err(DeviceError::Uncertain);
        }
        let renamed = device.name != hold.device_name;
        if !hold.inherited() && !renamed && !self.half_spent(lease.platform, &lease.device, generation, &hold) {
            return Ok((self.reservation(lease.platform, &lease.device, generation, hold, device.power), device));
        }
        let mut renewed = hold.renewed(self.now() + RESERVATION_TTL);
        renewed.device_name = device.name.clone();
        let reservation = match self.write_hold(lease.platform, &lease.device, generation + 1, renewed, device.power) {
            Err(DeviceError::Contended) => self.renewed_elsewhere(lease, generation, device.power)?,
            written => written?,
        };
        Ok((reservation, device))
    }

    /// Le renouvellement de `lease`, relu à `seen`, a perdu la course : une autre écriture a pris la
    /// génération suivante. Le journal est relu une fois. Si cette écriture renouvelle le même bail
    /// (même détenteur, même bail, génération plus haute, sans ancien marqueur de libération en
    /// cours) — une autre instance du même détenteur, qui a relu la même génération (renommage,
    /// mi-échéance) —, elle vaut la nôtre : la réservation relue est rendue, avec l'état relevé ici.
    /// Sinon (libérée, reprise par une autre session ou sous un autre bail), la perte est constatée :
    /// `Lost`.
    fn renewed_elsewhere(&self, lease: &Lease, seen: u64, power: Power) -> Result<Reservation, DeviceError> {
        match self.ledger.read(lease.platform, &lease.device) {
            Top::Held { generation, hold } if generation > seen && hold.holder == lease.holder && hold.lease_id == lease.lease_id => {
                if self.releasing(lease.platform, &lease.device, generation, &hold) {
                    return Err(DeviceError::Releasing);
                }
                Ok(self.reservation(lease.platform, &lease.device, generation, hold, power))
            }
            Top::Unreadable => Err(DeviceError::Uncertain),
            _ => Err(DeviceError::Lost),
        }
    }

    /// L'écriture qui conclut une commande déjà menée (démarrage, ouverture) : `change` appliqué à
    /// la réservation relue avant la commande, à la génération suivante. Si une autre écriture a
    /// pris cette génération, le journal est relu une fois, comme pour un renouvellement
    /// ([`renewed_elsewhere`](Self::renewed_elsewhere)) : un renouvellement du même bail (autre
    /// instance du même détenteur, renommage relu) reçoit `change` par-dessus, en une seule
    /// écriture, avec ce qu'il a écrit (nom). La commande n'est jamais rejouée. Libérée, reprise
    /// ou sous un autre bail : `Lost` ; une seconde course aussi, sans autre relecture. `change`
    /// reçoit vrai quand une autre écriture est passée pendant la commande.
    fn conclude(&self, lease: &Lease, read: Reservation, power: Power, change: impl Fn(&mut Hold, bool)) -> Result<Reservation, DeviceError> {
        let lost = |e: DeviceError| if e == DeviceError::Contended { DeviceError::Lost } else { e };
        let mut hold = read.hold;
        change(&mut hold, false);
        match self.write_hold(lease.platform, &lease.device, read.generation + 1, hold, power) {
            Err(DeviceError::Contended) => {
                let again = self.renewed_elsewhere(lease, read.generation, power)?;
                let mut hold = again.hold;
                change(&mut hold, true);
                self.write_hold(lease.platform, &lease.device, again.generation + 1, hold, power).map_err(lost)
            }
            written => written.map_err(lost),
        }
    }

    /// Démarre la cible réservée, éteinte, sur geste explicite. Un effet incertain est noté et
    /// n'est jamais relancé.
    /// Sous le verrou partagé, de la relecture à l'écriture : jamais pendant un arrêt.
    pub async fn boot(&self, lease: &Lease, _gesture: &UserGesture) -> Result<Reservation, DeviceError> {
        let adapter = self.require(lease.platform, Operation::Boot)?.clone();
        let _held = self.shared(lease.platform, &lease.device)?;
        let (reservation, device) = self.current(lease, Operation::List).await?;
        match device.power {
            Power::Off => {}
            Power::Running | Power::Booting => return Err(DeviceError::AlreadyRunning),
            Power::Unknown => return Err(DeviceError::Uncertain),
        }
        if reservation.hold.origin == StartOrigin::Uncertain {
            return Err(DeviceError::Uncertain);
        }
        let result = adapter.boot(&lease.device).await;
        let mut hold = reservation.hold.clone();
        let next = reservation.generation + 1;
        match result {
            Ok(()) => {
                // Relevé après la commande pour montrer l'état atteint ; aucune marque n'est
                // retenue : elle ne servait qu'à décider d'un arrêt.
                let seen = self.observe(lease.platform, &lease.device, Operation::List).await.ok();
                let power = seen.map_or(Power::Unknown, |d| d.power);
                let expires_at = self.now() + RESERVATION_TTL;
                self.conclude(lease, reservation, power, |hold, _| {
                    hold.origin = StartOrigin::ThisSession;
                    hold.expires_at = expires_at;
                })
            }
            Err(error @ DeviceError::Timeout) => {
                hold.origin = StartOrigin::Uncertain;
                let _ = self.write_hold(lease.platform, &lease.device, next, hold, Power::Unknown);
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Les applications déjà présentes sur la cible allumée.
    pub async fn apps(&self, lease: &Lease) -> Result<Vec<AppInfo>, DeviceError> {
        let adapter = self.require(lease.platform, Operation::Open)?.clone();
        let _held = self.shared(lease.platform, &lease.device)?;
        let (_, device) = self.current(lease, Operation::Open).await?;
        if device.power != Power::Running {
            return Err(DeviceError::NotRunning);
        }
        adapter.apps(&lease.device).await
    }

    /// Ouvre l'application déjà présente choisie, après l'accord lié à ce bail et à cette app.
    /// Sous le verrou partagé, de la relecture à l'écriture : jamais pendant un arrêt.
    pub async fn open(&self, lease: &Lease, consent: OpenConsent) -> Result<Reservation, DeviceError> {
        if consent.lease_id != lease.lease_id || consent.device != lease.device {
            return Err(DeviceError::ConsentMismatch);
        }
        if !consent.app.is_valid() {
            return Err(DeviceError::InvalidApp);
        }
        let adapter = self.require(lease.platform, Operation::Open)?.clone();
        let _held = self.shared(lease.platform, &lease.device)?;
        let (reservation, device) = self.current(lease, Operation::Open).await?;
        if device.power != Power::Running {
            return Err(DeviceError::NotRunning);
        }
        if adapter.app_info(&lease.device, &consent.app).await?.is_none() {
            return Err(DeviceError::AppMissing);
        }
        adapter.launch(&lease.device, &consent.app).await?;
        let expires_at = self.now() + RESERVATION_TTL;
        self.conclude(lease, reservation, device.power, |hold, raced| {
            // Une autre instance du même bail a écrit pendant cette commande : elle a pu ouvrir une
            // autre application, et laquelle est à l'écran n'est pas établi, même si le journal
            // n'en nomme aucune. La nôtre n'est retenue que s'il la nomme déjà ; sinon la capture
            // demande d'en ouvrir une, plutôt que de porter une fausse provenance.
            let contested = raced && hold.app.as_ref() != Some(&consent.app);
            hold.app = (!contested).then(|| consent.app.clone());
            hold.expires_at = expires_at;
        })
    }

    /// Capture la seule cible réservée, qualifiée par l'état relevé maintenant.
    pub async fn capture(&self, lease: &Lease, _gesture: &UserGesture) -> Result<DeviceShot, DeviceError> {
        let adapter = self.require(lease.platform, Operation::Capture)?.clone();
        let _held = self.shared(lease.platform, &lease.device)?;
        let (reservation, device) = self.current(lease, Operation::Capture).await?;
        if device.power != Power::Running {
            return Err(DeviceError::NotRunning);
        }
        let app_id = reservation.hold.app.clone().ok_or(DeviceError::NoApp)?;
        let front_before = Self::in_front(adapter.as_ref(), &lease.device, &app_id).await?;
        let app = adapter.app_info(&lease.device, &app_id).await?.ok_or(DeviceError::AppMissing)?;
        let frame = adapter.screenshot(&lease.device).await?;
        let front_after = Self::in_front(adapter.as_ref(), &lease.device, &app_id).await?;
        // Relu après la prise : la cible n'a pas changé de détenteur ni redémarré entre-temps.
        let (after, again) = self.current(lease, Operation::Capture).await?;
        if again.boot_marker != device.boot_marker || after.hold.lease_id != reservation.hold.lease_id || again.power != Power::Running {
            return Err(DeviceError::Uncertain);
        }
        let provenance = Provenance {
            machine: self.machine.clone(),
            platform: lease.platform,
            device_id: lease.device.as_str().into(),
            device_name: device.name.clone(),
            os_version: device.os_version.clone(),
            app_id: app.id.as_str().into(),
            app_name: app.name.clone(),
            app_version: app.version.clone(),
            app_observed: if front_before && front_after { AppObservation::InFront } else { AppObservation::Unverified },
            orientation: Orientation::from_frame(frame.width(), frame.height()),
            width: frame.width(),
            height: frame.height(),
            captured_at: self.now(),
            session: lease.holder.session.clone(),
        };
        Ok(DeviceShot { frame, provenance })
    }

    /// `app` est-elle au premier plan ? `true` : relevée ; `false` : premier plan illisible, la
    /// provenance sera marquée non vérifiée. Une autre application (ou l'écran d'accueil) au
    /// premier plan refuse la capture : elle ne lui serait pas attribuable.
    async fn in_front(adapter: &dyn DeviceAdapter, device: &DeviceId, app: &AppId) -> Result<bool, DeviceError> {
        match adapter.foreground(device).await {
            Ok(Some(seen)) if seen == *app => Ok(true),
            Ok(Some(_)) => Err(DeviceError::NoApp),
            // Lecture impossible : rien n'est affirmé, la preuve le dit (`Unverified`).
            Ok(None) | Err(_) => Ok(false),
        }
    }

    /// « Relire l'état » : la réservation relue et l'état de la cible relevé maintenant, sur
    /// geste explicite. Rien n'est démarré ni arrêté ; comme toute action, la relecture renouvelle
    /// une réservation à mi-échéance.
    pub async fn refresh(&self, lease: &Lease, _gesture: &UserGesture) -> Result<Reservation, DeviceError> {
        let _held = self.shared(lease.platform, &lease.device)?;
        let (reservation, _) = self.current(lease, Operation::List).await?;
        Ok(reservation)
    }

    /// Libère la réservation de `lease` : le bail est vérifié dans le journal, puis `Released` est
    /// publié à la génération suivante. Aucun adaptateur n'est appelé : ni relevé, ni commande à
    /// l'appareil, et la libération vaut même si l'outil est absent ou en panne. Une seule
    /// écriture, sans attente : interrompue (session, vue ou Inser fermées), elle a eu lieu
    /// entière ou pas du tout. Un bail perdu (repris, libéré ailleurs) est refusé sans rien écrire.
    /// Sous le verrou partagé : refusée pendant un arrêt, qui rendra lui-même la réservation.
    pub fn release(&self, lease: &Lease) -> Result<Released, DeviceError> {
        let _held = self.shared(lease.platform, &lease.device)?;
        let generation = match self.ledger.read(lease.platform, &lease.device) {
            Top::Held { generation, hold } if hold.holder == lease.holder && hold.lease_id == lease.lease_id => {
                // Ancien marqueur non échu : une version antérieure arrête l'appareil et écrira
                // la suite. Même règle que la reprise.
                if self.releasing(lease.platform, &lease.device, generation, &hold) {
                    return Err(DeviceError::Releasing);
                }
                generation
            }
            Top::Unreadable => return Err(DeviceError::Uncertain),
            _ => return Err(DeviceError::Lost),
        };
        let event = LedgerEvent::Released { by: lease.holder.clone(), at: self.now() };
        match self.ledger.write(&self.machine, lease.platform, &lease.device, generation + 1, event) {
            Ok(()) => Ok(Released),
            Err(LedgerWriteError::Taken) => Err(DeviceError::Lost),
            Err(LedgerWriteError::Io(_)) => Err(DeviceError::Uncertain),
        }
    }

    /// Le temps qui reste avant `deadline` (temps monotone) ; `Timeout` s'il n'en reste plus.
    fn left(&self, deadline: Duration) -> Result<Duration, DeviceError> {
        deadline.checked_sub(self.pace.now()).filter(|left| !left.is_zero()).ok_or(DeviceError::Timeout)
    }

    /// « Éteindre cet appareil », confirmé par `consent` : éteint la cible réservée, même si elle
    /// a été démarrée ailleurs, puis rend la réservation si l'arrêt est constaté. Seulement pour
    /// une plateforme qui le propose ([`Platform::can_shut_down`]) : un émulateur Android est
    /// refusé ici (`ShutdownNotOffered`), avant tout outil, verrou ou lecture.
    ///
    /// Le verrou exclusif de l'appareil est pris ici, sans attendre, avant toute relecture ; s'il
    /// est tenu, refus sans rien envoyer (`Stopping`, `InUse`). L'opération tourne ensuite sur une
    /// tâche propre au service, qui garde le verrou jusqu'à la fin effective de la commande, du
    /// constat et de l'écriture : abandonner le futur rendu (vue fermée, session quittée) ne
    /// l'interrompt pas et ne rend pas le verrou plus tôt. L'outil d'arrêt reçoit un duplicata
    /// du fichier verrouillé comme entrée standard ([`StopLock`]) : si Inser meurt pendant la
    /// commande, le verrou reste tenu jusqu'à la fin de l'outil, puis le système le rend ; aucune
    /// échéance murale n'est écrite. Une demande déjà transmise au service des simulateurs du
    /// système peut encore aboutir après la mort de l'outil.
    ///
    /// L'échéance est absolue, fixée à cet appel : `STOP_BUDGET` en temps monotone. Chaque appel
    /// d'outil reçoit le temps restant ; aucun relevé n'est lancé après l'échéance, et un `Off`
    /// relevé après elle n'est accepté que s'il est constaté par le relevé alors en cours.
    pub fn shutdown(&self, lease: &Lease, consent: StopConsent, _gesture: &UserGesture) -> DeviceFuture<StopOutcome> {
        let refused = |error: DeviceError| -> DeviceFuture<StopOutcome> { Box::pin(std::future::ready(Err(error))) };
        if !lease.platform.can_shut_down() {
            return refused(DeviceError::ShutdownNotOffered(lease.platform));
        }
        if consent.lease_id != lease.lease_id || consent.device != lease.device {
            return refused(DeviceError::ConsentMismatch);
        }
        if let Err(error) = self.require(lease.platform, Operation::Stop).and_then(|_| self.require(lease.platform, Operation::List)) {
            return refused(error);
        }
        let start = self.pace.now();
        let held = match self.ledger.locked_file(lease.platform, &lease.device, LockMode::Exclusive) {
            Ok(file) => StopHeld(Some(file)),
            Err(refusal) => return refused(Self::lock_refused(refusal)),
        };
        let (done, outcome) = futures::channel::oneshot::channel();
        let (bench, lease) = (self.clone(), lease.clone());
        let spawned = std::thread::Builder::new().name("inser-device-stop".into()).spawn(move || {
            let result = futures::executor::block_on(bench.stop_held(&lease, &consent, start, held.file()));
            // Rendu seulement maintenant : outil fini (ou tué puis attendu), constat fait,
            // réservation écrite. Rien d'autre ne le rend avant : fermer un duplicata ne
            // déverrouille pas un `flock`. Outil peut-être vivant (fin non constatée) : la copie
            // d'Inser est seulement fermée, sans déverrouiller ; l'outil garde la sienne, et le
            // verrou, jusqu'à sa fin.
            if tool_may_run(&result) {
                held.close_only();
            } else {
                drop(held);
            }
            let _ = done.send(result);
        });
        // Tâche non lancée : le garde, dans la fermeture abandonnée, est déjà rendu.
        if spawned.is_err() {
            return refused(DeviceError::Uncertain);
        }
        Box::pin(async move { outcome.await.unwrap_or(Err(DeviceError::Uncertain)) })
    }

    /// Sous le verrou exclusif `held` : revalidation du bail, de sa génération, du nom montré et de
    /// l'état, une seule commande (qui reçoit un duplicata de `held`), relevés jusqu'à `Off` avant
    /// `start + STOP_BUDGET`, puis l'écriture.
    async fn stop_held(&self, lease: &Lease, consent: &StopConsent, start: Duration, held: &std::fs::File) -> Result<StopOutcome, DeviceError> {
        let deadline = start + STOP_BUDGET;
        let adapter = self.require(lease.platform, Operation::Stop)?.clone();
        let (platform, id) = (lease.platform, &lease.device);
        let (generation, hold) = match self.ledger.read(platform, id) {
            Top::Held { generation, hold } if hold.holder == lease.holder && hold.lease_id == lease.lease_id => (generation, hold),
            Top::Unreadable => return Err(DeviceError::Uncertain),
            _ => return Err(DeviceError::Lost),
        };
        if self.releasing(platform, id, generation, &hold) {
            return Err(DeviceError::Releasing);
        }
        if generation != consent.generation {
            return Err(DeviceError::StaleConsent);
        }
        let device = self.observe_within(platform, id, self.left(deadline)?).await?;
        // Le nom montré dans la question n'est plus celui de l'appareil relu : renommé, ou un
        // autre appareil sous cet identifiant. Rien n'est envoyé.
        if device.name != consent.name {
            return Err(DeviceError::StaleConsent);
        }
        match device.power {
            Power::Running | Power::Booting => {}
            Power::Off => return Err(DeviceError::AlreadyOff),
            Power::Unknown => return Err(DeviceError::Uncertain),
        }
        // Le duplicata du verrou, pour l'entrée standard de l'outil. Sans lui, pas de commande.
        let lock = held.try_clone().map(StopLock).map_err(|_| DeviceError::Uncertain)?;
        // L'unique commande de ce geste ; le futur se termine avec son processus (tué puis
        // attendu au délai).
        let sent = adapter.shutdown_within(id, self.left(deadline)?, lock).await;
        // L'outil arrêté de force n'a pas fini dans l'attente bornée : il peut vivre encore et
        // agir plus tard. Rien n'est relevé ni constaté : « non confirmé », réservation gardée.
        let running = matches!(sent, Err(DeviceError::ToolNotEnded(_)));
        let mut seen: Result<Power, DeviceError> = Err(DeviceError::Timeout);
        // Aucun relevé lancé après l'échéance ; celui en cours, borné au temps restant, compte.
        while let Some(left) = self.left(deadline).ok().filter(|_| !running) {
            seen = self.observe_within(platform, id, left).await.map(|d| d.power);
            // Une commande en échec : un seul relevé, pour constater un arrêt malgré tout.
            if seen == Ok(Power::Off) || sent.is_err() {
                break;
            }
            match self.left(deadline) {
                Ok(left) => self.pace.sleep(STOP_POLL.min(left)),
                Err(_) => break,
            }
        }
        if seen == Ok(Power::Off) {
            let event = LedgerEvent::Released { by: lease.holder.clone(), at: self.now() };
            return Ok(match self.ledger.write(&self.machine, platform, id, generation + 1, event) {
                Ok(()) => StopOutcome::Released,
                Err(_) => StopOutcome::OffKept(self.reservation(platform, id, generation, hold, Power::Off)),
            });
        }
        // `Unknown`, cible disparue, encore allumée, relevé ou commande en échec : rien n'est
        // constaté. La réservation est gardée et renouvelée pour relire ou libérer.
        let power = seen.as_ref().map_or(Power::Unknown, |p| *p);
        let error = sent.err().or(seen.err());
        let renewed = hold.renewed(self.now() + RESERVATION_TTL);
        let reservation = self.write_hold(platform, id, generation + 1, renewed, power).unwrap_or_else(|_| self.reservation(platform, id, generation, hold, power));
        Ok(StopOutcome::Unconfirmed { reservation, error })
    }
}

/// Le verrou exclusif d'« Éteindre » : rendu explicitement à sa fin (comme
/// [`crate::file_lock::Locked`]), sauf par [`close_only`](Self::close_only).
struct StopHeld(Option<std::fs::File>);

impl StopHeld {
    fn file(&self) -> &std::fs::File {
        self.0.as_ref().expect("verrou d'arrêt tenu")
    }

    /// Ferme la copie d'Inser sans déverrouiller : l'outil d'arrêt, peut-être vivant, garde le
    /// verrou par sa propre copie (la description de fichier partagée) jusqu'à sa fin.
    fn close_only(mut self) {
        drop(self.0.take());
    }
}

impl Drop for StopHeld {
    fn drop(&mut self) {
        // Comme `Locked` : un échec n'a pas de recours, la dernière copie fermée libère le verrou.
        if let Some(file) = self.0.take() {
            let _ = file.unlock();
        }
    }
}

/// L'outil d'arrêt peut-il vivre encore après ce résultat (fin non constatée après son arrêt
/// forcé) ?
fn tool_may_run(result: &Result<StopOutcome, DeviceError>) -> bool {
    matches!(result, Ok(StopOutcome::Unconfirmed { error: Some(DeviceError::ToolNotEnded(_)), .. }))
}

#[cfg(test)]
mod tests;
