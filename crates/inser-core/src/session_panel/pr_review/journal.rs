//! US16 · Accord explicite après aperçu et journal par profil (T080).
//!
//! Seule voie par laquelle une revue, une réponse, une résolution ou une réouverture peut partir
//! en production ([`execute_consented`]). Dans l'ordre, avant tout effet :
//!
//! 1. un accord ([`Consent`]) donné sur l'aperçu affiché : empreinte SHA-256 de l'action exacte
//!    (compte, PR, base, tête relue, session, profil, verdict, corps, notes et ancrages), lien à
//!    l'aperçu, version de la limite montrée ([`publish_limits`]) et fraîcheur ;
//! 2. le journal du profil local ([`Journal`]) : verrou de la PR et du compte entre fenêtres et
//!    processus, aucune action incertaine sur la PR, aucune action publiée depuis l'aperçu ;
//! 3. l'intention est créée de façon exclusive sur le disque, synchronisée puis relue : un
//!    échec de sauvegarde n'envoie rien, une intention déjà présente n'est jamais renvoyée ;
//! 4. la relecture de la forge (compte, droits, auteur, PR, tête, base, diff ou fil) ;
//! 5. l'état « en cours » est écrit et relu ; seulement alors la commande part, une fois.
//!
//! Après l'effet, la lecture de contrôle rapproche ce qui est réellement publié (un 2xx ne
//! suffit pas) et le reçu est écrit puis relu. S'il ne peut pas l'être, l'entrée reste « en
//! cours » sur le disque : « À vérifier », jamais renvoyée. Restée « préparée », rien n'est parti :
//! [`Journal::ledger`] la rend modifiable, sauf si un autre Inser tient encore la PR.
//! [`recheck_consented`] ne fait que
//! relire ; [`Journal::release_unverified`] ne libère un envoi incertain qu'après
//! [`RELEASE_AFTER_ABSENT_READS`] lectures de contrôle sans trace.
//!
//! GitLab publie une revue brouillon par brouillon. L'identifiant de chacun est écrit ici dès sa
//! création ([`Intent::drafts`]) : une relecture finit de publier ceux-là, et aucun autre.
//!
//! Limite (montrée par [`publish_limits`]) : GitHub vise le SHA relu (`commit_id`) mais ne
//! garantit ni que c'est encore la tête au moment de l'effet, ni un effet unique quand la réponse
//! se perd. Une tête qui bouge juste après l'effet est signalée ([`JournalEntry::head_after`]).
//!
//! Le journal ne contient que l'action publique confirmée : jamais le brouillon privé.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::forge::ForgeKind;
use super::{
    Client, Current, Intent, IntentState, LEDGER_VERSION, Ledger, PublicAction, PublicForge, Refusal, Scope, full_sha,
    rechecked, reconcile, send, settle, verify,
};
use crate::file_lock::Locked;
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

#[cfg(test)]
mod tests;

/// Le dossier du journal dans le dossier du profil.
pub const JOURNAL_DIR: &str = "public-review-journal";
/// Version d'une entrée du journal.
pub const JOURNAL_VERSION: u32 = 1;
/// Version du texte de limite ([`publish_limits`]) ; un accord porte la version montrée.
pub const LIMITS_VERSION: u32 = 2;
/// Durée de validité d'un accord.
pub const CONSENT_TTL_MS: i64 = 15 * 60 * 1000;
/// Lectures de contrôle sans trace exigées pour libérer un envoi incertain.
pub const RELEASE_AFTER_ABSENT_READS: u32 = 2;
/// Taille au plus d'une entrée relue.
const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;

// ---------- accord ----------

/// L'empreinte SHA-256 (hexadécimale) de l'action exacte : tout changement d'un élément la change.
pub fn action_digest(action: &PublicAction) -> String {
    // Ces types se sérialisent toujours (aucune table à clé non textuelle).
    let bytes = serde_json::to_vec(action).unwrap_or_default();
    HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref())
}

/// La limite de GitHub, à montrer dans l'aperçu public avant l'accord ([`LIMITS_VERSION`]).
pub fn publish_limits(scope: &Scope) -> String {
    let sha = scope.short_sha();
    tr_format!(
        "GitHub does not guarantee that {sha} is still current or that the action runs only once. If the reply is lost, Inser checks GitHub without sending again.",
        "GitHub ne garantit ni que {sha} reste la dernière révision, ni que l’action soit unique. Si la réponse se perd, Inser vérifie le résultat sans renvoyer la demande."
    )
}

