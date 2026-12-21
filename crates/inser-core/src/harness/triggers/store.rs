//! Le registre durable des sources, règles événementielles et livraisons, dans un dossier privé
//! du service (`<profil>.service/triggers/`), distinct de celui des règles programmées.
//!
//! | Chemin | Rôle |
//! |---|---|
//! | `registry.json` | Format et profil auquel le registre appartient. |
//! | `triggers.lock` | Verrou exclusif de l'unique écrivain. |
//! | `sources/<id>.json` | Une source reliée ou révoquée, sans secret. |
//! | `rules/<id>.json` | Une règle, ses versions immuables et ses compteurs. |
//! | `deliveries/<règle>/<empreinte>.json` | Une livraison admise. Créée d'un lien atomique : la même installation, livraison et règle n'est jamais enregistrée deux fois. |
//! | `journal.jsonl` | Chaque décision, sans contenu ; `journal.1.jsonl` garde le précédent au-delà de 4 Mio. |
use super::{Delivery, JournalEntry, Snapshot, Source, TriggerRule};
use crate::harness::schedule::{same_path, valid_id};
use crate::file_lock::Locked;
use crate::i18n::tr;
use crate::tr_format;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};

const FORMAT: u32 = 1;
const HEADER: &str = "registry.json";
const LOCK: &str = "triggers.lock";
const SOURCES: &str = "sources";
const RULES: &str = "rules";
const DELIVERIES: &str = "deliveries";
const JOURNAL: &str = "journal.jsonl";
const JOURNAL_OLD: &str = "journal.1.jsonl";
const FILE_MAX: u64 = 256 * 1024;
const JOURNAL_MAX: u64 = 4 * 1024 * 1024;
const JOURNAL_READ: usize = 1000;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    format: u32,
    profile: PathBuf,
}

fn unreadable(path: &Path, e: impl std::fmt::Display) -> String {
    tr_format!("Could not read {}: {e}", "Lecture impossible de {} : {e}", path.display())
}

fn unwritable(path: &Path, e: impl std::fmt::Display) -> String {
    tr_format!("Could not write {}: {e}", "Écriture impossible de {} : {e}", path.display())
}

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

fn nofollow(options: &mut OpenOptions) {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
}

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

fn replace(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let target = dir.join(name);
    let path = staged(dir, name, bytes).map_err(|e| unwritable(&target, e))?;
    fs::rename(&path, &target).and_then(|()| sync_dir(dir)).map_err(|e| {
        let _ = fs::remove_file(&path);
        unwritable(&target, e)
    })
}

/// Sépare `règle/empreinte` (32 hexadécimaux) en chemins sûrs.
fn delivery_parts(key: &str) -> Result<(&str, &str), String> {
    let refused = || tr_format!("Invalid delivery key {key}.", "Clé de livraison invalide {key}.");
    let (rule, digest) = key.split_once('/').ok_or_else(refused)?;
    if !valid_id(rule) || digest.len() != 32 || !digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(refused());
    }
    Ok((rule, digest))
}

/// Le refus quand le verrou du registre est déjà tenu.
pub(super) fn owner_busy() -> &'static str {
    tr(
        "Another owner already writes these event triggers. Nothing was received or started.",
        "Un autre propriétaire écrit déjà ces déclencheurs. Rien n'a été reçu ni lancé.",
    )
}

/// Le registre ouvert par son unique écrivain.
#[derive(Debug)]
pub struct Registry {
    dir: PathBuf,
    profile: PathBuf,
    _lock: Locked,
}

