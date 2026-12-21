//! Le journal des réservations d'appareils d'une machine (US26).
//!
//! Un dossier par appareil (`<plateforme>-<identifiant en hexadécimal>`), une entrée JSON par
//! génération (`00000000000000000007.json`). Écrire la génération `n` réussit pour un seul
//! écrivain : l'entrée complète est préparée dans un fichier temporaire puis liée sous son nom
//! définitif par `hard_link`, qui échoue si ce nom existe déjà. C'est la comparaison-échange
//! qui rend la réservation exclusive entre sessions et entre instances d'Inser. Seule la plus
//! haute génération fait foi ; une entrée illisible rend l'appareil incertain, jamais libre.
//!
//! À côté de chaque dossier, un verrou consultatif (`<dossier>.lock`, `flock`) : « Éteindre »
//! le tient exclusif pendant toute sa commande et son constat ; chaque geste qui relit puis écrit
//! la réservation le tient partagé le temps de sa relecture et de son écriture. Pris sans attendre,
//! rendu à la fin du garde ([`crate::file_lock::Locked`]) ou à la fermeture de la dernière copie de
//! sa description de fichier : à la mort du processus, ou, pour « Éteindre », à la fin de l'outil
//! d'arrêt qui en tient un duplicata comme entrée standard ([`super::StopLock`]).

use std::fs::TryLockError;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::{AppId, DeviceId, Holder, Platform, Power, StartOrigin};

/// Une réservation détenue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hold {
    pub holder: Holder,
    pub lease_id: u64,
    pub device_name: String,
    pub os_version: String,
    /// État relevé à la réservation.
    pub initial_power: Power,
    pub origin: StartOrigin,
    /// Marque de démarrage notée par une version antérieure pour décider d'un arrêt. Lue et
    /// gardée telle quelle, jamais écrite ni consultée : une nouvelle réservation la laisse vide.
    pub boot_marker: Option<String>,
    /// Ancien champ, même statut que `boot_marker`.
    #[serde(default)]
    pub marker_pending: bool,
    /// L'application ouverte avec accord.
    #[serde(default)]
    pub app: Option<AppId>,
    pub reserved_at: u64,
    pub expires_at: u64,
    /// Libération avec arrêt en cours jusqu'à cette échéance, en secondes Unix. Écrit seulement
    /// par une version antérieure d'Inser : la libération actuelle ne commande pas l'appareil et
    /// ne l'écrit plus (« Éteindre » s'exclut par le verrou de l'appareil). Tant qu'il court, ni
    /// reprise, ni renouvellement, ni libération, ni arrêt : l'instance qui arrête l'appareil est
    /// la seule à pouvoir écrire la suite. Il ne court jamais plus de `LEGACY_MARKER_BOUND`
    /// secondes de temps réel depuis sa première observation par le service. Échu, la relecture le
    /// lève et rend la réservation à son détenteur, comme avant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub releasing_until: Option<u64>,
}

