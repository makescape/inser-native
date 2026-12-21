//! Le registre durable des règles et occurrences, dans un dossier privé du service.
//!
//! | Chemin | Rôle |
//! |---|---|
//! | `registry.json` | Format et profil auquel le registre appartient. |
//! | `schedule.lock` | Verrou exclusif de l'unique écrivain. |
//! | `rules/<id>.json` | Une règle, ses versions immuables et ses compteurs (remplacement atomique). |
//! | `slots/<id>/<AAAAMMJJTHHMM>.json` | Une occurrence. Créée d'un lien atomique : un créneau déjà pris n'est jamais réservé deux fois. |
//! | `journal.jsonl` | Le journal explicatif, en ajout ; `journal.1.jsonl` garde le précédent au-delà de 4 Mio. |
//! | `engine.json` | L'instant du dernier réveil du moteur. |
use super::{JournalEntry, Occurrence, Outcome, Rule, Snapshot, same_path, valid_id};
use crate::file_lock::Locked;
use crate::i18n::tr;
use crate::tr_format;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};

const FORMAT: u32 = 1;
const HEADER: &str = "registry.json";
const LOCK: &str = "schedule.lock";
const RULES: &str = "rules";
const SLOTS: &str = "slots";
const JOURNAL: &str = "journal.jsonl";
const JOURNAL_OLD: &str = "journal.1.jsonl";
const ENGINE: &str = "engine.json";
const FILE_MAX: u64 = 1024 * 1024;
const JOURNAL_MAX: u64 = 4 * 1024 * 1024;
/// Entrées du journal rendues à une lecture.
const JOURNAL_READ: usize = 1000;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    format: u32,
    profile: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EngineState {
    #[serde(default)]
    pub last_tick_ms: Option<i64>,
}

fn unreadable(path: &Path, e: impl std::fmt::Display) -> String {
    tr_format!("Could not read {}: {e}", "Lecture impossible de {} : {e}", path.display())
}

fn unwritable(path: &Path, e: impl std::fmt::Display) -> String {
    tr_format!("Could not write {}: {e}", "Écriture impossible de {} : {e}", path.display())
}

/// Un dossier ordinaire, à cet utilisateur, fermé au groupe et aux autres.
fn check_private_dir(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| unreadable(path, e))?;
    let mut private = meta.is_dir();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        private &= meta.mode() & 0o077 == 0;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY : geteuid ne lit que l'identité du processus.
        private &= meta.uid() == unsafe { libc::geteuid() };
    }
    if !private {
        return Err(tr_format!(
            "{} is not private to this user. Nothing was read or started.",
            "{} n'est pas privé à cet utilisateur. Rien n'a été lu ni lancé.",
            path.display()
        ));
    }
    Ok(())
}

fn create_private_dir(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|e| unwritable(path, e))?;
    check_private_dir(path)
}

fn private_new() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
}