impl Registry {
    /// Crée ou ouvre le registre de `profile` dans `dir` et prend son verrou. Refusé si un autre
    /// écrivain le tient, s'il appartient à un autre profil ou s'il n'est pas privé.
    pub fn open(dir: &Path, profile: &Path) -> Result<Self, String> {
        create_private_dir(dir)?;
        let profile = std::path::absolute(profile).map_err(|e| unreadable(profile, e))?;
        let lock_path = dir.join(LOCK);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        nofollow(&mut options);
        let lock = options.open(&lock_path).map_err(|e| unwritable(&lock_path, e))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(owner_busy().into()),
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
        for sub in [SOURCES, RULES, DELIVERIES] {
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

    /// Enregistre une livraison : `Ok(false)` si la même clé l'était déjà, sans rien changer.
    pub(crate) fn reserve(&self, delivery: &Delivery) -> Result<bool, String> {
        let (rule, digest) = delivery_parts(&delivery.key)?;
        let dir = self.dir.join(DELIVERIES).join(rule);
        create_private_dir(&dir)?;
        let name = format!("{digest}.json");
        let target = dir.join(&name);
        let bytes = serde_json::to_vec_pretty(delivery).map_err(|e| e.to_string())?;
        let path = staged(&dir, &name, &bytes).map_err(|e| unwritable(&target, e))?;
        // Le lien échoue si la destination existe : l'enregistrement est atomique et complet.
        let linked = fs::hard_link(&path, &target);
        let _ = fs::remove_file(&path);
        match linked {
            Ok(()) => sync_dir(&dir).map(|()| true).map_err(|e| unwritable(&target, e)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(unwritable(&target, e)),
        }
    }

    pub(crate) fn update(&self, delivery: &Delivery) -> Result<(), String> {
        let (rule, digest) = delivery_parts(&delivery.key)?;
        let dir = self.dir.join(DELIVERIES).join(rule);
        let name = format!("{digest}.json");
        if !dir.join(&name).exists() {
            return Err(tr_format!("{} was never recorded.", "{} n'a jamais été enregistrée.", delivery.key));
        }
        let bytes = serde_json::to_vec_pretty(delivery).map_err(|e| e.to_string())?;
        replace(&dir, &name, &bytes)
    }

    pub(crate) fn delivery(&self, key: &str) -> Result<Option<Delivery>, String> {
        let (rule, digest) = delivery_parts(key)?;
        let found: Option<Delivery> = read_json(&self.dir.join(DELIVERIES).join(rule).join(format!("{digest}.json")))?;
        Ok(found.filter(|d| d.key == key))
    }

    pub(crate) fn deliveries(&self) -> Vec<Delivery> {
        self.snapshot().deliveries
    }

    pub(crate) fn rule(&self, id: &str) -> Result<Option<TriggerRule>, String> {
        if !valid_id(id) {
            return Ok(None);
        }
        read_json(&self.dir.join(RULES).join(format!("{id}.json")))
    }

    pub(crate) fn rules(&self) -> Vec<TriggerRule> {
        let mut rules: Vec<TriggerRule> = list(&self.dir.join(RULES)).iter().filter_map(|p| read_json(p).ok().flatten()).collect();
        rules.sort_by(|a, b| a.id.cmp(&b.id));
        rules
    }

    pub(crate) fn save_rule(&self, rule: &TriggerRule) -> Result<(), String> {
        if !valid_id(&rule.id) {
            return Err(tr("Invalid rule ID.", "Identifiant de règle invalide.").into());
        }
        let bytes = serde_json::to_vec_pretty(rule).map_err(|e| e.to_string())?;
        replace(&self.dir.join(RULES), &format!("{}.json", rule.id), &bytes)
    }

    pub(crate) fn source(&self, id: &str) -> Result<Option<Source>, String> {
        if !valid_id(id) {
            return Ok(None);
        }
        read_json(&self.dir.join(SOURCES).join(format!("{id}.json")))
    }

    pub(crate) fn sources(&self) -> Vec<Source> {
        let mut sources: Vec<Source> = list(&self.dir.join(SOURCES)).iter().filter_map(|p| read_json(p).ok().flatten()).collect();
        sources.sort_by(|a, b| a.id.cmp(&b.id));
        sources
    }

    pub(crate) fn save_source(&self, source: &Source) -> Result<(), String> {
        if !valid_id(&source.id) {
            return Err(tr("Invalid source ID.", "Identifiant de source invalide.").into());
        }
        let bytes = serde_json::to_vec_pretty(source).map_err(|e| e.to_string())?;
        replace(&self.dir.join(SOURCES), &format!("{}.json", source.id), &bytes)
    }

    /// Ajoute une explication au journal, synchronisée avant de rendre la main.
    pub(crate) fn append(&self, entry: &JournalEntry) -> Result<(), String> {
        let path = self.dir.join(JOURNAL);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.len() > JOURNAL_MAX) {
            fs::rename(&path, self.dir.join(JOURNAL_OLD)).map_err(|e| unwritable(&path, e))?;
        }
        let mut line = serde_json::to_vec(entry).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let mut options = OpenOptions::new();
        options.append(true).create(true);
        nofollow(&mut options);
        options.open(&path).and_then(|mut f| f.write_all(&line).and_then(|()| f.sync_data())).map_err(|e| unwritable(&path, e))
    }

    pub fn snapshot(&self) -> Snapshot {
        load(&self.dir, &self.profile)
    }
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
            "These event triggers belong to another profile. Nothing was read or started.",
            "Ces déclencheurs appartiennent à un autre profil. Rien n'a été lu ni lancé.",
        )
        .into());
    }
    Ok(())
}

fn list(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).collect())
        .unwrap_or_default();
    out.sort();
    out
}

fn read_journal(dir: &Path, unreadable_files: &mut Vec<String>) -> Vec<JournalEntry> {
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
    for path in list(&dir.join(SOURCES)) {
        match read_json::<Source>(&path) {
            Ok(Some(source)) => snap.sources.push(source),
            Ok(None) => {}
            Err(e) => snap.unreadable.push(e),
        }
    }
    for path in list(&dir.join(RULES)) {
        match read_json::<TriggerRule>(&path) {
            Ok(Some(rule)) => snap.rules.push(rule),
            Ok(None) => {}
            Err(e) => snap.unreadable.push(e),
        }
    }
    snap.sources.sort_by(|a, b| a.id.cmp(&b.id));
    snap.rules.sort_by(|a, b| a.id.cmp(&b.id));
    for rule_dir in list(&dir.join(DELIVERIES)) {
        let Some(rule) = rule_dir.file_name().and_then(|n| n.to_str()).filter(|n| valid_id(n)).map(str::to_owned) else { continue };
        for path in list(&rule_dir) {
            let Some(digest) = path.file_stem().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
            let key = format!("{rule}/{digest}");
            if delivery_parts(&key).is_err() {
                continue;
            }
            match read_json::<Delivery>(&path) {
                Ok(Some(d)) if d.key == key => snap.deliveries.push(d),
                Ok(Some(_)) => snap.unreadable.push(tr_format!("{} does not match its key.", "{} ne correspond pas à sa clé.", path.display())),
                Ok(None) => {}
                Err(e) => snap.unreadable.push(e),
            }
        }
    }
    snap.deliveries.sort_by(|a, b| a.received_ms.cmp(&b.received_ms).then_with(|| a.key.cmp(&b.key)));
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