/// L'accord explicite donné sur un aperçu affiché, gardé dans le journal avec l'intention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Consent {
    /// L'aperçu accepté ; pour une revue, l'identifiant de [`super::ReviewPreview`].
    pub preview_id: String,
    /// [`action_digest`] de l'action affichée.
    pub digest: String,
    pub account: String,
    pub head_sha: String,
    /// La version de la limite montrée avec l'aperçu.
    pub limits_version: u32,
    pub granted_at_ms: i64,
}

impl Consent {
    /// À appeler au clic « Publier », avec l'action affichée dans l'aperçu (pas celle
    /// reconstruite ensuite) et la version de la limite effectivement montrée.
    pub fn grant(preview_id: &str, shown: &PublicAction, limits_version: u32, now_ms: i64) -> Self {
        let scope = shown.scope();
        Self {
            preview_id: preview_id.into(),
            digest: action_digest(shown),
            account: scope.account.clone(),
            head_sha: scope.head_sha.clone(),
            limits_version,
            granted_at_ms: now_ms,
        }
    }

    /// Pourquoi cet accord ne couvre pas cette action maintenant ; `None` : il la couvre.
    pub fn refusal(&self, action: &PublicAction, now_ms: i64) -> Option<Refusal> {
        if self.limits_version != LIMITS_VERSION {
            return Some(Refusal::LimitsNotShown);
        }
        if self.granted_at_ms > now_ms || now_ms - self.granted_at_ms > CONSENT_TTL_MS {
            return Some(Refusal::ConsentExpired);
        }
        let scope = action.scope();
        let preview_ok = !self.preview_id.trim().is_empty()
            && match action {
                PublicAction::Review(p) => p.id == self.preview_id,
                _ => true,
            };
        let exact = self.digest == action_digest(action)
            && self.account.eq_ignore_ascii_case(&scope.account)
            && self.head_sha == scope.head_sha;
        (!preview_ok || !exact).then_some(Refusal::ConsentMismatch)
    }
}

// ---------- entrées ----------

/// Une intention journalisée, avec son accord et son reçu ; une entrée par intention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub version: u32,
    pub profile: String,
    /// [`action_digest`] de `intent.action`, recalculé à chaque lecture.
    pub digest: String,
    pub consent: Consent,
    pub intent: Intent,
    pub begun_at_ms: i64,
    pub updated_at_ms: i64,
    /// La tête de la PR relue juste après une revue publiée, si elle n'est plus le SHA consenti.
    #[serde(default)]
    pub head_after: Option<String>,
}

impl JournalEntry {
    pub fn scope_key(&self) -> String {
        self.intent.action.scope().key()
    }

    /// Envoyée ou peut-être envoyée, sans résultat connu : bloque tout envoi sur la PR.
    pub fn blocks(&self) -> bool {
        self.intent.blocks_resend()
    }

    /// Sans résultat écrit : en route chez un Inser ouvert, ou laissée par un arrêt.
    fn underway(&self) -> bool {
        matches!(self.intent.state, IntentState::Prepared | IntentState::Sending)
    }

    /// La commande est partie (ou a pu partir) vers la forge.
    fn reached_forge(&self) -> bool {
        matches!(
            self.intent.state,
            IntentState::Sending | IntentState::Unknown { .. } | IntentState::Confirmed { .. } | IntentState::Partial { .. }
        )
    }
}

/// L'étape d'écriture, pour la reprise et les tests d'échec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Begin,
    Refuse,
    Sending,
    Draft,
    Settle,
}

fn storage(reason: &str) -> Refusal {
    Refusal::StorageUnavailable(reason.into())
}

fn valid_intent_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

static SEQ: AtomicU64 = AtomicU64::new(0);

// ---------- journal ----------

/// Le journal des actions publiques d'un profil local, partagé par toutes ses fenêtres et ses
/// processus. Écritures atomiques et synchronisées, toujours relues.
#[derive(Debug)]
pub struct Journal {
    root: PathBuf,
    profile: String,
    #[cfg(test)]
    faults: std::sync::Mutex<Vec<Stage>>,
}

/// La PR et le compte réservés pour ce profil, entre processus ; libérés à la fin, explicitement
/// (US50 : une copie du descripteur héritée par un enfant ne garde pas la réservation).
#[derive(Debug)]
pub struct ScopeLock {
    _held: Locked,
}