/// Lit un petit fichier ordinaire et privé ; `None` s'il est absent.
fn read_small(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(path, e)),
    };
    let mut ok = meta.is_file();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        ok &= meta.mode() & 0o077 == 0;
    }
    if !ok {
        return Err(tr_format!("{} is not a private regular file.", "{} n'est pas un fichier ordinaire privé.", path.display()));
    }
    let mut bytes = Vec::new();
    File::open(path).and_then(|f| f.take(max + 1).read_to_end(&mut bytes)).map_err(|e| unreadable(path, e))?;
    if bytes.len() as u64 > max {
        return Err(tr_format!("{} is too large.", "{} est trop grand.", path.display()));
    }
    Ok(Some(bytes))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    let Some(bytes) = read_small(path, FILE_MAX)? else { return Ok(None) };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| unreadable(path, e))
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Un fichier intermédiaire, complet et synchronisé, à côté de sa destination.
fn staged(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(format!(".{name}.{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let written = private_new().open(&path).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// Remplace `dir/name` d'un seul renommage.
fn replace(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let target = dir.join(name);
    let path = staged(dir, name, bytes).map_err(|e| unwritable(&target, e))?;
    fs::rename(&path, &target).and_then(|()| sync_dir(dir)).map_err(|e| {
        let _ = fs::remove_file(&path);
        unwritable(&target, e)
    })
}

/// Sépare `règle/AAAAMMJJTHHMM` en chemins sûrs.
fn slot_parts(key: &str) -> Result<(&str, &str), String> {
    let refused = || tr_format!("Invalid slot key {key}.", "Clé de créneau invalide {key}.");
    let (rule, civil) = key.split_once('/').ok_or_else(refused)?;
    let civil_ok = civil.len() == 13 && civil.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'T' } else { b.is_ascii_digit() });
    if !valid_id(rule) || !civil_ok {
        return Err(refused());
    }
    Ok((rule, civil))
}

/// Une réservation illisible (coupure pendant son écriture) : à vérifier, jamais rejouée.
fn placeholder(rule: &str, civil: &str, reason: String) -> Occurrence {
    Occurrence { outcome: Outcome::Uncertain { reason }, ..Occurrence::reserved(rule, civil, civil, 0, 0, 0) }
}

/// Le registre ouvert par son unique écrivain.
#[derive(Debug)]
pub struct Registry {
    dir: PathBuf,
    profile: PathBuf,
    _lock: Locked,
}

impl Registry {
    /// Crée ou ouvre le registre de `profile` dans `dir`, et prend son verrou. Refusé si un autre
    /// écrivain le tient, s'il appartient à un autre profil ou s'il n'est pas privé.
    pub fn open(dir: &Path, profile: &Path) -> Result<Self, String> {
        create_private_dir(dir)?;
        let profile = std::path::absolute(profile).map_err(|e| unreadable(profile, e))?;
        let lock_path = dir.join(LOCK);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600).custom_flags(libc_nofollow());
        }
        let lock = options.open(&lock_path).map_err(|e| unwritable(&lock_path, e))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(tr(
                    "Another owner already writes these scheduled rules. Nothing was started.",
                    "Un autre propriétaire écrit déjà ces règles programmées. Rien n'a démarré.",
                )
                .into())
            }
            Err(fs::TryLockError::Error(e)) => return Err(unwritable(&lock_path, e)),
        }
        // Rendu explicitement, y compris sur un refus plus bas (US50, `crate::file_lock`).
        let lock = Locked::held(lock);
        match read_json::<Header>(&dir.join(HEADER))? {
            None => {
                let bytes = serde_json::to_vec_pretty(&Header { format: FORMAT, profile: profile.clone() }).map_err(|e| e.to_string())?;
                replace(dir, HEADER, &bytes)?;
            }
            Some(header) => check_header(&header, &profile, dir)?,
        }
        for sub in [RULES, SLOTS] {
            create_private_dir(&dir.join(sub))?;
        }
        Ok(Self { dir: dir.to_path_buf(), profile, _lock: lock })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn profile(&self) -> &Path {
        &self.profile
    }

    /// Réserve le créneau de `occurrence` : `Ok(false)` s'il l'était déjà, sans rien changer.
    pub fn reserve(&self, occurrence: &Occurrence) -> Result<bool, String> {
        let (rule, civil) = slot_parts(&occurrence.key)?;
        let dir = self.dir.join(SLOTS).join(rule);
        create_private_dir(&dir)?;
        let name = format!("{civil}.json");
        let target = dir.join(&name);
        let bytes = serde_json::to_vec_pretty(occurrence).map_err(|e| e.to_string())?;
        let path = staged(&dir, &name, &bytes).map_err(|e| unwritable(&target, e))?;
        // Le lien échoue si la destination existe : la réservation est atomique et complète.
        let linked = fs::hard_link(&path, &target);
        let _ = fs::remove_file(&path);
        match linked {
            Ok(()) => sync_dir(&dir).map(|()| true).map_err(|e| unwritable(&target, e)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(unwritable(&target, e)),
        }
    }

    /// Met à jour une occurrence déjà réservée.
    pub(crate) fn update(&self, occurrence: &Occurrence) -> Result<(), String> {
        let (rule, civil) = slot_parts(&occurrence.key)?;
        let dir = self.dir.join(SLOTS).join(rule);
        let name = format!("{civil}.json");
        if !dir.join(&name).exists() {
            return Err(tr_format!("{} was never reserved.", "{} n'a jamais été réservé.", occurrence.key));
        }
        let bytes = serde_json::to_vec_pretty(occurrence).map_err(|e| e.to_string())?;
        replace(&dir, &name, &bytes)
    }

    pub(crate) fn occurrence(&self, key: &str) -> Result<Option<Occurrence>, String> {
        let (rule, civil) = slot_parts(key)?;
        read_occurrence(&self.dir.join(SLOTS).join(rule).join(format!("{civil}.json")), rule, civil).map(|r| r.ok())
    }

    pub(crate) fn rule(&self, id: &str) -> Result<Option<Rule>, String> {
        if !valid_id(id) {
            return Ok(None);
        }
        read_json(&self.dir.join(RULES).join(format!("{id}.json")))
    }

    /// Les règles lisibles, par identifiant ; les illisibles sont ignorées ici et signalées par
    /// [`Self::snapshot`].
    pub(crate) fn rules(&self) -> Vec<Rule> {
        let mut rules: Vec<Rule> = list(&self.dir.join(RULES)).iter().filter_map(|p| read_json::<Rule>(p).ok().flatten()).collect();
        rules.sort_by(|a, b| a.id.cmp(&b.id));
        rules
    }

    pub(crate) fn save_rule(&self, rule: &Rule) -> Result<(), String> {
        if !valid_id(&rule.id) {
            return Err(tr("Invalid rule ID.", "Identifiant de règle invalide.").into());
        }
        let bytes = serde_json::to_vec_pretty(rule).map_err(|e| e.to_string())?;
        replace(&self.dir.join(RULES), &format!("{}.json", rule.id), &bytes)
    }

    /// Ajoute une explication au journal. Au-delà de 4 Mio, le journal précédent est gardé à part.
    pub(crate) fn append(&self, entry: &JournalEntry) -> Result<(), String> {
        let path = self.dir.join(JOURNAL);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.len() > JOURNAL_MAX) {
            fs::rename(&path, self.dir.join(JOURNAL_OLD)).map_err(|e| unwritable(&path, e))?;
        }
        let mut line = serde_json::to_vec(entry).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let mut options = OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600).custom_flags(libc_nofollow());
        }
        options.open(&path).and_then(|mut f| f.write_all(&line).and_then(|()| f.sync_data())).map_err(|e| unwritable(&path, e))
    }

    pub(crate) fn engine(&self) -> Result<EngineState, String> {
        Ok(read_json(&self.dir.join(ENGINE))?.unwrap_or_default())
    }

    pub(crate) fn save_engine(&self, state: &EngineState) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
        replace(&self.dir, ENGINE, &bytes)
    }

    /// Tout le registre, relu sur le disque.
    pub fn snapshot(&self) -> Snapshot {
        load(&self.dir, &self.profile)
    }
}

