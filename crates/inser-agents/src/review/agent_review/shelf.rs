//! Les fiches de relecture sur le disque : `<données locales>/agent-review/<profil>/<id>.json`, et
//! `dismissed.json`, les empreintes écartées par PR. Lisibles de ce seul compte.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::Path;

use super::*;

const DISMISSED: &str = "dismissed.json";
/// Fiches gardées par dépôt, et leur âge au plus.
const KEEP: usize = 20;
const MAX_AGE_MS: i64 = 30 * 24 * 3600 * 1000;
/// Empreintes gardées par PR.
const MAX_MARKS: usize = 500;
const MAX_FILE: u64 = 4 * 1024 * 1024;

pub(super) type Dismissed = BTreeMap<String, BTreeSet<String>>;

/// Remplace `name` d'un bloc : un arrêt laisse l'ancien ou le nouveau, jamais un morceau.
pub(super) fn write(dir: &Path, name: &str, value: &impl Serialize) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let mut builder = std::fs::DirBuilder::new();
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        builder.mode(0o700);
        options.mode(0o600);
    }
    builder.recursive(true).create(dir).map_err(text)?;
    let (path, new) = (dir.join(name), dir.join(format!(".{name}.new")));
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let mut file = options.write(true).create(true).truncate(true).open(&new).map_err(text)?;
    file.write_all(&bytes).and_then(|()| file.sync_all()).map_err(text)?;
    std::fs::rename(&new, &path).map_err(text)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_FILE).then(|| serde_json::from_slice(&std::fs::read(path).ok()?).ok()).flatten()
}

/// Les fiches gardées, la plus récente d'abord, et ce que l'utilisateur a écarté. Une relecture que la
/// fenêtre n'a pas finie est interrompue, et rendue à part : ses copies et ses sessions restent à
/// ranger. Les fiches trop vieilles ou trop nombreuses partent.
pub(super) fn open(dir: &Path, now_ms: i64) -> (Vec<Review>, Dismissed, Vec<Review>) {
    let mut found: Vec<Review> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json") && e.file_name() != DISMISSED && e.file_name() != RULES)
        .filter_map(|e| read::<Review>(&e.path()).filter(|r| e.file_name().to_str() == Some(&format!("{}.json", r.id))))
        .collect();
    found.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let (mut kept, mut old, mut cut) = (Vec::new(), Vec::new(), Vec::new());
    for mut review in found {
        let active = review.stage.active();
        let count = seen.entry(format!("{}/{}", review.pr.owner, review.pr.repo).to_lowercase()).or_default();
        *count += 1;
        if !active && (*count > KEEP || now_ms.saturating_sub(review.started_ms) > MAX_AGE_MS) {
            old.push(review);
            continue;
        }
        if active {
            review.stage = Stage::Interrupted;
            review.ended_ms = Some(now_ms);
            cut.push(review.clone());
        }
        kept.push(review);
    }
    for review in old {
        let _ = std::fs::remove_file(dir.join(format!("{}.json", review.id)));
    }
    (kept, read(&dir.join(DISMISSED)).unwrap_or_default(), cut)
}

const RULES: &str = "auto.json";

pub(super) fn rules(dir: &Path) -> super::auto::Rules {
    read(&dir.join(RULES)).unwrap_or_default()
}

pub(super) fn save_rules(dir: &Path, rules: &super::auto::Rules) -> Result<(), String> {
    write(dir, RULES, rules)
}

pub(super) fn save(dir: &Path, review: &Review) -> Result<(), String> {
    write(dir, &format!("{}.json", review.id), review)
}

pub(super) fn save_dismissed(dir: &Path, dismissed: &mut Dismissed) -> Result<(), String> {
    for marks in dismissed.values_mut() {
        while marks.len() > MAX_MARKS {
            marks.pop_first();
        }
    }
    dismissed.retain(|_, marks| !marks.is_empty());
    write(dir, DISMISSED, dismissed)
}