impl Journal {
    /// Ouvre le journal dans le dossier du profil : chemin absolu, dossier réel (pas un lien),
    /// écriture synchronisée et relue. Sinon : refus, aucune publication possible.
    pub fn open(profile_dir: &Path, profile: &str) -> Result<Self, Refusal> {
        if profile.trim().is_empty() || profile.len() > 200 || profile.chars().any(char::is_control) {
            return Err(storage(tr("no local profile", "aucun profil local")));
        }
        if !profile_dir.is_absolute() {
            return Err(storage(tr("the profile folder is not an absolute path", "le dossier du profil n’est pas un chemin absolu")));
        }
        match fs::symlink_metadata(profile_dir) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(storage(tr("the profile folder is not a real folder", "le dossier du profil n’est pas un vrai dossier"))),
            Err(_) => return Err(storage(tr("the profile folder is missing", "le dossier du profil est absent"))),
        }
        let root = profile_dir.join(JOURNAL_DIR);
        ensure_dir(&root, profile_dir)?;
        ensure_dir(&root.join("entries"), &root)?;
        ensure_dir(&root.join("locks"), &root)?;
        let journal = Self {
            root,
            profile: profile.into(),
            #[cfg(test)]
            faults: std::sync::Mutex::new(Vec::new()),
        };
        journal.probe()?;
        Ok(journal)
    }

    pub fn profile(&self) -> &str {
        &self.profile
    }

    fn entries_dir(&self) -> PathBuf {
        self.root.join("entries")
    }

    fn entry_path(&self, id: &str) -> PathBuf {
        self.entries_dir().join(format!("{id}.json"))
    }

    /// Écrit, synchronise, relit puis retire un fichier d'essai.
    fn probe(&self) -> Result<(), Refusal> {
        let path = self.root.join(format!(".probe-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let fail = || storage(tr("the profile folder cannot be written reliably", "le dossier du profil ne peut pas être écrit de façon fiable"));
        let content = b"inser-public-review-journal";
        let written = (|| -> std::io::Result<Vec<u8>> {
            let mut f = OpenOptions::new().write(true).create_new(true).open(&path)?;
            f.write_all(content)?;
            f.sync_all()?;
            fs::read(&path)
        })();
        let _ = fs::remove_file(&path);
        match written {
            Ok(back) if back == content => sync_dir(&self.root).map_err(|_| fail()),
            _ => Err(fail()),
        }
    }

    /// Toutes les entrées, vérifiées. Une entrée illisible, modifiée, plus récente ou d'un autre
    /// profil bloque tout : elle n'est jamais écrasée.
    pub fn entries(&self) -> Result<Vec<JournalEntry>, Refusal> {
        let unreadable = || storage(tr("the journal cannot be read", "le journal ne peut pas être lu"));
        let mut out = Vec::new();
        for item in fs::read_dir(self.entries_dir()).map_err(|_| unreadable())? {
            let item = item.map_err(|_| unreadable())?;
            let name = item.file_name();
            let Some(name) = name.to_str() else {
                return Err(storage(tr("unexpected file in the journal", "fichier inattendu dans le journal")));
            };
            if name.starts_with('.') {
                continue;
            }
            let Some(id) = name.strip_suffix(".json") else {
                return Err(storage(tr("unexpected file in the journal", "fichier inattendu dans le journal")));
            };
            let entry = self.read_entry(&item.path())?;
            if entry.intent.id != id {
                return Err(storage(tr("a journal entry was altered", "une entrée du journal a été modifiée")));
            }
            out.push(entry);
        }
        out.sort_by(|a, b| (a.begun_at_ms, &a.intent.id).cmp(&(b.begun_at_ms, &b.intent.id)));
        Ok(out)
    }

    /// Les intentions du journal pour l'affichage. Le verrou de la PR dit si un Inser s'en occupe encore : tenu,
    /// l'intention reste telle quelle ; libre, son Inser s'est arrêté ([`Intent::after_restart`]) ; illisible, « À
    /// vérifier ». Rien n'est écrit.
    pub fn ledger(&self) -> Result<Ledger, Refusal> {
        let entries = self.entries()?;
        let mut ledger = Ledger { version: LEDGER_VERSION, ..Ledger::default() };
        for (i, entry) in entries.iter().enumerate() {
            let mut intent = entry.intent.clone();
            if entry.underway() {
                match self.lock_scope(intent.action.scope()) {
                    // Relue sous le verrou : l'autre Inser a pu conclure depuis la première lecture.
                    Ok(_lock) => {
                        intent = self.read_entry(&self.entry_path(&intent.id))?.intent;
                        intent.after_restart();
                    }
                    // Le verrou n'est tenu que pour la dernière action de la PR.
                    Err(Refusal::Busy) if entries[i + 1..].iter().any(|e| e.scope_key() == entry.scope_key()) => intent.after_restart(),
                    Err(Refusal::Busy) => {}
                    Err(_) => {
                        intent.state = IntentState::Unknown {
                            reason: tr("Inser cannot tell whether this action was sent", "Inser ne peut pas savoir si cette action est partie").into(),
                            absent_reads: 0,
                        }
                    }
                }
            }
            if entry.intent.state == IntentState::Prepared && matches!(intent.state, IntentState::Failed { .. }) {
                ledger.unsent.push(intent.id.clone());
            }
            ledger.intents.push(intent);
        }
        Ok(ledger)
    }

    fn read_entry(&self, path: &Path) -> Result<JournalEntry, Refusal> {
        let altered = || storage(tr("a journal entry was altered", "une entrée du journal a été modifiée"));
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() && m.len() <= MAX_ENTRY_BYTES => {}
            _ => return Err(altered()),
        }
        let bytes = fs::read(path).map_err(|_| storage(tr("the journal cannot be read", "le journal ne peut pas être lu")))?;
        let entry: JournalEntry = serde_json::from_slice(&bytes).map_err(|_| altered())?;
        if entry.version > JOURNAL_VERSION {
            return Err(storage(tr("journal from a newer version of Inser", "journal d’une version plus récente d’Inser")));
        }
        if entry.version != JOURNAL_VERSION {
            return Err(altered());
        }
        if entry.profile != self.profile {
            return Err(storage(tr("journal of another profile", "journal d’un autre profil")));
        }
        let digest = action_digest(&entry.intent.action);
        if entry.digest != digest || entry.consent.digest != digest || !valid_intent_id(&entry.intent.id) {
            return Err(altered());
        }
        Ok(entry)
    }

    /// Réserve la PR et le compte pour ce profil, entre fenêtres et processus.
    fn lock_scope(&self, scope: &Scope) -> Result<ScopeLock, Refusal> {
        let digest = HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, scope.key().as_bytes()).as_ref());
        let path = self.root.join("locks").join(format!("{}.lock", &digest[..32]));
        let unavailable = || storage(tr("the journal lock is unavailable", "le verrou du journal est indisponible"));
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).map_err(|_| unavailable())?;
        match file.try_lock() {
            Ok(()) => Ok(ScopeLock { _held: Locked::held(file) }),
            Err(fs::TryLockError::WouldBlock) => Err(Refusal::Busy),
            Err(fs::TryLockError::Error(_)) => Err(unavailable()),
        }
    }

    #[cfg(test)]
    pub(super) fn fail_next(&self, stage: Stage) {
        self.faults.lock().unwrap_or_else(|p| p.into_inner()).push(stage);
    }

    fn fault(&self, stage: Stage) -> Result<(), Refusal> {
        #[cfg(test)]
        {
            let mut faults = self.faults.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(i) = faults.iter().position(|s| *s == stage) {
                faults.remove(i);
                return Err(storage("simulated write failure"));
            }
        }
        let _ = stage;
        Ok(())
    }

    fn write_tmp(&self, entry: &JournalEntry) -> Result<PathBuf, Refusal> {
        let fail = || storage(tr("the journal cannot be written", "le journal ne peut pas être écrit"));
        let bytes = serde_json::to_vec_pretty(entry).map_err(|_| fail())?;
        let tmp = self.entries_dir().join(format!(".{}.{}.{}.tmp", entry.intent.id, std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let written = (|| -> std::io::Result<()> {
            let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()
        })();
        match written {
            Ok(()) => Ok(tmp),
            Err(_) => {
                let _ = fs::remove_file(&tmp);
                Err(fail())
            }
        }
    }

    /// Crée l'entrée de façon exclusive (lien dur : jamais de fichier partiel) puis la relit.
    /// `Err(AlreadySent)` : une entrée de même identifiant existe déjà.
    fn begin(&self, entry: &JournalEntry) -> Result<(), Refusal> {
        self.fault(Stage::Begin)?;
        let tmp = self.write_tmp(entry)?;
        let linked = fs::hard_link(&tmp, self.entry_path(&entry.intent.id));
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(Refusal::AlreadySent),
            Err(_) => return Err(storage(tr("the journal cannot be written", "le journal ne peut pas être écrit"))),
        }
        self.sync_and_reread(entry)
    }

    /// Remplace l'entrée par renommage atomique puis la relit.
    fn update(&self, entry: &JournalEntry, stage: Stage) -> Result<(), Refusal> {
        self.fault(stage)?;
        let target = self.entry_path(&entry.intent.id);
        if !fs::symlink_metadata(&target).is_ok_and(|m| m.is_file()) {
            return Err(storage(tr("the journal entry disappeared", "l’entrée du journal a disparu")));
        }
        let tmp = self.write_tmp(entry)?;
        if fs::rename(&tmp, &target).is_err() {
            let _ = fs::remove_file(&tmp);
            return Err(storage(tr("the journal cannot be written", "le journal ne peut pas être écrit")));
        }
        self.sync_and_reread(entry)
    }

    fn sync_and_reread(&self, entry: &JournalEntry) -> Result<(), Refusal> {
        sync_dir(&self.entries_dir()).map_err(|_| storage(tr("the journal cannot be synchronised", "le journal ne peut pas être synchronisé")))?;
        match self.read_entry(&self.entry_path(&entry.intent.id)) {
            Ok(back) if back == *entry => Ok(()),
            Ok(_) => Err(storage(tr("the saved record does not match", "la trace enregistrée ne correspond pas"))),
            Err(r) => Err(r),
        }
    }

    /// Libère un envoi incertain après [`RELEASE_AFTER_ABSENT_READS`] lectures de contrôle sans
    /// trace, sur décision de l'utilisateur qui a vérifié la forge : l'entrée devient « Non
    /// publié » et n'empêche plus un nouvel aperçu. Aucune commande.
    pub fn release_unverified(&self, intent_id: &str, now_ms: i64) -> Result<Intent, Refusal> {
        let mut entry = self.find(intent_id)?;
        let _lock = self.lock_scope(entry.intent.action.scope())?;
        entry = self.find(intent_id)?;
        match entry.intent.state {
            IntentState::Unknown { absent_reads, .. } if absent_reads >= RELEASE_AFTER_ABSENT_READS => {}
            IntentState::Unknown { .. } | IntentState::Sending => return Err(Refusal::StillUnverified),
            _ => return Ok(entry.intent),
        }
        entry.intent.state = IntentState::Failed {
            reason: tr_format!(
                "No trace on GitHub after {RELEASE_AFTER_ABSENT_READS} checks; released after you checked GitHub",
                "Aucune trace sur GitHub après {RELEASE_AFTER_ABSENT_READS} vérifications ; libérée après ta vérification sur GitHub"
            ),
        };
        entry.updated_at_ms = now_ms;
        self.update(&entry, Stage::Settle)?;
        Ok(entry.intent)
    }

    fn find(&self, intent_id: &str) -> Result<JournalEntry, Refusal> {
        if !valid_intent_id(intent_id) {
            return Err(storage(tr("unknown journal entry", "entrée du journal inconnue")));
        }
        self.entries()?
            .into_iter()
            .find(|e| e.intent.id == intent_id)
            .ok_or_else(|| storage(tr("unknown journal entry", "entrée du journal inconnue")))
    }
}