#[cfg(unix)]
fn libc_nofollow() -> i32 {
    #[cfg(target_os = "macos")]
    return libc::O_NOFOLLOW;
    #[cfg(not(target_os = "macos"))]
    return 0;
}

fn check_header(header: &Header, profile: &Path, dir: &Path) -> Result<(), String> {
    if header.format != FORMAT {
        return Err(tr_format!(
            "{} comes from another version of Inser (format {}). Nothing was changed.",
            "{} vient d'une autre version d'Inser (format {}). Rien n'a été modifié.",
            dir.join(HEADER).display(),
            header.format
        ));
    }
    if !same_path(&header.profile, profile) {
        return Err(tr(
            "These scheduled rules belong to another profile. Nothing was read or started.",
            "Ces règles programmées appartiennent à un autre profil. Rien n'a été lu ni lancé.",
        )
        .into());
    }
    Ok(())
}

fn read_occurrence(path: &Path, rule: &str, civil: &str) -> Result<Result<Occurrence, String>, String> {
    match read_json::<Occurrence>(path) {
        Ok(Some(o)) if o.key == format!("{rule}/{civil}") => Ok(Ok(o)),
        Ok(Some(_)) => Ok(Err(tr_format!("{} does not match its slot.", "{} ne correspond pas à son créneau.", path.display()))),
        Ok(None) => Err(tr_format!("{} is missing.", "{} est absent.", path.display())),
        Err(e) => Ok(Err(e)),
    }
}