impl Hold {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        holder: Holder,
        lease_id: u64,
        device_name: &str,
        os_version: &str,
        initial_power: Power,
        origin: StartOrigin,
        reserved_at: u64,
        expires_at: u64,
    ) -> Self {
        Self {
            holder,
            lease_id,
            device_name: device_name.into(),
            os_version: os_version.into(),
            initial_power,
            origin,
            boot_marker: None,
            marker_pending: false,
            app: None,
            reserved_at,
            expires_at,
            releasing_until: None,
        }
    }

    /// La même réservation, échéance repoussée, sans rien de ce qu'une version antérieure y avait
    /// laissé pour décider d'un arrêt : marqueur de libération (forcément échu : une libération en
    /// cours n'est jamais renouvelée) et marque de démarrage, connue ou en attente. Effacée sans
    /// condition : aucune lecture de l'appareil ne peut alors la rattacher à un démarrage fait par
    /// l'utilisateur. Une version antérieure ouverte à côté lit « origine incertaine » et ne
    /// propose pas d'arrêt.
    pub fn renewed(&self, expires_at: u64) -> Self {
        Self { expires_at, releasing_until: None, boot_marker: None, marker_pending: false, ..self.clone() }
    }

    /// Porte-t-elle encore de quoi faire décider d'un arrêt par une version antérieure ?
    pub fn inherited(&self) -> bool {
        self.releasing_until.is_some() || self.boot_marker.is_some() || self.marker_pending
    }

    /// Un ancien marqueur de libération avec arrêt court-il encore à `now` ?
    pub fn releasing_at(&self, now: u64) -> bool {
        self.releasing_until.is_some_and(|until| until > now)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedgerEvent {
    Held(Hold),
    Released { by: Holder, at: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    machine: String,
    platform: Platform,
    device: DeviceId,
    generation: u64,
    event: LedgerEvent,
}

/// La plus haute génération d'un appareil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Top {
    /// Jamais réservé : la prochaine génération à écrire.
    Free { next: u64 },
    Released { generation: u64, by: Holder },
    Held { generation: u64, hold: Hold },
    /// Entrée illisible ou d'une autre machine : rien n'est attribué.
    Unreadable,
}

impl Top {
    pub fn next_generation(&self) -> u64 {
        match self {
            Self::Free { next } => *next,
            Self::Released { generation, .. } | Self::Held { generation, .. } => generation + 1,
            Self::Unreadable => u64::MAX,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerWriteError {
    /// Un autre écrivain a pris cette génération.
    Taken,
    Io(String),
}

/// Comment tenir le verrou d'un appareil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LockMode {
    /// Relire puis écrire la réservation : compatible avec les autres gestes, jamais avec un arrêt.
    Shared,
    /// Éteindre : seul, de la revalidation à la fin du constat.
    Exclusive,
}

/// Pourquoi le verrou d'un appareil n'a pas été pris.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LockRefusal {
    /// Un arrêt le tient (exclusif).
    Stopping,
    /// Un autre geste le tient (partagé) : seul un arrêt est refusé.
    InUse,
    Io(String),
}

static NONCE: AtomicU64 = AtomicU64::new(0);

/// Le journal, dans un dossier propre à la machine.
#[derive(Debug, Clone)]
pub struct Ledger {
    dir: PathBuf,
}

impl Ledger {
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Le nom du dossier d'un appareil : l'identifiant ne devient jamais un chemin.
    pub fn device_dir(platform: Platform, device: &DeviceId) -> String {
        let hex: String = device.as_str().bytes().map(|b| format!("{b:02x}")).collect();
        format!("{}-{hex}", platform.slug())
    }

    fn generations(dir: &Path) -> std::io::Result<Vec<u64>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let name = entry?.file_name();
            let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".json")) else { continue };
            if stem.len() == 20 && stem.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(generation) = stem.parse() {
                    out.push(generation);
                }
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    fn file(dir: &Path, generation: u64) -> PathBuf {
        dir.join(format!("{generation:020}.json"))
    }

    fn read_entry(&self, dir: &Path) -> Result<Option<Entry>, ()> {
        // Une génération élaguée entre la liste et la lecture : relire la liste.
        for _ in 0..3 {
            let generations = match Self::generations(dir) {
                Ok(g) => g,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(_) => return Err(()),
            };
            let Some(&top) = generations.last() else { return Ok(None) };
            match std::fs::read(Self::file(dir, top)) {
                Ok(bytes) => {
                    let entry: Entry = serde_json::from_slice(&bytes).map_err(|_| ())?;
                    return if entry.generation == top { Ok(Some(entry)) } else { Err(()) };
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(()),
            }
        }
        Err(())
    }

    /// La plus haute génération de `device`.
    pub fn read(&self, platform: Platform, device: &DeviceId) -> Top {
        let dir = self.dir.join(Self::device_dir(platform, device));
        match self.read_entry(&dir) {
            Ok(None) => Top::Free { next: 1 },
            Ok(Some(entry)) if entry.platform != platform || entry.device != *device => Top::Unreadable,
            Ok(Some(Entry { generation, event: LedgerEvent::Held(hold), .. })) => Top::Held { generation, hold },
            Ok(Some(Entry { generation, event: LedgerEvent::Released { by, .. }, .. })) => Top::Released { generation, by },
            Err(()) => Top::Unreadable,
        }
    }

    /// Écrit la génération `generation`, si personne ne l'a écrite avant.
    pub fn write(&self, machine: &str, platform: Platform, device: &DeviceId, generation: u64, event: LedgerEvent) -> Result<(), LedgerWriteError> {
        if generation == 0 || generation == u64::MAX {
            return Err(LedgerWriteError::Taken);
        }
        let dir = self.dir.join(Self::device_dir(platform, device));
        std::fs::create_dir_all(&dir).map_err(|e| LedgerWriteError::Io(e.to_string()))?;
        let entry = Entry { machine: machine.into(), platform, device: device.clone(), generation, event };
        let bytes = serde_json::to_vec_pretty(&entry).map_err(|e| LedgerWriteError::Io(e.to_string()))?;
        let tmp = dir.join(format!(".tmp-{}-{}", std::process::id(), NONCE.fetch_add(1, Ordering::Relaxed)));
        let written = (|| {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(LedgerWriteError::Io(e.to_string()));
        }
        let linked = std::fs::hard_link(&tmp, Self::file(&dir, generation));
        let _ = std::fs::remove_file(&tmp);
        match linked {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(LedgerWriteError::Taken),
            Err(e) => return Err(LedgerWriteError::Io(e.to_string())),
        }
        // Une génération plus haute écrite entre-temps par un autre : la nôtre ne fait pas foi.
        if Self::generations(&dir).map_err(|e| LedgerWriteError::Io(e.to_string()))?.last() != Some(&generation) {
            return Err(LedgerWriteError::Taken);
        }
        // Élagage : la génération précédente reste lisible pour un lecteur en cours.
        if let Ok(generations) = Self::generations(&dir) {
            for old in generations.into_iter().filter(|g| *g + 1 < generation) {
                let _ = std::fs::remove_file(Self::file(&dir, old));
            }
        }
        Ok(())
    }

    /// Le fichier du verrou d'un appareil : stable, à côté de son dossier, jamais élagué.
    pub(crate) fn lock_path(&self, platform: Platform, device: &DeviceId) -> PathBuf {
        self.dir.join(format!("{}.lock", Self::device_dir(platform, device)))
    }

    fn open_lock(&self, platform: Platform, device: &DeviceId) -> std::io::Result<std::fs::File> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(self.lock_path(platform, device))
    }

    /// Prend le verrou de `device` sans attendre. Ouvert avec `O_CLOEXEC` (Rust, Unix) : un outil
    /// lancé pendant qu'il est tenu n'en garde aucune copie après son `exec`, sauf l'outil d'arrêt
    /// à qui « Éteindre » le donne exprès comme entrée standard ; le garde le rend explicitement
    /// à sa fin.
    pub(crate) fn lock(&self, platform: Platform, device: &DeviceId, mode: LockMode) -> Result<crate::file_lock::Locked, LockRefusal> {
        self.locked_file(platform, device, mode).map(crate::file_lock::Locked::held)
    }

    /// Comme [`lock`](Self::lock), mais le fichier verrouillé est rendu tel quel : l'appelant le
    /// déverrouille lui-même. Pour « Éteindre », qui ne le déverrouille pas si l'outil d'arrêt peut
    /// vivre encore (il garde alors le verrou par sa copie, jusqu'à sa fin).
    pub(crate) fn locked_file(&self, platform: Platform, device: &DeviceId, mode: LockMode) -> Result<std::fs::File, LockRefusal> {
        let file = self.open_lock(platform, device).map_err(|e| LockRefusal::Io(e.to_string()))?;
        let taken = match mode {
            LockMode::Shared => file.try_lock_shared(),
            LockMode::Exclusive => file.try_lock(),
        };
        match taken {
            Ok(()) => Ok(file),
            Err(TryLockError::Error(e)) => Err(LockRefusal::Io(e.to_string())),
            // Partagé refusé : seul un arrêt tient le verrou exclusif.
            Err(TryLockError::WouldBlock) if mode == LockMode::Shared => Err(LockRefusal::Stopping),
            // Exclusif refusé : un arrêt, ou un geste ordinaire en cours. Une sonde partagée les
            // distingue, pour le motif seulement ; elle est rendue aussitôt.
            Err(TryLockError::WouldBlock) => {
                let probe = self.open_lock(platform, device).map_err(|e| LockRefusal::Io(e.to_string()))?;
                match probe.try_lock_shared() {
                    Ok(()) => {
                        drop(crate::file_lock::Locked::held(probe));
                        Err(LockRefusal::InUse)
                    }
                    Err(_) => Err(LockRefusal::Stopping),
                }
            }
        }
    }

    /// Les appareils que `holder` détient encore d'après le journal.
    pub fn held_by(&self, holder: &Holder) -> Vec<(Platform, DeviceId)> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            if let Ok(Some(Entry { platform, device, event: LedgerEvent::Held(hold), .. })) = self.read_entry(&entry.path()) {
                if hold.holder == *holder && entry.file_name().to_str() == Some(Self::device_dir(platform, &device).as_str()) {
                    out.push((platform, device));
                }
            }
        }
        out.sort();
        out
    }
}