fn ensure_dir(path: &Path, parent: &Path) -> Result<(), Refusal> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(storage(tr("the journal folder is not a real folder", "le dossier du journal n’est pas un vrai dossier"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(storage(tr("the journal folder cannot be created", "le dossier du journal ne peut pas être créé"))),
            }
            sync_dir(parent).map_err(|_| storage(tr("the journal cannot be synchronised", "le journal ne peut pas être synchronisé")))?;
            match fs::symlink_metadata(path) {
                Ok(m) if m.is_dir() => Ok(()),
                _ => Err(storage(tr("the journal folder is not a real folder", "le dossier du journal n’est pas un vrai dossier"))),
            }
        }
        Err(_) => Err(storage(tr("the journal folder cannot be read", "le dossier du journal ne peut pas être lu"))),
    }
}

/// Synchronise un dossier après création ou renommage (Unix) ; sans objet ailleurs.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        fs::metadata(dir).map(|_| ())
    }
}

// ---------- exécution ----------

/// Lance une action publique confirmée par un accord exact, avec le journal du profil.
///
/// `Err` : rien n'est lancé et l'intention n'a pas changé — déjà envoyée (même identifiant
/// dans ce journal, y compris depuis une autre fenêtre ou un autre processus), PR occupée, ou
/// action précédente incertaine sur la PR ([`Refusal::Unresolved`]). `Ok` : l'intention porte
/// son état final — refusée avant tout effet (contenu éditable, motifs), confirmée, partielle,
/// non publiée (refus vérifié de la forge) ou « À vérifier ».
pub async fn execute_consented(
    forge: &PublicForge<'_>,
    journal: &Journal,
    intent: &mut Intent,
    consent: &Consent,
    current: &Current,
    now_ms: i64,
) -> Result<(), Refusal> {
    if intent.state != IntentState::Prepared {
        return Err(Refusal::AlreadySent);
    }
    let refuse = |intent: &mut Intent, refusal: Refusal| {
        intent.state = IntentState::Refused { refusals: vec![refusal], notes: vec![] };
        Ok(())
    };
    let scope = intent.action.scope().clone();
    if !valid_intent_id(&intent.id) {
        return refuse(intent, storage(tr("invalid action identifier", "identifiant d’action invalide")));
    }
    if scope.session != current.session || scope.profile != current.profile || journal.profile != current.profile {
        return refuse(intent, Refusal::ScopeMismatch);
    }
    if !scope.pr.is_valid() {
        return refuse(intent, Refusal::HostUnsupported);
    }
    if let Err(reason) = forge.consented_gate() {
        return refuse(intent, Refusal::TransportRefused(reason));
    }
    if let Some(r) = consent.refusal(&intent.action, now_ms) {
        return refuse(intent, r);
    }
    let Some(_flight) = forge.take_flight(&scope.key()) else {
        return Err(Refusal::Busy);
    };
    let _lock = match journal.lock_scope(&scope) {
        Ok(lock) => lock,
        Err(Refusal::Busy) => return Err(Refusal::Busy),
        Err(r) => return refuse(intent, r),
    };
    // Sous le verrou : ce que les autres fenêtres et processus ont déjà fait.
    let entries = match journal.entries() {
        Ok(entries) => entries,
        Err(r) => return refuse(intent, r),
    };
    if entries.iter().any(|e| e.intent.id == intent.id) {
        return Err(Refusal::AlreadySent);
    }
    let key = scope.key();
    let same: Vec<&JournalEntry> = entries.iter().filter(|e| e.scope_key() == key).collect();
    if let Some(e) = same.iter().find(|e| e.blocks()) {
        return Err(Refusal::Unresolved(e.intent.forge_url()));
    }
    if same.iter().any(|e| e.reached_forge() && e.begun_at_ms >= consent.granted_at_ms) {
        return refuse(intent, Refusal::StaleConsent);
    }
    // Sur cette PR seulement : deux instances GitLab donnent les mêmes numéros à des notes différentes.
    let claimed: HashSet<String> = same.iter().flat_map(|e| e.intent.claims()).collect();
    let mut entry = JournalEntry {
        version: JOURNAL_VERSION,
        profile: journal.profile.clone(),
        digest: consent.digest.clone(),
        consent: consent.clone(),
        intent: intent.clone(),
        begun_at_ms: now_ms,
        updated_at_ms: now_ms,
        head_after: None,
    };
    // 1. L'intention est sur le disque, relue, avant toute lecture de la forge.
    match journal.begin(&entry) {
        Ok(()) => {}
        Err(Refusal::AlreadySent) => return Err(Refusal::AlreadySent),
        Err(r) => return refuse(intent, r),
    }
    let client = Client { forge };
    // 2. Relire et vérifier la forge juste avant l'effet.
    match verify(&client, &intent.action).await {
        Ok(baseline) => intent.baseline = baseline,
        Err((refusals, notes)) => {
            intent.state = IntentState::Refused { refusals, notes };
            entry.intent = intent.clone();
            // Au pire l'entrée reste « préparée » : rien n'est parti, elle ne bloque rien.
            let _ = journal.update(&entry, Stage::Refuse);
            return Ok(());
        }
    }
    // 3. « En cours » écrit et relu, sinon rien ne part.
    intent.state = IntentState::Sending;
    entry.intent = intent.clone();
    if let Err(r) = journal.update(&entry, Stage::Sending) {
        intent.state = IntentState::Refused { refusals: vec![r], notes: vec![] };
        entry.intent = intent.clone();
        let _ = journal.update(&entry, Stage::Refuse);
        return Ok(());
    }
    // 4. Une seule commande, puis la lecture de contrôle de ce qui est réellement publié.
    let action = intent.action.clone();
    let sent = send(&client, &action, &mut |id| {
        intent.drafts.push(id);
        entry.intent = intent.clone();
        let kept = journal.update(&entry, Stage::Draft);
        if kept.is_err() {
            intent.drafts.pop();
        }
        kept
    }).await;
    let found = reconcile(&client, intent, &claimed, now_ms).await;
    intent.state = settle(sent, found);
    entry.head_after = head_after(&client, intent).await;
    entry.intent = intent.clone();
    entry.updated_at_ms = now_ms;
    // 5. Le reçu est écrit puis relu ; sinon l'entrée reste « en cours » : jamais renvoyée.
    if let Err(r) = journal.update(&entry, Stage::Settle) {
        intent.state = IntentState::Unknown { reason: unsaved(&r), absent_reads: 0 };
    }
    Ok(())
}