fn list(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).collect())
        .unwrap_or_default();
    out.sort();
    out
}

fn read_journal(dir: &Path, unreadable_files: &mut Vec<String>) -> Vec<super::JournalEntry> {
    let mut entries = Vec::new();
    for name in [JOURNAL_OLD, JOURNAL] {
        let path = dir.join(name);
        match read_small(&path, JOURNAL_MAX + FILE_MAX) {
            Ok(Some(bytes)) => {
                for line in bytes.as_slice().lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()) {
                    match serde_json::from_str(&line) {
                        Ok(entry) => entries.push(entry),
                        Err(_) => unreadable_files.push(path.display().to_string()),
                    }
                }
            }
            Ok(None) => {}
            Err(e) => unreadable_files.push(e),
        }
    }
    let skip = entries.len().saturating_sub(JOURNAL_READ);
    entries.split_off(skip)
}

fn load(dir: &Path, profile: &Path) -> Snapshot {
    let mut snap = Snapshot { profile: profile.to_path_buf(), ..Snapshot::default() };
    for path in list(&dir.join(RULES)) {
        match read_json::<Rule>(&path) {
            Ok(Some(rule)) => snap.rules.push(rule),
            Ok(None) => {}
            Err(e) => snap.unreadable.push(e),
        }
    }
    snap.rules.sort_by(|a, b| a.id.cmp(&b.id));
    for rule_dir in list(&dir.join(SLOTS)) {
        let Some(rule) = rule_dir.file_name().and_then(|n| n.to_str()).filter(|n| valid_id(n)).map(str::to_owned) else { continue };
        for path in list(&rule_dir) {
            let Some(civil) = path.file_stem().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
            if slot_parts(&format!("{rule}/{civil}")).is_err() {
                continue;
            }
            match read_occurrence(&path, &rule, &civil) {
                Ok(Ok(o)) => snap.occurrences.push(o),
                Ok(Err(reason)) => {
                    snap.unreadable.push(reason.clone());
                    snap.occurrences.push(placeholder(&rule, &civil, reason));
                }
                Err(_) => {}
            }
        }
    }
    snap.occurrences.sort_by(|a, b| a.at_ms.cmp(&b.at_ms).then_with(|| a.key.cmp(&b.key)));
    snap.journal = read_journal(dir, &mut snap.unreadable);
    snap
}

/// Le registre de `profile`, lu sans verrou ni écriture ; `None` s'il n'existe pas.
pub fn read_snapshot(dir: &Path, profile: &Path) -> Result<Option<Snapshot>, String> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(dir, e)),
        Ok(_) => check_private_dir(dir)?,
    }
    let Some(header) = read_json::<Header>(&dir.join(HEADER))? else { return Ok(None) };
    let profile = std::path::absolute(profile).map_err(|e| unreadable(profile, e))?;
    check_header(&header, &profile, dir)?;
    Ok(Some(load(dir, &profile)))
}