/// Relit la forge pour une intention journalisée « en cours » ou « À vérifier », sous le verrou
/// de la PR, puis écrit et relit le reçu. Aucune mutation, sauf sur GitLab la publication des
/// brouillons créés par cette revue ([`Intent::drafts`]). Une intention déjà conclue est rendue
/// telle quelle ; jamais partie, elle est rendue modifiable sans lire la forge.
pub async fn recheck_consented(forge: &PublicForge<'_>, journal: &Journal, intent_id: &str, now_ms: i64) -> Result<Intent, Refusal> {
    let entry = journal.find(intent_id)?;
    if !entry.blocks() && !entry.underway() {
        return Ok(entry.intent);
    }
    let scope = entry.intent.action.scope().clone();
    let Some(_flight) = forge.take_flight(&scope.key()) else {
        return Err(Refusal::Busy);
    };
    let _lock = journal.lock_scope(&scope)?;
    // Un autre processus a pu conclure entre-temps.
    let entries = journal.entries()?;
    let Some(mut entry) = entries.iter().find(|e| e.intent.id == intent_id).cloned() else {
        return Err(storage(tr("unknown journal entry", "entrée du journal inconnue")));
    };
    // Personne ne tient le verrou : sans résultat, c'est un arrêt.
    entry.intent.after_restart();
    if !entry.blocks() {
        return Ok(entry.intent);
    }
    let claimed: HashSet<String> = entries.iter().filter(|e| e.intent.id != intent_id && e.scope_key() == scope.key()).flat_map(|e| e.intent.claims()).collect();
    let mut intent = entry.intent.clone();
    let client = Client { forge };
    intent.state = rechecked(&client, &intent, &claimed, now_ms).await;
    entry.head_after = head_after(&client, &intent).await.or(entry.head_after);
    entry.intent = intent.clone();
    entry.updated_at_ms = now_ms;
    journal.update(&entry, Stage::Settle)?;
    Ok(intent)
}

fn unsaved(r: &Refusal) -> String {
    let reason = match r {
        Refusal::StorageUnavailable(reason) => reason.clone(),
        other => other.text(),
    };
    tr_format!(
        "The result could not be saved locally ({reason}): check on GitHub, it is never sent again",
        "Le résultat n’a pas pu être enregistré localement ({reason}) : vérifie sur GitHub, l’action n’est jamais renvoyée"
    )
}

/// La tête relue juste après une revue publiée, si elle n'est plus le SHA consenti.
async fn head_after(client: &Client<'_, '_>, intent: &Intent) -> Option<String> {
    let forge = client.forge;
    let PublicAction::Review(preview) = &intent.action else { return None };
    if !matches!(intent.state, IntentState::Confirmed { .. } | IntentState::Partial { .. }) {
        return None;
    }
    let scope = &preview.scope;
    if scope.pr.kind() == ForgeKind::GitLab {
        return super::gitlab::head_after(forge, scope).await;
    }
    let v: Value = client.get(&format!("repos/{}/{}/pulls/{}", scope.pr.owner, scope.pr.repo, scope.pr.number)).await.ok()?;
    let head = v["head"]["sha"].as_str().filter(|s| full_sha(s))?.to_ascii_lowercase();
    (head != scope.head_sha).then_some(head)
}
